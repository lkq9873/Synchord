//! `/hooks` for Claude Code through production dispatch: the hooks its
//! settings configure, read from `get_settings` and shown as a command's
//! output, with no model call. An isolated stand-in `claude` that answers
//! `get_settings` the way Claude Code 2.1.280 did on 2026-09-26; no account,
//! model or subscription use.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const CLAUDE: &str = r#"#!/usr/bin/python3
import sys,json,os
if '--version' in sys.argv:
    print('2.1.280 (Claude Code)');sys.exit(0)
log=open(os.environ['HOME']+'/frames.jsonl','a')
def send(v):print(json.dumps(v),flush=True)
def control(rid,resp):
    send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
SETTINGS={'applied':{'model':'claude-haiku-4-5-20251001'},'effective':{},'sources':[
    {'source':'userSettings','path':None,'settings':{'hooks':{'PreToolUse':[{'matcher':'Bash','hooks':[
        {'type':'command','command':'echo user-pre','timeout':5}]}]}}},
    {'source':'projectSettings','path':None,'settings':{'hooks':{'Stop':[{'hooks':[
        {'type':'prompt','prompt':'Check the tests ran.'}]}]},
        'permissions':{'deny':['Bash(rm -rf:*)'],'allow':['Bash(npm test)']}}}]}
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    log.write(json.dumps(q)+'\n');log.flush()
    if q.get('type')=='control_request':
        rid=q.get('request_id');sub=q.get('request',{}).get('subtype')
        if sub=='initialize':
            control(rid,{'models':[{'value':'default','displayName':'Stand-in'}]})
        elif sub=='get_settings':
            control(rid,SETTINGS)
        else:control(rid,{})
        continue
    if q.get('type')=='user':
        send({'type':'result','subtype':'success','result':'a model answered','is_error':False,'stop_reason':'completed'})
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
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
        let (client, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        let created = rpc(
            &client,
            "session.create",
            json!({"workspacePath":root.path(),"agent":"claude","transport":"native"}),
        )
        .await
        .unwrap();
        let hooks = created["snapshot"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|command| command["name"] == "hooks")
            .cloned()
            .expect("/hooks is offered");
        assert_eq!(hooks["action"]["type"], "prompt");
        let session_id = created["snapshot"]["sessionId"].clone();
        Self {
            root,
            child,
            client,
            session_id,
        }
    }

    async fn events(&self) -> Vec<Value> {
        rpc(
            &self.client,
            "session.events",
            json!({"sessionId":self.session_id,"afterSeq":0}),
        )
        .await
        .unwrap()["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    /// What Synchord wrote to the stand-in's input.
    fn frames(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("frames.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn hooks_and_permissions_list_the_settings_without_a_model_call() {
    let mut h = Harness::new().await;
    let turn = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session_id,"prompt":"/hooks"}),
    )
    .await
    .unwrap()["turnId"]
        .clone();
    let events = timeout(Duration::from_secs(10), async {
        loop {
            let events = h.events().await;
            if events
                .iter()
                .any(|event| event["turnId"] == turn && event["event"]["type"] == "turn_completed")
            {
                return events;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the command's turn ends");
    let output = events
        .iter()
        .find(|event| event["turnId"] == turn && event["event"]["type"] == "command_output")
        .expect("the hooks are shown")["event"]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        output.contains("| User | PreToolUse | Bash | `echo user-pre` | 5 s |"),
        "{output}"
    );
    assert!(
        output.contains("| Project | Stop | — | Prompt: Check the tests ran. | — |"),
        "{output}"
    );
    let completed = events
        .iter()
        .find(|event| event["turnId"] == turn && event["event"]["type"] == "turn_completed")
        .unwrap();
    assert_eq!(completed["event"]["status"], "completed");
    let frames = h.frames();
    assert!(
        frames
            .iter()
            .any(|frame| frame["request"]["subtype"] == "get_settings")
    );
    assert!(
        !frames.iter().any(|frame| frame["type"] == "user"),
        "no model call: {frames:#?}"
    );

    // `/permissions` opens the rules' editor, which reads the settings files
    // themselves; it is never a turn.
    let refused = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session_id,"prompt":"/permissions"}),
    )
    .await
    .unwrap_err();
    assert!(refused.contains("not a prompt"), "{refused}");
    std::fs::create_dir_all(h.root.path().join(".claude")).unwrap();
    std::fs::write(
        h.root.path().join(".claude/settings.json"),
        r#"{"permissions":{"deny":["Bash(rm -rf:*)"],"allow":["Bash(npm test)"]}}"#,
    )
    .unwrap();
    let rules = rpc(
        &h.client,
        "agent.permissions.read",
        json!({"agent":"claude","workspacePath":h.root.path()}),
    )
    .await
    .unwrap();
    let project = &rules["files"][1];
    assert_eq!(project["scope"], "project");
    assert_eq!(project["deny"], json!(["Bash(rm -rf:*)"]));
    assert_eq!(project["allow"], json!(["Bash(npm test)"]));
    assert!(!h.frames().iter().any(|frame| frame["type"] == "user"));

    let refused = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session_id,"prompt":"/hooks add something"}),
    )
    .await
    .unwrap_err();
    assert!(refused.contains("takes no argument"), "{refused}");
    let _ = rpc(&h.client, "agentd.shutdown", json!({})).await;
    let _ = timeout(Duration::from_secs(5), h.child.wait()).await;
}
