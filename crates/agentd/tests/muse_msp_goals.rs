//! Muse Code session goals through production dispatch. With a goal active,
//! Muse begins each next step itself; those turns reach the conversation
//! labelled with the goal, the goal and its progress are journaled, a message
//! sent during a step joins it, stopping a step pauses the goal, and `/goal`
//! is a session action, never a prompt. An owned stand-in built from Muse Code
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
        std::fs::write(&stand_in, include_str!("fixtures/muse-goal.py")).unwrap();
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
        let goal = created["snapshot"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|command| command["name"] == "goal")
            .cloned()
            .expect("/goal is offered");
        assert_eq!(goal["action"]["type"], "manage_goal");
        h.session = created["snapshot"]["sessionId"].clone();
        h
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(20), self.rpc.call(method, params))
            .await
            .unwrap()
            .map_err(|error| error.to_string())
    }

    async fn goal(&self, action: Value) -> Result<Value, String> {
        self.call(
            "session.setGoal",
            json!({"sessionId":self.session,"action":action}),
        )
        .await
    }

    async fn snapshot(&self) -> Value {
        self.call("session.snapshot", json!({"sessionId":self.session}))
            .await
            .unwrap()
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
}

fn of_type<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|event| event["event"]["type"] == kind)
        .collect()
}

fn completed(events: &[Value], turn: &str) -> Option<String> {
    events
        .iter()
        .find(|event| event["event"]["type"] == "turn_completed" && event["turnId"] == turn)
        .map(|event| event["event"]["status"].as_str().unwrap().to_owned())
}

fn last_goal(events: &[Value]) -> Option<Value> {
    of_type(events, "goal_changed")
        .last()
        .map(|event| event["event"].get("goal").cloned().unwrap_or(Value::Null))
}

#[tokio::test]
async fn muse_steps_toward_a_goal_arrive_as_turns_labelled_with_it() {
    let h = Harness::new(&[]).await;
    h.goal(json!({"type":"set","objective":"  Ship the release notes "}))
        .await
        .unwrap();
    let set = h.requests("goal/set");
    assert_eq!(set.len(), 1);
    assert_eq!(set[0]["params"]["objective"], "Ship the release notes");
    assert_eq!(set[0]["params"]["sessionId"], "muse-goal-session");

    let events = h
        .until("the goal is reported complete", |events| {
            last_goal(events).is_some_and(|goal| goal["status"] == "complete")
                && completed(events, "goal-step-2").is_some()
        })
        .await;
    let started = of_type(&events, "turn_started");
    assert_eq!(started.len(), 2, "{started:#?}");
    for (event, id) in started.iter().zip(["goal-step-1", "goal-step-2"]) {
        // Muse's own turn id.
        assert_eq!(event["turnId"], id);
        assert_eq!(event["event"]["prompt"], "");
        assert_eq!(
            event["event"]["origin"],
            json!({"type":"goal","objective":"Ship the release notes"})
        );
        assert_eq!(completed(&events, id).as_deref(), Some("completed"));
    }
    assert!(
        events.iter().any(|event| event["turnId"] == "goal-step-1"
            && event["event"]["type"] == "agent_message_chunk"),
        "the step's reply belongs to its turn"
    );
    // The progress Muse reported between the steps.
    assert!(
        of_type(&events, "goal_changed").iter().any(|event| {
            let goal = &event["event"]["goal"];
            goal["percentComplete"] == 50
                && goal["currentWork"] == "Step 1"
                && goal["nextWork"] == "The rest"
        }),
        "{events:#?}"
    );
    // Muse began both; Synchord started none.
    assert!(h.requests("turn/start").is_empty());

    let snapshot = h.snapshot().await;
    assert_eq!(snapshot["goal"]["status"], "complete");
    assert_eq!(snapshot["goal"]["percentComplete"], 100);
    assert_eq!(snapshot["runtime"], "ready");

    // A finished goal is replaced by a new one without clearing it first.
    h.goal(json!({"type":"set","objective":"Second goal"}))
        .await
        .unwrap();
    assert!(h.requests("goal/clear").is_empty());
    assert_eq!(h.requests("goal/set").len(), 2);
}

