//! Integration tests for Antigravity batch-three capabilities:
//! `a-config` (global settings + `/credits`), and subsequent slices in this round.
#![cfg(unix)]

use std::{
    collections::VecDeque,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use base64::Engine as _;
use serde_json::{Value, json};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, RpcRequest, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const HANG: Duration = Duration::from_secs(30);

struct Harness {
    root: tempfile::TempDir,
    wrapper: PathBuf,
    child: Child,
    client: RpcClient,
    inbox: RpcInbox,
    events: Vec<Value>,
    requests: VecDeque<RpcRequest>,
}

fn start(root: &Path, wrapper: &Path) -> (Child, RpcClient, RpcInbox) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root)
        .env("SYNCHORD_STATE_DIR", root.join("state"))
        .env("SYNCHORD_ANTIGRAVITY_SERVER_PATH", wrapper)
        .env("SYNCHORD_TEST_SESSION_LAUNCH_TIMEOUT_MS", "30000")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (client, inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    (child, client, inbox)
}

impl Harness {
    async fn new(version_dir: &str) -> Self {
        Self::new_with_capabilities(version_dir, json!({"browserToolsV1": false})).await
    }

    async fn new_with_capabilities(version_dir: &str, capabilities: Value) -> Self {
        let root = tempfile::tempdir().unwrap();
        let server_dir = root.path().join(version_dir);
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

        let (child, client, inbox) = start(root.path(), &wrapper);
        let mut harness = Self {
            root,
            wrapper,
            child,
            client,
            inbox,
            events: Vec::new(),
            requests: VecDeque::new(),
        };
        harness
            .call(
                "agentd.initialize",
                json!({"clientCapabilities": capabilities}),
            )
            .await;
        harness
    }

    /// The service stopped, its state folder changed, and started again.
    async fn restart(&mut self, change: impl FnOnce(&Path)) {
        let _ = self.try_call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
        change(&self.root.path().join("state"));
        (self.child, self.client, self.inbox) = start(self.root.path(), &self.wrapper);
        self.events.clear();
        self.requests.clear();
        self.call(
            "agentd.initialize",
            json!({"clientCapabilities": {"browserToolsV1": false}}),
        )
        .await;
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.try_call(method, params)
            .await
            .unwrap_or_else(|e| panic!("{method} failed: {e}"))
    }

    async fn try_call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        timeout(HANG, async {
            let client = self.client.clone();
            let pending = client.call(method, params);
            tokio::pin!(pending);
            loop {
                tokio::select! {
                    biased;
                    inbound = self.inbox.recv() => {
                        match inbound.expect("agentd inbox open") {
                            RpcInbound::Notification(note) => {
                                if note.method == "session.event" {
                                    self.events.push(note.params["event"].clone());
                                }
                            }
                            RpcInbound::Request(req) => {
                                self.requests.push_back(req);
                            }
                            RpcInbound::ProtocolError(err) => {
                                panic!("rpc protocol error: {err}");
                            }
                        }
                    }
                    result = &mut pending => {
                        return result.map_err(|e| e.to_string());
                    }
                }
            }
        })
        .await
        .expect("rpc call timed out")
    }

    async fn wait_event(&mut self, predicate: impl Fn(&Value) -> bool) -> Value {
        if let Some(pos) = self.events.iter().position(&predicate) {
            return self.events.remove(pos);
        }
        timeout(HANG, async {
            loop {
                match self.inbox.recv().await.expect("agentd inbox open") {
                    RpcInbound::Notification(note) => {
                        if note.method == "session.event" {
                            let ev = note.params["event"].clone();
                            if predicate(&ev) {
                                return ev;
                            }
                            self.events.push(ev);
                        }
                    }
                    RpcInbound::Request(req) => {
                        self.requests.push_back(req);
                    }
                    RpcInbound::ProtocolError(err) => {
                        panic!("rpc protocol error: {err}");
                    }
                }
            }
        })
        .await
        .expect("timed out waiting for session event")
    }

    async fn wait_request(&mut self, method: &str) -> RpcRequest {
        if let Some(pos) = self.requests.iter().position(|r| r.method == method) {
            return self.requests.remove(pos).unwrap();
        }
        timeout(HANG, async {
            loop {
                match self.inbox.recv().await.expect("agentd inbox open") {
                    RpcInbound::Notification(note) => {
                        if note.method == "session.event" {
                            self.events.push(note.params["event"].clone());
                        }
                    }
                    RpcInbound::Request(req) => {
                        if req.method == method {
                            return req;
                        }
                        self.requests.push_back(req);
                    }
                    RpcInbound::ProtocolError(err) => {
                        panic!("rpc protocol error: {err}");
                    }
                }
            }
        })
        .await
        .expect("timed out waiting for request")
    }

    fn sent(&self, method: &str) -> Vec<Value> {
        let path = self.root.path().join("fixture-requests");
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|entry| entry["method"] == method)
            .map(|entry| entry["body"].clone())
            .collect()
    }

    async fn shutdown(mut self) {
        let _ = self.try_call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

#[tokio::test]
async fn antigravity_global_settings_read_write_verify_and_cli_isolation() {
    let mut h = Harness::new("2.34.0").await;

    let config_dir = h.root.path().join(".gemini").join("config");
    let cli_dir = h.root.path().join(".gemini").join("antigravity-cli");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::create_dir_all(&cli_dir).unwrap();
    std::fs::write(
        config_dir.join("config.json"),
        json!({
            "userSettings": {
                "enableTerminalSandbox": false,
                "nonWorkspaceFileAccessPolicy": "AGENT_SETTING_POLICY_ALLOW",
                "sandboxProxy": {
                    "http": {
                        "address": "http://127.0.0.1:8080",
                        "certFile": "/tmp/initial-ca.pem",
                        "username": "proxy-user",
                        "password": "PRIVATE_SERVER_PROXY_PASSWORD"
                    }
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let cli_path = cli_dir.join("settings.json");
    let cli_original = json!({
        "allowNonWorkspaceAccess": true,
        "enableTerminalSandbox": false,
        "useG1Credits": true,
        "queuedMessages": "queue",
        "apiKey": "PRIVATE_CLI_GEMINI_KEY"
    })
    .to_string();
    std::fs::write(&cli_path, &cli_original).unwrap();
    std::fs::write(
        h.root.path().join("fixture-credits"),
        json!([
            {
                "creditType": "GOOGLE_ONE_AI",
                "creditAmount": "1234",
                "minimumCreditAmountForUsage": "25"
            }
        ])
        .to_string(),
    )
    .unwrap();

    // 1. Read global settings + credits + sources.
    let read = h
        .call("agent.settings.read", json!({"agent": "antigravity"}))
        .await;
    let raw_read = serde_json::to_string(&read).unwrap();
    assert!(!raw_read.contains("PRIVATE_SERVER_PROXY_PASSWORD"));
    assert!(!raw_read.contains("PRIVATE_CLI_GEMINI_KEY"));
    assert!(!raw_read.contains("proxy-user"));
    assert_eq!(read["agent"], "antigravity");
    assert_eq!(read["values"]["useAiCredits"], false);
    assert_eq!(
        read["values"]["queuedMessageDeliveryStrategy"],
        "next_invocation"
    );
    assert_eq!(
        read["values"]["sandboxProxy"],
        json!({"address": "http://127.0.0.1:8080", "certFile": "/tmp/initial-ca.pem"})
    );
    assert_eq!(read["credits"]["available"], true);
    assert_eq!(read["credits"]["balance"], 1234);
    assert_eq!(read["credits"]["minimumForUsage"], 25);

    let keys = read["keys"].as_array().unwrap();
    let find_key = |name: &str| keys.iter().find(|k| k["key"] == name).unwrap();
    assert_eq!(find_key("useAiCredits")["writable"], true);
    assert_eq!(find_key("useAiCredits")["cliKey"], "useG1Credits");
    assert_eq!(find_key("queuedMessageDeliveryStrategy")["writable"], true);
    assert_eq!(find_key("sandboxProxy")["writable"], true);
    assert_eq!(find_key("allowNonWorkspaceAccess")["writable"], false);
    assert_eq!(find_key("allowNonWorkspaceAccess")["cliOnly"], true);
    assert_eq!(find_key("enableTerminalSandbox")["writable"], false);

    let sources = read["sources"].as_array().unwrap();
    assert!(
        sources
            .iter()
            .any(|s| s["scope"] == "server_config" && s["writable"] == true)
    );
    let cli_source = sources
        .iter()
        .find(|s| s["scope"] == "cli_settings")
        .unwrap();
    assert_eq!(cli_source["writable"], false);
    assert_eq!(cli_source["values"]["allowNonWorkspaceAccess"], true);
    assert_eq!(cli_source["values"]["useG1Credits"], true);

    // 2. Write each writable key and confirm verified read-back.
    let w1 = h
        .call(
            "agent.settings.set",
            json!({"agent": "antigravity", "key": "useAiCredits", "value": true}),
        )
        .await;
    assert_eq!(w1["verified"], true);
    assert_eq!(w1["previousEffective"], false);
    assert_eq!(w1["effective"], true);
    assert_eq!(w1["settings"]["values"]["useAiCredits"], true);

    let w2 = h
        .call(
            "agent.settings.set",
            json!({
                "agent": "antigravity",
                "key": "queuedMessageDeliveryStrategy",
                "value": "when_idle"
            }),
        )
        .await;
    assert_eq!(w2["verified"], true);
    assert_eq!(w2["previousEffective"], "next_invocation");
    assert_eq!(w2["effective"], "when_idle");

    let w3 = h
        .call(
            "agent.settings.set",
            json!({
                "agent": "antigravity",
                "key": "sandboxProxy",
                "value": {"address": "http://127.0.0.1:9999", "certFile": "/tmp/new-ca.pem"}
            }),
        )
        .await;
    assert_eq!(w3["verified"], true);
    assert_eq!(
        w3["effective"],
        json!({"address": "http://127.0.0.1:9999", "certFile": "/tmp/new-ca.pem"})
    );

    // Clear sandboxProxy with null and verify it disappears from effective values.
    let w4 = h
        .call(
            "agent.settings.set",
            json!({"agent": "antigravity", "key": "sandboxProxy", "value": null}),
        )
        .await;
    assert_eq!(w4["verified"], true);
    assert!(w4.get("effective").is_none());
    assert!(w4["settings"]["values"].get("sandboxProxy").is_none());

    // 3. Refuse CLI-only / preset-overridden keys without touching CLI settings file.
    let err_non_ws = h
        .try_call(
            "agent.settings.set",
            json!({"agent": "antigravity", "key": "allowNonWorkspaceAccess", "value": true}),
        )
        .await
        .unwrap_err();
    assert!(err_non_ws.contains("read-only") && err_non_ws.contains("CLI-only"));
    let err_sandbox = h
        .try_call(
            "agent.settings.set",
            json!({"agent": "antigravity", "key": "enableTerminalSandbox", "value": false}),
        )
        .await
        .unwrap_err();
    assert!(err_sandbox.contains("read-only"));
    assert_eq!(std::fs::read_to_string(&cli_path).unwrap(), cli_original);

    // 4. Read-back verification catches a silent server drop (e.g. older server).
    std::fs::write(h.root.path().join("fixture-drop-jetbox-write"), "").unwrap();
    let drop_err = h
        .try_call(
            "agent.settings.set",
            json!({"agent": "antigravity", "key": "useAiCredits", "value": false}),
        )
        .await
        .unwrap_err();
    assert!(drop_err.contains("did not match"));

    h.shutdown().await;
}

#[tokio::test]
async fn antigravity_settings_affect_turns_steering_and_credits_command() {
    let mut h = Harness::new("2.34.0").await;
    let workspace = h.root.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();

    let created = h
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
    let session_id = created["snapshot"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let commands = created["snapshot"]["commands"].as_array().unwrap();
    assert!(
        commands
            .iter()
            .any(|c| c["name"] == "config" && c["action"]["type"] == "manage_agent_settings")
    );
    assert!(
        commands
            .iter()
            .any(|c| c["name"] == "credits" && c["action"]["type"] == "show_usage")
    );

    // 1. /credits with no availableCredits reports "Not reported" (never 0) and sends 0 model calls.
    h.call(
        "turn.start",
        json!({"sessionId": session_id, "prompt": "/credits"}),
    )
    .await;
    let out1 = h
        .wait_event(|ev| ev["event"]["type"] == "command_output")
        .await["event"]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    h.wait_event(|ev| ev["event"]["type"] == "turn_completed")
        .await;
    assert!(out1.contains("Google One AI credits | Not reported"));
    assert!(out1.contains("useAiCredits`) | Off"));
    assert!(h.sent("SendUserCascadeMessage").is_empty());

    // 2. Enable useAiCredits and populate fixture-credits, then re-run /credits.
    std::fs::write(
        h.root.path().join("fixture-credits"),
        json!([{"creditType": "GOOGLE_ONE_AI", "creditAmount": "500"}]).to_string(),
    )
    .unwrap();
    h.call(
        "agent.settings.set",
        json!({"agent": "antigravity", "key": "useAiCredits", "value": true}),
    )
    .await;
    h.call(
        "agent.settings.set",
        json!({
            "agent": "antigravity",
            "key": "queuedMessageDeliveryStrategy",
            "value": "when_idle"
        }),
    )
    .await;
    h.call(
        "turn.start",
        json!({"sessionId": session_id, "prompt": "/credits"}),
    )
    .await;
    let out2 = h
        .wait_event(|ev| ev["event"]["type"] == "command_output")
        .await["event"]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    h.wait_event(|ev| ev["event"]["type"] == "turn_completed")
        .await;
    assert!(out2.contains("Google One AI credits | 500"));
    assert!(out2.contains("useAiCredits`) | On"));

    // 3. Normal turn forwards cascadeConfig.plannerConfig.useAiCredits = true,
    //    and steering while running uses MESSAGE_DELIVERY_STRATEGY_WHEN_IDLE.
    let started = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "wait for cancel"}),
        )
        .await;
    let turn_id = started["turnId"].as_str().unwrap().to_owned();
    h.wait_event(|ev| ev["turnId"] == turn_id && ev["event"]["type"] == "turn_started")
        .await;

    let sent_before_steer = h.sent("SendUserCascadeMessage");
    assert_eq!(sent_before_steer.len(), 1);
    assert_eq!(
        sent_before_steer[0]["cascadeConfig"]["plannerConfig"]["useAiCredits"],
        true
    );

    let steered = h
        .call(
            "turn.steer",
            json!({
                "sessionId": session_id,
                "turnId": turn_id,
                "prompt": "follow up later"
            }),
        )
        .await;
    assert_eq!(steered["accepted"], true);
    let sent_after_steer = h.sent("SendUserCascadeMessage");
    assert_eq!(sent_after_steer.len(), 2);
    assert_eq!(
        sent_after_steer[1]["deliveryStrategy"],
        "MESSAGE_DELIVERY_STRATEGY_WHEN_IDLE"
    );
    assert_eq!(
        sent_after_steer[1]["cascadeConfig"]["plannerConfig"]["useAiCredits"],
        true
    );

    h.wait_event(|ev| ev["turnId"] == turn_id && ev["event"]["type"] == "turn_completed")
        .await;

    h.shutdown().await;
}

#[tokio::test]
async fn antigravity_feedback_previews_full_payload_and_requires_confirmation() {
    let mut h = Harness::new("2.34.0").await;
    let workspace = h.root.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();

    let created = h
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
    let session_id = created["snapshot"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let commands = created["snapshot"]["commands"].as_array().unwrap();
    assert!(commands.iter().any(|c| c["name"] == "feedback"));

    let feedback_starts_path = h.root.path().join("fixture-feedback-starts");
    let feedback_starts = || {
        std::fs::read_to_string(&feedback_starts_path)
            .unwrap_or_default()
            .lines()
            .count()
    };

    // 1. Cancel on Step 1 (input.request): sends nothing and spawns no feedback helper.
    let t1 = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "/feedback"}),
        )
        .await["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    let form1 = h.wait_request("input.request").await;
    assert_eq!(form1.params["title"], "Prepare feedback for Google");
    h.client
        .respond_success(form1.id, json!({"action": "cancel", "values": {}}))
        .await
        .unwrap();
    let out1 = h
        .wait_event(|ev| ev["turnId"] == t1 && ev["event"]["type"] == "command_output")
        .await["event"]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(out1, "Not sent.");
    let done1 = h
        .wait_event(|ev| ev["turnId"] == t1 && ev["event"]["type"] == "turn_completed")
        .await;
    assert_eq!(done1["event"]["status"], "cancelled");
    assert!(h.sent("RecordAnalyticsEvent").is_empty());
    assert_eq!(feedback_starts(), 0);

    // 2. Complete Step 1 with context + diagnostics, inspect full Step 2 preview,
    //    then decline on Step 2: still sends nothing and spawns no feedback helper.
    let t2 = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "/feedback"}),
        )
        .await["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    let form2 = h.wait_request("input.request").await;
    h.client
        .respond_success(
            form2.id,
            json!({
                "action": "accept",
                "values": {
                    "category": "code_broken",
                    "comment": "Wrong import generated",
                    "include_context": true,
                    "include_logs": true
                }
            }),
        )
        .await
        .unwrap();
    let preview_req2 = h.wait_request("approval.request").await;
    assert_eq!(
        preview_req2.params["title"],
        "Review and send feedback to Google?"
    );
    let preview2 = preview_req2.params["detail"]["tool"]["input"]["text"]
        .as_str()
        .unwrap();
    assert!(
        preview_req2.params["detail"]["tool"]["input"]
            .get("omittedBytes")
            .is_none()
    );
    assert!(preview2.contains("RecordAnalyticsEvent"));
    assert!(preview2.contains("agent_response_negative_feedback_submitted"));
    assert!(preview2.contains("Wrong import generated"));
    assert!(preview2.contains("Starting language server process"));
    assert!(preview2.contains("[redacted sensitive line]"));
    assert!(!preview2.contains("SECRET_TEST_CSRF"));
    assert!(h.sent("RecordAnalyticsEvent").is_empty());
    assert_eq!(feedback_starts(), 0);

    h.client
        .respond_success(preview_req2.id, json!({"optionId": "feedback_cancel"}))
        .await
        .unwrap();
    let out2 = h
        .wait_event(|ev| ev["turnId"] == t2 && ev["event"]["type"] == "command_output")
        .await["event"]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(out2, "Not sent.");
    h.wait_event(|ev| ev["turnId"] == t2 && ev["event"]["type"] == "turn_completed")
        .await;
    assert!(h.sent("RecordAnalyticsEvent").is_empty());
    assert_eq!(feedback_starts(), 0);

    // 3. Trailing words after /feedback, confirm Step 2: sends exact previewed payload
    //    through a one-shot telemetry-enabled helper and cleans up its app_data_dir.
    let t3 = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "/feedback stuck repeating tool"}),
        )
        .await["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    let form3 = h.wait_request("input.request").await;
    h.client
        .respond_success(
            form3.id,
            json!({
                "action": "accept",
                "values": {
                    "category": "repeated",
                    "comment": "Happened twice",
                    "include_context": true,
                    "include_logs": false
                }
            }),
        )
        .await
        .unwrap();
    let preview_req3 = h.wait_request("approval.request").await;
    let preview3 = preview_req3.params["detail"]["tool"]["input"]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        preview_req3.params["detail"]["tool"]["input"]
            .get("omittedBytes")
            .is_none()
    );
    assert!(preview3.contains("stuck repeating tool\\n\\nHappened twice"));
    assert!(preview3.contains("Diagnostics: not included."));
    assert!(h.sent("RecordAnalyticsEvent").is_empty());

    h.client
        .respond_success(preview_req3.id, json!({"optionId": "feedback_send"}))
        .await
        .unwrap();
    let out3 = h
        .wait_event(|ev| ev["turnId"] == t3 && ev["event"]["type"] == "command_output")
        .await["event"]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(out3.contains("Sent feedback to Google via Antigravity"));
    assert!(out3.contains("agent_response_negative_feedback_submitted"));
    let done3 = h
        .wait_event(|ev| ev["turnId"] == t3 && ev["event"]["type"] == "turn_completed")
        .await;
    assert_eq!(done3["event"]["status"], "completed");

    assert_eq!(feedback_starts(), 1);
    let sent_fb = h.sent("RecordAnalyticsEvent");
    assert_eq!(sent_fb.len(), 1);
    let sent_pretty = serde_json::to_string_pretty(&sent_fb[0]).unwrap();
    assert!(
        preview3.contains(&sent_pretty),
        "actual sent RecordAnalyticsEvent must match the Step 2 preview verbatim"
    );
    assert_eq!(
        sent_fb[0]["events"][0]["extra"]["feedbackText"],
        "stuck repeating tool\n\nHappened twice"
    );
    assert!(
        sent_fb[0]["events"][0]["extra"]
            .get("diagnosticsExcerpt")
            .is_none()
    );
    assert!(
        !h.root
            .path()
            .join(".gemini/antigravity-synchord-feedback")
            .exists()
    );

    h.shutdown().await;
}

