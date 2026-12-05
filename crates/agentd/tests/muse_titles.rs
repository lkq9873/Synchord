//! A Muse Code conversation's title, through the production session and
//! title watcher. Muse names nothing: what it keeps is the first prompt. So
//! as the first prompt is sent, its first words name the conversation and
//! Synchord asks Muse's least model once for a few words, in a host of its
//! own that keeps no session, unless the person turned that off. The stand-in answers as Muse Code 1.4.6 was measured to; no account, no model.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, connect_rpc};
use tokio::{
    process::{Child, Command},
    sync::mpsc::{UnboundedReceiver, unbounded_channel},
    time::{sleep, timeout},
};

/// Muse's cached catalog, which is where a model's effort tiers are read.
const CATALOG: &str = r#"{"schema_version":1,"provider_id":"meta","rows":[
  {"model_id":"muse-wonder-1.0","visibility":"visible","is_default":true,
   "reasoning_effort_variants":[{"tier":"high"},{"tier":"max"}]},
  {"model_id":"muse-spark-1.2","visibility":"visible",
   "reasoning_effort_variants":[{"tier":"high"},{"tier":"low"},{"tier":"medium"},{"tier":"minimal"}]}
]}"#;

const PROMPT: &str = "The sign-in page hangs for half a minute and then says the request timed out; find out why and fix it";

/// The first words the service names a conversation by (`sessionTitle.ts`).
fn first_words(prompt: &str) -> String {
    let collapsed = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed
        .chars()
        .take(64)
        .collect::<String>()
        .trim()
        .to_owned()
}

struct Harness {
    root: tempfile::TempDir,
    _child: Child,
    client: RpcClient,
    titles: UnboundedReceiver<Value>,
}

impl Harness {
    async fn new(answer: &str) -> Self {
        Self::with(answer, &[]).await
    }

