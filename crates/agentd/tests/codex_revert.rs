//! Taking a Codex conversation back to before a message, in place
//! (`thread/revert`), through production dispatch: the Codex turn is found by
//! the message's `clientId`, Codex keeps the turns before it, the record
//! marks the turns rewound, and the message comes back. A local app-server
//! fixture shaped by Codex CLI 0.160.0; no vendor login or model.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{process::Command, time::timeout};

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .map_err(|error| error.to_string())
}

async fn events(client: &RpcClient, session: &Value) -> Vec<Value> {
    rpc(
        client,
        "session.events",
        json!({"sessionId": session, "afterSeq": 0}),
    )
    .await
    .unwrap()["events"]
        .as_array()
        .unwrap()
        .clone()
}

async fn after_turns(client: &RpcClient, session: &Value, count: usize) -> Vec<Value> {
    timeout(Duration::from_secs(10), async {
        loop {
            let events = events(client, session).await;
            if events
                .iter()
                .filter(|event| event["event"]["type"] == "turn_completed")
                .count()
                >= count
            {
                return events;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the turns end")
}

#[tokio::test]
async fn a_codex_conversation_rewinds_in_place_to_the_message_chosen() {
    let root = tempfile::tempdir().unwrap();
    let fixture = root.path().join("codex-fixture");
    std::fs::write(&fixture, include_str!("fixtures/codex-revert.py")).unwrap();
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
    let (client, _inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let created = rpc(
        &client,
        "session.create",
        json!({"workspacePath": root.path(), "agent": "codex", "transport": "native"}),
    )
    .await
    .unwrap();
    let snapshot = &created["snapshot"];
    assert_eq!(snapshot["rewindsConversation"], true);
    let rewind = snapshot["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "rewind")
        .expect("/rewind is offered");
    assert_eq!(rewind["action"]["type"], "rewind_conversation");
    let session = snapshot["sessionId"].clone();
    let mut turns = Vec::new();
    for (index, prompt) in ["FIRST MESSAGE", "SECOND MESSAGE", "THIRD MESSAGE"]
        .into_iter()
        .enumerate()
    {
        let started = rpc(
            &client,
            "turn.start",
            json!({"sessionId": session, "prompt": prompt}),
        )
        .await
        .unwrap();
        turns.push(started["turnId"].clone());
        after_turns(&client, &session, index + 1).await;
    }
    let answer = rpc(
        &client,
        "session.rewindConversation",
        json!({"sessionId": session, "turnId": turns[1]}),
    )
    .await
    .unwrap();
    assert_eq!(answer, json!({"prefill": "SECOND MESSAGE"}));
    let requests: Vec<Value> = std::fs::read_to_string(root.path().join("codex-requests.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let reverted: Vec<&Value> = requests
        .iter()
        .filter(|request| request["method"] == "thread/revert")
        .collect();
    assert_eq!(
        reverted[0]["params"],
        json!({"threadId": "fixture-native-thread", "beforeTurnId": "codex-turn-2"})
    );
    let recorded = events(&client, &session).await;
    let rewound: Vec<&Value> = recorded
        .iter()
        .filter(|event| event["event"]["type"] == "conversation_rewound")
        .collect();
    assert_eq!(rewound.len(), 1);
    assert_eq!(rewound[0]["event"]["to_before"], turns[1]);
    // Codex's announcement is not recorded again.
    assert!(
        recorded
            .iter()
            .all(|event| event["event"]["name"] != "thread/reverted")
    );
    // The next message: Codex holds the first only before it.
    rpc(
        &client,
        "turn.start",
        json!({"sessionId": session, "prompt": "FOURTH MESSAGE"}),
    )
    .await
    .unwrap();
    let recorded = after_turns(&client, &session, 4).await;
    let said: Vec<&str> = recorded
        .iter()
        .filter(|event| {
            event["event"]["type"] == "agent_message_chunk"
                || event["event"]["type"] == "agent_message_snapshot"
        })
        .filter_map(|event| event["event"]["text"].as_str())
        .collect();
    assert_eq!(
        said.last().copied(),
        Some("Saw: FIRST MESSAGE | FOURTH MESSAGE"),
        "{said:?}"
    );
    // A message the rewind took out is refused.
    let gone = rpc(
        &client,
        "session.rewindConversation",
        json!({"sessionId": session, "turnId": turns[2]}),
    )
    .await
    .unwrap_err();
    assert!(gone.contains("earlier rewind"), "{gone}");
    let _ = rpc(&client, "agentd.shutdown", json!({})).await;
    let _ = timeout(Duration::from_secs(3), child.wait()).await;
}

/// The production service on the revert fixture, and a Codex conversation.
struct Rig {
    root: tempfile::TempDir,
    child: tokio::process::Child,
    client: RpcClient,
    _inbox: synchord_protocol::RpcInbox,
    session: Value,
    ended: usize,
}

impl Rig {
    async fn launch() -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("codex-fixture");
        std::fs::write(&fixture, include_str!("fixtures/codex-revert.py")).unwrap();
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
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let created = rpc(
            &client,
            "session.create",
            json!({"workspacePath": root.path(), "agent": "codex", "transport": "native"}),
        )
        .await
        .unwrap();
        let session = created["snapshot"]["sessionId"].clone();
        Self {
            root,
            child,
            client,
            _inbox: inbox,
            session,
            ended: 0,
        }
    }

    /// A message, run to its end; its turn.
    async fn send(&mut self, prompt: &str) -> Value {
        let started = rpc(
            &self.client,
            "turn.start",
            json!({"sessionId": self.session, "prompt": prompt}),
        )
        .await
        .unwrap();
        self.ended += 1;
        after_turns(&self.client, &self.session, self.ended).await;
        started["turnId"].clone()
    }

    async fn rewind(&self, turn: &Value) -> Result<Value, String> {
        rpc(
            &self.client,
            "session.rewindConversation",
            json!({"sessionId": self.session, "turnId": turn}),
        )
        .await
    }

    /// What the fixture's model said, oldest first.
    async fn said(&self) -> Vec<String> {
        events(&self.client, &self.session)
            .await
            .iter()
            .filter(|event| {
                event["event"]["type"] == "agent_message_snapshot"
                    || event["event"]["type"] == "agent_message_chunk"
            })
            .filter_map(|event| event["event"]["text"].as_str().map(str::to_owned))
            .collect()
    }

    /// The Codex turns `thread/revert` was asked to revert before.
    fn reverted(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("codex-requests.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|request| request["method"] == "thread/revert")
            .map(|request| request["params"]["beforeTurnId"].clone())
            .collect()
    }

    async fn stop(mut self) {
        let _ = rpc(&self.client, "agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(3), self.child.wait()).await;
    }
}

/// A `!` command is a turn of Codex's own
/// (`thread/shellCommand`) with no user message to name it. Rewinding to a
/// command Synchord answered before it once found no turn Codex held, called
/// Codex nothing and recorded the rewind: the command's output stayed in
/// what the model was sent. Rewinding to the command itself was refused as
/// "sent before Synchord named its turns to Codex". And where Codex holds a
/// turn Synchord cannot place, the rewind is refused, not recorded.
#[tokio::test]
async fn a_shell_commands_turn_is_taken_out_of_codex_with_the_rest() {
    let mut rig = Rig::launch().await;
    rig.send("FIRST MESSAGE").await;
    let status = rig.send("/status").await;
    rig.send("!echo AGAINMARK").await;
    let answer = rig.rewind(&status).await.unwrap();
    assert_eq!(answer, json!({"prefill": "/status"}));
    assert_eq!(rig.reverted(), [json!("codex-shell-2")]);
    rig.send("FOURTH MESSAGE").await;
    assert_eq!(
        rig.said().await.last().map(String::as_str),
        Some("Saw: FIRST MESSAGE | FOURTH MESSAGE")
    );

    // The command itself: reverted before its own turn.
    let shell = rig.send("!echo SHELLMARK").await;
    let answer = rig.rewind(&shell).await.unwrap();
    assert_eq!(answer, json!({"prefill": "!echo SHELLMARK"}));
    assert_eq!(
        rig.reverted(),
        [json!("codex-shell-2"), json!("codex-shell-4")]
    );

    // A message Codex holds that no client named, after a command Synchord
    // answered: reverting before the next turn Synchord finds would leave it.
    let again = rig.send("/status").await;
    rig.send("UNNAMED MESSAGE").await;
    let refused = rig.rewind(&again).await.unwrap_err();
    assert!(
        refused.contains("sent before Synchord named its turns to Codex"),
        "{refused}"
    );
    assert_eq!(rig.reverted().len(), 2);
    let rewound = events(&rig.client, &rig.session)
        .await
        .iter()
        .filter(|event| event["event"]["type"] == "conversation_rewound")
        .count();
    assert_eq!(rewound, 2);
    rig.stop().await;
}
