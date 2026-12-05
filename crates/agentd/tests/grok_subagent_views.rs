//! Grok Build child sessions through `session.subagents.list` / `read`.
//! The fixture is shaped as grok 1.0.46 spoke on 2026-10-05. No account or
//! model is used.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    session: Value,
}

async fn call(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(20), client.call(method, params))
        .await
        .map_err(|_| format!("{method} timed out"))?
        .map_err(|error| error.to_string())
}

async fn daemon(root: &std::path::Path, fixture: Option<&std::path::Path>) -> (Child, RpcClient) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
    command
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root)
        .env("SYNCHORD_STATE_DIR", root.join("state"))
        .env("SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS", "20000");
    if let Some(fixture) = fixture {
        command.env("SYNCHORD_GROK_PATH", fixture);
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
    tokio::spawn(async move {
        while let Some(inbound) = inbox.recv().await {
            if let RpcInbound::Request(request) = inbound {
                panic!("unexpected callback: {request:?}");
            }
        }
    });
    (child, client)
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("grok-subagents");
        std::fs::write(&fixture, include_str!("fixtures/grok-subagents.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (child, client) = daemon(root.path(), Some(&fixture)).await;
        let created = call(
            &client,
            "session.create",
            json!({"workspacePath": root.path(), "agent": "grok"}),
        )
        .await
        .expect("session.create");
        let commands = created["snapshot"]["commands"].as_array().unwrap();
        let agents = commands
            .iter()
            .find(|command| command["name"] == "agents")
            .expect("/agents");
        assert_eq!(agents["action"]["type"], "show_subagents");
        assert_eq!(agents["aliases"], json!(["agent", "subagents"]));
        assert_eq!(
            commands
                .iter()
                .filter(|command| command["name"] == "agents" || command["name"] == "subagents")
                .count(),
            1
        );
        Self {
            root,
            child,
            client,
            session: created["snapshot"]["sessionId"].clone(),
        }
    }

    async fn list(&self) -> Value {
        call(
            &self.client,
            "session.subagents.list",
            json!({"sessionId": self.session}),
        )
        .await
        .expect("list")
    }

    async fn read(&self, id: &Value) -> Value {
        call(
            &self.client,
            "session.subagents.read",
            json!({"sessionId": self.session, "subagentId": id}),
        )
        .await
        .expect("read")
    }

    async fn events(&self) -> Value {
        call(
            &self.client,
            "session.events",
            json!({"sessionId": self.session, "afterSeq": 0}),
        )
        .await
        .expect("events")
    }

    async fn shutdown(&mut self) {
        let _ = call(&self.client, "agentd.shutdown", json!({})).await;
        timeout(Duration::from_secs(3), self.child.wait())
            .await
            .unwrap()
            .unwrap();
    }
}

fn row<'a>(list: &'a Value, name: &str) -> &'a Value {
    list["subagents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == name)
        .unwrap_or_else(|| panic!("no {name} in {list}"))
}

