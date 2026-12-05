//! `session.markRead` against a synthetic Codex read state; no account/model.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    _inbox: RpcInbox,
    session: Value,
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(15), client.call(method, params))
        .await
        .unwrap()
        .unwrap()
}

impl Harness {
    async fn new(case: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        for (name, source) in [
            ("codex", include_str!("fixtures/codex-read-state.py")),
            ("claude", include_str!("fixtures/turn-handoff.py")),
        ] {
            let file = root.path().join(name);
            std::fs::write(&file, source).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CODEX_PATH", root.path().join("codex"))
            .env("SYNCHORD_CLAUDE_PATH", root.path().join("claude"))
            .env("READ_STATE_CASE", case)
            .env("SYNCHORD_IDLE_RELEASE_MS", "86400000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let created = rpc(
            &client,
            "session.create",
            json!({"workspacePath":root.path(), "agent":"codex", "transport":"native"}),
        )
        .await;
        Self {
            root,
            child,
            client,
            _inbox: inbox,
            session: created["snapshot"]["sessionId"].clone(),
        }
    }

    async fn mark(&self) -> Value {
        rpc(
            &self.client,
            "session.markRead",
            json!({"sessionId":self.session}),
        )
        .await
    }

    /// The read marks agentd sent the thread.
    fn marks(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|call| call["method"] == "thread/readState/update")
            .map(|call| call["params"].clone())
            .collect()
    }

    async fn stop(mut self) {
        rpc(&self.client, "agentd.shutdown", json!({})).await;
        timeout(Duration::from_secs(10), self.child.wait())
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn a_seen_conversation_is_marked_read_once_against_the_revision_codex_gave() {
    let h = Harness::new("").await;
    assert_eq!(h.mark().await, json!({"marked": true}));
    assert_eq!(
        h.marks(),
        [
            json!({"threadId":"thread-0","expectedRevision":"revision-1","operation":{"type":"read"}})
        ]
    );
    // Read already: nothing more is sent.
    assert_eq!(h.mark().await, json!({"marked": false}));
    assert_eq!(h.marks().len(), 1);
    // A conversation agentd does not hold has nothing to mark.
    assert_eq!(
        rpc(
            &h.client,
            "session.markRead",
            json!({"sessionId":"00000000-0000-0000-0000-000000000000"}),
        )
        .await,
        json!({"marked": false})
    );
    h.stop().await;
}

#[tokio::test]
async fn a_conversation_whose_agent_is_not_running_is_marked_through_a_reader_of_its_own() {
    let h = Harness::new("").await;
    rpc(&h.client, "session.close", json!({"sessionId":h.session})).await;
    assert_eq!(h.mark().await, json!({"marked": true}));
    assert_eq!(
        h.marks(),
        [
            json!({"threadId":"thread-0","expectedRevision":"revision-1","operation":{"type":"read"}})
        ]
    );
    h.stop().await;
}

#[tokio::test]
async fn a_thread_that_changed_before_the_mark_keeps_codexs_state_without_a_retry() {
    let h = Harness::new("conflict").await;
    assert_eq!(h.mark().await, json!({"marked": false}));
    assert_eq!(h.marks().len(), 1);
    h.stop().await;
}

#[tokio::test]
async fn a_codex_without_a_read_state_is_left_alone() {
    for case in ["older", "unavailable"] {
        let h = Harness::new(case).await;
        assert_eq!(h.mark().await, json!({"marked": false}), "{case}");
        assert!(h.marks().is_empty(), "{case}");
        h.stop().await;
    }
}
