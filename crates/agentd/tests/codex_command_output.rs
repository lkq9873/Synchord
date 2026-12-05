//! The production Codex adapter over stdio, with an isolated local app-server
//! fixture. No vendor login, model invocation or subscription usage is involved.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    inbox: RpcInbox,
    session_id: Value,
    turn_id: Value,
}

impl Harness {
    async fn new(exit: bool) -> Self {
        Self::with_fixture(exit, include_str!("fixtures/codex-command-output.py")).await
    }

    async fn with_fixture(exit: bool, source: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("codex-fixture");
        std::fs::write(&fixture, source).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CODEX_PATH", fixture)
            .env("FIXTURE_COMMAND_EXIT", if exit { "1" } else { "0" })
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
            json!({"workspacePath":root.path(),"agent":"codex","transport":"native"}),
        )
        .await;
        let session_id = created["snapshot"]["sessionId"].clone();
        let started = rpc(
            &client,
            "turn.start",
            json!({"sessionId":session_id,"prompt":"local protocol fixture"}),
        )
        .await;
        let turn_id = started["turnId"].clone();
        Self {
            root,
            child,
            client,
            inbox,
            session_id,
            turn_id,
        }
    }

    async fn event_until(&mut self, predicate: impl Fn(&Value) -> bool) -> Value {
        timeout(Duration::from_secs(8), async {
            loop {
                match self.inbox.recv().await {
                    Some(RpcInbound::Notification(notification))
                        if notification.method == "session.event" =>
                    {
                        let event = notification.params["event"]["event"].clone();
                        assert!(!event.to_string().contains("MUST NOT SHOW"), "{event}");
                        if predicate(&event) {
                            return event;
                        }
                    }
                    Some(RpcInbound::Request(request)) => {
                        panic!("unexpected fixture callback: {request:?}")
                    }
                    None => panic!("daemon ended before the expected event"),
                    _ => {}
                }
            }
        })
        .await
        .expect("adapter event deadline")
    }

    async fn live(&mut self) {
        let event = self
            .event_until(|event| {
                event["status"] == "in_progress" && event.pointer("/detail/output/text").is_some()
            })
            .await;
        assert_eq!(
            event["detail"]["output"]["text"],
            "BEGIN\nChecking 日志 🌱\n"
        );
        assert!(!self.root.path().join("release-command").exists());
    }

    async fn stop(mut self) {
        rpc(&self.client, "agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(3), self.child.wait()).await;
    }
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn command_output_is_live_then_authoritative_and_survives_replay() {
    let mut h = Harness::new(false).await;
    h.live().await;
    let live = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session_id,"afterSeq":0}),
    )
    .await;
    assert!(live.to_string().contains("Checking 日志"));
    std::fs::write(h.root.path().join("release-command"), "finish").unwrap();
    let completed = h
        .event_until(|event| event["type"] == "tool_call" && event["status"] == "completed")
        .await;
    assert_eq!(
        completed["detail"]["output"]["text"],
        "BEGIN\nFINAL authoritative output\n"
    );
    h.event_until(|event| event["type"] == "turn_completed")
        .await;
    rpc(
        &h.client,
        "session.close",
        json!({"sessionId":h.session_id}),
    )
    .await;
    let replay = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session_id,"afterSeq":0}),
    )
    .await;
    let outputs: Vec<_> = replay["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|event| event.pointer("/event/detail/output/text"))
        .collect();
    assert_eq!(outputs, vec![&json!("BEGIN\nFINAL authoritative output\n")]);
    assert_eq!(replay["compactedPrefixOmitted"], false);
    let timings: Vec<_> = replay["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["event"]["type"] == "turn_timing")
        .map(|event| &event["event"])
        .collect();
    assert_eq!(timings.len(), 2);
    assert!(timings[0]["elapsed_ms"].is_null());
    assert!(timings[1]["elapsed_ms"].as_u64().unwrap() > 0);
    assert_eq!(
        timings[0]["started_at_unix_ms"],
        timings[1]["started_at_unix_ms"]
    );
    h.stop().await;
}

#[tokio::test]
async fn stopping_a_command_keeps_the_tail_that_arrived_before_the_next_tick() {
    let mut h = Harness::new(false).await;
    h.live().await;
    rpc(
        &h.client,
        "turn.cancel",
        json!({"sessionId":h.session_id,"turnId":h.turn_id}),
    )
    .await;
    let cancelled = h
        .event_until(|event| event["type"] == "tool_call" && event["status"] == "cancelled")
        .await;
    assert_eq!(
        cancelled["detail"]["output"]["text"],
        "BEGIN\nChecking 日志 🌱\nLAST BEFORE STOP\n"
    );
    h.event_until(|event| event["type"] == "turn_completed")
        .await;
    h.stop().await;
}

#[tokio::test]
async fn app_server_exit_fails_the_running_tool_without_losing_its_last_output() {
    let mut h = Harness::new(true).await;
    h.live().await;
    std::fs::write(h.root.path().join("release-command"), "exit").unwrap();
    let failed = h
        .event_until(|event| event["type"] == "tool_call" && event["status"] == "failed")
        .await;
    assert_eq!(
        failed["detail"]["output"]["text"],
        "BEGIN\nChecking 日志 🌱\nLAST BEFORE EXIT\n"
    );
    h.stop().await;
}

#[tokio::test]
async fn cumulative_turn_diffs_replace_each_other_and_remain_separate_after_reopening() {
    let mut h = Harness::with_fixture(false, include_str!("fixtures/codex-turn-diff.py")).await;
    let first = h
        .event_until(|event| event["type"] == "turn_diff_updated")
        .await;
    assert!(
        first["diff"]["text"]
            .as_str()
            .unwrap()
            .contains("src/greet.ts")
    );
    std::fs::write(h.root.path().join("release-diff"), "finish").unwrap();
    h.event_until(|event| event["type"] == "turn_completed")
        .await;
    let second = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session_id,"prompt":"empty"}),
    )
    .await;
    h.event_until(|event| event["type"] == "turn_completed")
        .await;
    rpc(
        &h.client,
        "session.close",
        json!({"sessionId":h.session_id}),
    )
    .await;
    let replay = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session_id,"afterSeq":0}),
    )
    .await;
    assert!(!replay.to_string().contains("MUST NOT SHOW"));
    let diffs: Vec<_> = replay["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| {
            event["event"]["type"] == "turn_diff_updated" && event["event"]["diff"].is_object()
        })
        .collect();
    assert_eq!(diffs.len(), 2);
    assert_eq!(diffs[0]["turnId"], h.turn_id);
    assert!(
        diffs[0]["event"]["diff"]["text"]
            .as_str()
            .unwrap()
            .contains("rename to docs/guide.md")
    );
    assert_eq!(diffs[1]["turnId"], second["turnId"]);
    assert_eq!(diffs[1]["event"]["diff"]["text"], "");
    assert_eq!(replay["compactedPrefixOmitted"], false);
    h.stop().await;
}