#[tokio::test]
async fn antigravity_artifact_review_lists_reads_annotates_lines_and_applies_policy() {
    let mut h = Harness::new("2.34.0").await;
    let workspace = h.root.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();

    // 1. artifactReviewMode setting persists via JetboxWriteState and verifies read-back.
    let initial = h
        .call("agent.settings.read", json!({"agent": "antigravity"}))
        .await;
    assert_eq!(initial["values"]["artifactReviewMode"], "agent-decides");
    let written = h
        .call(
            "agent.settings.set",
            json!({
                "agent": "antigravity",
                "key": "artifactReviewMode",
                "value": "asks-for-review"
            }),
        )
        .await;
    assert_eq!(written["verified"], true);
    assert_eq!(written["effective"], "asks-for-review");

    let created = h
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
    let session_id = created["snapshot"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let commands = created["snapshot"]["commands"].as_array().unwrap();
    assert!(
        commands
            .iter()
            .any(|c| c["name"] == "artifact" && c["action"]["type"] == "review_artifacts")
    );

    // 2. Produce a plan artifact and verify cascadeConfig carries ARTIFACT_REVIEW_MODE_ALWAYS.
    let t1 = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "write plan"}),
        )
        .await["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    h.wait_event(|ev| ev["turnId"] == t1 && ev["event"]["type"] == "turn_completed")
        .await;

    let sent_after_plan = h.sent("SendUserCascadeMessage");
    assert_eq!(sent_after_plan.len(), 1);
    assert_eq!(
        sent_after_plan[0]["cascadeConfig"]["plannerConfig"]["toolConfig"]["notifyUser"]["artifactReviewMode"],
        "ARTIFACT_REVIEW_MODE_ALWAYS"
    );

    // 3. List artifacts, read the plan with line count, and verify out-of-brain URIs are refused.
    let listed = h
        .call(
            "session.artifacts.list",
            json!({"sessionId": session_id, "includeContent": false}),
        )
        .await;
    assert_eq!(listed["reviewPolicy"], "asks-for-review");
    let artifacts = listed["artifacts"].as_array().unwrap();
    assert_eq!(artifacts.len(), 1);
    assert_eq!(artifacts[0]["name"], "fixture_plan.md");
    assert_eq!(artifacts[0]["kind"], "implementation_plan");
    assert_eq!(artifacts[0]["requestFeedback"], true);
    assert_eq!(artifacts[0]["lineCount"], 5);
    assert!(artifacts[0].get("content").is_none());
    let plan_uri = artifacts[0]["uri"].as_str().unwrap().to_owned();

    let read = h
        .call(
            "session.artifacts.read",
            json!({"sessionId": session_id, "uri": plan_uri}),
        )
        .await;
    assert!(
        read["artifact"]["content"]
            .as_str()
            .unwrap()
            .contains("Add `notes.txt`.")
    );
    let outside = h.root.path().join("outside.md");
    std::fs::write(&outside, "secret").unwrap();
    let bad_uri = format!("file://{}", outside.display());
    assert!(
        h.try_call(
            "session.artifacts.read",
            json!({"sessionId": session_id, "uri": bad_uri}),
        )
        .await
        .is_err()
    );

    // 4. Submit line-level comment + request_changes decision -> sends native artifactComments.
    let reviewed = h
        .call(
            "session.artifacts.review",
            json!({
                "sessionId": session_id,
                "decision": "request_changes",
                "comments": [{
                    "artifactUri": plan_uri,
                    "startLine": 3,
                    "endLine": 3,
                    "comment": "Use notes.md instead of notes.txt"
                }]
            }),
        )
        .await;
    assert_eq!(reviewed["commentCount"], 1);
    let t2 = reviewed["turnId"].as_str().unwrap().to_owned();
    h.wait_event(|ev| ev["turnId"] == t2 && ev["event"]["type"] == "turn_completed")
        .await;

    let sent_after_review = h.sent("SendUserCascadeMessage");
    assert_eq!(sent_after_review.len(), 2);
    assert_eq!(sent_after_review[1]["items"], json!([]));
    let comment = &sent_after_review[1]["artifactComments"][0];
    assert_eq!(comment["artifactUri"], plan_uri);
    assert_eq!(
        comment["approvalStatus"],
        "ARTIFACT_APPROVAL_STATUS_REQUESTED_CHANGES"
    );
    assert_eq!(comment["comment"], "Use notes.md instead of notes.txt");
    let sel = &comment["selections"]["selections"][0]["textSelection"];
    assert_eq!(sel["content"], "Add `notes.txt`.");
    assert_eq!(sel["startLine"], 3);
    assert_eq!(sel["endLine"], 3);

    // 5. Approve artifact at full-file level.
    let approved = h
        .call(
            "session.artifacts.review",
            json!({
                "sessionId": session_id,
                "decision": "approve",
                "artifactUris": [plan_uri]
            }),
        )
        .await;
    let t3 = approved["turnId"].as_str().unwrap().to_owned();
    h.wait_event(|ev| ev["turnId"] == t3 && ev["event"]["type"] == "turn_completed")
        .await;
    let sent_after_approve = h.sent("SendUserCascadeMessage");
    assert_eq!(sent_after_approve.len(), 3);
    let app_comment = &sent_after_approve[2]["artifactComments"][0];
    assert_eq!(app_comment["fullFile"], json!({}));
    assert_eq!(
        app_comment["approvalStatus"],
        "ARTIFACT_APPROVAL_STATUS_APPROVED"
    );

    h.shutdown().await;
}

