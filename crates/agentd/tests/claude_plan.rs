//! Claude Code's task list as the turn's plan, through production dispatch:
//! the model's TaskCreate, TaskUpdate and TaskList answers keep the list,
//! shown whole after each change. An isolated stand-in `claude` answers as
//! 2.1.283 did on 2026-09-28; no account, model or subscription use.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const CLAUDE: &str = r#"#!/usr/bin/python3
import sys,json,os,threading
if '--version' in sys.argv:
    print('2.1.283 (Claude Code)');sys.exit(0)
def send(v):print(json.dumps(v),flush=True)
def call(n,name,args,content,result):
    send({'type':'assistant','message':{'role':'assistant','content':[{'type':'tool_use','id':'toolu_%d'%n,'name':name,'input':args}]}})
    send({'type':'user','message':{'role':'user','content':[{'type':'tool_result','tool_use_id':'toolu_%d'%n,'content':content}]},'tool_use_result':result})
def turn(text):
    if 'plan' in text:
        call(1,'TaskCreate',{'subject':'Read the parser','description':'x'},'Task #1 created successfully: Read the parser',{'task':{'id':'1','subject':'Read the parser'}})
        call(2,'TaskCreate',{'subject':'Fix the bug','description':'y'},'Task #2 created successfully: Fix the bug',{'task':{'id':'2','subject':'Fix the bug'}})
        call(3,'TaskUpdate',{'taskId':'1','status':'in_progress'},'Updated task #1 status',{'success':True,'taskId':'1','updatedFields':['status'],'statusChange':{'from':'pending','to':'in_progress'}})
    else:
        call(4,'TaskUpdate',{'taskId':'1','status':'completed'},'Updated task #1 status',{'success':True,'taskId':'1','updatedFields':['status'],'statusChange':{'from':'in_progress','to':'completed'}})
        call(5,'TaskUpdate',{'taskId':'2','status':'deleted'},'Updated task #2 deleted',{'success':True,'taskId':'2','updatedFields':['deleted'],'statusChange':{'from':'pending','to':'deleted'}})
        call(6,'TaskList',{},'#1 [completed] Read the parser',{'tasks':[{'id':'1','subject':'Read the parser','status':'completed','blockedBy':[]}]})
    send({'type':'result','subtype':'success','result':'done','is_error':False,'stop_reason':'completed'})
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    if q.get('type')=='control_request':
        rid=q.get('request_id');sub=q.get('request',{}).get('subtype')
        resp={'models':[{'value':'default','displayName':'Stand-in'}]} if sub=='initialize' else {}
        send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
        continue
    if q.get('type')=='user':
        content=q.get('message',{}).get('content','')
        threading.Thread(target=turn,args=(content if isinstance(content,str) else '',),daemon=True).start()
"#;

struct Harness {
    _root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    session: Value,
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
        let created = timeout(
            Duration::from_secs(20),
            client.call(
                "session.create",
                json!({"agent": "claude", "workspacePath": root.path(), "transport": "native"}),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        Self {
            session: created["snapshot"]["sessionId"].clone(),
            _root: root,
            child,
            client,
        }
    }

    async fn call(&self, method: &str, params: Value) -> Value {
        timeout(Duration::from_secs(20), self.client.call(method, params))
            .await
            .unwrap()
            .unwrap()
    }

    /// The conversation's events once `turns` turns have ended.
    async fn after_turns(&self, turns: usize) -> Vec<Value> {
        timeout(Duration::from_secs(10), async {
            loop {
                let events = self
                    .call(
                        "session.events",
                        json!({"sessionId": self.session, "afterSeq": 0}),
                    )
                    .await["events"]
                    .as_array()
                    .unwrap()
                    .clone();
                if events
                    .iter()
                    .filter(|event| event["event"]["type"] == "turn_completed")
                    .count()
                    >= turns
                {
                    return events;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the turns end")
    }
}

fn plans(events: &[Value]) -> Vec<(Value, Vec<(String, String)>)> {
    events
        .iter()
        .filter(|event| event["event"]["type"] == "plan_updated")
        .map(|event| {
            (
                event["turnId"].clone(),
                event["event"]["entries"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|entry| {
                        (
                            entry["content"].as_str().unwrap().to_owned(),
                            entry["status"].as_str().unwrap().to_owned(),
                        )
                    })
                    .collect(),
            )
        })
        .collect()
}

#[tokio::test]
async fn claude_codes_task_list_is_the_turns_plan() {
    let mut h = Harness::new().await;
    let first = h
        .call(
            "turn.start",
            json!({"sessionId": h.session, "prompt": "plan the work"}),
        )
        .await["turnId"]
        .clone();
    let events = h.after_turns(1).await;
    let shown = plans(&events);
    assert_eq!(shown.len(), 3, "{shown:#?}");
    assert!(shown.iter().all(|(turn, _)| *turn == first));
    let entry = |content: &str, status: &str| (content.to_owned(), status.to_owned());
    assert_eq!(
        shown[2].1,
        [
            entry("Read the parser", "in_progress"),
            entry("Fix the bug", "pending")
        ]
    );
    // The tool rows stay, beside the plan.
    assert!(
        events
            .iter()
            .any(|event| event["event"]["type"] == "tool_call"
                && event["event"]["title"] == "TaskCreate")
    );

    // A later turn shows the list whole as it changes; a TaskList that
    // repeats what is known adds nothing.
    let second = h
        .call(
            "turn.start",
            json!({"sessionId": h.session, "prompt": "finish it"}),
        )
        .await["turnId"]
        .clone();
    let events = h.after_turns(2).await;
    let later: Vec<_> = plans(&events)
        .into_iter()
        .filter(|(turn, _)| *turn == second)
        .collect();
    assert_eq!(later.len(), 2, "{later:#?}");
    assert_eq!(
        later[0].1,
        [
            entry("Read the parser", "completed"),
            entry("Fix the bug", "pending")
        ]
    );
    assert_eq!(later[1].1, [entry("Read the parser", "completed")]);
    let _ = timeout(
        Duration::from_secs(3),
        h.client.call("agentd.shutdown", json!({})),
    )
    .await;
    let _ = timeout(Duration::from_secs(3), h.child.wait()).await;
}
