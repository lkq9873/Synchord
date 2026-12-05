//! Adapter integration with a local peer reproducing app-server 0.155.1's
//! observed ordering: turn completion precedes background item completion.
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
    session: Value,
    turn: Value,
    pending: Vec<Value>,
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(12), client.call(method, params))
        .await
        .unwrap()
        .unwrap()
}

impl Harness {
    async fn new(case: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("codex");
        std::fs::write(&fixture, include_str!("fixtures/codex-background-tasks.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CODEX_PATH", fixture)
            .env("FIXTURE_TASK_CASE", case)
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
        let session = created["snapshot"]["sessionId"].clone();
        let turn = rpc(
            &client,
            "turn.start",
            json!({"sessionId":session,"prompt":"local fixture"}),
        )
        .await["turnId"]
            .clone();
        let mut h = Self {
            root,
            child,
            client,
            inbox,
            session,
            turn,
            pending: Vec::new(),
        };
        h.until(|e| e["event"]["type"] == "turn_completed").await;
        h
    }

    async fn until(&mut self, predicate: impl Fn(&Value) -> bool) -> Value {
        if let Some(index) = self.pending.iter().position(&predicate) {
            return self.pending.remove(index);
        }
        timeout(Duration::from_secs(12), async {
            loop {
                match self.inbox.recv().await {
                    Some(RpcInbound::Notification(n)) if n.method == "session.event" => {
                        let event = n.params["event"].clone();
                        assert!(!event.to_string().contains("MUST NOT SHOW"), "{event}");
                        if predicate(&event) {
                            return event;
                        }
                        self.pending.push(event);
                    }
                    None => panic!("agentd exited"),
                    _ => {}
                }
            }
        })
        .await
        .expect("background task event deadline")
    }

    async fn tasks(&mut self) -> Value {
        self.until(|e| {
            e["event"]["type"] == "tasks_changed"
                && e["event"]["tasks"]["liveBackground"]
                    .as_array()
                    .is_some_and(|list| list.len() == 2)
        })
        .await["event"]["tasks"]
            .clone()
    }

    fn signal(&self, name: &str) {
        std::fs::write(self.root.path().join(name), "go").unwrap();
    }

    fn calls(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("native-requests.jsonl"))
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect()
    }