#[tokio::test]
async fn antigravity_mentions_list_candidates_enforce_size_limits_and_send_items() {
    let mut h = Harness::new("2.34.0").await;
    let workspace = h.root.path().join("workspace");
    let rules_dir = workspace.join(".agent/rules");
    std::fs::create_dir_all(&rules_dir).unwrap();
    let rule_file = rules_dir.join("style.md");
    std::fs::write(
        &rule_file,
        "---\ntrigger: manual\ndescription: Code style guidelines\n---\nAlways format.\n",
    )
    .unwrap();

    // Seed MCP server with tools, MCP resources/prompts, and terminals.
    let cfg_dir = h.root.path().join(".gemini/config");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::write(
        cfg_dir.join("mcp_config.json"),
        json!({"mcpServers": {"demo-tools": {"command": "echo"}}}).to_string(),
    )
    .unwrap();
    std::fs::write(
        h.root.path().join("fixture-terminals.json"),
        json!([{"processId": "term-42", "name": "bash", "lastCommand": "cargo test"}]).to_string(),
    )
    .unwrap();
    std::fs::write(
        h.root.path().join("fixture-mcp-resources.json"),
        json!([{"uri": "mcp://demo/spec", "name": "spec", "serverName": "demo-tools", "description": "API spec", "mimeType": "text/markdown"}]).to_string(),
    )
    .unwrap();
    std::fs::write(
        h.root.path().join("fixture-mcp-prompts.json"),
        json!([{"serverName": "demo-tools", "name": "review_pr", "description": "Review a PR"}])
            .to_string(),
    )
    .unwrap();

    // Create two past conversations (one small, one oversized) and one active conversation.
    let _small_sess = h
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
    let small_native = h.sent("StartCascade").last().unwrap()["cascadeId"]
        .as_str()
        .unwrap()
        .to_owned();
    let small_logs = h.root.path().join(format!(
        ".gemini/antigravity-synchord/brain/{small_native}/.system_generated/logs"
    ));
    std::fs::create_dir_all(&small_logs).unwrap();
    std::fs::write(small_logs.join("transcript.jsonl"), "x".repeat(2048)).unwrap();

    let _huge_sess = h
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
    let huge_native = h.sent("StartCascade").last().unwrap()["cascadeId"]
        .as_str()
        .unwrap()
        .to_owned();
    let huge_logs = h.root.path().join(format!(
        ".gemini/antigravity-synchord/brain/{huge_native}/.system_generated/logs"
    ));
    std::fs::create_dir_all(&huge_logs).unwrap();
    std::fs::write(huge_logs.join("transcript.jsonl"), "y".repeat(600 * 1024)).unwrap();

    let active = h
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
    let session_id = active["snapshot"]["sessionId"].as_str().unwrap().to_owned();

    // 1. List all @ candidates and verify kinds, sizes, and oversized flag.
    let listed = h
        .call("session.mentions.list", json!({"sessionId": session_id}))
        .await;
    assert_eq!(listed["conversationWarnBytes"], 128 * 1024);
    assert_eq!(listed["conversationMaxBytes"], 512 * 1024);
    assert_eq!(listed["terminalMaxBytes"], 32 * 1024);
    let cands = listed["candidates"].as_array().unwrap();

    let small_cand = cands
        .iter()
        .find(|c| c["kind"] == "conversation" && c["id"] == small_native)
        .expect("small past conversation listed");
    assert_eq!(small_cand["sizeBytes"], 2048);
    assert_eq!(small_cand["estimatedTokens"], 512);
    assert_eq!(small_cand["oversized"], false);

    let huge_cand = cands
        .iter()
        .find(|c| c["kind"] == "conversation" && c["id"] == huge_native)
        .expect("huge past conversation listed");
    assert_eq!(huge_cand["oversized"], true);
    assert!(
        huge_cand["sizeWarning"]
            .as_str()
            .unwrap()
            .contains("Too large to attach")
    );

    assert!(
        cands
            .iter()
            .any(|c| c["kind"] == "terminal" && c["id"] == "term-42")
    );
    let rule_cand = cands
        .iter()
        .find(|c| c["kind"] == "rule" && c["label"] == "style.md")
        .expect("rule listed");
    let rule_uri = rule_cand["id"].as_str().unwrap().to_owned();
    assert!(
        cands
            .iter()
            .any(|c| c["kind"] == "mcp_tool" && c["id"] == "demo-tools/probe_echo")
    );
    assert!(
        cands
            .iter()
            .any(|c| c["kind"] == "mcp_resource" && c["id"] == "mcp://demo/spec")
    );
    assert!(
        cands
            .iter()
            .any(|c| c["kind"] == "mcp_prompt" && c["id"] == "demo-tools/review_pr")
    );

    // 2. Oversized past conversation is refused with clear limit message before any RPC send.
    let err_huge = h
        .try_call(
            "turn.start",
            json!({
                "sessionId": session_id,
                "prompt": "Check this",
                "mentions": [{"kind": "conversation", "id": huge_native}]
            }),
        )
        .await
        .unwrap_err();
    assert!(err_huge.contains("too large") && err_huge.contains("512 KiB"));

    // 3. Unknown / non-workspace rule URI is refused.
    let err_rule = h
        .try_call(
            "turn.start",
            json!({
                "sessionId": session_id,
                "prompt": "Check rule",
                "mentions": [{"kind": "rule", "rulePath": "file:///etc/passwd", "ruleName": "passwd"}]
            }),
        )
        .await
        .unwrap_err();
    assert!(err_rule.contains("not an active rule"));

    // 4. Send a turn with valid conversation + terminal + rule + MCP resource + MCP prompt + MCP tool.
    let started = h
        .call(
            "turn.start",
            json!({
                "sessionId": session_id,
                "prompt": "Use these references",
                "mentions": [
                    {"kind": "conversation", "id": small_native, "title": "Prior thread"},
                    {"kind": "terminal", "processId": "term-42", "name": "bash", "lastCommand": "cargo test", "selectionContent": "ok 12"},
                    {"kind": "rule", "rulePath": rule_uri, "ruleName": "style.md", "description": "Code style guidelines"},
                    {"kind": "mcp_resource", "uri": "mcp://demo/spec", "name": "spec", "serverName": "demo-tools", "mimeType": "text/markdown"},
                    {"kind": "mcp_prompt", "serverName": "demo-tools", "name": "review_pr", "description": "Review a PR"},
                    {"kind": "mcp_tool", "serverName": "demo-tools", "toolName": "probe_echo", "description": "Echo"}
                ]
            }),
        )
        .await;
    let turn_id = started["turnId"].as_str().unwrap().to_owned();
    let started_ev = h
        .wait_event(|ev| ev["turnId"] == turn_id && ev["event"]["type"] == "turn_started")
        .await;
    let recorded_mentions = started_ev["event"]["mentions"]
        .as_array()
        .expect("live turn_started carries recorded mentions");
    assert_eq!(recorded_mentions.len(), 6);
    assert_eq!(
        recorded_mentions[0],
        json!({"kind": "conversation", "id": small_native, "label": "Prior thread"})
    );
    assert_eq!(
        recorded_mentions[1],
        json!({"kind": "terminal", "id": "term-42", "label": "bash", "description": "cargo test", "selectionBytes": 5})
    );
    assert!(
        !serde_json::to_string(&recorded_mentions[1])
            .unwrap()
            .contains("ok 12"),
        "terminal selection body must be summarized by byte count, not duplicated into the journal"
    );
    assert_eq!(
        recorded_mentions[2],
        json!({"kind": "rule", "id": rule_uri, "label": "style.md", "description": "Code style guidelines"})
    );
    assert_eq!(
        recorded_mentions[3],
        json!({"kind": "mcp_resource", "id": "mcp://demo/spec", "label": "spec", "serverName": "demo-tools", "mimeType": "text/markdown"})
    );
    assert_eq!(
        recorded_mentions[4],
        json!({"kind": "mcp_prompt", "id": "demo-tools/review_pr", "label": "review_pr", "description": "Review a PR", "serverName": "demo-tools"})
    );
    assert_eq!(
        recorded_mentions[5],
        json!({"kind": "mcp_tool", "id": "demo-tools/probe_echo", "label": "probe_echo", "description": "Echo", "serverName": "demo-tools"})
    );

    h.wait_event(|ev| ev["turnId"] == turn_id && ev["event"]["type"] == "turn_completed")
        .await;

    let sent = h.sent("SendUserCascadeMessage");
    assert_eq!(sent.len(), 1);
    let items = sent[0]["items"].as_array().unwrap();
    assert_eq!(items.len(), 7);
    assert_eq!(items[0]["item"]["conversation"]["id"], small_native);
    assert_eq!(items[0]["item"]["conversation"]["source"], "hub");
    assert_eq!(items[1]["item"]["terminal"]["processId"], "term-42");
    assert_eq!(items[1]["item"]["terminal"]["selectionContent"], "ok 12");
    assert_eq!(items[2]["item"]["rule"]["rulePath"], rule_uri);
    assert_eq!(items[3]["item"]["mcpResource"]["uri"], "mcp://demo/spec");
    assert_eq!(items[4]["item"]["mcpPrompt"]["name"], "review_pr");
    assert!(
        items[5]["text"]
            .as_str()
            .unwrap()
            .contains("demo-tools/probe_echo")
    );
    assert_eq!(items[6]["text"], "Use these references");

    // 5. A plain turn without mentions omits the `mentions` key from `turn_started`.
    let plain_turn = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "Plain follow-up"}),
        )
        .await["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    let plain_started = h
        .wait_event(|ev| ev["turnId"] == plain_turn && ev["event"]["type"] == "turn_started")
        .await;
    assert!(plain_started["event"].get("mentions").is_none());
    h.wait_event(|ev| ev["turnId"] == plain_turn && ev["event"]["type"] == "turn_completed")
        .await;

    // 6. Export renders the recorded mentions on the user message.
    let exported = h
        .call(
            "session.export",
            json!({"sessionId": session_id, "destination": {"type": "text"}}),
        )
        .await;
    let markdown = exported["markdown"].as_str().unwrap();
    assert!(markdown.contains("- Mention — @Prior thread (conversation)"));
    assert!(markdown.contains("- Mention — @bash (terminal)"));
    assert!(markdown.contains("- Mention — @probe_echo (MCP tool, demo-tools)"));

    // 7. Close the conversation and verify passive read AND reopen both return
    //    the recorded mentions on `turn_started`.
    h.call("session.close", json!({"sessionId": session_id}))
        .await;

    let passive = h
        .call(
            "session.events",
            json!({"sessionId": session_id, "afterSeq": 0}),
        )
        .await;
    let passive_started = passive["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|ev| ev["turnId"] == turn_id && ev["event"]["type"] == "turn_started")
        .expect("passive session.events contains turn_started");
    assert_eq!(
        passive_started["event"]["mentions"],
        Value::Array(recorded_mentions.clone())
    );

    h.call("session.open", json!({"sessionId": session_id}))
        .await;
    let reopened = h
        .call(
            "session.events",
            json!({"sessionId": session_id, "afterSeq": 0}),
        )
        .await;
    let reopened_started = reopened["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|ev| ev["turnId"] == turn_id && ev["event"]["type"] == "turn_started")
        .expect("reopened session.events contains turn_started");
    assert_eq!(
        reopened_started["event"]["mentions"],
        Value::Array(recorded_mentions.clone())
    );

    h.shutdown().await;
}

#[tokio::test]
async fn antigravity_mentions_enqueue_edit_rollback_and_drain_into_next_turn() {
    let mut h = Harness::new("2.34.0").await;
    let workspace = h.root.path().join("workspace");
    let rules_dir = workspace.join(".agent/rules");
    std::fs::create_dir_all(&rules_dir).unwrap();
    let rule_file = rules_dir.join("style.md");
    std::fs::write(
        &rule_file,
        "---\ntrigger: manual\ndescription: Code style guidelines\n---\nAlways format.\n",
    )
    .unwrap();
    let rule_uri = format!("file://{}", rule_file.display());

    // Create a small past conversation and an oversized one.
    let _small = h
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
    let small_native = h.sent("StartCascade").last().unwrap()["cascadeId"]
        .as_str()
        .unwrap()
        .to_owned();
    let small_transcript = h.root.path().join(format!(
        ".gemini/antigravity-synchord/brain/{small_native}/.system_generated/logs/transcript.jsonl"
    ));
    std::fs::create_dir_all(small_transcript.parent().unwrap()).unwrap();
    std::fs::write(&small_transcript, "x".repeat(2048)).unwrap();

    let _huge = h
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
    let huge_native = h.sent("StartCascade").last().unwrap()["cascadeId"]
        .as_str()
        .unwrap()
        .to_owned();
    let huge_transcript = h.root.path().join(format!(
        ".gemini/antigravity-synchord/brain/{huge_native}/.system_generated/logs/transcript.jsonl"
    ));
    std::fs::create_dir_all(huge_transcript.parent().unwrap()).unwrap();
    std::fs::write(&huge_transcript, "y".repeat(600 * 1024)).unwrap();

    let active = h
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
    let session_id = active["snapshot"]["sessionId"].as_str().unwrap().to_owned();

    // Start a turn that stays running so follow-ups queue behind it.
    let running_turn = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "wait for cancel"}),
        )
        .await["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    h.wait_event(|ev| ev["turnId"] == running_turn && ev["event"]["type"] == "turn_started")
        .await;

    // 1. Enqueue validation catches oversized conversation, unknown rule, and shell command.
    let err_huge = h
        .try_call(
            "turn.enqueue",
            json!({
                "sessionId": session_id,
                "prompt": "Later",
                "mentions": [{"kind": "conversation", "id": huge_native}]
            }),
        )
        .await
        .unwrap_err();
    assert!(err_huge.contains("too large") && err_huge.contains("512 KiB"));

    let err_rule = h
        .try_call(
            "turn.enqueue",
            json!({
                "sessionId": session_id,
                "prompt": "Later",
                "mentions": [{"kind": "rule", "rulePath": "file:///etc/passwd", "ruleName": "passwd"}]
            }),
        )
        .await
        .unwrap_err();
    assert!(err_rule.contains("not an active rule"));

    let err_shell = h
        .try_call(
            "turn.enqueue",
            json!({
                "sessionId": session_id,
                "prompt": "!echo hi",
                "mentions": [{"kind": "conversation", "id": small_native}]
            }),
        )
        .await
        .unwrap_err();
    assert!(err_shell.contains("Shell commands take no @ context mentions"));

    // 2. Enqueue a message carrying structured @ mentions (including terminal selection).
    let enqueued = h
        .call(
            "turn.enqueue",
            json!({
                "sessionId": session_id,
                "prompt": "Follow up with context",
                "mentions": [
                    {"kind": "conversation", "id": small_native, "title": "Prior thread"},
                    {"kind": "terminal", "processId": "term-7", "name": "bash", "lastCommand": "cargo check", "selectionContent": "QUEUED_TERM_LINE"},
                    {"kind": "rule", "rulePath": rule_uri, "ruleName": "style.md", "description": "Code style guidelines"},
                    {"kind": "mcp_tool", "serverName": "demo-tools", "toolName": "probe_echo", "description": "Echo"}
                ]
            }),
        )
        .await;
    let queued = enqueued["queued"].as_array().unwrap();
    assert_eq!(queued.len(), 1);
    let queued_id = queued[0]["id"].as_str().unwrap().to_owned();
    let queued_mentions = queued[0]["mentions"].as_array().unwrap();
    assert_eq!(queued_mentions.len(), 4);
    assert_eq!(queued_mentions[0]["summary"]["label"], "Prior thread");
    assert_eq!(queued_mentions[1]["summary"]["selectionBytes"], 16);
    assert!(
        !serde_json::to_string(&queued_mentions[1])
            .unwrap()
            .contains("QUEUED_TERM_LINE")
    );

    // Durable state.json keeps only bounded summaries, never terminal selection bodies.
    let state_json = std::fs::read_to_string(h.root.path().join("state/state.json")).unwrap();
    assert!(!state_json.contains("QUEUED_TERM_LINE"));
    assert!(state_json.contains("Prior thread"));

    // 3. Editing prompt text alone preserves queued mentions, and refuses shell/local commands.
    let err_edit_shell = h
        .try_call(
            "turn.editQueued",
            json!({
                "sessionId": session_id,
                "queuedId": queued_id,
                "prompt": "!echo oops"
            }),
        )
        .await
        .unwrap_err();
    assert!(err_edit_shell.contains("Shell commands take no @ context mentions"));

    let edited_text = h
        .call(
            "turn.editQueued",
            json!({
                "sessionId": session_id,
                "queuedId": queued_id,
                "prompt": "Follow up edited"
            }),
        )
        .await;
    assert_eq!(edited_text["queued"][0]["prompt"], "Follow up edited");
    assert_eq!(
        edited_text["queued"][0]["mentions"]
            .as_array()
            .unwrap()
            .len(),
        4
    );

    // Editing with an explicit mentions array replaces them.
    let edited_mentions = h
        .call(
            "turn.editQueued",
            json!({
                "sessionId": session_id,
                "queuedId": queued_id,
                "prompt": "Follow up edited",
                "mentions": [
                    {"kind": "conversation", "id": small_native, "title": "Prior thread"},
                    {"kind": "terminal", "processId": "term-7", "name": "bash", "lastCommand": "cargo check", "selectionContent": "EDITED_TERM_LINE"}
                ]
            }),
        )
        .await;
    assert_eq!(
        edited_mentions["queued"][0]["mentions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // Enqueue a second item and unqueue it to confirm its files are cleaned up.
    let second = h
        .call(
            "turn.enqueue",
            json!({
                "sessionId": session_id,
                "prompt": "Discard me",
                "mentions": [{"kind": "mcp_tool", "serverName": "demo-tools", "toolName": "probe_echo"}]
            }),
        )
        .await;
    let second_id = second["queued"][1]["id"].as_str().unwrap().to_owned();
    let after_unqueue = h
        .call(
            "turn.unqueue",
            json!({"sessionId": session_id, "queuedId": second_id}),
        )
        .await;
    assert_eq!(after_unqueue["queued"].as_array().unwrap().len(), 1);

    // Cancel the running turn so the queue can drain.
    h.call(
        "turn.cancel",
        json!({"sessionId": session_id, "turnId": running_turn}),
    )
    .await;
    h.wait_event(|ev| ev["turnId"] == running_turn && ev["event"]["type"] == "turn_completed")
        .await;

    // 4. If a referenced conversation grows oversized before drain, startNextQueued
    //    fails and restores the queued entry with its mentions intact.
    std::fs::write(&small_transcript, "z".repeat(600 * 1024)).unwrap();
    let drain_err = h
        .try_call("turn.startNextQueued", json!({"sessionId": session_id}))
        .await
        .unwrap_err();
    assert!(drain_err.contains("too large") && drain_err.contains("512 KiB"));

    let state_after_fail = h.call("state.snapshot", json!({})).await;
    let restored = state_after_fail["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["sessionId"] == session_id)
        .unwrap()["queuedPrompts"]
        .as_array()
        .unwrap();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0]["id"], queued_id);
    assert_eq!(restored[0]["mentions"].as_array().unwrap().len(), 2);

    // 5. Once the referenced conversation is within bounds again, startNextQueued
    //    delivers the full mention payloads, records summaries on turn_started,
    //    cleans up queued-mentions files, and survives reopen.
    std::fs::write(&small_transcript, "x".repeat(2048)).unwrap();
    let drained = h
        .call("turn.startNextQueued", json!({"sessionId": session_id}))
        .await;
    let drained_turn = drained["turnId"].as_str().unwrap().to_owned();
    assert!(drained["queued"].as_array().unwrap().is_empty());

    let started_ev = h
        .wait_event(|ev| ev["turnId"] == drained_turn && ev["event"]["type"] == "turn_started")
        .await;
    let recorded = started_ev["event"]["mentions"].as_array().unwrap();
    assert_eq!(recorded.len(), 2);
    assert_eq!(
        recorded[0],
        json!({"kind": "conversation", "id": small_native, "label": "Prior thread"})
    );
    assert_eq!(
        recorded[1],
        json!({"kind": "terminal", "id": "term-7", "label": "bash", "description": "cargo check", "selectionBytes": 16})
    );
    h.wait_event(|ev| ev["turnId"] == drained_turn && ev["event"]["type"] == "turn_completed")
        .await;

    let sent = h.sent("SendUserCascadeMessage");
    assert_eq!(sent.len(), 2);
    let items = sent[1]["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(items[0]["item"]["conversation"]["id"], small_native);
    assert_eq!(items[1]["item"]["terminal"]["processId"], "term-7");
    assert_eq!(
        items[1]["item"]["terminal"]["selectionContent"],
        "EDITED_TERM_LINE"
    );
    assert_eq!(items[2]["text"], "Follow up edited");

    // Queued mention files were released after start.
    let queued_mentions_root = h.root.path().join("state/queued-mentions");
    let remaining_files: usize = std::fs::read_dir(&queued_mentions_root)
        .unwrap()
        .filter_map(Result::ok)
        .flat_map(|dir| std::fs::read_dir(dir.path()).ok().into_iter().flatten())
        .count();
    assert_eq!(remaining_files, 0);

    // Close and reopen: recorded mentions remain readable on the drained turn.
    h.call("session.close", json!({"sessionId": session_id}))
        .await;
    h.call("session.open", json!({"sessionId": session_id}))
        .await;
    let events = h
        .call(
            "session.events",
            json!({"sessionId": session_id, "afterSeq": 0}),
        )
        .await;
    let replayed = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|ev| ev["turnId"] == drained_turn && ev["event"]["type"] == "turn_started")
        .unwrap();
    assert_eq!(
        replayed["event"]["mentions"],
        Value::Array(recorded.clone())
    );

    h.shutdown().await;
}

#[tokio::test]
async fn antigravity_mentions_steer_live_and_steer_queued_record_and_reopen() {
    let mut h = Harness::new("2.34.0").await;
    let workspace = h.root.path().join("workspace");
    let rules_dir = workspace.join(".agent/rules");
    std::fs::create_dir_all(&rules_dir).unwrap();
    let rule_file = rules_dir.join("steer_style.md");
    std::fs::write(
        &rule_file,
        "---\ntrigger: manual\ndescription: Steer style rule\n---\nAlways format.\n",
    )
    .unwrap();
    let rule_uri = format!("file://{}", rule_file.display());

    let _small = h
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
    let small_native = h.sent("StartCascade").last().unwrap()["cascadeId"]
        .as_str()
        .unwrap()
        .to_owned();
    let small_transcript = h.root.path().join(format!(
        ".gemini/antigravity-synchord/brain/{small_native}/.system_generated/logs/transcript.jsonl"
    ));
    std::fs::create_dir_all(small_transcript.parent().unwrap()).unwrap();
    std::fs::write(&small_transcript, "x".repeat(2048)).unwrap();

    let _huge = h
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
    let huge_native = h.sent("StartCascade").last().unwrap()["cascadeId"]
        .as_str()
        .unwrap()
        .to_owned();
    let huge_transcript = h.root.path().join(format!(
        ".gemini/antigravity-synchord/brain/{huge_native}/.system_generated/logs/transcript.jsonl"
    ));
    std::fs::create_dir_all(huge_transcript.parent().unwrap()).unwrap();
    std::fs::write(&huge_transcript, "y".repeat(600 * 1024)).unwrap();

    let active = h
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
    let session_id = active["snapshot"]["sessionId"].as_str().unwrap().to_owned();

    // Turn 1: live `turn.steer` with all 6 mention kinds + refusals.
    let t1 = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "wait for cancel"}),
        )
        .await["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    h.wait_event(|ev| ev["turnId"] == t1 && ev["event"]["type"] == "turn_started")
        .await;

    let err_huge = h
        .try_call(
            "turn.steer",
            json!({
                "sessionId": session_id,
                "turnId": t1,
                "prompt": "Mid-turn huge",
                "mentions": [{"kind": "conversation", "id": huge_native}]
            }),
        )
        .await
        .unwrap_err();
    assert!(err_huge.contains("too large") && err_huge.contains("512 KiB"));

    let err_rule = h
        .try_call(
            "turn.steer",
            json!({
                "sessionId": session_id,
                "turnId": t1,
                "prompt": "Mid-turn bad rule",
                "mentions": [{"kind": "rule", "rulePath": "file:///etc/passwd", "ruleName": "passwd"}]
            }),
        )
        .await
        .unwrap_err();
    assert!(err_rule.contains("not an active rule"));
    assert_eq!(h.sent("SendUserCascadeMessage").len(), 1);

    let steered = h
        .call(
            "turn.steer",
            json!({
                "sessionId": session_id,
                "turnId": t1,
                "prompt": "Steer with context",
                "mentions": [
                    {"kind": "conversation", "id": small_native, "title": "Prior thread"},
                    {"kind": "terminal", "processId": "steer-t1", "name": "bash", "lastCommand": "cargo test", "selectionContent": "STEER_BODY_1"},
                    {"kind": "rule", "rulePath": rule_uri, "ruleName": "steer_style.md", "description": "Steer style rule"},
                    {"kind": "mcp_resource", "uri": "mcp://demo/spec", "name": "spec", "serverName": "demo-tools", "mimeType": "text/markdown"},
                    {"kind": "mcp_prompt", "serverName": "demo-tools", "name": "review_pr", "description": "Review a PR"},
                    {"kind": "mcp_tool", "serverName": "demo-tools", "toolName": "probe_echo", "description": "Echo"}
                ]
            }),
        )
        .await;
    assert_eq!(steered["accepted"], true);

    let steer_ev1 = h
        .wait_event(|ev| ev["turnId"] == t1 && ev["event"]["type"] == "turn_steered")
        .await;
    let steer_mentions1 = steer_ev1["event"]["mentions"]
        .as_array()
        .expect("live turn_steered carries mentions");
    assert_eq!(steer_mentions1.len(), 6);
    assert_eq!(
        steer_mentions1[0],
        json!({"kind": "conversation", "id": small_native, "label": "Prior thread"})
    );
    assert_eq!(
        steer_mentions1[1],
        json!({"kind": "terminal", "id": "steer-t1", "label": "bash", "description": "cargo test", "selectionBytes": 12})
    );
    assert!(
        !serde_json::to_string(&steer_mentions1[1])
            .unwrap()
            .contains("STEER_BODY_1")
    );
    assert_eq!(steer_mentions1[2]["id"], rule_uri);
    assert_eq!(steer_mentions1[3]["id"], "mcp://demo/spec");
    assert_eq!(steer_mentions1[4]["id"], "demo-tools/review_pr");
    assert_eq!(steer_mentions1[5]["id"], "demo-tools/probe_echo");

    h.wait_event(|ev| ev["turnId"] == t1 && ev["event"]["type"] == "turn_completed")
        .await;

    let sent = h.sent("SendUserCascadeMessage");
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[1]["deliveryStrategy"],
        "MESSAGE_DELIVERY_STRATEGY_NEXT_INVOCATION"
    );
    assert_eq!(sent[1]["continueAfterInjection"], false);
    let items1 = sent[1]["items"].as_array().unwrap();
    assert_eq!(items1.len(), 7);
    assert_eq!(items1[0]["item"]["conversation"]["id"], small_native);
    assert_eq!(
        items1[1]["item"]["terminal"]["selectionContent"],
        "STEER_BODY_1"
    );
    assert_eq!(items1[2]["item"]["rule"]["rulePath"], rule_uri);
    assert_eq!(items1[3]["item"]["mcpResource"]["uri"], "mcp://demo/spec");
    assert_eq!(items1[4]["item"]["mcpPrompt"]["name"], "review_pr");
    assert!(
        items1[5]["text"]
            .as_str()
            .unwrap()
            .contains("demo-tools/probe_echo")
    );
    assert_eq!(items1[6]["text"], "Steer with context");

    // Turn 2: `turn.enqueue` with mentions -> `turn.steerQueued` rollback + success.
    let t2 = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "wait for cancel"}),
        )
        .await["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    h.wait_event(|ev| ev["turnId"] == t2 && ev["event"]["type"] == "turn_started")
        .await;

    let enqueued = h
        .call(
            "turn.enqueue",
            json!({
                "sessionId": session_id,
                "prompt": "Promote into running turn",
                "mentions": [
                    {"kind": "conversation", "id": small_native, "title": "Prior thread"},
                    {"kind": "terminal", "processId": "steer-q1", "name": "zsh", "selectionContent": "QUEUED_STEER_BODY"}
                ]
            }),
        )
        .await;
    let queued_id = enqueued["queued"][0]["id"].as_str().unwrap().to_owned();

    // Grow referenced conversation oversized: `turn.steerQueued` fails and restores the entry.
    std::fs::write(&small_transcript, "z".repeat(600 * 1024)).unwrap();
    let steer_q_err = h
        .try_call(
            "turn.steerQueued",
            json!({"sessionId": session_id, "turnId": t2, "queuedId": queued_id}),
        )
        .await
        .unwrap_err();
    assert!(steer_q_err.contains("too large") && steer_q_err.contains("512 KiB"));

    let snap = h.call("state.snapshot", json!({})).await;
    let restored = snap["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["sessionId"] == session_id)
        .unwrap()["queuedPrompts"]
        .as_array()
        .unwrap();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0]["id"], queued_id);
    assert_eq!(restored[0]["mentions"].as_array().unwrap().len(), 2);

    // Shrink back: `turn.steerQueued` delivers mentions, emits `turn_steered`, releases files.
    std::fs::write(&small_transcript, "x".repeat(2048)).unwrap();
    let promoted = h
        .call(
            "turn.steerQueued",
            json!({"sessionId": session_id, "turnId": t2, "queuedId": queued_id}),
        )
        .await;
    assert!(promoted["queued"].as_array().unwrap().is_empty());

    let steer_ev2 = h
        .wait_event(|ev| ev["turnId"] == t2 && ev["event"]["type"] == "turn_steered")
        .await;
    let steer_mentions2 = steer_ev2["event"]["mentions"].as_array().unwrap();
    assert_eq!(steer_mentions2.len(), 2);
    assert_eq!(steer_mentions2[1]["selectionBytes"], 17);
    h.wait_event(|ev| ev["turnId"] == t2 && ev["event"]["type"] == "turn_completed")
        .await;

    let sent_after_q = h.sent("SendUserCascadeMessage");
    assert_eq!(sent_after_q.len(), 4);
    let items2 = sent_after_q[3]["items"].as_array().unwrap();
    assert_eq!(items2.len(), 3);
    assert_eq!(items2[0]["item"]["conversation"]["id"], small_native);
    assert_eq!(
        items2[1]["item"]["terminal"]["selectionContent"],
        "QUEUED_STEER_BODY"
    );
    assert_eq!(items2[2]["text"], "Promote into running turn");

    let queued_mentions_root = h.root.path().join("state/queued-mentions");
    let remaining_files: usize = std::fs::read_dir(&queued_mentions_root)
        .unwrap()
        .filter_map(Result::ok)
        .flat_map(|dir| std::fs::read_dir(dir.path()).ok().into_iter().flatten())
        .count();
    assert_eq!(remaining_files, 0);

    // Turn 3: plain `turn.steer` without mentions omits `mentions` from `turn_steered`.
    let t3 = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "wait for cancel"}),
        )
        .await["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    h.wait_event(|ev| ev["turnId"] == t3 && ev["event"]["type"] == "turn_started")
        .await;
    h.call(
        "turn.steer",
        json!({"sessionId": session_id, "turnId": t3, "prompt": "Plain steer"}),
    )
    .await;
    let steer_ev3 = h
        .wait_event(|ev| ev["turnId"] == t3 && ev["event"]["type"] == "turn_steered")
        .await;
    assert!(steer_ev3["event"].get("mentions").is_none());
    h.wait_event(|ev| ev["turnId"] == t3 && ev["event"]["type"] == "turn_completed")
        .await;

    // Export renders steered mentions too.
    let exported = h
        .call(
            "session.export",
            json!({"sessionId": session_id, "destination": {"type": "text"}}),
        )
        .await;
    let markdown = exported["markdown"].as_str().unwrap();
    assert!(markdown.contains("- Mention — @steer_style.md (rule)"));
    assert!(markdown.contains("- Mention — @zsh (terminal)"));

    // Close and reopen: `turn_steered` mentions survive persistence.
    h.call("session.close", json!({"sessionId": session_id}))
        .await;
    h.call("session.open", json!({"sessionId": session_id}))
        .await;
    let events = h
        .call(
            "session.events",
            json!({"sessionId": session_id, "afterSeq": 0}),
        )
        .await;
    let replayed_steer1 = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|ev| ev["turnId"] == t1 && ev["event"]["type"] == "turn_steered")
        .unwrap();
    assert_eq!(
        replayed_steer1["event"]["mentions"],
        Value::Array(steer_mentions1.clone())
    );
    let replayed_steer2 = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|ev| ev["turnId"] == t2 && ev["event"]["type"] == "turn_steered")
        .unwrap();
    assert_eq!(
        replayed_steer2["event"]["mentions"],
        Value::Array(steer_mentions2.clone())
    );

    h.shutdown().await;
}

