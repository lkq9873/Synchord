//! Codex thread goals through production dispatch. With a goal active,
//! Codex begins each next step itself; those turns reach the conversation
//! labelled with the goal, the goal's state is journaled, a message sent
//! during a step joins it, and `/goal` is a session action, never a prompt.
//! An owned stand-in built from the installed 0.155.1's measured behavior;
//! mutation provenance checked against installed 0.162.1's schema and native
//! auth-free requests. No model.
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
        let stand_in = root.path().join("codex");
        std::fs::write(&stand_in, include_str!("fixtures/codex-goal.py")).unwrap();
        std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CODEX_PATH", &stand_in);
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
                json!({"agent":"codex","workspacePath":h.root.path(),"transport":"native"}),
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

#[tokio::test]
async fn returning_from_plan_to_default_allows_native_goal_steps_without_an_extra_user_turn() {
    let h = Harness::new(&[]).await;
    h.call(
        "session.setConfigOption",
        json!({"sessionId":h.session,"configId":"mode","value":"plan"}),
    )
    .await
    .unwrap();
    let warmup = h
        .call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"Plan the release"}),
        )
        .await
        .unwrap()["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    h.until("the planning turn ends", |events| {
        completed(events, &warmup).is_some()
    })
    .await;
    h.call(
        "session.setConfigOption",
        json!({"sessionId":h.session,"configId":"mode","value":"default"}),
    )
    .await
    .unwrap();
    assert!(
        h.requests("thread/settings/update")
            .iter()
            .any(|q| q["params"]["collaborationMode"]["mode"] == "default"),
        "Codex confirms Default before the UI reports that the change succeeded"
    );
    h.goal(json!({"type":"set","objective":"Ship the release"}))
        .await
        .unwrap();
    let events = h
        .until("Codex completes both goal steps", |events| {
            completed(events, "goal-step-2").is_some()
        })
        .await;
    assert_eq!(of_type(&events, "turn_started").len(), 3);
    assert_eq!(h.snapshot().await["goal"]["status"], "complete");
    assert_eq!(h.requests("turn/start").len(), 1, "only the planning turn");
}

#[tokio::test]
async fn a_default_goal_reasserts_the_mode_even_when_native_history_retained_plan() {
    let h = Harness::new(&[("INITIAL_MODE", "plan")]).await;
    h.goal(json!({"type":"set","objective":"Continue in Default"}))
        .await
        .unwrap();
    h.until(
        "the native goal completes after restoring Default",
        |events| completed(events, "goal-step-2").is_some(),
    )
    .await;
    assert_eq!(h.snapshot().await["goal"]["status"], "complete");
    assert!(h.requests("turn/start").is_empty());
}

