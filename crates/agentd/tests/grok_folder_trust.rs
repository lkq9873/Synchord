//! Grok Build's folder trust through production dispatch: Synchord says it can
//! ask, Grok's question reaches the person as a question about the
//! conversation, and the answer reaches Grok. A folder trusted before the
//! first message starts the conversation afresh on a new Grok conversation,
//! so its instructions count from that message; one trusted later says they
//! count from the next conversation. A local fixture that answers as Grok 1.0.46 did; no
//! credentials, model or live Grok.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const UNTRUSTED: &str = "Grok Build is working without this folder's instructions and settings, because the folder is not trusted.";
const TRUSTED_LATER: &str = "Grok Build trusts this folder now. Its MCP servers and hooks are loaded; its instructions and skills apply from your next conversation here.";

struct Desktop {
    root: tempfile::TempDir,
    _child: Child,
    client: RpcClient,
    inbox: RpcInbox,
    released: Vec<Value>,
}

impl Desktop {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("grok-fixture");
        std::fs::write(&fixture, include_str!("fixtures/grok-folder-trust.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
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
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        Self {
            root,
            _child: child,
            client,
            inbox,
            released: Vec::new(),
        }
    }

    /// A folder with instructions for Grok.
    fn folder(&self, name: &str) -> std::path::PathBuf {
        let folder = self.root.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("AGENTS.md"), "# Rules\n").unwrap();
        folder
    }

    async fn call(&self, method: &str, params: Value) -> Value {
        timeout(Duration::from_secs(20), self.client.call(method, params))
            .await
            .unwrap()
            .unwrap()
    }

    async fn create(&self, folder: &Path) -> Value {
        self.call(
            "session.create",
            json!({"workspacePath": folder, "agent": "grok"}),
        )
        .await["snapshot"]["sessionId"]
            .clone()
    }

