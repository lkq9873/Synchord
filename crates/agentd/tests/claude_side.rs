//! Claude Code's `/btw` in the side chat through production dispatch: each
//! question a `side_question` control request with the earlier exchanges as
//! its history, answers kept apart from the conversation, a stopped question
//! cancelled in Claude Code, and Claude Code's own note when it has no
//! answer. An isolated stand-in `claude` answers as 2.1.283 did on
//! 2026-09-28; no account, model or subscription use.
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
    print('2.1.283 (Claude Code)');sys.exit(0)
home=os.environ['HOME']
log=open(home+'/frames.jsonl','a')
lock=threading.Lock()
def send(v):
    with lock:print(json.dumps(v),flush=True)
def control(rid,resp):
    send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
def refuse(rid,error):
    send({'type':'control_response','response':{'subtype':'error','request_id':rid,'error':error}})
pending={}
def side(rid,req):
    send({'type':'system','subtype':'control_request_progress','request_id':rid,'status':'started'})
    question=req.get('question','')
    if 'slow' in question:
        for _ in range(40):
            time.sleep(0.05)
            if pending.get(rid)=='cancelled':
                refuse(rid,'Side question cancelled');return
    if 'offline' in question:
        control(rid,{'response':'(API error: No internet route)','synthetic':True});return
    control(rid,{'response':'Answer to: '+question,'synthetic':False})
