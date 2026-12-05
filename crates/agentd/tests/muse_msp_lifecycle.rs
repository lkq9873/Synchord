//! Exercise the real MSP adapter with an isolated stdio host. No account or
//! model request is used. Fields follow the published MSP retry/terminal schema.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, connect_rpc};
use tokio::process::{Child, Command};

const FIXTURE: &str = r#"#!/usr/bin/python3
import sys,json,os
# Synchord asks for a conversation's title in a Muse host of its own, started
# with --disable-shell (muse_title.rs); this stand-in serves conversations.
if '--disable-shell' in sys.argv: sys.exit(0)
if '--version' in sys.argv: print('1.0.3');sys.exit(0)
scenario=os.environ['FIXTURE_SCENARIO'];native='fixture-session';turn=None;starts=0

def send(v):print(json.dumps(v),flush=True)
def reply(q,v):send({'jsonrpc':'2.0','id':q['id'],'result':v})
def notify(m,p):send({'jsonrpc':'2.0','method':m,'params':p})
def orphans():
 try:ot=open(os.environ['HOME']+'/orphan-turn').read()
 except:ot='orphan-turn'
 ap={'approvalId':'approval-9','turnId':ot,'toolName':'shell','currentRequirementId':{'approvalId':'approval-9','sourceIndex':0},'availableChoices':[{'choiceId':'allow','label':'Allow','decision':'approved'},{'choiceId':'deny','label':'Deny','decision':'denied'}]}
 uq={'userInputId':'input-9','sessionId':native,'turnId':ot,'questions':[{'id':'style','header':'Style','question':'Which style?','options':[{'label':'A'},{'label':'B'}],'selection':{'mode':'single'}}]}
 return ap,uq
