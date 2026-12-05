//! Antigravity's subagents through production dispatch: followed as tasks,
//! asked about where they wait, and stopped by themselves. The stand-in plays
//! what 2.19.1 was recorded doing on 2026-10-07.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use synchord_protocol::{RpcClient, RpcInbound, RpcRequest, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    rpc: RpcClient,
    requests: tokio::sync::Mutex<tokio::sync::mpsc::Receiver<RpcRequest>>,
    /// The methods of the notifications the service sent.
    notified: Arc<Mutex<Vec<String>>>,
}
impl Harness {
    async fn new() -> Self {
        Self::with(&[]).await
    }
    async fn with(env: &[(&str, &str)]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/antigravity-server.py");
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_ANTIGRAVITY_SERVER_PATH", fixture)
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let (requests_tx, requests_rx) = tokio::sync::mpsc::channel(32);
        let notified = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&notified);
        tokio::spawn(async move {
            while let Some(frame) = inbox.recv().await {
                match frame {
                    RpcInbound::Request(request) => requests_tx.send(request).await.unwrap(),
                    RpcInbound::Notification(note) => seen.lock().unwrap().push(note.method),
                    _ => {}
                }
            }
        });
        std::fs::write(root.path().join("fixture-auth"), "").unwrap();
        Self {
            root,
            child,
            rpc,
            requests: tokio::sync::Mutex::new(requests_rx),
            notified,
        }
    }
    fn released(&self) -> bool {
        self.notified
            .lock()
            .unwrap()
            .iter()
            .any(|method| method == "session.released")
    }
    async fn call(&self, method: &str, body: Value) -> Value {
        timeout(Duration::from_secs(15), self.rpc.call(method, body))
            .await
            .unwrap()
            .unwrap()
    }
    async fn create(&self, mode: &str) -> Value {
        let workspace = self.root.path().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&workspace).unwrap();
        self.call(
            "session.create",
            json!({"agent":"antigravity","transport":"antigravity_server",
            "workspacePath":workspace,"model":"Gemini 3.6 Flash (Low)","permissionMode":mode}),
        )
        .await["snapshot"]["sessionId"]
            .clone()
    }
    async fn start(&self, id: &Value, prompt: &str) -> Value {
        self.call("turn.start", json!({"sessionId":id,"prompt":prompt}))
            .await["turnId"]
            .clone()
    }
    async fn events(&self, id: &Value) -> Vec<Value> {
        self.call("session.events", json!({"sessionId":id,"afterSeq":0}))
            .await["events"]
            .as_array()
            .unwrap()
            .clone()
    }
    async fn until(&self, id: &Value, predicate: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        timeout(Duration::from_secs(15), async {
            loop {
                let events = self.events(id).await;
                if predicate(&events) {
                    return events;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("expected event")
    }
    fn requests(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("fixture-requests"))
            .unwrap_or_default()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect()
    }
    fn sent(&self, method: &str) -> Vec<Value> {
        self.requests()
            .into_iter()
            .filter(|request| request["method"] == method)
            .map(|request| request["body"].clone())
            .collect()
    }
    async fn request(&self) -> RpcRequest {
        timeout(Duration::from_secs(15), self.requests.lock().await.recv())
            .await
            .unwrap()
            .unwrap()
    }
    async fn stop(mut self) {
        self.call("agentd.shutdown", json!({})).await;
        assert!(
            timeout(Duration::from_secs(10), self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
        // Nothing here writes the settings every Antigravity app shares.
        assert!(self.sent("JetboxWriteState").is_empty());
        // A scenario the stand-in broke on proves nothing about the service.
        assert_eq!(
            std::fs::read_to_string(self.root.path().join("fixture-errors")).unwrap_or_default(),
            ""
        );
    }
}

fn ended(events: &[Value], turn: &Value) -> bool {
    events
        .iter()
        .any(|e| e["turnId"] == *turn && e["event"]["type"] == "turn_completed")
}

/// The tasks as last told.
fn tasks(events: &[Value]) -> Option<&Value> {
    events
        .iter()
        .rfind(|e| e["event"]["type"] == "tasks_changed")
        .map(|e| &e["event"]["tasks"])
}

fn statuses(events: &[Value]) -> Vec<(String, String)> {
    tasks(events)
        .and_then(|tasks| tasks["items"].as_array())
        .into_iter()
        .flatten()
        .map(|task| {
            (
                task["description"].as_str().unwrap_or("").to_owned(),
                task["status"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect()
}

fn live(events: &[Value]) -> usize {
    tasks(events).map_or(0, |tasks| tasks["liveBackground"].as_array().unwrap().len())
}

/// The delegation's row in `turn`, as last told.
fn row<'a>(events: &'a [Value], turn: &Value) -> &'a Value {
    &events
        .iter()
        .rfind(|e| {
            e["turnId"] == *turn
                && e["event"]["type"] == "tool_call"
                && e["event"]["kind"] == "agent"
        })
        .expect("the delegation's row")["event"]
}

#[tokio::test]
async fn a_subagent_is_a_task_while_it_works_and_its_row_ends_when_it_does() {
    let h = Harness::new().await;
    let id = h.create("full-access").await;
    let turn = h.start(&id, "delegate").await;
    // The parent's run ends while the subagent still works.
    let events = h.until(&id, |e| ended(e, &turn) && live(e) == 1).await;
    assert_eq!(
        statuses(&events),
        [("Coder".to_owned(), "running".to_owned())]
    );
    let task = &tasks(&events).unwrap()["items"][0];
    assert_eq!(task["kind"], "subagent");
    assert_eq!(task["originTurnId"], turn);
    assert_eq!(task["toolCallId"], row(&events, &turn)["tool_call_id"]);
    assert_eq!(tasks(&events).unwrap()["observing"], true);
    assert_eq!(
        row(&events, &turn)["status"],
        "in_progress",
        "the server calls the step done once the subagent is started"
    );

    // Its report is answered in a turn the Agent began; then it says its last
    // words and everything of it is idle.
    let events = h
        .until(&id, |e| {
            e.iter()
                .filter(|e| e["event"]["type"] == "turn_completed")
                .count()
                == 2
                && live(e) == 0
                && row(e, &turn)["status"] == "completed"
        })
        .await;
    assert_eq!(
        statuses(&events),
        [("Coder".to_owned(), "completed".to_owned())]
    );
    let task = &tasks(&events).unwrap()["items"][0];
    assert_eq!(task["summary"], "I created boost.txt and told my parent.");
    assert!(task["durationMs"].is_u64());
    let done = row(&events, &turn);
    assert_eq!(
        done["detail"]["input"]["text"],
        "DeepCoder (Coder)\nTask: create boost.txt containing hi."
    );
    assert_eq!(
        done["detail"]["output"]["text"],
        "I created boost.txt and told my parent."
    );

    // What it did, read from its own conversation: told, ran, said.
    let output = h
        .call("task.read", json!({"sessionId": id, "taskId": task["id"]}))
        .await;
    assert_eq!(
        output["output"]["text"],
        "── Message from Parent Agent\nTask: create boost.txt containing hi.\n\n✓ $ echo hi > boost.txt\n\n✓ Send report\n\nI created boost.txt and told my parent."
    );
    assert_eq!(
        h.sent("GetCascadeTrajectorySteps").last().unwrap()["cascadeId"],
        task["id"]
    );
    // Nothing of it runs any more: there is nothing to stop.
    assert_eq!(
        h.call("task.stop", json!({"sessionId": id, "taskId": task["id"]}))
            .await["accepted"],
        false
    );
    assert!(h.sent("ForceStopCascadeTree").is_empty());

    let all = serde_json::to_string(&(&events, &output)).unwrap();
    for private in [
        "PRIVATE_SUBAGENT_REPORT",
        "PRIVATE_SUBAGENT_CONFIG",
        "PRIVATE_SUBAGENT_THOUGHT",
        "private-subagent-log",
    ] {
        assert!(!all.contains(private), "{private}");
    }
    h.stop().await;
}

/// Measured on 2.19.1 under Request Review: the subagent's command waits for
/// the person while its parent's run is long over. Unseen, it waited for ever.
#[tokio::test]
async fn a_completed_report_survives_passive_restart_without_a_parent_message() {
    let mut h = Harness::new().await;
    let report = format!(
        "# Team verification\n{}\nFINAL_REPORT_OK",
        "Verified 中文 🦀.\n".repeat(120)
    );
    std::fs::write(h.root.path().join("fixture-task-report"), &report).unwrap();
    std::fs::write(h.root.path().join("fixture-task-report-no-parent"), "").unwrap();
    let id = h.create("full-access").await;
    let turn = h.start(&id, "delegate").await;
    let events = h
        .until(&id, |events| {
            ended(events, &turn)
                && live(events) == 0
                && tasks(events).is_some_and(|tasks| tasks["items"][0]["report"]["text"] == report)
        })
        .await;
    assert_eq!(
        events
            .iter()
            .filter(|e| e["event"]["type"] == "turn_started")
            .count(),
        1
    );
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("PRIVATE_SUBAGENT_THOUGHT")
    );
    let task_id = tasks(&events).unwrap()["items"][0]["id"].clone();
    h.call("session.close", json!({"sessionId":id})).await;
    h.call("agentd.shutdown", json!({})).await;
    assert!(h.child.wait().await.unwrap().success());
    let starts = std::fs::read_to_string(h.root.path().join("fixture-starts")).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", h.root.path())
        .env("SYNCHORD_STATE_DIR", h.root.path().join("state"))
        .env(
            "SYNCHORD_ANTIGRAVITY_SERVER_PATH",
            h.root.path().join("missing-server"),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, mut inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    let opened = rpc
        .call("session.open", json!({"sessionId":id,"deferStart":true}))
        .await
        .unwrap();
    let kept = &opened["snapshot"]["tasks"]["items"][0];
    assert_eq!(kept["id"], task_id);
    assert_eq!(kept["report"]["text"], report);
    assert_eq!(kept["description"], "Coder");
    assert_eq!(
        std::fs::read_to_string(h.root.path().join("fixture-starts")).unwrap(),
        starts
    );
    rpc.call("agentd.shutdown", json!({})).await.unwrap();
    assert!(child.wait().await.unwrap().success());
}

#[tokio::test]
async fn a_subagent_that_waits_is_asked_about_after_its_parents_turn_has_ended() {
    let h = Harness::new().await;
    let id = h.create("ask").await;
    let turn = h.start(&id, "delegate and ask").await;
    let request = h.request().await;
    assert_eq!(request.method, "approval.request");
    assert_eq!(request.params["sessionId"], id);
    assert_eq!(request.params["turnId"], turn);
    assert_eq!(request.params["title"], "Running shell command");
    let detail = &request.params["detail"];
    assert_eq!(detail["subagent"], "Shell Command Runner");
    assert_eq!(detail["tool"]["type"], "command");
    assert_eq!(detail["tool"]["command"], "echo hi > sub.txt");
    let options: Vec<&str> = request.params["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|option| option["optionId"].as_str().unwrap())
        .collect();
    assert_eq!(options, ["allow_once", "allow_conversation", "deny"]);

    let events = h.until(&id, |e| ended(e, &turn)).await;
    assert_eq!(
        statuses(&events),
        [(
            "Shell Command Runner".to_owned(),
            "waitingApproval".to_owned()
        )]
    );
    assert_eq!(
        tasks(&events).unwrap()["items"][0]["summary"],
        "echo hi > sub.txt"
    );
    // The request is in the record, with the turn that had ended by then.
    let asked = events
        .iter()
        .position(|e| e["event"]["type"] == "approval_requested")
        .unwrap();
    assert_eq!(events[asked]["turnId"], turn);
    assert_eq!(
        events[asked]["event"]["detail"]["subagent"],
        "Shell Command Runner"
    );

    // Allowed: answered in the subagent's own conversation, which goes on.
    let child = tasks(&events).unwrap()["items"][0]["id"].clone();
    h.rpc
        .respond_success(request.id, json!({"optionId": "allow_once"}))
        .await
        .unwrap();
    let events = h
        .until(&id, |e| {
            live(e) == 0 && row(e, &turn)["status"] == "completed"
        })
        .await;
    let answers = h.sent("HandleCascadeUserInteraction");
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0]["cascadeId"], child);
    assert_ne!(
        answers[0]["cascadeId"],
        h.sent("StartCascade")[0]["cascadeId"]
    );
    assert_eq!(
        answers[0]["interaction"]["permission"],
        json!({"allow": true, "scope": "PERMISSION_SCOPE_ONCE", "sandboxOverride": false})
    );
    assert_eq!(answers[0]["interaction"]["stepIndex"], 1);
    assert!(
        events
            .iter()
            .any(|e| e["event"]["type"] == "agent_message_chunk"
                && e["event"]["text"] == "The subagent ran it.")
    );
    assert_eq!(
        statuses(&events),
        [("Shell Command Runner".to_owned(), "completed".to_owned())]
    );

    // Opened again, nothing is said to have been dropped.
    h.call("session.close", json!({"sessionId": id})).await;
    let opened = h.call("session.open", json!({"sessionId": id})).await;
    assert_eq!(opened["pendingApprovalsDropped"], false);
    h.stop().await;
}

#[tokio::test]
async fn a_subagent_refused_says_so_and_a_question_of_one_is_the_persons_to_answer() {
    let h = Harness::new().await;
    let id = h.create("ask").await;
    let turn = h.start(&id, "delegate and ask").await;
    let request = h.request().await;
    h.until(&id, |e| ended(e, &turn)).await;
    h.rpc
        .respond_success(request.id, json!({"optionId": "deny"}))
        .await
        .unwrap();
    let events = h
        .until(&id, |e| {
            live(e) == 0 && row(e, &turn)["status"] == "completed"
        })
        .await;
    assert_eq!(
        h.sent("HandleCascadeUserInteraction")[0]["interaction"]["permission"]["allow"],
        false
    );
    assert!(
        events
            .iter()
            .any(|e| e["event"]["type"] == "agent_message_chunk"
                && e["event"]["text"] == "The subagent was refused.")
    );
    assert_eq!(
        row(&events, &turn)["detail"]["output"]["text"],
        "The command was not allowed."
    );

    // A question: asked of the person, with who asks, and no turn's.
    let turn = h.start(&id, "delegate and question").await;
    let request = h.request().await;
    assert_eq!(request.method, "input.request");
    assert_eq!(request.params["sessionId"], id);
    assert_eq!(request.params["subagent"], "Shell Command Runner");
    assert!(request.params.get("turnId").is_none());
    assert!(
        request.params["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|field| field["id"] == "q0" && field["label"] == "Which file?")
    );
    // A message sent meanwhile does not take the question away.
    h.until(&id, |e| ended(e, &turn)).await;
    let other = h.start(&id, "hello").await;
    h.until(&id, |e| ended(e, &other)).await;
    h.rpc
        .respond_success(
            request.id,
            json!({"action": "accept", "values": {"q0": "b"}}),
        )
        .await
        .unwrap();
    let events = h
        .until(&id, |e| {
            e.iter().any(|e| {
                e["event"]["type"] == "agent_message_chunk"
                    && e["event"]["text"] == "The subagent asked and was told b."
            })
        })
        .await;
    assert!(!events.is_empty());
    let answer = h.sent("HandleCascadeUserInteraction").pop().unwrap();
    assert_eq!(
        answer["interaction"]["askQuestion"]["responses"][0]["selectedOptionIds"],
        json!(["b"])
    );

    // An answer the server does not take ends no turn: it is said, once.
    std::fs::write(h.root.path().join("fixture-child-answer-fails"), "").unwrap();
    let turn = h.start(&id, "delegate and ask").await;
    let request = h.request().await;
    h.until(&id, |e| ended(e, &turn)).await;
    h.rpc
        .respond_success(request.id, json!({"optionId": "allow_once"}))
        .await
        .unwrap();
    let events = h
        .until(&id, |e| {
            e.iter().any(|e| {
                e["event"]["type"] == "notice"
                    && e["event"]["text"]
                        == "Antigravity did not take the answer to its subagent's request"
            })
        })
        .await;
    assert_eq!(
        events
            .iter()
            .find(|e| e["turnId"] == turn && e["event"]["type"] == "turn_completed")
            .unwrap()["event"]["status"],
        "completed"
    );
    assert!(
        !events
            .iter()
            .any(|e| e["event"]["type"] == "protocol_error")
    );
    h.stop().await;
}

/// Measured on 2.19.1: a subagent's run is cancelled with its parent told;
/// one between runs has none to cancel, and its tree is stopped instead.
#[tokio::test]
async fn one_subagent_is_stopped_by_itself_with_what_it_started() {
    let h = Harness::new().await;
    let id = h.create("full-access").await;
    let turn = h.start(&id, "delegate long").await;
    // What it is doing now is said with it.
    let events = h
        .until(&id, |e| {
            ended(e, &turn)
                && live(e) == 1
                && tasks(e).unwrap()["items"][0]["summary"] == "sleep 90"
        })
        .await;
    let task = tasks(&events).unwrap()["items"][0].clone();
    assert_eq!(
        h.call("task.stop", json!({"sessionId": id, "taskId": task["id"]}))
            .await["accepted"],
        true
    );
    let events = h
        .until(&id, |e| {
            live(e) == 0 && row(e, &turn)["status"] == "cancelled"
        })
        .await;
    assert_eq!(
        statuses(&events),
        [("Command Executor".to_owned(), "stopped".to_owned())]
    );
    assert_eq!(
        h.sent("CancelCascadeInvocation"),
        [json!({"cascadeId": task["id"], "killBackgroundTasks": true, "notifyParent": true})]
    );
    assert_eq!(
        h.sent("ForceStopCascadeTree"),
        [json!({"conversationId": task["id"]})]
    );
    // The conversation itself goes on.
    let next = h.start(&id, "hello").await;
    let events = h.until(&id, |e| ended(e, &next)).await;
    assert_eq!(
        events
            .iter()
            .find(|e| e["turnId"] == next && e["event"]["type"] == "turn_completed")
            .unwrap()["event"]["status"],
        "completed"
    );

    // A subagent's own subagent is followed too; stopping the one above it
    // stops both, though the one above is between runs.
    let turn = h.start(&id, "delegate nested").await;
    let events = h.until(&id, |e| ended(e, &turn) && live(e) == 2).await;
    let items = tasks(&events).unwrap()["items"].as_array().unwrap().clone();
    assert_eq!(
        statuses(&events)[1..],
        [
            ("Command Executor".to_owned(), "running".to_owned()),
            ("Subagent B".to_owned(), "running".to_owned())
        ]
    );
    assert_eq!(
        items[2]["toolCallId"], items[1]["toolCallId"],
        "both under the one delegation"
    );
    let above = items[1]["id"].clone();
    assert_eq!(
        h.call("task.stop", json!({"sessionId": id, "taskId": above}))
            .await["accepted"],
        true
    );
    let events = h
        .until(&id, |e| {
            live(e) == 0 && row(e, &turn)["status"] == "cancelled"
        })
        .await;
    assert!(
        statuses(&events)
            .iter()
            .all(|(_, status)| status == "stopped")
    );
    assert_eq!(
        h.sent("ForceStopCascadeTree").last().unwrap(),
        &json!({"conversationId": above})
    );

    // Only this conversation's own subagents are stopped from it.
    let other = h.create("full-access").await;
    assert!(
        h.rpc
            .call("task.stop", json!({"sessionId": other, "taskId": above}))
            .await
            .is_err()
    );
    assert!(
        h.rpc
            .call(
                "task.stop",
                json!({"sessionId": id, "taskId": "not-a-task"})
            )
            .await
            .is_err()
    );
    h.stop().await;
}

#[tokio::test]
async fn closing_a_conversation_stops_what_its_subagents_do_and_ask() {
    let h = Harness::new().await;
    let id = h.create("ask").await;
    let turn = h.start(&id, "delegate and ask").await;
    let request = h.request().await;
    h.until(&id, |e| ended(e, &turn) && live(e) == 1).await;
    let native = h.sent("StartCascade")[0]["cascadeId"].clone();
    h.call("session.close", json!({"sessionId": id})).await;
    assert_eq!(
        h.sent("ForceStopCascadeTree"),
        [json!({"conversationId": native})]
    );
    // The card is withdrawn; an answer that still comes changes nothing.
    let _ = h
        .rpc
        .respond_success(request.id, json!({"optionId": "allow_once"}))
        .await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(h.sent("HandleCascadeUserInteraction").is_empty());
    let opened = h
        .call("session.open", json!({"sessionId": id, "deferStart": true}))
        .await;
    let kept = &opened["snapshot"]["tasks"];
    assert_eq!(kept["observing"], false);
    assert_eq!(kept["liveBackground"], json!([]));
    assert_eq!(kept["items"][0]["status"], "stopped");
    h.stop().await;
}

/// A stream taken up again is the count: a subagent it names is still at
/// work, and one it does not name is not, whatever was last heard of it.
#[tokio::test]
async fn a_stream_taken_up_again_counts_the_subagents_again() {
    let h = Harness::new().await;
    let id = h.create("full-access").await;
    let turn = h.start(&id, "delegate long").await;
    h.until(&id, |e| ended(e, &turn) && live(e) == 1).await;
    let fault = h.start(&id, "stream fault").await;
    let events = h.until(&id, |e| ended(e, &fault)).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    let events = h.until(&id, |e| e.len() >= events.len()).await;
    assert_eq!(live(&events), 1, "named again, it is still at work");

    std::fs::write(h.root.path().join("fixture-forget-subagents"), "").unwrap();
    let fault = h.start(&id, "stream fault").await;
    h.until(&id, |e| ended(e, &fault)).await;
    let events = h
        .until(&id, |e| {
            live(e) == 0 && row(e, &turn)["status"] == "cancelled"
        })
        .await;
    assert_eq!(
        statuses(&events),
        [("Command Executor".to_owned(), "stopped".to_owned())]
    );
    h.stop().await;
}

/// Measured on 2.19.1: a subagent is told in its own conversation. At work,
/// it takes the words at its next invocation; stopped or done, it runs again
/// on them, and its report is answered as any report is.
#[tokio::test]
async fn the_person_tells_a_subagent_what_to_do_at_work_or_after_it_ended() {
    let h = Harness::new().await;
    let id = h.create("full-access").await;
    let turn = h.start(&id, "delegate long").await;
    let events = h.until(&id, |e| ended(e, &turn) && live(e) == 1).await;
    let task = tasks(&events).unwrap()["items"][0].clone();
    assert_eq!(task["acceptsMessages"], true);
    let tell = |prompt: &str| json!({"sessionId": id, "taskId": task["id"], "prompt": prompt});

    // At work: for its next invocation.
    assert_eq!(
        h.call(
            "task.message",
            tell("  Also write a note.\nIn the same folder.  ")
        )
        .await["accepted"],
        true
    );
    let sent = h.sent("SendUserCascadeMessage").pop().unwrap();
    assert_eq!(sent["cascadeId"], task["id"]);
    assert_eq!(
        sent["items"],
        json!([{"text": "Also write a note.\nIn the same folder."}])
    );
    assert_eq!(
        sent["deliveryStrategy"],
        "MESSAGE_DELIVERY_STRATEGY_NEXT_INVOCATION"
    );
    assert_eq!(sent["continueAfterInjection"], false);
    assert!(
        sent["cascadeConfig"]["plannerConfig"]["planModel"]
            .as_str()
            .is_some_and(|model| !model.is_empty())
    );
    // The words are in its output, as the person's.
    let read = json!({"sessionId": id, "taskId": task["id"]});
    timeout(Duration::from_secs(10), async {
        loop {
            let output = h.call("task.read", read.clone()).await;
            if output["output"]["text"]
                .as_str()
                .unwrap()
                .contains("› Also write a note.\n› In the same folder.")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the message in its output");
    assert_eq!(live(&h.events(&id).await), 1, "it goes on with its command");

    // Stopped, then told to go on: it runs again, its row with it, and its
    // report is answered in a turn the Agent began.
    h.call("task.stop", json!({"sessionId": id, "taskId": task["id"]}))
        .await;
    h.until(&id, |e| {
        live(e) == 0 && row(e, &turn)["status"] == "cancelled"
    })
    .await;
    assert_eq!(
        h.call("task.message", tell("Run it after all.")).await["accepted"],
        true
    );
    let sent = h.sent("SendUserCascadeMessage").pop().unwrap();
    assert_eq!(sent["items"], json!([{"text": "Run it after all."}]));
    assert!(
        sent.get("deliveryStrategy").is_none(),
        "one that has ended is simply told"
    );
    let events = h
        .until(&id, |e| {
            e.iter()
                .filter(|e| e["event"]["type"] == "turn_completed")
                .count()
                == 2
                && live(e) == 0
                && row(e, &turn)["status"] == "completed"
        })
        .await;
    let row_states: Vec<&str> = events
        .iter()
        .filter(|e| {
            e["turnId"] == turn
                && e["event"]["type"] == "tool_call"
                && e["event"]["kind"] == "agent"
        })
        .map(|e| e["event"]["status"].as_str().unwrap())
        .collect();
    assert_eq!(
        row_states,
        ["in_progress", "cancelled", "in_progress", "completed"],
        "at work, stopped, at work again, done"
    );
    assert_eq!(
        statuses(&events),
        [("Command Executor".to_owned(), "completed".to_owned())]
    );
    assert!(
        events
            .iter()
            .any(|e| e["event"]["type"] == "agent_message_chunk"
                && e["event"]["text"] == "The subagent did as it was told.")
    );
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("PRIVATE_SUBAGENT_REPORT")
    );

    // Words are needed, and only this conversation's own subagents are told.
    for refused in [
        tell("   "),
        json!({"sessionId": id, "taskId": "not-a-task", "prompt": "hello"}),
    ] {
        assert!(h.rpc.call("task.message", refused).await.is_err());
    }
    let other = h.create("full-access").await;
    assert!(
        h.rpc
            .call(
                "task.message",
                json!({"sessionId": other, "taskId": task["id"], "prompt": "hello"})
            )
            .await
            .is_err()
    );
    assert_eq!(
        h.sent("SendUserCascadeMessage")
            .iter()
            .filter(|sent| sent["cascadeId"] == task["id"])
            .count(),
        2
    );
    h.stop().await;
}

/// A conversation out of view is let go of once it has been idle a while, and letting go stops its subagents. One whose subagent still
/// works is not idle, though no turn of its own runs.
#[tokio::test]
async fn a_conversation_is_not_let_go_of_while_its_subagent_works() {
    let h = Harness::with(&[("SYNCHORD_IDLE_RELEASE_MS", "300")]).await;
    let id = h.create("full-access").await;
    let turn = h.start(&id, "delegate long").await;
    let events = h.until(&id, |e| ended(e, &turn) && live(e) == 1).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!h.released(), "its subagent is at work");
    assert!(h.sent("ForceStopCascadeTree").is_empty());
    // Stopped, nothing of it runs, and the conversation is let go of.
    let task = tasks(&events).unwrap()["items"][0]["id"].clone();
    h.call("task.stop", json!({"sessionId": id, "taskId": task}))
        .await;
    timeout(Duration::from_secs(10), async {
        while !h.released() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("let go of once idle");
    h.stop().await;
}

#[tokio::test]
async fn auto_mode_subagent_safety_checks_are_asked_about_and_noted_in_context() {
    let h = Harness::new().await;
    let id = h.create("auto").await;

    let safety_turn = h.start(&id, "delegate auto safety").await;
    h.until(&id, |e| {
        live(e) == 0 && row(e, &safety_turn)["status"] == "completed"
    })
    .await;
    let ctx = h
        .call("session.context", json!({"sessionId": id, "refresh": true}))
        .await;
    assert!(
        ctx["notes"].as_array().unwrap().iter().any(|n| {
            n.as_str().is_some_and(|s| {
                s.contains("1 Auto safety-model check") && s.contains("PolicyGuardian")
            })
        }),
        "{ctx}"
    );

    // If a subagent under Auto hits a safety prompt, Synchord forwards it to the person.
    let ask_turn = h.start(&id, "delegate and ask").await;
    let request = h.request().await;
    assert_eq!(request.method, "approval.request");
    assert_eq!(request.params["detail"]["subagent"], "Shell Command Runner");
    h.rpc
        .respond_success(request.id, json!({"optionId": "deny"}))
        .await
        .unwrap();
    h.until(&id, |e| {
        live(e) == 0 && row(e, &ask_turn)["status"] == "completed"
    })
    .await;
    h.stop().await;
}

#[tokio::test]
async fn silent_232_subagent_without_subtrajectory_updates_asks_approval_and_finishes() {
    let h = Harness::new().await;
    std::fs::write(h.root.path().join("fixture-omit-subtrajectory-updates"), "").unwrap();
    let id = h.create("auto").await;

    let turn = h.start(&id, "delegate and ask").await;
    let request = h.request().await;
    assert_eq!(request.method, "approval.request");
    assert_eq!(request.params["sessionId"], id);
    assert_eq!(request.params["turnId"], turn);
    assert_eq!(request.params["detail"]["subagent"], "Shell Command Runner");
    h.rpc
        .respond_success(request.id, json!({"optionId": "deny"}))
        .await
        .unwrap();
    let events = h
        .until(&id, |e| {
            live(e) == 0 && row(e, &turn)["status"] == "completed"
        })
        .await;
    assert!(
        events
            .iter()
            .any(|e| e["event"]["type"] == "approval_requested"),
        "expected durable approval_requested event"
    );
    h.stop().await;
}
