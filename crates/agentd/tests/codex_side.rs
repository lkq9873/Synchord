//! Production adapter + synthetic app-server; no real CLI, model or account.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, RpcRequest, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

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
    child: Child,
    client: RpcClient,
    inbox: RpcInbox,
    parent: Value,
    seen: Vec<(String, Value)>,
    /// Approvals agentd asked for while a call was still pending: a side
    /// opened with a prompt can ask before `session.side.open` answers.
    asked: Vec<RpcRequest>,
}

/// How long a call may take: a full test run loads the machine, and a side's
/// opening once took longer than ten seconds then.
const CALL: Duration = Duration::from_secs(180);

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(CALL, client.call(method, params))
        .await
        .unwrap()
        .unwrap()
}

async fn refused(client: &RpcClient, method: &str, params: Value) -> String {
    timeout(CALL, client.call(method, params))
        .await
        .unwrap()
        .unwrap_err()
        .to_string()
}

impl Harness {
    async fn new(case: &str) -> Self {
        Self::with_idle(case, "86400000").await
    }

    async fn with_idle(case: &str, idle_ms: &str) -> Self {
        Self::with_idle_and_prompt(case, idle_ms, None).await
    }

    async fn with_idle_and_prompt(case: &str, idle_ms: &str, prompt: Option<&str>) -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("codex");
        executable(&fixture, include_str!("fixtures/codex-side.py"));
        let claude = root.path().join("claude");
        executable(&claude, include_str!("fixtures/turn-handoff.py"));
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_TEST_SESSION_LAUNCH_TIMEOUT_MS", "180000")
            .env("SYNCHORD_BOUNDED_RPC_TIMEOUT_MS", "120000")
            .env("SYNCHORD_CODEX_PATH", fixture)
            .env("SYNCHORD_CLAUDE_PATH", claude)
            .env("SIDE_CASE", case)
            .env("SYNCHORD_IDLE_RELEASE_MS", idle_ms)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let created = rpc(&client, "session.create", json!({
            "workspacePath":root.path(), "agent":"codex", "transport":"native", "permissionMode":"read-only",
            "appendSystemPrompt":prompt
        })).await;
        let command = created["snapshot"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "side")
            .unwrap();
        assert_eq!(command["aliases"], json!(["btw"]));
        assert_eq!(command["action"]["type"], "open_side_conversation");
        Self {
            root,
            child,
            client,
            inbox,
            parent: created["snapshot"]["sessionId"].clone(),
            seen: vec![],
            asked: vec![],
        }
    }

    async fn event(&mut self, method: &str, id: &Value, kind: &str) -> Value {
        timeout(CALL, async {
            if let Some((_, params)) = self.seen.iter().find(|(m, params)| {
                m == method
                    && params["event"]["sessionId"] == *id
                    && params["event"]["event"]["type"] == kind
            }) {
                return params.clone();
            }
            loop {
                match self.inbox.recv().await {
                    Some(RpcInbound::Notification(n)) => {
                        self.seen.push((n.method.clone(), n.params.clone()));
                        if n.method == method
                            && n.params["event"]["sessionId"] == *id
                            && n.params["event"]["event"]["type"] == kind
                        {
                            return n.params;
                        }
                    }
                    Some(RpcInbound::Request(r)) => panic!("unexpected callback {r:?}"),
                    None => panic!("agentd exited"),
                    _ => {}
                }
            }
        })
        .await
        .expect("side event deadline")
    }

    /// How many `kind` events of `id` have been seen so far.
    fn seen_count(&self, method: &str, id: &Value, kind: &str) -> usize {
        self.seen
            .iter()
            .filter(|(m, params)| {
                m == method
                    && params["event"]["sessionId"] == *id
                    && params["event"]["event"]["type"] == kind
            })
            .count()
    }

    /// The `kind` event of `id` that follows the first `before` of them: a
    /// second turn's completion, where `event` would answer at once with the
    /// first turn's, already seen, and the test read on before the second
    /// turn ended.
    async fn event_after(&mut self, before: usize, method: &str, id: &Value, kind: &str) -> Value {
        timeout(CALL, async {
            loop {
                if let Some((_, params)) = self
                    .seen
                    .iter()
                    .filter(|(m, params)| {
                        m == method
                            && params["event"]["sessionId"] == *id
                            && params["event"]["event"]["type"] == kind
                    })
                    .nth(before)
                {
                    return params.clone();
                }
                match self.inbox.recv().await {
                    Some(RpcInbound::Notification(n)) => self.seen.push((n.method, n.params)),
                    Some(RpcInbound::Request(r)) => panic!("unexpected callback {r:?}"),
                    None => panic!("agentd exited"),
                    _ => {}
                }
            }
        })
        .await
        .expect("side event deadline")
    }

    async fn open(&mut self, prompt: Option<&str>) -> Value {
        let mut p = json!({"sessionId":self.parent});
        if let Some(prompt) = prompt {
            p["prompt"] = json!(prompt);
        }
        self.draining_call("session.side.open", p).await
    }

    /// The next approval agentd asks for, one asked while a call was still
    /// pending included.
    async fn approval(&mut self) -> RpcRequest {
        if !self.asked.is_empty() {
            return self.asked.remove(0);
        }
        timeout(Duration::from_secs(10), async {
            loop {
                if let Some(RpcInbound::Request(r)) = self.inbox.recv().await
                    && r.method == "approval.request"
                {
                    break r;
                }
            }
        })
        .await
        .unwrap()
    }

    async fn read(&mut self, id: &Value) -> Value {
        let parent = self.parent.clone();
        self.draining_call(
            "session.side.read",
            json!({"sessionId":parent,"sideSessionId":id}),
        )
        .await["side"]
            .clone()
    }

    async fn current(&self, parent: &Value) -> Value {
        rpc(
            &self.client,
            "session.side.current",
            json!({"sessionId":parent}),
        )
        .await
    }

    /// Keep draining the bounded notification inbox while a response is
    /// pending, including the 600-event burst preceding startTurn's reply.
    /// A title is asked of a thread of its own on the shared host as the
    /// first prompt is sent; tests that count threads turn titles off.
    async fn without_titles(&mut self) {
        let mut settings =
            self.draining_call("state.snapshot", json!({})).await["settings"].clone();
        settings["generateSessionTitles"] = json!(false);
        self.draining_call("settings.update", json!({"settings": settings}))
            .await;
    }

    async fn draining_call(&mut self, method: &str, params: Value) -> Value {
        let client = self.client.clone();
        let request = rpc(&client, method, params);
        tokio::pin!(request);
        let response = loop {
            tokio::select! {
                biased;
                message = self.inbox.recv() => match message {
                    Some(RpcInbound::Notification(n)) => self.seen.push((n.method, n.params)),
                    Some(RpcInbound::Request(r)) if r.method == "approval.request" => self.asked.push(r),
                    Some(RpcInbound::Request(r)) => panic!("unexpected callback {r:?}"),
                    None => panic!("agentd exited while a side response was pending"),
                    _ => {}
                },
                response = &mut request => break response,
            }
        };
        while let Some(message) = self.inbox.try_recv() {
            match message {
                RpcInbound::Notification(n) => self.seen.push((n.method, n.params)),
                RpcInbound::Request(r) if r.method == "approval.request" => self.asked.push(r),
                RpcInbound::Request(r) => panic!("unexpected callback {r:?}"),
                RpcInbound::ProtocolError(_) => {}
            }
        }
        response
    }

    /// Title generation can finish before turn.start returns. The draining
    /// call has already kept that notification, so consult it before waiting.
    async fn generated_title(&mut self) -> Value {
        timeout(CALL, async {
            loop {
                if let Some((_, params)) = self.seen.iter().find(|(method, params)| {
                    method == "session.titleChanged"
                        && params["sessionId"] == self.parent
                        && params["titleSource"] == "generated"
                }) {
                    return params.clone();
                }
                match self.inbox.recv().await {
                    Some(RpcInbound::Notification(n)) => self.seen.push((n.method, n.params)),
                    other => panic!("unexpected title input {other:?}"),
                }
            }
        })
        .await
        .expect("generated title deadline")
    }

    /// Completion notifications can precede a final snapshot/task update.
    /// Wait for the exact turn and replay agreement that the test checks.
    async fn matching_replay(&mut self, id: &Value, turn: &Value, omitted: bool) -> Value {
        assert!(turn.is_string(), "the submitted side turn must have an id");
        // The timeout is a failure watchdog, never a success/timing condition.
        timeout(CALL, async {
            while !self.seen.iter().any(|(method, params)| {
                method == "session.sideEvent"
                    && params["event"]["sessionId"] == *id
                    && params["event"]["turnId"] == *turn
                    && params["event"]["event"]["type"] == "turn_completed"
            }) {
                match self.inbox.recv().await {
                    Some(RpcInbound::Notification(n)) => self.seen.push((n.method, n.params)),
                    Some(RpcInbound::Request(r)) => panic!("unexpected callback {r:?}"),
                    None => panic!("agentd exited while waiting for side turn completion"),
                    _ => {}
                }
            }
            loop {
                let parent = self.parent.clone();
                let current = self
                    .draining_call("session.side.current", json!({"sessionId":parent}))
                    .await;
                let read = self
                    .draining_call(
                        "session.side.read",
                        json!({"sessionId":parent,"sideSessionId":id}),
                    )
                    .await;
                let side = &read["side"];
                let completed = side["events"].as_array().is_some_and(|events| {
                    events.iter().any(|event| {
                        event["turnId"] == *turn && event["event"]["type"] == "turn_completed"
                    })
                });
                let snapshot_completed =
                    side["snapshot"]["turns"].as_array().is_some_and(|turns| {
                        turns
                            .iter()
                            .any(|t| t["turnId"] == *turn && t["status"] == "completed")
                    });
                if completed
                    && snapshot_completed
                    && side["eventsOmitted"] == omitted
                    && current["side"] == *side
                {
                    return current;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the completed side turn should expose the same bounded replay")
    }

    fn calls(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(self.root.path().join("calls.jsonl")).unwrap();
        let mut lines = text.lines().peekable();
        let mut out = Vec::new();
        while let Some(line) = lines.next() {
            if lines.peek().is_none() && !text.ends_with('\n') {
                break;
            }
            out.push(serde_json::from_str(line).unwrap());
        }
        out
    }

    async fn stop(mut self) {
        self.draining_call("agentd.shutdown", json!({})).await;
        // One no test took is one no test expected.
        assert!(
            self.asked.is_empty(),
            "unexpected approvals {:?}",
            self.asked
        );
        timeout(Duration::from_secs(10), self.child.wait())
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn side_turns_run_beside_the_parent_and_never_enter_durable_history() {
    let mut h = Harness::new("").await;
    for prompt in ["/side question", "/btw question", " / SIDE question"] {
        for method in ["turn.start", "turn.enqueue"] {
            assert!(
                refused(
                    &h.client,
                    method,
                    json!({"sessionId":h.parent,"prompt":prompt})
                )
                .await
                .contains("side")
            );
        }
    }
    let parent_turn = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.parent,"prompt":"hold parent"}),
    )
    .await["turnId"]
        .clone();
    assert!(
        refused(
            &h.client,
            "turn.steer",
            json!({"sessionId":h.parent,"turnId":parent_turn,"prompt":"/btw question"})
        )
        .await
        .contains("side")
    );
    let opened = h.open(Some("SIDE-QUESTION")).await;
    let id = opened["side"]["snapshot"]["sessionId"].clone();
    assert_ne!(id, h.parent);
    assert_eq!(opened["side"]["parentSessionId"], h.parent);
    h.event("session.sideEvent", &id, "turn_completed").await;
    let answered = h.seen_count("session.sideEvent", &id, "turn_completed");
    rpc(
        &h.client,
        "session.side.startTurn",
        json!({"sessionId":h.parent,"sideSessionId":id,"prompt":"FOLLOWUP"}),
    )
    .await;
    h.event_after(answered, "session.sideEvent", &id, "turn_completed")
        .await;
    let side = h.read(&id).await;
    assert!(side.to_string().contains("answer:SIDE-QUESTION"));
    assert!(side.to_string().contains("answer:FOLLOWUP"));
    assert!(!side.to_string().contains("hold parent"));
    assert_eq!(side["eventsOmitted"], false);
    for (method, params) in &h.seen {
        if method == "session.event" {
            assert_ne!(params["event"]["sessionId"], id);
            assert!(!params.to_string().contains("SIDE-QUESTION"));
        }
        if method == "session.sideEvent" {
            assert_eq!(params["parentSessionId"], h.parent);
            assert_eq!(params["event"]["sessionId"], id);
        }
    }
    let parent = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.parent,"afterSeq":0}),
    )
    .await;
    assert!(parent.to_string().contains("hold parent"));
    assert!(!parent.to_string().contains("SIDE-QUESTION"));
    assert!(
        refused(&h.client, "session.open", json!({"sessionId":id}))
            .await
            .contains("not found")
    );
    let calls = h.calls();
    let fork = calls.iter().find(|c| c["method"] == "thread/fork").unwrap();
    assert_eq!(fork["params"]["threadId"], "parent-0");
    assert_eq!(fork["params"]["model"], "fixture");
    assert_eq!(fork["params"]["config"]["model_reasoning_effort"], "low");
    assert_eq!(fork["params"]["approvalPolicy"], "on-request");
    assert_eq!(fork["params"]["approvalsReviewer"], "user");
    assert_eq!(fork["params"]["sandbox"], "workspace-write");
    assert!(
        calls
            .iter()
            .filter(|c| c["method"] == "turn/start" && c["params"]["threadId"] == "side-1")
            .all(|c| c["params"]["effort"] == "low" && c["params"]["approvalsReviewer"] == "user")
    );
    assert!(!calls.iter().any(|c| c["method"] == "turn/interrupt"));
    assert!(
        refused(
            &h.client,
            "session.side.open",
            json!({"sessionId":h.parent})
        )
        .await
        .contains("already")
    );
    for prompt in ["/side nested", "/btw nested", "/goal continue", " "] {
        refused(
            &h.client,
            "session.side.startTurn",
            json!({"sessionId":h.parent,"sideSessionId":id,"prompt":prompt}),
        )
        .await;
    }
    rpc(
        &h.client,
        "session.side.close",
        json!({"sessionId":h.parent,"sideSessionId":id}),
    )
    .await;
    h.event("session.sideEvent", &id, "agent_exited").await;
    let next = h.open(None).await["side"]["snapshot"]["sessionId"].clone();
    assert_ne!(next, id);
    assert!(
        h.read(&next).await["snapshot"]["turns"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    for method in ["session.side.read", "session.side.close"] {
        refused(
            &h.client,
            method,
            json!({"sessionId":h.parent,"sideSessionId":id}),
        )
        .await;
    }
    refused(
        &h.client,
        "session.side.startTurn",
        json!({"sessionId":h.parent,"sideSessionId":id,"prompt":"stale"}),
    )
    .await;
    // Synthetic native logs live outside state; no side ids/text may be in any
    // Synchord durable record, snapshot, event journal or tool image directory.
    fn inspect(path: &std::path::Path, side: &str) {
        for entry in std::fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                inspect(&path, side);
            } else {
                let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
                assert!(!text.contains(side), "{}", path.display());
                assert!(!text.contains("SIDE-QUESTION"), "{}", path.display());
            }
        }
    }
    inspect(&h.root.path().join("state"), id.as_str().unwrap());
    rpc(
        &h.client,
        "turn.cancel",
        json!({"sessionId":h.parent,"turnId":parent_turn}),
    )
    .await;
    h.stop().await;
}