#[tokio::test]
async fn codex_steps_toward_a_goal_arrive_as_turns_labelled_with_it() {
    let h = Harness::new(&[]).await;
    let set = h
        .goal(json!({"type":"set","objective":"  Ship the release notes "}))
        .await
        .unwrap();
    assert_eq!(set["goal"]["objective"], "Ship the release notes");
    assert_eq!(set["goal"]["status"], "active");

    let events = h
        .until("the goal is reported complete", |events| {
            of_type(events, "goal_changed")
                .iter()
                .any(|event| event["event"]["goal"]["status"] == "complete")
                && completed(events, "goal-step-2").is_some()
        })
        .await;
    let started = of_type(&events, "turn_started");
    assert_eq!(started.len(), 2, "{started:#?}");
    for (event, id) in started.iter().zip(["goal-step-1", "goal-step-2"]) {
        // Codex's own turn id, so a fork can find the step.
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
    // Codex began both; Synchord started none.
    assert!(h.requests("turn/start").is_empty());

    let snapshot = h.snapshot().await;
    assert_eq!(snapshot["goal"]["status"], "complete");
    assert_eq!(snapshot["goal"]["tokensUsed"], 4);
    assert_eq!(snapshot["runtime"], "ready");

    // Fork from a step Codex began: its own id locates it natively.
    h.call(
        "session.fork",
        json!({"sessionId":h.session,"turnId":"goal-step-1"}),
    )
    .await
    .unwrap();
    let fork = h.requests("thread/fork");
    assert_eq!(fork.len(), 1);
    assert_eq!(fork[0]["params"]["lastTurnId"], "goal-step-1");

    // A new goal over a finished one starts with its own usage.
    h.goal(json!({"type":"set","objective":"Second goal"}))
        .await
        .unwrap();
    let clears = h.requests("thread/goal/clear");
    assert_eq!(clears.len(), 1, "the finished goal is cleared first");
    assert_eq!(clears[0]["params"]["origin"], "automatic");
    assert!(
        h.requests("thread/goal/set")
            .iter()
            .all(|q| q["params"]["origin"] == "user")
    );
}

#[tokio::test]
async fn a_message_during_a_step_joins_it_and_stopping_leaves_the_goal_waiting() {
    let h = Harness::new(&[("HOLD_GOAL_TURN", "1")]).await;
    h.goal(json!({"type":"set","objective":"Refactor the parser"}))
        .await
        .unwrap();
    h.until("Codex begins the first step", |events| {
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
    assert!(h.requests("turn/start").is_empty());
    let events = h.events().await;
    let steered = of_type(&events, "turn_steered");
    assert_eq!(steered.len(), 1);
    assert_eq!(steered[0]["turnId"], "goal-step-1");
    assert_eq!(steered[0]["event"]["prompt"], "Also keep the old API");

    // A command is a turn of its own and waits.
    let refused = h
        .call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"/status"}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("working toward its goal"), "{refused}");

    // Stop: the step ends; the goal stays active and Codex does not go on.
    h.call(
        "turn.cancel",
        json!({"sessionId":h.session,"turnId":"goal-step-1"}),
    )
    .await
    .unwrap();
    let events = h
        .until("the step is cancelled", |events| {
            completed(events, "goal-step-1").is_some()
        })
        .await;
    assert_eq!(
        completed(&events, "goal-step-1").as_deref(),
        Some("cancelled")
    );
    sleep(Duration::from_millis(300)).await;
    let events = h.events().await;
    assert_eq!(of_type(&events, "turn_started").len(), 1, "no next step");
    assert_eq!(h.snapshot().await["goal"]["status"], "active");

    // Resume continues it.
    h.goal(json!({"type":"resume"})).await.unwrap();
    h.until("Codex begins the next step", |events| {
        of_type(events, "turn_started")
            .iter()
            .any(|event| event["turnId"] == "goal-step-2")
    })
    .await;
    let set = h.requests("thread/goal/set");
    assert_eq!(set.last().unwrap()["params"]["status"], "active");
    assert!(set.iter().all(|q| q["params"]["origin"] == "user"));
}

#[tokio::test]
async fn goal_actions_refuse_what_codex_would_do_silently() {
    let h = Harness::new(&[("HOLD_GOAL_TURN", "1")]).await;
    let empty = h
        .goal(json!({"type":"set","objective":"   "}))
        .await
        .unwrap_err();
    assert!(empty.contains("/goal <objective>"), "{empty}");
    let long = h
        .goal(json!({"type":"set","objective":"x".repeat(4001)}))
        .await
        .unwrap_err();
    assert!(long.contains("4000"), "{long}");
    let none = h.goal(json!({"type":"pause"})).await.unwrap_err();
    assert!(none.contains("no goal"), "{none}");
    assert!(h.requests("thread/goal/set").is_empty());

    h.goal(json!({"type":"set","objective":"First"}))
        .await
        .unwrap();
    // A goal in progress is not replaced by a new objective.
    let replaced = h
        .goal(json!({"type":"set","objective":"Second"}))
        .await
        .unwrap_err();
    assert!(replaced.contains("/goal clear"), "{replaced}");
    let paused = h.goal(json!({"type":"pause"})).await.unwrap();
    assert_eq!(paused["goal"]["status"], "paused");
    let cleared = h.goal(json!({"type":"clear"})).await.unwrap();
    assert!(cleared.get("goal").is_none());
    assert_eq!(
        h.requests("thread/goal/clear")[0]["params"]["origin"],
        "user"
    );
    assert!(
        h.requests("thread/goal/set")
            .iter()
            .all(|q| q["params"]["origin"] == "user")
    );
    h.until("the cleared goal is journaled", |events| {
        of_type(events, "goal_changed")
            .last()
            .is_some_and(|event| event["event"].get("goal").is_none())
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
async fn a_goal_is_edited_as_codexs_terminal_edits_one() {
    let h = Harness::new(&[("HOLD_GOAL_TURN", "1")]).await;
    let none = h
        .goal(json!({"type":"edit","objective":"Anything"}))
        .await
        .unwrap_err();
    assert!(none.contains("no goal"), "{none}");
    h.goal(json!({"type":"set","objective":"First"}))
        .await
        .unwrap();
    h.goal(json!({"type":"pause"})).await.unwrap();
    let edited = h
        .goal(json!({"type":"edit","objective":"First, with tests"}))
        .await
        .unwrap();
    // The new objective, and still paused: an edit changes what it is.
    assert_eq!(edited["goal"]["objective"], "First, with tests");
    assert_eq!(edited["goal"]["status"], "paused");
    let sets = h.requests("thread/goal/set");
    assert_eq!(
        sets.last().unwrap()["params"],
        json!({"threadId": sets[0]["params"]["threadId"], "objective": "First, with tests", "status": "paused", "origin": "user"})
    );
}

#[tokio::test]
async fn opening_a_thread_whose_goal_is_active_shows_the_step_codex_begins() {
    let h = Harness::new(&[("ACTIVE_GOAL", "1"), ("HOLD_GOAL_TURN", "1")]).await;
    let events = h
        .until("Codex begins the carried goal's next step", |events| {
            !of_type(events, "turn_started").is_empty()
        })
        .await;
    let started = of_type(&events, "turn_started");
    assert_eq!(started.len(), 1);
    assert_eq!(started[0]["turnId"], "goal-step-1");
    assert_eq!(
        started[0]["event"]["origin"],
        json!({"type":"goal","objective":"Carried goal"})
    );
    let snapshot = h.snapshot().await;
    assert_eq!(snapshot["goal"]["objective"], "Carried goal");
    assert_eq!(snapshot["goal"]["status"], "active");
    assert_eq!(snapshot["runtime"], "running");
    // The goal bar's Pause reaches Codex while its step runs.
    let paused = h.goal(json!({"type":"pause"})).await.unwrap();
    assert_eq!(paused["goal"]["status"], "paused");
}

/// Claude Code's own `/goal` runs in the turn that sends it; it keeps no goal
/// the goal strip could drive. (Grok Build's is driven since C9.)
// Every Agent keeps a goal now (Claude Code's since its /goal was read from
// the transcript); what one cannot do with it is still refused over the wire,
// in its own words, before anything reaches the Agent.
#[tokio::test]
async fn a_goal_action_the_agent_cannot_carry_out_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = root.path().join("claude");
    std::fs::write(&stand_in, include_str!("fixtures/session-fork.py")).unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_CLAUDE_PATH", &stand_in)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, mut inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    let created = timeout(
        Duration::from_secs(20),
        rpc.call(
            "session.create",
            json!({"agent":"claude","workspacePath":root.path(),"transport":"native"}),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    let refused = timeout(
        Duration::from_secs(20),
        rpc.call(
            "session.setGoal",
            json!({"sessionId":created["snapshot"]["sessionId"],"action":{"type":"pause"}}),
        ),
    )
    .await
    .unwrap()
    .unwrap_err()
    .to_string();
    assert!(refused.contains("cannot be paused"), "{refused}");
}