def complete(terminal):notify('turn/completed',{'sessionId':native,'turnId':turn,'terminal':terminal,'error':{'kind':'modelError','message':'HTTP 503 service unavailable','retryable':True},'reason':'model task failed'})
for line in sys.stdin:
 q=json.loads(line);m=q.get('method');p=q.get('params',{})
 if 'HOME' in os.environ:
  open(os.environ['HOME']+'/calls.jsonl','a').write(json.dumps({'method':m,'params':p})+'\n')
 if m=='initialize':reply(q,{'schema':{'version':1},'serverInfo':{'version':'1.0.3'}})
 elif m=='session/start':
  if scenario=='model-drift':
   open(os.environ['HOME']+'/start-model','w').write(p.get('modelId') or 'fixture-a')
   reply(q,{'session':{'sessionId':native,'modelId':p.get('modelId') or 'fixture-a','approvalMode':{'mode':'promptUnmatched'}},'viewCursor':'v1'})
  elif scenario=='settings-restore':
   st={'model':p.get('modelId') or 'fixture-a','approval':'promptUnmatched'}
   json.dump(st,open(os.environ['HOME']+'/msp-settings.json','w'))
   reply(q,{'session':{'sessionId':native,'modelId':st['model'],'approvalMode':{'mode':'promptUnmatched'}}})
  else:reply(q,{'session':{'sessionId':native,'modelId':'fixture','approvalMode':{'mode':'promptUnmatched'}}})
 elif m=='session/resume':
  # As 1.4.4 answers it (measured 2026-10-11): the model and approval the
  # earlier commands left, and no standing effort.
  if scenario=='settings-restore':
   st=json.load(open(os.environ['HOME']+'/msp-settings.json'))
   reply(q,{'session':{'sessionId':native,'modelId':st['model'],'approvalMode':{'mode':st['approval']}},'pendingRequests':[]})
  elif scenario=='reconcile':
   ap,uq=orphans()
   reply(q,{'session':{'sessionId':native,'modelId':'fixture','approvalMode':{'mode':'promptUnmatched'},'activeTurnId':None},'pendingRequests':[ap,uq]})
   notify('approval/requested',ap)
  elif scenario=='view-unavailable':
   # As 1.4.6 answered a conversation of 100 MB (measured 2026-10-13).
   reply(q,{'session':{'sessionId':native,'modelId':'fixture','approvalMode':{'mode':'promptUnmatched'}},'history':{'mode':'none','noneReason':'projectionUnavailable','items':None,'snapshot':None},'viewCursor':'','pendingRequests':[]})
  elif scenario=='model-drift':
   # 1.4.6 reports the model the session started on, not the one chosen since.
   reply(q,{'session':{'sessionId':native,'modelId':open(os.environ['HOME']+'/start-model').read(),'approvalMode':{'mode':'promptUnmatched'}},'history':{'mode':'snapshot','items':None,'snapshot':{}},'viewCursor':'v2','pendingRequests':[]})
  elif scenario=='reconcile-busy':
   reply(q,{'session':{'sessionId':native,'modelId':'fixture','approvalMode':{'mode':'promptUnmatched'},'activeTurnId':'live-turn'},'pendingRequests':[]})
  else:reply(q,{})
 elif m=='approval/listPending':
  if scenario=='reconcile':
   ap,uq=orphans()
   reply(q,{'approvals':[ap],'userInputs':[uq]})
  else:reply(q,{'approvals':[],'userInputs':[]})
 elif m=='model/list':
  if scenario in ('settings-restore','model-drift'):reply(q,{'models':[{'modelId':'fixture-a'},{'modelId':'fixture-b'}]})
  else:reply(q,{'models':[{'modelId':'fixture'}]})
 elif m=='session/setModel':
  if scenario=='settings-restore':
   st=json.load(open(os.environ['HOME']+'/msp-settings.json'));st['model']=p['model']['modelId'];json.dump(st,open(os.environ['HOME']+'/msp-settings.json','w'))
  reply(q,{})
 elif m=='session/setReasoningEffort':
  if scenario=='effort-error':
   send({'jsonrpc':'2.0','id':q['id'],'error':{'code':-32000,'message':'effort rejected'}})
  else:
   if scenario=='settings-restore':
    st=json.load(open(os.environ['HOME']+'/msp-settings.json'));st['effort']=p['reasoningEffort'];json.dump(st,open(os.environ['HOME']+'/msp-settings.json','w'))
   reply(q,{'status':'accepted'})
 elif m=='session/setApprovalMode':
  if scenario=='settings-restore':
   st=json.load(open(os.environ['HOME']+'/msp-settings.json'));st['approval']=p['mode'];json.dump(st,open(os.environ['HOME']+'/msp-settings.json','w'))
   reply(q,{'effectiveMode':{'mode':p['mode']}})
  else:reply(q,{})
 elif m=='turn/start':
  starts+=1
  assert starts==1,'The client must not resubmit a native retry'
  turn=p['commandId']
  reply(q,{'turnId':turn,'status':'accepted','disposition':'started'})
  if scenario=='view-lost':
   notify('turn/started',{'sessionId':native,'turnId':turn})
   notify('session/viewHealthChanged',{'sessionId':native,'health':'unavailable','noneReason':'projectionUnavailable'})
   continue
  if scenario=='reconcile':
   open(os.environ['HOME']+'/orphan-turn','w').write(turn)
   notify('turn/started',{'sessionId':native,'turnId':turn})
   continue
  if scenario in ('mode-change','effort-notify','effort-change','effort-error','usage'):
   if scenario=='usage':
    # The frame captured from Muse 1.3.0 on 2026-09-19: host-level, no session or turn.
    # Its resets are moved past any test run; a window that has reset since shows no share.
    notify('usage/changed',{'observedAtMs':1789829900771,'tier':'27681393394859588','weekly':{'resetsAtMs':4102444800000,'usedPercent':1},'window':{'resetsAtMs':4102444800000,'usedPercent':4,'windowDurationMins':300}})
   elif scenario=='mode-change':
    # Shape recorded from Muse Code 1.3.0: the mode is top-level, not under effectiveMode.
    notify('session/approvalModeChanged',{'sessionId':native,'mode':'allowAll','clientName':'muse_tui','commandId':'01a0ba29-cf7c-7451-86b9-53635b213a59','source':'approvalReconfigure','sourceRange':{'first':{'id':'range','sequence':8},'last':{'id':'range','sequence':8},'stream':{'id':native,'kind':'session'}},'viewCursor':'v:'+native+':1'})
   elif scenario=='effort-notify':
    notify('session/reasoningEffortChanged',{'sessionId':native,'reasoningEffort':'xhigh','clientName':'muse_tui','commandId':'01a0ba29-cf7c-7451-86b9-53635b213a59'})
   notify('turn/completed',{'sessionId':native,'turnId':turn,'terminal':'completed'})
   continue
  retry={'sessionId':native,'turnId':turn,'attempt':1,'nextAttempt':2,'maxAttempts':10,'retryDelayMs':60000,'reason':'HTTP 503 service unavailable'}
  notify('turn/retryScheduled',{**retry,'sessionId':'another-session'})
  notify('turn/retryScheduled',{**retry,'turnId':'stale-turn'})
  notify('turn/retryScheduled',retry)
  if scenario=='failed':complete('failed')
  elif scenario=='eof':sys.exit(7)
 elif m=='turn/interrupt':
  reply(q,{'commandId':p['commandId'],'status':'accepted','turnId':turn})
  # As 1.4.4 folds it (measured 2026-10-11): a retract fires only when one
  # is asked and nothing of the turn committed. Synchord asks none (2026-10-12).
  if scenario=='cancel' and p.get('retract'):
   notify('turn/retracted',{'commandId':turn,'sessionId':native,'turnId':turn})
  # A host whose view is lost sends nothing more of the turn.
  if scenario!='view-lost':complete('failed' if scenario=='cancel-race' else 'cancelled')
 elif m=='account/read' and scenario=='usage':
  # As 1.4.24 answers a Meta-account sign-in; the label is its email.
  reply(q,{'credentialRequired':True,'state':'accountLogin','label':'person@example.com'})
 elif 'id' in q:reply(q,{})
"#;