#[tokio::test]
async fn a_message_during_a_step_joins_it_and_stopping_pauses_the_goal() {
    let h = Harness::new(&[("HOLD_GOAL_TURN", "1")]).await;
    h.goal(json!({"type":"set","objective":"Refactor the parser"}))
        .await
        .unwrap();
    h.until("Muse begins the first step", |events| {
        !of_type(events, "turn_started").is_empty()
    })
    .await;

    // Sent as a new turn while the step runs: it joins that step.
    let joined = h
        .call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"Also keep the old API"}),
        )
        .await
        .unwrap();
    assert_eq!(joined["turnId"], "goal-step-1");
    let steer = h.requests("turn/steer");
    assert_eq!(steer.len(), 1);
    assert_eq!(steer[0]["params"]["expectedTurnId"], "goal-step-1");
    assert_eq!(
        steer[0]["params"]["input"],
        json!([{"type":"text","text":"Also keep the old API"}])
    );
    assert!(h.requests("turn/start").is_empty());
    let events = h.events().await;
    let steered = of_type(&events, "turn_steered");
    assert_eq!(steered.len(), 1);
    assert_eq!(steered[0]["turnId"], "goal-step-1");
    assert_eq!(steered[0]["event"]["prompt"], "Also keep the old API");

    // A command Synchord answers itself is a turn of its own and waits.
    let refused = h
        .call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"/compact"}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("working toward its goal"), "{refused}");
    assert!(h.requests("session/compact").is_empty());

    // Stop: the step ends, and Muse pauses the goal rather than going on.
    h.call(
        "turn.cancel",
        json!({"sessionId":h.session,"turnId":"goal-step-1"}),
    )
    .await
    .unwrap();
    let events = h
        .until("the step is cancelled and the goal paused", |events| {
            completed(events, "goal-step-1").is_some()
                && last_goal(events).is_some_and(|goal| goal["status"] == "paused")
        })
        .await;
    assert_eq!(
        completed(&events, "goal-step-1").as_deref(),
        Some("cancelled")
    );
    // No next step: the paused fold the wait above saw is the host's last
    // word on this step (a cancelled step begins none), so the journal is
    // already complete -- no settling time is owed.
    assert_eq!(
        of_type(&h.events().await, "turn_started").len(),
        1,
        "no next step"
    );
    assert_eq!(h.snapshot().await["runtime"], "ready");

    // Resume continues it with a step of its own.
    h.goal(json!({"type":"resume"})).await.unwrap();
    let events = h
        .until("Muse begins the next step", |events| {
            of_type(events, "turn_started")
                .iter()
                .any(|event| event["turnId"] == "goal-step-2")
        })
        .await;
    assert_eq!(
        last_goal(&events).unwrap()["status"],
        "active",
        "{events:#?}"
    );
    assert_eq!(h.requests("goal/resume").len(), 1);
}

#[tokio::test]
async fn pictures_steer_the_existing_goal_step_as_native_parts() {
    let h = Harness::new(&[("HOLD_GOAL_TURN", "1")]).await;
    h.goal(json!({"type":"set","objective":"Inspect the diagram"}))
        .await
        .unwrap();
    h.until("Muse begins", |e| !of_type(e, "turn_started").is_empty())
        .await;
    let result = h.call("turn.steer", json!({
        "sessionId":h.session,"turnId":"goal-step-1","prompt":"Use this diagram",
        "attachments":[{"type":"image","name":"one.png","media_type":"image/png","data_base64":"iVBORw0KGgo="}]
    })).await.unwrap();
    assert_eq!(result["accepted"], true);
    let requests = h.requests("turn/steer");
    assert_eq!(requests[0]["params"]["input"][1]["type"], "image");
    let events = h.events().await;
    let steered = of_type(&events, "turn_steered");
    assert_eq!(
        steered[0]["event"]["attachments"][0]["image"]["type"],
        "stored"
    );
    assert!(
        !serde_json::to_string(&steered)
            .unwrap()
            .contains("iVBORw0KGgo=")
    );
}

