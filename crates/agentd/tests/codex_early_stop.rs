//! Stop belongs to the requested Synchord/native turn through the native
//! startup window, including before turn/start answers. A second conversation
//! and later turns remain untouched. No vendor account or model.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{process::Command, time::timeout};

struct Harness {
    root: tempfile::TempDir,
    child: tokio::process::Child,
    rpc: RpcClient,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("codex");
        std::fs::write(&fixture, include_str!("fixtures/codex-early-stop.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CODEX_PATH", fixture)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        Self { root, child, rpc }
    }

    async fn call(&self, method: &str, params: Value) -> Value {
        timeout(Duration::from_secs(15), self.rpc.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} deadline"))
            .unwrap_or_else(|e| panic!("{method}: {e}"))
    }

    async fn create(&self) -> Value {
        let workspace = self
            .root
            .path()
            .join(synchord_protocol::SessionId::new().as_str());
        std::fs::create_dir(&workspace).unwrap();
        self.call(
            "session.create",
            json!({"agent":"codex","transport":"native","workspacePath":workspace}),
        )
        .await["snapshot"]["sessionId"]
            .clone()
    }

    async fn start(&self, session: &Value, prompt: &str) -> Value {
        self.call("turn.start", json!({"sessionId":session,"prompt":prompt}))
            .await["turnId"]
            .clone()
    }

    async fn snapshot(&self, session: &Value) -> Value {
        self.call("session.snapshot", json!({"sessionId":session}))
            .await
    }

    async fn settled(&self, session: &Value, turn: &Value) -> Value {
        timeout(Duration::from_secs(10), async {
            loop {
                let snapshot = self.snapshot(session).await;
                if let Some(found) = snapshot["turns"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|t| t["turnId"] == *turn && t["status"] != "running")
                {
                    return found["status"].clone();
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn did not settle")
    }

    fn interrupts(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("interrupts.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    async fn stop(mut self) {
        self.call("agentd.shutdown", json!({})).await;
        timeout(Duration::from_secs(5), self.child.wait())
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn immediate_stop_retries_only_the_same_turn_and_leaves_other_conversations_running() {
    let h = Harness::new().await;
    let session = h.create().await;
    let other = h.create().await;
    let other_turn = h.start(&other, "hold").await;
    for _ in 0..3 {
        let turn = h.start(&session, "early").await;
        let before = h.interrupts().len();
        let stopped = h
            .call("turn.cancel", json!({"sessionId":session,"turnId":turn}))
            .await;
        assert_eq!(stopped["cancelled"], true);
        assert_eq!(h.settled(&session, &turn).await, "cancelled");
        let attempts = h.interrupts();
        assert_eq!(attempts.len(), before + 3);
        let target = &attempts[before];
        assert!(attempts[before..].iter().all(|p| p == target));
        assert_ne!(target["turnId"], "older-native-turn");
        let next = h.start(&session, "hold").await;
        let stale = h
            .call("turn.cancel", json!({"sessionId":session,"turnId":turn}))
            .await;
        assert_eq!(stale["cancelled"], false);
        assert_eq!(h.interrupts().len(), before + 3);
        assert_eq!(
            h.snapshot(&session).await["turns"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()["turnId"],
            next
        );
        h.call("turn.cancel", json!({"sessionId":session,"turnId":next}))
            .await;
        assert_eq!(h.settled(&session, &next).await, "cancelled");
        let other_snapshot = h.snapshot(&other).await;
        assert_eq!(other_snapshot["runtime"], "running");
        assert_eq!(other_snapshot["turns"][0]["turnId"], other_turn);
    }
    h.stop().await;
}

#[tokio::test]
async fn stop_before_native_id_is_known_waits_for_that_start_response() {
    let h = Harness::new().await;
    let session = h.create().await;
    let rpc = h.rpc.clone();
    let params = json!({"sessionId":session,"prompt":"delay response"});
    let start = tokio::spawn(async move { rpc.call("turn.start", params).await.unwrap() });
    let turn = timeout(Duration::from_secs(5), async {
        loop {
            let snapshot = h.snapshot(&session).await;
            if let Some(turn) = snapshot["turns"].as_array().unwrap().first() {
                break turn["turnId"].clone();
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(
        !start.is_finished(),
        "cancel must precede the native response"
    );
    let stopped = h
        .call("turn.cancel", json!({"sessionId":session,"turnId":turn}))
        .await;
    assert_eq!(stopped["cancelled"], true);
    assert_eq!(
        timeout(Duration::from_secs(5), start)
            .await
            .unwrap()
            .unwrap()["turnId"],
        turn
    );
    assert_eq!(h.settled(&session, &turn).await, "cancelled");
    h.stop().await;
}

#[tokio::test]
async fn permanent_interrupt_errors_are_reported_without_retry_or_false_completion() {
    let h = Harness::new().await;
    let session = h.create().await;
    let turn = h.start(&session, "refuse").await;
    let error = timeout(
        Duration::from_secs(5),
        h.rpc
            .call("turn.cancel", json!({"sessionId":session,"turnId":turn})),
    )
    .await
    .unwrap()
    .unwrap_err()
    .to_string();
    assert!(error.contains("permission denied by fixture"), "{error}");
    assert_eq!(h.interrupts().len(), 1);
    assert_eq!(h.snapshot(&session).await["turns"][0]["status"], "running");
    assert_eq!(h.settled(&session, &turn).await, "completed");
    h.stop().await;
}