#[tokio::test]
async fn cancellation_and_approvals_belong_to_the_side_and_parent_close_cleans_it_up() {
    let mut h = Harness::new("").await;
    h.without_titles().await;
    let other_path = h.root.path().join("other");
    std::fs::create_dir(&other_path).unwrap();
    let other = rpc(
        &h.client,
        "session.create",
        json!({"workspacePath":other_path,"agent":"codex","transport":"native"}),
    )
    .await["snapshot"]["sessionId"]
        .clone();
    let parent_turn = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.parent,"prompt":"hold parent"}),
    )
    .await["turnId"]
        .clone();
    let opened = h.open(Some("approval")).await;
    let id = opened["side"]["snapshot"]["sessionId"].clone();
    let turn = opened["turnId"].clone();
    let approval = h.approval().await;
    assert_eq!(approval.params["sessionId"], id);
    assert_eq!(approval.params["turnId"], turn);
    assert_eq!(
        rpc(
            &h.client,
            "turn.cancel",
            json!({"sessionId":h.parent,"turnId":turn})
        )
        .await["cancelled"],
        false
    );
    assert_eq!(
        rpc(
            &h.client,
            "session.side.cancelTurn",
            json!({"sessionId":h.parent,"sideSessionId":id,"turnId":parent_turn})
        )
        .await["cancelled"],
        false
    );
    refused(
        &h.client,
        "session.side.cancelTurn",
        json!({"sessionId":other,"sideSessionId":id,"turnId":turn}),
    )
    .await;
    assert_eq!(
        rpc(
            &h.client,
            "session.side.cancelTurn",
            json!({"sessionId":h.parent,"sideSessionId":id,"turnId":turn})
        )
        .await["cancelled"],
        true
    );
    let cancelled = h.event("session.sideEvent", &id, "turn_completed").await;
    assert_eq!(cancelled["event"]["event"]["status"], "cancelled");
    // Cancellation completion and approval dismissal come from separate
    // tasks. Require this approval's dismissal without assuming their order.
    timeout(CALL, async {
        loop {
            if h.seen.iter().any(|(method, params)| {
                method == "approval.dismiss"
                    && params["approvalId"] == approval.params["approvalId"]
            }) {
                break;
            }
            match h.inbox.recv().await {
                Some(RpcInbound::Notification(n)) => h.seen.push((n.method, n.params)),
                Some(RpcInbound::Request(r)) => panic!("unexpected callback {r:?}"),
                None => panic!("agentd exited before dismissing the cancelled approval"),
                _ => {}
            }
        }
    })
    .await
    .expect("cancelled side approval dismissal deadline");
    let next_turn = rpc(
        &h.client,
        "session.side.startTurn",
        json!({"sessionId":h.parent,"sideSessionId":id,"prompt":"hold side"}),
    )
    .await["turnId"]
        .clone();
    assert_ne!(next_turn, turn);
    rpc(&h.client, "session.close", json!({"sessionId":h.parent})).await;
    h.event("session.sideEvent", &id, "agent_exited").await;
    refused(
        &h.client,
        "session.side.read",
        json!({"sessionId":h.parent,"sideSessionId":id}),
    )
    .await;
    // Closing the parent/side pair does not end a sibling on the shared host.
    rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":other,"prompt":"sibling alive"}),
    )
    .await;
    h.event("session.event", &other, "turn_completed").await;
    let calls = h.calls();
    assert_eq!(
        calls.iter().filter(|c| c["method"] == "initialize").count(),
        1
    );
    assert!(
        calls
            .iter()
            .any(|c| c["method"] == "thread/unsubscribe" && c["params"]["threadId"] == "side-2")
    );
    assert!(
        calls
            .iter()
            .any(|c| c["method"] == "turn/interrupt" && c["params"]["threadId"] == "parent-0")
    );
    assert!(
        !calls
            .iter()
            .any(|c| c["method"] == "turn/interrupt" && c["params"]["threadId"] == "parent-1")
    );
    h.stop().await;
}

