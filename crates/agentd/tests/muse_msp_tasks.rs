//! Muse Code background tasks through production dispatch. A command running
//! in the foreground can be sent to the background; the turn then ends while
//! it runs on, its row in that turn follows it to its end, the Background view
//! shows it live and then finished, Stop ends it, and the turn Muse begins
//! about its end is labelled with it. An owned stand-in built from Muse Code
//! 1.3.0's measured behavior; no model.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

struct Harness {
    root: tempfile::TempDir,
    _child: Child,
    rpc: RpcClient,
    session: Value,
}

impl Harness {
    async fn new(env: &[(&str, &str)]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let stand_in = root.path().join("muse");
        std::fs::write(&stand_in, include_str!("fixtures/muse-tasks.py")).unwrap();
        std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_MUSE_PATH", &stand_in);
        for (key, value) in env {
            command.env(key, value);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        let mut h = Self {
            root,
            _child: child,
            rpc,
            session: Value::Null,
        };
        let created = h
            .call(
                "session.create",
                json!({"agent":"muse","workspacePath":h.root.path(),"transport":"msp"}),
            )
            .await
            .unwrap();
        h.session = created["snapshot"]["sessionId"].clone();
        h
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(20), self.rpc.call(method, params))
            .await
            .unwrap()
            .map_err(|error| error.to_string())
    }