struct Harness {
    _root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    inbox: RpcInbox,
    session: Value,
}
impl Harness {
    async fn new(scenario: &str) -> Self {
        Self::with_create_params(scenario, json!({})).await
    }

    async fn spawn(scenario: &str) -> (tempfile::TempDir, Child, RpcClient, RpcInbox) {
        Self::spawn_in(tempfile::tempdir().unwrap(), scenario).await
    }

    async fn spawn_in(
        root: tempfile::TempDir,
        scenario: &str,
    ) -> (tempfile::TempDir, Child, RpcClient, RpcInbox) {
        let entry = root.path().join("muse-fixture");
        std::fs::write(&entry, FIXTURE).unwrap();
        std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_MUSE_PATH", &entry)
            .env("FIXTURE_SCENARIO", scenario)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        (root, child, client, inbox)
    }

    fn create_params(root: &tempfile::TempDir, extra: Value) -> Value {
        let mut create_params =
            json!({"workspacePath":root.path(),"agent":"muse","transport":"msp"});
        if let Some(obj) = extra.as_object() {
            for (k, v) in obj {
                create_params[k] = v.clone();
            }
        }
        create_params
    }

    /// Ask for a session that must be refused, and return the refusal.
    async fn try_create(extra: Value) -> String {
        let (root, mut child, client, _inbox) = Self::spawn("mode-change").await;
        let refused = client
            .call("session.create", Self::create_params(&root, extra))
            .await
            .unwrap_err()
            .to_string();
        let _ = child.kill().await;
        refused
    }

    async fn with_create_params(scenario: &str, extra: Value) -> Self {
        let (root, child, client, inbox) = Self::spawn(scenario).await;
        let create_params = Self::create_params(&root, extra);
        let created = rpc(&client, "session.create", create_params).await;
        assert_eq!(created["snapshot"]["acceptsImagePrompts"], true);
        assert_eq!(created["snapshot"]["imageInputSupported"], true);
        let session = created["snapshot"]["sessionId"].clone();
        assert!(session.is_string(), "{created}");
        Self {
            _root: root,
            child,
            client,
            inbox,
            session,
        }
    }