#[tokio::test]
async fn failed_forks_never_fall_back_to_a_persistent_or_parent_turn() {
    for case in [
        "unsupported",
        "persistent",
        "wrong-parent",
        "same-id",
        "missing-policy",
        "turn-error",
        "no-rollout",
    ] {
        let mut h = Harness::new(case).await;
        h.without_titles().await;
        refused(
            &h.client,
            "session.side.open",
            json!({"sessionId":h.parent,"prompt":"SIDE-QUESTION"}),
        )
        .await;
        // A second attempt must not find an abandoned live side slot.
        assert!(
            !refused(
                &h.client,
                "session.side.open",
                json!({"sessionId":h.parent,"prompt":"SIDE-QUESTION"})
            )
            .await
            .contains("already")
        );
        rpc(
            &h.client,
            "turn.start",
            json!({"sessionId":h.parent,"prompt":"parent survives"}),
        )
        .await;
        let calls = h.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|c| c["method"] == "thread/start")
                .count(),
            1,
            "{case}"
        );
        assert!(
            !calls.iter().any(|c| c["method"] == "thread/resume"),
            "{case}"
        );
        assert!(
            !calls
                .iter()
                .any(|c| c["method"] == "thread/unsubscribe"
                    && c["params"]["threadId"] == "parent-0"),
            "{case}"
        );
        assert!(
            !calls.iter().any(|c| c["method"] == "turn/start"
                && c["params"]["threadId"] == "parent-0"
                && c.to_string().contains("SIDE-QUESTION")),
            "{case}"
        );
        h.stop().await;
    }
}