    async fn shutdown(mut self) {
        rpc(&self.client, "agentd.shutdown", json!({})).await;
        timeout(Duration::from_secs(4), self.child.wait())
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn background_output_finishes_its_original_turn_while_a_new_turn_is_running() {
    let mut h = Harness::new("lifecycle").await;
    let tasks = h.tasks().await;
    let first = tasks["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["toolCallId"] == "cmd-1")
        .unwrap();
    assert_eq!(first["originTurnId"], h.turn);
    assert_eq!(first["status"], "inProgress");
    let second = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session,"prompt":"another foreground turn"}),
    )
    .await["turnId"]
        .clone();
    h.signal("finish-first");
    let output = h
        .until(|e| {
            e["event"]
                .pointer("/detail/output/text")
                .is_some_and(|v| v == "LATE OUTPUT")
        })
        .await;
    assert_eq!(output["turnId"], h.turn);
    let completed = h
        .until(|e| e["event"]["tool_call_id"] == "cmd-1" && e["event"]["status"] == "completed")
        .await;
    assert_eq!(completed["turnId"], h.turn);
    assert_eq!(completed["event"]["detail"]["exit_code"], 0);
    let replay = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session,"afterSeq":0}),
    )
    .await;
    assert!(!replay.to_string().contains("MUST NOT SHOW"));
    assert!(
        !replay["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["event"]["tool_call_id"] == "cmd-1" && e["event"]["status"] == "failed")
    );
    assert!(
        !replay["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["turnId"] == second && e["event"]["type"] == "turn_completed")
    );
    rpc(
        &h.client,
        "turn.cancel",
        json!({"sessionId":h.session,"turnId":second}),
    )
    .await;
    h.shutdown().await;
}

#[tokio::test]
async fn idle_completion_is_persisted_and_only_owned_live_handles_can_stop() {
    let mut h = Harness::new("lifecycle").await;
    let tasks = h.tasks().await;
    h.signal("finish-first");
    let finished = h
        .until(|e| {
            e["event"]["type"] == "tasks_changed"
                && e["event"]["tasks"]["items"]
                    .as_array()
                    .is_some_and(|ts| ts.iter().any(|t| t["exitCode"] == 0))
        })
        .await;
    assert!(finished["turnId"].is_null());
    let task = finished["event"]["tasks"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["exitCode"] == 0)
        .unwrap();
    assert_eq!(task["durationMs"], 1234);
    assert_eq!(task["summary"], "LAST OUTPUT");
    let completed_replay = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session,"afterSeq":0}),
    )
    .await;
    let final_output = completed_replay["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["event"]["tool_call_id"] == "cmd-1" && e["event"]["status"] == "completed")
        .expect("task completion must publish the final command output first");
    assert!(final_output["seq"].as_u64().unwrap() < finished["seq"].as_u64().unwrap());
    let read_params = json!({"sessionId":h.session,"taskId":task["id"]});
    let output = rpc(&h.client, "task.read", read_params.clone()).await;
    assert_eq!(output["output"]["text"], "LAST OUTPUT");
    assert!(
        h.client
            .call(
                "task.read",
                json!({"sessionId":h.session,"taskId":"unknown"})
            )
            .await
            .is_err()
    );
    assert!(
        h.client
            .call(
                "task.read",
                json!({"sessionId":h.session,"taskId":task["id"],"path":"/other/file"})
            )
            .await
            .is_err()
    );
    assert!(
        h.client
            .call(
                "task.stop",
                json!({"sessionId":h.session,"taskId":task["id"]})
            )
            .await
            .is_err()
    );
    assert!(
        h.client
            .call("task.stop", json!({"sessionId":h.session,"taskId":"8"}))
            .await
            .is_err()
    );
    let live = tasks["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["toolCallId"] == "listed-only")
        .unwrap();
    assert!(live["originTurnId"].is_null());
    let stopped = rpc(
        &h.client,
        "task.stop",
        json!({"sessionId":h.session,"taskId":live["id"]}),
    )
    .await;
    assert_eq!(stopped["accepted"], true);
    let terminated = h
        .until(|e| {
            e["event"]["type"] == "tasks_changed"
                && e["event"]["tasks"]["items"]
                    .as_array()
                    .is_some_and(|ts| ts.iter().any(|t| t["exitCode"] == -1))
        })
        .await;
    assert!(
        terminated["event"]["tasks"]["liveBackground"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let calls = h.calls();
    let stops: Vec<_> = calls
        .iter()
        .filter(|c| c["method"] == "thread/backgroundTerminals/terminate")
        .collect();
    assert_eq!(stops.len(), 1);
    assert_eq!(
        stops[0]["params"],
        json!({"threadId":"local-task-thread","processId":"8"})
    );
    assert!(
        !calls
            .iter()
            .any(|c| c["method"] == "thread/backgroundTerminals/clean")
    );
    rpc(&h.client, "session.close", json!({"sessionId":h.session})).await;
    assert_eq!(
        rpc(&h.client, "task.read", read_params).await["output"]["text"],
        "LAST OUTPUT"
    );
    let replay = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session,"afterSeq":0}),
    )
    .await;
    assert!(replay.to_string().contains("LAST OUTPUT"));
    let last = replay["events"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|e| e["event"]["type"] == "tasks_changed")
        .unwrap();
    assert_eq!(last["event"]["tasks"]["observing"], false);
    h.shutdown().await;
}

#[tokio::test]
async fn a_failed_list_is_unknown_not_empty_and_blocks_stop() {
    let mut h = Harness::new("lifecycle").await;
    let tasks = h.tasks().await;
    h.signal("broken-list");
    let error = h
        .until(|e| e["event"]["tasks"]["observationError"].is_string())
        .await;
    assert_eq!(error["event"]["tasks"]["observing"], false);
    assert_eq!(
        error["event"]["tasks"]["liveBackground"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(
        h.client
            .call(
                "task.stop",
                json!({"sessionId":h.session,"taskId":tasks["items"][0]["id"]})
            )
            .await
            .is_err()
    );
    assert!(
        !h.calls()
            .iter()
            .any(|c| c["method"] == "thread/backgroundTerminals/terminate")
    );
    h.shutdown().await;
}

#[tokio::test]
async fn unsupported_observation_does_not_fail_the_user_turn_or_keep_polling() {
    let mut h = Harness::new("unsupported").await;
    h.until(|e| e["event"]["tasks"]["observationError"].is_string())
        .await;
    // A new turn wakes a supported observer; method-not-found remains disabled.
    rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session,"prompt":"second turn"}),
    )
    .await;
    let lists = h
        .calls()
        .iter()
        .filter(|c| c["method"] == "thread/backgroundTerminals/list")
        .count();
    assert_eq!(lists, 1);
    h.shutdown().await;
}