    fn calls(&self) -> Vec<Value> {
        let path = self._root.path().join("calls.jsonl");
        if !path.exists() {
            return Vec::new();
        }
        let content = std::fs::read_to_string(path).unwrap();
        content
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
    async fn event(&mut self, kind: &str) -> Value {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match self.inbox.recv().await {
                    Some(RpcInbound::Notification(n)) if n.method == "session.event" => {
                        let event = &n.params["event"];
                        assert_eq!(event["sessionId"], self.session);
                        if event["event"]["type"] == kind {
                            return event.clone();
                        }
                        // If the host burst overtakes TurnStarted, the turn can be
                        // resurrected as running after it already failed. The
                        // settings journaled when the session opened are not
                        // part of any turn.
                        if kind == "turn_started"
                            && event["event"]["type"] != "config_options_changed"
                        {
                            panic!("event before start: {event}");
                        }
                    }
                    None => panic!("agentd closed"),
                    _ => {}
                }
            }
        })
        .await
        .unwrap()
    }
    /// The next notification `method`, past the conversation's events.
    async fn notification(&mut self, method: &str) -> Value {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match self.inbox.recv().await {
                    Some(RpcInbound::Notification(n)) if n.method == method => return n.params,
                    None => panic!("agentd closed"),
                    _ => {}
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{method} arrived"))
    }

    /// Shut this service down, start another on the same state, and open a
    /// new conversation there.
    async fn restart(mut self, scenario: &str) -> Self {
        rpc(&self.client, "agentd.shutdown", json!({})).await;
        assert!(
            tokio::time::timeout(Duration::from_secs(5), self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
        let (root, child, client, inbox) = Self::spawn_in(self._root, scenario).await;
        let created = rpc(
            &client,
            "session.create",
            Self::create_params(&root, json!({})),
        )
        .await;
        let session = created["snapshot"]["sessionId"].clone();
        assert!(session.is_string(), "{created}");
        Self {
            _root: root,
            child,
            client,
            inbox,
            session,
        }
    }

    /// The conversation's allowance once it is no longer loading.
    async fn quota(&self, status: Option<&str>) -> Value {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let read = rpc(
                    &self.client,
                    "session.quota",
                    json!({"sessionId":self.session}),
                )
                .await["quota"]
                    .clone();
                if read["status"] != "loading"
                    && status.is_none_or(|status| read["status"] == status)
                {
                    return read;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap()
    }

    async fn stop(mut self) {
        rpc(&self.client, "agentd.shutdown", json!({})).await;
        assert!(
            tokio::time::timeout(Duration::from_secs(5), self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
}
async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    tokio::time::timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn retry_is_non_terminal_and_failure_survives_the_ack_event_burst_and_replay() {
    let mut h = Harness::new("failed").await;
    let started = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session,"prompt":"What model are you?"}),
    )
    .await;
    let first = h.event("turn_started").await;
    assert_eq!(first["turnId"], started["turnId"]);
    let retry = h.event("turn_retry_scheduled").await;
    assert_eq!(retry["turnId"], started["turnId"]);
    assert_eq!(retry["event"]["delay_ms"], 60000);
    // Host timing may be recorded between start and the vendor retry notice.
    assert!(retry["seq"].as_u64().unwrap() > first["seq"].as_u64().unwrap());
    let terminal = h.event("turn_completed").await;
    assert_eq!(terminal["event"]["status"], "failed");
    assert_eq!(
        terminal["event"]["stop_reason"],
        "HTTP 503 service unavailable"
    );
    let snapshot = rpc(
        &h.client,
        "session.snapshot",
        json!({"sessionId":h.session}),
    )
    .await;
    assert_eq!(snapshot["turns"][0]["status"], "failed");
    let replay = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session,"afterSeq":0}),
    )
    .await;
    assert_eq!(
        replay["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["event"]["type"] == "turn_retry_scheduled")
            .count(),
        1
    );
    h.stop().await;
}

/// Another Muse client, or the host itself, can change a shared session's
/// approval mode. The settings Synchord shows must follow that change instead
/// of keeping the mode the session started with.
/// A new conversation starts in the approval mode it was created with, and in
/// full access otherwise -- `allowAll` in a host without its sandbox --
/// whatever the host's own configuration picked. The host here always starts
/// sessions in `promptUnmatched`.
#[tokio::test]
async fn a_new_conversation_starts_in_the_approval_mode_it_was_created_with() {
    for (asked, expected, wire) in [
        (None, "full-access", "allowAll"),
        (Some("onRequest"), "onRequest", "onRequest"),
        (
            Some("promptUnmatched"),
            "promptUnmatched",
            "promptUnmatched",
        ),
    ] {
        let extra = asked.map_or_else(|| json!({}), |mode| json!({"permissionMode": mode}));
        let h = Harness::with_create_params("mode-change", extra).await;
        let snapshot = rpc(
            &h.client,
            "session.snapshot",
            json!({"sessionId":h.session}),
        )
        .await;
        let current = snapshot["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["id"] == "permission_mode")
            .map(|o| o["currentValue"].clone());
        assert_eq!(current, Some(json!(expected)));
        let set: Vec<Value> = h
            .calls()
            .into_iter()
            .filter(|call| call["method"] == "session/setApprovalMode")
            .map(|call| call["params"]["mode"].clone())
            .collect();
        // Only a mode the host did not already start in is sent.
        let sent: Vec<Value> = (wire != "promptUnmatched")
            .then(|| json!(wire))
            .into_iter()
            .collect();
        assert_eq!(set, sent);
        h.stop().await;
    }
    let refused = Harness::try_create(json!({"permissionMode":"yolo"})).await;
    assert!(
        refused.contains("unsupported Muse approval mode"),
        "{refused}"
    );
}

#[tokio::test]
async fn an_approval_mode_changed_elsewhere_reaches_the_settings() {
    // Started in a mode other than the one the host switches to, so the
    // change is observable.
    let mut h =
        Harness::with_create_params("mode-change", json!({"permissionMode":"promptUnmatched"}))
            .await;
    rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session,"prompt":"hello"}),
    )
    .await;
    let permission_mode = |event: &Value| {
        event["event"]["config_options"]
            .as_array()
            .and_then(|options| options.iter().find(|o| o["id"] == "permission_mode"))
            .map(|option| option["currentValue"].clone())
    };
    // Session creation publishes the starting mode first; wait for the change.
    loop {
        let event = h.event("config_options_changed").await;
        if permission_mode(&event) == Some(json!("allowAll")) {
            break;
        }
    }
    let snapshot = rpc(
        &h.client,
        "session.snapshot",
        json!({"sessionId":h.session}),
    )
    .await;
    let current = snapshot["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "permission_mode")
        .unwrap()["currentValue"]
        .clone();
    assert_eq!(current, "allowAll");
    h.stop().await;
}

#[tokio::test]
async fn host_eof_settles_the_running_turn_and_marks_the_session_exited() {
    let mut h = Harness::new("eof").await;
    rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session,"prompt":"fixture"}),
    )
    .await;
    h.event("turn_started").await;
    let terminal = h.event("turn_completed").await;
    assert_eq!(terminal["event"]["status"], "failed");
    assert!(
        terminal["event"]["stop_reason"]
            .as_str()
            .unwrap()
            .contains("MSP connection closed")
    );
    h.event("agent_exited").await;
    let snapshot = rpc(
        &h.client,
        "session.snapshot",
        json!({"sessionId":h.session}),
    )
    .await;
    assert_eq!(snapshot["runtime"], "exited");
    h.stop().await;
}