#[tokio::test]
async fn reviews_refuse_side_forks_and_process_exit_is_reported_without_recovery() {
    let mut h = Harness::new("").await;
    let turn = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.parent,"prompt":"/review"}),
    )
    .await["turnId"]
        .clone();
    assert!(
        refused(
            &h.client,
            "session.side.open",
            json!({"sessionId":h.parent})
        )
        .await
        .contains("review")
    );
    rpc(
        &h.client,
        "turn.cancel",
        json!({"sessionId":h.parent,"turnId":turn}),
    )
    .await;
    h.event("session.event", &h.parent.clone(), "turn_completed")
        .await;
    let side = h.open(None).await["side"]["snapshot"]["sessionId"].clone();
    // The fixture accepts the turn then exits its host; both identities see an exit.
    let _ = h
        .client
        .call(
            "session.side.startTurn",
            json!({"sessionId":h.parent,"sideSessionId":side,"prompt":"crash"}),
        )
        .await;
    h.event("session.sideEvent", &side, "agent_exited").await;
    assert_eq!(h.current(&h.parent).await, json!({}));
    assert!(
        refused(
            &h.client,
            "session.side.startTurn",
            json!({"sessionId":h.parent,"sideSessionId":side,"prompt":"again"})
        )
        .await
        .contains("closed")
    );
    assert!(!h.calls().iter().any(|c| c["method"] == "thread/resume"));
    h.stop().await;
}

#[tokio::test]
async fn an_open_side_prevents_idle_release_until_it_is_explicitly_closed() {
    let mut h = Harness::with_idle("", "300").await;
    let id = h.open(None).await["side"]["snapshot"]["sessionId"].clone();
    tokio::time::sleep(Duration::from_millis(650)).await;
    let snapshot = rpc(&h.client, "session.snapshot", json!({"sessionId":h.parent})).await;
    assert_eq!(snapshot["runtime"], "ready");
    assert!(
        !h.calls()
            .iter()
            .any(|call| call["method"] == "thread/unsubscribe")
    );
    rpc(
        &h.client,
        "session.side.close",
        json!({"sessionId":h.parent,"sideSessionId":id}),
    )
    .await;
    timeout(Duration::from_secs(5), async {
        loop {
            if let Some(RpcInbound::Notification(n)) = h.inbox.recv().await
                && n.method == "session.released"
                && n.params["sessionId"] == h.parent
            {
                break;
            }
        }
    })
    .await
    .expect("parent released after its side closed");
    h.stop().await;
}

#[tokio::test]
async fn a_host_exit_dismisses_the_sides_pending_approval() {
    let mut h = Harness::new("").await;
    let id = h.open(Some("approval")).await["side"]["snapshot"]["sessionId"].clone();
    let approval = h.approval().await;
    assert_eq!(approval.params["sessionId"], id);
    // A different thread on the shared host triggers the fixture's process exit.
    let _ = h
        .client
        .call("turn.start", json!({"sessionId":h.parent,"prompt":"crash"}))
        .await;
    timeout(Duration::from_secs(10), async {
        let mut exited = false;
        let mut dismissed = false;
        while !exited || !dismissed {
            if let Some(RpcInbound::Notification(n)) = h.inbox.recv().await {
                exited |= n.method == "session.sideEvent"
                    && n.params["event"]["sessionId"] == id
                    && n.params["event"]["event"]["type"] == "agent_exited";
                dismissed |= n.method == "approval.dismiss"
                    && n.params["approvalId"] == approval.params["approvalId"];
            }
        }
    })
    .await
    .expect("side exit and approval dismissal");
    h.stop().await;
}

#[tokio::test]
async fn current_side_follows_its_lifetime_and_returns_the_same_bounded_replay() {
    let mut h = Harness::new("").await;
    assert_eq!(h.current(&h.parent).await, json!({}));
    let opened = h.open(Some("question")).await;
    let id = opened["side"]["snapshot"]["sessionId"].clone();
    let current = h.matching_replay(&id, &opened["turnId"], false).await;
    assert_eq!(current["side"]["snapshot"]["sessionId"], id);
    assert_eq!(current["side"]["eventsOmitted"], false);

    // A window that has lost the side id still discovers the retained tail,
    // with the same honest truncation marker as a read starting from seq 0.
    let params = json!({
        "sessionId":h.parent, "sideSessionId":id, "prompt":"bounded replay"
    });
    let started = h.draining_call("session.side.startTurn", params).await;
    let current = h.matching_replay(&id, &started["turnId"], true).await;
    assert_eq!(current["side"]["eventsOmitted"], true);
    let events = current["side"]["events"].as_array().unwrap();
    assert_eq!(events.len(), 512);
    assert!(events[0]["seq"].as_u64().unwrap() > 1);

    let parent = h.parent.clone();
    h.draining_call(
        "session.side.close",
        json!({
            "sessionId":parent, "sideSessionId":id
        }),
    )
    .await;
    assert_eq!(h.current(&h.parent).await, json!({}));
    let next = h.open(None).await["side"]["snapshot"]["sessionId"].clone();
    assert_ne!(next, id);
    assert_eq!(
        h.current(&h.parent).await["side"]["snapshot"]["sessionId"],
        next
    );
    h.draining_call("session.close", json!({"sessionId":parent}))
        .await;
    assert_eq!(h.current(&h.parent).await, json!({}));
    let opened = h
        .draining_call(
            "session.open",
            json!({"sessionId":parent,"deferStart":true}),
        )
        .await;
    assert_eq!(opened["dormant"], true);
    let before = h.calls();
    assert_eq!(h.current(&h.parent).await, json!({}));
    assert_eq!(h.calls(), before, "lookup must not wake a dormant parent");
    let error = refused(
        &h.client,
        "session.side.current",
        json!({"sessionId":"unknown"}),
    )
    .await;
    assert!(
        error.contains("-32001") && error.contains("session not found"),
        "{error}"
    );
    h.stop().await;
}