#[tokio::test]
async fn a_child_session_is_readable_and_stays_out_of_the_parent() {
    let mut h = Harness::new().await;
    let empty = h.list().await;
    assert_eq!(empty["subagents"].as_array().unwrap().len(), 0);
    assert_eq!(empty["subagentsOmitted"], false);
    for prompt in ["/agents", "/agent", "/subagents"] {
        let refused = call(
            &h.client,
            "turn.start",
            json!({"sessionId": h.session, "prompt": prompt}),
        )
        .await
        .expect_err(prompt);
        assert!(
            refused.contains("session.subagents.list") && refused.contains("not a prompt"),
            "{prompt}: {refused}"
        );
    }

    let started = call(
        &h.client,
        "turn.start",
        json!({"sessionId": h.session, "prompt": "/spawn-children"}),
    )
    .await
    .expect("turn.start");
    let turn_id = started["turnId"].clone();
    timeout(Duration::from_secs(10), async {
        loop {
            let events = h.events().await;
            let text = events.to_string();
            let done = events["events"].as_array().unwrap().iter().any(|event| {
                event["turnId"] == turn_id && event["event"]["type"] == "turn_completed"
            });
            if done && text.contains("CHILD_DIFF_LINE") {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the spawning turn completes with its child diff");
    std::fs::write(h.root.path().join("release-late-child-diff"), []).unwrap();
    timeout(Duration::from_secs(10), async {
        loop {
            if h.events().await.to_string().contains("LATE_DIFF_LINE") {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the diff arrives after the completed turn");
    let list = h.list().await;
    assert_eq!(list["subagents"].as_array().unwrap().len(), 5, "{list}");
    let planner = row(&list, "research-planner");
    let nested = row(&list, "nested-reader");
    let odd = row(&list, "odd-one");
    let sleeper = row(&list, "sleeper");
    let holder = row(&list, "holder");
    assert_eq!(planner["id"], "child-1");
    assert_eq!(planner["parentId"], "grok-parent");
    assert_eq!(planner["taskId"], "child-1b");
    assert_eq!(planner["status"], "idle");
    assert_eq!(holder["id"], "child-hold");
    assert_eq!(holder["status"], "running");
    assert_eq!(holder["taskId"], "child-hold");
    assert_eq!(nested["parentId"], "child-1");
    assert_eq!(nested["status"], "idle");
    // A finish word of `cancelled` is idle. The 1.0.46 fixture used that word
    // for an unknown status; 1.0.50 and 1.0.52 use it when a stop lands.
    assert_eq!(odd["status"], "idle");
    assert_eq!(sleeper["status"], "running");

    let view = h.read(&planner["id"]).await;
    let texts: Vec<&str> = view["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        texts,
        [
            "CHILD_USER_COUNT_ONE",
            "CHILD_NOTE_FOUR",
            "Edit `child-only.txt` (completed)",
            "RESUMED_QUESTION",
            "RESUMED_NOTE"
        ]
    );
    assert_eq!(
        view["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["text"] == "CHILD_NOTE_FOUR")
            .count(),
        1
    );
    assert_eq!(view["items"][0]["startedAtUnixMs"], 1791208972669_u64);
    assert_eq!(view["items"][0]["completedAtUnixMs"], 1791208972670_u64);
    assert!(
        h.read(&nested["id"])
            .await
            .to_string()
            .contains("NESTED_NOTE")
    );
    assert_eq!(h.read(&odd["id"]).await["items"][0]["text"], "ODD_OUTPUT");
    assert!(
        h.client
            .call(
                "session.subagents.read",
                json!({"sessionId": h.session, "subagentId": "foreign-child"})
            )
            .await
            .is_err()
    );

    let events = h.events().await;
    let parent = events.to_string();
    assert!(parent.contains("PARENT_LAUNCH"), "{parent}");
    assert!(parent.contains("CHILD_DIFF_LINE"), "{parent}");
    assert!(parent.contains("child-only.txt"), "{parent}");
    let list = events["events"].as_array().unwrap();
    let spawning = list
        .iter()
        .find(|event| {
            event["event"]["type"] == "agent_message_chunk"
                && event.to_string().contains("PARENT_LAUNCH")
        })
        .expect("launch")["turnId"]
        .clone();
    let late_at = list
        .iter()
        .position(|event| {
            event["event"]["type"] == "turn_diff_updated"
                && event.to_string().contains("LATE_DIFF_LINE")
        })
        .expect("late diff");
    assert_eq!(list[late_at]["turnId"], spawning);
    // A passive read shows each turn's diff once, in its last update: the ones
    // it superseded keep their place without their text. The child's lines are
    // the spawning turn's, and the turn had its diff while it ran.
    let child_at = list
        .iter()
        .position(|event| {
            event["event"]["type"] == "turn_diff_updated"
                && event.to_string().contains("CHILD_DIFF_LINE")
        })
        .expect("child diff");
    assert_eq!(list[child_at]["turnId"], spawning);
    let completed_at = list
        .iter()
        .position(|event| event["turnId"] == spawning && event["event"]["type"] == "turn_completed")
        .expect("spawning turn ends");
    let first_diff_at = list
        .iter()
        .position(|event| {
            event["turnId"] == spawning && event["event"]["type"] == "turn_diff_updated"
        })
        .expect("the turn's diff");
    assert!(
        first_diff_at < completed_at,
        "the child's diff arrives during the turn"
    );
    assert!(
        late_at > completed_at,
        "a diff after the turn stays on that turn"
    );
    for absent in [
        "CHILD_USER_COUNT_ONE",
        "CHILD_NOTE_FOUR",
        "NESTED_NOTE",
        "FOREIGN_CHILD_MUST_NOT_SURFACE",
        "RESUMED_QUESTION",
        "RESUMED_NOTE",
        "ODD_OUTPUT",
        "STILL_WORKING",
        "STILL_HOLDING",
        "edit-child-1",
        "edit-hold",
        "Edit `child-only.txt` (completed)",
        "subagent_spawned",
    ] {
        assert!(!parent.contains(absent), "{absent} in {parent}");
    }
    let tasks = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|event| event["event"]["type"] == "tasks_changed")
        .expect("tasks");
    let live = tasks["event"]["tasks"]["liveBackground"]
        .as_array()
        .unwrap();
    let ids: Vec<&str> = live
        .iter()
        .map(|task| task["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"child-wake"), "{tasks}");
    assert!(ids.contains(&"child-hold"), "{tasks}");
    let held = tasks["event"]["tasks"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["id"] == "child-hold")
        .expect("holder task");
    assert_eq!(held["kind"], "subagent");
    // A running Grok subagent takes a note (`_x.ai/subagent/message`).
    assert_eq!(held["acceptsMessages"], true, "{held}");

    let stopped = call(
        &h.client,
        "task.stop",
        json!({"sessionId": h.session, "taskId": "child-wake"}),
    )
    .await
    .expect("stop");
    assert_eq!(stopped["accepted"], true);
    let refused = call(
        &h.client,
        "task.stop",
        json!({"sessionId": h.session, "taskId": "wf_1"}),
    )
    .await
    .expect_err("a workflow id is not this child's stop");
    assert!(refused.contains("not running"), "{refused}");
    timeout(Duration::from_secs(10), async {
        loop {
            let list = h.list().await;
            let sleeper = row(&list, "sleeper");
            let events = h.events().await;
            let tasks = events["events"]
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .find(|event| event["event"]["type"] == "tasks_changed");
            let live = tasks
                .and_then(|event| event["event"]["tasks"]["liveBackground"].as_array())
                .map(|live| {
                    live.iter()
                        .filter_map(|task| task["id"].as_str())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if sleeper["status"] == "idle"
                && !live.contains(&"child-wake")
                && live.contains(&"child-hold")
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("stopping one child drops only that child");

    let sleeper_id = sleeper["id"].clone();
    let holder_id = holder["id"].clone();
    let planner_id = planner["id"].clone();
    h.shutdown().await;
    let (child, client) = daemon(h.root.path(), None).await;
    h.child = child;
    h.client = client;
    let again = h.read(&holder_id).await;
    assert_eq!(again["subagent"]["status"], "not_loaded");
    assert!(again.to_string().contains("STILL_HOLDING"));
    assert_eq!(h.read(&sleeper_id).await["subagent"]["status"], "idle");
    assert_eq!(h.read(&planner_id).await["subagent"]["status"], "idle");
    let live = call(&h.client, "session.list", json!({}))
        .await
        .expect("list");
    assert!(
        live["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|session| session["live"] == false)
    );
    call(&h.client, "session.delete", json!({"sessionId": h.session}))
        .await
        .expect("delete");
    assert!(
        h.client
            .call("session.subagents.list", json!({"sessionId": h.session}))
            .await
            .is_err()
    );
    assert!(
        std::fs::read_dir(h.root.path().join("state/subagent-views"))
            .unwrap()
            .next()
            .is_none()
    );
    h.shutdown().await;
}