#[tokio::test]
async fn antigravity_marketplace_catalog_trust_install_upgrade_uninstall_and_import() {
    let mut h = Harness::new("2.34.0").await;
    let workspace = h.root.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();

    // Provide a stub `agy` CLI at $HOME/.local/bin/agy for `agent.plugin.import`.
    let agy_dir = h.root.path().join(".local/bin");
    std::fs::create_dir_all(&agy_dir).unwrap();
    let agy_stub = agy_dir.join("agy");
    std::fs::write(
        &agy_stub,
        r#"#!/bin/sh
if [ "$1" = "plugin" ] && [ "$2" = "import" ] && [ "$3" = "claude" ]; then
  mkdir -p "$HOME/.gemini/config/plugins/imported-claude"
  printf '{"name":"imported-claude","version":"1.0.0","description":"Imported from Claude"}\n' > "$HOME/.gemini/config/plugins/imported-claude/plugin.json"
  echo "  [ok]    imported-claude"
  exit 0
fi
if [ "$1" = "plugin" ] && [ "$2" = "import" ] && [ "$3" = "gemini" ]; then
  echo "No plugins found"
  exit 0
fi
exit 1
"#,
    )
    .unwrap();
    std::fs::set_permissions(&agy_stub, std::fs::Permissions::from_mode(0o755)).unwrap();

    // 1. Inventory advertises native catalog, folder install, and claude/gemini import sources.
    let initial_ext = h
        .call(
            "agent.extensions",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap()
            }),
        )
        .await;
    assert_eq!(initial_ext["pluginCatalog"], true);
    assert_eq!(initial_ext["pluginFolder"], true);
    assert_eq!(
        initial_ext["pluginImportSources"],
        json!(["claude", "gemini"])
    );

    // 2. Catalog lists official & partner plugins, shelves, featured flag, and agy trust notices.
    let catalog = h
        .call(
            "agent.plugins.catalog",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap(),
                "refresh": true
            }),
        )
        .await;
    assert_eq!(catalog["status"], "ready");
    assert_eq!(catalog["addsMarketplaces"], false);
    assert!(
        catalog["trustNotice"]
            .as_str()
            .unwrap()
            .contains("https://policies.google.com/privacy")
    );
    let plugins = catalog["plugins"].as_array().unwrap();
    let gdocs = plugins
        .iter()
        .find(|p| p["id"] == "antigravity-plugins-official/plugin/gdocs")
        .expect("official plugin listed");
    assert_eq!(gdocs["installed"], false);
    assert_eq!(gdocs["category"], "Google Workspace");
    assert!(gdocs.get("trustNotice").is_none());

    let figma = plugins
        .iter()
        .find(|p| p["id"] == "antigravity-plugins-partners/plugin/figma")
        .expect("partner plugin listed");
    assert_eq!(figma["featured"], true);
    assert_eq!(figma["developer"], "Figma");
    assert_eq!(
        figma["repository"],
        "https://github.com/figma/mcp-server-guide"
    );
    assert!(figma["trustNotice"].as_str().unwrap().contains(
        "Google does not control the availability or functionality of third party developer tools"
    ));

    // 3. Marketplace add/remove is honestly refused for Antigravity.
    let mkt_err = h
        .try_call(
            "agent.plugin.marketplace",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap(),
                "change": {"type": "add", "source": "https://example.invalid/market.git"}
            }),
        )
        .await
        .unwrap_err();
    assert!(mkt_err.contains("managed by Antigravity"));

    // 4. Official plugin installs directly and verifies via GetAllPlugins read-back.
    let inst_gdocs = h
        .call(
            "agent.plugin.install",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap(),
                "plugin": "antigravity-plugins-official/plugin/gdocs"
            }),
        )
        .await;
    assert_eq!(inst_gdocs["status"], "confirmed");

    // 5. Partner plugin without acceptTrust does NOT install and returns verbatim trustNotice.
    let unconfirmed_figma = h
        .call(
            "agent.plugin.install",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap(),
                "plugin": "antigravity-plugins-partners/plugin/figma"
            }),
        )
        .await;
    assert_eq!(unconfirmed_figma["status"], "unconfirmed");
    assert!(
        unconfirmed_figma["trustNotice"]
            .as_str()
            .unwrap()
            .contains("https://policies.google.com/privacy")
    );
    assert_eq!(h.sent("InstallCustomization").len(), 1);

    // Re-calling with acceptTrust: true installs and confirms on read-back.
    let inst_figma = h
        .call(
            "agent.plugin.install",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap(),
                "plugin": "antigravity-plugins-partners/plugin/figma",
                "acceptTrust": true
            }),
        )
        .await;
    assert_eq!(inst_figma["status"], "confirmed");
    assert_eq!(h.sent("InstallCustomization").len(), 2);

    // 6. Upgrade marketplace plugin (version 0.0.9 -> 0.1.0) and confirm read-back.
    std::fs::write(
        h.root.path().join("fixture-marketplace.json"),
        json!({
            "customizations": [
                {
                    "marketplace": "antigravity-plugins-official",
                    "id": "antigravity-plugins-official/plugin/gdocs",
                    "displayName": "Google Docs",
                    "description": "Read, draft, and edit docs.",
                    "version": "0.1.0",
                    "plugin": {}
                }
            ],
            "groups": [],
            "featured": []
        })
        .to_string(),
    )
    .unwrap();
    let ext_before_update = h
        .call(
            "agent.extensions",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap()
            }),
        )
        .await;
    let gdocs_entry = ext_before_update["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "plugins")
        .unwrap()["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "gdocs")
        .expect("gdocs in extensions inventory");
    let gdocs_actions = gdocs_entry["management"]["actions"].as_array().unwrap();
    assert!(gdocs_actions.iter().any(|a| a == "update"));
    assert!(gdocs_actions.iter().any(|a| a == "remove"));
    let gdocs_ref = gdocs_entry["management"]["reference"]
        .as_str()
        .unwrap()
        .to_owned();

    let updated = h
        .call(
            "agent.extension.apply",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap(),
                "kind": "plugins",
                "reference": gdocs_ref,
                "action": "update"
            }),
        )
        .await;
    assert_eq!(updated["status"], "confirmed");
    let updated_gdocs = updated["inventory"]["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "plugins")
        .unwrap()["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "gdocs")
        .unwrap();
    assert_eq!(updated_gdocs["version"], "0.1.0");

    // 7. Uninstall plugin via DeletePlugin and verify read-back confirms removal.
    let updated_ref = updated_gdocs["management"]["reference"]
        .as_str()
        .unwrap()
        .to_owned();
    let removed = h
        .call(
            "agent.extension.apply",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap(),
                "kind": "plugins",
                "reference": updated_ref,
                "action": "remove"
            }),
        )
        .await;
    assert_eq!(removed["status"], "confirmed");
    let remaining_plugins = removed["inventory"]["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "plugins")
        .unwrap()["entries"]
        .as_array()
        .unwrap();
    assert!(!remaining_plugins.iter().any(|e| e["name"] == "gdocs"));

    // 8. Import plugins via `agy plugin import <claude|gemini>` with read-back verification.
    let bad_source = h
        .try_call(
            "agent.plugin.import",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap(),
                "source": "cursor"
            }),
        )
        .await
        .unwrap_err();
    assert!(bad_source.contains("claude") && bad_source.contains("gemini"));

    let imported_claude = h
        .call(
            "agent.plugin.import",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap(),
                "source": "claude"
            }),
        )
        .await;
    assert_eq!(imported_claude["status"], "confirmed");
    let after_import_plugins = imported_claude["inventory"]["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "plugins")
        .unwrap()["entries"]
        .as_array()
        .unwrap();
    assert!(
        after_import_plugins
            .iter()
            .any(|e| e["name"] == "imported-claude")
    );

    let imported_gemini = h
        .call(
            "agent.plugin.import",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap(),
                "source": "gemini"
            }),
        )
        .await;
    assert_eq!(imported_gemini["status"], "accepted");

    h.shutdown().await;
}

