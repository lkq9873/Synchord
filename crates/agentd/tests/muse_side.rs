//! Muse Code's side conversations (`session/sideChat`) through production
//! dispatch: a second native session beside the live one on the same host
//! connection, its turns kept apart from the parent's transcript, a stopped
//! side turn interrupted on its own session, and closing leaving its view.
//! An owned `muse serve` stand-in speaks as 1.4.8 did on 2026-10-16; no
//! account or model use.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

const PARENT: &str = "muse-side-parent";
const SIDE: &str = "muse-side-child";

/// Minimal MSP: the handshake, one parent session, `session/sideChat`
/// opening a second session with `sideFrom` provenance, and turns on
/// either session answered on their own view stream.
const FIXTURE: &str = r#"#!/usr/bin/env python3
import json, os, sys
# Synchord asks for a conversation's title in a Muse host of its own, started
# with --disable-shell (muse_title.rs); this stand-in serves conversations.
if '--disable-shell' in sys.argv: sys.exit(0)
if '--version' in sys.argv[1:]:
    print('Muse Code 1.4.8 (stand-in)')
    sys.exit(0)
HOME = os.environ['HOME']
PARENT = 'muse-side-parent'
SIDE = 'muse-side-child'
held = {}
turns = [0]
def send(v):
    sys.stdout.write(json.dumps(v) + '\n'); sys.stdout.flush()
def reply(q, result):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': result})
def notify(method, session, **params):
    send({'jsonrpc': '2.0', 'method': method, 'params': dict(params, sessionId=session)})
def record(entry):
    with open(os.path.join(HOME, 'calls.jsonl'), 'a') as calls:
        calls.write(json.dumps(entry) + '\n')
for line in sys.stdin:
    try:
        q = json.loads(line)
    except ValueError:
        continue
    if 'method' not in q:
        continue
    m, p = q['method'], q.get('params', {})
    record({'method': m, 'params': p})
    if m == 'initialize':
        reply(q, {'schema': {'version': 1}, 'serverInfo': {'name': 'muse', 'version': '1.4.8'}})
    elif m == 'session/start':
        reply(q, {'session': {'sessionId': PARENT, 'modelId': 'fixture-model',
                              'providerId': 'fixture',
                              'approvalMode': {'mode': 'allowAll'}}, 'viewCursor': 'v:parent'})
    elif m == 'session/resume':
        resumed = p.get('sessionId')
        reply(q, {'session': {'sessionId': resumed, 'modelId': 'fixture-model',
                              'providerId': 'fixture',
                              'approvalMode': {'mode': 'allowAll'}}, 'viewCursor': 'v:resumed'})
    elif m == 'model/list':
        reply(q, {'models': []})
    elif m == 'session/sideChat':
        reply(q, {'session': {'sessionId': SIDE, 'modelId': 'muse-wonder-1.0',
                              'sideFrom': {'sessionId': PARENT,
                                           'commandId': p.get('commandId'),
                                           'cutCursor': 'session:parent:turn:1'}},
                  'history': {'mode': 'inline', 'items': [], 'snapshot': None},
                  'pendingRequests': [], 'viewCursor': 'v:side'})
    elif m == 'turn/start':
        turns[0] += 1
        session = p.get('sessionId')
        turn = f"turn-{turns[0]}"
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted', 'turnId': turn})
        notify('turn/started', session, turnId=turn)
        text = ''.join(part.get('text', '') for part in p.get('input', []))
        if 'hold' in text:
            held[turn] = session
            continue
        answer = 'PARENT ANSWER' if session == PARENT else 'SIDE ANSWER: ' + text
        notify('item/completed', session, item={
            'itemId': 'agent-' + turn, 'kind': 'agentMessage', 'status': 'completed',
            'revision': 1, 'text': answer, 'turnId': turn})
        notify('turn/completed', session, turnId=turn, terminal='completed')
    elif m == 'turn/interrupt':
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})
        turn = p.get('turnId')
        if turn in held:
            notify('turn/completed', held.pop(turn), turnId=turn, terminal='cancelled')
    elif 'id' in q:
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Option<Child>,
    rpc: RpcClient,
    session: Value,
}

/// The same stand-in, except Muse has lost the side's native session:
/// resuming it answers `-32020`, as a removed store does. A second
/// `session/sideChat` would mint a replacement side, which the sent-call
/// log names.
const FIXTURE_GONE: &str = r#"#!/usr/bin/env python3
import json, os, sys
if '--disable-shell' in sys.argv: sys.exit(0)
if '--version' in sys.argv[1:]:
    print('Muse Code 1.4.8 (stand-in)')
    sys.exit(0)
