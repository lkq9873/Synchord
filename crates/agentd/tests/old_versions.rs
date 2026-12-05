//! agentd removes, when it starts, the Agent versions an earlier update
//! left behind and nothing runs from, keeping the one each entry uses.
#![cfg(target_os = "linux")]

use std::{os::unix::fs::symlink, path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncBufReadExt, process::Command, time::timeout};

fn file(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "x").unwrap();
}

#[tokio::test]
async fn starting_removes_what_an_earlier_update_left() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let versions = root.join(".local/lib/synchord/agents/codex/cli");
    for version in ["0.157.1", "0.158.0"] {
        file(&versions.join(version).join("node_modules/.bin/codex"));
    }
    std::fs::create_dir_all(root.join(".local/bin")).unwrap();
    symlink(
        versions.join("0.158.0/node_modules/.bin/codex"),
        root.join(".local/bin/codex"),
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root)
        .env("SYNCHORD_STATE_DIR", root.join("state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = tokio::io::BufReader::new(child.stderr.take().unwrap()).lines();
    let said = timeout(Duration::from_secs(20), async {
        while let Some(line) = lines.next_line().await.unwrap() {
            if line.starts_with("agentd removed Agent versions nothing uses") {
                return line;
            }
        }
        panic!("agentd ended without removing anything");
    })
    .await
    .expect("agentd removes the old version when it starts");
    assert!(said.contains("0.157.1"), "{said}");
    assert!(!versions.join("0.157.1").exists());
    assert!(versions.join("0.158.0").is_dir());
    drop(child.stdin.take());
    let _ = timeout(Duration::from_secs(5), child.wait()).await;
}