    async fn events(&self) -> Vec<Value> {
        self.call(
            "session.events",
            json!({"sessionId":self.session,"afterSeq":0}),
        )
        .await
        .unwrap()["events"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// Wait until `ready` holds for the journal, or fail with what it holds.
    async fn until(&self, what: &str, ready: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let found = timeout(Duration::from_secs(10), async {
            loop {
                let events = self.events().await;
                if ready(&events) {
                    return events;
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        match found {
            Ok(events) => events,
            Err(_) => panic!("{what}: {:#?}", self.events().await),
        }
    }

    fn requests(&self, method: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter_map(|entry| entry.get("request").cloned())
            .filter(|request| request["method"] == method)
            .collect()
    }

    /// Start a prompt whose command stays running, and send it to the
    /// background once it is offered there. Returns its turn and task ids.
    async fn background_a_command(&self) -> (String, String) {
        let turn = self
            .call(
                "turn.start",
                json!({"sessionId":self.session,"prompt":"Run the slow command"}),
            )
            .await
            .unwrap()["turnId"]
            .as_str()
            .unwrap()
            .to_owned();
        let events = self
            .until("the command is offered to the background", |events| {
                last_tasks(events).is_some_and(|tasks| {
                    tasks["items"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|task| task["backgrounded"] == false && task["status"] == "running")
                })
            })
            .await;
        let task = last_tasks(&events).unwrap()["items"][0].clone();
        let id = task["id"].as_str().unwrap().to_owned();
        assert_eq!(task["toolCallId"], format!("muse-{id}"));
        assert_eq!(task["originTurnId"], turn);
        assert_eq!(task["description"], "Run requested sleep command");
        assert_eq!(task["kind"], "bash");
        let accepted = self
            .call(
                "task.background",
                json!({"sessionId":self.session,"toolCallId":format!("muse-{id}")}),
            )
            .await
            .unwrap();
        assert_eq!(accepted["accepted"], true);
        let sent = self.requests("task/background");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["params"]["taskId"], id);
        (turn, id)
    }
}

fn of_type<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|event| event["event"]["type"] == kind)
        .collect()
}

fn last_tasks(events: &[Value]) -> Option<Value> {
    of_type(events, "tasks_changed")
        .last()
        .map(|event| event["event"]["tasks"].clone())
}

fn completed(events: &[Value], turn: &str) -> Option<String> {
    events
        .iter()
        .find(|event| event["event"]["type"] == "turn_completed" && event["turnId"] == turn)
        .map(|event| event["event"]["status"].as_str().unwrap().to_owned())
}

/// The last record of tool `tool` in turn `turn`.
fn tool_row(events: &[Value], turn: &str, tool: &str) -> Option<Value> {
    events
        .iter()
        .rev()
        .find(|event| {
            event["event"]["type"] == "tool_call"
                && event["turnId"] == turn
                && event["event"]["tool_call_id"] == tool
        })
        .map(|event| event["event"].clone())
}

#[tokio::test]
async fn a_command_sent_to_the_background_finishes_there_and_muse_answers_it() {
    let h = Harness::new(&[]).await;
    let (turn, id) = h.background_a_command().await;
    let tool = format!("muse-{id}");

    let events = h
        .until("the task finishes and Muse answers it", |events| {
            last_tasks(events).is_some_and(|tasks| tasks["items"][0]["status"] == "completed")
                && of_type(events, "turn_started").len() == 2
                && completed(events, "muse-turn-2").is_some()
        })
        .await;
    // The turn ended while the command ran on; its row was not failed.
    assert_eq!(completed(&events, &turn).as_deref(), Some("completed"));
    let statuses: Vec<&str> = events
        .iter()
        .filter(|event| {
            event["event"]["type"] == "tool_call" && event["event"]["tool_call_id"] == tool.as_str()
        })
        .map(|event| event["event"]["status"].as_str().unwrap())
        .collect();
    assert!(!statuses.contains(&"failed"), "{statuses:?}");
    // Its end is recorded in its own turn, with its output.
    let row = tool_row(&events, &turn, &tool).unwrap();
    assert_eq!(row["status"], "completed");
    assert_eq!(row["detail"]["output"]["text"], "finished-one\n");
    // Live while it ran; finished now.
    assert!(
        of_type(&events, "tasks_changed")
            .iter()
            .any(|event| { event["event"]["tasks"]["liveBackground"][0]["id"] == id.as_str() })
    );
    let tasks = last_tasks(&events).unwrap();
    assert_eq!(tasks["items"][0]["backgrounded"], true);
    assert!(tasks["liveBackground"].as_array().unwrap().is_empty());
    assert!(tasks["items"][0].get("error").is_none());
    // The turn Muse began about it says why.
    let answer = of_type(&events, "turn_started")[1].clone();
    assert_eq!(answer["turnId"], "muse-turn-2");
    assert_eq!(
        answer["event"]["origin"],
        json!({"type":"background_task","summary":"Run requested sleep command finished in the background"})
    );
    // The Background view reads its output from its row.
    let output = h
        .call("task.read", json!({"sessionId":h.session,"taskId":id}))
        .await
        .unwrap();
    assert_eq!(output["output"]["text"], "finished-one\n");
    // Not running any more: neither control applies.
    let again = h
        .call(
            "task.background",
            json!({"sessionId":h.session,"toolCallId":tool}),
        )
        .await
        .unwrap();
    assert_eq!(again["accepted"], false);
    assert_eq!(h.requests("task/background").len(), 1);
}

#[tokio::test]
async fn stopping_a_background_task_ends_it_and_muse_answers_it() {
    let h = Harness::new(&[("HOLD_TASK", "1")]).await;
    let (turn, id) = h.background_a_command().await;
    h.until("the turn ends while the command runs", |events| {
        completed(events, &turn).is_some()
            && last_tasks(events)
                .is_some_and(|tasks| tasks["liveBackground"][0]["id"] == id.as_str())
    })
    .await;
    assert_eq!(h.snapshot_runtime().await, "ready");

    let stopped = h
        .call("task.stop", json!({"sessionId":h.session,"taskId":id}))
        .await
        .unwrap();
    assert_eq!(stopped["accepted"], true);
    let sent = h.requests("task/stop");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["taskId"], id);
    let events = h
        .until("the task is stopped and Muse answers it", |events| {
            last_tasks(events).is_some_and(|tasks| tasks["items"][0]["status"] == "cancelled")
                && of_type(events, "turn_started").len() == 2
        })
        .await;
    let task = &last_tasks(&events).unwrap()["items"][0];
    assert_eq!(task["error"], "cancelled by runtime client");
    let row = tool_row(&events, &turn, &format!("muse-{id}")).unwrap();
    assert_eq!(row["status"], "cancelled");
    assert_eq!(
        of_type(&events, "turn_started")[1]["event"]["origin"],
        json!({"type":"background_task","summary":"Run requested sleep command was stopped in the background"})
    );

    // Stopped already: not sent again.
    let again = h
        .call("task.stop", json!({"sessionId":h.session,"taskId":id}))
        .await
        .unwrap();
    assert_eq!(again["accepted"], false);
    assert_eq!(h.requests("task/stop").len(), 1);
}

#[tokio::test]
async fn a_command_task_takes_no_message() {
    let h = Harness::new(&[("HOLD_TASK", "1")]).await;
    let (_turn, id) = h.background_a_command().await;
    let refused = h
        .call(
            "task.message",
            json!({"sessionId":h.session,"taskId":id,"prompt":"Are you there?"}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("Only a subagent"), "{refused}");
    assert!(h.requests("subagent/sendMessage").is_empty());
    assert!(h.requests("subagent/followupTask").is_empty());
}

#[tokio::test]
async fn a_command_that_ends_where_it_ran_leaves_no_task() {
    let h = Harness::new(&[]).await;
    let turn = h
        .call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"Run the quick command"}),
        )
        .await
        .unwrap()["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    let events = h
        .until("the turn ends", |events| completed(events, &turn).is_some())
        .await;
    let changes = of_type(&events, "tasks_changed");
    assert_eq!(changes.len(), 2, "{changes:#?}");
    assert_eq!(
        changes[0]["event"]["tasks"]["items"][0]["backgrounded"],
        false
    );
    assert!(
        changes[1]["event"]["tasks"]["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let unknown = h
        .call(
            "task.background",
            json!({"sessionId":h.session,"toolCallId":"muse-nothing"}),
        )
        .await
        .unwrap();
    assert_eq!(unknown["accepted"], false);
    let unknown = h
        .call(
            "task.stop",
            json!({"sessionId":h.session,"taskId":"nothing"}),
        )
        .await
        .unwrap();
    assert_eq!(unknown["accepted"], false);
    assert!(h.requests("task/background").is_empty());
    assert!(h.requests("task/stop").is_empty());
}

#[tokio::test]
async fn closing_the_conversation_stops_a_background_command_and_ends_its_row() {
    let h = Harness::new(&[("HOLD_TASK", "1")]).await;
    let (turn, id) = h.background_a_command().await;
    h.until("the turn ends while the command runs", |events| {
        completed(events, &turn).is_some()
    })
    .await;
    h.call("session.close", json!({"sessionId":h.session}))
        .await
        .unwrap();
    let events = h
        .until("the row ends with its host", |events| {
            tool_row(events, &turn, &format!("muse-{id}"))
                .is_some_and(|row| row["status"] != "in_progress")
        })
        .await;
    assert_eq!(
        tool_row(&events, &turn, &format!("muse-{id}")).unwrap()["status"],
        "cancelled"
    );
    // Stopped through Muse before its host went: a command runs in a session
    // of its own and would outlive a killed host.
    assert_eq!(h.requests("task/stopAll").len(), 1);
    let tasks = last_tasks(&events).unwrap();
    assert_eq!(tasks["items"][0]["status"], "cancelled");
}

#[tokio::test]
async fn closing_an_idle_conversation_stops_nothing() {
    let h = Harness::new(&[]).await;
    h.call("session.close", json!({"sessionId":h.session}))
        .await
        .unwrap();
    assert!(h.requests("task/stopAll").is_empty());
    assert!(h.requests("turn/cancel").is_empty());
}

impl Harness {
    async fn snapshot_runtime(&self) -> String {
        self.call("session.snapshot", json!({"sessionId":self.session}))
            .await
            .unwrap()["runtime"]
            .as_str()
            .unwrap()
            .to_owned()
    }
}

/// Muse's to-do list is the turn's plan, a cancelled item as dropped, and the
/// list that arrives once the turn has ended stays that turn's.
#[tokio::test]
async fn muses_to_do_list_is_the_turns_plan() {
    let h = Harness::new(&[]).await;
    let turn = h
        .call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"plan the work"}),
        )
        .await
        .unwrap()["turnId"]
        .clone();
    let events = h
        .until("both lists arrive", |events| {
            events
                .iter()
                .filter(|event| event["event"]["type"] == "plan_updated")
                .count()
                >= 2
        })
        .await;
    let plans: Vec<&Value> = events
        .iter()
        .filter(|event| event["event"]["type"] == "plan_updated")
        .collect();
    assert!(
        plans.iter().all(|plan| plan["turnId"] == turn),
        "{plans:#?}"
    );
    let statuses = |plan: &Value| -> Vec<String> {
        plan["event"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["status"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(statuses(plans[0]), ["in_progress", "cancelled"]);
    assert_eq!(statuses(plans[1]), ["completed", "cancelled"]);
    assert_eq!(
        plans[1]["event"]["entries"][0]["content"],
        "Read the parser"
    );
}
