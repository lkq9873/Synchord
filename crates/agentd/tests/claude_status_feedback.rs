//! Claude Code's `/status` and `/feedback` through production dispatch: the
//! status sections as a table, and feedback sent only after the person
//! confirms, since Claude Code sends the conversation with it. A stand-in
//! `claude` answers `get_status` and `submit_feedback` as Claude Code 2.1.289
//! does (a local measurement); nothing reaches Anthropic.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const CLAUDE: &str = r#"#!/usr/bin/python3
import sys,json,os
if '--version' in sys.argv:
    print('2.1.289 (Claude Code)');sys.exit(0)
home=os.environ['HOME']
log=open(home+'/feedback.jsonl','a')
def send(v):print(json.dumps(v),flush=True)
def control(rid,resp):
    send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    if q.get('type')!='control_request':continue
    rid=q.get('request_id');req=q.get('request',{});sub=req.get('subtype')
    if sub=='initialize':
        control(rid,{'models':[{'value':'default','displayName':'Stand-in'}]})
    elif sub=='get_status':
        control(rid,{'sections':[{'title':'Session','rows':[{'label':'Version','value':'2.1.289'},{'label':'cwd','value':os.getcwd()}]},
                                 {'title':'Environment','rows':[{'label':'Model','value':'claude-sonnet-5-5'}]}]})
    elif sub=='submit_feedback':
        log.write(json.dumps(req)+'\n');log.flush()
        control(rid,{'feedback_id':'fb-1'})
    else:control(rid,{})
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
        let names: Vec<&str> = created["snapshot"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|command| command["name"].as_str())
            .collect();
        assert!(
            names.contains(&"status") && names.contains(&"feedback"),
            "{names:?}"
        );
        let session_id = created["snapshot"]["sessionId"].clone();
        Self {
            root,
            _child: child,
            client,
            inbox,
            session_id,
        }
    }

    async fn start(&self, prompt: &str) -> Result<Value, String> {
        rpc(
            &self.client,
            "turn.start",
            json!({"sessionId":self.session_id,"prompt":prompt}),
        )
        .await
    }

    /// The turn's command output and how it ended, answering a feedback
    /// confirmation with `answer` when one is asked.
    async fn finish(&mut self, answer: Option<&str>) -> (String, Value, Option<Value>) {
        timeout(Duration::from_secs(10), async {
            let mut output = String::new();
            let mut asked = None;
            loop {
                match self.inbox.recv().await.expect("agentd stays connected") {
                    RpcInbound::Request(request) if request.method == "approval.request" => {
                        asked = Some(request.params.clone());
                        self.client
                            .respond_success(
                                request.id,
                                json!({"optionId": answer.expect("no confirmation expected")}),
                            )
                            .await
                            .unwrap();
                    }
                    RpcInbound::Notification(notification)
                        if notification.method == "session.event" =>
                    {
                        let event = &notification.params["event"]["event"];
                        if event["type"] == "command_output" {
                            output.push_str(event["text"].as_str().unwrap());
                        }
                        if event["type"] == "turn_completed" {
                            return (output, event["status"].clone(), asked);
                        }
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("the turn ends")
    }

    fn sent(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("feedback.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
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
async fn status_is_claude_codes_own_sections() {
    let mut h = Harness::new().await;
    h.start("/status").await.unwrap();
    let (output, status, asked) = h.finish(None).await;
    assert_eq!(status, "completed");
    assert!(asked.is_none());
    assert!(
        output.starts_with("**Session**\n\n| | |\n|---|---|\n| Version | 2.1.289 |"),
        "{output}"
    );
    assert!(output.contains("**Environment**") && output.contains("| Model | claude-sonnet-5-5 |"));
}

#[tokio::test]
async fn feedback_is_sent_only_once_the_person_confirms() {
    let mut h = Harness::new().await;
    h.start("/feedback The diff view froze on a large file.")
        .await
        .unwrap();
    let (output, status, asked) = h.finish(Some("feedback_send")).await;
    let asked = asked.expect("the person is asked first");
    assert_eq!(
        asked["title"],
        "Send your feedback and this conversation to Anthropic?"
    );
    assert_eq!(
        asked["detail"]["tool"]["input"]["text"],
        "The diff view froze on a large file."
    );
    assert_eq!(status, "completed");
    assert_eq!(output, "Sent to Anthropic. Feedback ID: `fb-1`");
    let sent = h.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0]["description"],
        "The diff view froze on a large file."
    );
    assert_eq!(sent[0]["surface"], "sdk");

    // `/bug` is the same command; declining sends nothing.
    h.start("/bug Another one.").await.unwrap();
    let (output, status, _) = h.finish(Some("feedback_cancel")).await;
    assert_eq!((output.as_str(), status), ("Not sent.", json!("cancelled")));
    assert_eq!(h.sent().len(), 1);

    // Nothing to send without words.
    let refused = h.start("/feedback").await.unwrap_err();
    assert!(refused.contains("Say what happened"), "{refused}");
}

// `/cd` moves the conversation through session.changeDirectory now; sent as a
// message it is refused before Claude Code sees it.
#[tokio::test]
async fn cd_sent_as_a_message_points_to_moving_the_conversation() {
    let h = Harness::new().await;
    let refused = h.start("/cd ../other").await.unwrap_err();
    assert!(refused.contains("session.changeDirectory"), "{refused}");
}