#[tokio::test]
async fn current_side_is_empty_for_non_codex_and_during_a_review() {
    let mut h = Harness::new("").await;
    let id = h.open(None).await["side"]["snapshot"]["sessionId"].clone();
    let review = rpc(
        &h.client,
        "turn.start",
        json!({
            "sessionId":h.parent, "prompt":"/review"
        }),
    )
    .await["turnId"]
        .clone();
    assert_eq!(h.current(&h.parent).await, json!({}));
    rpc(
        &h.client,
        "turn.cancel",
        json!({"sessionId":h.parent, "turnId":review}),
    )
    .await;
    h.event("session.event", &h.parent.clone(), "turn_completed")
        .await;
    assert_eq!(
        h.current(&h.parent).await["side"]["snapshot"]["sessionId"],
        id
    );
    let other = rpc(
        &h.client,
        "session.create",
        json!({
            "workspacePath":h.root.path(), "agent":"claude", "transport":"native"
        }),
    )
    .await["snapshot"]["sessionId"]
        .clone();
    assert_eq!(h.current(&other).await, json!({}));
    rpc(&h.client, "session.close", json!({"sessionId":other})).await;
    assert_eq!(h.current(&other).await, json!({}));
    h.stop().await;
}

#[tokio::test]
async fn current_side_queries_do_not_delay_idle_release_or_restart_the_parent() {
    let mut h = Harness::with_idle("", "300").await;
    timeout(Duration::from_secs(5), async {
        loop {
            assert_eq!(h.current(&h.parent).await, json!({}));
            tokio::select! {
                message = h.inbox.recv() => {
                    if let Some(RpcInbound::Notification(n)) = message
                        && n.method == "session.released" && n.params["sessionId"] == h.parent
                    {
                        break;
                    }
                }
                _ = tokio::time::sleep(Duration::from_millis(30)) => {}
            }
        }
    })
    .await
    .expect("polling current must not prevent idle release");
    let before = h.calls();
    assert_eq!(h.current(&h.parent).await, json!({}));
    assert_eq!(h.calls(), before);
    assert_eq!(
        before
            .iter()
            .filter(|c| c["method"] == "thread/start")
            .count(),
        1
    );
    assert!(
        !before
            .iter()
            .any(|c| matches!(c["method"].as_str(), Some("thread/resume" | "thread/fork")))
    );
    h.stop().await;
}

/// The model a person chose for titles is the one asked, at their effort,
/// while Codex lists it; one it no longer lists is not asked for at all,
/// and the title comes from the cheap pair as if nothing were chosen. The
/// stand-in refuses a title request on any other model or effort.
#[tokio::test]
async fn a_title_is_asked_of_the_model_chosen_for_it_while_codex_lists_it() {
    for (case, chosen) in [
        (
            "titles-chosen",
            json!({"model": "fixture-title", "effort": "high"}),
        ),
        (
            "titles",
            json!({"model": "fixture-retired", "effort": "high"}),
        ),
    ] {
        let mut h = Harness::new(case).await;
        let parent = h.parent.clone();
        let mut settings = h.draining_call("state.snapshot", json!({})).await["settings"].clone();
        assert_eq!(settings["titleModels"], json!({}), "{case}");
        settings["titleModels"] = json!({"codex": chosen});
        let updated = h
            .draining_call("settings.update", json!({"settings": settings}))
            .await;
        assert_eq!(
            updated["settings"]["titleModels"]["codex"], chosen,
            "{case}"
        );
        h.draining_call(
            "turn.start",
            json!({"sessionId":parent,"prompt":"Repair parser"}),
        )
        .await;
        let title = h.generated_title().await;
        assert_eq!(title["title"], "Repair parser boundaries", "{case}");
        let asked: Vec<Value> = h
            .calls()
            .into_iter()
            .filter(|q| q["method"] == "turn/start" && q["params"]["outputSchema"].is_object())
            .collect();
        assert_eq!(asked.len(), 1, "{case}");
        let expected = if case == "titles-chosen" {
            ("fixture-title", "high")
        } else {
            ("gpt-6-luna", "low")
        };
        assert_eq!(
            (
                asked[0]["params"]["model"].as_str(),
                asked[0]["params"]["effort"].as_str()
            ),
            (Some(expected.0), Some(expected.1)),
            "{case}"
        );
        h.draining_call("session.close", json!({"sessionId":parent}))
            .await;
        h.stop().await;
    }
}