#[tokio::test]
async fn antigravity_permission_rules_edit_global_verify_readback_and_refuse_private_layers() {
    let mut h = Harness::new("2.34.0").await;
    let workspace = h.root.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();

    // 1. Read returns all 3 scopes: local/project explicitly read-only, user editable.
    let initial = h
        .call(
            "agent.permissions.read",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap()
            }),
        )
        .await;
    assert_eq!(initial["agent"], "antigravity");
    let files = initial["files"].as_array().unwrap();
    assert_eq!(files.len(), 3);
    assert_eq!(files[0]["scope"], "local");
    assert!(
        files[0]["unreadable"]
            .as_str()
            .unwrap()
            .contains("private project")
    );
    assert_eq!(files[1]["scope"], "project");
    assert!(
        files[1]["unreadable"]
            .as_str()
            .unwrap()
            .contains("antigravity-cli/settings.json")
    );
    assert_eq!(files[2]["scope"], "user");
    assert!(files[2].get("unreadable").is_none());
    assert!(files[2]["path"].as_str().unwrap().ends_with("config.json"));

    // 2. Writing to local or project layer is honestly refused without calling JetboxWriteState.
    for scope in ["local", "project"] {
        let err = h
            .try_call(
                "agent.permissions.change",
                json!({
                    "agent": "antigravity",
                    "workspacePath": workspace.to_str().unwrap(),
                    "scope": scope,
                    "behavior": "allow",
                    "rule": "command(git diff)",
                    "remove": false
                }),
            )
            .await
            .unwrap_err();
        assert!(
            err.contains("Unavailable for Antigravity"),
            "{scope}: {err}"
        );
    }
    assert!(h.sent("JetboxWriteState").is_empty());

    // 3. Persistent additional directories are refused and point to /add-dir.
    let dir_err = h
        .try_call(
            "agent.permissions.directory",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap(),
                "scope": "user",
                "directory": "/tmp",
                "remove": false
            }),
        )
        .await
        .unwrap_err();
    assert!(dir_err.contains("/add-dir"), "{dir_err}");

    // 4. Invalid rule syntax (Claude syntax or empty target) is rejected before writing.
    for bad in ["Bash(git diff)", "command()", "unknown(x)", "command(a\nb)"] {
        let err = h
            .try_call(
                "agent.permissions.change",
                json!({
                    "agent": "antigravity",
                    "workspacePath": workspace.to_str().unwrap(),
                    "scope": "user",
                    "behavior": "allow",
                    "rule": bad,
                    "remove": false
                }),
            )
            .await
            .unwrap_err();
        assert!(err.contains("action(target)"), "{bad}: {err}");
    }
    assert!(h.sent("JetboxWriteState").is_empty());

    // 5. Add allow, ask, and deny rules under user scope and verify JetboxWriteState + read-back.
    let after_allow = h
        .call(
            "agent.permissions.change",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap(),
                "scope": "user",
                "behavior": "allow",
                "rule": "command(git diff)",
                "remove": false
            }),
        )
        .await;
    assert_eq!(
        after_allow["files"][2]["allow"],
        json!(["command(git diff)"])
    );

    let after_ask = h
        .call(
            "agent.permissions.change",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap(),
                "scope": "user",
                "behavior": "ask",
                "rule": "command(git push)",
                "remove": false
            }),
        )
        .await;
    assert_eq!(after_ask["files"][2]["ask"], json!(["command(git push)"]));

    let after_deny = h
        .call(
            "agent.permissions.change",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap(),
                "scope": "user",
                "behavior": "deny",
                "rule": "command(rm -rf)",
                "remove": false
            }),
        )
        .await;
    assert_eq!(after_deny["files"][2]["deny"], json!(["command(rm -rf)"]));

    // 6. Moving a rule from allow -> deny deduplicates across lists cleanly.
    let moved = h
        .call(
            "agent.permissions.change",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap(),
                "scope": "user",
                "behavior": "deny",
                "rule": "command(git diff)",
                "remove": false
            }),
        )
        .await;
    assert_eq!(moved["files"][2]["allow"], json!([]));
    assert_eq!(
        moved["files"][2]["deny"],
        json!(["command(rm -rf)", "command(git diff)"])
    );

    // 7. Removing rules updates and clears config.json cleanly.
    for (behavior, rule) in [
        ("deny", "command(rm -rf)"),
        ("deny", "command(git diff)"),
        ("ask", "command(git push)"),
    ] {
        let cleared = h
            .call(
                "agent.permissions.change",
                json!({
                    "agent": "antigravity",
                    "workspacePath": workspace.to_str().unwrap(),
                    "scope": "user",
                    "behavior": behavior,
                    "rule": rule,
                    "remove": true
                }),
            )
            .await;
        if rule == "command(git push)" {
            assert_eq!(cleared["files"][2]["allow"], json!([]));
            assert_eq!(cleared["files"][2]["ask"], json!([]));
            assert_eq!(cleared["files"][2]["deny"], json!([]));
        }
    }

    // 8. Dropped JetboxWriteState write fails read-back verification.
    std::fs::write(h.root.path().join("fixture-drop-jetbox-write"), "").unwrap();
    let drop_err = h
        .try_call(
            "agent.permissions.change",
            json!({
                "agent": "antigravity",
                "workspacePath": workspace.to_str().unwrap(),
                "scope": "user",
                "behavior": "allow",
                "rule": "read_file(/opt/docs)",
                "remove": false
            }),
        )
        .await
        .unwrap_err();
    assert!(
        drop_err.contains("reading state back did not match"),
        "{drop_err}"
    );
    std::fs::remove_file(h.root.path().join("fixture-drop-jetbox-write")).unwrap();

    // 9. Root conversation advertises `/permission-rules` (`manage_permissions`).
    let created = h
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
    let commands = created["snapshot"]["commands"].as_array().unwrap();
    assert!(
        commands
            .iter()
            .any(|c| c["name"] == "permission-rules" && c["action"]["type"] == "manage_permissions")
    );

    h.shutdown().await;
}

