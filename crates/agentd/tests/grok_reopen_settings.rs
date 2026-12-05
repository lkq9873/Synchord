//! A reopened Grok conversation keeps the model, effort, context window and
//! permission mode it was given. Codex lost its sandbox on a new process
//! this way. The fixture stands in for a catalog with two windows; no
//! credentials and no live Grok.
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
    inbox: RpcInbox,
    scenario: String,
}

impl Harness {
    async fn new(scenario: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut harness = Self::spawn(root, scenario).await;
        harness.scenario = scenario.to_owned();
        harness
    }

    async fn spawn(root: tempfile::TempDir, scenario: &str) -> Self {
        let fixture = root.path().join("grok-fixture");
        if !fixture.exists() {
            std::fs::write(&fixture, include_str!("fixtures/grok-reopen-settings.py")).unwrap();
            std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_GROK_PATH", &fixture)
            .env("GROK_FIXTURE_SCENARIO", scenario)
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
            inbox,
            scenario: scenario.to_owned(),
        }
    }

    /// A second agentd, the Codex failure: a new process resumes the same
    /// conversation. The first process is gone, so this is not a shared host.
    async fn restart(mut self) -> Self {
        let _ = timeout(
            Duration::from_secs(3),
            rpc(&self.client, "agentd.shutdown", json!({})),
        )
        .await;
        let _ = timeout(Duration::from_secs(3), self.child.wait()).await;
        if let Ok(pid) = std::fs::read_to_string(self.root.path().join("grok-pid")) {
            let _ = Command::new("kill").arg(pid.trim()).status().await;
        }
        let scenario = self.scenario.clone();
        let Harness {
            root,
            child,
            client,
            inbox,
            scenario: _scenario,
        } = self;
        drop((child, client, inbox));
        Self::spawn(root, &scenario).await
    }

    async fn create(&self, model: Option<&str>, effort: Option<&str>, mode: Option<&str>) -> Value {
        let mut params = json!({"workspacePath": self.root.path(), "agent": "grok"});
        if let Some(model) = model {
            params["model"] = json!(model);
        }
        if let Some(effort) = effort {
            params["reasoningEffort"] = json!(effort);
        }
        if let Some(mode) = mode {
            params["permissionMode"] = json!(mode);
        }
        rpc(&self.client, "session.create", params).await
    }

    async fn open(&self, session: &Value) -> Value {
        rpc(&self.client, "session.open", json!({"sessionId": session})).await
    }

    async fn close_session(&self, session: &Value) {
        rpc(&self.client, "session.close", json!({"sessionId": session})).await;
    }

    fn models(&self) -> Vec<Value> {
        jsonl(self.root.path(), "grok-models.jsonl")
    }

    fn sandboxes(&self) -> Vec<Option<String>> {
        jsonl(self.root.path(), "grok-argv.jsonl")
            .into_iter()
            .map(|row| row["sandbox"].as_str().map(str::to_owned))
            .collect()
    }
}

fn jsonl(root: &std::path::Path, name: &str) -> Vec<Value> {
    let path = root.join(name);
    if !path.exists() {
        return Vec::new();
    }
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(20), client.call(method, params))
        .await
        .unwrap_or_else(|_| panic!("{method} timed out"))
        .unwrap_or_else(|error| panic!("{method} failed: {error}"))
}

fn option<'a>(snapshot: &'a Value, id: &str) -> &'a Value {
    snapshot["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == id)
        .unwrap_or_else(|| panic!("{id} missing from {snapshot}"))
}

