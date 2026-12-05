//! What Codex says besides its reply reaches the conversation as notices,
//! once each, and what waited for a turn opens the next one.
//!
//! The production Codex adapter over stdio, against a local app-server
//! fixture shaped by Codex CLI 0.160.0's schema. No vendor login, model
//! invocation or subscription usage.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, connect_rpc};
use tokio::{process::Command, time::timeout};

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn codexs_warnings_reroutes_hooks_and_compactions_are_notices_in_the_turn() {
    let root = tempfile::tempdir().unwrap();
    let fixture = root.path().join("codex-fixture");
    std::fs::write(&fixture, include_str!("fixtures/codex-notices.py")).unwrap();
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
        json!({"workspacePath":root.path(),"agent":"codex","transport":"native"}),
    )
    .await;
    let session_id = created["snapshot"]["sessionId"].clone();
    // Let the warning that names no thread arrive while no turn runs.
    tokio::time::sleep(Duration::from_millis(300)).await;
    rpc(
        &client,
        "turn.start",
        json!({"sessionId":session_id,"prompt":"Go."}),
    )
    .await;
    let events = timeout(Duration::from_secs(10), async {
        let mut events = Vec::new();
        loop {
            match inbox.recv().await {
                Some(RpcInbound::Notification(notification))
                    if notification.method == "session.event" =>
                {
                    let event = notification.params["event"].clone();
                    let done = event["event"]["type"] == "turn_completed";
                    events.push(event);
                    if done {
                        return events;
                    }
                }
                Some(RpcInbound::Request(request)) => panic!("unexpected callback: {request:?}"),
                None => panic!("daemon ended before the turn did"),
                _ => {}
            }
        }
    })
    .await
    .expect("the turn completes");

    let turn = events
        .iter()
        .find(|event| event["event"]["type"] == "turn_started")
        .unwrap()["turnId"]
        .clone();
    let notices: Vec<(Value, Value)> = events
        .iter()
        .filter(|event| event["event"]["type"] == "notice")
        .map(|event| {
            assert_eq!(event["turnId"], turn, "every notice is the turn's");
            (
                event["event"]["level"].clone(),
                event["event"]["text"].clone(),
            )
        })
        .collect();
    assert_eq!(
        notices,
        [
            (
                json!("warning"),
                json!("Unknown key `foo` in config.toml: It was ignored.")
            ),
            (
                json!("warning"),
                json!("Skill budget exceeded; some skills were left out.")
            ),
            (
                json!("info"),
                json!(
                    "Codex switched this turn from gpt-5.6 to gpt-5.6-mini because it flagged possible high-risk cybersecurity activity."
                )
            ),
            (
                json!("info"),
                json!(
                    "Codex is giving this request a little extra thought; the answer may take longer."
                )
            ),
            (
                json!("warning"),
                json!("Blocked by hook: No pushes on Fridays.")
            ),
            (json!("info"), json!("Context compacted")),
        ]
    );
    let sleep = events
        .iter()
        .rev()
        .find(|event| event["event"]["tool_call_id"] == "sleep-1")
        .expect("a sleep is a row");
    assert_eq!(sleep["event"]["title"], "sleep 1m30s");
    assert_eq!(sleep["event"]["status"], "completed");
    // Changed skills are said for the whole conversation.
    let skills = events
        .iter()
        .find(|event| event["event"]["type"] == "skills_changed")
        .expect("the skills change is recorded");
    assert!(skills.get("turnId").is_none());
    // Two reasoning items in a row are two paragraphs, never "**A****B**".
    let thought: String = events
        .iter()
        .filter(|event| event["event"]["type"] == "agent_thought_chunk")
        .map(|event| event["event"]["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        thought.trim(),
        "**Checking the build**\n\n**Reading the log**"
    );
    // Nothing Codex sent was left over as an unknown event.
    assert!(
        !events
            .iter()
            .any(|event| event["event"]["type"] == "unknown"),
        "{events:#?}"
    );
    rpc(&client, "agentd.shutdown", json!({})).await;
    let _ = timeout(Duration::from_secs(3), child.wait()).await;
}

#[tokio::test]
async fn a_shell_command_is_codexs_user_shell_in_a_turn() {
    let root = tempfile::tempdir().unwrap();
    let fixture = root.path().join("codex-fixture");
    std::fs::write(&fixture, include_str!("fixtures/codex-notices.py")).unwrap();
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
        json!({"workspacePath":root.path(),"agent":"codex","transport":"native"}),
    )
    .await;
    let session_id = created["snapshot"]["sessionId"].clone();
    let started = rpc(
        &client,
        "turn.start",
        json!({"sessionId":session_id,"prompt":"!echo hello"}),
    )
    .await;
    let turn = started["turnId"].clone();
    let events = timeout(Duration::from_secs(10), async {
        let mut events = Vec::new();
        loop {
            match inbox.recv().await {
                Some(RpcInbound::Notification(notification))
                    if notification.method == "session.event" =>
                {
                    let event = notification.params["event"].clone();
                    let done = event["event"]["type"] == "turn_completed";
                    events.push(event);
                    if done {
                        return events;
                    }
                }
                None => panic!("daemon ended before the turn did"),
                _ => {}
            }
        }
    })
    .await
    .expect("the shell's turn completes");
    // One turn: the one Synchord began, which Codex's own announcement joins.
    assert!(
        events
            .iter()
            .all(|event| event.get("turnId").is_none() || event["turnId"] == turn),
        "{events:#?}"
    );
    let row = events
        .iter()
        .rev()
        .find(|event| event["event"]["type"] == "tool_call")
        .unwrap();
    assert_eq!(row["event"]["title"], "echo hello");
    assert_eq!(row["event"]["detail"]["output"]["text"], "hello\n");
    assert_eq!(events.last().unwrap()["event"]["status"], "completed");
    rpc(&client, "agentd.shutdown", json!({})).await;
    let _ = timeout(Duration::from_secs(3), child.wait()).await;
}
