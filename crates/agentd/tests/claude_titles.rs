//! A Claude Code conversation's title. Print mode never names a session by
//! itself (none of the user's `sdk-cli` transcripts had a title),
//! so as the first prompt is sent Synchord asks Claude Code for its own, as
//! its desktop app asks (`generate_session_title`, kept with `persist`).
//!
//! The production native adapter and title watcher, against an isolated
//! stand-in `claude`. No vendor login, model invocation or usage.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

const CLAUDE: &str = r#"#!/usr/bin/python3
import sys,json,os,threading
if '--version' in sys.argv:
    print('2.1.300 (Claude Code)');sys.exit(0)
home=os.environ['HOME']
lock=threading.Lock()
def log(kind,value):
    with lock:open(home+'/calls.jsonl','a').write(json.dumps({'kind':kind,'value':value})+'\n')
def send(v):
    with lock:print(json.dumps(v),flush=True)
def control(rid,resp):send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
def finish():send({'type':'result','subtype':'success','result':'done','is_error':False,'stop_reason':'end_turn'})
models=[{'value':'default','displayName':'Opus','supportedEffortLevels':['low','high']}]
# What Claude Code's helper model answers; unset, it could not name one (as signed out).
title=os.environ.get('FIXTURE_TITLE')
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    if q.get('type')=='control_request':
        rid=q.get('request_id');req=q.get('request',{});sub=req.get('subtype')
        if sub in('initialize','list_models'):control(rid,{'models':models})
        elif sub=='get_settings':control(rid,{'effective':{},'sources':[],'applied':{'model':'default','effort':'high'}})
        elif sub=='generate_session_title':
            log('title',{'description':req.get('description'),'persist':req.get('persist')})
            # A helper model's call takes a moment.
            threading.Timer(0.2,control,args=(rid,{'title':title})).start()
        else:control(rid,{})
    elif q.get('type')=='user':
        content=json.dumps(q.get('message',{}).get('content',''))
        # A first turn that runs on: it ends a while after the title came.
        if 'LONG' in content:threading.Timer(3.0,finish).start()
        else:finish()
"#;

const FIRST: &str = "Add rate limiting to the login endpoint, LONG";

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
}

impl Harness {
    async fn new(env: &[(&str, &str)]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let claude = root.path().join("claude");
        std::fs::write(&claude, CLAUDE).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CLAUDE_PATH", &claude);
        for (key, value) in env {
            command.env(key, value);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        Self {
            root,
            child,
            client,
        }
    }

    async fn call(&self, method: &str, params: Value) -> Value {
        timeout(Duration::from_secs(15), self.client.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} timed out"))
            .unwrap_or_else(|error| panic!("{method} failed: {error}"))
    }

    async fn create(&self) -> Value {
        self.call(
            "session.create",
            json!({"workspacePath":self.root.path(),"agent":"claude","transport":"native"}),
        )
        .await["snapshot"]["sessionId"]
            .clone()
    }

    async fn start(&self, session: &Value, prompt: &str) -> Value {
        self.call("turn.start", json!({"sessionId":session,"prompt":prompt}))
            .await["turnId"]
            .clone()
    }

    async fn ended(&self, session: &Value, turn: &Value) -> bool {
        self.call("session.events", json!({"sessionId":session,"afterSeq":0}))
            .await["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| &event["turnId"] == turn && event["event"]["type"] == "turn_completed")
    }

    async fn until_ended(&self, session: &Value, turn: &Value) {
        timeout(Duration::from_secs(15), async {
            while !self.ended(session, turn).await {
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the turn ends");
    }

    /// The conversation as the list has it: its title and whose it is.
    async fn saved(&self, session: &Value) -> (Value, Value) {
        let state = self.call("state.snapshot", json!({})).await;
        let row = state["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| &row["sessionId"] == session)
            .expect("the conversation is saved")
            .clone();
        (row["title"].clone(), row["titleSource"].clone())
    }

    fn asked(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|call| call["kind"] == "title")
            .map(|call| call["value"].clone())
            .collect()
    }

    async fn stop(mut self) {
        let _ = self.client.call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

#[tokio::test]
async fn claude_code_names_a_new_conversation_while_its_first_turn_runs() {
    let h = Harness::new(&[("FIXTURE_TITLE", "Login rate limiting")]).await;
    let session = h.create().await;
    let turn = h.start(&session, FIRST).await;
    let saved = timeout(Duration::from_secs(10), async {
        loop {
            let saved = h.saved(&session).await;
            if saved.0 == "Login rate limiting" {
                return saved;
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("Claude Code's own title");
    // Its own, as it keeps it in its transcript; and before the turn ended.
    assert_eq!(saved.1, "agent");
    assert!(
        !h.ended(&session, &turn).await,
        "named while the first turn runs"
    );
    assert_eq!(
        h.asked(),
        vec![json!({"description": FIRST, "persist": true})]
    );
    h.until_ended(&session, &turn).await;
    // Asked once: a later turn does not ask again.
    let next = h.start(&session, "And the password reset endpoint").await;
    h.until_ended(&session, &next).await;
    assert_eq!(h.asked().len(), 1);
    assert_eq!(h.saved(&session).await.0, "Login rate limiting");
    h.stop().await;
}

#[tokio::test]
async fn a_conversation_claude_code_cannot_name_keeps_its_first_words() {
    let h = Harness::new(&[]).await;
    let session = h.create().await;
    let turn = h.start(&session, FIRST).await;
    h.until_ended(&session, &turn).await;
    assert_eq!(h.asked().len(), 1);
    assert_eq!(h.saved(&session).await, (json!(FIRST), json!("derived")));
    h.stop().await;
}