    /// The question agentd asks, answered with `answer`.
    async fn answer(&mut self, answer: Value) -> Value {
        timeout(Duration::from_secs(10), async {
            loop {
                match self.inbox.recv().await.expect("agentd stays connected") {
                    RpcInbound::Request(request) if request.method == "input.request" => {
                        self.client
                            .respond_success(request.id, answer.clone())
                            .await
                            .unwrap();
                        return request.params;
                    }
                    RpcInbound::Notification(notification)
                        if notification.method == "session.released" =>
                    {
                        self.released.push(notification.params["sessionId"].clone());
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("agentd asks")
    }

    /// Until `session` is let go of, or the wait ends.
    async fn released(&mut self, session: &Value, wait: Duration) -> bool {
        let _ = timeout(wait, async {
            while !self.released.contains(session) {
                match self.inbox.recv().await.expect("agentd stays connected") {
                    RpcInbound::Notification(notification)
                        if notification.method == "session.released" =>
                    {
                        self.released.push(notification.params["sessionId"].clone());
                    }
                    RpcInbound::Request(request) => panic!("unexpected question: {request:?}"),
                    _ => {}
                }
            }
        })
        .await;
        self.released.contains(session)
    }

    async fn events(&self, session: &Value) -> Vec<Value> {
        self.call(
            "session.events",
            json!({"sessionId": session, "afterSeq": 0}),
        )
        .await["events"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// What Grok says to `prompt`.
    async fn reply(&self, session: &Value, prompt: &str) -> String {
        let before = self.events(session).await.len();
        let turn = self
            .call(
                "turn.start",
                json!({"sessionId": session, "prompt": prompt}),
            )
            .await["turnId"]
            .clone();
        timeout(Duration::from_secs(10), async {
            loop {
                let events = self.events(session).await;
                if events[before..].iter().any(|event| {
                    event["turnId"] == turn && event["event"]["type"] == "turn_completed"
                }) {
                    return events[before..]
                        .iter()
                        .filter(|event| event["event"]["type"] == "agent_message_chunk")
                        .map(|event| event["event"]["text"].as_str().unwrap().to_owned())
                        .collect();
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the turn ends")
    }

    async fn notices(&self, session: &Value) -> Vec<String> {
        self.events(session)
            .await
            .iter()
            .filter(|event| event["event"]["type"] == "notice")
            .map(|event| event["event"]["text"].as_str().unwrap().to_owned())
            .collect()
    }

    /// What the fixture was told, by line.
    fn told(&self, file: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join(file))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    async fn shut_down(self) {
        let _ = timeout(
            Duration::from_secs(5),
            self.client.call("agentd.shutdown", json!({})),
        )
        .await;
    }
}

#[tokio::test]
async fn a_folder_trusted_before_the_first_message_has_its_instructions_from_it() {
    let mut desktop = Desktop::new().await;
    let folder = desktop.folder("repo");
    let session = desktop.create(&folder).await;
    let asked = desktop
        .answer(json!({"action": "accept", "values": {"decision": "trust"}}))
        .await;
    // Synchord said it can ask.
    assert_eq!(
        desktop.told("grok-initialize.jsonl")[0]["clientCapabilities"]["_meta"]["x.ai/folderTrust"],
        json!({"interactive": true})
    );
    // A question about the conversation, not a turn's.
    assert_eq!(asked["sessionId"], session);
    assert!(asked.get("turnId").is_none(), "{asked}");
    assert_eq!(asked["title"], "Trust this folder for Grok Build?");
    let field = &asked["fields"][0];
    assert_eq!(field["label"], folder.to_str().unwrap());
    assert_eq!(field["description"], "Found in it: project instructions.");
    assert_eq!(field["choices"][0]["value"], "trust");
    assert_eq!(field["choices"][1]["value"], "reject");

    // Grok is told, and the unused conversation starts afresh in place, on
    // a Grok conversation begun after the trust.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let begun = || {
        desktop
            .told("grok-opened.jsonl")
            .iter()
            .filter(|opened| opened["method"] == "session/new")
            .count()
    };
    while begun() < 2 && tokio::time::Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    assert_eq!(begun(), 2);
    assert_eq!(
        desktop.told("grok-trust.jsonl"),
        [json!({"sessionId": "trust-session-1", "outcome": "trust"})]
    );
    assert_eq!(desktop.reply(&session, "hello").await, "instructions: yes");
    assert!(desktop.notices(&session).await.is_empty());
    assert!(!desktop.released(&session, Duration::from_millis(200)).await);
    desktop.shut_down().await;
}

/// Grok lists its own options after a model change, the model and the effort
/// (1.0.46). Taken for the whole, that list took the permission mode away,
/// and a conversation created with a model did not start afresh once its
/// folder was trusted ("it reports no permission mode to start with"): found
/// with the real CLI on 2026-10-06, a trusted folder's skill missing.
#[tokio::test]
async fn a_conversation_created_with_a_model_keeps_its_mode_and_starts_afresh_once_trusted() {
    let mut desktop = Desktop::new().await;
    let folder = desktop.folder("repo");
    let created = desktop
        .call(
            "session.create",
            json!({"workspacePath": folder, "agent": "grok", "model": "grok-4.5", "reasoningEffort": "low"}),
        )
        .await;
    let session = created["snapshot"]["sessionId"].clone();
    // The lists of options the conversation was given, by their ids.
    let lists = |events: Vec<Value>| -> Vec<Vec<String>> {
        events
            .iter()
            .filter(|event| event["event"]["type"] == "config_options_changed")
            .map(|event| {
                event["event"]["config_options"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|option| option["id"].as_str().unwrap().to_owned())
                    .collect()
            })
            .collect()
    };
    // Grok's own list has arrived before the person decides.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while lists(desktop.events(&session).await).len() < 2 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "Grok's list arrives"
        );
        tokio::task::yield_now().await;
    }
    desktop
        .answer(json!({"action": "accept", "values": {"decision": "trust"}}))
        .await;
    let begun = || {
        desktop
            .told("grok-opened.jsonl")
            .iter()
            .filter(|opened| opened["method"] == "session/new")
            .count()
    };
    while begun() < 2 && tokio::time::Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    assert_eq!(begun(), 2);
    assert_eq!(desktop.reply(&session, "hello").await, "instructions: yes");
    assert!(desktop.notices(&session).await.is_empty());
    // Every list has the conversation's mode and Plan beside Grok's own two.
    let lists = lists(desktop.events(&session).await);
    for list in &lists {
        for id in ["model", "reasoning_effort", "permission_mode", "mode"] {
            assert!(list.iter().any(|listed| listed == id), "{id} in {lists:?}");
        }
    }
    desktop.shut_down().await;
}

#[tokio::test]
async fn a_folder_left_untrusted_says_so_and_a_later_trust_counts_from_the_next_conversation() {
    let mut desktop = Desktop::new().await;
    let folder = desktop.folder("repo");
    let session = desktop.create(&folder).await;
    // Put off: Grok is told nothing was decided, and asks again.
    desktop
        .answer(json!({"action": "cancel", "values": {}}))
        .await;
    assert_eq!(desktop.reply(&session, "hello").await, "instructions: no");
    assert_eq!(desktop.notices(&session).await, [UNTRUSTED]);
    assert_eq!(
        desktop.told("grok-trust.jsonl"),
        [json!({"sessionId": "trust-session-1", "outcome": "error"})]
    );

    // Opened again, it is asked again; trusted now, this conversation keeps
    // its process and says when the instructions count.
    desktop
        .call("session.close", json!({"sessionId": session}))
        .await;
    desktop
        .call("session.open", json!({"sessionId": session}))
        .await;
    desktop
        .answer(json!({"action": "accept", "values": {"decision": "trust"}}))
        .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while desktop.notices(&session).await.len() < 2 && tokio::time::Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    assert_eq!(desktop.notices(&session).await, [UNTRUSTED, TRUSTED_LATER]);
    assert!(!desktop.released(&session, Duration::from_millis(500)).await);
    assert_eq!(desktop.reply(&session, "again").await, "instructions: no");
    let next = desktop.create(&folder).await;
    assert_eq!(
        desktop.reply(&next, "hello").await,
        "instructions: yes",
        "{:?} {:?}",
        desktop.told("grok-trust.jsonl"),
        desktop.told("grok-opened.jsonl")
    );
    desktop.shut_down().await;
}

#[tokio::test]
async fn a_folder_not_trusted_is_not_asked_about_again_by_the_same_grok() {
    let mut desktop = Desktop::new().await;
    let folder = desktop.folder("repo");
    let session = desktop.create(&folder).await;
    desktop
        .answer(json!({"action": "accept", "values": {"decision": "reject"}}))
        .await;
    assert_eq!(desktop.reply(&session, "hello").await, "instructions: no");
    assert_eq!(desktop.notices(&session).await, [UNTRUSTED]);
    let next = desktop.create(&folder).await;
    assert_eq!(desktop.reply(&next, "hello").await, "instructions: no");
    assert_eq!(
        desktop.told("grok-trust.jsonl"),
        [json!({"sessionId": "trust-session-1", "outcome": "reject"})]
    );
    desktop.shut_down().await;
}