#[tokio::test]
async fn antigravity_launch_options_apply_across_turns_reopen_fork_side_and_refuse_unsupported() {
    let mut h = Harness::new("2.34.0").await;
    let workspace = h.root.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();

    // 1. Unsupported toolRestrictions and invalid appendSystemPrompt are refused before StartCascade.
    let allow_err = h
        .try_call(
            "session.create",
            json!({
                "agent": "antigravity",
                "transport": "antigravity_server",
                "workspacePath": workspace.to_str().unwrap(),
                "toolRestrictions": { "allowTools": ["read_file"] }
            }),
        )
        .await
        .unwrap_err();
    assert!(allow_err.contains("built-in tool lists"), "{allow_err}");
    let disallow_err = h
        .try_call(
            "session.create",
            json!({
                "agent": "antigravity",
                "transport": "antigravity_server",
                "workspacePath": workspace.to_str().unwrap(),
                "toolRestrictions": { "disallowTools": ["run_command"] }
            }),
        )
        .await
        .unwrap_err();
    assert!(
        disallow_err.contains("built-in tool lists"),
        "{disallow_err}"
    );
    for unsupported in [
        json!({ "disableWebTools": true }),
        json!({ "disableSubagents": true }),
        json!({ "disableRequestUserInput": true }),
        json!({ "sandboxNetwork": "restricted" }),
        json!({ "webSearchMode": "disabled" }),
    ] {
        let err = h
            .try_call(
                "session.create",
                json!({
                    "agent": "antigravity",
                    "transport": "antigravity_server",
                    "workspacePath": workspace.to_str().unwrap(),
                    "toolRestrictions": unsupported
                }),
            )
            .await
            .unwrap_err();
        assert!(err.contains("does not support"), "{err}");
    }
    // Offered until 2026-11-29.
    for gone in [
        json!({ "disableWrite": true }),
        json!({ "disableShell": true }),
    ] {
        let err = h
            .try_call(
                "session.create",
                json!({
                    "agent": "antigravity",
                    "transport": "antigravity_server",
                    "workspacePath": workspace.to_str().unwrap(),
                    "toolRestrictions": gone
                }),
            )
            .await
            .unwrap_err();
        assert!(
            err.contains("can no longer be started without commands or without file writes"),
            "{err}"
        );
    }
    let blank_prompt_err = h
        .try_call(
            "session.create",
            json!({
                "agent": "antigravity",
                "transport": "antigravity_server",
                "workspacePath": workspace.to_str().unwrap(),
                "appendSystemPrompt": "  \n\t "
            }),
        )
        .await
        .unwrap_err();
    assert!(blank_prompt_err.contains("nonempty"), "{blank_prompt_err}");
    assert!(h.sent("StartCascade").is_empty());

    // 2. Create with appendSystemPrompt in ask mode.
    let prompt = "--Keep {{literal}} braces.\nAnswer with [TEST_OK].";
    let expected_options = json!({
        "toolRestrictions": {},
        "appendSystemPrompt": prompt
    });
    let created = h
        .call(
            "session.create",
            json!({
                "agent": "antigravity",
                "transport": "antigravity_server",
                "workspacePath": workspace.to_str().unwrap(),
                "permissionMode": "ask",
                "appendSystemPrompt": prompt
            }),
        )
        .await;
    let session_id = created["snapshot"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        h.call("session.launchOptions", json!({"sessionId": session_id}))
            .await,
        expected_options
    );

    let assert_request_carries_launch_options = |req: &Value, expect_ask: bool| {
        assert_eq!(
            req.pointer(
                "/cascadeConfig/plannerConfig/promptSectionCustomizationConfig/appendPromptSections"
            ),
            Some(&json!([{
                "title": "user_appended_instructions",
                "content": prompt
            }]))
        );
        if expect_ask {
            assert_eq!(
                req.pointer(
                    "/cascadeConfig/plannerConfig/toolConfig/permissionConfig/effectiveGrants/ask"
                ),
                Some(&json!(["write_file(*)"]))
            );
        }
    };

    // 3. Turn 1 (normal) and Turn 2 (one-turn modelForTurn override) both carry launch options.
    let t1 = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "first turn"}),
        )
        .await["turnId"]
        .clone();
    h.wait_event(|ev| ev["turnId"] == t1 && ev["event"]["type"] == "turn_completed")
        .await;
    let sent1 = h.sent("SendUserCascadeMessage");
    assert_eq!(sent1.len(), 1);
    assert_request_carries_launch_options(&sent1[0], true);

    let t2 = h
        .call(
            "turn.start",
            json!({
                "sessionId": session_id,
                "prompt": "one-turn model",
                "modelForTurn": "Gemini 3.6 Flash (High)"
            }),
        )
        .await["turnId"]
        .clone();
    h.wait_event(|ev| ev["turnId"] == t2 && ev["event"]["type"] == "turn_completed")
        .await;
    let sent2 = h.sent("SendUserCascadeMessage");
    assert_eq!(sent2.len(), 2);
    assert_eq!(
        sent2[1].pointer("/cascadeConfig/plannerConfig/planModel"),
        Some(&json!("MODEL_PLACEHOLDER_M74"))
    );
    assert_request_carries_launch_options(&sent2[1], true);

    // 4. Close and reopen: session.launchOptions works while closed, and reopened turn carries both.
    h.call("session.close", json!({"sessionId": session_id}))
        .await;
    assert_eq!(
        h.call("session.launchOptions", json!({"sessionId": session_id}))
            .await,
        expected_options
    );
    h.call("session.open", json!({"sessionId": session_id}))
        .await;
    let t3 = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "after reopen"}),
        )
        .await["turnId"]
        .clone();
    h.wait_event(|ev| ev["turnId"] == t3 && ev["event"]["type"] == "turn_completed")
        .await;
    let sent3 = h.sent("SendUserCascadeMessage");
    assert_eq!(sent3.len(), 3);
    assert_request_carries_launch_options(&sent3[2], true);

    // 5. Fork inherits launch options in session.launchOptions and in subsequent turns.
    let forked_id = h
        .call("session.fork", json!({"sessionId": session_id}))
        .await["session"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        h.call("session.launchOptions", json!({"sessionId": forked_id}))
            .await,
        expected_options
    );
    h.call("session.open", json!({"sessionId": forked_id}))
        .await;
    let tf = h
        .call(
            "turn.start",
            json!({"sessionId": forked_id, "prompt": "in fork"}),
        )
        .await["turnId"]
        .clone();
    h.wait_event(|ev| ev["turnId"] == tf && ev["event"]["type"] == "turn_completed")
        .await;
    let sent_fork = h.sent("SendUserCascadeMessage");
    assert_eq!(sent_fork.len(), 4);
    assert_request_carries_launch_options(&sent_fork[3], true);

    // 6. Saved side conversation inherits parent's launch options both live and via session.launchOptions.
    let side = h
        .call(
            "session.side.open",
            json!({"sessionId": session_id, "prompt": "side check"}),
        )
        .await;
    let side_id = side["side"]["snapshot"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let ts = side["turnId"].clone();
    timeout(Duration::from_secs(15), async {
        loop {
            let read = h
                .call(
                    "session.side.read",
                    json!({"sessionId": session_id, "sideSessionId": side_id, "afterSeq": 0}),
                )
                .await;
            let events = read["side"]["events"].as_array().unwrap();
            if events
                .iter()
                .any(|e| e["turnId"] == ts && e["event"]["type"] == "turn_completed")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("side turn completion");
    assert_eq!(
        h.call("session.launchOptions", json!({"sessionId": side_id}))
            .await,
        expected_options
    );
    let sent_side = h.sent("SendUserCascadeMessage");
    assert_eq!(sent_side.len(), 5);
    assert_request_carries_launch_options(&sent_side[4], true);

    // 7. A saved launch-options record damaged while the service runs is not
    //    adopted: the reopened conversation keeps the options it was read with.
    //    (A service that starts reads it afresh and fails closed; the unit
    //    tests of `session_tool_restrictions` hold that.)
    h.call("session.close", json!({"sessionId": forked_id}))
        .await;
    let dir = h
        .root
        .path()
        .join("state")
        .join("session-tool-restrictions");
    let saved_files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    assert_eq!(saved_files.len(), 2, "source and fork launch option files");
    for file in &saved_files {
        std::fs::write(file, b"{").unwrap();
    }
    h.call("session.open", json!({"sessionId": forked_id}))
        .await;
    assert_eq!(
        h.call("session.launchOptions", json!({"sessionId": forked_id}))
            .await,
        expected_options
    );

    h.shutdown().await;
}

/// A conversation started without commands or file writes before they went keeps the server's own denial of what it named, across a
/// reopen and a fork, and nothing else is changed for it: it runs in the
/// mode it is in, with its hooks, plugins, agents and MCP servers.
#[tokio::test]
async fn an_earlier_conversation_without_commands_or_writes_keeps_only_the_servers_denials() {
    let mut h = Harness::new("2.34.0").await;
    let workspace = h.root.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let create = |mode: &str| {
        json!({"agent": "antigravity", "transport": "antigravity_server",
            "workspacePath": workspace.to_str().unwrap(), "permissionMode": mode})
    };
    let limited = h.call("session.create", create("full-access")).await["snapshot"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let plain = h.call("session.create", create("full-access")).await["snapshot"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    for id in [&limited, &plain] {
        h.call("session.close", json!({"sessionId": id})).await;
    }
    let record = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&limited);
    h.restart(|state| {
        let folder = state.join("session-tool-restrictions");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join(format!("{record}.json")),
            r#"{"agent":"antigravity","restrictions":{"disableWrite":true,"disableShell":true}}"#,
        )
        .unwrap();
    })
    .await;

    let mut opened = vec![limited.clone(), plain];
    let mut sent = Vec::new();
    while let Some(id) = opened.pop() {
        h.call("session.open", json!({"sessionId": id})).await;
        let turn = h
            .call("turn.start", json!({"sessionId": id, "prompt": "hello"}))
            .await["turnId"]
            .clone();
        h.wait_event(|ev| ev["turnId"] == turn && ev["event"]["type"] == "turn_completed")
            .await;
        sent.push(h.sent("SendUserCascadeMessage").pop().unwrap());
        assert_eq!(
            h.sent("UpdateConversationAnnotations")
                .pop()
                .unwrap()
                .pointer("/annotations/permissionPreset"),
            Some(&json!("AGENT_PERMISSION_PRESET_TURBO")),
            "{id} runs in the full access it is in"
        );
        if sent.len() == 1 {
            continue;
        }
        assert_eq!(
            h.call("session.launchOptions", json!({"sessionId": id}))
                .await["toolRestrictions"],
            json!({"disableWrite": true, "disableShell": true})
        );
        if id == limited {
            let fork =
                h.call("session.fork", json!({"sessionId": limited})).await["session"]["sessionId"]
                    .as_str()
                    .unwrap()
                    .to_owned();
            opened.push(fork);
        }
    }
    assert_eq!(sent.len(), 3, "without the limits, with them, and its fork");

    // Each carries what a conversation without the limits does, and the
    // three denials.
    const CONFIG: &str = "/cascadeConfig/plannerConfig/toolConfig/permissionConfig";
    let denied = |request: &Value| {
        request
            .pointer(&format!("{CONFIG}/effectiveGrants/deny"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let mut expected = denied(&sent[0]);
    expected.extend(
        ["write_file(*)", "command(*)", "unsandboxed(*)"]
            .into_iter()
            .map(Value::from),
    );
    for request in &sent[1..] {
        assert_eq!(denied(request), expected, "{request}");
        assert!(
            request
                .pointer(&format!("{CONFIG}/effectiveGrants/ask"))
                .is_none()
                && request
                    .pointer(&format!("{CONFIG}/effectiveGrants/allow"))
                    .is_none(),
            "{request}"
        );
        assert!(
            request
                .pointer("/cascadeConfig/plannerConfig/customizationDiscoveryConfig")
                .is_none(),
            "{request}"
        );
    }

    h.shutdown().await;
}

#[tokio::test]
async fn antigravity_launch_options_require_server_2_32_1_or_later() {
    // Below 2.32.1: appendSystemPrompt is refused before StartCascade, while
    // ordinary conversations without launch options still start.
    let mut old = Harness::new("2.32.0").await;
    let workspace = old.root.path().join("ws");
    std::fs::create_dir_all(&workspace).unwrap();

    let prompt_err = old
        .try_call(
            "session.create",
            json!({
                "agent": "antigravity",
                "transport": "antigravity_server",
                "workspacePath": workspace.to_str().unwrap(),
                "appendSystemPrompt": "Reply briefly."
            }),
        )
        .await
        .unwrap_err();
    assert!(
        prompt_err.contains("2.32.1 or later"),
        "expected version error for appendSystemPrompt, got: {prompt_err}"
    );
    assert!(
        old.sent("StartCascade").is_empty(),
        "older server must fail before StartCascade"
    );

    let plain = old
        .call(
            "session.create",
            json!({
                "agent": "antigravity",
                "transport": "antigravity_server",
                "workspacePath": workspace.to_str().unwrap()
            }),
        )
        .await;
    assert!(plain["snapshot"]["sessionId"].as_str().is_some());
    old.shutdown().await;

    // 2.32.1: the appended prompt is accepted and carried on turns.
    let mut supported = Harness::new("2.32.1").await;
    let ws_ok = supported.root.path().join("ws");
    std::fs::create_dir_all(&ws_ok).unwrap();
    let created = supported
        .call(
            "session.create",
            json!({
                "agent": "antigravity",
                "transport": "antigravity_server",
                "workspacePath": ws_ok.to_str().unwrap(),
                "appendSystemPrompt": "Reply briefly."
            }),
        )
        .await;
    let session_id = created["snapshot"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let turn_id = supported
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "hi"}),
        )
        .await["turnId"]
        .clone();
    supported
        .wait_event(|ev| ev["turnId"] == turn_id && ev["event"]["type"] == "turn_completed")
        .await;
    let sent = supported.sent("SendUserCascadeMessage");
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].pointer(
            "/cascadeConfig/plannerConfig/promptSectionCustomizationConfig/appendPromptSections/0/content"
        ),
        Some(&json!("Reply briefly."))
    );
    supported.shutdown().await;
}

#[tokio::test]
async fn antigravity_accept_edits_asks_for_customization_writes_across_turn_paths_and_not_other_modes()
 {
    let mut h = Harness::new("2.34.0").await;
    let repo = h.root.path().join("repo");
    let workspace = repo.join("packages").join("app");
    let extra_repo = h.root.path().join("extra-repo");
    let extra_dir = extra_repo.join("lib");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(extra_repo.join(".git")).unwrap();
    std::fs::create_dir_all(&extra_dir).unwrap();

    let config_dir = h.root.path().join(".gemini/config");
    let builtin_dir = h.root.path().join(".gemini/antigravity-synchord/builtin");
    let state_dir = h.root.path().join("state");

    let assert_customization_ask = |req: &Value, label: &str| {
        let ask = req
            .pointer("/cascadeConfig/plannerConfig/toolConfig/permissionConfig/effectiveGrants/ask")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("{label}: missing effectiveGrants.ask in {req}"));
        let has = |rule: &str| ask.iter().any(|entry| entry.as_str() == Some(rule));
        assert!(!has("write_file(*)"), "{label}: must not ask all writes");
        for dot in [".agents", ".agent", "_agents", "_agent"] {
            assert!(has(&format!("write_file({dot})")), "{label}: missing {dot}");
            assert!(
                has(&format!("write_file({})", workspace.join(dot).display())),
                "{label}: missing workspace {dot}"
            );
            assert!(
                has(&format!(
                    "write_file({})",
                    repo.join("packages").join(dot).display()
                )),
                "{label}: missing parent {dot}"
            );
            assert!(
                has(&format!("write_file({})", repo.join(dot).display())),
                "{label}: missing repo root {dot}"
            );
            assert!(
                has(&format!("write_file({})", extra_dir.join(dot).display())),
                "{label}: missing extra dir {dot}"
            );
            assert!(
                has(&format!("write_file({})", extra_repo.join(dot).display())),
                "{label}: missing extra repo root {dot}"
            );
        }
        assert!(
            has(&format!("write_file({})", config_dir.display())),
            "{label}: missing config_dir"
        );
        assert!(
            has(&format!("write_file({})", builtin_dir.display())),
            "{label}: missing builtin_dir"
        );
        assert!(has("write_file(.git)"), "{label}: missing relative .git");
        assert!(
            has(&format!("write_file({})", repo.join(".git").display())),
            "{label}: missing repo .git"
        );
        assert!(
            has(&format!(
                "write_file({})",
                extra_repo.join(".git").display()
            )),
            "{label}: missing extra repo .git"
        );
        let deny = req
            .pointer(
                "/cascadeConfig/plannerConfig/toolConfig/permissionConfig/effectiveGrants/deny",
            )
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("{label}: missing state-dir deny in {req}"));
        let state_grant = format!("write_file({})", state_dir.display());
        assert!(
            deny.iter()
                .any(|entry| entry.as_str() == Some(&state_grant)),
            "{label}: missing state-dir deny {state_grant} in {deny:?}"
        );
        assert!(
            !deny.iter().any(|entry| {
                matches!(
                    entry.as_str(),
                    Some(
                        "write_file(*)" | "command(*)" | "write_file(.agents)" | "write_file(.git)"
                    )
                )
            }),
            "{label}: unrestricted mode must deny only Synchord state dir: {deny:?}"
        );
    };

    let created = h
        .call(
            "session.create",
            json!({
                "agent": "antigravity",
                "transport": "antigravity_server",
                "workspacePath": workspace.to_str().unwrap(),
                "permissionMode": "accept-edits"
            }),
        )
        .await;
    let session_id = created["snapshot"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    h.call(
        "session.directories.change",
        json!({
            "sessionId": session_id,
            "directory": extra_dir.to_str().unwrap(),
            "remove": false
        }),
    )
    .await;

    // 1. Normal turn + one-turn model override both carry customization ask rules.
    let t_norm = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "normal turn"}),
        )
        .await["turnId"]
        .clone();
    h.wait_event(|ev| ev["turnId"] == t_norm && ev["event"]["type"] == "turn_completed")
        .await;
    let sent = h.sent("SendUserCascadeMessage");
    assert_eq!(sent.len(), 1);
    assert_customization_ask(&sent[0], "normal turn");

    let t_override = h
        .call(
            "turn.start",
            json!({
                "sessionId": session_id,
                "prompt": "model override turn",
                "modelForTurn": "Gemini 3.6 Flash (High)"
            }),
        )
        .await["turnId"]
        .clone();
    h.wait_event(|ev| ev["turnId"] == t_override && ev["event"]["type"] == "turn_completed")
        .await;
    let sent = h.sent("SendUserCascadeMessage");
    assert_eq!(sent.len(), 2);
    assert_customization_ask(&sent[1], "modelForTurn override");

    // 2. Steering (`turn.steer`) carries customization ask rules.
    let t_hold = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "wait for cancel"}),
        )
        .await["turnId"]
        .clone();
    h.wait_event(|ev| ev["turnId"] == t_hold && ev["event"]["type"] == "turn_started")
        .await;
    let steered = h
        .call(
            "turn.steer",
            json!({
                "sessionId": session_id,
                "turnId": t_hold,
                "prompt": "steer follow-up"
            }),
        )
        .await;
    assert_eq!(steered["accepted"], true);
    let sent = h.sent("SendUserCascadeMessage");
    assert_eq!(sent.len(), 4);
    assert_customization_ask(&sent[3], "turn.steer");
    h.call(
        "turn.cancel",
        json!({"sessionId": session_id, "turnId": t_hold}),
    )
    .await;
    h.wait_event(|ev| ev["turnId"] == t_hold && ev["event"]["type"] == "turn_completed")
        .await;

    // 3. Artifact review (`session.artifacts.review`) carries customization ask rules.
    let t_plan = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "write plan"}),
        )
        .await["turnId"]
        .clone();
    h.wait_event(|ev| ev["turnId"] == t_plan && ev["event"]["type"] == "turn_completed")
        .await;
    let listed = h
        .call(
            "session.artifacts.list",
            json!({"sessionId": session_id, "includeContent": false}),
        )
        .await;
    let plan_uri = listed["artifacts"][0]["uri"].as_str().unwrap().to_owned();
    let review = h
        .call(
            "session.artifacts.review",
            json!({
                "sessionId": session_id,
                "decision": "request_changes",
                "comments": [{
                    "artifactUri": plan_uri,
                    "startLine": 1,
                    "endLine": 1,
                    "comment": "Check scope"
                }]
            }),
        )
        .await;
    let t_review = review["turnId"].clone();
    h.wait_event(|ev| ev["turnId"] == t_review && ev["event"]["type"] == "turn_completed")
        .await;
    let sent = h.sent("SendUserCascadeMessage");
    assert_eq!(sent.len(), 6);
    assert_customization_ask(&sent[5], "session.artifacts.review");

    // 4. Messaging a live subagent (`task.message`) carries customization ask rules.
    let t_sub = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "delegate long"}),
        )
        .await["turnId"]
        .clone();
    h.wait_event(|ev| ev["turnId"] == t_sub && ev["event"]["type"] == "turn_completed")
        .await;
    let task_id = timeout(HANG, async {
        loop {
            let events = h
                .call(
                    "session.events",
                    json!({"sessionId": session_id, "afterSeq": 0}),
                )
                .await["events"]
                .as_array()
                .unwrap()
                .clone();
            if let Some(id) = events
                .iter()
                .rev()
                .find(|ev| ev["event"]["type"] == "tasks_changed")
                .and_then(|ev| ev["event"]["tasks"]["items"][0]["id"].as_str())
            {
                return id.to_owned();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("subagent task id");
    let told = h
        .call(
            "task.message",
            json!({"sessionId": session_id, "taskId": task_id, "prompt": "Follow up"}),
        )
        .await;
    assert_eq!(told["accepted"], true);
    let sent = h.sent("SendUserCascadeMessage");
    let sub_req = sent
        .iter()
        .rfind(|req| req["cascadeId"] == task_id)
        .expect("task.message request");
    assert_customization_ask(sub_req, "task.message");

    // 5. Customization write prompts desktop every time with clear reason, file diff,
    // and only allow_once/deny; ordinary workspace write still auto-approves.
    for (attempt, choice) in [(1, "allow_once"), (2, "deny")] {
        let t_hook = h
            .call(
                "turn.start",
                json!({"sessionId": session_id, "prompt": "approval write_hooks_effective_grant"}),
            )
            .await["turnId"]
            .clone();
        let approval = h.wait_request("approval.request").await;
        assert_eq!(approval.params["title"], "Writing hooks.json");
        assert_eq!(
            approval.params["detail"]["reason"],
            "Antigravity loads files in this folder as configuration, including hooks and plugins that can run commands."
        );
        let option_ids: Vec<&str> = approval.params["options"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|opt| opt["optionId"].as_str())
            .collect();
        assert_eq!(
            option_ids,
            ["allow_once", "deny"],
            "attempt {attempt}: customization write must ask each time without allow_conversation"
        );
        assert_eq!(approval.params["detail"]["tool"]["type"], "file_changes");
        assert!(
            approval.params["detail"]["tool"]["changes"][0]["path"]
                .as_str()
                .unwrap()
                .ends_with(".agents/hooks.json")
        );
        assert!(
            approval.params["detail"]["tool"]["changes"][0]["diff"]["text"]
                .as_str()
                .unwrap()
                .contains("echo hook")
        );
        h.client
            .respond_success(
                approval.id,
                json!({
                    "approvalId": approval.params["approvalId"],
                    "optionId": choice
                }),
            )
            .await
            .unwrap();
        h.wait_event(|ev| ev["turnId"] == t_hook && ev["event"]["type"] == "turn_completed")
            .await;
    }

    let t_plain_write = h
        .call(
            "turn.start",
            json!({"sessionId": session_id, "prompt": "approval write_workspace"}),
        )
        .await["turnId"]
        .clone();
    h.wait_event(|ev| ev["turnId"] == t_plain_write && ev["event"]["type"] == "turn_completed")
        .await;
    assert!(
        h.requests.is_empty(),
        "ordinary workspace write in accept-edits must still auto-approve"
    );

    // 6. Sandboxed modes (`always-approve`, `auto`) also carry protected-write ask
    // rules; `full-access` and command/write-restricted modes do not.
    for sandbox_mode in ["always-approve", "auto"] {
        let sid = h
            .call(
                "session.create",
                json!({
                    "agent": "antigravity",
                    "transport": "antigravity_server",
                    "workspacePath": workspace.to_str().unwrap(),
                    "permissionMode": sandbox_mode
                }),
            )
            .await["snapshot"]["sessionId"]
            .as_str()
            .unwrap()
            .to_owned();
        h.call(
            "session.directories.change",
            json!({
                "sessionId": sid,
                "directory": extra_dir.to_str().unwrap(),
                "remove": false
            }),
        )
        .await;
        let before = h.sent("SendUserCascadeMessage").len();
        let tid = h
            .call(
                "turn.start",
                json!({"sessionId": sid, "prompt": "check sandbox mode"}),
            )
            .await["turnId"]
            .clone();
        h.wait_event(|ev| ev["turnId"] == tid && ev["event"]["type"] == "turn_completed")
            .await;
        let sent = h.sent("SendUserCascadeMessage");
        assert_eq!(sent.len(), before + 1);
        assert_customization_ask(&sent[before], sandbox_mode);
    }

    let cases = [
        ("ask", Some(json!(["write_file(*)"]))),
        ("full-access", None),
    ];
    for (mode, expected_ask) in cases {
        let create_params = json!({
            "agent": "antigravity",
            "transport": "antigravity_server",
            "workspacePath": workspace.to_str().unwrap(),
            "permissionMode": mode
        });
        let sid = h.call("session.create", create_params).await["snapshot"]["sessionId"]
            .as_str()
            .unwrap()
            .to_owned();
        let before = h.sent("SendUserCascadeMessage").len();
        let tid = h
            .call(
                "turn.start",
                json!({"sessionId": sid, "prompt": "check mode"}),
            )
            .await["turnId"]
            .clone();
        h.wait_event(|ev| ev["turnId"] == tid && ev["event"]["type"] == "turn_completed")
            .await;
        let sent = h.sent("SendUserCascadeMessage");
        assert_eq!(sent.len(), before + 1);
        assert_eq!(
            sent[before].pointer(
                "/cascadeConfig/plannerConfig/toolConfig/permissionConfig/effectiveGrants/ask"
            ),
            expected_ask.as_ref(),
            "mode={mode}: {}",
            sent[before]
        );
    }

    h.shutdown().await;
}
