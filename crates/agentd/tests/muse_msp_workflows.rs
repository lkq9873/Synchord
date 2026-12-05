//! Muse Code workflows through production dispatch. A workflow the model
//! launches -- how Muse Code 1.3.0 runs a subagent it is asked for -- runs on
//! past the turn that launched it: its row in that turn follows its agents to
//! the result, the Background view shows it live and then finished, Stop
//! cancels its run, closing cancels it too, and the turn Muse begins about its
//! end is labelled with it. A subagent the model spawns directly is a task
//! until its result is ready, and Stop stops it. An owned stand-in built from
//! Muse Code 1.3.0's measured behavior; no model.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

const HANG: Duration = Duration::from_secs(180);

fn executable(path: &Path, source: &str) {
    let draft = path.with_extension("draft");
    std::fs::write(&draft, source).unwrap();
    let installed = std::process::Command::new("install")
        .args(["-m", "755"])
        .arg(&draft)
        .arg(path)
        .status()
        .unwrap();
    assert!(installed.success(), "install {}", path.display());
    std::fs::remove_file(&draft).unwrap();
}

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
        executable(&stand_in, include_str!("fixtures/muse-workflow.py"));
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_TEST_SESSION_LAUNCH_TIMEOUT_MS", "180000")
            .env("SYNCHORD_BOUNDED_RPC_TIMEOUT_MS", "120000")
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
        timeout(HANG, self.rpc.call(method, params))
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
        let found = timeout(HANG, async {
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
        let text =
            std::fs::read_to_string(self.root.path().join("calls.jsonl")).unwrap_or_default();
        let mut lines = text.lines().peekable();
        let mut sent = Vec::new();
        while let Some(line) = lines.next() {
            if lines.peek().is_none() && !text.ends_with('\n') {
                break;
            }
            if let Ok(entry) = serde_json::from_str::<Value>(line)
                && let Some(request) = entry.get("request")
                && request["method"] == method
            {
                sent.push(request.clone());
            }
        }
        sent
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

impl Harness {
    /// Ask for a subagent: the model launches a workflow and the turn ends.
    async fn launch(&self) -> String {
        let turn = self
            .call(
                "turn.start",
                json!({"sessionId":self.session,"prompt":"Spawn one subagent to reply PONG"}),
            )
            .await
            .unwrap()["turnId"]
            .as_str()
            .unwrap()
            .to_owned();
        self.until("the workflow runs past its turn", |events| {
            completed(events, &turn).is_some()
                && of_type(events, "tasks_changed")
                    .iter()
                    .any(|event| event["event"]["tasks"]["liveBackground"][0]["id"] == RUN)
        })
        .await;
        turn
    }
}

const RUN: &str = "workflow-run-model-tool-call_01a0db61";

#[tokio::test]
async fn a_workflow_runs_past_its_turn_and_muse_answers_its_result() {
    let h = Harness::new(&[]).await;
    let turn = h.launch().await;
    let events = h
        .until("the workflow finishes and Muse answers", |events| {
            last_tasks(events).is_some_and(|tasks| tasks["items"][0]["status"] == "completed")
                && completed(events, "muse-turn-1").is_some()
        })
        .await;
    let task = last_tasks(&events).unwrap()["items"][0].clone();
    assert_eq!(task["kind"], "workflow");
    assert_eq!(task["description"], "model-chosen generated workflow");
    assert_eq!(task["originTurnId"], turn);
    assert_eq!(task["backgrounded"], true);
    assert_eq!(task["summary"], "PONG");
    assert_eq!(task["usage"]["tokens"], 9941);
    // Its row stays open past the turn, then shows each agent and the result.
    let rows: Vec<&Value> = events
        .iter()
        .filter(|event| {
            event["event"]["type"] == "tool_call"
                && event["event"]["tool_call_id"] == "muse-workflow-item-1"
        })
        .collect();
    assert!(rows.iter().all(|row| row["turnId"] == turn.as_str()));
    assert!(
        !rows.iter().any(|row| row["event"]["status"] == "failed"),
        "{rows:#?}"
    );
    let last = rows.last().unwrap();
    assert_eq!(last["event"]["status"], "completed");
    assert_eq!(last["event"]["kind"], "agent");
    assert_eq!(last["event"]["title"], "model-chosen generated workflow");
    assert_eq!(
        last["event"]["detail"]["output"]["text"],
        "agent 1: completed · 1.9 s · 9941 tokens\n\nPONG"
    );
    let answer = of_type(&events, "turn_started")
        .into_iter()
        .find(|event| event["turnId"] == "muse-turn-1")
        .unwrap();
    assert_eq!(
        answer["event"]["origin"],
        json!({"type":"background_task","summary":"model-chosen generated workflow finished in the background"})
    );
    let output = h
        .call("task.read", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    assert!(output["output"]["text"].as_str().unwrap().ends_with("PONG"));
}

#[tokio::test]
async fn stop_cancels_a_workflows_run() {
    let h = Harness::new(&[("HOLD_WORKFLOW", "1")]).await;
    h.launch().await;
    let stopped = h
        .call("task.stop", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    assert_eq!(stopped["accepted"], true);
    let sent = h.requests("workflow/cancel");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["workflowRunId"], RUN);
    assert!(h.requests("task/stop").is_empty());
    let events = h
        .until("the workflow is cancelled and Muse answers", |events| {
            last_tasks(events).is_some_and(|tasks| tasks["items"][0]["status"] == "cancelled")
                && completed(events, "muse-turn-1").is_some()
        })
        .await;
    let answer = of_type(&events, "turn_started")
        .into_iter()
        .find(|event| event["turnId"] == "muse-turn-1")
        .unwrap();
    assert_eq!(
        answer["event"]["origin"],
        json!({"type":"background_task","summary":"model-chosen generated workflow was stopped in the background"})
    );
}

#[tokio::test]
async fn pause_holds_a_running_workflow() {
    let h = Harness::new(&[("HOLD_WORKFLOW", "1")]).await;
    h.launch().await;
    let paused = h
        .call("task.pause", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    assert_eq!(paused["accepted"], true);
    let sent = h.requests("workflow/pause");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["workflowRunId"], RUN);
    assert!(h.requests("workflow/cancel").is_empty());
    let events = h
        .until("the workflow is held", |events| {
            last_tasks(events).is_some_and(|tasks| tasks["items"][0]["status"] == "paused")
                // The task row is journaled before its tool output. Wait for
                // both facts before checking the final output below.
                && events.iter().any(|event| {
                    event["event"]["type"] == "tool_call"
                        && event["event"]["tool_call_id"] == "muse-workflow-item-1"
                        && event["event"]["detail"]["output"]["text"]
                            == "Paused\nagent 1: cancelled"
                })
        })
        .await;
    let tasks = last_tasks(&events).unwrap();
    assert!(tasks["liveBackground"].as_array().unwrap().is_empty());
    // Its row says it is held, and no turn follows the pause.
    let row = events
        .iter()
        .rev()
        .find(|event| {
            event["event"]["type"] == "tool_call"
                && event["event"]["tool_call_id"] == "muse-workflow-item-1"
        })
        .unwrap();
    assert_eq!(
        row["event"]["detail"]["output"]["text"],
        "Paused\nagent 1: cancelled"
    );
    assert_eq!(
        of_type(&events, "turn_started").len(),
        1,
        "no turn follows the pause"
    );
    // Held already: not sent again. Nor stopped: the held run is not live.
    let again = h
        .call("task.pause", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    assert_eq!(again["accepted"], false);
    assert_eq!(h.requests("workflow/pause").len(), 1);
    let stopped = h
        .call("task.stop", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    assert_eq!(stopped["accepted"], false);
    assert!(h.requests("workflow/cancel").is_empty());
}

const CHILD: &str = "01a0db61-91d4-7100-b476-ba0059b256c8";

#[tokio::test]
async fn retry_restarts_a_running_workflows_child_and_refuses_a_rapid_repeat() {
    let h = Harness::new(&[("HOLD_WORKFLOW", "1")]).await;
    h.launch().await;
    // The run's row names its child once the children arrive; a retry
    // before that has nothing to name.
    h.until("the child arrives and offers retry", |events| {
        events.iter().rev().any(|event| {
            event["event"]["type"] == "tool_call"
                && event["event"]["tool_call_id"] == "muse-workflow-item-1"
                && event["event"]["detail"]["output"]["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("agent 1: running"))
        }) && last_tasks(events).is_some_and(|tasks| tasks["items"][0]["retryable"] == true)
    })
    .await;
    let retried = h
        .call("task.retry", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    assert_eq!(retried["accepted"], true);
    let sent = h.requests("workflow/childControl");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["workflowRunId"], RUN);
    assert_eq!(sent[0]["params"]["childId"], CHILD);
    assert_eq!(sent[0]["params"]["attempt"], json!(1));
    assert_eq!(sent[0]["params"]["action"], "retry");
    // The fold lands: the row shows the superseded attempt and the next, and
    // within the cooldown the flag clears as the new attempt starts.
    h.until(
        "the retry folds, the next attempt starts, and the cooldown clears the flag",
        |events| {
            events.iter().rev().any(|event| {
                event["event"]["type"] == "tool_call"
                    && event["event"]["tool_call_id"] == "muse-workflow-item-1"
                    && event["event"]["detail"]["output"]["text"]
                        .as_str()
                        .is_some_and(|text| text.contains("agent 2: running"))
            }) && last_tasks(events)
                .is_some_and(|tasks| tasks["items"][0].get("retryable") != Some(&json!(true)))
        },
    )
    .await;
    // A rapid repeat would land on the new attempt: refused before the wire.
    let repeat = h
        .call("task.retry", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap_err();
    assert!(repeat.contains("just retried"), "{repeat}");
    assert_eq!(h.requests("workflow/childControl").len(), 1);
}

#[tokio::test]
async fn retry_is_not_offered_for_a_held_or_ended_run() {
    let h = Harness::new(&[("HOLD_WORKFLOW", "1")]).await;
    h.launch().await;
    h.call("task.pause", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    h.until("the workflow is held", |events| {
        last_tasks(events).is_some_and(|tasks| tasks["items"][0]["status"] == "paused")
    })
    .await;
    let held = h
        .call("task.retry", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    assert_eq!(held["accepted"], false);
    assert!(h.requests("workflow/childControl").is_empty());
    assert!(
        last_tasks(&h.events().await)
            .is_some_and(|tasks| tasks["items"][0].get("retryable") != Some(&json!(true))),
        "a held run offers no retry"
    );

    let h = Harness::new(&[]).await;
    h.launch().await;
    h.until("the workflow finishes", |events| {
        last_tasks(events).is_some_and(|tasks| tasks["items"][0]["status"] == "completed")
    })
    .await;
    let ended = h
        .call("task.retry", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    assert_eq!(ended["accepted"], false);
    assert!(h.requests("workflow/childControl").is_empty());
    assert!(
        last_tasks(&h.events().await)
            .is_some_and(|tasks| tasks["items"][0].get("retryable") != Some(&json!(true))),
        "an ended run offers no retry"
    );
}

#[tokio::test]
async fn resume_continues_a_held_workflow_without_ending_it() {
    let h = Harness::new(&[("HOLD_WORKFLOW", "1"), ("MUSE_VERSION", "1.4.6")]).await;
    h.launch().await;
    h.call("task.pause", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    h.until("the workflow is held and offers resume", |events| {
        last_tasks(events).is_some_and(|tasks| {
            tasks["items"][0]["status"] == "paused" && tasks["items"][0]["resumable"] == true
        })
    })
    .await;
    let resumed = h
        .call("task.resume", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    assert_eq!(resumed["accepted"], true);
    let sent = h.requests("workflow/resume");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["workflowRunId"], RUN);
    // The held item unpauses; the continuation relaunches attempt 2.
    h.until("attempt 2 runs", |events| {
        last_tasks(events).is_some_and(|tasks| {
            tasks["items"][0]["status"] == "running" && tasks["items"][0]["resumable"] != true
        }) && events.iter().rev().any(|event| {
            event["event"]["type"] == "tool_call"
                && event["event"]["tool_call_id"] == "muse-workflow-item-3"
                && event["event"]["detail"]["output"]["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("agent 1: running"))
        })
    })
    .await;
    let events = h
        .until("the continuation completes with PEAR", |events| {
            // The completion is journaled before its end notice, in the
            // same inbox turn: wait for both, or the check below can read
            // between them on a busy machine.
            last_tasks(events).is_some_and(|tasks| {
                tasks["items"][0]["status"] == "completed" && tasks["items"][0]["summary"] == "PEAR"
            }) && of_type(events, "turn_started")
                .iter()
                .any(|event| event["event"]["origin"]["type"] == "background_task")
        })
        .await;
    // Exactly one end is announced: the reconciler ended nothing.
    let ends: Vec<&Value> = of_type(&events, "turn_started")
        .into_iter()
        .filter(|event| event["event"]["origin"]["type"] == "background_task")
        .collect();
    assert_eq!(ends.len(), 1);
    assert_eq!(
        ends[0]["event"]["origin"]["summary"],
        "model-chosen generated workflow finished in the background"
    );
    // And it drew no row.
    assert!(
        !events
            .iter()
            .any(|event| event["event"]["type"] == "tool_call"
                && event["event"]["tool_call_id"] == "muse-workflow-item-2"),
        "the reconciler draws no row"
    );
    let rows: Vec<&Value> = events
        .iter()
        .filter(|event| {
            event["event"]["type"] == "tool_call"
                && event["event"]["tool_call_id"] == "muse-workflow-item-3"
        })
        .collect();
    assert_eq!(rows.last().unwrap()["event"]["status"], "completed");
    assert!(
        rows.last().unwrap()["event"]["detail"]["output"]["text"]
            .as_str()
            .is_some_and(|text| text.ends_with("PEAR")),
        "{rows:#?}"
    );
}

#[tokio::test]
async fn resume_is_refused_on_hosts_without_it() {
    let h = Harness::new(&[("HOLD_WORKFLOW", "1")]).await;
    h.launch().await;
    h.call("task.pause", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    h.until("the workflow is held without offering resume", |events| {
        last_tasks(events).is_some_and(|tasks| {
            tasks["items"][0]["status"] == "paused"
                && tasks["items"][0].get("resumable") != Some(&json!(true))
        })
    })
    .await;
    let refused = h
        .call("task.resume", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap_err();
    assert!(refused.contains("needs 1.4.6 or newer"), "{refused}");
    assert!(refused.contains("1.3.0"), "{refused}");
    assert!(h.requests("workflow/resume").is_empty());
}

#[tokio::test]
async fn resume_refuses_a_rapid_repeat() {
    let h = Harness::new(&[
        ("HOLD_WORKFLOW", "1"),
        ("MUSE_VERSION", "1.4.6"),
        ("RESUME_HOLD", "1"),
    ])
    .await;
    h.launch().await;
    h.call("task.pause", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    h.until("the workflow is held", |events| {
        last_tasks(events).is_some_and(|tasks| tasks["items"][0]["status"] == "paused")
    })
    .await;
    h.call("task.resume", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    // Hold the continuation, still within the resume's cooldown: the
    // fold offers resume, the gate clears it, the repeat is refused.
    h.until("attempt 2 runs", |events| {
        last_tasks(events).is_some_and(|tasks| tasks["items"][0]["status"] == "running")
    })
    .await;
    h.call("task.pause", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    h.until(
        "the continuation is held without offering resume",
        |events| {
            last_tasks(events).is_some_and(|tasks| {
                tasks["items"][0]["status"] == "paused"
                    && tasks["items"][0].get("resumable") != Some(&json!(true))
            })
        },
    )
    .await;
    let repeat = h
        .call("task.resume", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap_err();
    assert!(repeat.contains("just resumed"), "{repeat}");
    assert_eq!(h.requests("workflow/resume").len(), 1);
}

#[tokio::test]
async fn pause_is_offered_only_where_a_resume_can_bring_the_run_back() {
    let h = Harness::new(&[("HOLD_WORKFLOW", "1"), ("MUSE_VERSION", "1.4.6")]).await;
    h.launch().await;
    h.until("the child arrives", |events| {
        events.iter().rev().any(|event| {
            event["event"]["type"] == "tool_call"
                && event["event"]["tool_call_id"] == "muse-workflow-item-1"
                && event["event"]["detail"]["output"]["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("agent 1: running"))
        })
    })
    .await;
    assert!(
        last_tasks(&h.events().await).is_some_and(|tasks| tasks["items"][0]["pausable"] == true),
        "a running run on 1.4.6 offers pause"
    );
    h.call("task.pause", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    h.until("the workflow is held", |events| {
        last_tasks(events).is_some_and(|tasks| tasks["items"][0]["status"] == "paused")
    })
    .await;
    assert!(
        last_tasks(&h.events().await)
            .is_some_and(|tasks| tasks["items"][0].get("pausable") != Some(&json!(true))),
        "a held run offers no pause"
    );

    // No resume on the host: a pause there has no way back.
    let h = Harness::new(&[("HOLD_WORKFLOW", "1")]).await;
    h.launch().await;
    h.until("the child arrives", |events| {
        events.iter().rev().any(|event| {
            event["event"]["type"] == "tool_call"
                && event["event"]["tool_call_id"] == "muse-workflow-item-1"
                && event["event"]["detail"]["output"]["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("agent 1: running"))
        })
    })
    .await;
    assert!(
        last_tasks(&h.events().await)
            .is_some_and(|tasks| tasks["items"][0].get("pausable") != Some(&json!(true))),
        "a running run on 1.3.0 offers no pause"
    );
}

#[tokio::test]
async fn a_run_the_host_ended_without_a_report_is_marked_stalled() {
    let h = Harness::new(&[
        ("HOLD_WORKFLOW", "1"),
        ("MUSE_VERSION", "1.4.6"),
        ("STALL_WORKFLOW", "1"),
    ])
    .await;
    h.launch().await;
    h.until("the child arrives", |events| {
        events.iter().rev().any(|event| {
            event["event"]["type"] == "tool_call"
                && event["event"]["tool_call_id"] == "muse-workflow-item-1"
                && event["event"]["detail"]["output"]["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("agent 1: running"))
        })
    })
    .await;
    // The run is over server-side: the retry is refused as ended. The
    // refusal marks the task before the call returns, so one direct
    // read asserts it, with no wait.
    let refused = h
        .call("task.retry", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap_err();
    assert!(refused.contains("has ended"), "{refused}");
    let tasks = last_tasks(&h.events().await).unwrap();
    assert_eq!(tasks["items"][0]["status"], "stalled");
    assert_eq!(
        tasks["items"][0]["error"],
        "Muse Code ended this workflow without reporting it. It will not run on."
    );
    assert!(
        tasks["items"][0].get("retryable") != Some(&json!(true))
            && tasks["items"][0].get("resumable") != Some(&json!(true))
            && tasks["items"][0].get("pausable") != Some(&json!(true)),
        "a stalled run offers nothing"
    );
    assert!(tasks["liveBackground"].as_array().unwrap().is_empty());
    // And it stays out of the way: no longer live, nothing more sent.
    let retried = h
        .call("task.retry", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    assert_eq!(retried["accepted"], false);
    let paused = h
        .call("task.pause", json!({"sessionId":h.session,"taskId":RUN}))
        .await
        .unwrap();
    assert_eq!(paused["accepted"], false);
    assert_eq!(h.requests("workflow/childControl").len(), 1);
    assert!(h.requests("workflow/pause").is_empty());
}

#[tokio::test]
async fn closing_cancels_a_running_workflow() {
    let h = Harness::new(&[("HOLD_WORKFLOW", "1")]).await;
    let turn = h.launch().await;
    h.call("session.close", json!({"sessionId":h.session}))
        .await
        .unwrap();
    assert_eq!(h.requests("workflow/cancel").len(), 1);
    let events = h
        .until("its row ends", |events| {
            events
                .iter()
                .rev()
                .find(|event| {
                    event["event"]["type"] == "tool_call"
                        && event["event"]["tool_call_id"] == "muse-workflow-item-1"
                })
                .is_some_and(|row| row["event"]["status"] != "in_progress")
        })
        .await;
    assert!(completed(&events, &turn).is_some());
}

#[tokio::test]
async fn a_subagent_is_a_task_until_its_result_is_ready() {
    let h = Harness::new(&[("SUBAGENT", "1")]).await;
    let turn = h
        .call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"Spawn one subagent to reply PONG"}),
        )
        .await
        .unwrap()["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    let events = h
        .until(
            "the subagent's result is ready and the turn ends",
            |events| {
                completed(events, &turn).is_some()
                    && last_tasks(events)
                        .is_some_and(|tasks| tasks["items"][0]["status"] == "completed")
            },
        )
        .await;
    assert!(
        of_type(&events, "tasks_changed")
            .iter()
            .any(|event| { event["event"]["tasks"]["liveBackground"][0]["id"] == "subagent-1" })
    );
    let task = last_tasks(&events).unwrap()["items"][0].clone();
    assert_eq!(task["id"], "subagent-1");
    assert_eq!(task["kind"], "subagent");
    assert_eq!(task["summary"], "PONG");
    assert_eq!(
        task["description"],
        "responder: Reply with the single word PONG."
    );
    // Its row ends with its result, though Muse keeps the item open.
    let row = events
        .iter()
        .rev()
        .find(|event| {
            event["event"]["type"] == "tool_call"
                && event["event"]["tool_call_id"] == "muse-subagent-item-1"
        })
        .unwrap();
    assert_eq!(row["turnId"], turn);
    assert_eq!(row["event"]["status"], "completed");
    assert_eq!(row["event"]["detail"]["output"]["text"], "PONG");
    // Nothing is left running for the turn to hold open.
    assert_eq!(
        h.call("session.snapshot", json!({"sessionId":h.session}))
            .await
            .unwrap()["runtime"],
        "ready"
    );
}

#[tokio::test]
async fn stop_stops_a_running_subagent() {
    let h = Harness::new(&[("SUBAGENT", "1"), ("HOLD_SUBAGENT", "1")]).await;
    h.call(
        "turn.start",
        json!({"sessionId":h.session,"prompt":"Spawn one subagent to reply PONG"}),
    )
    .await
    .unwrap();
    h.until("the subagent runs", |events| {
        last_tasks(events).is_some_and(|tasks| tasks["liveBackground"][0]["id"] == "subagent-1")
    })
    .await;
    let stopped = h
        .call(
            "task.stop",
            json!({"sessionId":h.session,"taskId":"subagent-1"}),
        )
        .await
        .unwrap();
    assert_eq!(stopped["accepted"], true);
    let sent = h.requests("subagent/stop");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["subagentId"], "subagent-1");
    let events = h
        .until("the subagent is stopped", |events| {
            last_tasks(events).is_some_and(|tasks| tasks["items"][0]["status"] == "cancelled")
        })
        .await;
    assert_eq!(
        last_tasks(&events).unwrap()["items"][0]["error"],
        "Child task cancelled: subagent attempt stopped: Stopped from Synchord"
    );
    // Ended: it takes no message, and none is sent.
    assert!(
        !last_tasks(&events).unwrap()["items"][0]["acceptsMessages"]
            .as_bool()
            .unwrap_or_default()
    );
    let refused = h
        .call(
            "task.message",
            json!({"sessionId":h.session,"taskId":"subagent-1","prompt":"Are you there?"}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("has ended"), "{refused}");
    assert!(h.requests("subagent/sendMessage").is_empty());
    assert!(h.requests("subagent/followupTask").is_empty());
}

#[tokio::test]
async fn a_running_subagent_takes_a_message() {
    let h = Harness::new(&[("SUBAGENT", "1"), ("HOLD_SUBAGENT", "1")]).await;
    h.call(
        "turn.start",
        json!({"sessionId":h.session,"prompt":"Spawn one subagent to reply PONG"}),
    )
    .await
    .unwrap();
    h.until("the subagent runs", |events| {
        last_tasks(events).is_some_and(|tasks| {
            tasks["liveBackground"][0]["id"] == "subagent-1"
                && tasks["items"][0]["acceptsMessages"] == true
        })
    })
    .await;
    let messaged = h
        .call(
            "task.message",
            json!({"sessionId":h.session,"taskId":"subagent-1","prompt":"Also say PLUM."}),
        )
        .await
        .unwrap();
    assert_eq!(messaged["accepted"], true);
    let sent = h.requests("subagent/sendMessage");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["subagentId"], "subagent-1");
    assert_eq!(sent[0]["params"]["body"], "Also say PLUM.");
    assert!(h.requests("subagent/followupTask").is_empty());
    // Empty words are refused without a send.
    let refused = h
        .call(
            "task.message",
            json!({"sessionId":h.session,"taskId":"subagent-1","prompt":"  "}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("needs words"), "{refused}");
    assert_eq!(h.requests("subagent/sendMessage").len(), 1);
    // So is a task of another conversation.
    let unknown = h
        .call(
            "task.message",
            json!({"sessionId":h.session,"taskId":"subagent-9","prompt":"hi"}),
        )
        .await
        .unwrap_err();
    assert!(unknown.contains("does not belong"), "{unknown}");
}

#[tokio::test]
async fn a_finished_subagent_takes_a_follow_up() {
    let h = Harness::new(&[("SUBAGENT", "1")]).await;
    h.call(
        "turn.start",
        json!({"sessionId":h.session,"prompt":"Spawn one subagent to reply PONG"}),
    )
    .await
    .unwrap();
    h.until("the subagent's result is ready", |events| {
        last_tasks(events).is_some_and(|tasks| tasks["items"][0]["status"] == "completed")
    })
    .await;
    assert_eq!(
        last_tasks(&h.events().await).unwrap()["items"][0]["acceptsMessages"],
        true
    );
    let messaged = h
        .call(
            "task.message",
            json!({"sessionId":h.session,"taskId":"subagent-1","prompt":"Now reply FIG."}),
        )
        .await
        .unwrap();
    assert_eq!(messaged["accepted"], true);
    let sent = h.requests("subagent/followupTask");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["subagentId"], "subagent-1");
    assert_eq!(sent[0]["params"]["body"], "Now reply FIG.");
    assert!(h.requests("subagent/sendMessage").is_empty());
}
