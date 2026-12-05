//! Codex's `/feedback`, `/experimental` and `/import` through production
//! dispatch: a
//! form asks Codex's category and whether to upload logs, and
//! `feedback/upload` is called only once the person sends it; the features in
//! beta are listed and switched in config.toml. A local app-server fixture;
//! nothing reaches OpenAI.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, connect_rpc};
use tokio::{process::Command, time::timeout};

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .unwrap()
}

/// The turn's output and how it ended, answering the form with `answer`.
async fn finish(client: &RpcClient, inbox: &mut RpcInbox, answer: Value) -> (String, Value, Value) {
    timeout(Duration::from_secs(10), async {
        let mut output = String::new();
        let mut asked = Value::Null;
        loop {
            match inbox.recv().await.expect("agentd stays connected") {
                RpcInbound::Request(request) if request.method == "input.request" => {
                    asked = request.params.clone();
                    client
                        .respond_success(request.id, answer.clone())
                        .await
                        .unwrap();
                }
                RpcInbound::Notification(notification)
                    if notification.method == "session.event" =>
                {
                    let event = &notification.params["event"]["event"];
                    if event["type"] == "command_output" {
                        output.push_str(event["text"].as_str().unwrap());
                    }
                    if event["type"] == "turn_completed" {
                        return (output, event["status"].clone(), asked);
                    }
                }
                _ => {}
            }
        }
    })
    .await
    .expect("the turn ends")
}

