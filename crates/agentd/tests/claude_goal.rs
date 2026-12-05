//! Claude Code's `/goal` on the goal strip, through production dispatch,
//! against a stand-in `claude` that keeps its transcript the way Claude Code
//! 2.1.329 does (measured with the real CLI and a loopback model): a
//! `goal_status` sentinel the moment a goal is set, before its first step; the
//! evaluator's verdict when a step ends; `/goal clear` writing a sentinel only
//! while a goal is active and answering "No goal set" otherwise. Pursuing the
//! goal is one turn: the Stop hook keeps it going. No vendor login, model
//! invocation or subscription usage is involved.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const CLAUDE: &str = r#"#!/usr/bin/python3
import sys,json,os,threading,time
if '--version' in sys.argv:
    print('2.1.329 (Claude Code)');sys.exit(0)
home=os.environ['HOME']
session=sys.argv[sys.argv.index('--session-id')+1] if '--session-id' in sys.argv else sys.argv[sys.argv.index('--resume')+1]
os.makedirs(home+'/.claude/projects/-ws',exist_ok=True)
record=open(home+'/.claude/projects/-ws/'+session+'.jsonl','a')
frames=open(home+'/frames.jsonl','a')
lock=threading.Lock()
active={'condition':None}
def send(v):
    with lock:print(json.dumps(v),flush=True)
def control(rid,resp):
    send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
def status(**fields):
    record.write(json.dumps({'type':'attachment','attachment':{'type':'goal_status',**fields}})+'\n');record.flush()
def text(body):
    send({'type':'stream_event','event':{'delta':{'type':'text_delta','text':body}}})
def local(body):
    send({'type':'assistant','message':{'model':'<synthetic>','role':'assistant','content':[{'type':'text','text':body}]},
          'local_command_source':'<local-command-stdout>'+body+'</local-command-stdout>'})
def result():
    send({'type':'result','subtype':'success','result':'done','is_error':False,'stop_reason':'end_turn'})
    send({'type':'system','subtype':'session_state_changed','state':'idle'})
def pursue(condition):
    local('Goal set: '+condition)
    send({'type':'stream_event','event':{'type':'message_start','message':{}}});text('STEP-1')
    # The step lasts until the test ends it; the evaluator then finds the condition met.
    while not os.path.exists(home+'/finish-step'):time.sleep(0.01)
    if active['condition']==condition:
        active['condition']=None
        status(met=True,condition=condition,reason='It is there.',iterations=1,durationMs=1000,tokens=10)
    result()
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    if q.get('type')=='control_request':
        rid=q.get('request_id');sub=q.get('request',{}).get('subtype')
        control(rid,{'models':[{'value':'default','displayName':'Stand-in'}]} if sub=='initialize' else {})
        continue
    if q.get('type')!='user':continue
    content=q.get('message',{}).get('content','')
    if not isinstance(content,str):content=' '.join(b.get('text','') for b in content if isinstance(b,dict))
    frames.write(json.dumps(content)+'\n');frames.flush()
    if content.strip()=='/goal clear':
        if active['condition'] is None:local('No goal set')
        else:
            status(met=True,sentinel=True,condition=active['condition'])
            local('Goal cleared: '+active['condition']);active['condition']=None
        result()
    elif content.startswith('/goal '):
        condition=content[6:].strip()
        active['condition']=condition
        status(met=False,sentinel=True,condition=condition)
        threading.Thread(target=pursue,args=(condition,),daemon=True).start()
    else:
        text('ok');result()
"#;

struct Harness {
    root: tempfile::TempDir,
    _child: Child,
    client: RpcClient,
    inbox: RpcInbox,
    session_id: Value,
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
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let created = rpc(
            &client,
            "session.create",
            json!({"workspacePath":root.path(),"agent":"claude","transport":"native"}),
        )
        .await
        .unwrap();
        let session_id = created["snapshot"]["sessionId"].clone();
        Self {
            root,
            _child: child,
            client,
            inbox,
            session_id,
        }
    }

    async fn goal(&self, action: Value) -> Result<Value, String> {
        rpc(
            &self.client,
            "session.setGoal",
            json!({"sessionId":self.session_id,"action":action}),
        )
        .await
    }

    /// The next event `wanted` accepts, within `wait`.
    async fn event(&mut self, wait: Duration, wanted: impl Fn(&Value) -> bool) -> Option<Value> {
        timeout(wait, async {
            loop {
                if let RpcInbound::Notification(notification) =
                    self.inbox.recv().await.expect("agentd stays connected")
                    && notification.method == "session.event"
                {
                    let event = &notification.params["event"]["event"];
                    if wanted(event) {
                        return event.clone();
                    }
                }
            }
        })
        .await
        .ok()
    }

    /// Set a goal and wait for Claude Code's first step toward it: the turn runs.
    async fn pursuing(&mut self) {
        self.goal(json!({"type":"set","objective":"done.txt exists"}))
            .await
            .unwrap();
        self.event(Duration::from_secs(10), |event| {
            event["type"] == "agent_message_chunk"
                && event["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("STEP-1"))
        })
        .await
        .expect("Claude Code's first step");
    }

    /// What Claude Code was sent as the person's words.
    fn sent(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.path().join("frames.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .map_err(|error| error.to_string())
}

/// Claude Code holds the goal from the moment it is set, and pursuing it is
/// that same turn: the strip has it while the turn runs, not only after.
#[tokio::test]
async fn a_goal_is_on_the_strip_while_claude_code_pursues_it() {
    let mut h = Harness::new().await;
    h.goal(json!({"type":"set","objective":"done.txt exists"}))
        .await
        .unwrap();
    let goal = h
        .event(Duration::from_secs(5), |event| {
            event["type"] == "goal_changed"
        })
        .await
        .expect("no goal was said while its turn ran");
    assert_eq!(goal["goal"]["status"], "active", "{goal}");
    assert_eq!(goal["goal"]["objective"], "done.txt exists");
}

/// Clear, sent while Claude Code pursues the goal, is refused in words or
/// reaches Claude Code. It does not answer that there is nothing to clear.
#[tokio::test]
async fn clear_while_the_goal_is_pursued_does_not_answer_for_nothing() {
    let mut h = Harness::new().await;
    h.pursuing().await;
    let cleared = h.goal(json!({"type":"clear"})).await;
    let reached = h.sent().iter().any(|words| words.trim() == "/goal clear");
    assert!(
        cleared.is_err() || reached,
        "clear answered {cleared:?}, and Claude Code, still pursuing the goal, was sent only {:?}",
        h.sent()
    );
}

/// A goal that was met leaves the strip when the person clears it: Claude
/// Code has none left to clear and writes nothing for it.
#[tokio::test]
async fn a_goal_that_was_met_is_cleared_from_the_strip() {
    let mut h = Harness::new().await;
    h.pursuing().await;
    std::fs::write(h.root.path().join("finish-step"), "").unwrap();
    let met = h
        .event(Duration::from_secs(10), |event| {
            event["type"] == "goal_changed"
        })
        .await
        .expect("the evaluator's verdict");
    assert_eq!(met["goal"]["status"], "complete", "{met}");
    h.goal(json!({"type":"clear"})).await.unwrap();
    let cleared = h
        .event(Duration::from_secs(5), |event| {
            event["type"] == "goal_changed"
        })
        .await;
    assert!(
        cleared
            .as_ref()
            .is_some_and(|event| event["goal"].is_null()),
        "after Clear the strip's goal is still the met one (said since: {cleared:?}); Claude Code was sent {:?}",
        h.sent()
    );
}