#[tokio::test]
async fn cancel_remains_available_during_native_backoff_and_does_not_overwrite_host_failure() {
    for (scenario, expected) in [("cancel", "cancelled"), ("cancel-race", "failed")] {
        let mut h = Harness::new(scenario).await;
        let started = rpc(
            &h.client,
            "turn.start",
            json!({"sessionId":h.session,"prompt":"fixture"}),
        )
        .await;
        h.event("turn_started").await;
        h.event("turn_retry_scheduled").await;
        let snapshot = rpc(
            &h.client,
            "session.snapshot",
            json!({"sessionId":h.session}),
        )
        .await;
        assert_eq!(snapshot["turns"][0]["status"], "running");
        rpc(
            &h.client,
            "turn.cancel",
            json!({"sessionId":h.session,"turnId":started["turnId"]}),
        )
        .await;
        let terminal = h.event("turn_completed").await;
        assert_eq!(terminal["event"]["status"], expected);
        // The stop goes down the priority lane, and asks no retract: one
        // never landed in time through the desktop.
        let interrupted = h
            .calls()
            .into_iter()
            .find(|call| call["method"] == "turn/interrupt")
            .expect("stop interrupts the turn");
        assert_eq!(interrupted["params"]["turnId"], started["turnId"]);
        assert!(
            interrupted["params"].get("retract").is_none(),
            "{interrupted}"
        );
        assert!(
            h.calls().iter().all(|call| call["method"] != "turn/cancel"),
            "no plain cancel remains"
        );
        let replay = rpc(
            &h.client,
            "session.events",
            json!({"sessionId":h.session,"afterSeq":0}),
        )
        .await;
        assert_eq!(
            replay["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["event"]["type"] == "turn_retracted")
                .count(),
            0
        );
        // The stopped turn is a stopped turn on the record.
        let snapshot = rpc(
            &h.client,
            "session.snapshot",
            json!({"sessionId":h.session}),
        )
        .await;
        assert_eq!(snapshot["turns"][0]["status"], expected);
        assert_eq!(snapshot["turns"][0].get("retracted"), None);
        h.stop().await;
    }
}

#[tokio::test]
async fn a_session_created_with_an_effort_sends_set_reasoning_effort_before_any_turn() {
    let h = Harness::with_create_params("completed", json!({"reasoningEffort": "high"})).await;
    let calls = h.calls();
    let set_effort = calls
        .iter()
        .find(|c| c["method"] == "session/setReasoningEffort")
        .expect("session/setReasoningEffort was sent before any turn");
    assert_eq!(set_effort["params"]["sessionId"], "fixture-session");
    assert_eq!(set_effort["params"]["reasoningEffort"], "high");
    let cmd_id = set_effort["params"]["commandId"].as_str().unwrap();
    assert_eq!(cmd_id.len(), 36);
    assert_eq!(&cmd_id[14..15], "7");
    assert!(!calls.iter().any(|c| c["method"] == "turn/start"));
    h.stop().await;
}

#[tokio::test]
async fn changing_the_effort_through_set_config_option_sends_it_again_and_turn_carries_it() {
    let mut h =
        Harness::with_create_params("effort-change", json!({"reasoningEffort": "low"})).await;
    rpc(
        &h.client,
        "session.setConfigOption",
        json!({
            "sessionId": h.session,
            "configId": "reasoning_effort",
            "value": "xhigh",
        }),
    )
    .await;
    let _ = h.event("config_options_changed").await;
    let calls = h.calls();
    let effort_calls: Vec<&Value> = calls
        .iter()
        .filter(|c| c["method"] == "session/setReasoningEffort")
        .collect();
    assert_eq!(effort_calls.len(), 2);
    assert_eq!(effort_calls[0]["params"]["reasoningEffort"], "low");
    assert_eq!(effort_calls[1]["params"]["reasoningEffort"], "xhigh");
    assert_eq!(effort_calls[1]["params"]["sessionId"], "fixture-session");
    let cmd_id = effort_calls[1]["params"]["commandId"].as_str().unwrap();
    assert_eq!(cmd_id.len(), 36);
    assert_eq!(&cmd_id[14..15], "7");

    let started = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId": h.session, "prompt": "hello"}),
    )
    .await;
    assert!(started["turnId"].is_string());
    h.event("turn_started").await;
    h.event("turn_completed").await;

    let calls_after = h.calls();
    let turn_start = calls_after
        .iter()
        .find(|c| c["method"] == "turn/start")
        .expect("turn/start was sent");
    assert_eq!(turn_start["params"]["reasoningEffort"], "xhigh");
    h.stop().await;
}