#[tokio::test]
async fn false_stop_acknowledgement_does_not_fabricate_completion() {
    let mut h = Harness::new("stop-false").await;
    let tasks = h.tasks().await;
    let reply = rpc(
        &h.client,
        "task.stop",
        json!({"sessionId":h.session,"taskId":tasks["items"][0]["id"]}),
    )
    .await;
    assert_eq!(reply["accepted"], false);
    let replay = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session,"afterSeq":0}),
    )
    .await;
    assert!(!replay["events"].as_array().unwrap().iter().any(|e| {
        e["event"]["tasks"]["items"].as_array().is_some_and(|ts| {
            ts.iter()
                .any(|t| t["status"] == "stopped" || t["status"] == "failed")
        })
    }));
    h.shutdown().await;
}

#[tokio::test]
async fn an_incomplete_paginated_read_never_publishes_a_partial_live_set() {
    let mut h = Harness::new("bad-page").await;
    let error = h
        .until(|e| e["event"]["tasks"]["observationError"].is_string())
        .await;
    assert_eq!(error["event"]["tasks"]["observing"], false);
    assert!(
        error["event"]["tasks"]["liveBackground"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(!h.pending.iter().any(|e| {
        e["event"]["tasks"]["liveBackground"]
            .as_array()
            .is_some_and(|ts| !ts.is_empty())
    }));
    h.shutdown().await;
}

#[tokio::test]
async fn list_timeout_does_not_block_the_notification_reader() {
    let mut h = Harness::new("timeout").await; // already received turn completion
    let error = h
        .until(|e| {
            e["event"]["tasks"]["observationError"]
                .as_str()
                .is_some_and(|s| s.contains("timed out"))
        })
        .await;
    assert_eq!(error["event"]["tasks"]["observing"], false);
    h.shutdown().await;
}

#[tokio::test]
async fn another_session_cannot_use_a_live_task_handle() {
    let mut owner = Harness::new("lifecycle").await;
    let tasks = owner.tasks().await;
    let mut other = Harness::new("lifecycle").await;
    other.tasks().await;
    assert!(
        other
            .client
            .call(
                "task.stop",
                json!({"sessionId":other.session,"taskId":tasks["items"][0]["id"]})
            )
            .await
            .is_err()
    );
    assert!(
        !other
            .calls()
            .iter()
            .any(|c| c["method"] == "thread/backgroundTerminals/terminate")
    );
    other.shutdown().await;
    owner.shutdown().await;
}

/// `/ps` lists the thread's background terminals by command and folder, and
/// `/stop` stops them all, as Codex's own commands do; each is a turn
/// Synchord answers.
#[tokio::test]
async fn ps_lists_background_terminals_and_stop_ends_them_all() {
    let mut h = Harness::new("ps-stop").await;
    h.tasks().await;
    let output = |h: &Harness, prompt: &'static str| {
        let client = h.client.clone();
        let session = h.session.clone();
        async move {
            rpc(
                &client,
                "turn.start",
                json!({"sessionId": session, "prompt": prompt}),
            )
            .await
        }
    };
    let listed = output(&h, "/ps").await["turnId"].clone();
    let text = h
        .until(|e| e["turnId"] == listed && e["event"]["type"] == "command_output")
        .await["event"]["text"]
        .clone();
    let text = text.as_str().unwrap();
    assert!(text.starts_with("**Background terminals** (2)"), "{text}");
    assert!(text.contains("- `local fixture cmd-1` in `"), "{text}");
    h.until(|e| e["turnId"] == listed && e["event"]["type"] == "turn_completed")
        .await;
    let stopped = output(&h, "/stop").await["turnId"].clone();
    let said = h
        .until(|e| e["turnId"] == stopped && e["event"]["type"] == "command_output")
        .await;
    assert_eq!(said["event"]["text"], "Stopped all background terminals.");
    assert!(
        h.calls()
            .iter()
            .any(|call| call["method"] == "thread/backgroundTerminals/clean")
    );
    h.until(|e| {
        e["event"]["type"] == "tasks_changed"
            && e["event"]["tasks"]["liveBackground"]
                .as_array()
                .is_some_and(Vec::is_empty)
    })
    .await;
    h.shutdown().await;
}