#[tokio::test]
async fn a_step_muse_began_unread_is_joined_by_the_next_message() {
    let h = Harness::new(&[("UNSEEN_STEP", "1"), ("HOLD_GOAL_TURN", "1")]).await;
    h.goal(json!({"type":"set","objective":"Tidy the tests"}))
        .await
        .unwrap();
    // Muse has begun a step this session has not read: it looks idle.
    assert_eq!(h.snapshot().await["runtime"], "ready");
    let joined = h
        .call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"Start with the flaky one"}),
        )
        .await
        .unwrap();
    assert_eq!(joined["turnId"], "goal-step-1");
    let start = h.requests("turn/start");
    assert_eq!(start.len(), 1);
    assert_eq!(start[0]["params"]["ifBusy"], "steer");
    // The late `turn/started` does not begin it twice: wait for the
    // step's start and the steer that joined it to both be journaled.
    let events = h
        .until(
            "the late step start and its steer are journaled",
            |events| {
                of_type(events, "turn_started").len() == 1
                    && of_type(events, "turn_steered").len() == 1
            },
        )
        .await;
    let started = of_type(&events, "turn_started");
    assert_eq!(started.len(), 1, "{started:#?}");
    assert_eq!(started[0]["turnId"], "goal-step-1");
    assert_eq!(
        started[0]["event"]["origin"],
        json!({"type":"goal","objective":"Tidy the tests"})
    );
    let steered = of_type(&events, "turn_steered");
    assert_eq!(steered.len(), 1);
    assert_eq!(steered[0]["event"]["prompt"], "Start with the flaky one");
    assert!(
        steered[0]["seq"].as_u64() > started[0]["seq"].as_u64(),
        "the step begins before the message joins it"
    );
}

#[tokio::test]
async fn goal_actions_refuse_what_muse_refuses_and_clearing_twice_is_fine() {
    let h = Harness::new(&[("HOLD_GOAL_TURN", "1")]).await;
    let empty = h
        .goal(json!({"type":"set","objective":"   "}))
        .await
        .unwrap_err();
    assert!(empty.contains("/goal <objective>"), "{empty}");
    assert!(h.requests("goal/set").is_empty());
    let none = h.goal(json!({"type":"pause"})).await.unwrap_err();
    assert!(none.contains("no goal"), "{none}");
    // Nothing to clear is what clearing asks for.
    let cleared = h.goal(json!({"type":"clear"})).await.unwrap();
    assert!(cleared.get("goal").is_none());

    h.goal(json!({"type":"set","objective":"First"}))
        .await
        .unwrap();
    h.until("the goal is journaled", |events| {
        last_goal(events).is_some_and(|goal| goal["objective"] == "First")
    })
    .await;
    // Muse would replace it; a goal in progress is not replaced silently.
    let replaced = h
        .goal(json!({"type":"set","objective":"Second"}))
        .await
        .unwrap_err();
    assert!(replaced.contains("/goal clear"), "{replaced}");
    assert_eq!(h.requests("goal/set").len(), 1);

    h.goal(json!({"type":"pause"})).await.unwrap();
    h.until("the goal is paused", |events| {
        last_goal(events).is_some_and(|goal| goal["status"] == "paused")
    })
    .await;
    h.goal(json!({"type":"clear"})).await.unwrap();
    h.until("the cleared goal is journaled", |events| {
        last_goal(events).is_some_and(|goal| goal.is_null())
    })
    .await;
    assert!(h.snapshot().await.get("goal").is_none());

    // `/goal` is a session action on every route, never a prompt.
    for method in ["turn.start", "turn.enqueue"] {
        let refused = h
            .call(
                method,
                json!({"sessionId":h.session,"prompt":"/goal Write the docs"}),
            )
            .await
            .unwrap_err();
        assert!(refused.contains("not a prompt"), "{method}: {refused}");
    }
}

