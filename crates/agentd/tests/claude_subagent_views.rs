//! Child views through production native stream JSON and passive RPC. All
//! files and transports are synthetic and isolated; no account/model usage.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

// The stand-in takes its cue from the prompt alone. The message around it
// carries the session's and the turn's random ids, and hexadecimal spells
// "bad" about once in a hundred of them: the whole suite then failed on a
// transcript "outside Claude Code projects".
const FIXTURE: &str = r#"#!/usr/bin/python3
import sys,json,os
from pathlib import Path
if '--version' in sys.argv:print('2.1.289 (Claude Code)');sys.exit(0)
def send(v):print(json.dumps(v),flush=True)
native=sys.argv[sys.argv.index('--session-id')+1] if '--session-id' in sys.argv else 'native'
home=Path(os.environ['HOME'])
for line in sys.stdin:
 q=json.loads(line)
 if q.get('type')=='control_request':
  result={'models':[{'value':'default','displayName':'Fixture'}]} if q['request'].get('subtype')=='initialize' else {}
  send({'type':'control_response','response':{'subtype':'success','request_id':q['request_id'],'response':result}});continue
 if q.get('type')!='user':continue
 said=json.dumps(q.get('message'));resume='resume' in said;bad='bad' in said
 tool='agent-resume' if resume else 'agent-tool'
 inp={'prompt':'Next question' if resume else 'Count one','description':'Counter'}
 if resume:inp['resume']='child-native'
 path=home/'.claude/projects/fixture'/native/'subagents/agent-child-native.jsonl'
 path.parent.mkdir(parents=True,exist_ok=True)
 messages=[{'type':'user','uuid':'question','agentId':'child-native','message':{'content':'Count one'}},
  {'type':'assistant','uuid':'child-message','agentId':'child-native','message':{'model':'claude-haiku-child','content':[{'type':'thinking','thinking':'Child reasoning'},{'type':'text','text':'Child answer'},{'type':'tool_use','id':'child-command','name':'Bash','input':{'command':'child-command'}}]}},
  {'type':'user','uuid':'child-output','agentId':'child-native','message':{'content':[{'type':'tool_result','tool_use_id':'child-command','content':'Child tool output'}]}},
  {'type':'assistant','uuid':'history-only','agentId':'child-native','message':{'content':[{'type':'text','text':'History-only answer'}]}}]
 path.write_text(''.join(json.dumps(m)+'\n' for m in messages))
 alias=home/'child.output'
 if not alias.exists():alias.symlink_to(path)
 if bad:
  path=home/'agent-child-native.jsonl';path.write_text(json.dumps({'type':'assistant','uuid':'outside','message':{'content':'OUTSIDE MUST NOT SHOW'}})+'\n');alias=path
 send({'type':'assistant','message':{'content':[{'type':'tool_use','id':tool,'name':'Agent','input':inp}]}})
 send({'type':'system','subtype':'task_started','session_id':native,'task_id':'child-task','tool_use_id':tool,'task_type':'local_agent','description':'Counter','status':'running'})
 send({'type':'user','message':{'content':[{'type':'tool_result','tool_use_id':tool,'content':'Internal launch metadata'}]},'tool_use_result':{'status':'async_launched','isAsync':True,'agentId':'child-native','outputFile':str(alias)}})
 for msg in messages[1:3]:send({**msg,'parent_tool_use_id':tool})
 if 'nested' in said:
  send({'type':'assistant','uuid':'nested-launch','parent_tool_use_id':tool,'message':{'content':[{'type':'tool_use','id':'nested-tool','name':'Agent','input':{'prompt':'Nested question','description':'Nested child'}}]}})
  send({'type':'assistant','uuid':'nested-message','parent_tool_use_id':'nested-tool','message':{'content':[{'type':'text','text':'Nested child answer'}]}})
  send({'type':'user','uuid':'nested-result','parent_tool_use_id':tool,'message':{'content':[{'type':'tool_result','tool_use_id':'nested-tool','content':'Nested child answer'}]},'tool_use_result':{'status':'completed','agentId':'nested-native','content':[{'type':'text','text':'Nested child answer'}]}})
 send({'type':'assistant','parent_tool_use_id':'foreign-tool','message':{'content':[{'type':'text','text':'FOREIGN MUST NOT SHOW'},{'type':'tool_use','id':'foreign-cmd','name':'Bash','input':{'command':'FOREIGN COMMAND'}}]}})
 send({'type':'stream_event','parent_tool_use_id':tool,'event':{'type':'content_block_delta','delta':{'type':'text_delta','text':'DUPLICATE STREAM MUST NOT SHOW'}}})
 if resume:send({'type':'assistant','uuid':'resumed-message','parent_tool_use_id':tool,'message':{'content':[{'type':'text','text':'Resumed child answer'}]}})
 send({'type':'system','subtype':'task_notification','session_id':native,'task_id':'child-task','status':'completed','summary':'Complete','output_file':str(alias)})
 send({'type':'result','subtype':'success','result':'Parent answer','is_error':False,'stop_reason':'completed'})
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    session: Value,
}
async fn call(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .unwrap()
}

