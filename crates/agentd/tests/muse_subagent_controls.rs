//! Muse subagent controls through production dispatch (`task.pause`,
//! `task.resume`, `task.retry`, `task.stop`, `task.close` mapped onto
//! `subagent/interrupt`, `resume`, `reopen`, `stop`, `close`): an
//! interrupted child offers resume, a stopped one offers reopen, any
//! whose result is ready offers close, and closing withdraws the
//! child's controls, in every later view of the tasks as well. Shapes
//! as measured on 1.4.8; stand-in, no account.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

const CHILD: &str = "subagent-1";

/// Minimal MSP with one held subagent whose folds answer the owner's
/// verbs as 1.4.8 did: interrupt -> cancelled/interrupted, stop ->
/// cancelled/stopped, resume/reopen -> running, close -> accepted
/// with no fold in the live view. A later turn spawns a second child.
const FIXTURE: &str = r#"#!/usr/bin/env python3
import json, os, sys
if '--disable-shell' in sys.argv: sys.exit(0)
if '--version' in sys.argv[1:]:
    print('Muse Code 1.4.8 (stand-in)')
    sys.exit(0)
HOME = os.environ['HOME']
SESSION = 'muse-controls-fixture'
CHILD = 'subagent-1'
state = {'control': 'running', 'rev': 0, 'closed': False, 'turns': 0, 'result': None}
STATE_FILE = os.path.join(HOME, 'fixture-state.json')
if os.path.exists(STATE_FILE):
    try:
        state.update(json.load(open(STATE_FILE)))
    except ValueError:
        pass
def save():
    with open(STATE_FILE, 'w') as f:
        json.dump(state, f)
def send(v):
    sys.stdout.write(json.dumps(v) + '\n'); sys.stdout.flush()
def reply(q, result):
    send({'jsonrpc': '2.0', 'id': q['id'], 'result': result})
def reject(q, reason):
    send({'jsonrpc': '2.0', 'id': q['id'], 'error': {
        'code': -32030, 'message': f'rejected: {reason}',
        'data': {'kind': 'commandRejected', 'reason': reason}}})
def notify(method, **params):
    send({'jsonrpc': '2.0', 'method': method, 'params': dict(params, sessionId=SESSION)})
def item(control=None, result=None, child=CHILD, turn='muse-turn-1'):
    state['rev'] += 1
    it = {'itemId': 'subagent-parent-' + child, 'kind': 'subagent', 'status': 'inProgress',
          'revision': state['rev'], 'agentId': 'general-purpose', 'name': None,
          'objective': 'Hold a child turn', 'startedByTurnId': turn,
          'turnId': turn, 'tool': 'subagent_spawn',
          'subagentId': child, 'workflowRunId': child,
          'title': 'Subagent: Hold a child turn',
          'summary': 'Subagent running', 'detailState': 'shimmer',
          'grantedCapabilities': [{'kind': 'tool', 'name': 'bash'}],
          'controlStatus': control if control else state['control']}
    if result is not None:
        it['result'] = result
    return it
