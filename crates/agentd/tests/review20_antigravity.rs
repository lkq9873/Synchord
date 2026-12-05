//! Antigravity's start-time appended prompt, and the turn configuration the
//! person's words to a subagent carry: each test holds a case found wrong.
//!
//! The stand-in language server under a temporary home: no account, no
//! model, nothing sent anywhere but that stand-in.
#![cfg(unix)]

use std::{os::unix::fs::PermissionsExt, path::PathBuf, process::Stdio, time::Duration};

use serde_json::{Value, json};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const HANG: Duration = Duration::from_secs(30);
const APPENDED: &str =
    "/cascadeConfig/plannerConfig/promptSectionCustomizationConfig/appendPromptSections";
const GRANTS: &str = "/cascadeConfig/plannerConfig/toolConfig/permissionConfig/effectiveGrants";

struct Harness {
    root: tempfile::TempDir,
    _child: Child,
    client: RpcClient,
    inbox: RpcInbox,
}

impl Harness {
    /// A service whose desktop says it hosts these tools.
    async fn new(capabilities: Value) -> Self {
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
            _child: child,
            client,
            inbox,
        };
        harness
            .call(
                "agentd.initialize",
                json!({"clientCapabilities": capabilities}),
            )
            .await;
        harness
    }

    /// Calls the service while draining inbound frames from the desktop pipe.
    async fn call(&mut self, method: &str, params: Value) -> Value {
        timeout(HANG, async {
            let client = self.client.clone();
            let pending = client.call(method, params);
            tokio::pin!(pending);
            loop {
                tokio::select! {
                    biased;
                    inbound = self.inbox.recv() => {
                        let _ = inbound.expect("agentd inbox open");
                    }
                    answered = &mut pending => {
                        return answered.unwrap_or_else(|error| panic!("{method} failed: {error}"));
                    }
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{method} was not answered"))
    }

    /// A new Antigravity conversation in a folder of its own.
    async fn create(&mut self, more: Value) -> Value {
        let workspace = self.root.path().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&workspace).unwrap();
        let mut params = json!({"agent":"antigravity","transport":"antigravity_server",
            "workspacePath":workspace,"model":"Gemini 3.6 Flash (Low)"});
        params
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        self.call("session.create", params).await["snapshot"]["sessionId"].clone()
    }

    async fn start(&mut self, id: &Value, prompt: &str) -> Value {
        self.call("turn.start", json!({"sessionId":id,"prompt":prompt}))
            .await["turnId"]
            .clone()
    }

    async fn until(&mut self, id: &Value, predicate: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let deadline = tokio::time::Instant::now() + HANG;
        loop {
            let events = self
                .call("session.events", json!({"sessionId":id,"afterSeq":0}))
                .await["events"]
                .as_array()
                .unwrap()
                .clone();
            if predicate(&events) {
                return events;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "expected event; the conversation has {events:?}"
            );
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }

    /// What the stand-in server was sent under this method, in order.
    fn sent(&self, method: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("fixture-requests"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|request| request["method"] == method)
            .map(|request| request["body"].clone())
            .collect()
    }

    /// A conversation with one subagent at work: its task id.
    async fn with_a_subagent_at_work(&mut self, id: &Value) -> Value {
        let turn = self.start(id, "delegate long").await;
        let events = self
            .until(id, |events| {
                events
                    .iter()
                    .any(|e| e["turnId"] == turn && e["event"]["type"] == "turn_completed")
                    && tasks(events).is_some_and(|tasks| {
                        tasks["liveBackground"]
                            .as_array()
                            .is_some_and(|live| live.len() == 1)
                    })
            })
            .await;
        tasks(&events).unwrap()["items"][0]["id"].clone()
    }
}

/// The tasks as last told.
fn tasks(events: &[Value]) -> Option<&Value> {
    events
        .iter()
        .rfind(|e| e["event"]["type"] == "tasks_changed")
        .map(|e| &e["event"]["tasks"])
}

/// The person's own words to a subagent (`task.message`) are a request of
/// their own to the server, with a configuration of its own. The appended
/// prompt the conversation started with goes with every other request of the
/// conversation, and the subagent the model starts is given it by the server
/// (measured on 2.34.0); the request that carries the person's words to that
/// subagent leaves it out, so the run it begins is without the instructions
/// the person appended.
#[tokio::test]
async fn the_persons_words_to_a_subagent_carry_the_appended_prompt() {
    let mut h = Harness::new(json!({"browserToolsV1": false})).await;
    let prompt = "Never touch the vendor folder.";
    let sections = json!([{"title": "user_appended_instructions", "content": prompt}]);
    let id = h
        .create(json!({"permissionMode":"full-access","appendSystemPrompt":prompt}))
        .await;
    let task = h.with_a_subagent_at_work(&id).await;

    // The conversation's own turn carried both.
    let own = h
        .sent("SendUserCascadeMessage")
        .into_iter()
        .find(|sent| sent["cascadeId"] != task)
        .expect("the conversation's own turn");
    assert_eq!(own.pointer(APPENDED), Some(&sections));
    let denied = own.pointer(&format!("{GRANTS}/deny")).cloned();
    assert!(denied.is_some(), "Synchord's state is denied: {own}");

    let told = h
        .call(
            "task.message",
            json!({"sessionId":id,"taskId":task,"prompt":"Also write a note."}),
        )
        .await;
    assert_eq!(told["accepted"], true);
    let carried = h
        .sent("SendUserCascadeMessage")
        .into_iter()
        .rfind(|sent| sent["cascadeId"] == task)
        .expect("the person's words to the subagent");
    // What its own turn denies goes with it.
    assert_eq!(carried.pointer(&format!("{GRANTS}/deny")), denied.as_ref());
    assert_eq!(
        carried.pointer(APPENDED),
        Some(&sections),
        "the request that carries the person's words to a subagent leaves the appended prompt out; \
         its configuration is {}",
        carried["cascadeConfig"]
    );
}

/// The same request in `ask` mode. Every request of the conversation names
/// file writes as asked about (`effectiveGrants.ask`), which is what tells
/// `ask` from `accept-edits` under the one preset both use; the request that
/// carries the person's words to a subagent names nothing, so the run it
/// begins is under the preset alone, whose own grants let writes inside the
/// workspace through unasked (`policy::apply_turn_permission_config`).
#[tokio::test]
async fn the_persons_words_to_a_subagent_keep_file_writes_asked_about_in_ask_mode() {
    let mut h = Harness::new(json!({"browserToolsV1": false})).await;
    let asked = json!(["write_file(*)"]);
    let id = h.create(json!({"permissionMode":"ask"})).await;
    let task = h.with_a_subagent_at_work(&id).await;

    let own = h
        .sent("SendUserCascadeMessage")
        .into_iter()
        .find(|sent| sent["cascadeId"] != task)
        .expect("the conversation's own turn");
    assert_eq!(own.pointer(&format!("{GRANTS}/ask")), Some(&asked));

    let told = h
        .call(
            "task.message",
            json!({"sessionId":id,"taskId":task,"prompt":"Also write a note."}),
        )
        .await;
    assert_eq!(told["accepted"], true);
    let carried = h
        .sent("SendUserCascadeMessage")
        .into_iter()
        .rfind(|sent| sent["cascadeId"] == task)
        .expect("the person's words to the subagent");
    assert_eq!(
        carried.pointer(&format!("{GRANTS}/ask")),
        Some(&asked),
        "in ask mode the request that carries the person's words to a subagent does not name file \
         writes as asked about; its configuration is {}",
        carried["cascadeConfig"]
    );
}
