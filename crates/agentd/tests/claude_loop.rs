//! Claude Code's `/loop` onto Synchord's scheduler through production
//! dispatch: a mappable `/loop` creates a same-conversation interval
//! task and never reaches Claude Code; forms the scheduler cannot carry
//! (no fixed interval, a slash-command prompt) forward verbatim.
//! Stand-in `claude`; no login, no model.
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
def send(v):print(json.dumps(v),flush=True)
def control(rid,resp):send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
models=[{'value':'default','displayName':'Opus','supportedEffortLevels':['low','high']}]
commands=[{'name':'loop','description':'Run a prompt on an interval','argumentHint':'[interval] [prompt]','aliases':['proactive']}]
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    if q.get('type')=='control_request':
        rid=q.get('request_id');sub=q.get('request',{}).get('subtype')
        if sub=='initialize':control(rid,{'models':models,'commands':commands})
        elif sub=='get_settings':control(rid,{'effective':{},'sources':[],'applied':{'model':'default','effort':'high'}})
        else:control(rid,{})
    elif q.get('type')=='user':
        content=q.get('message',{}).get('content','')
        text=content if isinstance(content,str) else ''.join(b.get('text','') for b in content if isinstance(b,dict))
        open(home+'/calls.jsonl','a').write(json.dumps({'text':text})+'\n')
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
        timeout(Duration::from_secs(15), self.client.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} timed out"))
            .unwrap_or_else(|error| panic!("{method} failed: {error}"))
    }

    async fn turn(&self, session: &Value, prompt: &str) -> Vec<Value> {
        let turn = self
            .call("turn.start", json!({"sessionId":session,"prompt":prompt}))
            .await["turnId"]
            .clone();
        timeout(Duration::from_secs(15), async {
            loop {
                let events = self
                    .call("session.events", json!({"sessionId":session,"afterSeq":0}))
                    .await["events"]
                    .as_array()
                    .unwrap()
                    .clone();
                if events.iter().any(|event| {
                    event["turnId"] == turn && event["event"]["type"] == "turn_completed"
                }) {
                    return events
                        .into_iter()
                        .filter(|event| event["turnId"] == turn)
                        .collect();
                }
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the turn ends")
    }

    async fn tasks(&self, session: &Value) -> Vec<Value> {
        self.call("schedule.list", json!({"sessionId":session}))
            .await["tasks"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn received(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| {
                serde_json::from_str::<Value>(line).unwrap()["text"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    async fn stop(mut self) {
        let _ = self.client.call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

#[tokio::test]
async fn a_loop_becomes_a_scheduled_prompt_and_unmappable_forms_forward() {
    let h = Harness::new().await;
    let created = h
        .call(
            "session.create",
            json!({"workspacePath":h.root.path(),"agent":"claude","transport":"native"}),
        )
        .await;
    let session = created["snapshot"]["sessionId"].clone();
    // `/loop` is offered as a prompt command now, not held back.
    let loop_command = created["snapshot"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "loop")
        .expect("loop is offered")
        .clone();
    assert_eq!(
        loop_command["action"],
        json!({"type": "prompt"}),
        "{loop_command}"
    );

    // Leading interval: a same-conversation interval task; Claude sees nothing.
    let events = h.turn(&session, "/loop 5m check the deploy").await;
    assert!(
        events
            .iter()
            .any(|event| event["event"]["type"] == "command_output"
                && event["event"]["text"]
                    .as_str()
                    .unwrap()
                    .contains("every 5 minutes")),
        "{events:?}"
    );
    let tasks = h.tasks(&session).await;
    assert_eq!(tasks.len(), 1, "{tasks:?}");
    assert_eq!(
        tasks[0]["definition"]["timing"]["recurrence"],
        json!({"type": "interval", "every_seconds": 300, "anchor_unix_ms": tasks[0]["definition"]["timing"]["recurrence"]["anchor_unix_ms"]}),
        "{tasks:?}"
    );
    assert_eq!(tasks[0]["definition"]["prompt"], "check the deploy");
    assert_eq!(
        tasks[0]["definition"]["destination"],
        json!({"type": "same_session", "session_id": session}),
        "{tasks:?}"
    );
    assert!(h.received().is_empty(), "{:?}", h.received());

    // Trailing "every" clause maps the same way.
    h.turn(&session, "/loop watch the queue every 20m").await;
    let tasks = h.tasks(&session).await;
    assert_eq!(tasks.len(), 2, "{tasks:?}");
    assert!(
        tasks
            .iter()
            .any(|task| task["definition"]["prompt"] == "watch the queue"
                && task["definition"]["timing"]["recurrence"]["every_seconds"] == 1200),
        "{tasks:?}"
    );
    assert!(h.received().is_empty(), "{:?}", h.received());

    // A slash-command prompt and dynamic pacing forward verbatim.
    h.turn(&session, "/loop 5m /babysit-prs").await;
    h.turn(&session, "/loop check the deploy").await;
    assert_eq!(
        h.received(),
        ["/loop 5m /babysit-prs", "/loop check the deploy"],
        "unmappable forms reach Claude Code as typed"
    );
    assert_eq!(h.tasks(&session).await.len(), 2);
    h.stop().await;
}

/// Claude Code 2.1.30x reports `loop` among its skills, and the composer sends
/// a chosen skill's name apart from its words. In a release check `/loop 10m ...` typed in a real conversation went that way, past
/// the scheduler, to Claude Code's own loop.
#[tokio::test]
async fn a_loop_chosen_as_a_skill_becomes_the_same_scheduled_prompt() {
    let h = Harness::new().await;
    let created = h
        .call(
            "session.create",
            json!({"workspacePath":h.root.path(),"agent":"claude","transport":"native"}),
        )
        .await;
    let session = created["snapshot"]["sessionId"].clone();
    let skills = h.call("session.skills", json!({"sessionId":session})).await;
    let reference = skills["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["invocation"]["name"] == "loop")
        .unwrap_or_else(|| panic!("loop among the skills: {skills}"))["invocation"]["reference"]
        .clone();
    let turn = h
        .call(
            "turn.start",
            json!({"sessionId":session,"prompt":"10m 看一下测试过了没有","skill":reference}),
        )
        .await["turnId"]
        .clone();
    let events = timeout(Duration::from_secs(15), async {
        loop {
            let events = h
                .call("session.events", json!({"sessionId":session,"afterSeq":0}))
                .await["events"]
                .as_array()
                .unwrap()
                .clone();
            if events
                .iter()
                .any(|event| event["turnId"] == turn && event["event"]["type"] == "turn_completed")
            {
                return events;
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the turn ends");
    assert!(
        events.iter().any(|event| event["turnId"] == turn
            && event["event"]["type"] == "command_output"
            && event["event"]["text"]
                .as_str()
                .unwrap()
                .contains("every 10 minutes")),
        "{events:?}"
    );
    // Recorded as asked: the skill, and its words.
    let started = events
        .iter()
        .find(|event| event["turnId"] == turn && event["event"]["type"] == "turn_started")
        .expect("the turn is recorded");
    assert_eq!(
        started["event"]["prompt"], "10m 看一下测试过了没有",
        "{started}"
    );
    assert_eq!(started["event"]["skill"]["name"], "loop", "{started}");
    let tasks = h.tasks(&session).await;
    assert_eq!(tasks.len(), 1, "{tasks:?}");
    assert_eq!(tasks[0]["definition"]["prompt"], "看一下测试过了没有");
    assert_eq!(
        tasks[0]["definition"]["timing"]["recurrence"]["every_seconds"],
        600
    );
    assert!(h.received().is_empty(), "{:?}", h.received());
    h.stop().await;
}