#[tokio::test]
async fn feedback_is_sent_only_once_the_person_sends_it() {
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
    let (client, mut inbox) =
        connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let created = rpc(
        &client,
        "session.create",
        json!({"workspacePath": root.path(), "agent": "codex", "transport": "native"}),
    )
    .await;
    let session = created["snapshot"]["sessionId"].clone();
    let uploads = || -> Vec<Value> {
        std::fs::read_to_string(root.path().join("codex-requests.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|request| request["method"] == "feedback/upload")
            .collect()
    };

    rpc(
        &client,
        "turn.start",
        json!({"sessionId": session, "prompt": "/feedback The diff view froze."}),
    )
    .await;
    let (output, status, asked) = finish(
        &client,
        &mut inbox,
        json!({"action": "accept", "values": {"category": "bug", "logs": false}}),
    )
    .await;
    assert_eq!(asked["title"], "Send feedback to OpenAI?");
    let choices: Vec<&str> = asked["fields"][0]["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|choice| choice["value"].as_str().unwrap())
        .collect();
    assert_eq!(
        choices,
        ["bug", "bad_result", "good_result", "safety_check", "other"]
    );
    assert_eq!(status, "completed");
    assert_eq!(output, "Sent to OpenAI. Thread ID: `fixture-native-thread`");
    assert_eq!(
        uploads()[0]["params"],
        json!({"classification": "bug", "reason": "The diff view froze.", "includeLogs": false, "threadId": "fixture-native-thread"})
    );

    // Declined: nothing is sent.
    rpc(
        &client,
        "turn.start",
        json!({"sessionId": session, "prompt": "/feedback"}),
    )
    .await;
    let (output, status, _) = finish(
        &client,
        &mut inbox,
        json!({"action": "decline", "values": {}}),
    )
    .await;
    assert_eq!((output.as_str(), status), ("Not sent.", json!("cancelled")));
    assert_eq!(uploads().len(), 1);
    let _ = timeout(
        Duration::from_secs(5),
        client.call("agentd.shutdown", json!({})),
    )
    .await;
    let _ = timeout(Duration::from_secs(3), child.wait()).await;
}

#[tokio::test]
async fn experimental_features_are_codexs_in_beta_switched_in_its_config() {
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
    .await;
    let session = created["snapshot"]["sessionId"].clone();
    let experimental = created["snapshot"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "experimental")
        .expect("/experimental is offered")
        .clone();
    assert_eq!(
        experimental["action"]["type"],
        "manage_experimental_features"
    );
    let read = rpc(
        &client,
        "session.experimentalFeatures.read",
        json!({"sessionId": session}),
    )
    .await;
    assert_eq!(
        read["features"],
        json!([{"name": "prevent_idle_sleep", "displayName": "Prevent sleep while running",
                "description": "Keep the computer awake while Codex works.", "enabled": false, "defaultEnabled": false}])
    );
    let set = rpc(
        &client,
        "session.experimentalFeatures.set",
        json!({"sessionId": session, "enablement": {"prevent_idle_sleep": true}}),
    )
    .await;
    assert_eq!(set["features"][0]["enabled"], true);
    let writes: Vec<Value> = std::fs::read_to_string(root.path().join("codex-requests.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|request| request["method"] == "config/batchWrite")
        .collect();
    assert_eq!(
        writes[0]["params"],
        json!({"edits": [{"keyPath": "features.prevent_idle_sleep", "value": true, "mergeStrategy": "replace"}], "reloadUserConfig": true})
    );
    // A feature Codex does not offer is refused, and nothing is written.
    let refused = timeout(
        Duration::from_secs(10),
        client.call(
            "session.experimentalFeatures.set",
            json!({"sessionId": session, "enablement": {"goals": false}}),
        ),
    )
    .await
    .unwrap()
    .unwrap_err()
    .to_string();
    assert!(
        refused.contains("no experimental feature named goals"),
        "{refused}"
    );
    let _ = timeout(
        Duration::from_secs(5),
        client.call("agentd.shutdown", json!({})),
    )
    .await;
    let _ = timeout(Duration::from_secs(3), child.wait()).await;
}

/// `/import`: what Codex finds of Claude Code's setup, imported only as
/// chosen, and what became of it, from Codex's completion -- which names no
/// thread -- and nothing of it recorded in the conversation.
#[tokio::test]
async fn claude_codes_setup_is_imported_as_chosen() {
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
    .await;
    let session = created["snapshot"]["sessionId"].clone();
    assert!(
        created["snapshot"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|command| command["name"] == "import"
                && command["action"]["type"] == "import_setup")
    );
    let detected = rpc(
        &client,
        "session.import.detect",
        json!({"sessionId": session}),
    )
    .await;
    assert_eq!(
        detected["items"][0],
        json!({"index": 0, "kind": "skills", "description": "Migrate skills from ~/.claude/skills to ~/.agents/skills", "names": ["release-notes"]})
    );
    assert_eq!(detected["items"][1]["kind"], "agents_md");
    assert_eq!(
        detected["items"][1]["project"],
        root.path().to_str().unwrap()
    );
    let done = rpc(
        &client,
        "session.import.run",
        json!({"sessionId": session, "items": [0]}),
    )
    .await;
    assert_eq!(
        done["results"],
        json!([{"kind": "skills", "imported": [{"source": "release-notes", "target": "release-notes"}], "failed": []}])
    );
    let requests: Vec<Value> = std::fs::read_to_string(root.path().join("codex-requests.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect();
    let imported = requests
        .iter()
        .find(|request| request["method"] == "externalAgentConfig/import")
        .unwrap();
    assert_eq!(
        imported["params"]["migrationItems"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        imported["params"]["migrationItems"][0]["itemType"],
        "SKILLS"
    );
    // An item no detection offered is refused.
    let refused = timeout(
        Duration::from_secs(10),
        client.call(
            "session.import.run",
            json!({"sessionId": session, "items": [7]}),
        ),
    )
    .await
    .unwrap()
    .unwrap_err()
    .to_string();
    assert!(refused.contains("that item is gone"), "{refused}");
    let events = rpc(
        &client,
        "session.events",
        json!({"sessionId": session, "afterSeq": 0}),
    )
    .await;
    assert!(
        !events.to_string().contains("externalAgentConfig"),
        "the import's reports are not the conversation's"
    );
    let _ = timeout(
        Duration::from_secs(5),
        client.call("agentd.shutdown", json!({})),
    )
    .await;
    let _ = timeout(Duration::from_secs(3), child.wait()).await;
}
