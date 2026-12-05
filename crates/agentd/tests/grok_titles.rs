//! Grok Build's own title for a conversation, and the account it is signed
//! in with, through the production ACP session and health check. The
//! stand-in writes Grok's record and announces as 1.0.50 was measured to; no credentials, no model.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, connect_rpc};
use tokio::{
    process::{Child, Command},
    sync::mpsc::{UnboundedReceiver, unbounded_channel},
    time::{sleep, timeout},
};

struct Harness {
    _root: tempfile::TempDir,
    _child: Child,
    client: RpcClient,
    titles: UnboundedReceiver<Value>,
}

impl Harness {
    async fn new(scenario: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("grok-fixture");
        std::fs::write(&fixture, include_str!("fixtures/grok-titles.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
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
        let (client, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let (sender, titles) = unbounded_channel();
        tokio::spawn(async move {
            while let Some(inbound) = inbox.recv().await {
                if let RpcInbound::Notification(notification) = inbound
                    && notification.method == "session.titleChanged"
                    // The first words name it as the first prompt is sent
                    // (muse_titles.rs); these are Grok Build's own titles.
                    && notification.params["titleSource"] != "derived"
                {
                    let _ = sender.send(notification.params);
                }
            }
        });
        Self {
            _root: root,
            _child: child,
            client,
            titles,
        }
    }

    async fn create(&self) -> Value {
        let created = rpc(
            &self.client,
            "session.create",
            json!({"workspacePath": self._root.path(), "agent": "grok"}),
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
                tokio::task::yield_now().await;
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
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(20), client.call(method, params))
        .await
        .unwrap_or_else(|_| panic!("{method} timed out"))
        .unwrap_or_else(|error| panic!("{method} failed: {error}"))
}

#[tokio::test]
async fn a_generated_title_is_grok_builds_and_a_rename_is_the_persons() {
    let mut h = Harness::new("signed-in").await;
    let session = h.create().await;

    h.turn(&session, "generated").await;
    assert_eq!(
        h.title_changed().await,
        json!({"sessionId": session, "title": "Fixture session title", "titleSource": "agent"})
    );
    assert_eq!(
        h.saved(&session).await,
        (json!("Fixture session title"), json!("agent"))
    );

    // Renamed in Grok Build itself: the same field, now the person's.
    h.turn(&session, "renamed").await;
    assert_eq!(
        h.title_changed().await,
        json!({"sessionId": session, "title": "Person given title", "titleSource": "user"})
    );

    // What the person named stays, whatever Grok Build's record says later.
    // Nothing is published for this turn, so there is nothing to wait for
    // but time: long enough for the read at the turn's end on an idle
    // machine, and a slower one can only pass.
    h.turn(&session, "generated").await;
    sleep(Duration::from_millis(600)).await;
    assert!(h.titles.try_recv().is_err());
    assert_eq!(
        h.saved(&session).await,
        (json!("Person given title"), json!("user"))
    );
}

#[tokio::test]
async fn a_title_is_read_at_the_turns_end_without_an_announcement() {
    let mut h = Harness::new("signed-in").await;
    let session = h.create().await;
    h.turn(&session, "unannounced").await;
    assert_eq!(
        h.title_changed().await,
        json!({"sessionId": session, "title": "Quietly recorded title", "titleSource": "agent"})
    );
}

/// Grok Build asks for the title beside the turn, and a short turn can end
/// first: the announcement then comes after the turn, and its record a
/// moment after that.
#[tokio::test]
async fn a_title_announced_after_its_turn_has_ended_still_arrives() {
    let mut h = Harness::new("signed-in").await;
    let session = h.create().await;
    h.turn(&session, "late").await;
    assert_eq!(
        h.title_changed().await,
        json!({"sessionId": session, "title": "Late session title", "titleSource": "agent"})
    );
}

#[tokio::test]
async fn a_title_given_in_synchord_is_not_replaced_by_grok_builds() {
    let mut h = Harness::new("signed-in").await;
    let session = h.create().await;
    rpc(
        &h.client,
        "session.update",
        json!({"sessionId": session, "title": "Mine"}),
    )
    .await;
    h.turn(&session, "generated").await;
    // As above: nothing is published, so only time can be waited for.
    sleep(Duration::from_millis(600)).await;
    assert!(h.titles.try_recv().is_err());
    assert_eq!(h.saved(&session).await.0, json!("Mine"));
}

#[tokio::test]
async fn the_account_is_the_email_grok_build_reports_and_an_api_key_is_none() {
    for (scenario, email) in [
        ("signed-in", json!("person@example.invalid")),
        ("api-key", Value::Null),
    ] {
        let h = Harness::new(scenario).await;
        let health = rpc(&h.client, "agent.health", json!({"agents": ["grok"]})).await;
        let grok = &health["agents"][0];
        assert_eq!(grok["id"], "grok", "{health}");
        assert_eq!(grok["account"]["email"], email, "{scenario}: {grok}");
        // Nothing of the account but its address is passed on.
        let said = grok.to_string();
        for private in [
            "Person\"",
            "team-1",
            "user-1",
            "cached_token",
            "xai.api_key",
        ] {
            assert!(!said.contains(private), "{scenario}: {private} in {said}");
        }
    }
}