#[tokio::test]
async fn automatic_title_is_ephemeral_and_never_enters_parent_replay() {
    let mut h = Harness::new("titles").await;
    let parent = h.parent.clone();
    h.draining_call(
        "turn.start",
        json!({"sessionId":parent,"prompt":"Repair parser"}),
    )
    .await;
    let title = h.generated_title().await;
    assert_eq!(
        title,
        json!({"sessionId":parent,"title":"Repair parser boundaries","titleSource":"generated"})
    );
    let replay = h
        .draining_call("session.events", json!({"sessionId":parent,"afterSeq":0}))
        .await;
    assert!(!replay.to_string().contains("Repair parser boundaries"));
    let calls = std::fs::read_to_string(h.root.path().join("calls.jsonl")).unwrap();
    let requests: Vec<Value> = calls
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(
        requests
            .iter()
            .filter(|q| q["method"] == "turn/start" && q["params"]["outputSchema"].is_object())
            .count(),
        1
    );
    timeout(CALL, async {
        loop {
            if h.calls().iter().any(|q| {
                q["method"] == "thread/unsubscribe" && q["params"]["threadId"] == "parent-1"
            }) {
                break;
            }
            h.draining_call("state.snapshot", json!({})).await;
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the owned title thread is unsubscribed");
    h.draining_call(
        "session.update",
        json!({"sessionId":parent,"title":"My own name"}),
    )
    .await;
    h.draining_call(
        "turn.start",
        json!({"sessionId":parent,"prompt":"Another turn"}),
    )
    .await;
    h.draining_call("session.close", json!({"sessionId":parent}))
        .await;
    h.stop().await;
}

impl Harness {
    async fn restart_saved(&mut self, case: &str) {
        self.child.start_kill().unwrap();
        timeout(Duration::from_secs(10), self.child.wait())
            .await
            .unwrap()
            .unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.root.path())
            .env("SYNCHORD_STATE_DIR", self.root.path().join("state"))
            .env("SYNCHORD_CODEX_PATH", self.root.path().join("codex"))
            .env("SYNCHORD_IDLE_RELEASE_MS", "86400000")
            .env("SIDE_CASE", case)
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
        self.seen.clear();
        self.asked.clear();
    }
}

#[tokio::test]
async fn saved_side_survives_close_parent_close_and_service_restart_with_exact_identity() {
    let prompt = "Check the docs first.\nUse concise wording.";
    let mut h = Harness::with_idle_and_prompt("saved", "86400000", Some(prompt)).await;
    h.without_titles().await;
    let opened = h.open(Some("saved first")).await;
    assert_eq!(opened["side"]["retention"]["type"], "saved");
    let id = opened["side"]["snapshot"]["sessionId"].clone();
    h.event("session.sideEvent", &id, "turn_completed").await;
    let before = h.read(&id).await;
    let pair = json!({"sessionId":h.parent,"sideSessionId":id});
    let state = rpc(&h.client, "state.snapshot", json!({})).await;
    let row = state["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["sessionId"] == id)
        .unwrap();
    let stored: Value =
        serde_json::from_slice(&std::fs::read(h.root.path().join("state/state.json")).unwrap())
            .unwrap();
    let native = stored["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["sessionId"] == id)
        .unwrap()["nativeSessionId"]
        .clone();
    assert!(native.is_string());
    assert_eq!(row["attachedToSessionId"], h.parent);
    assert_eq!(
        rpc(&h.client, "session.side.close", pair.clone()).await["closed"],
        true
    );
    rpc(&h.client, "session.close", json!({"sessionId":h.parent})).await;
    let closed = h.read(&id).await;
    assert_eq!(closed["snapshot"]["turns"], before["snapshot"]["turns"]);
    h.restart_saved("saved").await;
    assert_eq!(
        rpc(&h.client, "session.launchOptions", json!({"sessionId":id})).await,
        json!({"toolRestrictions":{}, "appendSystemPrompt":prompt})
    );
    let listed = rpc(
        &h.client,
        "session.side.list",
        json!({"sessionId":h.parent}),
    )
    .await;
    assert_eq!(listed["warnings"], json!([]));
    assert_eq!(listed["sides"][0]["sessionId"], id);
    let stored: Value =
        serde_json::from_slice(&std::fs::read(h.root.path().join("state/state.json")).unwrap())
            .unwrap();
    assert_eq!(
        stored["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["sessionId"] == id)
            .unwrap()["nativeSessionId"],
        native
    );
    let reopened = h.draining_call("session.side.reopen", pair.clone()).await;
    assert_eq!(reopened["side"]["snapshot"]["sessionId"], id);
    assert_eq!(
        reopened["side"]["snapshot"]["turns"],
        before["snapshot"]["turns"]
    );
    assert!(
        reopened["side"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["event"]["type"] == "agent_message_chunk"
                && event["event"]["text"] == "answer:saved first")
    );
    assert_eq!(reopened["side"]["eventsOmitted"], false, "{reopened}");
    // Resuming terminal observation adds a journal event after the close
    // checkpoint. A reader that has already received it has nothing to replay.
    let resumed = h.event("session.sideEvent", &id, "tasks_changed").await;
    let last = resumed["event"]["seq"].as_u64().unwrap();
    assert!(last > closed["snapshot"]["seq"].as_u64().unwrap());
    let up_to_date = h
        .draining_call(
            "session.side.read",
            json!({"sessionId":h.parent,"sideSessionId":id,"afterSeq":last}),
        )
        .await;
    assert_eq!(up_to_date["side"]["events"], json!([]));
    assert_eq!(up_to_date["side"]["eventsOmitted"], false, "{up_to_date}");
    let next = h
        .draining_call(
            "session.side.startTurn",
            json!({"sessionId":h.parent,"sideSessionId":id,"prompt":"saved second"}),
        )
        .await;
    h.matching_replay(&id, &next["turnId"], false).await;
    let log = std::fs::read_to_string(h.root.path().join("calls.jsonl")).unwrap();
    let calls = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    let fork = calls.iter().find(|c| c["method"] == "thread/fork").unwrap();
    let resume = calls
        .iter()
        .find(|c| c["method"] == "thread/resume" && c["params"]["threadId"] == native)
        .unwrap();
    let instructions = fork["params"]["developerInstructions"].as_str().unwrap();
    assert!(instructions.starts_with(&format!("{prompt}\n\nThis is a saved side conversation")));
    assert_eq!(resume["params"]["developerInstructions"], instructions);
    assert_eq!(
        calls
            .iter()
            .filter(|c| c["method"] == "thread/start"
                && !c["params"]["ephemeral"].as_bool().unwrap_or(false))
            .count(),
        1,
        "opening side must not wake parent"
    );
}

#[tokio::test]
async fn saved_parent_deletion_refuses_whole_and_child_native_refusal_keeps_every_record() {
    let mut h = Harness::new("saved").await;
    h.without_titles().await;
    let parent_turn = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.parent,"prompt":"hold parent"}),
    )
    .await;
    let opened = h.open(Some("saved question")).await;
    let id = opened["side"]["snapshot"]["sessionId"].clone();
    h.event("session.sideEvent", &id, "turn_completed").await;
    let before = std::fs::read(h.root.path().join("state/state.json")).unwrap();
    let reason = refused(&h.client, "session.delete", json!({"sessionId":h.parent})).await;
    assert!(reason.contains("side conversations first"), "{reason}");
    assert_eq!(
        std::fs::read(h.root.path().join("state/state.json")).unwrap(),
        before
    );
    assert_eq!(
        rpc(&h.client, "session.snapshot", json!({"sessionId":h.parent})).await["runtime"],
        "running"
    );
    let pair = json!({"sessionId":h.parent,"sideSessionId":id});
    std::fs::write(h.root.path().join("writer-held"), "owned fixture").unwrap();
    let reason = refused(&h.client, "session.side.delete", pair.clone()).await;
    assert!(reason.contains("active writer"), "{reason}");
    let listed = rpc(
        &h.client,
        "session.side.list",
        json!({"sessionId":h.parent}),
    )
    .await;
    assert_eq!(listed["sides"].as_array().unwrap().len(), 1);
    assert!(
        h.read(&id).await["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["event"]["type"] == "agent_message_chunk")
    );
    std::fs::remove_file(h.root.path().join("writer-held")).unwrap();
    assert_eq!(
        rpc(&h.client, "session.side.delete", pair).await["deleted"],
        true
    );
    assert_eq!(
        rpc(
            &h.client,
            "session.side.list",
            json!({"sessionId":h.parent})
        )
        .await["sides"],
        json!([])
    );
    assert_eq!(
        rpc(
            &h.client,
            "turn.cancel",
            json!({"sessionId":h.parent,"turnId":parent_turn["turnId"]})
        )
        .await["cancelled"],
        true
    );
    assert_eq!(
        rpc(&h.client, "session.delete", json!({"sessionId":h.parent})).await["deleted"],
        true
    );
}

#[tokio::test]
async fn saved_sides_reject_foreign_parent_and_second_live_side_and_list_failures_are_warnings() {
    let mut h = Harness::new("saved-list-error").await;
    h.without_titles().await;
    let opened = h.open(None).await;
    let id = opened["side"]["snapshot"]["sessionId"].clone();
    let listed = rpc(
        &h.client,
        "session.side.list",
        json!({"sessionId":h.parent}),
    )
    .await;
    assert_eq!(listed["sides"][0]["sessionId"], id);
    assert!(!listed["warnings"].as_array().unwrap().is_empty());
    assert!(
        refused(
            &h.client,
            "session.side.delete",
            json!({"sessionId":"foreign","sideSessionId":id})
        )
        .await
        .contains("does not belong")
    );
    assert!(
        refused(
            &h.client,
            "session.side.open",
            json!({"sessionId":h.parent})
        )
        .await
        .contains("Close the current side")
    );
    let nested = refused(&h.client, "session.side.open", json!({"sessionId":id})).await;
    assert!(nested.contains("another side"), "{nested}");
}

#[tokio::test]
async fn unsupported_saved_store_and_explicit_temporary_choice_report_retention_and_never_index() {
    let prompt = "Check the docs first.";
    for (case, save) in [
        ("saved-unsupported", true),
        ("saved", false),
        ("saved-no-inject", false),
    ] {
        let mut h = Harness::with_idle_and_prompt(case, "86400000", Some(prompt)).await;
        let opened = h
            .draining_call(
                "session.side.open",
                json!({"sessionId":h.parent,"save":save}),
            )
            .await;
        assert_eq!(opened["side"]["retention"]["type"], "temporary");
        let calls = h.calls();
        let fork = calls
            .iter()
            .rfind(|c| c["method"] == "thread/fork")
            .unwrap();
        assert!(
            fork["params"]["developerInstructions"]
                .as_str()
                .unwrap()
                .starts_with(&format!(
                    "{prompt}\n\nThis is a temporary side conversation"
                ))
        );
        assert!(
            opened["side"]["retention"]["reason"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
        let injection = calls
            .iter()
            .find(|c| c["method"] == "thread/inject_items")
            .unwrap();
        assert!(
            injection["params"]["items"][0]["content"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("<side_conversation>\nThis is a temporary side conversation")
        );
        assert_eq!(
            rpc(
                &h.client,
                "session.side.list",
                json!({"sessionId":h.parent})
            )
            .await["sides"],
            json!([])
        );
    }
}

#[tokio::test]
async fn saved_first_prompt_failure_keeps_discoverable_side_and_wrong_resume_never_replaces_it() {
    let mut h = Harness::new("saved-turn-error").await;
    h.without_titles().await;
    assert!(
        refused(
            &h.client,
            "session.side.open",
            json!({"sessionId":h.parent,"prompt":"first"})
        )
        .await
        .contains("was retained")
    );
    let listed = rpc(
        &h.client,
        "session.side.list",
        json!({"sessionId":h.parent}),
    )
    .await;
    let id = listed["sides"][0]["sessionId"].clone();
    assert!(id.is_string());
    h.restart_saved("saved-wrong-resume").await;
    let reason = refused(
        &h.client,
        "session.side.reopen",
        json!({"sessionId":h.parent,"sideSessionId":id}),
    )
    .await;
    assert!(reason.contains("exact saved side"), "{reason}");
    assert_eq!(
        rpc(
            &h.client,
            "session.side.list",
            json!({"sessionId":h.parent})
        )
        .await["sides"][0]["sessionId"],
        id
    );
}

#[tokio::test]
async fn saved_native_parent_batch_refuses_before_deleting_any_selected_child() {
    let mut h = Harness::new("saved").await;
    h.without_titles().await;
    let id = h.open(Some("owned saved question")).await["side"]["snapshot"]["sessionId"].clone();
    h.event("session.sideEvent", &id, "turn_completed").await;
    let stored: Value =
        serde_json::from_slice(&std::fs::read(h.root.path().join("state/state.json")).unwrap())
            .unwrap();
    let native = |id: &Value| {
        stored["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["sessionId"] == *id)
            .unwrap()["nativeSessionId"]
            .clone()
    };
    let parent = json!({"agent":"codex","transport":"native","nativeSessionId":native(&h.parent)});
    let child = json!({"agent":"codex","transport":"native","nativeSessionId":native(&id)});
    let before = std::fs::read(h.root.path().join("state/state.json")).unwrap();
    let reason = refused(
        &h.client,
        "nativeHistory.deleteMany",
        json!({"identities":[child,parent]}),
    )
    .await;
    assert!(reason.contains("before their native parent"), "{reason}");
    let reason = refused(
        &h.client,
        "nativeHistory.delete",
        json!({"identity":parent}),
    )
    .await;
    assert!(reason.contains("before their native parent"), "{reason}");
    assert_eq!(
        std::fs::read(h.root.path().join("state/state.json")).unwrap(),
        before
    );
    assert!(!h.calls().iter().any(|c| c["method"] == "thread/delete"));
    assert_eq!(h.read(&id).await["retention"]["type"], "saved");
}

#[tokio::test]
async fn multiple_saved_sides_stay_listed_and_normal_open_obeys_one_live_side_per_parent() {
    let mut h = Harness::new("saved").await;
    let first = h.open(None).await["side"]["snapshot"]["sessionId"].clone();
    rpc(
        &h.client,
        "session.side.close",
        json!({"sessionId":h.parent,"sideSessionId":first}),
    )
    .await;
    let second = h.open(None).await["side"]["snapshot"]["sessionId"].clone();
    assert_ne!(first, second);
    let list = rpc(
        &h.client,
        "session.side.list",
        json!({"sessionId":h.parent}),
    )
    .await;
    assert_eq!(list["sides"].as_array().unwrap().len(), 2);
    assert!(
        refused(
            &h.client,
            "session.open",
            json!({"sessionId":first,"allowReplacement":true})
        )
        .await
        .contains("Close the current side")
    );
    rpc(
        &h.client,
        "session.side.close",
        json!({"sessionId":h.parent,"sideSessionId":second}),
    )
    .await;
    rpc(
        &h.client,
        "session.side.reopen",
        json!({"sessionId":h.parent,"sideSessionId":first}),
    )
    .await;
    assert!(
        refused(
            &h.client,
            "turn.start",
            json!({"sessionId":first,"prompt":"/goal inherited task"})
        )
        .await
        .contains("slash commands")
    );
    let list = rpc(
        &h.client,
        "session.side.list",
        json!({"sessionId":h.parent}),
    )
    .await;
    assert_eq!(list["sides"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn already_removed_native_side_allows_explicit_saved_record_cleanup() {
    let mut h = Harness::new("saved").await;
    let id = h.open(None).await["side"]["snapshot"]["sessionId"].clone();
    let pair = json!({"sessionId":h.parent,"sideSessionId":id});
    rpc(&h.client, "session.side.close", pair.clone()).await;
    let state: Value =
        serde_json::from_slice(&std::fs::read(h.root.path().join("state/state.json")).unwrap())
            .unwrap();
    let native = state["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["sessionId"] == id)
        .unwrap()["nativeSessionId"]
        .clone();
    rpc(
        &h.client,
        "nativeHistory.delete",
        json!({"identity":{"agent":"codex","transport":"native","nativeSessionId":native}}),
    )
    .await;
    assert_eq!(
        rpc(
            &h.client,
            "session.side.list",
            json!({"sessionId":h.parent})
        )
        .await["sides"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        rpc(&h.client, "session.side.delete", pair).await["deleted"],
        true
    );
    assert_eq!(
        rpc(
            &h.client,
            "session.side.list",
            json!({"sessionId":h.parent})
        )
        .await["sides"],
        json!([])
    );
}

#[tokio::test]
async fn closing_parent_preserves_child_and_immediately_reopens_it_in_the_same_service() {
    let mut h = Harness::new("saved").await;
    h.without_titles().await;
    let opened = h.open(Some("before parent close")).await;
    let id = opened["side"]["snapshot"]["sessionId"].clone();
    h.event("session.sideEvent", &id, "turn_completed").await;
    let before = h.read(&id).await;
    rpc(&h.client, "session.close", json!({"sessionId":h.parent})).await;
    let current = rpc(
        &h.client,
        "session.side.current",
        json!({"sessionId":h.parent}),
    )
    .await;
    assert!(
        current.get("side").is_none(),
        "a closed saved handle is not a live side"
    );
    let pair = json!({"sessionId":h.parent,"sideSessionId":id});
    let restored = rpc(&h.client, "session.side.reopen", pair.clone()).await;
    assert_eq!(
        restored["side"]["snapshot"]["turns"],
        before["snapshot"]["turns"]
    );
    let turn = h
        .draining_call(
            "session.side.startTurn",
            json!({"sessionId":h.parent,"sideSessionId":id,"prompt":"after parent close"}),
        )
        .await;
    h.matching_replay(&id, &turn["turnId"], false).await;
    assert!(h.calls().iter().any(|c| c["method"] == "thread/resume"));
}

#[tokio::test]
async fn an_index_write_failure_rolls_back_only_the_unused_native_side_without_sending_a_question()
{
    let h = Harness::new("saved").await;
    let state = h.root.path().join("state/state.json");
    let backup = h.root.path().join("state/owned-index-backup.json");
    std::fs::rename(&state, &backup).unwrap();
    std::fs::create_dir(&state).unwrap();
    let reason = refused(
        &h.client,
        "session.side.open",
        json!({"sessionId":h.parent,"prompt":"must not reach a model"}),
    )
    .await;
    std::fs::remove_dir(&state).unwrap();
    std::fs::rename(&backup, &state).unwrap();
    assert!(
        reason.contains("unused new native side was deleted"),
        "{reason}"
    );
    let calls = h.calls();
    let fork = calls.iter().find(|c| c["method"] == "thread/fork").unwrap();
    let deletion = calls
        .iter()
        .find(|c| c["method"] == "thread/delete")
        .unwrap();
    assert_ne!(
        deletion["params"]["threadId"], fork["params"]["threadId"],
        "the source must not be deleted"
    );
    assert!(!calls.iter().any(|c| c["method"] == "turn/start"));
    assert_eq!(
        rpc(&h.client, "state.snapshot", json!({})).await["sessions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        rpc(
            &h.client,
            "session.side.list",
            json!({"sessionId":h.parent})
        )
        .await["sides"],
        json!([])
    );
}

#[tokio::test]
async fn a_running_saved_side_allows_the_parent_next_turn_but_blocks_an_unrelated_workspace_peer() {
    let mut h = Harness::new("saved").await;
    h.without_titles().await;
    let opened = h.open(Some("hold saved question")).await;
    let id = opened["side"]["snapshot"]["sessionId"].clone();
    let side_turn = opened["turnId"].clone();
    let next = h
        .draining_call(
            "turn.start",
            json!({"sessionId":h.parent,"prompt":"parent progresses beside its side"}),
        )
        .await;
    assert!(next["turnId"].is_string());
    let parent = h.parent.clone();
    h.event("session.event", &parent, "turn_completed").await;
    assert_eq!(h.read(&id).await["snapshot"]["runtime"], "running");
    let other = rpc(
        &h.client,
        "session.create",
        json!({"workspacePath":h.root.path(),"agent":"codex","transport":"native"}),
    )
    .await["snapshot"]["sessionId"]
        .clone();
    let reason = refused(
        &h.client,
        "turn.start",
        json!({"sessionId":other,"prompt":"must wait for workspace"}),
    )
    .await;
    assert!(reason.contains("another live Agent turn"), "{reason}");
    assert_eq!(
        rpc(
            &h.client,
            "session.side.cancelTurn",
            json!({"sessionId":h.parent,"sideSessionId":id,"turnId":side_turn})
        )
        .await["cancelled"],
        true
    );
}
