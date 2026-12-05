//! Auth admission and closeLive use the production dispatcher and PTY, with
//! an isolated fake Codex. No vendor installation, login or model calls.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

struct Harness {
    root: tempfile::TempDir,
    rpc: RpcClient,
    child: Child,
}
impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let executable = root.path().join("codex");
        crate_write(
            &executable,
            r#"#!/bin/sh
if [ "$1" = login ]; then
  printf 'https://example.invalid/device\n'
  exec sleep 60
fi
exec /usr/bin/python3 "$(dirname "$0")/fixture.py" "$@"
"#,
        );
        std::fs::write(root.path().join("fixture.py"), include_str!("fixtures/codex-subagents.py").replace(
            "        if m == 'thread/resume':", 
            "        if (root / 'pause-start').exists():\n            (root / 'opening').write_text('ready')\n            import time\n            while (root / 'pause-start').exists(): time.sleep(0.01)\n        if m == 'thread/resume':")).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("CODEX_HOME", root.path().join("native"))
            .env("CODEX_SQLITE_HOME", root.path().join("sqlite"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CODEX_PATH", &executable)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        Self { root, rpc, child }
    }
    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(15), self.rpc.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} timeout"))
            .map_err(|e| e.to_string())
    }
    async fn create(&self) -> Value {
        self.call(
            "session.create",
            json!({"agent":"codex","transport":"native","workspacePath":self.root.path()}),
        )
        .await
        .unwrap()["snapshot"]["sessionId"]
            .clone()
    }
    async fn live(&self, ids: &[Value]) {
        for id in ids {
            let result = self
                .call("session.snapshot", json!({"sessionId":id}))
                .await
                .unwrap();
            assert_ne!(result["runtime"], "exited", "{result}");
            assert_eq!(
                self.call("session.inspect", json!({"sessionId":id}))
                    .await
                    .unwrap()["session"]["live"],
                true
            );
        }
    }
    async fn stop(mut self) {
        self.call("agentd.shutdown", json!({})).await.unwrap();
        assert!(
            timeout(Duration::from_secs(5), self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
}
fn crate_write(path: &std::path::Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}
fn auth() -> Value {
    json!({"agent":"codex","action":"sign_in","cols":80,"rows":24,"closeLive":true})
}

#[tokio::test]
async fn refusals_leave_every_live_conversation_and_success_closes_them_together() {
    let h = Harness::new().await;
    let ids = vec![h.create().await, h.create().await];
    h.call("turn.start", json!({"sessionId":ids[0],"prompt":"hold"}))
        .await
        .unwrap();
    let mut params = auth();
    params.as_object_mut().unwrap().remove("closeLive");
    assert!(
        h.call("agent.auth.start", params)
            .await
            .unwrap_err()
            .contains("live sessions")
    );
    h.live(&ids).await;
    for change in [json!({"cols":0}), json!({"action":"inspect_account"})] {
        let mut params = auth();
        params
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        assert!(h.call("agent.auth.start", params).await.is_err());
        h.live(&ids).await;
    }
    let path = h.root.path().join("codex");
    std::fs::rename(&path, h.root.path().join("codex.saved")).unwrap();
    assert!(
        h.call("agent.auth.start", auth())
            .await
            .unwrap_err()
            .contains("unavailable")
    );
    h.live(&ids).await;
    std::fs::rename(h.root.path().join("codex.saved"), &path).unwrap();
    let mut terminals = Vec::new();
    for n in 0..16 {
        let workspace = h.root.path().join(format!("terminal-owner-{}", n / 4));
        std::fs::create_dir_all(&workspace).unwrap();
        if n % 4 == 0 {
            h.call("project.add", json!({"workspacePath":workspace}))
                .await
                .unwrap();
        }
        terminals.push(h.call("terminal.open",json!({"owner":{"type":"workspace","workspace_path":workspace},"cols":80,"rows":24,"profile":"sh"})).await.unwrap()["terminalId"].clone());
    }
    assert!(
        h.call("agent.auth.start", auth())
            .await
            .unwrap_err()
            .contains("capacity")
    );
    h.live(&ids).await;
    for id in terminals {
        h.call("terminal.close", json!({"terminalId":id}))
            .await
            .unwrap();
    }
    assert_eq!(
        h.call("session.snapshot", json!({"sessionId":ids[0]}))
            .await
            .unwrap()["runtime"],
        "running"
    );
    let started = h.call("agent.auth.start", auth()).await.unwrap();
    for id in &ids {
        assert_eq!(
            h.call("session.inspect", json!({"sessionId":id}))
                .await
                .unwrap()["session"]["live"],
            false
        );
    }
    assert!(
        h.call("agent.auth.start", auth())
            .await
            .unwrap_err()
            .contains("already open")
    );
    h.call(
        "terminal.close",
        json!({"terminalId":started["terminalId"]}),
    )
    .await
    .unwrap();
    for id in &ids {
        h.call("session.open", json!({"sessionId":id}))
            .await
            .unwrap();
    }
    h.live(&ids).await;
    h.stop().await;
}

#[tokio::test]
async fn a_conversation_still_opening_refuses_before_closing_an_existing_one() {
    let h = Harness::new().await;
    let first = h.create().await;
    std::fs::write(h.root.path().join("pause-start"), "").unwrap();
    let (second, ()) = tokio::join!(h.create(), async {
        timeout(Duration::from_secs(5), async {
            while !h.root.path().join("opening").exists() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(
            h.call("agent.auth.start", auth())
                .await
                .unwrap_err()
                .contains("still opening")
        );
        h.live(std::slice::from_ref(&first)).await;
        std::fs::remove_file(h.root.path().join("pause-start")).unwrap();
    });
    h.live(&[first, second]).await;
    h.stop().await;
}