    async fn with(answer: &str, environment: &[(&str, &str)]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("muse");
        std::fs::write(&fixture, include_str!("fixtures/muse-titles.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
        let catalog = root.path().join(".local/share/muse/model-catalog");
        std::fs::create_dir_all(&catalog).unwrap();
        std::fs::write(catalog.join("meta.json"), CATALOG).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_MUSE_PATH", &fixture)
            .env("MUSE_TITLE", answer);
        for (key, value) in environment {
            command.env(key, value);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let (sender, titles) = unbounded_channel();
        tokio::spawn(async move {
            while let Some(inbound) = inbox.recv().await {
                if let RpcInbound::Notification(notification) = inbound
                    && notification.method == "session.titleChanged"
                {
                    let _ = sender.send(notification.params);
                }
            }
        });
        Self {
            root,
            _child: child,
            client,
            titles,
        }
    }

    async fn create(&self) -> Value {
        let created = rpc(
            &self.client,
            "session.create",
            json!({"workspacePath": self.root.path(), "agent": "muse", "transport": "msp"}),
        )
        .await;
        created["snapshot"]["sessionId"].clone()
    }

    /// A whole turn: started, and its end journaled.
    async fn turn(&self, session: &Value, prompt: &str) {
        let started = rpc(
            &self.client,
            "turn.start",
            json!({"sessionId": session, "prompt": prompt}),
        )
        .await;
        timeout(Duration::from_secs(10), async {
            loop {
                let events = rpc(
                    &self.client,
                    "session.events",
                    json!({"sessionId": session, "afterSeq": 0}),
                )
                .await;
                if events["events"].as_array().unwrap().iter().any(|event| {
                    event["turnId"] == started["turnId"]
                        && event["event"]["type"] == "turn_completed"
                }) {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the turn {prompt:?} did not end"));
    }

    async fn title_changed(&mut self) -> Value {
        timeout(Duration::from_secs(10), self.titles.recv())
            .await
            .expect("a title was published")
            .expect("agentd is running")
    }

    /// Nothing more is published. There is nothing to wait for but time:
    /// long enough for the read at a turn's end and a title host's whole
    /// life on an idle machine, and a slower one can only pass.
    async fn no_more_titles(&mut self) {
        sleep(Duration::from_millis(800)).await;
        assert!(self.titles.try_recv().is_err());
    }

    /// The conversation as the list has it: its title and whose it is.
    async fn saved(&self, session: &Value) -> (Value, Value) {
        let state = rpc(&self.client, "state.snapshot", json!({})).await;
        let row = state["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| &row["sessionId"] == session)
            .expect("the conversation is saved")
            .clone();
        (row["title"].clone(), row["titleSource"].clone())
    }

    async fn settings(&self) -> Value {
        rpc(&self.client, "state.snapshot", json!({})).await["settings"].clone()
    }

    /// What the title hosts were started as and asked.
    fn title_calls(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("title-calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn title_requests(&self, method: &str) -> Vec<Value> {
        self.title_calls()
            .into_iter()
            .filter(|entry| entry["request"]["method"] == method)
            .map(|entry| entry["request"]["params"].clone())
            .collect()
    }
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(20), client.call(method, params))
        .await
        .unwrap_or_else(|_| panic!("{method} timed out"))
        .unwrap_or_else(|error| panic!("{method} failed: {error}"))
}

#[tokio::test]
async fn the_first_turn_is_named_once_by_muses_least_model() {
    let mut h = Harness::new("plain").await;
    let session = h.create().await;

    h.turn(&session, PROMPT).await;
    // The first words come first, and stand if nothing better does.
    assert_eq!(
        h.title_changed().await,
        json!({"sessionId": session, "title": first_words(PROMPT), "titleSource": "derived"})
    );
    assert_eq!(
        h.title_changed().await,
        json!({"sessionId": session, "title": "Fix the login timeout", "titleSource": "generated"})
    );
    assert_eq!(
        h.saved(&session).await,
        (json!("Fix the login timeout"), json!("generated"))
    );

    // One host, which keeps no session, in a folder of Synchord's that holds
    // nothing: not the person's workspace.
    let started: Vec<Value> = h
        .title_calls()
        .into_iter()
        .filter_map(|entry| entry.get("started").cloned())
        .collect();
    assert_eq!(started.len(), 1, "{started:?}");
    assert_eq!(
        started[0]["args"],
        json!([
            "serve",
            "--no-session-log",
            "--disable-write",
            "--disable-shell"
        ])
    );
    let workspace = h
        .root
        .path()
        .join("state/conversation-titles/muse-workspace");
    assert_eq!(
        std::fs::canonicalize(started[0]["cwd"].as_str().unwrap()).unwrap(),
        std::fs::canonicalize(&workspace).unwrap()
    );
    assert_eq!(std::fs::read_dir(&workspace).unwrap().count(), 0);

    // The oldest model listed, at the lowest effort its catalog row has.
    let sessions = h.title_requests("session/start");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["modelId"], "muse-spark-1.2");
    assert_eq!(
        std::fs::canonicalize(sessions[0]["workspaceRoot"].as_str().unwrap()).unwrap(),
        std::fs::canonicalize(&workspace).unwrap()
    );
    let turns = h.title_requests("turn/start");
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0]["reasoningEffort"], "minimal");
    assert_eq!(turns[0]["sessionId"], "muse-title-session");
    // The prompt goes as quoted data, after the instruction.
    let asked = turns[0]["input"][0]["text"].as_str().unwrap();
    assert!(
        asked.starts_with("Name this coding conversation"),
        "{asked}"
    );
    assert!(
        asked.ends_with(&serde_json::to_string(PROMPT).unwrap()),
        "{asked}"
    );

    // A later turn asks for nothing, and Muse's first prompt, read again at
    // its end, does not take the generated title's place.
    h.turn(&session, "and add a test for it").await;
    h.no_more_titles().await;
    assert_eq!(h.title_requests("turn/start").len(), 1);
    assert_eq!(
        h.saved(&session).await,
        (json!("Fix the login timeout"), json!("generated"))
    );
}

/// The desktop names a new conversation by its first words as soon as they
/// are sent. Sent as a rename they were the person's own title: Muse was told
/// to rename its session, and no generated title could follow (the user's
/// conversation of 2026-10-14 kept "这个项目是做什么的？"). Said to be derived,
/// they stand until the generated title comes and are not given to Muse.
#[tokio::test]
async fn first_words_from_the_desktop_give_way_to_the_generated_title() {
    let mut h = Harness::new("plain").await;
    let session = h.create().await;
    let named = rpc(
        &h.client,
        "session.update",
        json!({"sessionId": session, "title": "The sign-in page hangs", "titleSource": "derived"}),
    )
    .await;
    assert_eq!(named["title"], "The sign-in page hangs");
    assert_eq!(named["titleSource"], "derived");

    h.turn(&session, PROMPT).await;
    // The desktop's first words stand until the generated title comes; Muse's
    // own (the whole prompt) adds nothing to them.
    assert_eq!(
        h.title_changed().await,
        json!({"sessionId": session, "title": "Fix the login timeout", "titleSource": "generated"})
    );
    let renames = || -> Vec<Value> {
        h.title_calls()
            .into_iter()
            .filter_map(|entry| entry.get("renamed").cloned())
            .collect()
    };
    assert!(renames().is_empty(), "{:?}", renames());

    // First words that come late name nothing: the conversation has a title.
    let late = rpc(
        &h.client,
        "session.update",
        json!({"sessionId": session, "title": "Late first words", "titleSource": "derived"}),
    )
    .await;
    assert_eq!(late["title"], "Fix the login timeout");
    assert_eq!(late["titleSource"], "generated");

    // A rename is still the person's, and Muse is told of it.
    let renamed = rpc(
        &h.client,
        "session.update",
        json!({"sessionId": session, "title": "Mine"}),
    )
    .await;
    assert_eq!(renamed["titleSource"], "user");
    timeout(Duration::from_secs(5), async {
        while renames() != vec![json!("Mine")] {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("Muse is told the person's name for the conversation");
}

/// What a client may say of a title is that it is derived, sent alone and
/// not empty; a cleared title is the person's, and first words do not undo it.
#[tokio::test]
async fn a_client_cannot_claim_another_source_and_a_cleared_title_stays_cleared() {
    let h = Harness::new("plain").await;
    let session = h.create().await;
    for refused in [
        json!({"sessionId": session, "title": "Named by a model", "titleSource": "generated"}),
        json!({"sessionId": session, "title": "Named by the Agent", "titleSource": "agent"}),
        json!({"sessionId": session, "title": "", "titleSource": "derived"}),
        json!({"sessionId": session, "title": "First words", "titleSource": "derived", "archived": true}),
    ] {
        let answer = timeout(
            Duration::from_secs(20),
            h.client.call("session.update", refused.clone()),
        )
        .await
        .unwrap();
        assert!(answer.is_err(), "{refused}: {answer:?}");
    }
    assert_eq!(h.saved(&session).await.0, json!(""));
    rpc(
        &h.client,
        "session.update",
        json!({"sessionId": session, "title": ""}),
    )
    .await;
    let kept = rpc(
        &h.client,
        "session.update",
        json!({"sessionId": session, "title": "First words", "titleSource": "derived"}),
    )
    .await;
    assert_eq!(kept["title"], "");
    assert_eq!(kept["titleSource"], "user");
}

/// Muse Code 1.4.7 names a model's tiers on its listed row: those are the
/// ones asked for, whatever its cached catalog still says of the model.
#[tokio::test]
async fn the_effort_is_the_lowest_the_listed_model_names() {
    let mut h = Harness::with("plain", &[("MUSE_LISTS_TIERS", "1")]).await;
    let session = h.create().await;
    h.turn(&session, PROMPT).await;
    assert_eq!(h.title_changed().await["titleSource"], "derived");
    assert_eq!(h.title_changed().await["titleSource"], "generated");
    let turns = h.title_requests("turn/start");
    assert_eq!(turns[0]["reasoningEffort"], "low", "{turns:?}");
}

/// The model and effort a person chose for Muse Code's titles are the ones
/// asked for; a model Muse no longer lists is asked for automatically.
#[tokio::test]
async fn the_persons_model_and_effort_are_asked_for_while_muse_lists_them() {
    for (chosen, model, effort) in [
        (
            json!({"model": "muse-wonder-1.0", "effort": "max"}),
            "muse-wonder-1.0",
            "max",
        ),
        // Gone: the automatic pair, whole.
        (
            json!({"model": "muse-spark-1.1", "effort": "high"}),
            "muse-spark-1.2",
            "minimal",
        ),
    ] {
        let mut h = Harness::new("plain").await;
        let mut settings = h.settings().await;
        assert_eq!(settings["titleModels"], json!({}));
        settings["titleModels"] = json!({"muse": chosen});
        let updated = rpc(&h.client, "settings.update", json!({"settings": settings})).await;
        assert_eq!(updated["settings"]["titleModels"], json!({"muse": chosen}));
        // The switches were not chosen by choosing a model.
        assert_eq!(updated["settings"].get("generateMuseTitles"), None);

        let session = h.create().await;
        h.turn(&session, PROMPT).await;
        assert_eq!(h.title_changed().await["titleSource"], "derived");
        assert_eq!(h.title_changed().await["titleSource"], "generated");
        assert_eq!(
            h.title_requests("session/start")[0]["modelId"],
            model,
            "{chosen}"
        );
        assert_eq!(
            h.title_requests("turn/start")[0]["reasoningEffort"],
            effort,
            "{chosen}"
        );
    }
}

/// What is no model's name is not kept as one.
#[tokio::test]
async fn a_title_model_that_is_no_name_is_refused() {
    let h = Harness::new("plain").await;
    let mut settings = h.settings().await;
    settings["titleModels"] = json!({"muse": {"model": "muse spark; rm -rf"}});
    let refused = timeout(
        Duration::from_secs(20),
        h.client
            .call("settings.update", json!({"settings": settings})),
    )
    .await
    .unwrap();
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(h.settings().await["titleModels"], json!({}));
}

/// Only the beginning of a long first prompt leaves for the title.
#[tokio::test]
async fn a_long_first_prompt_is_cut_before_it_is_sent() {
    let mut h = Harness::new("plain").await;
    let session = h.create().await;
    let long = format!("{} {}", "修复登录超时的问题。".repeat(40), "SECRET-TAIL");
    h.turn(&session, &long).await;
    assert_eq!(h.title_changed().await["titleSource"], "derived");
    assert_eq!(h.title_changed().await["titleSource"], "generated");
    let asked = h.title_requests("turn/start")[0]["input"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    let excerpt: String = long.chars().take(320).collect();
    assert!(asked.ends_with(&serde_json::to_string(&excerpt).unwrap()));
    assert!(!asked.contains("SECRET-TAIL"));
}

#[tokio::test]
async fn turned_off_muse_is_asked_nothing_and_codexs_choice_is_untouched() {
    let mut h = Harness::new("plain").await;
    let mut settings = h.settings().await;
    // Unchosen, which is on, and says so by saying nothing.
    assert_eq!(settings.get("generateMuseTitles"), None);
    settings["generateMuseTitles"] = json!(false);
    let updated = rpc(&h.client, "settings.update", json!({"settings": settings})).await;
    assert_eq!(updated["settings"]["generateMuseTitles"], false);
    assert_eq!(updated["settings"].get("generateSessionTitles"), None);

    let session = h.create().await;
    h.turn(&session, PROMPT).await;
    assert_eq!(
        h.title_changed().await,
        json!({"sessionId": session, "title": first_words(PROMPT), "titleSource": "derived"})
    );
    h.no_more_titles().await;
    assert!(h.title_calls().is_empty(), "{:?}", h.title_calls());
    assert_eq!(
        h.saved(&session).await,
        (json!(first_words(PROMPT)), json!("derived"))
    );

    // Codex's, chosen now, leaves Muse's as it was chosen.
    let mut settings = h.settings().await;
    settings["generateSessionTitles"] = json!(true);
    let updated = rpc(&h.client, "settings.update", json!({"settings": settings})).await;
    assert_eq!(updated["settings"]["generateSessionTitles"], true);
    assert_eq!(updated["settings"]["generateMuseTitles"], false);
}

/// A request that fails, or wants a tool approved, has no title, and is not
/// made again: the conversation keeps what Muse itself had.
#[tokio::test]
async fn a_request_without_an_answer_is_not_repeated() {
    for answer in ["failed", "asks"] {
        let mut h = Harness::new(answer).await;
        let session = h.create().await;
        h.turn(&session, PROMPT).await;
        assert_eq!(
            h.title_changed().await["titleSource"],
            "derived",
            "{answer}"
        );
        h.no_more_titles().await;
        assert_eq!(h.title_requests("turn/start").len(), 1, "{answer}");
        if answer == "asks" {
            // The approval was refused, not left hanging and not granted.
            let refused: Vec<Value> = h
                .title_calls()
                .into_iter()
                .filter_map(|entry| entry.get("answered").cloned())
                .collect();
            assert_eq!(refused.len(), 1, "{refused:?}");
            assert_eq!(refused[0]["id"], "approval-1");
            assert_eq!(refused[0]["error"]["code"], -32601);
        }
        h.turn(&session, "again").await;
        h.no_more_titles().await;
        assert_eq!(h.title_requests("turn/start").len(), 1, "{answer}");
        assert_eq!(
            h.saved(&session).await,
            (json!(first_words(PROMPT)), json!("derived"))
        );
    }
}

#[tokio::test]
async fn a_name_given_in_synchord_is_neither_replaced_nor_paid_for() {
    let mut h = Harness::new("plain").await;
    let session = h.create().await;
    rpc(
        &h.client,
        "session.update",
        json!({"sessionId": session, "title": "Mine"}),
    )
    .await;
    h.turn(&session, PROMPT).await;
    h.no_more_titles().await;
    // Muse was told the name; no title host was started for it.
    assert_eq!(h.title_calls(), vec![json!({"renamed": "Mine"})]);
    assert_eq!(h.saved(&session).await, (json!("Mine"), json!("user")));
}
