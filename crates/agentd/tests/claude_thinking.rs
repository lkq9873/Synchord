//! Claude Code's thinking summaries through production dispatch: the CLI
//! is launched with `--thinking-display summarized` (in stream-json it
//! otherwise asks for `omitted` thinking and the thinking blocks arrive
//! empty), a summary the stand-in streams reaches the conversation as a
//! thought chunk, and a turn with no thinking still completes. Stand-in
//! `claude`; no login, no model. The flag's acceptance on the installed
//! 2.1.300 was measured in an isolated HOME; a signed-in turn's summaries
//! remain unmeasured (the acceptance home is signed out).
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
open(os.environ['HOME']+'/argv.json','w').write(json.dumps(sys.argv))
def send(v):print(json.dumps(v),flush=True)
def control(rid,resp):send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
def delta(kind,text):send({'type':'stream_event','event':{'type':'content_block_delta','delta':{'type':kind,kind.split('_')[0]:text}}})
models=[{'value':'default','displayName':'Opus','supportedEffortLevels':['low','high']}]
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    if q.get('type')=='control_request':
        rid=q.get('request_id');sub=q.get('request',{}).get('subtype')
        if sub=='initialize':control(rid,{'models':models,'commands':[]})
        elif sub=='get_settings':control(rid,{'effective':{},'sources':[],'applied':{'model':'default','effort':'high'}})
        else:control(rid,{})
    elif q.get('type')=='user':
        content=q.get('message',{}).get('content','')
        text=content if isinstance(content,str) else ''.join(b.get('text','') for b in content if isinstance(b,dict))
        if 'many thoughts' in text:
            for i in range(50):
                delta('thinking_delta',f'bit-{i:02d} ')
        if 'with thinking' in text:
            delta('thinking_delta','Checked the failing test first.')
        if 'empty delta' in text:
            delta('text_delta','')
        delta('text_delta','Done.')
        send({'type':'result','subtype':'success','result':'Done.','is_error':False,'stop_reason':'end_turn'})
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

    async fn events(&self, session: &Value) -> Vec<Value> {
        self.call("session.events", json!({"sessionId":session,"afterSeq":0}))
            .await["events"]
            .as_array()
            .unwrap()
            .clone()
    }

    async fn turn(&self, session: &Value, prompt: &str) -> Vec<Value> {
        let turn = self
            .call("turn.start", json!({"sessionId":session,"prompt":prompt}))
            .await["turnId"]
            .clone();
        timeout(Duration::from_secs(15), async {
            loop {
                let events = self.events(session).await;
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

    async fn stop(mut self) {
        let _ = self.client.call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

#[tokio::test]
async fn thinking_summaries_are_asked_for_and_reach_the_thought_lines() {
    let h = Harness::new().await;
    let session = h
        .call(
            "session.create",
            json!({"workspacePath":h.root.path(),"agent":"claude","transport":"native"}),
        )
        .await["snapshot"]["sessionId"]
        .clone();

    // The launch asks for summarized thinking; the user's own
    // `showThinkingSummaries` setting is never written.
    let argv: Vec<String> =
        serde_json::from_str(&std::fs::read_to_string(h.root.path().join("argv.json")).unwrap())
            .unwrap();
    let at = argv
        .iter()
        .position(|arg| arg == "--thinking-display")
        .expect("thinking display is set at launch");
    assert_eq!(argv[at + 1], "summarized", "{argv:?}");
    assert!(!h.root.path().join(".claude/settings.json").exists());

    let events = h.turn(&session, "Reply with thinking").await;
    let thoughts: Vec<&str> = events
        .iter()
        .filter(|event| event["event"]["type"] == "agent_thought_chunk")
        .filter_map(|event| event["event"]["text"].as_str())
        .collect();
    assert_eq!(thoughts, ["Checked the failing test first."], "{events:?}");

    // Many small deltas are journaled as few thought chunks, whole and in
    // order, before the reply that follows them.
    let events = h.turn(&session, "Send many thoughts").await;
    let thoughts: Vec<&str> = events
        .iter()
        .filter(|event| event["event"]["type"] == "agent_thought_chunk")
        .filter_map(|event| event["event"]["text"].as_str())
        .collect();
    let joined: String = thoughts.concat();
    let expected: String = (0..50).map(|i| format!("bit-{i:02} ")).collect();
    assert_eq!(joined, expected, "{events:?}");
    assert!(thoughts.len() < 10, "deltas coalesced: {thoughts:?}");
    let thought_at = events
        .iter()
        .position(|event| event["event"]["type"] == "agent_thought_chunk")
        .unwrap();
    let reply_at = events
        .iter()
        .position(|event| {
            event["event"]["type"] == "agent_message_chunk"
                && event["event"]["text"].as_str() == Some("Done.")
        })
        .unwrap();
    assert!(thought_at < reply_at, "{events:?}");

    // An empty text delta records no chunk: an empty chunk could never be
    // named by a feedback range and would void any passage across it.
    let events = h.turn(&session, "Send an empty delta").await;
    let replies: Vec<&str> = events
        .iter()
        .filter(|event| event["event"]["type"] == "agent_message_chunk")
        .filter_map(|event| event["event"]["text"].as_str())
        .collect();
    assert_eq!(replies, ["Done."], "{events:?}");

    // No summary is not an error: the turn completes with no thought line.
    let events = h.turn(&session, "Reply plainly").await;
    assert!(
        events
            .iter()
            .all(|event| event["event"]["type"] != "agent_thought_chunk"),
        "{events:?}"
    );
    assert!(
        events.iter().any(|event| {
            event["event"]["type"] == "turn_completed" && event["event"]["status"] == "completed"
        }),
        "{events:?}"
    );
    h.stop().await;
}