HOME = os.environ['HOME']
PARENT = 'muse-side-parent'
SIDE = 'muse-side-child'
held = {}
turns = [0]
def send(v):
    sys.stdout.write(json.dumps(v) + '\n'); sys.stdout.flush()
def reply(q, result):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': result})
def notify(method, session, **params):
    send({'jsonrpc': '2.0', 'method': method, 'params': dict(params, sessionId=session)})
def record(entry):
    with open(os.path.join(HOME, 'calls.jsonl'), 'a') as calls:
        calls.write(json.dumps(entry) + '\n')
for line in sys.stdin:
    try:
        q = json.loads(line)
    except ValueError:
        continue
    if 'method' not in q:
        continue
    m, p = q['method'], q.get('params', {})
    record({'method': m, 'params': p})
    if m == 'initialize':
        reply(q, {'schema': {'version': 1}, 'serverInfo': {'name': 'muse', 'version': '1.4.8'}})
    elif m == 'session/start':
        reply(q, {'session': {'sessionId': PARENT, 'modelId': 'fixture-model',
                              'providerId': 'fixture',
                              'approvalMode': {'mode': 'allowAll'}}, 'viewCursor': 'v:parent'})
    elif m == 'session/resume':
        resumed = p.get('sessionId')
        if resumed == SIDE:
            send({'jsonrpc': '2.0', 'id': q['id'],
                  'error': {'code': -32020, 'message': 'session not found: ' + SIDE}})
        else:
            reply(q, {'session': {'sessionId': resumed, 'modelId': 'fixture-model',
                                  'providerId': 'fixture',
                                  'approvalMode': {'mode': 'allowAll'}}, 'viewCursor': 'v:resumed'})
    elif m == 'model/list':
        reply(q, {'models': []})
    elif m == 'session/sideChat':
        reply(q, {'session': {'sessionId': SIDE, 'modelId': 'muse-wonder-1.0',
                              'sideFrom': {'sessionId': PARENT,
                                           'commandId': p.get('commandId'),
                                           'cutCursor': 'session:parent:turn:1'}},
                  'history': {'mode': 'inline', 'items': [], 'snapshot': None},
                  'pendingRequests': [], 'viewCursor': 'v:side'})
    elif m == 'turn/start':
        turns[0] += 1
        session = p.get('sessionId')
        turn = f"turn-{turns[0]}"
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted', 'turnId': turn})
        notify('turn/started', session, turnId=turn)
        text = ''.join(part.get('text', '') for part in p.get('input', []))
        answer = 'PARENT ANSWER' if session == PARENT else 'SIDE ANSWER: ' + text
        notify('item/completed', session, item={
            'itemId': 'agent-' + turn, 'kind': 'agentMessage', 'status': 'completed',
            'revision': 1, 'text': answer, 'turnId': turn})
        notify('turn/completed', session, turnId=turn, terminal='completed')
    elif 'id' in q:
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})
"#;

impl Harness {
    async fn new() -> Self {
        Self::with_fixture(FIXTURE).await
    }

    async fn new_gone() -> Self {
        Self::with_fixture(FIXTURE_GONE).await
    }