#[tokio::test]
async fn stopping_a_turn_retains_its_last_reported_diff() {
    let mut h = Harness::with_fixture(false, include_str!("fixtures/codex-turn-diff.py")).await;
    let first = h
        .event_until(|event| event["type"] == "turn_diff_updated")
        .await;
    rpc(
        &h.client,
        "turn.cancel",
        json!({"sessionId":h.session_id,"turnId":h.turn_id}),
    )
    .await;
    h.event_until(|event| event["type"] == "turn_completed")
        .await;
    rpc(
        &h.client,
        "session.close",
        json!({"sessionId":h.session_id}),
    )
    .await;
    let replay = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session_id,"afterSeq":0}),
    )
    .await;
    let diffs: Vec<_> = replay["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|event| event.pointer("/event/diff"))
        .collect();
    assert_eq!(diffs, vec![&first["diff"]]);
    h.stop().await;
}

#[tokio::test]
async fn tool_images_survive_host_restart_without_reopening_an_agent_and_delete_with_session() {
    let mut h = Harness::with_fixture(false, include_str!("fixtures/codex-tool-images.py")).await;
    h.event_until(|event| event["type"] == "turn_completed")
        .await;
    let replay = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session_id,"afterSeq":0}),
    )
    .await;
    let images: Vec<_> = replay["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row.pointer("/event/detail/images"))
        .flat_map(|images| images.as_array().unwrap())
        .collect();
    assert_eq!(
        images
            .iter()
            .filter(|image| image["type"] == "stored")
            .count(),
        6
    );
    let reasons: Vec<_> = images
        .iter()
        .filter_map(|image| image["reason"].as_str())
        .collect();
    assert_eq!(
        reasons,
        [
            "unsupported_format",
            "invalid_data",
            "too_large",
            "remote_url",
            "limit_reached"
        ]
    );
    assert_eq!(images.last().unwrap()["count"], 2);
    assert!(!replay.to_string().contains("iVBOR"));
    let image = images[0];
    assert!(image["byteLen"].as_u64().unwrap() > 1024 * 1024);
    let params = json!({"sessionId":h.session_id,"imageId":image["imageId"]});
    let before = rpc(&h.client, "session.readToolImage", params.clone()).await;
    assert!(before["dataBase64"].as_str().unwrap().starts_with("iVBOR"));
    let foreign = rpc(
        &h.client,
        "session.create",
        json!({"workspacePath":h.root.path(),"agent":"codex","transport":"native"}),
    )
    .await;
    assert!(
        h.client
            .call(
                "session.readToolImage",
                json!({"sessionId":foreign["snapshot"]["sessionId"],"imageId":image["imageId"]})
            )
            .await
            .is_err()
    );
    assert!(
        h.client
            .call(
                "session.readToolImage",
                json!({"sessionId":h.session_id,"imageId":"../outside"})
            )
            .await
            .is_err()
    );

    rpc(&h.client, "agentd.shutdown", json!({})).await;
    timeout(Duration::from_secs(5), h.child.wait())
        .await
        .unwrap()
        .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", h.root.path())
        .env("SYNCHORD_STATE_DIR", h.root.path().join("state"))
        .env("SYNCHORD_CODEX_PATH", h.root.path().join("MUST-NOT-SPAWN"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (client, inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    h.client = client;
    h.inbox = inbox;
    h.child = child;
    let reopened = rpc(&h.client, "session.readToolImage", params.clone()).await;
    assert_eq!(before, reopened);
    let replay_after = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session_id,"afterSeq":0}),
    )
    .await;
    assert!(
        replay_after
            .to_string()
            .contains(image["imageId"].as_str().unwrap())
    );
    rpc(
        &h.client,
        "session.delete",
        json!({"sessionId":h.session_id}),
    )
    .await;
    assert!(
        h.client
            .call("session.readToolImage", params)
            .await
            .is_err()
    );
    assert_eq!(
        std::fs::read_dir(h.root.path().join("state/tool-images"))
            .unwrap()
            .count(),
        0
    );
    h.stop().await;
}

#[tokio::test]
async fn cancellation_keeps_already_reported_tool_images() {
    let source = include_str!("fixtures/codex-tool-images.py")
        .replace("wait_for_cancel = False", "wait_for_cancel = True");
    let mut h = Harness::with_fixture(false, &source).await;
    let tool = h
        .event_until(|event| {
            event["tool_call_id"] == "mcp-images" && event["status"] == "completed"
        })
        .await;
    rpc(
        &h.client,
        "turn.cancel",
        json!({"sessionId":h.session_id,"turnId":h.turn_id}),
    )
    .await;
    h.event_until(|event| event["type"] == "turn_completed")
        .await;
    let stored = &tool["detail"]["images"][0];
    let result = rpc(
        &h.client,
        "session.readToolImage",
        json!({"sessionId":h.session_id,"imageId":stored["imageId"]}),
    )
    .await;
    assert_eq!(result["byteLen"], stored["byteLen"]);
    h.stop().await;
}
