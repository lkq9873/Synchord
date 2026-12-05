//! Claude Code's rename both ways through production dispatch: a Synchord
//! rename reaches Claude Code as `rename_session` (`title`,
//! `source: "host"`, the native session id), and a rename made in Claude
//! Code (`/rename`, forwarded now both directions hold) is read back from
//! its transcript's `custom-title` as the person's own title, which no
//! generated title replaces. Stand-in `claude`; no login, no model.
//! The acceptance home's Claude Code is signed out, so no real check was
//! run for this slice.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

const CLAUDE: &str = r#"#!/usr/bin/python3
import sys,json,os
if '--version' in sys.argv:
    print('2.1.300 (Claude Code)');sys.exit(0)
home=os.environ['HOME']
def arg(name):
    return sys.argv[sys.argv.index(name)+1] if name in sys.argv else None
native=arg('--session-id') or arg('--resume') or 'fixture-session'
project=os.path.join(home,'.claude','projects','fixture-project')
os.makedirs(project,exist_ok=True)
transcript=os.path.join(project,native+'.jsonl')
def log(kind,value):
    open(home+'/calls.jsonl','a').write(json.dumps({'kind':kind,'value':value})+'\n')
def append(entry):
    open(transcript,'a').write(json.dumps(entry)+'\n')
def send(v):print(json.dumps(v),flush=True)
def control(rid,resp):send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
def finish():send({'type':'result','subtype':'success','result':'done','is_error':False,'stop_reason':'end_turn'})
models=[{'value':'default','displayName':'Opus','supportedEffortLevels':['low','high']}]
commands=[{'name':'rename','description':'Rename the session','argumentHint':'[name]','aliases':['name']}]
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    if q.get('type')=='control_request':
        rid=q.get('request_id');req=q.get('request',{});sub=req.get('subtype')
        if sub in('initialize','list_models'):control(rid,{'models':models,'commands':commands})
        elif sub=='get_settings':control(rid,{'effective':{},'sources':[],'applied':{'model':'default','effort':'high'}})
        elif sub=='generate_session_title':
            log('title',{'description':req.get('description'),'persist':req.get('persist')})
            append({'type':'ai-title','aiTitle':'Generated Name','sessionId':native})
            control(rid,{'title':'Generated Name'})
        elif sub=='rename_session':
            log('rename',{'title':req.get('title'),'source':req.get('source'),'session_id':req.get('session_id')})
            append({'type':'custom-title','customTitle':req.get('title'),'sessionId':native})
            control(rid,{})
        else:control(rid,{})
    elif q.get('type')=='user':
        content=q.get('message',{}).get('content','')
        text=content if isinstance(content,str) else ''.join(b.get('text','') for b in content if isinstance(b,dict))
        log('user',{'text':text})
        append({'type':'user','uuid':q.get('uuid'),'sessionId':native,'message':q.get('message')})
        if text.startswith('/rename'):
            title=text[len('/rename'):].strip()
            if title:append({'type':'custom-title','customTitle':title,'sessionId':native})
        finish()
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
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
        .await
    }

    async fn start(&self, session: &Value, prompt: &str) -> Value {
        self.call("turn.start", json!({"sessionId":session,"prompt":prompt}))
            .await["turnId"]
            .clone()
    }

    async fn ended(&self, session: &Value, turn: &Value) -> Option<Value> {
        self.call("session.events", json!({"sessionId":session,"afterSeq":0}))
            .await["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| &event["turnId"] == turn && event["event"]["type"] == "turn_completed")
            .map(|event| event["event"]["status"].clone())
    }

    async fn until_ended(&self, session: &Value, turn: &Value) -> Value {
        timeout(Duration::from_secs(15), async {
            loop {
                if let Some(status) = self.ended(session, turn).await {
                    return status;
                }
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the turn ends")
    }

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

    async fn until_saved(&self, session: &Value, title: &str) -> (Value, Value) {
        timeout(Duration::from_secs(10), async {
            loop {
                let saved = self.saved(session).await;
                if saved.0 == title {
                    return saved;
                }
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the title is read back")
    }

    fn logged(&self, kind: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|call| call["kind"] == kind)
            .map(|call| call["value"].clone())
            .collect()
    }

    async fn stop(mut self) {
        let _ = self.client.call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

#[tokio::test]
async fn a_synchord_rename_is_sent_to_claude_code() {
    let h = Harness::new().await;
    let created = h.create().await;
    let session = created["snapshot"]["sessionId"].clone();
    // `/rename` is offered as Claude Code's own command now, not held back.
    let rename = created["snapshot"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "rename")
        .expect("rename is offered");
    assert_eq!(rename["action"], json!({"type": "prompt"}), "{rename}");

    let updated = h
        .call(
            "session.update",
            json!({"sessionId":session,"title":"Release checklist"}),
        )
        .await;
    assert_eq!(updated["title"], "Release checklist");
    timeout(Duration::from_secs(10), async {
        while h.logged("rename").is_empty() {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("Claude Code is told");
    let renames = h.logged("rename");
    assert_eq!(renames.len(), 1, "{renames:?}");
    assert_eq!(renames[0]["title"], "Release checklist");
    assert_eq!(renames[0]["source"], "host");
    // The native id it names is the session whose transcript Claude keeps.
    let project = h.root.path().join(".claude/projects/fixture-project");
    let stems: Vec<String> = std::fs::read_dir(&project)
        .unwrap()
        .map(|entry| {
            entry
                .unwrap()
                .path()
                .file_stem()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(stems, vec![renames[0]["session_id"].as_str().unwrap()]);
    h.stop().await;
}

#[tokio::test]
async fn a_rename_made_in_claude_code_is_read_back_as_the_persons() {
    let h = Harness::new().await;
    let session = h.create().await["snapshot"]["sessionId"].clone();
    let turn = h.start(&session, "/rename Native Name").await;
    // Forwarded, not refused as unavailable.
    assert_eq!(h.until_ended(&session, &turn).await, "completed");
    assert_eq!(
        h.logged("user"),
        vec![json!({"text": "/rename Native Name"})]
    );
    assert_eq!(
        h.until_saved(&session, "Native Name").await,
        (json!("Native Name"), json!("user"))
    );

    // A later ordinary turn asks for no generated title over it, and the
    // name stands.
    let next = h.start(&session, "And the password reset endpoint").await;
    h.until_ended(&session, &next).await;
    assert_eq!(
        h.saved(&session).await,
        (json!("Native Name"), json!("user"))
    );
    h.stop().await;
}
