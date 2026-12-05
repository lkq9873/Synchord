//! Steering a running native Claude Code turn.
//!
//! The production native adapter over stdio, against an isolated stand-in
//! `claude` executable. No vendor login, model invocation or subscription usage
//! is involved.
//!
//! The stand-in reproduces the shapes the installed CLI and its SDK use: a
//! follow-up arrives as a `user` frame carrying `priority: "now"` and its own
//! `uuid`, the CLI replays that frame back (`--replay-user-messages`, which the
//! adapter already passes), a pre-empted generation closes with a `result` of
//! its own, and the session reports `system` / `session_state_changed` with
//! `state: "idle"` when it has finished. The schedules below -- what arrives in
//! which order, and with what delay -- are this test's own, chosen to exercise
//! pre-emption, two follow-ups, cancellation and a build that never reports
//! itself idle.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcRequest, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const CLAUDE: &str = r#"#!/usr/bin/python3
import sys,json,os,threading,time
if '--version' in sys.argv:
    print('2.1.278 (Claude Code)');sys.exit(0)
log=open(os.environ['HOME']+'/frames.jsonl','a')
assert os.environ.get('CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS')=='1'
queued=[]
first_echo=threading.Event()
lock=threading.Lock()
def send(v):
    with lock:
        print(json.dumps(v),flush=True)
def control(rid,resp):
    send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
def text(body):
    send({'type':'stream_event','event':{'delta':{'type':'text_delta','text':body}}})
def result(subtype='success',error=False):
    send({'type':'result','subtype':subtype,'result':'done','is_error':error,'stop_reason':'completed'})
def task(subtype,**fields):
    send({'type':'system','subtype':subtype,**fields})
def task_finish():
    while not os.path.exists(os.environ['HOME']+'/finish-task'):time.sleep(0.01)
    task('background_tasks_changed',tasks=[])
    task('task_updated',task_id='task-1',patch={'status':'completed'})
    task('task_notification',task_id='task-1',status='completed',output_file='/tmp/fixture-task.output',summary='Background result')
    send({'type':'system','subtype':'session_state_changed','state':'running'})
    if os.path.exists(os.environ['HOME']+'/hold-reply'):return
    if os.path.exists(os.environ['HOME']+'/stream-reply'):text('Task ');text('reply')
    send({'type':'result','subtype':'success','result':'Task reply','origin':{'kind':'task-notification'}})
    idle()
def idle():
    send({'type':'system','subtype':'session_state_changed','state':'idle'})
def echo(frame):
    send(frame)
