//! Grok Build's goal and scheduled prompts (C9) against a local fixture that
//! answers as Grok 1.0.41 did. No credentials, model or live Grok are used.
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
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("grok-fixture");
        std::fs::write(&fixture, include_str!("fixtures/grok-controls.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_GROK_PATH", &fixture)
            .env("SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS", "20000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        Self {
            root,
            child,
            client,
            inbox,
        }
    }

    async fn create(&self) -> Value {
        rpc(
            &self.client,
            "session.create",
            json!({"workspacePath": self.root.path(), "agent": "grok"}),
        )
        .await
    }

    async fn start_turn(&self, session: &Value, prompt: &str) -> Value {
        rpc(
            &self.client,
            "turn.start",
            json!({"sessionId": session, "prompt": prompt}),
        )
        .await
    }

    async fn set_goal(&self, session: &Value, action: Value) -> Result<Value, String> {
        try_rpc(
            &self.client,
            "session.setGoal",
            json!({"sessionId": session, "action": action}),
        )
        .await
    }

    async fn snapshot(&self, session: &Value) -> Value {
        rpc(
            &self.client,
            "session.snapshot",
            json!({"sessionId": session}),
        )
        .await
    }

    async fn events(&mut self, session: &Value) -> Vec<Value> {
        // Read from the journal; the pushed copies only need draining.
        while let Some(inbound) = self.inbox.try_recv() {
            if let RpcInbound::Request(request) = inbound {
                panic!("unexpected callback: {request:?}");
            }
        }
        rpc(
            &self.client,
            "session.events",
            json!({"sessionId": session, "afterSeq": 0}),
        )
        .await["events"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// The conversation's snapshot once `ready` holds for it.
    async fn until(&mut self, session: &Value, ready: impl Fn(&Value) -> bool) -> Value {
        timeout(Duration::from_secs(10), async {
            loop {
                while self.inbox.try_recv().is_some() {}
                let snapshot = self.snapshot(session).await;
                if ready(&snapshot) {
                    return snapshot;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the conversation reaches the state")
    }

    /// The conversation's events once `turns` turns have ended.
    async fn after_turns(&mut self, session: &Value, turns: usize) -> Vec<Value> {
        timeout(Duration::from_secs(10), async {
            loop {
                let events = self.events(session).await;
                if of_type(&events, "turn_completed").len() >= turns {
                    return events;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the turns end")
    }

    fn jsonl(&self, name: &str) -> Vec<Value> {
        let path = self.root.path().join(name);
        if !path.exists() {
            return Vec::new();
        }
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn prompts(&self) -> Vec<String> {
        self.jsonl("grok-prompts.jsonl")
            .into_iter()
            .filter_map(|row| row["text"].as_str().map(str::to_owned))
            .collect()
    }

    async fn stop(mut self) {
        let _ = timeout(
            Duration::from_secs(3),
            rpc(&self.client, "agentd.shutdown", json!({})),
        )
        .await;
        let _ = timeout(Duration::from_secs(3), self.child.wait()).await;
    }

    /// Restarts agentd on the same state and home, as a service restart
    /// leaves them, and reopens the conversation.
    async fn restart(&mut self, session: &Value) {
        let _ = timeout(
            Duration::from_secs(3),
            rpc(&self.client, "agentd.shutdown", json!({})),
        )
        .await;
        let _ = timeout(Duration::from_secs(3), self.child.wait()).await;
        let fixture = self.root.path().join("grok-fixture");
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.root.path())
            .env("SYNCHORD_STATE_DIR", self.root.path().join("state"))
            .env("SYNCHORD_GROK_PATH", &fixture)
            .env("SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS", "20000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        self.child = child;
        self.client = client;
        self.inbox = inbox;
        rpc(&self.client, "session.open", json!({"sessionId": session})).await;
    }
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    try_rpc(client, method, params)
        .await
        .unwrap_or_else(|error| panic!("{method} failed: {error}"))
}

async fn try_rpc(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(25), client.call(method, params))
        .await
        .map_err(|_| format!("{method} client wait timed out"))?
        .map_err(|error| error.to_string())
}

fn of_type<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|event| event["event"]["type"] == kind)
        .collect()
}

fn command<'a>(snapshot: &'a Value, name: &str) -> &'a Value {
    snapshot["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == name)
        .unwrap_or_else(|| panic!("no /{name}"))
}

/// The goal strip drives Grok's own `/goal` prompts, each a turn of its own,
/// and shows the goal Grok reports: setting it with Grok's budget flag,
/// pausing it at work by stopping its turn, resuming it to the end, clearing.
#[tokio::test]
async fn the_goal_strip_drives_grok_goal_prompts() {
    let mut h = Harness::new().await;
    let created = h.create().await;
    let session = created["snapshot"]["sessionId"].clone();
    assert_eq!(
        command(&created["snapshot"], "goal")["action"]["type"],
        "manage_goal"
    );
    assert_eq!(
        command(&created["snapshot"], "loop")["action"]["type"],
        "prompt"
    );

    h.set_goal(
        &session,
        json!({"type": "set", "objective": "hold the build --budget 500"}),
    )
    .await
    .unwrap();
    let snapshot = h
        .until(&session, |snapshot| {
            snapshot["goal"]["status"] == "active" && snapshot["turns"][0]["status"] == "running"
        })
        .await;
    let goal = &snapshot["goal"];
    assert_eq!(goal["objective"], "hold the build");
    assert_eq!(goal["tokenBudget"], 500);
    // One goal at a time, and nothing else while it works.
    let refused = h
        .set_goal(&session, json!({"type": "set", "objective": "another"}))
        .await
        .unwrap_err();
    assert!(refused.contains("already has a goal"), "{refused}");
    let refused = h
        .set_goal(&session, json!({"type": "resume"}))
        .await
        .unwrap_err();
    assert!(refused.contains("Wait for the current turn"), "{refused}");

    // Pausing a goal at work stops its turn, which is how Grok pauses it.
    h.set_goal(&session, json!({"type": "pause"}))
        .await
        .unwrap();
    let snapshot = h
        .until(&session, |snapshot| snapshot["goal"]["status"] == "paused")
        .await;
    assert_eq!(snapshot["goal"]["currentWork"], "Paused by the user.");
    // Counters that grew meanwhile come with the change of state.
    assert_eq!(snapshot["goal"]["tokensUsed"], 5);
    let events = h.after_turns(&session, 1).await;
    assert_eq!(
        of_type(&events, "turn_completed")[0]["event"]["status"],
        "cancelled"
    );

    h.set_goal(&session, json!({"type": "resume"}))
        .await
        .unwrap();
    let snapshot = h
        .until(&session, |snapshot| {
            snapshot["goal"]["status"] == "complete"
        })
        .await;
    assert_eq!(snapshot["goal"]["tokensUsed"], 17);
    h.after_turns(&session, 2).await;

    h.set_goal(&session, json!({"type": "clear"}))
        .await
        .unwrap();
    h.until(&session, |snapshot| snapshot["goal"].is_null())
        .await;
    let events = h.after_turns(&session, 3).await;
    let started: Vec<String> = of_type(&events, "turn_started")
        .into_iter()
        .filter_map(|event| event["event"]["prompt"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(
        started,
        [
            "/goal hold the build --budget 500",
            "/goal resume",
            "/goal clear"
        ]
    );
    assert_eq!(h.prompts(), started);
    // What Grok answered to each is the turn's reply.
    let replies: String = of_type(&events, "agent_message_chunk")
        .iter()
        .map(|event| event["event"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        replies,
        "Working toward the goal.Goal complete.Goal cleared."
    );
    // `status` names no goal; the strip shows it.
    let refused = h
        .set_goal(&session, json!({"type": "set", "objective": "status"}))
        .await
        .unwrap_err();
    assert!(refused.contains("show above the composer"), "{refused}");
    h.stop().await;
}

/// Grok reports a goal's counters as often as they grow. A change of state
/// is journaled at once; counters alone at most every few seconds, and what
/// is left when the turn ends.
#[tokio::test]
async fn goal_counters_reach_the_journal_sparingly_and_whole_by_the_turns_end() {
    let mut h = Harness::new().await;
    let created = h.create().await;
    let session = created["snapshot"]["sessionId"].clone();
    h.set_goal(&session, json!({"type": "set", "objective": "count up"}))
        .await
        .unwrap();
    let events = h.after_turns(&session, 1).await;
    let goals: Vec<&Value> = of_type(&events, "goal_changed")
        .into_iter()
        .map(|event| &event["event"]["goal"])
        .collect();
    assert_eq!(goals.len(), 2, "{goals:#?}");
    assert_eq!(goals[0]["tokensUsed"], 0);
    assert_eq!(goals[1]["tokensUsed"], 15);
    assert_eq!(goals[1]["status"], "active");
    // The last reading is written before the turn is seen to end.
    let position = |wanted: &Value| events.iter().position(|event| event == wanted);
    let last = of_type(&events, "goal_changed")[1];
    let ended = of_type(&events, "turn_completed")[0];
    assert!(position(last) < position(ended));
    h.stop().await;
}

/// A prompt Grok runs on a schedule is background work of the conversation:
/// listed with Grok's words for when it runs, ended with Stop, and listed
/// again when the conversation is reopened and Grok restores it.
#[tokio::test]
async fn scheduled_prompts_are_background_work_that_stops_and_survives_reopening() {
    let mut h = Harness::new().await;
    let created = h.create().await;
    let session = created["snapshot"]["sessionId"].clone();
    h.start_turn(&session, "/loop 60s TICK").await;
    h.after_turns(&session, 1).await;
    let snapshot = h.snapshot(&session).await;
    let tasks = &snapshot["tasks"];
    assert_eq!(tasks["observing"], true);
    let item = &tasks["items"][0];
    assert_eq!(item["id"], "loop:sched-1", "{tasks}");
    assert_eq!(item["kind"], "loop");
    assert_eq!(item["status"], "scheduled");
    assert_eq!(item["description"], "TICK");
    assert_eq!(item["summary"], "every 1 minute");
    assert_eq!(tasks["liveBackground"][0]["id"], "loop:sched-1");

    let stopped = rpc(
        &h.client,
        "task.stop",
        json!({"sessionId": session, "taskId": "loop:sched-1"}),
    )
    .await;
    assert_eq!(stopped["accepted"], true);
    assert_eq!(h.jsonl("grok-deletes.jsonl")[0]["taskId"], "sched-1");
    let snapshot = h.snapshot(&session).await;
    assert!(snapshot["tasks"]["items"].as_array().unwrap().is_empty());
    assert!(
        snapshot["tasks"]["liveBackground"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let again = try_rpc(
        &h.client,
        "task.stop",
        json!({"sessionId": session, "taskId": "loop:sched-1"}),
    )
    .await
    .unwrap_err();
    assert!(again.contains("not running"), "{again}");

    h.start_turn(&session, "/loop 5m NIGHTLY").await;
    h.after_turns(&session, 2).await;
    rpc(&h.client, "session.close", json!({"sessionId": session})).await;
    let reopened = rpc(&h.client, "session.open", json!({"sessionId": session})).await;
    let snapshot = h
        .until(&session, |snapshot| snapshot["tasks"]["observing"] == true)
        .await;
    let tasks = &snapshot["tasks"];
    assert_eq!(tasks["items"].as_array().unwrap().len(), 1, "{tasks}");
    assert_eq!(tasks["items"][0]["id"], "loop:sched-2");
    assert_eq!(tasks["items"][0]["summary"], "every 5 minutes");
    assert_eq!(tasks["liveBackground"][0]["id"], "loop:sched-2");
    // The history Grok replayed on the load is not part of the conversation.
    let events = h.events(&session).await;
    assert!(
        !events.iter().any(|event| event
            .to_string()
            .contains("REPLAYED_HISTORY_MUST_NOT_SURFACE")),
        "{reopened}"
    );
    h.stop().await;
}

impl Harness {
    async fn side(&self, session: &Value, side: &Value) -> Result<Value, String> {
        try_rpc(
            &self.client,
            "session.side.read",
            json!({"sessionId": session, "sideSessionId": side, "afterSeq": 0}),
        )
        .await
        .map(|read| read["side"].clone())
    }

    /// The side's events once `turns` of its turns have ended.
    async fn side_after_turns(
        &mut self,
        session: &Value,
        side: &Value,
        turns: usize,
    ) -> Vec<Value> {
        timeout(Duration::from_secs(10), async {
            loop {
                while self.inbox.try_recv().is_some() {}
                let events = self.side(session, side).await.unwrap()["events"]
                    .as_array()
                    .unwrap()
                    .clone();
                if of_type(&events, "turn_completed").len() >= turns {
                    return events;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the side's turns end")
    }
}

fn side_text(events: &[Value], turn: &Value) -> String {
    of_type(events, "agent_message_chunk")
        .iter()
        .filter(|event| &event["turnId"] == turn)
        .map(|event| event["event"]["text"].as_str().unwrap())
        .collect()
}

/// `/btw` opens a side conversation, as Codex's `/side` does: each question
/// is Grok's `_x.ai/btw`, answered apart from the conversation, and a
/// follow-up carries the exchanges before it, which Grok does not keep.
#[tokio::test]
async fn btw_is_a_side_conversation_that_carries_its_own_questions() {
    let mut h = Harness::new().await;
    let created = h.create().await;
    let session = created["snapshot"]["sessionId"].clone();
    let btw = command(&created["snapshot"], "btw");
    assert_eq!(btw["action"]["type"], "open_side_conversation");
    assert_eq!(btw["aliases"], json!(["side"]));

    let opened = rpc(
        &h.client,
        "session.side.open",
        json!({"sessionId": session, "prompt": "What is X?"}),
    )
    .await;
    let side = opened["side"]["snapshot"]["sessionId"].clone();
    assert_ne!(side, session);
    let first = opened["turnId"].clone();
    let events = h.side_after_turns(&session, &side, 1).await;
    assert_eq!(side_text(&events, &first), "Answer to: What is X?");
    assert_eq!(
        of_type(&events, "turn_started")[0]["event"]["prompt"],
        "What is X?"
    );

    let second = rpc(
        &h.client,
        "session.side.startTurn",
        json!({"sessionId": session, "sideSessionId": side, "prompt": "And its tests?"}),
    )
    .await["turnId"]
        .clone();
    let events = h.side_after_turns(&session, &side, 2).await;
    assert_eq!(side_text(&events, &second), "Answer to: And its tests?");
    let asked = h.jsonl("grok-btw.jsonl");
    assert_eq!(asked[0]["question"], "What is X?");
    assert_eq!(
        asked[1]["question"],
        "Earlier in this side conversation:\n\nQ: What is X?\nA: Answer to: What is X?\n\nNow: And its tests?"
    );

    // Stopped, it stops waiting; Grok's late answer is dropped.
    let slow = rpc(
        &h.client,
        "session.side.startTurn",
        json!({"sessionId": session, "sideSessionId": side, "prompt": "A slow one?"}),
    )
    .await["turnId"]
        .clone();
    let busy = try_rpc(
        &h.client,
        "session.side.startTurn",
        json!({"sessionId": session, "sideSessionId": side, "prompt": "Meanwhile?"}),
    )
    .await
    .unwrap_err();
    assert!(busy.contains("Wait for the answer"), "{busy}");
    let cancelled = rpc(
        &h.client,
        "session.side.cancelTurn",
        json!({"sessionId": session, "sideSessionId": side, "turnId": slow}),
    )
    .await;
    assert_eq!(cancelled["cancelled"], true);
    // The fixture answers a second later. Nothing is published when that
    // answer is dropped, so the wait is the answer's chance to land.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let events = h.side_after_turns(&session, &side, 3).await;
    assert_eq!(
        of_type(&events, "turn_completed")[2]["event"]["status"],
        "cancelled"
    );
    assert_eq!(side_text(&events, &slow), "");

    // A question Grok cannot answer fails, and the side goes on.
    let failed = rpc(
        &h.client,
        "session.side.startTurn",
        json!({"sessionId": session, "sideSessionId": side, "prompt": "Will this fail?"}),
    )
    .await["turnId"]
        .clone();
    let events = h.side_after_turns(&session, &side, 4).await;
    let ended = of_type(&events, "turn_completed")[3];
    assert_eq!(ended["turnId"], failed);
    assert_eq!(ended["event"]["status"], "failed");
    assert!(
        of_type(&events, "protocol_error")[0]["event"]["message"]
            .as_str()
            .unwrap()
            .contains("Model overloaded")
    );

    // Nothing of the side reaches the conversation.
    let parent = h.events(&session).await;
    assert!(of_type(&parent, "turn_started").is_empty(), "{parent:#?}");
    assert!(h.prompts().is_empty());

    let again = try_rpc(
        &h.client,
        "session.side.open",
        json!({"sessionId": session}),
    )
    .await
    .unwrap_err();
    assert!(again.contains("already has a side conversation"), "{again}");
    let current = rpc(
        &h.client,
        "session.side.current",
        json!({"sessionId": session}),
    )
    .await;
    assert_eq!(current["side"]["snapshot"]["sessionId"], side);
    let closed = rpc(
        &h.client,
        "session.side.close",
        json!({"sessionId": session, "sideSessionId": side}),
    )
    .await;
    assert_eq!(closed["closed"], true);
    let saved = h.side(&session, &side).await.unwrap();
    assert_eq!(saved["retention"]["type"], "saved");
    assert!(!saved["events"].as_array().unwrap().is_empty());
    let current = rpc(
        &h.client,
        "session.side.current",
        json!({"sessionId": session}),
    )
    .await;
    assert!(current.get("side").is_none(), "{current}");
    h.stop().await;
}

/// Grok's kept side shares Claude Code's record (`side_questions`): it is
/// found again after an agentd restart, and a follow-up still carries
/// the exchanges before it in its question text.
#[tokio::test]
async fn btw_is_kept_with_its_conversation_across_a_restart() {
    let mut h = Harness::new().await;
    let created = h.create().await;
    let session = created["snapshot"]["sessionId"].clone();
    let opened = rpc(
        &h.client,
        "session.side.open",
        json!({"sessionId": session, "prompt": "What is X?"}),
    )
    .await;
    let side = opened["side"]["snapshot"]["sessionId"].clone();
    let first = opened["turnId"].clone();
    let events = h.side_after_turns(&session, &side, 1).await;
    assert_eq!(side_text(&events, &first), "Answer to: What is X?");

    h.restart(&session).await;
    let current = rpc(
        &h.client,
        "session.side.current",
        json!({"sessionId": session}),
    )
    .await;
    assert_eq!(current["side"]["snapshot"]["sessionId"], side);
    let second = rpc(
        &h.client,
        "session.side.startTurn",
        json!({"sessionId": session, "sideSessionId": side, "prompt": "And its tests?"}),
    )
    .await["turnId"]
        .clone();
    let events = h.side_after_turns(&session, &side, 2).await;
    assert_eq!(side_text(&events, &second), "Answer to: And its tests?");
    let asked = h.jsonl("grok-btw.jsonl");
    assert_eq!(
        asked.last().unwrap()["question"],
        "Earlier in this side conversation:\n\nQ: What is X?\nA: Answer to: What is X?\n\nNow: And its tests?"
    );
    h.stop().await;
}

async fn rewind_files(
    h: &Harness,
    session: &Value,
    turn: &Value,
    dry_run: bool,
) -> Result<Value, String> {
    try_rpc(
        &h.client,
        "session.rewindFiles",
        json!({"sessionId": session, "turnId": turn, "dryRun": dry_run}),
    )
    .await
}

/// A message while Grok Build works reaches the turn that is running
/// (`_x.ai/interject`) and is recorded as a steer of it. One that arrives
/// after the turn's last safe point is answered in a turn Grok begins for it
/// once the turn ends, which says why; a rewind still lines up past it.
#[tokio::test]
async fn messages_reach_grok_build_while_it_works() {
    let mut h = Harness::new().await;
    let created = h.create().await;
    assert_eq!(created["snapshot"]["acceptsTurnSteering"], true);
    let session = created["snapshot"]["sessionId"].clone();
    let working = |events: &[Value], count: usize| {
        events
            .iter()
            .filter(|event| event["event"]["type"] == "agent_message_chunk")
            .filter(|event| event["event"]["text"] == "Working.")
            .count()
            >= count
    };
    let mut turns = Vec::new();
    for (index, (prompt, words)) in [
        ("wait for a word", "also check the tests"),
        ("wait for a word, late", "and the docs"),
    ]
    .into_iter()
    .enumerate()
    {
        let turn = h.start_turn(&session, prompt).await["turnId"].clone();
        timeout(Duration::from_secs(10), async {
            while !working(&h.events(&session).await, index + 1) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("Grok Build works on the turn");
        let refused = try_rpc(&h.client, "turn.steer", json!({
            "sessionId":session,"turnId":turn,"prompt":"inspect this",
            "attachments":[{"type":"image","name":"one.png","media_type":"image/png","data_base64":"iVBORw0KGgo="}]
        })).await.unwrap_err();
        assert!(
            refused.contains("does not accept pictures while steering"),
            "{refused}"
        );
        let steered = try_rpc(
            &h.client,
            "turn.steer",
            json!({"sessionId": session, "turnId": turn, "prompt": words}),
        )
        .await
        .unwrap();
        assert_eq!(steered, json!({"accepted": true}));
        turns.push(turn);
        h.after_turns(&session, index + 1).await;
    }
    let events = h.after_turns(&session, 3).await;
    let interjected = h.jsonl("grok-interjections.jsonl");
    assert_eq!(interjected.len(), 2);
    assert_eq!(interjected[0]["sessionId"], "grok-controls-session");
    assert_eq!(interjected[0]["text"], "also check the tests");
    assert!(
        interjected[0]["interjectionId"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
    );
    // Each message is a steer of the turn it was sent into, once.
    let steers = of_type(&events, "turn_steered");
    assert_eq!(steers.len(), 2);
    assert_eq!(
        (&steers[0]["turnId"], &steers[0]["event"]["prompt"]),
        (&turns[0], &json!("also check the tests"))
    );
    assert_eq!(steers[1]["turnId"], turns[1]);
    let text_of = |turn: &Value| -> String {
        events
            .iter()
            .filter(|event| {
                event["turnId"] == *turn && event["event"]["type"] == "agent_message_chunk"
            })
            .filter_map(|event| event["event"]["text"].as_str())
            .collect()
    };
    assert_eq!(text_of(&turns[0]), "Working.Heard: also check the tests");
    // The late one: answered in a turn Grok began, which says why.
    let started = of_type(&events, "turn_started");
    let late = &started[2];
    assert_eq!(late["event"]["origin"], json!({"type": "agent"}));
    let late_turn = late["turnId"].clone();
    assert_eq!(text_of(&late_turn), "Late: and the docs");
    let notices: Vec<&Value> = of_type(&events, "notice")
        .into_iter()
        .filter(|event| event["turnId"] == late_turn)
        .collect();
    assert_eq!(notices.len(), 1);
    assert!(
        notices[0]["event"]["text"]
            .as_str()
            .unwrap()
            .contains("as its turn ended"),
        "{notices:?}"
    );
    // Grok's echo is not recorded again.
    assert!(
        events
            .iter()
            .all(|event| event["event"]["name"] != "_x.ai/session/interjection")
    );
    // Rewinding before the second message passes the turn Grok began.
    rewind_conversation(&h, &session, &turns[1]).await.unwrap();
    let last = h
        .jsonl("grok-rewinds.jsonl")
        .into_iter()
        .rfind(|row| row["method"] == "_x.ai/rewind/execute")
        .unwrap();
    assert_eq!(last["params"]["targetPromptIndex"], 1);
    h.stop().await;
}

async fn rewind_conversation(h: &Harness, session: &Value, turn: &Value) -> Result<Value, String> {
    try_rpc(
        &h.client,
        "session.rewindConversation",
        json!({"sessionId": session, "turnId": turn}),
    )
    .await
}

/// `/imagine` reaches Grok Build in the words its own interface sends, and
/// the image its `image_gen` made is the turn's row: the picture as Synchord
/// keeps it, what was asked for, and where Grok saved it. A rewind past it
/// still lines up with Grok's prompts.
#[tokio::test]
async fn imagine_is_sent_as_grok_sends_it_and_the_image_shows() {
    let mut h = Harness::new().await;
    let created = h.create().await;
    let session = created["snapshot"]["sessionId"].clone();
    assert_eq!(
        command(&created["snapshot"], "imagine")["action"]["type"],
        "prompt"
    );
    assert_eq!(
        command(&created["snapshot"], "imagine-video")["inputHint"],
        "<description>"
    );
    let refused = try_rpc(
        &h.client,
        "turn.start",
        json!({"sessionId": session, "prompt": "/imagine"}),
    )
    .await
    .unwrap_err();
    assert!(
        refused.contains("Usage: /imagine <description>"),
        "{refused}"
    );
    let first = h.start_turn(&session, "say hello").await["turnId"].clone();
    h.after_turns(&session, 1).await;
    let turn = h.start_turn(&session, "/imagine a red square").await["turnId"].clone();
    let events = h.after_turns(&session, 2).await;
    let sent = h.prompts();
    let sent = sent.last().unwrap();
    assert!(
        sent.starts_with("Call the image_gen tool immediately")
            && sent.ends_with("\n\nPrompt: a red square"),
        "{sent}"
    );
    assert_eq!(
        of_type(&events, "turn_started")[1]["event"]["prompt"],
        "/imagine a red square"
    );
    let rows: Vec<&Value> = of_type(&events, "tool_call")
        .into_iter()
        .filter(|event| event["turnId"] == turn)
        .collect();
    let detail = &rows.last().unwrap()["event"]["detail"];
    assert_eq!(rows.last().unwrap()["event"]["status"], "completed");
    assert_eq!(
        (&detail["type"], &detail["media"], &detail["prompt"]),
        (
            &json!("generated_media"),
            &json!("image"),
            &json!("a red square")
        )
    );
    assert!(
        detail["path"].as_str().unwrap().ends_with("images/1.jpg"),
        "{detail}"
    );
    // While it ran, the row said what was asked for.
    assert_eq!(rows[1]["event"]["detail"]["prompt"], "a red square");
    let image = &detail["images"][0];
    assert_eq!(image["type"], "stored", "{detail}");
    let read = try_rpc(
        &h.client,
        "session.readToolImage",
        json!({"sessionId": session, "imageId": image["imageId"]}),
    )
    .await
    .unwrap();
    assert_eq!(read["mimeType"], "image/png");
    // Grok's second prompt is the image's, in its words.
    rewind_conversation(&h, &session, &turn).await.unwrap();
    let executed: Vec<Value> = h
        .jsonl("grok-rewinds.jsonl")
        .into_iter()
        .filter(|row| row["method"] == "_x.ai/rewind/execute")
        .map(|row| row["params"]["targetPromptIndex"].clone())
        .collect();
    assert_eq!(executed, [json!(1)]);
    rewind_conversation(&h, &session, &first).await.unwrap();
    h.stop().await;
}

/// Rewinding a Grok Build conversation in place: the message is matched to
/// Grok's rewind points by its words, from the newest back, passing over
/// messages that made none (a `/goal` prompt), and Grok cuts its conversation
/// there (`conversation_only`); the record keeps the turns and marks them
/// rewound, and the message comes back.
#[tokio::test]
async fn a_grok_conversation_rewinds_in_place_to_the_message_chosen() {
    let mut h = Harness::new().await;
    let created = h.create().await;
    assert_eq!(created["snapshot"]["rewindsConversation"], true);
    let session = created["snapshot"]["sessionId"].clone();
    let mut turns = Vec::new();
    for (index, prompt) in [
        "say hello",
        "/goal count up",
        "say more",
        "say hello",
        "say goodbye",
    ]
    .into_iter()
    .enumerate()
    {
        if let Some(objective) = prompt.strip_prefix("/goal ") {
            h.set_goal(&session, json!({"type": "set", "objective": objective}))
                .await
                .unwrap();
            let events = h.after_turns(&session, index + 1).await;
            turns.push(of_type(&events, "turn_started")[index]["turnId"].clone());
        } else {
            turns.push(h.start_turn(&session, prompt).await["turnId"].clone());
            h.after_turns(&session, index + 1).await;
        }
    }
    let client = h.client.clone();
    let rewind = |turn: &Value| {
        try_rpc(
            &client,
            "session.rewindConversation",
            json!({"sessionId": session, "turnId": turn}),
        )
    };
    // A `/goal` prompt is no prompt of Grok's conversation.
    let refused = rewind(&turns[1]).await.unwrap_err();
    assert!(refused.contains("made no prompt"), "{refused}");
    // The second "say hello": the third prompt Grok holds, not the first.
    let answer = rewind(&turns[3]).await.unwrap();
    assert_eq!(answer, json!({"prefill": "say hello"}));
    let executed: Vec<Value> = h
        .jsonl("grok-rewinds.jsonl")
        .into_iter()
        .filter(|row| row["method"] == "_x.ai/rewind/execute")
        .map(|row| row["params"].clone())
        .collect();
    assert_eq!(executed.len(), 1);
    assert_eq!(
        (
            &executed[0]["targetPromptIndex"],
            &executed[0]["mode"],
            &executed[0]["force"]
        ),
        (&json!(2), &json!("conversation_only"), &json!(true))
    );
    let events = h.after_turns(&session, 5).await;
    let rewound = of_type(&events, "conversation_rewound");
    assert_eq!(rewound.len(), 1);
    assert_eq!(rewound[0]["event"]["to_before"], turns[3]);
    // A message the rewind took out is refused.
    let gone = rewind(&turns[4]).await.unwrap_err();
    assert!(gone.contains("earlier rewind"), "{gone}");
    // What is left still lines up: the first message is Grok's first prompt.
    rewind(&turns[0]).await.unwrap();
    let last = h
        .jsonl("grok-rewinds.jsonl")
        .into_iter()
        .rfind(|row| row["method"] == "_x.ai/rewind/execute")
        .unwrap();
    assert_eq!(last["params"]["targetPromptIndex"], 0);
    h.stop().await;
}

/// `/rewind` restores a Grok Build conversation's files from Grok's rewind
/// points, the message's found by when its turn began. What would go back is
/// read first, files changed since Grok wrote them are named, and the restore
/// is a turn of its own; the conversation itself is left alone.
#[tokio::test]
async fn rewind_restores_files_from_grok_rewind_points() {
    let mut h = Harness::new().await;
    let created = h.create().await;
    let session = created["snapshot"]["sessionId"].clone();
    assert_eq!(
        command(&created["snapshot"], "rewind")["action"]["type"],
        "rewind_files"
    );
    let workspace = h.root.path().to_owned();
    let mut turns = Vec::new();
    for (index, prompt) in [
        "write notes.txt FIRST",
        "/goal count up",
        "write notes.txt SECOND",
        "write other.txt NEW",
        "what changed?",
    ]
    .into_iter()
    .enumerate()
    {
        if let Some(objective) = prompt.strip_prefix("/goal ") {
            h.set_goal(&session, json!({"type": "set", "objective": objective}))
                .await
                .unwrap();
            let events = h.after_turns(&session, index + 1).await;
            turns.push(of_type(&events, "turn_started")[index]["turnId"].clone());
        } else {
            turns.push(h.start_turn(&session, prompt).await["turnId"].clone());
            h.after_turns(&session, index + 1).await;
        }
    }
    assert_eq!(
        std::fs::read_to_string(workspace.join("notes.txt")).unwrap(),
        "SECOND"
    );

    // Before the third message: what it and the fourth wrote goes back.
    let preview = rewind_files(&h, &session, &turns[2], true).await.unwrap();
    assert_eq!(preview["canRewind"], true);
    assert_eq!(preview["filesChanged"], json!(["notes.txt", "other.txt"]));
    assert!(preview.get("changedOutside").is_none(), "{preview}");
    // Nothing was written after the last message, nor by the goal's.
    let none = rewind_files(&h, &session, &turns[4], true).await.unwrap();
    assert_eq!(none["canRewind"], true);
    assert_eq!(none["filesChanged"], json!([]));
    // A file changed since Grok wrote it is named before it is overwritten.
    std::fs::write(workspace.join("notes.txt"), "MINE").unwrap();
    let preview = rewind_files(&h, &session, &turns[2], true).await.unwrap();
    assert_eq!(preview["changedOutside"], json!(["notes.txt"]));
    assert_eq!(preview["filesChanged"], json!(["other.txt", "notes.txt"]));

    let restored = rewind_files(&h, &session, &turns[2], false).await.unwrap();
    assert_eq!(restored["filesChanged"], json!(["notes.txt", "other.txt"]));
    assert_eq!(
        std::fs::read_to_string(workspace.join("notes.txt")).unwrap(),
        "FIRST"
    );
    assert!(!workspace.join("other.txt").exists());
    let events = h.after_turns(&session, 6).await;
    let started = of_type(&events, "turn_started");
    assert_eq!(started[5]["event"]["prompt"], "/rewind");
    let record = of_type(&events, "command_output")
        .into_iter()
        .find(|event| event["turnId"] == started[5]["turnId"])
        .unwrap();
    assert_eq!(
        record["event"]["text"],
        "Restored 2 files to how they were before the message of turn 3:\n- `notes.txt`\n- `other.txt`"
    );
    let ended = of_type(&events, "turn_completed")[5];
    assert_eq!(ended["event"]["status"], "completed");
    assert_eq!(ended["event"]["stop_reason"], "client_command");
    // Synchord's own turn: Grok was sent no `/rewind`, and every message stays.
    assert!(!h.prompts().iter().any(|prompt| prompt.contains("rewind")));
    let executed: Vec<Value> = h
        .jsonl("grok-rewinds.jsonl")
        .into_iter()
        .filter(|row| row["method"] == "_x.ai/rewind/execute")
        .map(|row| row["params"].clone())
        .collect();
    assert!(executed.iter().all(|params| params["mode"] == "files_only"));
    assert_eq!(executed.last().unwrap()["force"], true);
    // The points it restored from are spent: nothing is left to restore.
    let spent = rewind_files(&h, &session, &turns[2], true).await.unwrap();
    assert_eq!(spent["filesChanged"], json!([]));
    let snapshot = h.snapshot(&session).await;
    assert_eq!(snapshot["turns"].as_array().unwrap().len(), 6);
    h.stop().await;
}

/// 2.0.6 keeps no files to go back to. A message that wrote one says so: not
/// that nothing changed, and nothing is recorded as restored.
#[tokio::test]
async fn a_grok_that_leaves_files_is_not_said_to_restore_them() {
    let mut h = Harness::new().await;
    std::fs::write(h.root.path().join("leaves-files"), "").unwrap();
    let created = h.create().await;
    let session = created["snapshot"]["sessionId"].clone();
    let turn = h.start_turn(&session, "write notes.txt FIRST").await["turnId"].clone();
    h.after_turns(&session, 1).await;
    let notes = h.root.path().join("notes.txt");
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "FIRST");

    let preview = rewind_files(&h, &session, &turn, true).await.unwrap();
    assert_eq!(preview["canRewind"], false, "{preview}");
    let said = preview["error"].as_str().unwrap();
    assert!(said.contains("leaves the files as they are"), "{said}");
    let refused = rewind_files(&h, &session, &turn, false)
        .await
        .expect_err("nothing is restored");
    assert!(
        refused.contains("leaves the files as they are"),
        "{refused}"
    );

    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "FIRST");
    let turns = h.snapshot(&session).await["turns"].clone();
    assert_eq!(turns.as_array().unwrap().len(), 1, "{turns}");
    assert!(
        h.jsonl("grok-rewinds.jsonl")
            .iter()
            .filter(|row| row["method"] == "_x.ai/rewind/execute")
            .all(|row| row["params"]["force"] == false),
        "it was only ever asked for a preview"
    );
    h.stop().await;
}

/// Grok's to-do list, sent as ACP's `plan`, is the turn's plan: a dropped
/// item shows as cancelled, and the list Grok tidies once the turn has ended
/// stays the turn's.
#[tokio::test]
async fn grok_to_do_lists_are_the_turns_plan() {
    let mut h = Harness::new().await;
    let created = h.create().await;
    let session = created["snapshot"]["sessionId"].clone();
    let turn = h.start_turn(&session, "plan the work").await["turnId"].clone();
    h.after_turns(&session, 1).await;
    let events = timeout(Duration::from_secs(10), async {
        loop {
            let events = h.events(&session).await;
            if of_type(&events, "plan_updated").len() >= 2 {
                return events;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("both plans arrive");
    let plans = of_type(&events, "plan_updated");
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
    assert_eq!(
        statuses(plans[0]),
        ["completed", "in_progress", "cancelled"]
    );
    assert_eq!(statuses(plans[1]), ["completed", "completed", "cancelled"]);
    assert!(
        of_type(&events, "unknown")
            .iter()
            .all(|event| event["event"]["name"] != "plan")
    );
    h.stop().await;
}

/// `/deep-research` runs as Grok 1.0.46 runs it: the turn that launches it
/// ends at once, the run is a workflow task through to its end, what its
/// agent says in a session of its own stays out of the conversation, and
/// Grok's report is a turn it begins, naming the run. A running one's Stop
/// sends Grok's own `/workflow stop`, as a turn of the person's.
#[tokio::test]
async fn deep_research_is_a_task_and_its_report_a_turn_grok_begins() {
    let mut h = Harness::new().await;
    let created = h.create().await;
    let session = created["snapshot"]["sessionId"].clone();
    let launched = h
        .start_turn(&session, "/deep-research what is two plus two")
        .await["turnId"]
        .clone();
    let events = h.after_turns(&session, 2).await;
    let words = |turn: &Value| -> String {
        events
            .iter()
            .filter(|event| {
                event["turnId"] == *turn && event["event"]["type"] == "agent_message_chunk"
            })
            .map(|event| event["event"]["text"].as_str().unwrap())
            .collect()
    };
    assert_eq!(
        words(&launched),
        "Deep research 'deep-research' started in the background."
    );
    assert!(
        !events
            .iter()
            .any(|event| event.to_string().contains("CHILD_WORDS"))
    );
    // No `subagent_spawned` preceded that session, so it is not a child view.
    let children = rpc(
        &h.client,
        "session.subagents.list",
        json!({"sessionId": session}),
    )
    .await;
    assert_eq!(children["subagents"].as_array().unwrap().len(), 0);
    assert!(!children.to_string().contains("CHILD_WORDS"));
    let report = of_type(&events, "turn_started")
        .into_iter()
        .find(|event| event["turnId"] != launched)
        .expect("Grok's report");
    assert_eq!(
        report["event"]["origin"],
        json!({"type": "background_task", "summary": "deep-research: what is two plus two"})
    );
    assert_eq!(words(&report["turnId"]), "Report: the answer is 4.");
    let tasks = &h.snapshot(&session).await["tasks"];
    let run = &tasks["items"][0];
    assert_eq!(run["id"], "wf_1", "{tasks}");
    assert_eq!(run["kind"], "workflow");
    assert_eq!(run["workflowName"], "deep-research");
    assert_eq!(run["description"], "what is two plus two");
    assert_eq!(run["status"], "completed");
    assert_eq!(run["originTurnId"], launched);
    assert_eq!(
        run["summary"],
        "Research · 2 of 4 phases done · 2 agents · 12 tokens"
    );
    assert!(tasks["liveBackground"].as_array().unwrap().is_empty());

    // One still running: live, and stopped as Grok's terminal stops it.
    h.start_turn(&session, "/deep-research slow question").await;
    h.after_turns(&session, 3).await;
    let tasks = &h.snapshot(&session).await["tasks"];
    assert_eq!(tasks["liveBackground"][0]["id"], "wf_2", "{tasks}");
    let stopped = rpc(
        &h.client,
        "task.stop",
        json!({"sessionId": session, "taskId": "wf_2"}),
    )
    .await;
    assert_eq!(stopped["accepted"], true);
    let events = h.after_turns(&session, 4).await;
    assert_eq!(h.prompts().last().unwrap(), "/workflow stop wf_2");
    let stop_turn = of_type(&events, "turn_started").last().unwrap()["event"].clone();
    assert_eq!(stop_turn["prompt"], "/workflow stop wf_2");
    assert!(stop_turn.get("origin").is_none(), "{stop_turn}");
    let tasks = &h.snapshot(&session).await["tasks"];
    assert_eq!(tasks["items"][1]["status"], "cancelled", "{tasks}");
    assert!(tasks["liveBackground"].as_array().unwrap().is_empty());
    h.stop().await;
}

/// `/memory` opens the instruction files Grok Build reads and its memory as
/// it lists it: the person's and the project's `AGENTS.md` before they
/// exist, its notes with whose they are, the switch for this conversation,
/// and a file written only where Grok reads one.
#[tokio::test]
async fn memory_lists_grok_instruction_files_and_its_notes() {
    let h = Harness::new().await;
    let created = h.create().await;
    let session = created["snapshot"]["sessionId"].clone();
    let snapshot = h.snapshot(&session).await;
    assert_eq!(
        command(&snapshot, "memory")["action"]["type"],
        "manage_memory_files"
    );
    let listed = rpc(
        &h.client,
        "session.memoryFiles.read",
        json!({"sessionId": session}),
    )
    .await;
    let workspace = h.root.path().to_path_buf();
    let files: Vec<(&str, &str, bool)> = listed["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            (
                file["kind"].as_str().unwrap(),
                file["path"].as_str().unwrap(),
                file["exists"].as_bool().unwrap(),
            )
        })
        .collect();
    let user = workspace.join(".grok/AGENTS.md");
    let project = workspace.join("AGENTS.md");
    assert_eq!(
        files,
        [
            ("user", user.to_str().unwrap(), false),
            ("project", project.to_str().unwrap(), false)
        ]
    );
    assert_eq!(listed["autoMemory"]["enabled"], true);
    assert_eq!(listed["memories"][0]["name"], "MEMORY.md");
    assert_eq!(listed["memories"][0]["noteType"], "global");

    // Switched for this conversation, as Grok's own `/memory` switches it.
    let off = rpc(
        &h.client,
        "session.memoryFiles.setAutoMemory",
        json!({"sessionId": session, "enabled": false}),
    )
    .await;
    assert_eq!(off["autoMemory"]["enabled"], false);
    assert_eq!(off["autoMemory"]["toggleable"], true);
    assert!(
        h.jsonl("grok-memory.jsonl")
            .iter()
            .any(|call| call["method"] == "_x.ai/memory/toggle"
                && call["params"]["enabled"] == false)
    );

    // The project's instructions, written where Grok reads them.
    let opened = rpc(
        &h.client,
        "session.memoryFiles.readFile",
        json!({"sessionId": session, "path": project}),
    )
    .await;
    assert_eq!(opened["exists"], false);
    rpc(
        &h.client,
        "session.memoryFiles.writeFile",
        json!({"sessionId": session, "path": project, "content": "# Rules\n", "expectedVersion": opened["version"]}),
    )
    .await;
    assert_eq!(std::fs::read_to_string(&project).unwrap(), "# Rules\n");
    let elsewhere = try_rpc(
        &h.client,
        "session.memoryFiles.writeFile",
        json!({"sessionId": session, "path": workspace.join("notes.md"), "content": "x", "expectedVersion": "absent"}),
    )
    .await
    .unwrap_err();
    assert!(
        elsewhere.contains("not one the Agent listed"),
        "{elsewhere}"
    );
    h.stop().await;
}

/// `/remember` and a one-line `#` never reach Grok. The note shows up in
/// the memory list, and `deleteNote` removes that one file. A heading with
/// a body is still a model turn.
#[tokio::test]
async fn remember_saves_one_line_and_delete_note_removes_it() {
    let mut h = Harness::new().await;
    let created = h.create().await;
    let session = created["snapshot"]["sessionId"].clone();
    assert_eq!(
        command(&h.snapshot(&session).await, "remember")["action"]["type"],
        "prompt"
    );

    h.start_turn(&session, "/remember Keep the short form")
        .await;
    let events = h.after_turns(&session, 1).await;
    assert_eq!(
        of_type(&events, "turn_completed").last().unwrap()["event"]["stop_reason"],
        "client_command"
    );
    assert!(
        h.prompts()
            .iter()
            .all(|prompt| !prompt.contains("Keep the short form")),
        "{:?}",
        h.prompts()
    );
    let inbox = h
        .root
        .path()
        .join(".grok/memory-v2/global/observations/_inbox");
    let saved: Vec<_> = std::fs::read_dir(&inbox)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert!(
        std::fs::read_to_string(&saved[0])
            .unwrap()
            .contains("Keep the short form")
    );

    h.start_turn(&session, "# One hash note").await;
    h.after_turns(&session, 2).await;
    assert!(
        h.prompts()
            .iter()
            .all(|prompt| !prompt.contains("One hash note")),
        "{:?}",
        h.prompts()
    );

    let listed = rpc(
        &h.client,
        "session.memoryFiles.read",
        json!({"sessionId": session}),
    )
    .await;
    let memories = listed["memories"].as_array().unwrap();
    assert_eq!(memories.len(), 2, "{listed}");
    assert!(memories.iter().all(|note| note["noteType"] == "global"));
    let path = memories
        .iter()
        .find(|note| note["description"] == "Keep the short form")
        .unwrap()["path"]
        .clone();
    let deleted = rpc(
        &h.client,
        "session.memoryFiles.deleteNote",
        json!({"sessionId": session, "path": path}),
    )
    .await;
    assert!(
        deleted["memories"]
            .as_array()
            .unwrap()
            .iter()
            .all(|note| note["path"] != path),
        "{deleted}"
    );
    assert!(!saved[0].exists());
    assert!(h.jsonl("grok-memory.jsonl").iter().any(|call| {
        call["method"] == "_x.ai/memory/forget"
            && call["params"]["storePath"]
                .as_str()
                .unwrap()
                .starts_with("inbox/")
            && call["params"].get("expectedContentHash").is_some()
    }));

    h.start_turn(&session, "# title\n\nbody").await;
    h.after_turns(&session, 3).await;
    assert!(
        h.prompts()
            .iter()
            .any(|prompt| prompt.starts_with("# title")),
        "{:?}",
        h.prompts()
    );
    h.start_turn(&session, "/remember").await;
    let events = h.after_turns(&session, 4).await;
    assert_eq!(
        of_type(&events, "turn_completed").last().unwrap()["event"]["stop_reason"],
        "client_command"
    );
    assert_eq!(
        std::fs::read_dir(&inbox).unwrap().count(),
        1,
        "a bare /remember writes nothing"
    );
    h.stop().await;
}

/// `/privacy` reads and changes the account's coding data setting through
/// Grok, as its settings do, and takes nothing else of the account's.
#[tokio::test]
async fn privacy_reads_and_changes_the_accounts_coding_data_setting() {
    let h = Harness::new().await;
    let created = h.create().await;
    let session = created["snapshot"]["sessionId"].clone();
    let snapshot = h.snapshot(&session).await;
    assert_eq!(
        command(&snapshot, "privacy")["action"]["type"],
        "manage_privacy"
    );
    let read = rpc(
        &h.client,
        "session.privacy.read",
        json!({"sessionId": session}),
    )
    .await;
    assert_eq!(read, json!({"signedIn": true, "codingDataOptedIn": false}));
    let set = rpc(
        &h.client,
        "session.privacy.set",
        json!({"sessionId": session, "codingDataOptedIn": true}),
    )
    .await;
    assert_eq!(set, json!({"signedIn": true, "codingDataOptedIn": true}));
    assert_eq!(
        h.jsonl("grok-privacy.jsonl"),
        [json!({"codingDataRetentionOptOut": false})]
    );
    let again = rpc(
        &h.client,
        "session.privacy.read",
        json!({"sessionId": session}),
    )
    .await;
    assert_eq!(again["codingDataOptedIn"], true);
    // A prompt it is not.
    let refused = try_rpc(
        &h.client,
        "turn.start",
        json!({"sessionId": session, "prompt": "/privacy"}),
    )
    .await
    .unwrap_err();
    assert!(refused.contains("not a prompt"), "{refused}");
    h.stop().await;
}

fn config_option<'a>(options: &'a Value, id: &str) -> &'a Value {
    options
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == id)
        .unwrap_or_else(|| panic!("no option {id}"))
}

/// An agent profile is chosen only when the conversation starts, no extra
/// folder is offered (Grok takes none), a foreground command moves to the
/// background list, and a running subagent takes one note.
#[tokio::test]
async fn a_profile_folders_a_background_command_and_a_subagent_note() {
    let mut h = Harness::new().await;
    let agents = h.root.path().join(".grok/agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("probe.md"),
        "---\nname: probe\ndescription: Probe agent\n---\nPROBE\n",
    )
    .unwrap();
    let bundled = h.root.path().join(".grok/bundled/agents");
    std::fs::create_dir_all(&bundled).unwrap();
    std::fs::write(
        bundled.join("explore.md"),
        "---\nname: explore\ndescription: Look around\n---\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(h.root.path().join("grok-fixture"), agents.join("linked.md"))
        .unwrap();

    let listed = rpc(
        &h.client,
        "agent.startOptions",
        json!({"agent": "grok", "transport": "acp", "workspacePath": h.root.path()}),
    )
    .await;
    // Grok Build lists no route to choose, so the start page names none: the
    // same options, as `session.create` without one starts on its one route.
    let unnamed = rpc(
        &h.client,
        "agent.startOptions",
        json!({"agent": "grok", "workspacePath": h.root.path()}),
    )
    .await;
    assert_eq!(unnamed, listed);
    let profile = config_option(&listed["options"], "agent_profile");
    assert_eq!(profile["name"], "Agent");
    assert_eq!(
        profile["description"],
        "Choose the agent for a new conversation."
    );
    assert_eq!(profile["category"], "behavior");
    assert_eq!(profile["changeBehavior"], "new_session");
    assert_eq!(profile["currentValue"], "");
    let choice = |value: &str| {
        profile["choices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|choice| choice["value"] == value)
            .unwrap_or_else(|| panic!("no choice {value}"))
            .clone()
    };
    assert_eq!(choice("")["name"], "Default");
    assert_eq!(
        choice("")["description"],
        "Use Grok Build's configured agent."
    );
    assert_eq!(choice("probe")["description"], "Probe agent");
    assert_eq!(choice("explore")["name"], "explore");
    assert!(
        profile["choices"]
            .as_array()
            .unwrap()
            .iter()
            .all(|choice| choice["value"] != "linked")
    );
    let foreign = try_rpc(
        &h.client,
        "session.create",
        json!({
            "workspacePath": h.root.path(),
            "agent": "codex",
            "transport": "native",
            "startChoices": {"agentProfile": "probe"},
        }),
    )
    .await
    .unwrap_err();
    assert!(foreign.contains("only by Grok Build"), "{foreign}");
    let invalid = try_rpc(
        &h.client,
        "session.create",
        json!({
            "workspacePath": h.root.path(),
            "agent": "grok",
            "startChoices": {"agentProfile": "bad/name"},
        }),
    )
    .await
    .unwrap_err();
    assert!(invalid.contains("invalid name"), "{invalid}");
    let missing = try_rpc(
        &h.client,
        "session.create",
        json!({
            "workspacePath": h.root.path(),
            "agent": "grok",
            "startChoices": {"agentProfile": "no-such-agent"},
        }),
    )
    .await
    .unwrap_err();
    assert!(missing.contains("does not list"), "{missing}");

    let created = rpc(
        &h.client,
        "session.create",
        json!({
            "workspacePath": h.root.path(),
            "agent": "grok",
            "startChoices": {"agentProfile": "probe"},
        }),
    )
    .await;
    let session = created["snapshot"]["sessionId"].clone();
    let chosen = config_option(&created["snapshot"]["configOptions"], "agent_profile");
    assert_eq!(chosen["currentValue"], "probe");
    assert_eq!(chosen["changeBehavior"], "new_session");
    // Grok Build takes no folder besides its workspace (1.0.89): none is offered.
    assert!(
        created["snapshot"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .all(|command| command["name"] != "add-dir")
    );
    let opened = &h.jsonl("grok-opens.jsonl")[0];
    assert_eq!(opened["method"], "session/new");
    assert_eq!(opened["meta"]["agentProfile"], "probe");
    assert!(opened["meta"].get("additionalDirectories").is_none());
    let extra = tempfile::tempdir().unwrap();
    let refused = try_rpc(
        &h.client,
        "session.directories.change",
        json!({"sessionId": session, "directory": extra.path().to_string_lossy()}),
    )
    .await
    .unwrap_err();
    assert!(refused.contains("take no extra folders"), "{refused}");

    h.start_turn(&session, "spawn a subagent").await;
    h.until(&session, |snapshot| {
        snapshot["tasks"]["items"].as_array().is_some_and(|items| {
            items.iter().any(|task| {
                task["id"] == "agent-probe"
                    && task["kind"] == "subagent"
                    && task["status"] == "running"
                    && task["acceptsMessages"] == true
            })
        })
    })
    .await;
    let sent = rpc(
        &h.client,
        "task.message",
        json!({"sessionId": session, "taskId": "agent-probe", "prompt": "one more sentence"}),
    )
    .await;
    assert_eq!(sent["accepted"], true);
    let logged = h.jsonl("grok-subagent-message.jsonl");
    let note = logged.last().unwrap();
    assert_eq!(note["agentAddress"], "agent-probe");
    assert_eq!(
        note["content"][0],
        json!({"type": "text", "text": "one more sentence"})
    );
    let empty = try_rpc(
        &h.client,
        "task.message",
        json!({"sessionId": session, "taskId": "agent-probe", "prompt": "  "}),
    )
    .await
    .unwrap_err();
    assert!(empty.contains("needs words"), "{empty}");
    let idle = try_rpc(
        &h.client,
        "task.message",
        json!({"sessionId": session, "taskId": "no-such", "prompt": "hello"}),
    )
    .await
    .unwrap_err();
    assert!(idle.contains("not running"), "{idle}");

    let moved = rpc(
        &h.client,
        "task.background",
        json!({"sessionId": session, "toolCallId": "call-probe-bg"}),
    )
    .await;
    assert_eq!(moved["accepted"], true);
    let missed = rpc(
        &h.client,
        "task.background",
        json!({"sessionId": session, "toolCallId": "no-such"}),
    )
    .await;
    assert_eq!(missed["accepted"], false);

    h.restart(&session).await;
    let reopened = h.snapshot(&session).await;
    assert_eq!(
        config_option(&reopened["configOptions"], "agent_profile")["currentValue"],
        "probe"
    );
    let loaded = h
        .jsonl("grok-opens.jsonl")
        .into_iter()
        .filter(|row| row["method"] == "session/load")
        .collect::<Vec<_>>();
    assert_eq!(loaded.last().unwrap()["meta"]["agentProfile"], "probe");
    h.stop().await;
}

/// Runs a `!` command of the composer's to its end, approving it when asked.
async fn run_shell(h: &mut Harness, session: &Value, command: &str, turns: usize) -> Value {
    let turn = h.start_turn(session, command).await["turnId"].clone();
    timeout(Duration::from_secs(20), async {
        loop {
            while let Some(inbound) = h.inbox.try_recv() {
                if let RpcInbound::Request(request) = inbound {
                    assert_eq!(request.method, "approval.request");
                    h.client
                        .respond_success(request.id, json!({"optionId": "accept"}))
                        .await
                        .unwrap();
                }
            }
            let events = rpc(
                &h.client,
                "session.events",
                json!({"sessionId": session, "afterSeq": 0}),
            )
            .await;
            if of_type(events["events"].as_array().unwrap(), "turn_completed").len() >= turns {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the shell command ends");
    turn
}

/// A `!` command is a turn Synchord runs itself: Grok
/// Build is sent nothing and holds no prompt for it. Rewinding to a message
/// before it must pass over it as it passes over a command Synchord answers;
/// instead the walk expects a prompt of Grok's saying `! true`, finds the
/// message before, and refuses every message sent before the command. The
/// dialog's "Restore files and rewind" has restored the files by then.
#[tokio::test]
async fn a_shell_command_does_not_keep_earlier_messages_from_rewinding() {
    let mut h = Harness::new().await;
    let created = h.create().await;
    let session = created["snapshot"]["sessionId"].clone();
    let workspace = h.root.path().to_owned();
    h.start_turn(&session, "write notes.txt FIRST").await;
    h.after_turns(&session, 1).await;
    let second = h.start_turn(&session, "write notes.txt SECOND").await["turnId"].clone();
    h.after_turns(&session, 2).await;
    let shell = run_shell(&mut h, &session, "! true", 3).await;
    h.start_turn(&session, "say more").await;
    let events = h.after_turns(&session, 4).await;
    // The command was Synchord's own: it ran, and Grok was sent no such prompt.
    let ended = of_type(&events, "turn_completed")
        .into_iter()
        .find(|event| event["turnId"] == shell)
        .unwrap();
    assert_eq!(ended["event"]["stop_reason"], "synchord_user_shell");
    assert!(!h.prompts().iter().any(|prompt| prompt.starts_with('!')));
    assert_eq!(
        std::fs::read_to_string(workspace.join("notes.txt")).unwrap(),
        "SECOND"
    );

    // "Restore files and rewind" on the second message, as the dialog does
    // it: the files first, then the conversation.
    let restored = rewind_files(&h, &session, &second, false).await.unwrap();
    assert_eq!(restored["filesChanged"], json!(["notes.txt"]));
    assert_eq!(
        std::fs::read_to_string(workspace.join("notes.txt")).unwrap(),
        "FIRST"
    );
    let answer = rewind_conversation(&h, &session, &second)
        .await
        .expect("the files went back, so the conversation goes back with them");
    assert_eq!(answer, json!({"prefill": "write notes.txt SECOND"}));
    let executed = h
        .jsonl("grok-rewinds.jsonl")
        .into_iter()
        .rfind(|row| row["method"] == "_x.ai/rewind/execute")
        .unwrap();
    assert_eq!(
        (
            &executed["params"]["targetPromptIndex"],
            &executed["params"]["mode"]
        ),
        (&json!(1), &json!("conversation_only"))
    );
    h.stop().await;
}
