//! A turn Claude Code's CLI writes into a conversation Synchord holds is read
//! by Synchord's next send: the conversation is opened again first
//! (`native_reload`; measured with the real CLI on 2026-11-19). Stand-in `claude`; no login, no model.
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
log('launch',{'resume':arg('--resume'),'session':arg('--session-id')})
models=[{'value':'default','displayName':'Opus','supportedEffortLevels':['low','high']}]
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    if q.get('type')=='control_request':
        rid=q.get('request_id');req=q.get('request',{});sub=req.get('subtype')
        if sub in('initialize','list_models'):control(rid,{'models':models,'commands':[]})
        elif sub=='get_settings':control(rid,{'effective':{},'sources':[],'applied':{'model':'default','effort':'high'}})
        else:control(rid,{})
    elif q.get('type')=='user':
        append({'type':'user','uuid':q.get('uuid'),'sessionId':native,'message':q.get('message')})
        append({'type':'assistant','sessionId':native,'message':{'role':'assistant','content':[{'type':'text','text':'done'}]}})
        send({'type':'result','subtype':'success','result':'done','is_error':False,'stop_reason':'end_turn'})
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
        timeout(Duration::from_secs(20), self.client.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} timed out"))
            .unwrap_or_else(|error| panic!("{method} failed: {error}"))
    }

    /// One turn, from its start to its end.
    async fn turn(&self, session: &Value, prompt: &str) {
        let turn = self
            .call("turn.start", json!({"sessionId":session,"prompt":prompt}))
            .await["turnId"]
            .clone();
        timeout(Duration::from_secs(15), async {
            loop {
                let events = self
                    .call("session.events", json!({"sessionId":session,"afterSeq":0}))
                    .await;
                if events["events"].as_array().unwrap().iter().any(|event| {
                    event["turnId"] == turn && event["event"]["type"] == "turn_completed"
                }) {
                    return;
                }
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the turn ends");
    }

    fn launches(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|call| call["kind"] == "launch")
            .map(|call| call["value"].clone())
            .collect()
    }

    fn transcript(&self) -> std::path::PathBuf {
        let project = self.root.path().join(".claude/projects/fixture-project");
        std::fs::read_dir(project)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
            .expect("the conversation's transcript")
    }

    async fn stop(mut self) {
        let _ = self.client.call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

#[tokio::test]
async fn a_turn_the_cli_wrote_is_read_by_opening_the_conversation_again_before_the_next_send() {
    let h = Harness::new().await;
    let created = h
        .call(
            "session.create",
            json!({"workspacePath":h.root.path(),"agent":"claude","transport":"native"}),
        )
        .await;
    let session = created["snapshot"]["sessionId"].clone();
    h.turn(&session, "From Synchord").await;
    assert_eq!(h.launches().len(), 1);
    // Synchord notes the record once its turn has settled.
    sleep(Duration::from_millis(2500)).await;
    // The CLI answers in the same conversation meanwhile.
    let transcript = h.transcript();
    let mut text = std::fs::read_to_string(&transcript).unwrap();
    for entry in [
        json!({"type":"user","message":{"role":"user","content":"From the CLI"}}),
        json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Seen"}]}}),
    ] {
        text.push_str(&format!("{entry}\n"));
    }
    std::fs::write(&transcript, text).unwrap();
    h.turn(&session, "From Synchord again").await;
    let launches = h.launches();
    assert_eq!(launches.len(), 2, "{launches:?}");
    let native = transcript
        .file_stem()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(launches[1]["resume"], native.as_str(), "{launches:?}");
    // Nothing written outside since: the next send goes to the same process.
    sleep(Duration::from_millis(2500)).await;
    let title = json!({"type":"ai-title","aiTitle":"Named","sessionId":native});
    let mut text = std::fs::read_to_string(&transcript).unwrap();
    text.push_str(&format!("{title}\n"));
    std::fs::write(&transcript, text).unwrap();
    h.turn(&session, "And once more").await;
    assert_eq!(h.launches().len(), 2, "{:?}", h.launches());
    h.stop().await;
}