def fold(control, result=None):
    state['control'] = control
    state['result'] = result if control == 'resultReady' else None
    save()
    notify('item/updated', item=item(result=state['result']))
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
    elif m in ('session/start', 'session/resume'):
        reply(q, {'session': {'sessionId': SESSION, 'modelId': 'fixture-model',
                              'providerId': 'fixture',
                              'approvalMode': {'mode': 'allowAll'}}, 'viewCursor': 'v1'})
    elif m == 'model/list':
        reply(q, {'models': []})
    elif m == 'turn/start':
        state['turns'] += 1
        save()
        turn = 'muse-turn-%d' % state['turns']
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted', 'turnId': turn})
        notify('turn/started', turnId=turn)
        # Every turn re-folds the first child as the host last held it, as a
        # resumed host reports its record again; later turns add a second.
        notify('item/completed', item=item(result=state['result']))
        if state['turns'] > 1:
            notify('item/completed', item=item(control='running', child='subagent-2', turn=turn))
        notify('item/completed', item={'itemId': 'agent-%d' % state['turns'], 'kind': 'agentMessage',
              'status': 'completed', 'revision': 1, 'text': 'SPAWNED', 'turnId': turn})
        notify('turn/completed', turnId=turn, terminal='completed')
    elif m == 'subagent/interrupt':
        if state['control'] != 'running':
            reject(q, 'subagent_state_ineligible')
        else:
            reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})
            fold('resultReady', {'isError': False, 'errorKind': 'cancelled',
                 'summary': 'Child task cancelled: subagent attempt interrupted: Paused from Synchord'})
    elif m == 'subagent/stop':
        if state['control'] != 'running':
            reject(q, 'subagent_state_ineligible')
        else:
            reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})
            fold('resultReady', {'isError': False, 'errorKind': 'cancelled',
                 'summary': 'Child task cancelled: subagent attempt stopped: Stopped from Synchord'})
    elif m == 'subagent/resume':
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})
        fold('running')
    elif m == 'subagent/reopen':
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})
        fold('running')
    elif m == 'subagent/close':
        # As 1.4.8 measured: running or already closed refuses the same way.
        if state['control'] == 'running' or state['closed']:
            reject(q, 'subagent_state_ineligible')
        else:
            state['closed'] = True
            save()
            reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})
    elif 'id' in q:
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Option<Child>,
    rpc: RpcClient,
    session: Value,
    /// The journal's last event when the service last (re)opened the
    /// conversation: a view from before a restart is not this run's.
    since: u64,
}