scenario={'name':'','steers':0}
def answer(frame):
    # A follow-up pre-empts the generation in flight: that cycle closes with a
    # result of its own, then the replay shows the follow-up entering the
    # conversation, then the answer and the turn's real end.
    name=scenario['name']
    scenario['steers']+=1
    if name=='two' and scenario['steers']<2:
        result();time.sleep(0.05);echo(frame);first_echo.set()
        return
    if name=='two':first_echo.wait(2)
    if name=='late-echo':
        result();time.sleep(0.05);text('answered');result();time.sleep(0.05);echo(frame);idle()
        return
    result()
    if name=='task-noise':
        task('turn_preempted',reason='rapid_followup',preempted_by_uuid=frame['uuid'])
        task('task_started',task_id='noise',description='Background work',is_backgrounded=True)
        task('task_notification',task_id='noise',status='completed',summary='Unrelated completion',output_file='')
        while not os.path.exists(os.environ['HOME']+'/release'):time.sleep(0.02)
    if name in ('early-idle' ,'previous-idle'):idle();time.sleep(0.25)
    if name=='slow':
        while not os.path.exists(os.environ['HOME']+'/release'):time.sleep(0.02)
    time.sleep(0.05)
    echo(frame)
    text('answered '+str(frame.get('message',{}).get('content','')))
    result()
    if name!='no-idle':
        idle()
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    log.write(line);log.flush()
    if q.get('type')=='control_request':
        rid=q.get('request_id');sub=q.get('request',{}).get('subtype')
        if sub=='initialize':
            control(rid,{'models':[{'value':'default','displayName':'Stand-in'}]})
        elif sub=='interrupt':
            queued.clear()
            send({'type':'control_cancel_request','request_id':'permission-1'})
            control(rid,{})
            threading.Timer(0.05,lambda:(result('error_during_execution',True),idle())).start()
        elif sub=='background_tasks':
            if scenario['name']=='task-refused':
                send({'type':'control_response','response':{'subtype':'error','request_id':rid,'error':'fixture: backgrounding disabled'}})
            else:
                task('background_tasks_changed',tasks=[{'task_id':'task-1','description':'Long command','task_type':'local_bash'},{'task_id':'watcher','description':'Watch files','task_type':'monitor','ambient':True}])
                task('task_updated',task_id='task-1',patch={'is_backgrounded':True})
                control(rid,{'backgrounded':True})
                result();idle()
                threading.Thread(target=task_finish,daemon=True).start()
        elif sub=='stop_task':
            control(rid,{})
            # Deliberately delayed: the acknowledgement must not invent 'stopped'.
        elif sub=='get_usage':
            assert q['request'].get('skip_behaviors') is True
            path=os.environ['HOME']+'/quota.json'
            payload=json.load(open(path)) if os.path.exists(path) else {'rate_limits':{'five_hour':{'utilization':12,'resets_at':'2026-09-21T12:00:00Z'},'seven_day':{'utilization':63}}}
            def usage_reply(request_id=rid,body=payload):
                while os.path.exists(os.environ['HOME']+'/hold-quota'):time.sleep(0.01)
                if body.get('fixture_error'):
                    send({'type':'control_response','response':{'subtype':'error','request_id':request_id,'error':'PRIVATE ACCOUNT DETAIL'}})
                else:control(request_id,body)
            threading.Timer(0.3,usage_reply).start()
        else:control(rid,{})
        continue
    if q.get('type')=='control_response':
        for frame in queued[:]:threading.Thread(target=answer,args=(frame,),daemon=True).start()
        queued.clear()
        continue
    if q.get('type')=='user':
        if q.get('priority') is not None:
            if scenario['name'] in ('approval','question'):
                if q.get('priority')=='now':send({'type':'control_cancel_request','request_id':'permission-1'})
                queued.append(q)
                continue
            threading.Thread(target=answer,args=(q,),daemon=True).start()
            continue
        content=q.get('message',{}).get('content','')
        if not isinstance(content,str):content=''
        scenario['name']=content.strip()
        if content in ('task-flow','task-refused'):
            send({'type':'assistant','message':{'content':[{'type':'tool_use','id':'native-tool-1','name':'Bash','input':{'command':'long command'}}]}})
            task('task_started',task_id='task-1',tool_use_id='native-tool-1',description='Long command',is_backgrounded=False)
            task('task_progress',task_id='task-1',description='Long command',usage={'total_tokens':12,'tool_uses':1,'duration_ms':42},summary='Working')
        elif content=='quick-no-idle':
            text('done');result()
        elif content.startswith('/goal '):
            # The frames 2.1.280 sent for `/goal` against a loopback model
            # (a local measurement): the command's own output, a step,
            # the evaluator's verdict fed back, the next step, one result.
            def goal():
                send({'type':'assistant','message':{'model':'<synthetic>','role':'assistant','content':[{'type':'text','text':'Goal set: done.txt exists'}]},
                      'local_command_source':'<local-command-stdout>Goal set: done.txt exists</local-command-stdout>'})
                send({'type':'stream_event','event':{'type':'message_start','message':{}}});text('STEP-1')
                send({'type':'user','message':{'role':'user','content':'<command-name>/goal</command-name>'},'isReplay':True,'uuid':'replayed-goal'})
                send({'type':'user','message':{'role':'user','content':[{'type':'text','text':'Stop hook feedback:\n[done.txt exists]: Write done.txt first.'}]},'isSynthetic':True,'uuid':'hook-1'})
                send({'type':'stream_event','event':{'type':'message_start','message':{}}});text('STEP-2')
                send({'type':'result','subtype':'success','result':'STEP-2','is_error':False,'stop_reason':'end_turn','num_turns':2})
                idle()
            threading.Thread(target=goal,daemon=True).start()
        elif content=='agent-begins':
            # A generation Claude starts with no task notification to answer.
            def own():
                text('done');result();idle();time.sleep(0.1)
                send({'type':'system','subtype':'session_state_changed','state':'running'})
                text('On my own');result();idle()
            threading.Thread(target=own,daemon=True).start()
        elif content.startswith('quick'):
            threading.Thread(target=lambda:(text('done'),result(),idle()),daemon=True).start()
        elif content in ('approval','question'):
            tool='AskUserQuestion' if content=='question' else 'Bash'
            inp={'questions':[{'question':'Which color?', 'header':'Color','options':[{'label':'Blue','description':'Blue'}]}]} if tool=='AskUserQuestion' else {'command':'echo held'}
            send({'type':'control_request','request_id':'permission-1','request':{'subtype':'can_use_tool','tool_name':tool,'input':inp,'tool_use_id':'tool-1'}})
        elif content.startswith('die'):
            os._exit(0)
        # Every other scenario keeps working until a follow-up or an interrupt
        # arrives, which is what a turn being steered looks like.
        continue
"#;