#[tokio::test]
async fn reasoning_effort_changed_from_host_updates_configuration_options() {
    let mut h = Harness::new("effort-notify").await;
    rpc(
        &h.client,
        "turn.start",
        json!({"sessionId": h.session, "prompt": "hello"}),
    )
    .await;
    let reasoning_effort = |event: &Value| {
        event["event"]["config_options"]
            .as_array()
            .and_then(|options| options.iter().find(|o| o["id"] == "reasoning_effort"))
            .map(|option| option["currentValue"].clone())
    };
    loop {
        let event = h.event("config_options_changed").await;
        if reasoning_effort(&event) == Some(json!("xhigh")) {
            break;
        }
    }
    let snapshot = rpc(
        &h.client,
        "session.snapshot",
        json!({"sessionId": h.session}),
    )
    .await;
    let current = snapshot["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "reasoning_effort")
        .unwrap()["currentValue"]
        .clone();
    assert_eq!(current, "xhigh");
    h.stop().await;
}

// Startup refusal is covered alongside per-model capabilities in
// muse_msp_model_capabilities.rs; a rejected effort must not start a turn.

/// A fresh host has observed nothing (`usage/read` answers `{}`), which is no
/// reading rather than zero use; the host's first observation after a model
/// call becomes the session's allowance and is kept for conversations that
/// have not observed one yet. Its opaque tier is kept with it, to name the
/// plan where the id is known, and never sent to a client.
#[tokio::test]
async fn host_usage_becomes_the_sessions_allowance_only_once_observed() {
    let h = Harness::new("usage").await;
    let initial = h.quota(None).await;
    assert_eq!(initial["status"], "unavailable", "{initial}");
    assert!(initial["windows"].as_array().unwrap().is_empty());
    rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session,"prompt":"hello"}),
    )
    .await;
    let ready = h.quota(Some("ready")).await;
    assert_eq!(ready["windows"][0]["label"], "Five hour");
    assert_eq!(ready["windows"][0]["remainingPercent"], 96);
    assert_eq!(ready["windows"][1]["label"], "Weekly");
    assert_eq!(ready["readAtMs"], 1789829900771_u64);
    assert!(!ready.to_string().contains("27681393394859588"), "{ready}");

    // The reading outlives its conversation and the service: a new
    // conversation, whose host has observed nothing, starts from it, with
    // the time Muse reported it. The tier stays in the service's own file.
    let h = h.restart("usage").await;
    let kept = h.quota(None).await;
    assert_eq!(kept["status"], "ready", "{kept}");
    assert_eq!(kept["readAtMs"], 1789829900771_u64);
    assert_eq!(kept["windows"][0]["remainingPercent"], 96);
    assert!(!kept.to_string().contains("27681393394859588"), "{kept}");
    let file = std::fs::read_to_string(h._root.path().join("state/muse-allowance.json")).unwrap();
    assert!(file.contains("\"tier\":\"27681393394859588\""), "{file}");
    h.stop().await;
}

/// A newer reading a conversation keeps reaches Usage and accounts as Muse
/// Code's card, with no check of its own: the card the last check made, with
/// the reading's windows and time, named for the service that sent it, the
/// plan's raw id left out.
#[tokio::test]
async fn a_conversations_newer_reading_is_announced_on_muses_checked_card() {
    let mut h = Harness::new("usage").await;
    let initialized = rpc(
        &h.client,
        "agentd.initialize",
        json!({"clientCapabilities":{}}),
    )
    .await;
    let service = initialized["service"]["scope"]["serviceId"].clone();
    assert!(service.is_string(), "{initialized}");
    let checked = rpc(&h.client, "agent.health", json!({"agents":["muse"]})).await;
    let card = &checked["agents"][0];
    assert_eq!(card["auth"], "signed_in", "{checked}");
    assert!(card["quotas"].as_array().unwrap().is_empty(), "{checked}");

    rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session,"prompt":"hello"}),
    )
    .await;
    let announced = h.notification("agent.health").await;
    assert_eq!(announced["serviceId"], service, "{announced}");
    let health = &announced["health"];
    assert_eq!(health["id"], "muse");
    assert_eq!(health["auth"], "signed_in");
    assert_eq!(health["account"]["email"], "person@example.com");
    assert_eq!(health["quotasObservedAtMs"], 1789829900771_u64);
    assert_eq!(health["quotas"][0]["label"], "Five hour");
    assert_eq!(health["quotas"][0]["remainingPercent"], 96);
    assert_eq!(health["detail"], card["detail"]);
    assert!(
        !announced.to_string().contains("27681393394859588"),
        "{announced}"
    );
    h.stop().await;
}

