//! Muse Code's permission profiles through production dispatch
//! (`session.setConfigOption` with `permission_profile`): the catalog the
//! host served at launch becomes a live setting beside the approval mode,
//! a change mid-dialog applies to the running session, unknown and
//! unoffered rows are refused without reaching the host, and a session's
//! side inherits the parent's profile. A 1.4.8 stand-in; no account use.
//! The live write refusal was measured separately on the real binary.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const PARENT: &str = "muse-profile-parent";
const SIDE: &str = "muse-profile-side";

const FIXTURE: &str = r#"#!/usr/bin/env python3
import json, os, sys
if '--disable-shell' in sys.argv: sys.exit(0)
if '--version' in sys.argv[1:]:
    print('Muse Code 1.4.8 (stand-in)')
    sys.exit(0)
HOME = os.environ['HOME']
PARENT = 'muse-profile-parent'
SIDE = 'muse-profile-side'
PROFILES = [
  {'profileId': ':read-only', 'label': 'Read only', 'description': 'Read files and run read-only commands.', 'available': True, 'reviewerAuthority': 'human'},
  {'profileId': ':ask-me', 'label': 'Ask me', 'description': 'Ask before mutating actions.', 'available': True, 'reviewerAuthority': 'human'},
  {'profileId': ':auto-review', 'label': 'Auto-review', 'description': 'An automatic reviewer decides.', 'available': True, 'reviewerAuthority': 'autoReview'},
  {'profileId': ':unrestricted', 'label': 'Unrestricted', 'description': 'Act without approval friction.', 'available': True, 'reviewerAuthority': 'none'},
  {'profileId': ':legacy', 'label': 'Legacy', 'description': 'Not offered here.', 'available': False, 'reviewerAuthority': 'human'},
]
current = {PARENT: ':auto-review', SIDE: ':auto-review'}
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
                              'approvalMode': {'mode': 'allowAll'},
                              'permissionState': {'profileId': ':auto-review'}},
                  'viewCursor': 'v:parent'})
    elif m == 'model/list':
        reply(q, {'models': []})
    elif m == 'permissionProfile/list':
        reply(q, {'profiles': PROFILES})
    elif m == 'session/setPermissionProfile':
        row = next((r for r in PROFILES if r['profileId'] == p.get('profileId')), None)
        if row is None or not row['available']:
            send({'jsonrpc': '2.0', 'id': q['id'], 'error': {
                'code': -32030, 'message': 'rejected: permission_profile_unavailable',
                'data': {'kind': 'commandRejected', 'reason': 'permission_profile_unavailable'}}})
        else:
            current[p.get('sessionId')] = p.get('profileId')
            reply(q, {'commandId': p.get('commandId'), 'status': 'accepted',
                      'permissionState': {'profileId': p.get('profileId')}})
    elif m == 'session/sideChat':
        reply(q, {'session': {'sessionId': SIDE, 'modelId': 'muse-wonder-1.0',
                              'sideFrom': {'sessionId': PARENT,
                                           'commandId': p.get('commandId'),
                                           'cutCursor': 'session:parent:turn:1'}},
                  'history': {'mode': 'inline', 'items': [], 'snapshot': None},
                  'pendingRequests': [], 'viewCursor': 'v:side'})
    elif m == 'turn/start':
        session = p.get('sessionId')
        turn = 'turn-side-1' if session == SIDE else 'turn-parent-1'
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted', 'turnId': turn})
        notify('turn/started', session, turnId=turn)
        notify('item/completed', session, item={
            'itemId': 'agent-' + turn, 'kind': 'agentMessage', 'status': 'completed',
            'revision': 1, 'text': 'ANSWER', 'turnId': turn})
        notify('turn/completed', session, turnId=turn, terminal='completed')
    elif 'id' in q:
        reply(q, {'commandId': p.get('commandId'), 'status': 'accepted'})
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Option<Child>,
    rpc: RpcClient,
    session: Value,
    created_options: Vec<Value>,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let stand_in = root.path().join("muse");
        std::fs::write(&stand_in, FIXTURE).unwrap();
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
            created_options: Vec::new(),
        };
        let created = h
            .call(
                "session.create",
                json!({"agent":"muse","workspacePath":h.root.path(),"transport":"msp"}),
            )
            .await
            .unwrap();
        h.session = created["snapshot"]["sessionId"].clone();
        h.created_options = created["snapshot"]["configOptions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        h
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(20), self.rpc.call(method, params))
            .await
            .unwrap()
            .map_err(|error| error.to_string())
    }

    /// The settings the created snapshot already carries: publishing
    /// them is part of launch, not something to wait for.
    fn options(&self) -> Vec<Value> {
        self.created_options.clone()
    }

    async fn set_profile(&self, value: &str) -> Result<Value, String> {
        self.call(
            "session.setConfigOption",
            json!({"sessionId": self.session, "configId": "permission_profile", "value": value}),
        )
        .await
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

    fn current_profile(options: &[Value]) -> String {
        options
            .iter()
            .find(|option| option["id"] == "permission_profile")
            .map(|option| option["currentValue"].as_str().unwrap().to_owned())
            .expect("profile option present")
    }

    fn stop(mut self) {
        drop(self.child.take());
    }
}

#[tokio::test]
async fn a_permission_profile_changes_live_and_bounds_the_side() {
    let h = Harness::new().await;
    let options = h.options();
    let profile = options
        .iter()
        .find(|option| option["id"] == "permission_profile")
        .expect("the catalog becomes a setting");
    assert_eq!(profile["currentValue"], ":auto-review");
    assert_eq!(profile["changeBehavior"], "live");
    let choices: Vec<String> = profile["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|choice| choice["value"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        choices,
        [":read-only", ":ask-me", ":auto-review", ":unrestricted"]
    );

    // Changed mid-dialog, on the running session: accepted once, shown
    // as committed, and the approval mode control is untouched.
    let changed = h.set_profile(":read-only").await.unwrap();
    assert_eq!(
        Harness::current_profile(changed["configOptions"].as_array().unwrap()),
        ":read-only"
    );
    let sent = h.sent("session/setPermissionProfile");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["sessionId"], PARENT);
    assert_eq!(sent[0]["params"]["profileId"], ":read-only");
    let options = h.options();
    assert!(
        options
            .iter()
            .any(|option| option["id"] == "permission_mode")
    );

    // Unknown and unoffered rows are refused here, never sent on.
    assert!(h.set_profile(":plan").await.is_err());
    assert!(h.set_profile(":legacy").await.is_err());
    assert_eq!(h.sent("session/setPermissionProfile").len(), 1);

    // The side opened now is given the parent's current profile.
    let opened = h
        .call(
            "session.side.open",
            json!({"sessionId": h.session, "prompt": "Side question?"}),
        )
        .await
        .unwrap();
    assert!(opened["turnId"].is_string());
    let profiles = h.sent("session/setPermissionProfile");
    assert!(
        profiles
            .iter()
            .any(|call| call["params"]["sessionId"] == SIDE
                && call["params"]["profileId"] == ":read-only"),
        "{profiles:?}"
    );
    h.stop();
}