    async fn with_fixture(fixture: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let stand_in = root.path().join("muse");
        std::fs::write(&stand_in, fixture).unwrap();
        std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_MUSE_PATH", &stand_in)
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
            child: Some(child),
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

    async fn side_call(&self, method: &str, side: &Value, extra: Value) -> Result<Value, String> {
        let mut params = json!({"sessionId": self.session, "sideSessionId": side});
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        self.call(method, params).await
    }

    async fn turn(&self, prompt: &str) {
        self.call(
            "turn.start",
            json!({"sessionId":self.session,"prompt":prompt}),
        )
        .await
        .unwrap();
        timeout(Duration::from_secs(10), async {
            loop {
                let events = self
                    .call(
                        "session.events",
                        json!({"sessionId":self.session,"afterSeq":0}),
                    )
                    .await
                    .unwrap();
                if events["events"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|event| event["event"]["type"] == "turn_completed")
                {
                    return;
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
    }

    /// The side's events once `turns` of its turns have ended.
    async fn side_events(&self, side: &Value, turns: usize) -> Vec<Value> {
        timeout(Duration::from_secs(10), async {
            loop {
                let events = self
                    .side_call("session.side.read", side, json!({"afterSeq": 0}))
                    .await
                    .unwrap()["side"]["events"]
                    .as_array()
                    .unwrap()
                    .clone();
                if events
                    .iter()
                    .filter(|event| event["event"]["type"] == "turn_completed")
                    .count()
                    >= turns
                {
                    return events;
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the side's turns end")
    }

    /// The stand-in's received calls for one MSP method.
    fn sent(&self, method: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|call| call["method"] == method)
            .collect()
    }

    fn stop(mut self) {
        drop(self.child.take());
    }

    /// Restarts agentd on the same state, as a service restart leaves
    /// it, and reopens the conversation (its native session resumes).
    async fn restart(&mut self) {
        drop(self.child.take());
        tokio::time::sleep(Duration::from_millis(200)).await;
        let stand_in = self.root.path().join("muse");
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.root.path())
            .env("XDG_CONFIG_HOME", self.root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", self.root.path().join("state"))
            .env("SYNCHORD_MUSE_PATH", &stand_in)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        self.rpc = rpc;
        self.child = Some(child);
        self.call("session.open", json!({"sessionId": self.session}))
            .await
            .unwrap();
    }
}

fn texts(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .filter(|event| event["event"]["type"] == "agent_message_chunk")
        .map(|event| event["event"]["text"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_muse_side_chat_runs_beside_its_parent() {
    let h = Harness::new().await;
    h.turn("main question").await;
    let parent_events = h
        .call(
            "session.events",
            json!({"sessionId":h.session,"afterSeq":0}),
        )
        .await
        .unwrap();
    assert!(parent_events.to_string().contains("PARENT ANSWER"));

    // Open with a first question: one native sideChat on the parent, the
    // side given the parent's model before it is asked anything.
    let opened = h
        .call(
            "session.side.open",
            json!({"sessionId": h.session, "prompt": "What is X?"}),
        )
        .await
        .unwrap();
    let side = opened["side"]["snapshot"]["sessionId"].clone();
    assert_ne!(side, h.session);
    assert_eq!(opened["side"]["parentSessionId"], h.session);
    assert!(opened["turnId"].is_string());
    let events = h.side_events(&side, 1).await;
    assert_eq!(texts(&events), ["SIDE ANSWER: What is X?"]);
    let chats = h.sent("session/sideChat");
    assert_eq!(chats.len(), 1);
    assert_eq!(chats[0]["params"]["sessionId"], PARENT);
    let models = h.sent("session/setModel");
    assert!(
        models.iter().any(|call| call["params"]["sessionId"] == SIDE
            && call["params"]["model"]["modelId"] == "fixture-model"),
        "{models:?}"
    );

    // A second question, then a stopped one interrupted on the side itself.
    let second = h
        .side_call("session.side.startTurn", &side, json!({"prompt": "And Y?"}))
        .await
        .unwrap()["turnId"]
        .clone();
    let events = h.side_events(&side, 2).await;
    assert_eq!(texts(&events)[1], "SIDE ANSWER: And Y?");
    let held = h
        .side_call(
            "session.side.startTurn",
            &side,
            json!({"prompt": "hold on"}),
        )
        .await
        .unwrap()["turnId"]
        .clone();
    assert_ne!(second, held);
    let cancelled = h
        .side_call("session.side.cancelTurn", &side, json!({"turnId": held}))
        .await
        .unwrap();
    assert_eq!(cancelled["cancelled"], true);
    let events = h.side_events(&side, 3).await;
    let ended: Vec<&Value> = events
        .iter()
        .filter(|event| event["event"]["type"] == "turn_completed")
        .collect();
    assert_eq!(ended[2]["turnId"], held);
    assert_eq!(ended[2]["event"]["status"], "cancelled");
    assert!(
        h.sent("turn/interrupt")
            .iter()
            .any(|call| call["params"]["sessionId"] == SIDE)
    );

    // The parent's transcript holds none of the side's words.
    let parent_events = h
        .call(
            "session.events",
            json!({"sessionId":h.session,"afterSeq":0}),
        )
        .await
        .unwrap();
    assert!(!parent_events.to_string().contains("SIDE ANSWER"));

    // Still current after a reload-shaped read; closing leaves its view.
    let current = h
        .call("session.side.current", json!({"sessionId": h.session}))
        .await
        .unwrap();
    assert_eq!(current["side"]["snapshot"]["sessionId"], side);
    let closed = h
        .side_call("session.side.close", &side, json!({}))
        .await
        .unwrap();
    assert_eq!(closed["closed"], true);
    assert!(
        h.sent("view/unsubscribe")
            .iter()
            .any(|call| call["params"]["sessionId"] == SIDE)
    );
    let current = h
        .call("session.side.current", json!({"sessionId": h.session}))
        .await
        .unwrap();
    assert!(current.get("side").is_none(), "{current}");
    assert_eq!(
        h.side_call("session.side.read", &side, json!({"afterSeq":0}))
            .await
            .unwrap()["side"]["retention"]["type"],
        "saved"
    );
    h.stop();
}

/// A kept Muse side survives an agentd restart: the same Synchord side
/// is found again, its transcript reads back, and asking again resumes
/// its native session on the new host (no carried history is injected,
/// and no second `session/sideChat` is opened). Deleting the parent
/// takes the kept side with it.
#[tokio::test]
async fn a_muse_side_is_kept_and_resumes_its_native_session() {
    let mut h = Harness::new().await;
    h.turn("main question").await;
    let opened = h
        .call(
            "session.side.open",
            json!({"sessionId": h.session, "prompt": "What is X?"}),
        )
        .await
        .unwrap();
    let side = opened["side"]["snapshot"]["sessionId"].clone();
    let events = h.side_events(&side, 1).await;
    assert_eq!(texts(&events), ["SIDE ANSWER: What is X?"]);
    assert_eq!(
        h.call("session.side.list", json!({"sessionId":h.session}))
            .await
            .unwrap()["sides"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    h.restart().await;
    let current = h
        .call("session.side.current", json!({"sessionId": h.session}))
        .await
        .unwrap();
    assert_eq!(current["side"]["snapshot"]["sessionId"], side);
    let read = h
        .side_call("session.side.read", &side, json!({"afterSeq": 0}))
        .await
        .unwrap();
    assert_eq!(
        texts(read["side"]["events"].as_array().unwrap()),
        ["SIDE ANSWER: What is X?"]
    );

    let second = h
        .side_call("session.side.startTurn", &side, json!({"prompt": "And Y?"}))
        .await
        .unwrap()["turnId"]
        .clone();
    assert!(second.is_string());
    let events = h.side_events(&side, 2).await;
    assert_eq!(texts(&events)[1], "SIDE ANSWER: And Y?");
    // The native side was resumed, not recreated, and the new question
    // was asked plainly on it.
    let resumes = h.sent("session/resume");
    assert!(
        resumes
            .iter()
            .any(|call| call["params"]["sessionId"] == SIDE),
        "{resumes:?}"
    );
    assert_eq!(h.sent("session/sideChat").len(), 1);
    let turns = h.sent("turn/start");
    let last = turns.last().unwrap();
    assert_eq!(last["params"]["sessionId"], SIDE);
    assert_eq!(
        last["params"]["input"][0]["text"], "And Y?",
        "a resumed side is asked without injected history"
    );

    assert!(
        h.call("session.delete", json!({"sessionId":h.session}))
            .await
            .unwrap_err()
            .contains("side conversations first")
    );
    h.side_call("session.side.delete", &side, json!({}))
        .await
        .unwrap();
    h.call("session.delete", json!({"sessionId": h.session}))
        .await
        .unwrap();
    assert!(
        h.call("session.side.list", json!({"sessionId":h.session}))
            .await
            .is_err()
    );
    h.stop();
}

/// The Agent-neutral memory read answered for Muse Code: it provides
/// no such summary (its MSP schemas name none), and says so plainly
/// rather than reading as empty.
#[tokio::test]
async fn memory_read_says_muse_provides_none() {
    let h = Harness::new().await;
    let read = h
        .call("session.memory.read", json!({"sessionId": h.session}))
        .await
        .unwrap();
    assert_eq!(read["memory"]["status"], "unsupported", "{read}");
    assert!(
        read["memory"]["reason"]
            .as_str()
            .unwrap()
            .contains("AGENTS.md"),
        "{read}"
    );
    h.stop();
}

#[tokio::test]
async fn an_explicitly_closed_muse_side_is_listed_and_reopens_its_same_native_session() {
    let h = Harness::new().await;
    let side = h
        .call(
            "session.side.open",
            json!({"sessionId":h.session,"prompt":"kept question"}),
        )
        .await
        .unwrap()["side"]["snapshot"]["sessionId"]
        .clone();
    h.side_events(&side, 1).await;
    h.side_call("session.side.close", &side, json!({}))
        .await
        .unwrap();
    assert_eq!(
        h.call("session.side.list", json!({"sessionId":h.session}))
            .await
            .unwrap()["sides"][0]["sessionId"],
        side
    );
    assert!(
        h.call("session.delete", json!({"sessionId":h.session}))
            .await
            .unwrap_err()
            .contains("side conversations first")
    );
    h.side_call("session.side.reopen", &side, json!({}))
        .await
        .unwrap();
    h.side_call(
        "session.side.startTurn",
        &side,
        json!({"prompt":"same side again"}),
    )
    .await
    .unwrap();
    let events = h.side_events(&side, 2).await;
    assert_eq!(texts(&events).len(), 2);
    assert_eq!(h.sent("session/sideChat").len(), 1);
    assert!(
        h.sent("session/resume")
            .iter()
            .any(|c| c["params"]["sessionId"] == SIDE)
    );
    h.side_call(
        "session.side.startTurn",
        &side,
        json!({"prompt":"hold this side"}),
    )
    .await
    .unwrap();
    h.side_call("session.side.close", &side, json!({}))
        .await
        .unwrap();
    assert!(
        h.sent("turn/interrupt")
            .iter()
            .any(|c| c["params"]["sessionId"] == SIDE)
    );
    let closed = h
        .side_call("session.side.read", &side, json!({}))
        .await
        .unwrap();
    assert!(
        closed["side"]["snapshot"]["turns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["status"] == "cancelled")
    );
    let deleted = h
        .side_call("session.side.delete", &side, json!({}))
        .await
        .unwrap();
    assert_eq!(deleted["deleted"], true);
    assert!(!deleted["retained"].as_array().unwrap().is_empty());
    h.call("session.delete", json!({"sessionId":h.session}))
        .await
        .unwrap();
    h.stop();
}

/// Muse has lost the saved side's native session (its store removed):
/// reopening and asking must say so plainly, never silently mint a
/// replacement native side under the same Synchord identity. The
/// Synchord transcript stays listed and readable, and explicit deletion
/// still removes it so the parent can be deleted.
#[tokio::test]
async fn a_muse_side_whose_native_session_is_gone_is_named_not_replaced() {
    let h = Harness::new_gone().await;
    let side = h
        .call(
            "session.side.open",
            json!({"sessionId":h.session,"prompt":"kept question"}),
        )
        .await
        .unwrap()["side"]["snapshot"]["sessionId"]
        .clone();
    h.side_events(&side, 1).await;
    h.side_call("session.side.close", &side, json!({}))
        .await
        .unwrap();
    assert_eq!(h.sent("session/sideChat").len(), 1);

    let reopened = h.side_call("session.side.reopen", &side, json!({})).await;
    let error = reopened.expect_err("reopening a side Muse lost must refuse");
    assert!(error.contains("no longer has"), "{error}");
    assert!(error.contains("retained"), "{error}");
    assert!(error.contains("no new"), "{error}");
    // No replacement was minted and the resume named the recorded side.
    assert_eq!(h.sent("session/sideChat").len(), 1);
    assert!(
        h.sent("session/resume")
            .iter()
            .any(|call| call["params"]["sessionId"] == SIDE),
        "{:?}",
        h.sent("session/resume")
    );

    // Asking without reopening fails the same way, still minting nothing.
    let asked = h
        .side_call(
            "session.side.startTurn",
            &side,
            json!({"prompt":"same side again"}),
        )
        .await;
    assert!(asked.is_err(), "{asked:?}");
    assert_eq!(h.sent("session/sideChat").len(), 1);

    // The saved transcript itself is untouched: listed and readable.
    assert_eq!(
        h.call("session.side.list", json!({"sessionId":h.session}))
            .await
            .unwrap()["sides"][0]["sessionId"],
        side
    );
    let read = h
        .side_call("session.side.read", &side, json!({"afterSeq": 0}))
        .await
        .unwrap();
    assert_eq!(
        texts(read["side"]["events"].as_array().unwrap()),
        ["SIDE ANSWER: kept question"]
    );

    let deleted = h
        .side_call("session.side.delete", &side, json!({}))
        .await
        .unwrap();
    assert_eq!(deleted["deleted"], true);
    h.call("session.delete", json!({"sessionId":h.session}))
        .await
        .unwrap();
    h.stop();
}