/// A reopened conversation keeps the model, effort and approval mode it had:
/// 1.4.4's `session/resume` replays the model and approval but carries no
/// standing effort (measured against the real host through agentd), so the effort comes back from the conversation's own saved
/// settings. A host restart across the sandbox keeps the same three.
#[tokio::test]
async fn a_reopened_conversation_keeps_its_model_effort_and_approval_mode() {
    let h = Harness::with_create_params(
        "settings-restore",
        json!({"model":"fixture-a","reasoningEffort":"low","permissionMode":"allowAll"}),
    )
    .await;
    for (id, value) in [
        ("model", "fixture-b"),
        ("reasoning_effort", "xhigh"),
        ("permission_mode", "promptUnmatched"),
    ] {
        rpc(
            &h.client,
            "session.setConfigOption",
            json!({"sessionId":h.session,"configId":id,"value":value}),
        )
        .await;
    }
    let expected = |model: &str, effort: &str, approval: &str| {
        (model.to_owned(), effort.to_owned(), approval.to_owned())
    };
    assert_eq!(
        settings(&h).await,
        expected("fixture-b", "xhigh", "promptUnmatched")
    );
    rpc(&h.client, "session.close", json!({"sessionId":h.session})).await;
    let reopened = rpc(&h.client, "session.open", json!({"sessionId":h.session})).await;
    assert_eq!(reopened["nativeResumed"], true);
    assert_eq!(
        settings(&h).await,
        expected("fixture-b", "xhigh", "promptUnmatched")
    );
    // Across a host restart -- full access changes the sandbox -- the same
    // three survive: the model from the resume, the approval from the saved
    // posture, the effort re-sent from the saved selection.
    rpc(
        &h.client,
        "session.setConfigOption",
        json!({"sessionId":h.session,"configId":"permission_mode","value":"full-access"}),
    )
    .await;
    assert_eq!(
        settings(&h).await,
        expected("fixture-b", "xhigh", "full-access")
    );
    // The effort reached each new host on the wire, not just the display:
    // the requested tier at creation, the live change, then the saved tier
    // re-sent after each resume.
    let wire: Vec<String> = h
        .calls()
        .into_iter()
        .filter_map(|call| {
            let method = call["method"].as_str()?;
            match method {
                "session/resume" => Some(method.to_owned()),
                "session/setReasoningEffort" => Some(format!(
                    "{method} {}",
                    call["params"]["reasoningEffort"]
                        .as_str()
                        .unwrap_or_default()
                )),
                _ => None,
            }
        })
        .collect();
    assert_eq!(
        wire.join("\n"),
        "session/setReasoningEffort low\n\
         session/setReasoningEffort xhigh\n\
         session/resume\n\
         session/setReasoningEffort xhigh\n\
         session/resume\n\
         session/setReasoningEffort xhigh"
    );
    h.stop().await;
}

/// The conversation's model, effort and approval mode as shown.
async fn settings(h: &Harness) -> (String, String, String) {
    let snapshot = rpc(
        &h.client,
        "session.snapshot",
        json!({"sessionId":h.session}),
    )
    .await;
    let current = |id: &str| {
        snapshot["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|option| option["id"] == id)
            .unwrap()["currentValue"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    (
        current("model"),
        current("reasoning_effort"),
        current("permission_mode"),
    )
}

/// A reopen after a dead host settles what it left pending: the orphaned
/// approval is refused (never approved for a turn shown interrupted) and
/// the orphaned question cancelled, each noticed under its turn -- and the
/// resume's re-issued request is recognised, so no dialog appears for it.
/// As 1.4.4 behaves: pending requests alone, no active turn.
#[tokio::test]
async fn reopening_with_orphaned_requests_settles_them_and_announces_nothing() {
    let (root, mut child, client, inbox) = Harness::spawn("reconcile").await;
    let created = rpc(
        &client,
        "session.create",
        Harness::create_params(&root, json!({})),
    )
    .await;
    let session = created["snapshot"]["sessionId"].clone();
    assert!(session.is_string(), "{created}");
    let started = rpc(
        &client,
        "turn.start",
        json!({"sessionId":session,"prompt":"hold this turn open"}),
    )
    .await;
    let turn = started["turnId"].clone();
    assert!(turn.is_string(), "{started}");
    // The service dies with the turn running, without closing it.
    child.kill().await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), child.wait())
        .await
        .unwrap()
        .unwrap();
    drop(client);
    drop(inbox);
    let (root, child, client, inbox) = Harness::spawn_in(root, "reconcile").await;
    let mut h = Harness {
        _root: root,
        child,
        client,
        inbox,
        session: session.clone(),
    };
    let reopened = rpc(&h.client, "session.open", json!({"sessionId":session})).await;
    assert_eq!(reopened["nativeResumed"], true);
    assert_eq!(reopened["interruptedTurn"], true);
    // Settled natively: refused, not approved; cancelled, not answered.
    let calls = h.calls();
    let decide = calls
        .iter()
        .find(|call| call["method"] == "approval/decide")
        .expect("reconcile decides the orphaned approval");
    assert_eq!(decide["params"]["approvalId"], "approval-9");
    assert_eq!(decide["params"]["choiceId"], "deny");
    assert_eq!(decide["params"]["requirementId"]["sourceIndex"], 0);
    let cancel = calls
        .iter()
        .find(|call| call["method"] == "userInput/cancel")
        .expect("reconcile cancels the orphaned question");
    assert_eq!(cancel["params"]["userInputId"], "input-9");
    assert!(
        calls
            .iter()
            .any(|call| call["method"] == "approval/listPending")
    );
    // ... and noticed under the interrupted turn.
    let events = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":session,"afterSeq":0}),
    )
    .await;
    let notices: Vec<&Value> = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["event"]["type"] == "notice")
        .collect();
    assert_eq!(notices.len(), 2, "{notices:?}");
    for notice in &notices {
        assert_eq!(notice["turnId"], turn);
    }
    let texts: Vec<&str> = notices
        .iter()
        .map(|notice| notice["event"]["text"].as_str().unwrap())
        .collect();
    assert!(
        texts
            .iter()
            .any(|text| text.contains("was waiting for approval") && text.contains("rejected")),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text.contains("was waiting for an answer") && text.contains("cancelled")),
        "{texts:?}"
    );
    // The re-issued approval is recognised, not announced: no dialog.
    // Silence is the passing outcome; any desktop request fails.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, h.inbox.recv()).await {
            Err(_) => break,
            Ok(None) => panic!("the service closed"),
            Ok(Some(RpcInbound::Request(request))) => {
                panic!(
                    "unexpected desktop request after reconcile: {}",
                    request.method
                )
            }
            Ok(Some(_)) => {}
        }
    }
    h.stop().await;
}

