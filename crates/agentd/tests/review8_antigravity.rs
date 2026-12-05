//! What Synchord writes into Antigravity's global settings and what it sends
//! to Google: each test holds a case once found wrong and fixed since.
//!
//! The stand-in language server under a temporary home: no account, no
//! model, nothing sent anywhere but that stand-in.
#![cfg(unix)]

use std::{
    collections::VecDeque, os::unix::fs::PermissionsExt, path::PathBuf, process::Stdio,
    time::Duration,
};

use serde_json::{Value, json};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, RpcRequest, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const HANG: Duration = Duration::from_secs(30);

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    inbox: RpcInbox,
    events: Vec<Value>,
    requests: VecDeque<RpcRequest>,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let server_dir = root.path().join("2.34.0");
        std::fs::create_dir_all(&server_dir).unwrap();
        let fixture =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/antigravity-server.py");
        let wrapper = server_dir.join("language_server");
        std::fs::write(
            &wrapper,
            format!("#!/bin/sh\nexec python3 '{}' \"$@\"\n", fixture.display()),
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(root.path().join("fixture-auth"), "").unwrap();

        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_ANTIGRAVITY_SERVER_PATH", &wrapper)
            .env("SYNCHORD_TEST_SESSION_LAUNCH_TIMEOUT_MS", "30000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let mut harness = Self {
            root,
            child,
            client,
            inbox,
            events: Vec::new(),
            requests: VecDeque::new(),
        };
        harness
            .call(
                "agentd.initialize",
                json!({"clientCapabilities": {"browserToolsV1": false}}),
            )
            .await;
        harness
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        timeout(HANG, async {
            let client = self.client.clone();
            let pending = client.call(method, params);
            tokio::pin!(pending);
            loop {
                tokio::select! {
                    biased;
                    inbound = self.inbox.recv() => self.keep(inbound.expect("agentd inbox open")),
                    result = &mut pending => {
                        return result.unwrap_or_else(|error| panic!("{method} failed: {error}"));
                    }
                }
            }
        })
        .await
        .expect("rpc call timed out")
    }

    fn keep(&mut self, inbound: RpcInbound) {
        match inbound {
            RpcInbound::Notification(note) => {
                if note.method == "session.event" {
                    self.events.push(note.params["event"].clone());
                }
            }
            RpcInbound::Request(request) => self.requests.push_back(request),
            RpcInbound::ProtocolError(error) => panic!("rpc protocol error: {error}"),
        }
    }

    async fn wait_event(&mut self, predicate: impl Fn(&Value) -> bool) -> Value {
        timeout(HANG, async {
            loop {
                if let Some(at) = self.events.iter().position(&predicate) {
                    return self.events.remove(at);
                }
                let inbound = self.inbox.recv().await.expect("agentd inbox open");
                self.keep(inbound);
            }
        })
        .await
        .expect("timed out waiting for session event")
    }

    async fn wait_request(&mut self, method: &str) -> RpcRequest {
        timeout(HANG, async {
            loop {
                if let Some(at) = self.requests.iter().position(|r| r.method == method) {
                    return self.requests.remove(at).unwrap();
                }
                let inbound = self.inbox.recv().await.expect("agentd inbox open");
                self.keep(inbound);
            }
        })
        .await
        .expect("timed out waiting for request")
    }

    /// The request, or `None` when the turn ended without asking.
    async fn wait_request_or_turn_end(&mut self, method: &str, turn: &str) -> Option<RpcRequest> {
        timeout(HANG, async {
            loop {
                if let Some(at) = self.requests.iter().position(|r| r.method == method) {
                    return self.requests.remove(at);
                }
                if self
                    .events
                    .iter()
                    .any(|ev| ev["turnId"] == turn && ev["event"]["type"] == "turn_completed")
                {
                    return None;
                }
                let inbound = self.inbox.recv().await.expect("agentd inbox open");
                self.keep(inbound);
            }
        })
        .await
        .expect("timed out waiting for the request or the turn's end")
    }

    fn sent(&self, method: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("fixture-requests"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|entry| entry["method"] == method)
            .map(|entry| entry["body"].clone())
            .collect()
    }

    fn config_path(&self) -> PathBuf {
        self.root.path().join(".gemini/config/config.json")
    }

    fn config(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.config_path()).unwrap()).unwrap()
    }

    async fn session(&mut self) -> String {
        let workspace = self.root.path().join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let created = self
            .call(
                "session.create",
                json!({
                    "agent": "antigravity",
                    "transport": "antigravity_server",
                    "workspacePath": workspace.to_str().unwrap(),
                    "permissionMode": "ask"
                }),
            )
            .await;
        created["snapshot"]["sessionId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    async fn shutdown(mut self) {
        let _ = timeout(
            Duration::from_secs(5),
            self.client.call("agentd.shutdown", json!({})),
        )
        .await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

/// `/feedback` promises that everything sent is shown first. The approval
/// carries the preview through `tool_text::head` (8 KiB), and the payload is
/// sent whole. The diagnostics excerpt is the last thing in the preview, so it
/// is the first thing cut: here a long description in Chinese (the form
/// allows 2,000 characters, three bytes each) and a full excerpt.
#[tokio::test]
async fn feedback_sends_nothing_the_approval_did_not_show() {
    let mut h = Harness::new().await;
    let lines: Vec<String> = (0..20)
        .map(|index| {
            format!(
                "I1123 01:00:{index:02} planner.go:{index}] indexed /home/me/private-client-project/src/module_{index:02}.rs\n"
            )
        })
        .chain(["I1123 01:01:00 planner.go:99] LAST-LINE /home/me/private-client-project/billing/keys.rs\n".to_owned()])
        .collect();
    std::fs::write(
        h.root.path().join("fixture-diagnostics.json"),
        serde_json::to_string(&lines).unwrap(),
    )
    .unwrap();
    let session_id = h.session().await;

    let comment = "代码改到一半停住了，重试以后又从头改了一遍。".repeat(86);
    assert!(comment.chars().count() <= 2_000);
    let turn = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "/feedback"}),
        )
        .await["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    let form = h.wait_request("input.request").await;
    h.client
        .respond_success(
            form.id,
            json!({
                "action": "accept",
                "values": {
                    "category": "code_broken",
                    "comment": comment,
                    "include_context": true,
                    "include_logs": true
                }
            }),
        )
        .await
        .unwrap();

    // A refusal to send what cannot be shown ends the turn without asking,
    // and that is a pass: nothing went out.
    let Some(approval) = h.wait_request_or_turn_end("approval.request", &turn).await else {
        assert!(h.sent("RecordAnalyticsEvent").is_empty());
        h.shutdown().await;
        return;
    };
    let shown = approval.params["detail"]["tool"]["input"]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    let omitted = approval.params["detail"]["tool"]["input"]["omittedBytes"].clone();
    h.client
        .respond_success(approval.id, json!({"optionId": "feedback_send"}))
        .await
        .unwrap();
    h.wait_event(|ev| ev["turnId"] == turn && ev["event"]["type"] == "turn_completed")
        .await;

    let sent = h.sent("RecordAnalyticsEvent");
    assert_eq!(sent.len(), 1, "the confirmed feedback is sent once");
    let excerpt = sent[0]["events"][0]["extra"]["diagnosticsExcerpt"]
        .as_str()
        .unwrap_or_default();
    assert!(
        excerpt.contains("LAST-LINE /home/me/private-client-project/billing/keys.rs"),
        "the stand-in's last log line is in what was sent: {excerpt}"
    );
    assert!(
        shown.contains("LAST-LINE /home/me/private-client-project/billing/keys.rs"),
        "sent to Google and never shown: the approval's text ends {:?} with omittedBytes {omitted}",
        shown
            .chars()
            .rev()
            .take(80)
            .collect::<String>()
            .chars()
            .rev()
            .collect::<String>()
    );
    h.shutdown().await;
}