#[tokio::test]
async fn reopening_takes_the_goal_muse_kept_and_resume_continues_it() {
    let h = Harness::new(&[("HOLD_GOAL_TURN", "1")]).await;
    h.goal(json!({"type":"set","objective":"Port the renderer"}))
        .await
        .unwrap();
    h.until("the first step", |events| {
        !of_type(events, "turn_started").is_empty()
    })
    .await;
    h.call("session.close", json!({"sessionId":h.session}))
        .await
        .unwrap();

    // Meanwhile Muse's record moved on -- another client, say.
    std::fs::write(
        h.root.path().join("muse-goal.json"),
        json!({"objective":"Port the renderer","percentComplete":40,"status":"active",
               "currentWork":"Shaders"})
        .to_string(),
    )
    .unwrap();
    h.call("session.open", json!({"sessionId":h.session}))
        .await
        .unwrap();
    let resume = h.requests("session/resume");
    assert_eq!(resume.len(), 1);
    assert_eq!(resume[0]["params"]["history"], "snapshot");
    let events = h
        .until("the kept goal is journaled", |events| {
            last_goal(events).is_some_and(|goal| goal["percentComplete"] == 40)
        })
        .await;
    assert_eq!(last_goal(&events).unwrap()["currentWork"], "Shaders");
    let snapshot = h.snapshot().await;
    assert_eq!(snapshot["goal"]["status"], "active");
    assert_eq!(snapshot["runtime"], "ready", "no step runs after a reopen");

    // An active goal with no step running: Continue resumes it.
    h.goal(json!({"type":"resume"})).await.unwrap();
    let events = h
        .until("Muse begins a step", |events| {
            of_type(events, "turn_started")
                .iter()
                .any(|event| event["turnId"] == "goal-step-2")
        })
        .await;
    let step = of_type(&events, "turn_started")
        .into_iter()
        .find(|event| event["turnId"] == "goal-step-2")
        .unwrap();
    assert_eq!(
        step["event"]["origin"],
        json!({"type":"goal","objective":"Port the renderer"})
    );
}

#[tokio::test]
async fn a_goal_is_edited_in_place_and_without_one_there_is_nothing_to_edit() {
    let h = Harness::new(&[("HOLD_GOAL_TURN", "1")]).await;
    let none = h
        .goal(json!({"type":"edit","objective":"Anything"}))
        .await
        .unwrap_err();
    assert!(none.contains("no goal"), "{none}");
    let empty = h
        .goal(json!({"type":"edit","objective":"  "}))
        .await
        .unwrap_err();
    assert!(empty.contains("/goal edit <objective>"), "{empty}");

    h.goal(json!({"type":"set","objective":"First"}))
        .await
        .unwrap();
    h.goal(json!({"type":"pause"})).await.unwrap();
    h.goal(json!({"type":"edit","objective":"First, with tests"}))
        .await
        .unwrap();
    let events = h
        .until("the edited goal is journaled", |events| {
            last_goal(events).is_some_and(|goal| goal["objective"] == "First, with tests")
        })
        .await;
    // Still paused: editing changes what it is, not whether it runs.
    assert_eq!(last_goal(&events).unwrap()["status"], "paused");
    let edits = h.requests("goal/edit");
    assert_eq!(edits.len(), 2, "the refused one reached Muse too");
    assert_eq!(edits[1]["params"]["objective"], "First, with tests");
}

#[tokio::test]
async fn what_muse_says_before_a_turn_opens_the_next_one() {
    let h = Harness::new(&[("NOTICES", "1")]).await;
    // Changed skills are said at once, for the whole conversation.
    h.until("the skills change is journaled", |events| {
        !of_type(events, "skills_changed").is_empty()
    })
    .await;
    let started = h
        .call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"Hello"}),
        )
        .await
        .unwrap();
    let turn = started["turnId"].as_str().unwrap().to_owned();
    let events = h
        .until("the turn completes", |events| {
            completed(events, &turn).is_some()
        })
        .await;
    let notices: Vec<(&Value, &Value)> = of_type(&events, "notice")
        .into_iter()
        .map(|event| {
            assert_eq!(event["turnId"], turn);
            (&event["event"]["level"], &event["event"]["text"])
        })
        .collect();
    assert_eq!(
        notices,
        [
            (
                &json!("warning"),
                &json!(
                    "Muse Code's sign-in now goes to openrouter, which cannot serve fixture; choose another model."
                )
            ),
            (
                &json!("warning"),
                &json!(
                    "Some of Muse Code's updates did not arrive here; reopen the conversation to see everything it recorded."
                )
            ),
        ]
    );
}