fn value_of(option: &Value) -> String {
    option["currentValue"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| option["currentValue"]["value"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn settings(snapshot: &Value) -> (String, String, String, String) {
    (
        value_of(option(snapshot, "model")),
        value_of(option(snapshot, "reasoning_effort")),
        value_of(option(snapshot, "context_window")),
        value_of(option(snapshot, "permission_mode")),
    )
}

const WANTED: (&str, &str, &str, &str) = ("grok-4.6", "high", "500000", "always-approve-sandboxed");

async fn chosen(h: &Harness, session: &Value) -> (String, String, String, String) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let snapshot = rpc(&h.client, "session.snapshot", json!({"sessionId": session})).await;
        let got = settings(&snapshot);
        if got
            == (
                WANTED.0.into(),
                WANTED.1.into(),
                WANTED.2.into(),
                WANTED.3.into(),
            )
            || tokio::time::Instant::now() >= deadline
        {
            return got;
        }
        tokio::task::yield_now().await;
    }
}

async fn settle_inbox(inbox: &mut RpcInbox) {
    let _ = timeout(Duration::from_millis(200), async {
        while inbox.recv().await.is_some() {}
    })
    .await;
}

#[tokio::test]
async fn image_input_capability_follows_the_process_and_the_actual_prompt_content() {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aEVEAAAAASUVORK5CYII=";
    let mut h = Harness::new("normal").await;
    let created = h.create(None, None, None).await;
    let session = created["snapshot"]["sessionId"].clone();
    assert_eq!(created["snapshot"]["acceptsImagePrompts"], true);
    assert_eq!(created["snapshot"]["imageInputSupported"], false);
    for declared in [Some(false), Some(true), Some(false), None] {
        h.close_session(&session).await;
        std::fs::write(
            h.root.path().join("image-input-supported"),
            serde_json::to_vec(&declared).unwrap(),
        )
        .unwrap();
        h = h.restart().await;
        h.open(&session).await;
        let snapshot = rpc(&h.client, "session.snapshot", json!({"sessionId":session})).await;
        assert_eq!(snapshot["acceptsImagePrompts"], true);
        assert_eq!(
            snapshot.get("imageInputSupported"),
            declared.map(Value::Bool).as_ref()
        );
        let previous = jsonl(h.root.path(), "grok-prompts.jsonl").len();
        rpc(
            &h.client,
            "turn.start",
            json!({"sessionId":session,"prompt":"Look at this image", "attachments":[
                {"type":"image","name":"shot.png","media_type":"image/png","data_base64":PNG}
            ]}),
        )
        .await;
        let sent = timeout(Duration::from_secs(5), async {
            loop {
                let rows = jsonl(h.root.path(), "grok-prompts.jsonl");
                if rows.len() > previous {
                    let snapshot =
                        rpc(&h.client, "session.snapshot", json!({"sessionId":session})).await;
                    if snapshot["turns"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|turn| turn["status"] != "running")
                    {
                        break rows.last().unwrap()["prompt"].clone();
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        if declared == Some(true) {
            let image = sent
                .as_array()
                .unwrap()
                .iter()
                .find(|part| part["type"] == "image")
                .unwrap();
            assert_eq!(image["mimeType"], "image/png");
            assert_eq!(image["data"], PNG);
        } else {
            let file = sent
                .as_array()
                .unwrap()
                .iter()
                .find(|part| part["type"] == "resource")
                .unwrap();
            assert_eq!(file["resource"]["mimeType"], "image/png");
            assert_eq!(file["resource"]["blob"], PNG);
            assert!(
                !sent
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|part| part["type"] == "image")
            );
        }
    }
    rpc(&h.client, "agentd.shutdown", json!({})).await;
    timeout(Duration::from_secs(10), h.child.wait())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn a_reopened_conversation_keeps_model_effort_window_and_sandbox() {
    let mut h = Harness::new("normal").await;
    let created = h
        .create(
            Some("grok-4.6"),
            Some("high"),
            Some("always-approve-sandboxed"),
        )
        .await;
    let session = created["snapshot"]["sessionId"].clone();
    rpc(
        &h.client,
        "session.setConfigOption",
        json!({"sessionId": session, "configId": "context_window", "value": "500000"}),
    )
    .await;
    assert_eq!(
        chosen(&h, &session).await,
        (
            "grok-4.6".into(),
            "high".into(),
            "500000".into(),
            "always-approve-sandboxed".into()
        )
    );

    // Another conversation on the same process does not inherit these.
    let other = h.create(None, None, Some("always-approve-sandboxed")).await;
    let other_id = other["snapshot"]["sessionId"].clone();
    assert_eq!(settings(&other["snapshot"]).0, "grok-4.5");
    assert_ne!(settings(&other["snapshot"]).0, "grok-4.6");

    let calls = h.models().len();
    h.close_session(&session).await;
    h.close_session(&other_id).await;
    let reopened = h.open(&session).await;
    assert_eq!(reopened["snapshot"]["sessionId"], session);
    assert_eq!(
        chosen(&h, &session).await,
        (
            "grok-4.6".into(),
            "high".into(),
            "500000".into(),
            "always-approve-sandboxed".into()
        ),
        "same process"
    );
    assert_eq!(
        h.models().len(),
        calls,
        "a load that reports the choice is not set again: {:?}",
        h.models()
    );

    h.close_session(&session).await;
    settle_inbox(&mut h.inbox).await;
    let h = h.restart().await;
    let reopened = h.open(&session).await;
    assert_eq!(
        chosen(&h, &session).await,
        (
            "grok-4.6".into(),
            "high".into(),
            "500000".into(),
            "always-approve-sandboxed".into()
        ),
        "new process: {:?}",
        h.sandboxes()
    );
    assert_eq!(
        h.sandboxes().last().cloned().flatten().as_deref(),
        Some("workspace"),
        "sandbox must not fall back to full access: {:?}",
        h.sandboxes()
    );
    let _ = reopened;
}

#[tokio::test]
async fn an_omitted_window_and_effort_are_put_back() {
    let mut h = Harness::new("omit").await;
    let created = h
        .create(
            Some("grok-4.6"),
            Some("high"),
            Some("always-approve-sandboxed"),
        )
        .await;
    let session = created["snapshot"]["sessionId"].clone();
    rpc(
        &h.client,
        "session.setConfigOption",
        json!({"sessionId": session, "configId": "context_window", "value": "500000"}),
    )
    .await;
    assert_eq!(chosen(&h, &session).await.2, "500000");
    h.close_session(&session).await;
    h.open(&session).await;
    assert_eq!(
        chosen(&h, &session).await,
        (
            "grok-4.6".into(),
            "high".into(),
            "500000".into(),
            "always-approve-sandboxed".into()
        )
    );
    let last = h.models().last().cloned().unwrap_or(json!({}));
    assert_eq!(last["modelId"], "grok-4.6");
    assert_eq!(last["effort"], "high");
    assert_eq!(last["contextWindow"], 500000, "{last}");
    settle_inbox(&mut h.inbox).await;
}

#[tokio::test]
async fn a_missed_load_reapplies_the_saved_choice_on_the_fresh_session() {
    let mut h = Harness::new("load-miss").await;
    let created = h
        .create(Some("grok-4.6"), Some("high"), Some("default"))
        .await;
    let session = created["snapshot"]["sessionId"].clone();
    rpc(
        &h.client,
        "session.setConfigOption",
        json!({"sessionId": session, "configId": "context_window", "value": "500000"}),
    )
    .await;
    h.close_session(&session).await;
    let reopened = h.open(&session).await;
    assert_eq!(
        chosen(&h, &session).await,
        (
            "grok-4.6".into(),
            "high".into(),
            "500000".into(),
            "default".into()
        ),
        "replacement snapshot: {}",
        reopened
    );
    let prompts: Vec<String> = jsonl(h.root.path(), "grok-prompts.jsonl")
        .into_iter()
        .filter_map(|row| row["text"].as_str().map(str::to_owned))
        .collect();
    assert!(
        prompts
            .iter()
            .any(|text| text.trim() == "/always-approve off"),
        "asking is applied again on the fresh session: {prompts:?}"
    );
    assert!(
        h.sandboxes().iter().all(|mode| mode.is_none()),
        "asking does not set a sandbox: {:?}",
        h.sandboxes()
    );
    settle_inbox(&mut h.inbox).await;
}
