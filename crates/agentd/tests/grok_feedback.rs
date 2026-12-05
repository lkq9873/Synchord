//! Grok Build's `/feedback` in two steps (`session.grokFeedback.*`) against
//! the local stand-in. Grok 1.0.89 sends a report the moment its
//! `_x.ai/feedback` is called, so the stand-in logs every call: nothing may
//! reach it before the confirmed submit. No credentials, model or live Grok
//! are used, and nothing is sent anywhere.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::{process::Command, time::timeout};

struct Harness {
    root: tempfile::TempDir,
    child: tokio::process::Child,
    client: RpcClient,
    _inbox: RpcInbox,
}

impl Harness {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("ws")).unwrap();
        let fixture = root.path().join("grok-fixture");
        std::fs::write(&fixture, include_str!("fixtures/grok-controls.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_GROK_PATH", &fixture)
            .env("SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS", "20000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        Self {
            root,
            child,
            client,
            _inbox: inbox,
        }
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(40), self.client.call(method, params))
            .await
            .map_err(|_| format!("{method} timed out"))?
            .map_err(|error| error.to_string())
    }

    fn sent(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("grok-feedback.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

#[tokio::test]
async fn feedback_is_shown_whole_and_sent_only_when_confirmed() {
    let harness = Harness::new();
    let created = harness
        .call(
            "session.create",
            json!({"workspacePath": harness.root.path().join("ws"), "agent": "grok"}),
        )
        .await
        .unwrap();
    let session = created["snapshot"]["sessionId"].clone();
    let text = format!("The diff view froze.\n{}", "x".repeat(5000));

    let preview = harness
        .call(
            "session.grokFeedback.preview",
            json!({"sessionId": session, "text": text}),
        )
        .await
        .unwrap();
    assert_eq!(preview["text"], json!(text));
    let payload: Value = serde_json::from_str(preview["payload"].as_str().unwrap()).unwrap();
    assert_eq!(
        payload,
        json!({"session_id": "grok-controls-session", "feedback_text": text})
    );
    assert!(
        preview["explanation"]
            .as_str()
            .unwrap()
            .contains("sends the report to xAI")
    );
    assert!(harness.sent().is_empty(), "a preview sends nothing");

    let unconfirmed = harness
        .call(
            "session.grokFeedback.submit",
            json!({"sessionId": session, "text": text, "confirmed": false}),
        )
        .await;
    assert!(unconfirmed.unwrap_err().contains("Confirm"));
    let empty = harness
        .call(
            "session.grokFeedback.preview",
            json!({"sessionId": session, "text": "  "}),
        )
        .await;
    assert!(empty.is_err());
    assert!(harness.sent().is_empty(), "nothing goes unconfirmed");

    let sent = harness
        .call(
            "session.grokFeedback.submit",
            json!({"sessionId": session, "text": text, "confirmed": true}),
        )
        .await
        .unwrap();
    assert_eq!(sent["outcome"], "submitted");
    assert_eq!(harness.sent(), vec![payload], "what was shown is what went");

    // Grok's own refusal, with its reason, is the answer.
    let off = harness
        .call(
            "session.grokFeedback.submit",
            json!({"sessionId": session, "text": "turned-off", "confirmed": true}),
        )
        .await
        .unwrap_err();
    assert!(off.contains("Feedback is off"), "{off}");
}