async fn daemon(root: &std::path::Path, fixture: Option<&std::path::Path>) -> (Child, RpcClient) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
    command
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root)
        .env("SYNCHORD_STATE_DIR", root.join("state"));
    if let Some(fixture) = fixture {
        command.env("SYNCHORD_CLAUDE_PATH", fixture);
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
    (child, client)
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("claude");
        std::fs::write(&fixture, FIXTURE).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (child, client) = daemon(root.path(), Some(&fixture)).await;
        let created = call(
            &client,
            "session.create",
            json!({"workspacePath":root.path(),"agent":"claude","transport":"native"}),
        )
        .await;
        assert!(
            created["snapshot"]["commands"]
                .as_array()
                .unwrap()
                .iter()
                .any(|command| command["name"] == "subagents"
                    && command["action"]["type"] == "show_subagents")
        );
        Self {
            root,
            child,
            client,
            session: created["snapshot"]["sessionId"].clone(),
        }
    }
    async fn turn(&self, prompt: &str) {
        let started = call(
            &self.client,
            "turn.start",
            json!({"sessionId":self.session,"prompt":prompt}),
        )
        .await;
        timeout(Duration::from_secs(8), async {
            loop {
                let events = self.events().await;
                if events["events"].as_array().unwrap().iter().any(|event| {
                    event["turnId"] == started["turnId"]
                        && event["event"]["type"] == "turn_completed"
                }) {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
    async fn events(&self) -> Value {
        call(
            &self.client,
            "session.events",
            json!({"sessionId":self.session,"afterSeq":0}),
        )
        .await
    }
    async fn list(&self) -> Value {
        call(
            &self.client,
            "session.subagents.list",
            json!({"sessionId":self.session}),
        )
        .await
    }
    async fn read(&self, id: &Value) -> Value {
        call(
            &self.client,
            "session.subagents.read",
            json!({"sessionId":self.session,"subagentId":id}),
        )
        .await
    }
    async fn shutdown(&mut self) {
        call(&self.client, "agentd.shutdown", json!({})).await;
        timeout(Duration::from_secs(3), self.child.wait())
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn forwarded_and_file_messages_have_one_owner_and_resume_keeps_identity() {
    let mut h = Harness::new().await;
    h.turn("count").await;
    let list = h.list().await;
    assert_eq!(list["subagents"].as_array().unwrap().len(), 1);
    let row = &list["subagents"][0];
    assert_eq!(row["name"], "Counter");
    assert_eq!(row["taskId"], "child-task");
    assert_eq!(row["status"], "idle");
    assert_eq!(row["model"], "claude-haiku-child");
    assert!(row.get("reasoningEffort").is_none());
    let id = row["id"].clone();
    let view = h.read(&id).await;
    assert_eq!(view["subagent"]["model"], "claude-haiku-child");
    let text = view.to_string();
    for expected in [
        "Child answer",
        "Child reasoning",
        "child-command",
        "Child tool output",
        "History-only answer",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    for absent in [
        "FOREIGN MUST NOT SHOW",
        "DUPLICATE STREAM MUST NOT SHOW",
        "Internal launch metadata",
    ] {
        assert!(!text.contains(absent), "{text}");
    }
    let items = view["items"].as_array().unwrap();
    assert_eq!(
        items
            .iter()
            .filter(|item| item["text"] == "Child answer")
            .count(),
        1
    );
    let question = items
        .iter()
        .position(|item| item["text"] == "Count one")
        .unwrap();
    let answer = items
        .iter()
        .position(|item| item["text"] == "Child answer")
        .unwrap();
    assert!(question < answer);
    assert_eq!(
        items
            .iter()
            .filter(|item| item["text"] == "Count one")
            .count(),
        1
    );
    let parent = h.events().await.to_string();
    for absent in [
        "Child answer",
        "Child reasoning",
        "child-command",
        "Child tool output",
        "FOREIGN",
        "DUPLICATE STREAM",
    ] {
        assert!(!parent.contains(absent), "{parent}");
    }
    assert!(
        h.client
            .call(
                "session.subagents.read",
                json!({"sessionId":h.session,"subagentId":"foreign-tool"})
            )
            .await
            .is_err()
    );
    h.turn("resume").await;
    let resumed = h.list().await;
    assert_eq!(resumed["subagents"].as_array().unwrap().len(), 1);
    assert_eq!(resumed["subagents"][0]["id"], id);
    let resumed_view = h.read(&id).await;
    let items = resumed_view["items"].as_array().unwrap();
    let original = items
        .iter()
        .position(|item| item["text"] == "Count one")
        .unwrap();
    let followup = items
        .iter()
        .position(|item| item["text"] == "Next question")
        .unwrap();
    let answer = items
        .iter()
        .position(|item| item["text"] == "Resumed child answer")
        .unwrap();
    assert!(original < followup && followup < answer);
    h.shutdown().await;
}

#[tokio::test]
async fn passive_replay_after_restart_does_not_launch_a_vendor_and_delete_prunes_it() {
    let mut h = Harness::new().await;
    h.turn("count").await;
    let id = h.list().await["subagents"][0]["id"].clone();
    h.shutdown().await;
    let (child, client) = daemon(h.root.path(), None).await;
    h.child = child;
    h.client = client;
    assert!(
        h.read(&id)
            .await
            .to_string()
            .contains("History-only answer")
    );
    let live = call(&h.client, "session.list", json!({})).await;
    assert!(
        live["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|session| session["live"] == false)
    );
    call(&h.client, "session.delete", json!({"sessionId":h.session})).await;
    assert!(
        h.client
            .call("session.subagents.list", json!({"sessionId":h.session}))
            .await
            .is_err()
    );
    assert!(
        std::fs::read_dir(h.root.path().join("state/subagent-views"))
            .unwrap()
            .next()
            .is_none()
    );
    h.shutdown().await;
}

#[tokio::test]
async fn transcript_aliases_outside_the_owned_parent_are_refused() {
    let mut h = Harness::new().await;
    h.turn("bad").await;
    let id = h.list().await["subagents"][0]["id"].clone();
    let view = h.read(&id).await;
    assert!(view["subagent"]["lastMessageUnavailableReason"].is_string());
    assert!(view.to_string().contains("Child answer"));
    assert!(!view.to_string().contains("OUTSIDE MUST NOT SHOW"));
    h.shutdown().await;
}

#[tokio::test]
async fn nested_forwarded_conversations_keep_their_direct_parent_and_identity() {
    let mut h = Harness::new().await;
    h.turn("nested").await;
    let list = h.list().await;
    let rows = list["subagents"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let parent = rows.iter().find(|row| row["name"] == "Counter").unwrap();
    let nested = rows
        .iter()
        .find(|row| row["name"] == "Nested child")
        .unwrap();
    assert_eq!(nested["parentId"], parent["id"]);
    assert_eq!(nested["status"], "idle");
    assert!(
        h.read(&nested["id"])
            .await
            .to_string()
            .contains("Nested child answer")
    );
    assert_eq!(h.list().await["subagents"].as_array().unwrap().len(), 2);
    assert!(!h.events().await.to_string().contains("Nested child answer"));
    h.shutdown().await;
}
