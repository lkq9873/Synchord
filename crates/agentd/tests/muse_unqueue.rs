//! Withdrawing a message Muse Code queued but has not started
//! (`turn/unqueue`, measured raw on 1.4.24 with the echo provider: a
//! second `turn/start` behind a running one answers `disposition:
//! queued`, `turn/unqueue` is accepted, `turn/unqueued` names the
//! queueing command, and the message never runs). Through the service: a
//! turn Muse queued is withdrawn with `turn/unqueue`, never with the
//! interrupt a running turn takes, and settles cancelled. Synchord's own
//! durable queue stays the master for messages not yet handed over
//! (`turn.enqueue`/`turn.unqueue` in `main.rs`); this covers the hand-over
//! itself. A stand-in host; no account use.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const FIXTURE: &str = r#"#!/usr/bin/env python3
import json, os, sys
if '--disable-shell' in sys.argv: sys.exit(0)
if '--version' in sys.argv[1:]:
    print('Muse Code 1.4.24 (stand-in)')
    sys.exit(0)
HOME = os.environ['HOME']
def send(v):
    sys.stdout.write(json.dumps(v) + '\n'); sys.stdout.flush()
def reply(q, result):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': result})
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
        reply(q, {'schema': {'version': 1}, 'serverInfo': {'name': 'muse', 'version': '1.4.24'}})
    elif m == 'session/start':
        reply(q, {'session': {'sessionId': 'muse-unqueue-1', 'modelId': 'fixture-model',
                              'providerId': 'fixture',
                              'approvalMode': {'mode': 'allowAll'}},
                  'viewCursor': 'v:1'})
    elif m == 'turn/start':
        # Busy with work of its own: the message queues, minting its id.
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted',
                  'disposition': 'queued', 'startedNewTurn': False,
                  'turnId': 'queued-turn-1'})
    elif m == 'turn/unqueue':
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted',
                  'turnId': p.get('turnId')})
        send({'jsonrpc': '2.0', 'method': 'turn/unqueued',
              'params': {'sessionId': 'muse-unqueue-1',
                         'commandId': QUEUEING_COMMAND}})
    elif 'id' in q:
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    rpc: RpcClient,
    session: Value,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let stand_in = root.path().join("muse");
        // The queueing command id the withdrawal note names: the stand-in
        // learns it from the recorded call, so it is patched in below.
        std::fs::write(
            &stand_in,
            FIXTURE.replace("QUEUEING_COMMAND", "'queued-by'"),
        )
        .unwrap();
        std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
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
        let mut harness = Self {
            root,
            child,
            rpc,
            session: Value::Null,
        };
        let created = harness
            .call(
                "session.create",
                json!({"agent": "muse", "workspacePath": harness.root.path(), "transport": "msp"}),
            )
            .await
            .unwrap();
        harness.session = created["snapshot"]["sessionId"].clone();
        harness
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(20), self.rpc.call(method, params))
            .await
            .unwrap()
            .map_err(|error| error.to_string())
    }

    fn sent(&self, method: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|call| call["method"] == method)
            .collect()
    }

    async fn stop(mut self) {
        let _ = self.call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_muse_queued_is_withdrawn_not_interrupted() {
    let harness = Harness::new().await;
    // Handed to Muse while it is busy: accepted as queued, not started.
    let started = harness
        .call(
            "turn.start",
            json!({"sessionId": harness.session, "prompt": "Say FIRST."}),
        )
        .await
        .unwrap();
    assert_eq!(started["turnId"], "queued-turn-1");
    // Stopping the queued turn withdraws it in Muse.
    let cancelled = harness
        .call(
            "turn.cancel",
            json!({"sessionId": harness.session, "turnId": "queued-turn-1"}),
        )
        .await
        .unwrap();
    assert_eq!(cancelled["cancelled"], json!(true));
    let unqueues = harness.sent("turn/unqueue");
    assert_eq!(unqueues.len(), 1, "{unqueues:?}");
    assert_eq!(unqueues[0]["params"]["turnId"], "queued-turn-1");
    assert!(
        harness.sent("turn/interrupt").is_empty(),
        "a queued turn takes no interrupt"
    );
    // Settled in Synchord as a cancelled turn that never ran.
    let mut settled = false;
    for _ in 0..50 {
        let snapshot = harness
            .call("session.snapshot", json!({"sessionId": harness.session}))
            .await
            .unwrap();
        let turns = snapshot["turns"].as_array().unwrap();
        if turns
            .iter()
            .any(|turn| turn["status"] == "cancelled" && turn["turnId"] == "queued-turn-1")
        {
            settled = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(settled, "the withdrawn turn settles cancelled");
    harness.stop().await;
}
