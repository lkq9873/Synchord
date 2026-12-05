//! Rewinding a Claude Code conversation in place, through production
//! dispatch: Claude Code forgets the message and everything after it, the
//! record marks those turns rewound, and the message comes back for the
//! composer. A stand-in `claude` answers `rewind_conversation` as Claude Code
//! 2.1.289 did on 2026-10-05 (a local measurement),
//! including its refusal of a host that names an older message as the last it
//! saw; no account, model or subscription use.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const CLAUDE: &str = r#"#!/usr/bin/python3
import sys,json,os,threading
if '--version' in sys.argv:
    print('2.1.289 (Claude Code)');sys.exit(0)
home=os.environ['HOME']
session=sys.argv[sys.argv.index('--session-id')+1] if '--session-id' in sys.argv else 'resumed'
projects=home+'/.claude/projects/-stand-in'
os.makedirs(projects,exist_ok=True)
transcript=projects+'/'+session+'.jsonl'
log=open(home+'/rewinds.jsonl','a')
def send(v):print(json.dumps(v),flush=True)
def control(rid,resp):
    send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
messages=[]
def keep(uid,text):
    messages.append((uid,text))
    open(transcript,'a').write(json.dumps({'type':'user','uuid':uid,'message':{'role':'user','content':text}})+'\n')
def finish():
    send({'type':'result','subtype':'success','result':'done','is_error':False,'stop_reason':'completed'})
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    if q.get('type')=='control_request':
        rid=q.get('request_id');req=q.get('request',{});sub=req.get('subtype')
        if sub=='initialize':
            control(rid,{'models':[{'value':'default','displayName':'Stand-in'}]})
        elif sub=='rewind_conversation':
            log.write(json.dumps(req)+'\n');log.flush()
            target=req.get('target_message_uuid');seen=req.get('last_seen_user_message_uuid')
            ids=[uid for uid,_ in messages]
            if target not in ids:
                control(rid,{'rewound':False,'prefillText':None,'precedingAssistantUuid':None,'error':'target not found','reason':'target_not_found'})
            elif seen is None:
                control(rid,{'rewound':False,'prefillText':None,'precedingAssistantUuid':None,'error':'stale target','reason':'stale_target'})
            elif seen!=ids[-1]:
                control(rid,{'rewound':False,'prefillText':None,'precedingAssistantUuid':None,'error':'unseen later turn','reason':'unseen_later_turn'})
            else:
                at=ids.index(target);text=messages[at][1]
                del messages[at:]
                control(rid,{'rewound':True,'targetMessageUuid':target,'prefillText':text,'precedingAssistantUuid':'assistant-before'})
        else:control(rid,{})
        continue
    if q.get('type')=='user':
        content=q.get('message',{}).get('content','')
        open(home+'/sent.jsonl','a').write(json.dumps(content)+'\n')
        keep(q.get('uuid'),content)
        if content=='notify':
            # A task's notification starts a turn of Claude Code's own: its
            # message is in the transcript, never in the stream.
            keep('notification-1','<task-notification>done</task-notification>')
        threading.Thread(target=finish,daemon=True).start()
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
        assert_eq!(created["snapshot"]["rewindsConversation"], true);
        let session_id = created["snapshot"]["sessionId"].clone();
        Self {
            root,
            _child: child,
            client,
            inbox,
            session_id,
        }
    }

    /// A turn, run to its end; its id.
    async fn turn(&mut self, prompt: &str) -> Value {
        let started = rpc(
            &self.client,
            "turn.start",
            json!({"sessionId":self.session_id,"prompt":prompt}),
        )
        .await
        .unwrap();
        timeout(Duration::from_secs(10), async {
            loop {
                if let Some(RpcInbound::Notification(notification)) = self.inbox.recv().await
                    && notification.method == "session.event"
                    && notification.params["event"]["event"]["type"] == "turn_completed"
                {
                    return;
                }
            }
        })
        .await
        .expect("the turn ends");
        started["turnId"].clone()
    }

    async fn rewind(&self, turn: &Value) -> Result<Value, String> {
        rpc(
            &self.client,
            "session.rewindConversation",
            json!({"sessionId":self.session_id,"turnId":turn}),
        )
        .await
    }

    fn asked(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("rewinds.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// What the stand-in was sent as the person's messages, oldest first.
    fn sent(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.path().join("sent.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<String>(line).unwrap())
            .collect()
    }

    async fn record(&self) -> Vec<Value> {
        rpc(
            &self.client,
            "session.events",
            json!({"sessionId":self.session_id,"afterSeq":0}),
        )
        .await
        .unwrap()["events"]
            .as_array()
            .unwrap()
            .clone()
    }
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn a_rewound_conversation_forgets_the_message_and_gives_it_back() {
    let mut h = Harness::new().await;
    let first = h.turn("first").await;
    let second = h.turn("second").await;
    let third = h.turn("third").await;

    let answer = h.rewind(&second).await.unwrap();
    assert_eq!(answer, json!({"prefill": "second"}));
    // The last message it saw is the newest Claude Code holds.
    let asked = h.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["target_message_uuid"], second);
    assert_eq!(asked[0]["last_seen_user_message_uuid"], third);
    assert_eq!(asked[0]["interrupt_if_running"], false);
    // The record keeps every turn and says where the conversation went back to.
    let record = h.record().await;
    let rewound: Vec<&Value> = record
        .iter()
        .filter(|event| event["event"]["type"] == "conversation_rewound")
        .collect();
    assert_eq!(rewound.len(), 1);
    assert_eq!(rewound[0]["event"]["to_before"], second);
    assert!(rewound[0].get("turnId").is_none());
    assert_eq!(
        record
            .iter()
            .filter(|event| event["event"]["type"] == "turn_started")
            .count(),
        3
    );

    // A message the stand-in no longer holds is refused in Synchord's words.
    let gone = h.rewind(&third).await.unwrap_err();
    assert!(gone.contains("no longer holds that message"), "{gone}");
    let _ = first;
}

#[tokio::test]
async fn a_turn_claude_code_began_itself_is_read_from_its_transcript() {
    let mut h = Harness::new().await;
    let first = h.turn("first").await;
    h.turn("notify").await;
    // Synchord last sent "notify"; Claude Code's newest message is the
    // notification's, which only its transcript names.
    let answer = h.rewind(&first).await.unwrap();
    assert_eq!(answer["prefill"], "first");
    let asked = h.asked();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1]["last_seen_user_message_uuid"], "notification-1");
}

