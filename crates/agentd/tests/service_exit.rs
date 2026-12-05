//! A desktop that goes away without asking (its end of stdin closes) still has
//! the Agents it started stopped, their own children included. Local
//! Grok ACP fixture; no credentials, model or live Agent.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{ChildStdin, ChildStdout, Command},
    time::{sleep, timeout},
};

fn running(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            let (_, rest) = stat.rsplit_once(") ")?;
            Some(rest.split_whitespace().next() != Some("Z"))
        })
        .unwrap_or(false)
}

async fn call(
    stdin: &mut ChildStdin,
    lines: &mut Lines<BufReader<ChildStdout>>,
    id: u64,
    method: &str,
    params: Value,
) -> Value {
    let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    stdin
        .write_all(format!("{request}\n").as_bytes())
        .await
        .unwrap();
    stdin.flush().await.unwrap();
    loop {
        let line = timeout(Duration::from_secs(20), lines.next_line())
            .await
            .expect("agentd answered")
            .unwrap()
            .expect("agentd kept its stdout open");
        let message: Value = serde_json::from_str(&line).unwrap();
        if message["id"] == json!(id) && message.get("method").is_none() {
            assert!(message.get("error").is_none(), "{method}: {message}");
            return message["result"].clone();
        }
    }
}

#[tokio::test]
async fn an_agents_children_stop_when_the_desktop_goes_away_without_asking() {
    let root = tempfile::tempdir().unwrap();
    let fixture = root.path().join("grok-fixture");
    // The fixture Agent starts a child of its own, in its process group.
    let source = include_str!("fixtures/grok-permission-modes.py").replacen(
        "for line in sys.stdin:",
        "import subprocess\n\
         child = subprocess.Popen(['/bin/sleep', '60'], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)\n\
         (ROOT / 'descendant-pid').write_text(str(child.pid))\n\
         for line in sys.stdin:",
        1,
    );
    std::fs::write(&fixture, source).unwrap();
    std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut agentd = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_GROK_PATH", &fixture)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = agentd.stdin.take().unwrap();
    let mut lines = BufReader::new(agentd.stdout.take().unwrap()).lines();
    call(&mut stdin, &mut lines, 1, "agentd.initialize", json!({})).await;
    call(
        &mut stdin,
        &mut lines,
        2,
        "session.create",
        json!({"workspacePath": root.path(), "agent": "grok", "transport": "acp"}),
    )
    .await;
    let recorded = root.path().join("descendant-pid");
    let pid: i32 = timeout(Duration::from_secs(10), async {
        loop {
            if let Some(pid) = std::fs::read_to_string(&recorded)
                .ok()
                .and_then(|text| text.trim().parse().ok())
            {
                return pid;
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the fixture started its child");
    assert!(running(pid));

    // No `agentd.shutdown`: the desktop is simply gone.
    drop(stdin);
    let status = timeout(Duration::from_secs(30), agentd.wait())
        .await
        .expect("agentd exited once its stdin closed")
        .unwrap();
    assert!(status.success());
    let stopped = timeout(Duration::from_secs(5), async {
        while running(pid) {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .is_ok();
    if !stopped {
        let _ = std::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .status();
    }
    assert!(stopped, "the Agent's child outlived the service");
}