def finish():
    send({'type':'assistant','message':{'role':'assistant','content':[{'type':'text','text':'Main reply.'}]}})
    send({'type':'result','subtype':'success','result':'Main reply.','is_error':False,'stop_reason':'completed'})
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    log.write(json.dumps(q)+'\n');log.flush()
    if q.get('type')=='control_cancel_request':
        pending[q.get('request_id')]='cancelled';continue
    if q.get('type')=='control_request':
        rid=q.get('request_id');req=q.get('request',{});sub=req.get('subtype')
        if sub=='initialize':
            control(rid,{'models':[{'value':'default','displayName':'Stand-in'}],
                         'commands':[{'name':'btw','description':'Ask a quick side question','argumentHint':'<question>'}]})
        elif sub=='get_memory_dialog':
            control(rid,{'files':[{'kind':'user','path':home+'/CLAUDE.md','label':'User instructions','description':'','exists':True},
                                  {'kind':'project','path':'/ws/CLAUDE.md','label':'Project instructions','description':'','exists':True}],
                         'folders':[{'kind':'auto','path':home+'/memory/','label':'Open auto-memory folder','description':''}],
                         'memories':[{'name':'MEMORY.md','path':home+'/memory/MEMORY.md','description':'Index','type':None,'modified_ms':1},
                                     {'name':'prefers-tabs.md','path':home+'/memory/prefers-tabs.md','description':'The user prefers tabs','type':'feedback','modified_ms':2}],
                         'auto_memory':{'enabled':True,'toggleable':True,'status':'on'}})
        elif sub=='get_context_usage':
            control(rid,{'totalTokens':13652,'maxTokens':1000000,'categories':[],
                         'memoryFiles':[{'path':home+'/CLAUDE.md','tokens':23},
                                        {'path':'/ws/CLAUDE.md','tokens':41},
                                        {'path':home+'/memory/MEMORY.md','tokens':26}]})
        elif sub=='side_question':
            pending[rid]='asking'
            threading.Thread(target=side,args=(rid,req),daemon=True).start()
        else:control(rid,{})
        continue
    if q.get('type')=='user':
        threading.Thread(target=finish,daemon=True).start()
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    inbox: RpcInbox,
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
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let mut h = Self {
            root,
            child,
            client,
            inbox,
            session: Value::Null,
        };
        let created = h
            .call(
                "session.create",
                json!({"agent": "claude", "workspacePath": h.root.path(), "transport": "native"}),
            )
            .await
            .unwrap();
        h.session = created["snapshot"]["sessionId"].clone();
        h
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(20), self.client.call(method, params))
            .await
            .map_err(|_| format!("{method} timed out"))?
            .map_err(|error| error.to_string())
    }

    async fn side_call(&self, method: &str, side: &Value, extra: Value) -> Result<Value, String> {
        let mut params = json!({"sessionId": self.session, "sideSessionId": side});
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        self.call(method, params).await
    }

    /// The side's events once `turns` of its turns have ended.
    async fn side_events(&mut self, side: &Value, turns: usize) -> Vec<Value> {
        timeout(Duration::from_secs(10), async {
            loop {
                while let Some(inbound) = self.inbox.try_recv() {
                    if let RpcInbound::Request(request) = inbound {
                        panic!("unexpected callback: {request:?}");
                    }
                }
                let events = self
                    .side_call("session.side.read", side, json!({"afterSeq": 0}))
                    .await
                    .unwrap()["side"]["events"]
                    .as_array()
                    .unwrap()
                    .clone();
                if of_type(&events, "turn_completed").len() >= turns {
                    return events;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the side's turns end")
    }

    /// The control requests the stand-in received, as sent.
    fn sent(&self, subtype: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("frames.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|frame| frame["request"]["subtype"] == subtype || frame["type"] == subtype)
            .collect()
    }

    async fn stop(mut self) {
        let _ = timeout(
            Duration::from_secs(3),
            self.client.call("agentd.shutdown", json!({})),
        )
        .await;
        let _ = timeout(Duration::from_secs(3), self.child.wait()).await;
    }

    /// Restarts agentd on the same state and home, as a service restart
    /// leaves them, and reopens the conversation.
    async fn restart(&mut self) {
        let _ = timeout(
            Duration::from_secs(3),
            self.client.call("agentd.shutdown", json!({})),
        )
        .await;
        let _ = timeout(Duration::from_secs(3), self.child.wait()).await;
        let claude = self.root.path().join("claude");
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.root.path())
            .env("SYNCHORD_STATE_DIR", self.root.path().join("state"))
            .env("SYNCHORD_CLAUDE_PATH", &claude)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        self.child = child;
        self.client = client;
        self.inbox = inbox;
        self.call("session.open", json!({"sessionId": self.session}))
            .await
            .unwrap();
    }
}

fn of_type<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|event| event["event"]["type"] == kind)
        .collect()
}

fn text_of(events: &[Value], turn: &Value) -> String {
    of_type(events, "agent_message_chunk")
        .iter()
        .filter(|event| &event["turnId"] == turn)
        .map(|event| event["event"]["text"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn btw_asks_claude_code_side_questions_with_their_history() {
    let mut h = Harness::new().await;
    let snapshot = h
        .call("session.snapshot", json!({"sessionId": h.session}))
        .await
        .unwrap();
    let btw = snapshot["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "btw")
        .unwrap()
        .clone();
    assert_eq!(btw["action"]["type"], "open_side_conversation");
    assert_eq!(btw["aliases"], json!(["side"]));

    let opened = h
        .call(
            "session.side.open",
            json!({"sessionId": h.session, "prompt": "What is X?"}),
        )
        .await
        .unwrap();
    let side = opened["side"]["snapshot"]["sessionId"].clone();
    let first = opened["turnId"].clone();
    let events = h.side_events(&side, 1).await;
    assert_eq!(text_of(&events, &first), "Answer to: What is X?");

    let second = h
        .side_call(
            "session.side.startTurn",
            &side,
            json!({"prompt": "And its tests?"}),
        )
        .await
        .unwrap()["turnId"]
        .clone();
    let events = h.side_events(&side, 2).await;
    assert_eq!(text_of(&events, &second), "Answer to: And its tests?");
    let asked = h.sent("side_question");
    assert_eq!(
        asked[0]["request"],
        json!({"subtype": "side_question", "question": "What is X?"})
    );
    assert_eq!(
        asked[1]["request"]["history"],
        json!([{"question": "What is X?", "response": "Answer to: What is X?"}])
    );

    // Stopped, Claude Code is told to stop answering it.
    let slow = h
        .side_call(
            "session.side.startTurn",
            &side,
            json!({"prompt": "A slow one?"}),
        )
        .await
        .unwrap()["turnId"]
        .clone();
    let cancelled = h
        .side_call("session.side.cancelTurn", &side, json!({"turnId": slow}))
        .await
        .unwrap();
    assert_eq!(cancelled["cancelled"], true);
    let events = h.side_events(&side, 3).await;
    assert_eq!(
        of_type(&events, "turn_completed")[2]["event"]["status"],
        "cancelled"
    );
    let cancels = h.sent("control_cancel_request");
    assert_eq!(cancels.len(), 1);
    assert_eq!(
        cancels[0]["request_id"],
        h.sent("side_question")[2]["request_id"]
    );

    // No answer: Claude Code's own note, and the side goes on.
    let offline = h
        .side_call(
            "session.side.startTurn",
            &side,
            json!({"prompt": "Are you offline?"}),
        )
        .await
        .unwrap()["turnId"]
        .clone();
    let events = h.side_events(&side, 4).await;
    let ended = of_type(&events, "turn_completed")[3];
    assert_eq!(ended["turnId"], offline);
    assert_eq!(ended["event"]["status"], "failed");
    assert_eq!(
        of_type(&events, "protocol_error")[0]["event"]["message"],
        "(API error: No internet route)"
    );
    // The history carries answered questions only.
    let latest = h.sent("side_question");
    assert_eq!(latest[3]["request"]["history"].as_array().unwrap().len(), 2);

    // The conversation goes on beside it, and holds none of it.
    h.call(
        "turn.start",
        json!({"sessionId": h.session, "prompt": "main question"}),
    )
    .await
    .unwrap();
    let parent = timeout(Duration::from_secs(10), async {
        loop {
            let events = h
                .call(
                    "session.events",
                    json!({"sessionId": h.session, "afterSeq": 0}),
                )
                .await
                .unwrap()["events"]
                .as_array()
                .unwrap()
                .clone();
            if !of_type(&events, "turn_completed").is_empty() {
                return events;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        !parent
            .iter()
            .any(|event| event.to_string().contains("Answer to"))
    );
    assert!(
        !parent
            .iter()
            .any(|event| event.to_string().contains("control_request_progress"))
    );

    let closed = h
        .side_call("session.side.close", &side, json!({}))
        .await
        .unwrap();
    assert_eq!(closed["closed"], true);
    let current = h
        .call("session.side.current", json!({"sessionId": h.session}))
        .await
        .unwrap();
    assert!(current.get("side").is_none(), "{current}");
    h.stop().await;
}

/// A kept side survives its parent closing and an agentd restart: found
/// again by `session.side.current`, read back whole, and a follow-up is
/// handed the exchanges before it. Deleting the parent takes it along.
#[tokio::test]
async fn btw_is_kept_with_its_conversation_across_a_restart() {
    let mut h = Harness::new().await;
    let opened = h
        .call(
            "session.side.open",
            json!({"sessionId": h.session, "prompt": "What is X?"}),
        )
        .await
        .unwrap();
    let side = opened["side"]["snapshot"]["sessionId"].clone();
    let first = opened["turnId"].clone();
    let events = h.side_events(&side, 1).await;
    assert_eq!(text_of(&events, &first), "Answer to: What is X?");

    assert_eq!(
        h.call("session.side.list", json!({"sessionId":h.session}))
            .await
            .unwrap()["sides"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Close the conversation (not the side) and restart the service: the
    // side is still its parent's, before anything reopens it, and whole
    // once the parent is back.
    h.call("session.close", json!({"sessionId": h.session}))
        .await
        .unwrap();
    let dormant = h
        .call("session.side.current", json!({"sessionId": h.session}))
        .await
        .unwrap();
    assert_eq!(dormant["side"]["snapshot"]["sessionId"], side);
    h.restart().await;
    let current = h
        .call("session.side.current", json!({"sessionId": h.session}))
        .await
        .unwrap();
    assert_eq!(current["side"]["snapshot"]["sessionId"], side);
    let read = h
        .side_call("session.side.read", &side, json!({"afterSeq": 0}))
        .await
        .unwrap();
    assert_eq!(
        text_of(read["side"]["events"].as_array().unwrap(), &first),
        "Answer to: What is X?"
    );

    let second = h
        .side_call(
            "session.side.startTurn",
            &side,
            json!({"prompt": "And its tests?"}),
        )
        .await
        .unwrap()["turnId"]
        .clone();
    let events = h.side_events(&side, 2).await;
    assert_eq!(text_of(&events, &second), "Answer to: And its tests?");
    let asked = h.sent("side_question");
    assert_eq!(
        asked.last().unwrap()["request"]["history"],
        json!([{"question": "What is X?", "response": "Answer to: What is X?"}])
    );

    // Parent deletion is refused whole; the kept child is explicitly deleted first.
    assert!(
        h.call("session.delete", json!({"sessionId":h.session}))
            .await
            .unwrap_err()
            .contains("side conversations first")
    );
    h.side_call("session.side.delete", &side, json!({}))
        .await
        .unwrap();
    h.call("session.delete", json!({"sessionId": h.session}))
        .await
        .unwrap();
    assert!(
        h.call("session.side.list", json!({"sessionId":h.session}))
            .await
            .is_err()
    );
    let gone = h
        .call("session.side.current", json!({"sessionId": h.session}))
        .await;
    assert!(gone.is_err(), "{gone:?}");
    h.stop().await;
}

/// The Agent-neutral memory read (`session.memory.read`) answered for Claude Code from its own two reports:
/// the files its context itemises, and the note only listed.
#[tokio::test]
async fn memory_read_reports_what_claude_code_loaded() {
    let h = Harness::new().await;
    let read = h
        .call("session.memory.read", json!({"sessionId": h.session}))
        .await
        .unwrap();
    let memory = &read["memory"];
    assert_eq!(memory["status"], "available", "{read}");
    let summary = memory["summary"].as_str().unwrap();
    assert!(summary.contains("CLAUDE.md (23 tokens)"), "{summary}");
    assert!(summary.contains("MEMORY.md (26 tokens)"), "{summary}");
    assert!(
        summary.contains("prefers-tabs.md (The user prefers tabs)"),
        "{summary}"
    );
    assert!(summary.contains("not loaded now"), "{summary}");
    h.stop().await;
}

#[tokio::test]
async fn saved_side_listing_keeps_multiple_closed_sides_and_reopens_the_selected_history() {
    let mut h = Harness::new().await;
    assert!(
        h.call(
            "session.side.open",
            json!({"sessionId":h.session,"save":false})
        )
        .await
        .unwrap_err()
        .contains("temporary-side option")
    );
    let first = h
        .call(
            "session.side.open",
            json!({"sessionId":h.session,"prompt":"first topic"}),
        )
        .await
        .unwrap()["side"]["snapshot"]["sessionId"]
        .clone();
    h.side_events(&first, 1).await;
    h.side_call("session.side.close", &first, json!({}))
        .await
        .unwrap();
    let second = h
        .call(
            "session.side.open",
            json!({"sessionId":h.session,"prompt":"second topic"}),
        )
        .await
        .unwrap()["side"]["snapshot"]["sessionId"]
        .clone();
    h.side_events(&second, 1).await;
    assert_ne!(first, second);
    h.side_call("session.side.close", &second, json!({}))
        .await
        .unwrap();
    let list = h
        .call("session.side.list", json!({"sessionId":h.session}))
        .await
        .unwrap();
    assert_eq!(list["sides"].as_array().unwrap().len(), 2);
    assert!(
        list["sides"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["attachedToSessionId"] == h.session && s["agent"] == "claude")
    );
    assert!(
        h.call("session.delete", json!({"sessionId":h.session}))
            .await
            .unwrap_err()
            .contains("side conversations first")
    );
    h.side_call("session.side.reopen", &first, json!({}))
        .await
        .unwrap();
    h.side_call(
        "session.side.startTurn",
        &first,
        json!({"prompt":"first follow-up"}),
    )
    .await
    .unwrap();
    h.side_events(&first, 2).await;
    assert_eq!(
        h.sent("side_question").last().unwrap()["request"]["history"],
        json!([{"question":"first topic","response":"Answer to: first topic"}])
    );
    let record = h
        .side_call("session.side.read", &second, json!({}))
        .await
        .unwrap();
    assert_eq!(record["side"]["snapshot"]["sessionId"], second);
    assert!(record.to_string().contains("second topic"));
    h.call("session.close", json!({"sessionId":h.session}))
        .await
        .unwrap();
    h.restart().await;
    assert_eq!(
        h.call("session.side.list", json!({"sessionId":h.session}))
            .await
            .unwrap()["sides"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    h.side_call("session.side.reopen", &second, json!({}))
        .await
        .unwrap_err(); // first remains current until explicitly closed
    h.side_call("session.side.close", &first, json!({}))
        .await
        .unwrap();
    h.side_call("session.side.reopen", &second, json!({}))
        .await
        .unwrap();
    h.side_call("session.side.delete", &first, json!({}))
        .await
        .unwrap();
    h.side_call("session.side.delete", &second, json!({}))
        .await
        .unwrap();
    assert_eq!(
        h.call("session.side.list", json!({"sessionId":h.session}))
            .await
            .unwrap()["sides"],
        json!([])
    );
    h.call("session.delete", json!({"sessionId":h.session}))
        .await
        .unwrap();
    h.stop().await;
}