/// Synchord sends the message after a `!` command with
/// the command's output added, and Claude Code's `prefillText` is that whole
/// text: rewinding to the message put the output, which the person never
/// wrote, into the composer. It comes back as the record holds it; the
/// message that carried the output being gone, the next one carries it
/// again. The command itself left nothing in Claude Code's conversation,
/// which is said instead of "no longer holds that message".
#[tokio::test]
async fn a_message_comes_back_as_the_person_wrote_it() {
    let mut h = Harness::new().await;
    h.turn("first").await;
    let shell = h.turn("! echo SHELL_OUTPUT_MARK").await;
    let three = h.turn("say three").await;
    let sent = h.sent();
    let carried = sent.last().unwrap();
    assert!(
        carried.starts_with("say three\n\n") && carried.contains("SHELL_OUTPUT_MARK"),
        "{sent:?}"
    );

    let answer = h.rewind(&three).await.unwrap();
    assert_eq!(answer, json!({"prefill": "say three"}));
    h.turn("say three").await;
    let again = h.sent().last().cloned().unwrap();
    assert!(
        again.starts_with("say three\n\n") && again.contains("SHELL_OUTPUT_MARK"),
        "{again}"
    );

    let asked = h.asked().len();
    let refused = h.rewind(&shell).await.unwrap_err();
    assert!(
        refused.contains("Synchord answered that message itself"),
        "{refused}"
    );
    assert_eq!(h.asked().len(), asked);
}
