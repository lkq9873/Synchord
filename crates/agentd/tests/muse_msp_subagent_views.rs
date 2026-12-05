//! Muse Code child conversations through production dispatch. An owned
//! `muse serve` stand-in writes the parent's session record the way 1.4.4
//! does (each child a stream inside it); `session.subagents.list/read`
//! then show the child's own words, live and dormant. No model.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

const NATIVE: &str = "muse-child-parent";
const CHILD: &str = "muse-child-stream";

/// Minimal MSP: the handshake, one native session, and turns that write the
/// parent's session record under this host's Muse home.
const FIXTURE: &str = r#"#!/usr/bin/env python3
import json, os, sys, time
# Synchord asks for a conversation's title in a Muse host of its own, started
# with --disable-shell (muse_title.rs); this stand-in serves conversations.
if '--disable-shell' in sys.argv: sys.exit(0)
HOME = os.environ['HOME']
NATIVE = 'muse-child-parent'
CHILD = 'muse-child-stream'
AT = 1791631407000000
seq = [0]
def record(stream, ptype, payload):
    seq[0] += 1
    return {'schema_version': 1, 'id': f'r{seq[0]}', 'stream': {'kind': 'session', 'id': stream},
            'sequence': seq[0], 'recorded_at': AT + seq[0] * 1000, 'record_type': 'event',
            'durability': 'durable', 'payload_type': ptype, 'payload_schema_version': 1,
            'payload': payload}
def control(stream, kind, subagent, **fields):
    return record(stream, f'subagent.control.{kind}',
                  {'kind': 'subagent_control', 'record': {'subagent_id': subagent, **fields}})
def event(stream, kind, **fields):
    return record(stream, 'runtime.session', {'event': {'kind': kind, **fields}})
def write_record(kind):
    lines = [control(NATIVE, 'spawn_accepted', 'subagent-1', agent_path='main/worker/1',
                     role='worker', objective='Reply PEAR', parent_session_id=NATIVE, depth=1),
             control(NATIVE, 'start_attested', 'subagent-1', subagent_session_id=CHILD),
             control(NATIVE, 'status_updated', 'subagent-1', control_status='running'),
             event(CHILD, 'started', prompt='Role: worker\nObjective: Reply PEAR'),
             event(CHILD, 'assistant_message_committed', message_id='m1', text='Working on it'),
             event(CHILD, 'assistant_tool_calls_committed', tool_calls=[
                 {'name': 'bash', 'call_id': 'call-1',
                  'args': '{"command":"sleep 1","description":"Run sleep"}'}]),
             event(CHILD, 'tool_result_batch_committed',
                   results=[{'tool_call_id': 'call-1', 'text': 'slept'}]),
             event(NATIVE, 'inbox_item_queued',
                   source={'source': 'subagent_input', 'subagent_id': 'subagent-1',
                           'parent_session_id': NATIVE, 'command_id': 'note-1',
                           'input_kind': 'send_message'}, body='Also say PLUM'),
             event(CHILD, 'assistant_message_committed', message_id='m2', text='PEAR')]
    if kind == 'bad':
        lines.append(event(CHILD, 'goal_usage_attribution',
                           record={'owner': {'owner_id': 'subagent-9', 'session_id': CHILD}}))
    else:
        lines.append(control(NATIVE, 'result_ready', 'subagent-1', error_kind=None))
    if kind == 'nested':
        lines += [control(CHILD, 'spawn_accepted', 'subagent-2', role='helper',
                          objective='Help out', parent_session_id=CHILD),
                  control(CHILD, 'start_attested', 'subagent-2',
                          subagent_session_id='muse-grandchild-stream'),
                  event('muse-grandchild-stream', 'started', prompt='Help out'),
                  event('muse-grandchild-stream', 'assistant_message_committed',
                        message_id='g1', text='Helped')]
    path = os.path.join(HOME, '.local/share/muse/sessions/2026/10/10', NATIVE, 'session.jsonl')
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, 'w') as handle:
        handle.write('\n'.join(json.dumps(line) for line in lines))
if len(sys.argv) > 1 and sys.argv[1] == '--version':
    print('muse version 1.4.4 (stand-in)')
    sys.exit(0)
def send(v):
    sys.stdout.write(json.dumps(v) + '\n'); sys.stdout.flush()