impl Harness {
    async fn spawn_agentd(root: &std::path::Path) -> (Child, RpcClient) {
        let stand_in = root.join("muse");
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("SYNCHORD_STATE_DIR", root.join("state"))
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
        (child, rpc)
    }

    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let stand_in = root.path().join("muse");
        std::fs::write(&stand_in, FIXTURE).unwrap();
        std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (child, rpc) = Self::spawn_agentd(root.path()).await;
        let mut h = Self {
            root,
            child: Some(child),
            rpc,
            session: Value::Null,
            since: 0,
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

    async fn control(&self, method: &str) -> Value {
        self.call(method, json!({"sessionId": self.session, "taskId": CHILD}))
            .await
            .unwrap()
    }

    /// The child task as the latest live view holds it, once it shows
    /// `status` (and `flag`, when one is named): earlier folds of the
    /// same state word are not the one wanted.
    async fn task(&self, status: &str) -> Value {
        self.task_flag(status, None).await
    }

    async fn task_flag(&self, status: &str, flag: Option<&str>) -> Value {
        timeout(Duration::from_secs(10), async {
            loop {
                let events = self
                    .call(
                        "session.events",
                        json!({"sessionId":self.session,"afterSeq":0}),
                    )
                    .await
                    .unwrap();
                let latest = events["events"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .rev()
                    .filter(|event| event["seq"].as_u64().is_some_and(|seq| seq > self.since))
                    .find(|event| event["event"]["type"] == "tasks_changed");
                if let Some(event) = latest
                    && let Some(task) = event["event"]["tasks"]["items"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|task| task["id"] == CHILD)
                    && task["status"] == status
                    && flag.is_none_or(|flag| task[flag] == true)
                {
                    return task.clone();
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the child reaches the wanted state")
    }

    async fn last_seq(&self) -> u64 {
        let events = self
            .call(
                "session.events",
                json!({"sessionId":self.session,"afterSeq":0}),
            )
            .await
            .unwrap();
        events["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|event| event["seq"].as_u64())
            .max()
            .unwrap_or(0)
    }

    /// Every task of the latest live view of this run of the service,
    /// once that view holds `id`.
    async fn tasks_with(&self, id: &str) -> Vec<Value> {
        timeout(Duration::from_secs(10), async {
            loop {
                let events = self
                    .call(
                        "session.events",
                        json!({"sessionId":self.session,"afterSeq":0}),
                    )
                    .await
                    .unwrap();
                let latest = events["events"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .rev()
                    .filter(|event| event["seq"].as_u64().is_some_and(|seq| seq > self.since))
                    .find(|event| event["event"]["type"] == "tasks_changed");
                if let Some(items) =
                    latest.and_then(|event| event["event"]["tasks"]["items"].as_array())
                    && items.iter().any(|task| task["id"] == id)
                {
                    return items.clone();
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the latest view holds the task")
    }

    fn sent(&self, method: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|call| call["method"] == method)
            .collect()
    }

    /// Shut the whole service down, start another on the same state, and
    /// open the same conversation there: the restart the close must survive.
    async fn restart(mut self) -> Self {
        let _ = self.call("agentd.shutdown", json!({})).await;
        if let Some(mut child) = self.child.take() {
            let _ = timeout(Duration::from_secs(10), child.wait()).await;
        }
        let (child, rpc) = Self::spawn_agentd(self.root.path()).await;
        self.child = Some(child);
        self.rpc = rpc;
        let opened = self
            .call("session.open", json!({"sessionId": self.session}))
            .await
            .unwrap();
        assert_eq!(opened["snapshot"]["sessionId"], self.session, "{opened}");
        self.since = self.last_seq().await;
        self
    }

    /// Restart as a conversation closed before closes were kept would:
    /// Muse's own record still holds the close, Synchord's subagent
    /// record (which now keeps the ids) is gone.
    async fn restart_without_subagent_record(mut self) -> Self {
        let _ = self.call("agentd.shutdown", json!({})).await;
        if let Some(mut child) = self.child.take() {
            let _ = timeout(Duration::from_secs(10), child.wait()).await;
        }
        let views = self.root.path().join("state").join("subagent-views");
        if views.is_dir() {
            for entry in std::fs::read_dir(&views).unwrap() {
                let _ = std::fs::remove_file(entry.unwrap().path());
            }
        }
        let (child, rpc) = Self::spawn_agentd(self.root.path()).await;
        self.child = Some(child);
        self.rpc = rpc;
        let opened = self
            .call("session.open", json!({"sessionId": self.session}))
            .await
            .unwrap();
        assert_eq!(opened["snapshot"]["sessionId"], self.session, "{opened}");
        self.since = self.last_seq().await;
        self
    }

    fn stop(mut self) {
        drop(self.child.take());
    }
}

#[tokio::test]
async fn subagent_interrupt_resume_stop_reopen_close() {
    let h = Harness::new().await;
    h.call(
        "turn.start",
        json!({"sessionId":h.session,"prompt":"spawn one held subagent"}),
    )
    .await
    .unwrap();
    let running = h.task("running").await;
    assert_eq!(running["kind"], "subagent");
    assert_eq!(running["pausable"], true);
    assert!(running.get("closable").is_none(), "{running}");

    // Interrupt: the child yields, cancelled, resumable -- not reopenable.
    assert_eq!(h.control("task.pause").await["accepted"], true);
    assert_eq!(h.sent("subagent/interrupt").len(), 1);
    let held = h.task_flag("cancelled", Some("resumable")).await;
    assert_eq!(held["resumable"], true);
    assert!(held.get("retryable").is_none(), "{held}");
    assert_eq!(held["closable"], true);

    // Resume where it yielded; stop; reopen as a new attempt.
    assert_eq!(h.control("task.resume").await["accepted"], true);
    assert_eq!(h.sent("subagent/resume").len(), 1);
    h.task("running").await;
    assert_eq!(h.control("task.stop").await["accepted"], true);
    let stopped = h.task_flag("cancelled", Some("retryable")).await;
    assert_eq!(stopped["retryable"], true);
    assert!(stopped.get("resumable").is_none(), "{stopped}");
    assert_eq!(h.control("task.retry").await["accepted"], true);
    assert_eq!(h.sent("subagent/reopen").len(), 1);
    h.task("running").await;

    // Stop again and close for good: accepted once, controls withdrawn.
    assert_eq!(h.control("task.stop").await["accepted"], true);
    h.task("cancelled").await;
    assert_eq!(h.control("task.close").await["accepted"], true);
    assert_eq!(h.sent("subagent/close").len(), 1);
    let closed = h.task("cancelled").await;
    // The close republishes the task without its controls; the wanted
    // fold is the one the close itself emitted.
    let events = h
        .call(
            "session.events",
            json!({"sessionId":h.session,"afterSeq":0}),
        )
        .await
        .unwrap();
    let last = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|event| event["event"]["type"] == "tasks_changed")
        .unwrap();
    let task = last["event"]["tasks"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["id"] == CHILD)
        .unwrap();
    assert!(task.get("closable").is_none(), "{task}");
    assert_ne!(task.get("acceptsMessages"), Some(&json!(true)));
    let _ = closed;
    assert_eq!(h.control("task.close").await["accepted"], false);

    // The conversation goes on: a later turn spawns another child and
    // the tasks are published again from every child's last fold. The
    // closed child stays without its controls there too.
    h.call(
        "turn.start",
        json!({"sessionId":h.session,"prompt":"spawn another subagent"}),
    )
    .await
    .unwrap();
    let items = h.tasks_with("subagent-2").await;
    let task = items.iter().find(|task| task["id"] == CHILD).unwrap();
    assert_eq!(task["status"], "cancelled");
    for flag in ["closable", "retryable", "resumable", "pausable"] {
        assert!(task.get(flag).is_none(), "{flag}: {task}");
    }
    assert_ne!(task.get("acceptsMessages"), Some(&json!(true)));
    h.stop();
}

/// A closed child stays closed when the whole service restarts: its ids
/// ride the session's own subagent record, so the reopened conversation
/// offers none of its controls again -- however often the resumed host
/// re-folds it -- and a second close is neither offered nor sent.
#[tokio::test]
async fn a_closed_subagent_stays_closed_after_a_service_restart() {
    let h = Harness::new().await;
    h.call(
        "turn.start",
        json!({"sessionId":h.session,"prompt":"spawn one held subagent"}),
    )
    .await
    .unwrap();
    h.task("running").await;
    assert_eq!(h.control("task.stop").await["accepted"], true);
    h.task_flag("cancelled", Some("retryable")).await;
    assert_eq!(h.control("task.close").await["accepted"], true);
    assert_eq!(h.sent("subagent/close").len(), 1);

    let h = h.restart().await;
    // The resumed host re-folds the child on its next turn, as its record
    // still holds it result-ready: the close must already be restored.
    h.call(
        "turn.start",
        json!({"sessionId":h.session,"prompt":"spawn another subagent"}),
    )
    .await
    .unwrap();
    let items = h.tasks_with("subagent-2").await;
    let task = items.iter().find(|task| task["id"] == CHILD).unwrap();
    assert_eq!(task["status"], "cancelled", "{task}");
    for flag in ["closable", "retryable", "resumable", "pausable"] {
        assert!(task.get(flag).is_none(), "{flag}: {task}");
    }
    assert_ne!(task.get("acceptsMessages"), Some(&json!(true)));
    // No second close is offered, sent, or messaged past the gate.
    assert_eq!(h.control("task.close").await["accepted"], false);
    assert_eq!(h.control("task.pause").await["accepted"], false);
    assert_eq!(h.control("task.resume").await["accepted"], false);
    assert_eq!(h.control("task.retry").await["accepted"], false);
    assert!(
        h.call(
            "task.message",
            json!({"sessionId":h.session,"taskId":CHILD,"prompt":"run again"}),
        )
        .await
        .is_err()
    );
    assert_eq!(h.sent("subagent/close").len(), 1);
    assert!(h.sent("subagent/followupTask").is_empty());
    assert!(h.sent("subagent/sendMessage").is_empty());

    // Closed before closes were kept (no ids in Synchord's record):
    // Close is offered once more, Muse refuses the second close as
    // measured, and the gate is kept from then on without an error.
    let h = h.restart_without_subagent_record().await;
    h.call(
        "turn.start",
        json!({"sessionId":h.session,"prompt":"spawn another subagent"}),
    )
    .await
    .unwrap();
    let items = h.tasks_with("subagent-2").await;
    let offered = items.iter().find(|task| task["id"] == CHILD).unwrap();
    assert_eq!(offered["closable"], true, "{offered}");
    assert_eq!(h.control("task.close").await["accepted"], true);
    assert_eq!(h.sent("subagent/close").len(), 2);
    let items = h.tasks_with("subagent-2").await;
    let task = items.iter().find(|task| task["id"] == CHILD).unwrap();
    for flag in ["closable", "retryable", "resumable", "pausable"] {
        assert!(task.get(flag).is_none(), "{flag}: {task}");
    }
    assert_eq!(h.control("task.close").await["accepted"], false);
    assert_eq!(h.sent("subagent/close").len(), 2);
    h.stop();
}