struct Harness {
    // Held only to keep the fixture directory alive for the session.
    #[allow(dead_code)]
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    session_id: Value,
    inbox: tokio::sync::mpsc::UnboundedReceiver<RpcInbound>,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let claude = root.path().join("claude");
        std::fs::write(&claude, CLAUDE).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CLAUDE_PATH", &claude)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let (sender, received) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(value) = inbox.recv().await {
                let _ = sender.send(value);
            }
        });
        let created = rpc(
            &client,
            "session.create",
            json!({"workspacePath":root.path(),"agent":"claude","transport":"native"}),
        )
        .await;
        let session_id = created["snapshot"]["sessionId"].clone();
        assert!(session_id.is_string(), "{created}");
        assert_eq!(
            created["snapshot"]["acceptsTurnSteering"], true,
            "the native route must advertise what it implements"
        );
        Self {
            root,
            child,
            client,
            session_id,
            inbox: received,
        }
    }

    async fn start(&self, prompt: &str) -> Value {
        rpc(
            &self.client,
            "turn.start",
            json!({"sessionId":self.session_id,"prompt":prompt}),
        )
        .await["turnId"]
            .clone()
    }

    async fn steer(&self, turn_id: &Value, prompt: &str) -> Result<Value, String> {
        timeout(
            Duration::from_secs(10),
            self.client.call(
                "turn.steer",
                json!({"sessionId":self.session_id,"turnId":turn_id,"prompt":prompt}),
            ),
        )
        .await
        .expect("turn.steer deadline")
        .map_err(|error| error.to_string())
    }

    async fn events(&self) -> Vec<Value> {
        rpc(
            &self.client,
            "session.events",
            json!({"sessionId":self.session_id,"afterSeq":0}),
        )
        .await["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    async fn of_type(&self, turn_id: &Value, kind: &str) -> Vec<Value> {
        self.events()
            .await
            .into_iter()
            .filter(|event| event["turnId"] == *turn_id && event["event"]["type"] == kind)
            .map(|event| event["event"].clone())
            .collect()
    }

    async fn wait_for_completion(&self, turn_id: &Value, within: Duration) -> Value {
        timeout(within, async {
            loop {
                if let Some(event) = self.of_type(turn_id, "turn_completed").await.first() {
                    return event.clone();
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("turn {turn_id} never completed"))
    }

    /// Everything the stand-in received, in order, so a test can assert what
    /// was written rather than only what Synchord reported.
    fn written(&self) -> Vec<Value> {
        let path = self.root.path().join("frames.jsonl");
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    async fn interaction(&mut self, method: &str) -> RpcRequest {
        timeout(Duration::from_secs(5), async {
            loop {
                if let Some(RpcInbound::Request(request)) = self.inbox.recv().await
                    && request.method == method
                {
                    return request;
                }
            }
        })
        .await
        .expect("interaction deadline")
    }

    async fn stop(mut self) {
        rpc(&self.client, "agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .unwrap_or_else(|error| panic!("{method} failed: {error}"))
}

#[tokio::test]
async fn pictures_in_a_follow_up_use_native_priority_content_and_keep_only_summaries() {
    let h = Harness::new().await;
    let turn = h.start("slow").await;
    let accepted = rpc(&h.client, "turn.steer", json!({
        "sessionId":h.session_id,"turnId":turn,"prompt":"look here",
        "attachments":[{"type":"image","name":"one.png","media_type":"image/png","data_base64":"iVBORw0KGgo="}]
    })).await;
    assert_eq!(accepted["accepted"], true);
    let frames = h.written();
    let sent = frames.iter().find(|f| f["priority"] == "now").unwrap();
    let image = sent["message"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["type"] == "image")
        .unwrap();
    assert_eq!(image["source"]["data"], "iVBORw0KGgo=");
    let events = h.of_type(&turn, "turn_steered").await;
    assert_eq!(events[0]["prompt"], "look here");
    assert_eq!(events[0]["attachments"][0]["image"]["type"], "stored");
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("iVBORw0KGgo=")
    );
    std::fs::write(h.root.path().join("release"), "").unwrap();
    h.wait_for_completion(&turn, Duration::from_secs(5)).await;
    h.stop().await;
}

/// The follow-up reaches the running turn, and the result that closed the
/// pre-empted generation does not end it: the turn ends once, after the answer.
#[tokio::test]
async fn a_follow_up_joins_the_running_turn_and_ends_it_only_at_the_real_end() {
    let harness = Harness::new().await;
    let turn_id = harness.start("hold").await;
    assert_eq!(
        harness.steer(&turn_id, "also mention Rust").await.unwrap()["accepted"],
        true
    );
    let steered = harness.of_type(&turn_id, "turn_steered").await;
    assert_eq!(steered.len(), 1, "{steered:?}");
    assert_eq!(steered[0]["prompt"], "also mention Rust");

    let completed = harness
        .wait_for_completion(&turn_id, Duration::from_secs(10))
        .await;
    assert_eq!(completed["status"], "completed", "{completed}");
    // Exactly one end, and the answer to the follow-up belongs to this turn.
    assert_eq!(harness.of_type(&turn_id, "turn_completed").await.len(), 1);
    let text: String = harness
        .of_type(&turn_id, "agent_message_chunk")
        .await
        .iter()
        .map(|event| event["text"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert!(text.contains("also mention Rust"), "{text}");

    // What was written: the follow-up carries the priority the CLI reads and an
    // id of its own, and the native session id is unchanged.
    let follow_up = harness
        .written()
        .into_iter()
        .find(|frame| frame.get("priority").is_some())
        .expect("a follow-up frame");
    assert_eq!(follow_up["priority"], "now");
    assert_eq!(follow_up["type"], "user");
    assert_eq!(follow_up["message"]["content"], "also mention Rust");
    assert_ne!(follow_up["uuid"], turn_id, "the follow-up needs its own id");
    // No second turn was started behind the caller's back.
    assert_eq!(
        harness
            .events()
            .await
            .iter()
            .filter(|event| event["event"]["type"] == "turn_started")
            .count(),
        1
    );
    harness.stop().await;
}

/// A session with nothing running, a turn that is not the running one, and a
/// turn already asked to cancel: none of them take a follow-up, and none of
/// them start a turn or record one as delivered.
#[tokio::test]
async fn steering_is_refused_when_it_could_not_be_applied() {
    let harness = Harness::new().await;
    let idle = harness
        .steer(&json!("01999999-9999-7999-8999-999999999999"), "while idle")
        .await
        .unwrap();
    assert_eq!(idle["accepted"], false, "{idle}");

    let turn_id = harness.start("hold").await;
    let wrong = harness
        .steer(&json!("01999999-9999-7999-8999-999999999999"), "wrong turn")
        .await
        .unwrap();
    assert_eq!(wrong["accepted"], false, "{wrong}");

    rpc(
        &harness.client,
        "turn.cancel",
        json!({"sessionId":harness.session_id,"turnId":turn_id}),
    )
    .await;
    let after_cancel = harness.steer(&turn_id, "after cancel").await.unwrap();
    assert_eq!(after_cancel["accepted"], false, "{after_cancel}");

    let completed = harness
        .wait_for_completion(&turn_id, Duration::from_secs(10))
        .await;
    assert_eq!(completed["status"], "cancelled", "{completed}");
    // A refused follow-up is not recorded as delivered, and none of this
    // started another turn.
    assert!(harness.of_type(&turn_id, "turn_steered").await.is_empty());
    assert_eq!(
        harness
            .events()
            .await
            .iter()
            .filter(|event| event["event"]["type"] == "turn_started")
            .count(),
        1
    );
    // A completed turn cannot be revived by a later follow-up.
    let after_end = harness.steer(&turn_id, "too late").await.unwrap();
    assert_eq!(after_end["accepted"], false, "{after_end}");
    assert_eq!(harness.of_type(&turn_id, "turn_completed").await.len(), 1);
    assert!(
        harness
            .written()
            .iter()
            .all(|frame| frame.get("priority").is_none()),
        "nothing refused may reach the Agent"
    );
    harness.stop().await;
}

/// Two follow-ups reach the same turn in the order they were sent, and the
/// intermediate result between them does not end it.
#[tokio::test]
async fn two_follow_ups_keep_their_order_in_one_turn() {
    let harness = Harness::new().await;
    let turn_id = harness.start("two").await;
    assert_eq!(
        harness.steer(&turn_id, "first follow-up").await.unwrap()["accepted"],
        true
    );
    assert_eq!(
        harness.steer(&turn_id, "second follow-up").await.unwrap()["accepted"],
        true
    );

    let steered = harness.of_type(&turn_id, "turn_steered").await;
    assert_eq!(steered.len(), 2, "{steered:?}");
    assert_eq!(steered[0]["prompt"], "first follow-up");
    assert_eq!(steered[1]["prompt"], "second follow-up");
    let written: Vec<String> = harness
        .written()
        .into_iter()
        .filter(|frame| frame.get("priority").is_some())
        .map(|frame| {
            frame["message"]["content"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .collect();
    assert_eq!(written, ["first follow-up", "second follow-up"]);

    let completed = harness
        .wait_for_completion(&turn_id, Duration::from_secs(10))
        .await;
    assert_eq!(completed["status"], "completed", "{completed}");
    assert_eq!(harness.of_type(&turn_id, "turn_completed").await.len(), 1);
    harness.stop().await;
}

/// Missing state is not proof of completion. The user can still cancel.
#[tokio::test]
async fn missing_idle_never_invents_success_and_cancellation_still_works() {
    let harness = Harness::new().await;
    let turn_id = harness.start("no-idle").await;
    assert_eq!(
        harness.steer(&turn_id, "keep going").await.unwrap()["accepted"],
        true
    );
    tokio::time::sleep(Duration::from_millis(5300)).await;
    assert!(harness.of_type(&turn_id, "turn_completed").await.is_empty());
    rpc(
        &harness.client,
        "turn.cancel",
        json!({"sessionId":harness.session_id,"turnId":turn_id}),
    )
    .await;
    assert_eq!(
        harness
            .wait_for_completion(&turn_id, Duration::from_secs(5))
            .await["status"],
        "cancelled"
    );
    harness.stop().await;
}

#[tokio::test]
async fn slow_followup_is_not_completed_by_a_silence_timer() {
    let harness = Harness::new().await;
    let turn_id = harness.start("slow").await;
    assert_eq!(
        harness.steer(&turn_id, "keep going").await.unwrap()["accepted"],
        true
    );
    tokio::time::sleep(Duration::from_millis(5300)).await;
    assert!(harness.of_type(&turn_id, "turn_completed").await.is_empty());
    std::fs::write(harness.root.path().join("release"), "go").unwrap();
    assert_eq!(
        harness
            .wait_for_completion(&turn_id, Duration::from_secs(5))
            .await["status"],
        "completed"
    );
    harness.stop().await;
}

#[tokio::test]
async fn idle_before_an_echo_or_from_the_previous_turn_does_not_settle_steering() {
    for scenario in ["early-idle", "previous-idle", "late-echo"] {
        let harness = Harness::new().await;
        if scenario == "previous-idle" {
            let previous = harness.start("quick-no-idle").await;
            harness
                .wait_for_completion(&previous, Duration::from_secs(5))
                .await;
        }
        let turn_id = harness.start(scenario).await;
        assert_eq!(
            harness.steer(&turn_id, "keep going").await.unwrap()["accepted"],
            true
        );
        if scenario != "late-echo" {
            tokio::time::sleep(Duration::from_millis(120)).await;
            assert!(
                harness.of_type(&turn_id, "turn_completed").await.is_empty(),
                "{scenario}"
            );
        }
        assert_eq!(
            harness
                .wait_for_completion(&turn_id, Duration::from_secs(5))
                .await["status"],
            "completed"
        );
        assert!(
            !harness
                .of_type(&turn_id, "agent_message_chunk")
                .await
                .is_empty()
        );
        assert_eq!(harness.of_type(&turn_id, "turn_completed").await.len(), 1);
        harness.stop().await;
    }
}

#[tokio::test]
async fn pending_approvals_and_questions_get_later_priority_and_keep_their_owner() {
    for (scenario, method) in [
        ("approval", "approval.request"),
        ("question", "input.request"),
    ] {
        let mut harness = Harness::new().await;
        let turn_id = harness.start(scenario).await;
        let request = harness.interaction(method).await;
        assert_eq!(
            harness.steer(&turn_id, "after the answer").await.unwrap()["accepted"],
            true
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        let written = harness.written();
        assert_eq!(
            written
                .iter()
                .find(|v| v.get("priority").is_some())
                .unwrap()["priority"],
            "later"
        );
        assert!(harness.of_type(&turn_id, "turn_completed").await.is_empty());
        while let Ok(inbound) = harness.inbox.try_recv() {
            if let RpcInbound::Notification(note) = inbound {
                assert!(!matches!(
                    note.method.as_str(),
                    "approval.dismiss" | "input.dismiss"
                ));
            }
        }
        let response = if scenario == "approval" {
            json!({"optionId":"allow_once"})
        } else {
            json!({"action":"cancel", "values":{}})
        };
        harness
            .client
            .respond_success(request.id, response)
            .await
            .unwrap();
        assert_eq!(
            harness
                .wait_for_completion(&turn_id, Duration::from_secs(5))
                .await["status"],
            "completed"
        );
        assert_eq!(harness.of_type(&turn_id, "turn_completed").await.len(), 1);
        harness.stop().await;
    }
}

#[tokio::test]
async fn cancellation_with_a_deferred_followup_rejects_the_late_approval() {
    let mut harness = Harness::new().await;
    let turn_id = harness.start("approval").await;
    let request = harness.interaction("approval.request").await;
    harness.steer(&turn_id, "queued").await.unwrap();
    rpc(
        &harness.client,
        "turn.cancel",
        json!({"sessionId":harness.session_id,"turnId":turn_id}),
    )
    .await;
    assert_eq!(
        harness
            .wait_for_completion(&turn_id, Duration::from_secs(5))
            .await["status"],
        "cancelled"
    );
    harness
        .client
        .respond_success(request.id, json!({"optionId":"allow_once"}))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        !harness
            .written()
            .iter()
            .any(|v| v["type"] == "control_response"
                && v["response"]["request_id"] == "permission-1")
    );
    assert_eq!(harness.of_type(&turn_id, "turn_completed").await.len(), 1);
    harness.stop().await;
}

#[tokio::test]
async fn local_usage_commands_do_not_accept_native_steering() {
    let harness = Harness::new().await;
    let turn_id = harness.start("/usage").await;
    assert_eq!(
        harness.steer(&turn_id, "not a native turn").await.unwrap()["accepted"],
        false
    );
    harness
        .wait_for_completion(&turn_id, Duration::from_secs(5))
        .await;
    assert!(
        harness
            .written()
            .iter()
            .all(|v| v.get("priority").is_none())
    );
    harness.stop().await;
}

async fn wait_quota(h: &Harness, status: &str) -> Value {
    timeout(Duration::from_secs(5), async {
        loop {
            let reply = rpc(
                &h.client,
                "session.quota",
                json!({"sessionId":h.session_id}),
            )
            .await;
            if reply["quota"]["status"] == status {
                return reply["quota"].clone();
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("quota never became {status}"))
}

#[tokio::test]
async fn native_quota_refreshes_without_a_model_turn_and_keeps_failures_honest() {
    let h = Harness::new().await;
    let initial = wait_quota(&h, "ready").await;
    assert_eq!(initial["windows"][0]["remainingPercent"], 88);
    assert_eq!(initial["windows"][1]["remainingPercent"], 37);
    assert!(initial["readAtMs"].is_u64());
    assert!(initial.get("unavailableReason").is_none());
    assert!(h.written().iter().all(|v| v["type"] != "user"));

    std::fs::write(
        h.root.path().join("quota.json"),
        r#"{"rate_limits":{"five_hour":{"utilization":100},"seven_day":{"utilization":72}}}"#,
    )
    .unwrap();
    let turn = h.start("quick").await;
    h.wait_for_completion(&turn, Duration::from_secs(5)).await;
    let next = wait_quota(&h, "ready").await;
    assert_eq!(next["windows"][0]["remainingPercent"], 0);
    assert_eq!(next["windows"][1]["remainingPercent"], 28);
    assert!(next["revision"].as_u64() > initial["revision"].as_u64());

    for (body, status, reason) in [
        (r#"{"fixture_error":true}"#, "error", "control_error"),
        (
            r#"{"rate_limits_available":true,"rate_limits":null}"#,
            "unavailable",
            "native_unavailable",
        ),
        (
            r#"{"rate_limits_available":false,"rate_limits":null}"#,
            "unavailable",
            "unavailable_for_auth",
        ),
        (
            r#"{"rate_limits":{"five_hour":null}}"#,
            "unavailable",
            "no_windows",
        ),
    ] {
        std::fs::write(h.root.path().join("quota.json"), body).unwrap();
        rpc(
            &h.client,
            "session.quota",
            json!({"sessionId":h.session_id,"refresh":true}),
        )
        .await;
        let stale = wait_quota(&h, status).await;
        assert_eq!(stale["unavailableReason"], reason);
        assert_eq!(stale["windows"], next["windows"]);
        assert_eq!(stale["readAtMs"], next["readAtMs"]);
        assert!(!stale.to_string().contains("PRIVATE"));
    }
    std::fs::write(
        h.root.path().join("quota.json"),
        r#"{"rate_limits":{"five_hour":{"utilization":15},"seven_day":{"utilization":64}}}"#,
    )
    .unwrap();
    rpc(
        &h.client,
        "session.quota",
        json!({"sessionId":h.session_id,"refresh":true}),
    )
    .await;
    let recovered = wait_quota(&h, "ready").await;
    assert!(recovered.get("unavailableReason").is_none());
    assert_eq!(recovered["windows"][0]["remainingPercent"], 85);
    let snapshot = rpc(
        &h.client,
        "session.snapshot",
        json!({"sessionId":h.session_id}),
    )
    .await;
    assert_eq!(snapshot["turns"].as_array().unwrap().len(), 1);
    let journal = h.events().await;
    assert!(!format!("{journal:?}").contains("remainingPercent"));
    let state = std::fs::read_to_string(h.root.path().join("state/state.json")).unwrap();
    assert!(!state.contains("remainingPercent"));
    h.stop().await;
}

#[tokio::test]
async fn quota_refreshes_coalesce_and_late_replies_cannot_revive_a_closed_session() {
    let mut h = Harness::new().await;
    wait_quota(&h, "ready").await;
    std::fs::write(h.root.path().join("hold-quota"), "").unwrap();
    for _ in 0..8 {
        rpc(
            &h.client,
            "session.quota",
            json!({"sessionId":h.session_id,"refresh":true}),
        )
        .await;
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    let calls = h
        .written()
        .iter()
        .filter(|v| v["request"]["subtype"] == "get_usage")
        .count();
    assert_eq!(calls, 2, "one initial query and one in flight");
    rpc(
        &h.client,
        "session.close",
        json!({"sessionId":h.session_id}),
    )
    .await;
    std::fs::remove_file(h.root.path().join("hold-quota")).unwrap();
    let mut saw_closed = false;
    while let Ok(Some(message)) = timeout(Duration::from_millis(400), h.inbox.recv()).await {
        if let RpcInbound::Notification(notification) = message
            && notification.method == "session.quota"
        {
            let status = &notification.params["quota"]["status"];
            assert!(
                !saw_closed || status == "closed",
                "late reading after close"
            );
            saw_closed |= status == "closed";
        }
    }
    assert!(saw_closed);
    h.stop().await;
}

/// A follow-up that cannot be written is reported as a failure, and nothing
/// records it as delivered.
#[tokio::test]
async fn a_follow_up_that_cannot_be_written_is_reported() {
    let harness = Harness::new().await;
    let turn_id = harness.start("die").await;
    // The stand-in exits on this prompt; wait for the pipe to close.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let error = harness
        .steer(&turn_id, "into a closed process")
        .await
        .expect_err("a write to a closed process must be reported");
    // The failure has to be the write that could not happen, not the route
    // claiming it cannot steer at all.
    assert!(
        !error.contains("not supported"),
        "a write failure must not read as an unsupported route: {error}"
    );
    assert!(
        error.to_lowercase().contains("pipe") || error.to_lowercase().contains("clos"),
        "{error}"
    );
    assert!(harness.of_type(&turn_id, "turn_steered").await.is_empty());
    harness.stop().await;
}

async fn task_snapshot(h: &Harness) -> Value {
    rpc(
        &h.client,
        "session.snapshot",
        json!({"sessionId":h.session_id}),
    )
    .await
}

async fn wait_task(h: &Harness, status: Option<&str>) -> Value {
    timeout(Duration::from_secs(5), async {
        loop {
            let snapshot = task_snapshot(h).await;
            if let Some(task) = snapshot["tasks"]["items"]
                .as_array()
                .and_then(|items| items.iter().find(|task| task["id"] == "task-1"))
                && status.is_none_or(|expected| task["status"] == expected)
            {
                return task.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("task observation")
}

#[tokio::test]
async fn background_task_result_does_not_complete_the_next_turn_and_survives_resume() {
    let h = Harness::new().await;
    let turn = h.start("task-flow").await;
    let task = wait_task(&h, None).await;
    assert_eq!(task["originTurnId"], turn);
    let tool = task["toolCallId"].clone();
    assert!(tool.is_string());
    assert_eq!(
        rpc(
            &h.client,
            "task.background",
            json!({"sessionId":h.session_id,"toolCallId":tool})
        )
        .await["accepted"],
        true
    );
    h.wait_for_completion(&turn, Duration::from_secs(3)).await;
    let snapshot = task_snapshot(&h).await;
    assert_eq!(
        snapshot["tasks"]["liveBackground"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(snapshot["tasks"]["liveBackground"][1]["ambient"], true);
    assert_eq!(snapshot["tasks"]["items"][0]["usage"]["tokens"], 12);
    assert_eq!(
        rpc(
            &h.client,
            "task.stop",
            json!({"sessionId":h.session_id,"taskId":"task-1"})
        )
        .await["accepted"],
        true
    );
    assert!(
        task_snapshot(&h).await["tasks"]["items"][0]["status"].is_null(),
        "an ack is not a stopped event"
    );
    let rejected = h
        .client
        .call(
            "task.stop",
            json!({"sessionId":h.session_id,"taskId":"another-session-task"}),
        )
        .await
        .unwrap_err();
    assert!(rejected.to_string().contains("owned"));
    let next = h.start("hold").await;
    std::fs::write(h.root.path().join("finish-task"), "finish").unwrap();
    let task = wait_task(&h, Some("completed")).await;
    assert_eq!(task["originTurnId"], turn);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let snapshot = task_snapshot(&h).await;
    assert!(
        snapshot["tasks"]["liveBackground"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(snapshot["tasks"]["lastMessage"], "Task reply");
    assert!(h.of_type(&next, "turn_completed").await.is_empty());
    assert!(h.of_type(&next, "context_usage").await.is_empty());
    let events = h.events().await;
    assert!(
        events
            .iter()
            .filter(|event| event["event"]["type"] == "tasks_changed")
            .all(|event| event["turnId"].is_null())
    );
    rpc(
        &h.client,
        "turn.cancel",
        json!({"sessionId":h.session_id,"turnId":next}),
    )
    .await;
    h.wait_for_completion(&next, Duration::from_secs(3)).await;
    rpc(
        &h.client,
        "session.close",
        json!({"sessionId":h.session_id}),
    )
    .await;
    let reopened = rpc(&h.client, "session.open", json!({"sessionId":h.session_id})).await;
    assert!(
        reopened["snapshot"]["tasks"]["liveBackground"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        reopened["snapshot"]["tasks"]["items"][0]["summary"],
        "Background result"
    );
    assert!(
        h.client
            .call(
                "task.stop",
                json!({"sessionId":h.session_id,"taskId":"task-1"})
            )
            .await
            .is_err()
    );
    h.stop().await;
}

#[tokio::test]
async fn task_notifications_and_preemption_do_not_settle_a_held_steering_result() {
    let h = Harness::new().await;
    let turn = h.start("task-noise").await;
    h.steer(&turn, "follow-up").await.unwrap();
    timeout(Duration::from_secs(3), async {
        loop {
            if task_snapshot(&h).await["tasks"]["items"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(h.of_type(&turn, "turn_completed").await.is_empty());
    std::fs::write(h.root.path().join("release"), "continue").unwrap();
    h.wait_for_completion(&turn, Duration::from_secs(3)).await;
    assert_eq!(h.of_type(&turn, "turn_completed").await.len(), 1);
    h.stop().await;
}

#[tokio::test]
async fn task_controls_keep_vendor_refusals_and_reject_foreign_tool_ids() {
    let h = Harness::new().await;
    h.start("task-refused").await;
    let task = wait_task(&h, None).await;
    let error = h
        .client
        .call(
            "task.background",
            json!({"sessionId":h.session_id,"toolCallId":task["toolCallId"]}),
        )
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("fixture: backgrounding disabled")
    );
    let error = h
        .client
        .call(
            "task.background",
            json!({"sessionId":h.session_id,"toolCallId":synchord_protocol::ToolCallId::new()}),
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("foreground task"));
    h.stop().await;
}

/// Claude answers a task notification with a generation of its own. While no
/// turn is running, that reply becomes a turn the Agent began, labelled with
/// the notification, instead of reaching only the task strip; it ends on its
/// own result and the user's next turn runs as usual.
#[tokio::test]
async fn task_completion_while_idle_becomes_a_turn_the_agent_began() {
    let h = Harness::new().await;
    let turn = h.start("task-flow").await;
    let task = wait_task(&h, None).await;
    rpc(
        &h.client,
        "task.background",
        json!({"sessionId":h.session_id,"toolCallId":task["toolCallId"]}),
    )
    .await;
    h.wait_for_completion(&turn, Duration::from_secs(3)).await;
    // The reply streams, as a real generation does.
    std::fs::write(h.root.path().join("stream-reply"), "stream").unwrap();
    std::fs::write(h.root.path().join("finish-task"), "finish").unwrap();
    wait_task(&h, Some("completed")).await;
    let background = timeout(Duration::from_secs(5), async {
        loop {
            let started: Vec<Value> = h
                .events()
                .await
                .into_iter()
                .filter(|event| event["event"]["type"] == "turn_started" && event["turnId"] != turn)
                .collect();
            if let Some(event) = started.first() {
                return event.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the reply began a turn");
    let background_turn = background["turnId"].clone();
    assert_eq!(background["event"]["prompt"], "");
    assert_eq!(
        background["event"]["origin"],
        json!({"type":"background_task","summary":"Background result"})
    );
    let completed = h
        .wait_for_completion(&background_turn, Duration::from_secs(3))
        .await;
    assert_eq!(completed["status"], "completed");
    let chunks: Vec<String> = h
        .of_type(&background_turn, "agent_message_chunk")
        .await
        .iter()
        .map(|event| event["text"].as_str().unwrap().to_owned())
        .collect();
    // Streamed into the turn, and not repeated from the result.
    assert_eq!(chunks, ["Task ", "reply"]);
    let snapshot = task_snapshot(&h).await;
    assert_eq!(snapshot["runtime"], "ready");
    assert_eq!(snapshot["turns"].as_array().unwrap().len(), 2);
    assert_eq!(
        snapshot["tasks"]["items"][0]["outputFile"],
        "/tmp/fixture-task.output"
    );
    assert_eq!(snapshot["tasks"]["lastMessage"], "Task reply");
    assert_eq!(h.of_type(&turn, "turn_completed").await.len(), 1);
    // The user's next turn is theirs again, not a continuation of the reply.
    let next = h.start("quick after the reply").await;
    let ended = h.wait_for_completion(&next, Duration::from_secs(3)).await;
    assert_eq!(ended["status"], "completed");
    assert_eq!(h.of_type(&background_turn, "turn_completed").await.len(), 1);
    h.stop().await;
}

/// Claude's own `/goal` runs every step in one turn. What was lost is kept:
/// the command's own output, and each evaluator verdict, quoted where Claude
/// received it; each step starts a paragraph instead of running on.
#[tokio::test]
async fn a_claude_goal_keeps_its_output_verdicts_and_steps_apart() {
    let h = Harness::new().await;
    let turn = h.start("/goal done.txt exists").await;
    let completed = h.wait_for_completion(&turn, Duration::from_secs(3)).await;
    assert_eq!(completed["status"], "completed");
    let text: String = h
        .of_type(&turn, "agent_message_chunk")
        .await
        .iter()
        .map(|event| event["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        text,
        "Goal set: done.txt exists\n\nSTEP-1\n\n> **Stop hook feedback**\n> Write done.txt first.\n\nSTEP-2"
    );
    // The reply is Claude's, not a command Synchord answered.
    assert!(h.of_type(&turn, "command_output").await.is_empty());
    h.stop().await;
}

/// A generation Claude begins with no task notification pending is a turn
/// the Agent began, not one claimed for a background task.
#[tokio::test]
async fn a_generation_without_a_notification_is_not_claimed_for_a_task() {
    let h = Harness::new().await;
    let turn = h.start("agent-begins").await;
    h.wait_for_completion(&turn, Duration::from_secs(3)).await;
    let own = timeout(Duration::from_secs(5), async {
        loop {
            let started: Vec<Value> = h
                .events()
                .await
                .into_iter()
                .filter(|event| event["event"]["type"] == "turn_started" && event["turnId"] != turn)
                .collect();
            if let Some(event) = started.first() {
                return event.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the generation began a turn");
    assert_eq!(own["event"]["origin"], json!({"type":"agent"}));
    let own_turn = own["turnId"].clone();
    h.wait_for_completion(&own_turn, Duration::from_secs(3))
        .await;
    let chunks: Vec<String> = h
        .of_type(&own_turn, "agent_message_chunk")
        .await
        .iter()
        .map(|event| event["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(chunks, ["On my own"]);
    h.stop().await;
}

#[tokio::test]
async fn a_turn_the_agent_began_can_be_stopped_like_any_other() {
    let h = Harness::new().await;
    let turn = h.start("task-flow").await;
    let task = wait_task(&h, None).await;
    rpc(
        &h.client,
        "task.background",
        json!({"sessionId":h.session_id,"toolCallId":task["toolCallId"]}),
    )
    .await;
    h.wait_for_completion(&turn, Duration::from_secs(3)).await;
    std::fs::write(h.root.path().join("hold-reply"), "hold").unwrap();
    std::fs::write(h.root.path().join("finish-task"), "finish").unwrap();
    let background_turn =
        timeout(Duration::from_secs(5), async {
            loop {
                if let Some(event) = h.events().await.into_iter().find(|event| {
                    event["event"]["type"] == "turn_started" && event["turnId"] != turn
                }) {
                    return event["turnId"].clone();
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the reply began a turn");
    assert_eq!(
        rpc(
            &h.client,
            "turn.cancel",
            json!({"sessionId":h.session_id,"turnId":background_turn}),
        )
        .await["cancelled"],
        true
    );
    let ended = h
        .wait_for_completion(&background_turn, Duration::from_secs(3))
        .await;
    assert_eq!(ended["status"], "cancelled");
    assert!(
        h.written()
            .iter()
            .any(|frame| frame["request"]["subtype"] == "interrupt")
    );
    assert_eq!(task_snapshot(&h).await["runtime"], "ready");
    h.stop().await;
}