def reply(q, result):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': result})
turns = [0]
for line in sys.stdin:
    try:
        q = json.loads(line)
    except ValueError:
        continue
    if 'method' not in q:
        continue
    m, p = q['method'], q.get('params', {})
    if m == 'initialize':
        reply(q, {'schema': {'version': 1}, 'serverInfo': {'name': 'muse', 'version': '1.4.4'}})
    elif m == 'session/start':
        reply(q, {'session': {'sessionId': NATIVE, 'modelId': 'fixture', 'providerId': 'fixture',
                              'approvalMode': {'mode': 'allowAll'}}, 'viewCursor': 'v:0'})
    elif m == 'model/list':
        reply(q, {'models': []})
    elif m == 'turn/start':
        turns[0] += 1
        turn = f'muse-turn-{turns[0]}'
        text = ''.join(part.get('text', '') for part in p.get('input', []))
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted', 'turnId': turn})
        send({'jsonrpc': '2.0', 'method': 'turn/started',
              'params': {'turnId': turn, 'commandId': turn}})
        if 'item only' in text:
            send({'jsonrpc': '2.0', 'method': 'item/started',
                  'params': {'item': {
                      'itemId': 'subagent-item-1', 'kind': 'subagent', 'status': 'inProgress',
                      'controlStatus': 'running', 'revision': 1, 'turnId': turn,
                      'subagentId': 'subagent-1', 'childSessionId': CHILD,
                      'agentPath': 'main/worker/1', 'depth': 1,
                      'fallbackText': 'Subagent: worker: Reply PEAR', 'role': 'worker',
                      'objective': 'Reply PEAR'}}})
        if 'spawn' in text or 'bad' in text or 'nested' in text:
            write_record('bad' if 'bad' in text else ('nested' if 'nested' in text else 'done'))
        send({'jsonrpc': '2.0', 'method': 'item/completed',
              'params': {'item': {
                  'itemId': f'agent-{turn}', 'kind': 'agentMessage', 'status': 'completed',
                  'revision': 1, 'text': 'Done.', 'turnId': turn}}})
        send({'jsonrpc': '2.0', 'method': 'turn/completed',
              'params': {'turnId': turn, 'terminal': 'completed'}})
    elif 'id' in q:
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Option<Child>,
    rpc: RpcClient,
    session: Value,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        Self::start(root, true).await
    }

    async fn start(root: tempfile::TempDir, with_fixture: bool) -> Self {
        let stand_in = root.path().join("muse");
        std::fs::write(&stand_in, FIXTURE).unwrap();
        std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"));
        if with_fixture {
            command.env("SYNCHORD_MUSE_PATH", &stand_in);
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
            child: Some(child),
            rpc,
            session: Value::Null,
        };
        if with_fixture {
            let created = h
                .call(
                    "session.create",
                    json!({"agent":"muse","workspacePath":h.root.path(),"transport":"msp"}),
                )
                .await
                .unwrap();
            h.session = created["snapshot"]["sessionId"].clone();
        } else {
            let sessions = h.call("session.list", json!({})).await.unwrap();
            h.session = sessions["sessions"][0]["sessionId"].clone();
        }
        h
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(20), self.rpc.call(method, params))
            .await
            .unwrap()
            .map_err(|error| error.to_string())
    }

    async fn turn(&self, prompt: &str) -> Value {
        let turn = self
            .call(
                "turn.start",
                json!({"sessionId":self.session,"prompt":prompt}),
            )
            .await
            .unwrap();
        let turn_id = turn["turnId"].clone();
        timeout(Duration::from_secs(10), async {
            loop {
                let events = self
                    .call(
                        "session.events",
                        json!({"sessionId":self.session,"afterSeq":0}),
                    )
                    .await
                    .unwrap();
                let done = events["events"].as_array().unwrap().iter().any(|event| {
                    event["event"]["type"] == "turn_completed" && event["turnId"] == turn_id
                });
                if done {
                    return;
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        self.call(
            "session.events",
            json!({"sessionId":self.session,"afterSeq":0}),
        )
        .await
        .unwrap()
    }

    /// Stop the daemon but keep its state dir, for the dormant half.
    fn stop(mut self) -> tempfile::TempDir {
        drop(self.child.take());
        self.root
    }
}

#[tokio::test]
async fn a_muse_child_reads_live_and_dormant() {
    let h = Harness::new().await;
    // A subagent the record does not have is a native gap, not an empty list.
    h.turn("Show the item only, without writing any record")
        .await;
    let gap = h
        .call("session.subagents.list", json!({"sessionId":h.session}))
        .await
        .unwrap_err();
    assert!(gap.contains("kept no record"), "{gap}");

    h.turn("Now spawn the recorded child").await;
    let list = h
        .call("session.subagents.list", json!({"sessionId":h.session}))
        .await
        .unwrap();
    assert_eq!(list["subagents"].as_array().unwrap().len(), 1);
    let child = &list["subagents"][0];
    assert_eq!(child["id"], "subagent-1");
    assert_eq!(child["parentId"], NATIVE);
    assert_eq!(child["name"], "worker: Reply PEAR");
    assert_eq!(child["agentPath"], "main/worker/1");
    assert_eq!(child["taskId"], "subagent-1");
    assert_eq!(child["status"], "idle");
    assert_eq!(child["lastMessage"]["text"], "PEAR");

    let read = h
        .call(
            "session.subagents.read",
            json!({"sessionId":h.session,"subagentId":"subagent-1"}),
        )
        .await
        .unwrap();
    let texts: Vec<&str> = read["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        texts,
        [
            "Role: worker\nObjective: Reply PEAR",
            "Working on it",
            "bash: Run sleep",
            "slept",
            "Also say PLUM",
            "PEAR",
        ]
    );
    assert_eq!(read["itemsOmitted"], false);
    assert!(
        read["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["turnId"] == CHILD)
    );
    assert!(
        h.call(
            "session.subagents.read",
            json!({"sessionId":h.session,"subagentId":"subagent-9"}),
        )
        .await
        .is_err()
    );

    // The parent transcript keeps none of the child's words.
    let events = h
        .call(
            "session.events",
            json!({"sessionId":h.session,"afterSeq":0}),
        )
        .await
        .unwrap();
    let transcript = events.to_string();
    assert!(!transcript.contains("Working on it"), "{transcript}");
    assert!(!transcript.contains("Also say PLUM"), "{transcript}");

    // Dormant: still readable, never live.
    let root = h.stop();
    let h = Harness::start(root, false).await;
    let sessions = h.call("session.list", json!({})).await.unwrap();
    assert_eq!(sessions["sessions"][0]["live"], false);
    let read = h
        .call(
            "session.subagents.read",
            json!({"sessionId":h.session,"subagentId":"subagent-1"}),
        )
        .await
        .unwrap();
    assert_eq!(read["items"].as_array().unwrap().len(), 6);

    // Deleting the conversation drops its retained views.
    h.call("session.delete", json!({"sessionId":h.session}))
        .await
        .unwrap();
    assert!(
        h.call("session.subagents.list", json!({"sessionId":h.session}),)
            .await
            .is_err()
    );
    assert!(
        std::fs::read_dir(h.root.path().join("state/subagent-views"))
            .unwrap()
            .next()
            .is_none()
    );
}

#[tokio::test]
async fn mismatched_and_nested_records_behave() {
    let h = Harness::new().await;
    h.turn("Spawn the bad child").await;
    h.call("session.subagents.list", json!({"sessionId":h.session}))
        .await
        .unwrap();
    let read = h
        .call(
            "session.subagents.read",
            json!({"sessionId":h.session,"subagentId":"subagent-1"}),
        )
        .await
        .unwrap();
    assert!(read["items"].as_array().unwrap().is_empty());
    assert_eq!(read["itemsOmitted"], true);
    assert!(
        read["subagent"]["lastMessageUnavailableReason"]
            .as_str()
            .unwrap()
            .contains("disagree")
    );

    let h2 = Harness::new().await;
    h2.turn("Spawn the nested child").await;
    let list = h2
        .call("session.subagents.list", json!({"sessionId":h2.session}))
        .await
        .unwrap();
    assert_eq!(list["subagents"].as_array().unwrap().len(), 2);
    let nested = list["subagents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|child| child["id"] == "subagent-2")
        .unwrap();
    assert_eq!(nested["parentId"], "subagent-1");
    let read = h2
        .call(
            "session.subagents.read",
            json!({"sessionId":h2.session,"subagentId":"subagent-2"}),
        )
        .await
        .unwrap();
    assert!(read.to_string().contains("Helped"), "{}", read.to_string());
}