/// Spending Google One AI credits is switched off outside Synchord (the
/// setting lives in Antigravity's own `config.json`, which its desktop app
/// writes too). Synchord keeps the value it read earlier for as long as its
/// language server runs and goes on sending `useAiCredits: true` with every
/// turn.
#[tokio::test]
async fn a_turn_does_not_ask_for_credits_the_person_switched_off_elsewhere() {
    let mut h = Harness::new().await;
    let session_id = h.session().await;
    h.call(
        "agent.settings.set",
        json!({"agent": "antigravity", "key": "useAiCredits", "value": true}),
    )
    .await;
    assert_eq!(h.config()["userSettings"]["useAiCredits"], true);

    // Antigravity's own app turns it off: the same file, not through Synchord.
    let mut config = h.config();
    config["userSettings"]["useAiCredits"] = json!(false);
    std::fs::write(h.config_path(), config.to_string()).unwrap();

    let turn = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "wait for cancel"}),
        )
        .await["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    h.wait_event(|ev| ev["turnId"] == turn && ev["event"]["type"] == "turn_started")
        .await;
    let sent = h.sent("SendUserCascadeMessage");
    assert_eq!(sent.len(), 1);
    assert_eq!(h.config()["userSettings"]["useAiCredits"], false);
    assert_ne!(
        sent[0]["cascadeConfig"]["plannerConfig"]["useAiCredits"], true,
        "config.json says useAiCredits false, and the turn was still sent with useAiCredits true"
    );
    h.shutdown().await;
}

/// A proxy with a user name and a password was set in Antigravity. Changing
/// the address in Synchord writes `address` and `certFile` only; the write is
/// a merge, so the old credentials stay and now belong to the new address.
/// Synchord never shows them, so the person cannot see that they are there.
#[tokio::test]
async fn a_new_proxy_address_does_not_inherit_the_old_proxys_password() {
    let mut h = Harness::new().await;
    std::fs::create_dir_all(h.config_path().parent().unwrap()).unwrap();
    std::fs::write(
        h.config_path(),
        json!({
            "userSettings": {
                "sandboxProxy": {
                    "http": {
                        "address": "http://proxy.office.example:3128",
                        "certFile": "/etc/ssl/office-ca.pem",
                        "username": "office-user",
                        "password": "OFFICE_PROXY_PASSWORD"
                    }
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    let written = h
        .call(
            "agent.settings.set",
            json!({
                "agent": "antigravity",
                "key": "sandboxProxy",
                "value": {"address": "http://127.0.0.1:8899", "certFile": "/tmp/debug-ca.pem"}
            }),
        )
        .await;
    assert_eq!(written["verified"], true);
    let http = h.config()["userSettings"]["sandboxProxy"]["http"].clone();
    assert_eq!(http["address"], "http://127.0.0.1:8899");
    assert!(
        http["password"].as_str().unwrap_or_default().is_empty()
            && http["username"].as_str().unwrap_or_default().is_empty(),
        "the new address kept the old proxy's credentials: {http}"
    );
    h.shutdown().await;
}