/// Pending requests alone no longer refuse a reopen -- but a turn running
/// under another client still does.
#[tokio::test]
async fn reopening_a_session_busy_in_another_client_is_still_refused() {
    let h = Harness::with_create_params("reconcile-busy", json!({})).await;
    rpc(&h.client, "session.close", json!({"sessionId":h.session})).await;
    let refused = h
        .client
        .call("session.open", json!({"sessionId":h.session}))
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("busy in another client"), "{refused}");
    h.stop().await;
}

/// Muse 1.4.6 resumed a conversation of 100 MB without its live view
/// (`history` none, `projectionUnavailable`, no view cursor) and pushed none of
/// the turn that followed: it ran for half an hour unseen, on a model the
/// person had not chosen. A reopen like that closes the
/// conversation to messages and says why.
#[tokio::test]
async fn a_conversation_muse_serves_no_live_view_is_closed_to_messages_saying_why() {
    let h = Harness::new("view-unavailable").await;
    rpc(&h.client, "session.close", json!({"sessionId":h.session})).await;
    rpc(&h.client, "session.open", json!({"sessionId":h.session})).await;
    let snapshot = rpc(
        &h.client,
        "session.snapshot",
        json!({"sessionId":h.session}),
    )
    .await;
    assert!(
        snapshot["messagesClosed"]
            .as_str()
            .is_some_and(|said| said.contains("not sending this conversation's progress")),
        "{snapshot}"
    );
    let refused = tokio::time::timeout(
        Duration::from_secs(10),
        h.client.call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"fixture"}),
        ),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert!(
        format!("{refused:?}").contains("not sending this conversation's progress"),
        "{refused:?}"
    );
    assert!(!h.calls().iter().any(|call| call["method"] == "turn/start"));
    h.stop().await;
}

/// A view Muse loses while a turn runs (`session/viewHealthChanged`) is said
/// in the turn, and a stop ends the turn here: Muse will not send its end.
#[tokio::test]
async fn a_turn_whose_live_view_goes_says_so_and_a_stop_ends_it() {
    let mut h = Harness::new("view-lost").await;
    rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session,"prompt":"fixture"}),
    )
    .await;
    h.event("turn_started").await;
    let notice = h.event("notice").await;
    assert!(
        notice["event"]["text"]
            .as_str()
            .is_some_and(|said| said.contains("stopped sending this conversation's progress")),
        "{notice}"
    );
    let turn = notice["turnId"].clone();
    rpc(
        &h.client,
        "turn.cancel",
        json!({"sessionId":h.session,"turnId":turn}),
    )
    .await;
    let ended = h.event("turn_completed").await;
    assert_eq!(ended["event"]["status"], "cancelled", "{ended}");
    assert!(
        ended["event"]["stop_reason"]
            .as_str()
            .is_some_and(|why| why.contains("sent no end")),
        "{ended}"
    );
    let refused = tokio::time::timeout(
        Duration::from_secs(10),
        h.client.call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"again"}),
        ),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert!(
        format!("{refused:?}").contains("not sending this conversation's progress"),
        "{refused:?}"
    );
    h.stop().await;
}

/// 1.4.6 resumes a session on the model it started on, not the one chosen
/// since; the conversation gets its own choice back.
#[tokio::test]
async fn a_reopened_conversation_gets_back_the_model_muse_forgot() {
    let h = Harness::with_create_params("model-drift", json!({"model":"fixture-a"})).await;
    rpc(
        &h.client,
        "session.setConfigOption",
        json!({"sessionId":h.session,"configId":"model","value":"fixture-b"}),
    )
    .await;
    rpc(&h.client, "session.close", json!({"sessionId":h.session})).await;
    rpc(&h.client, "session.open", json!({"sessionId":h.session})).await;
    let snapshot = rpc(
        &h.client,
        "session.snapshot",
        json!({"sessionId":h.session}),
    )
    .await;
    let model = snapshot["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == "model")
        .unwrap()["currentValue"]
        .clone();
    assert_eq!(model, "fixture-b", "{snapshot}");
    let wire: Vec<String> = h
        .calls()
        .into_iter()
        .filter_map(|call| match call["method"].as_str()? {
            "session/resume" => Some("session/resume".to_owned()),
            "session/setModel" => Some(format!(
                "session/setModel {}",
                call["params"]["model"]["modelId"]
                    .as_str()
                    .unwrap_or_default()
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        wire.join("\n"),
        "session/setModel fixture-b\nsession/resume\nsession/setModel fixture-b"
    );
    h.stop().await;
}
