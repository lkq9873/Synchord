//! Production RPC over synthetic native transports; no credentials or models.
#![cfg(unix)]
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};

use serde_json::{Value, json};
use synchord_protocol::{RpcClient, RpcInbound, connect_rpc};
use tokio::{process::Command, time::timeout};

const OUTPUT: &str = "日志🌱\n";
const FIXTURE: &str = r#"#!/usr/bin/python3
import json,sys,os
from pathlib import Path
agent=os.environ['FIXTURE_AGENT']
if '--version' in sys.argv:
 print('codex-cli 0.160.0' if agent=='codex' else '2.1.289 (Claude Code)');sys.exit(0)
def send(v): print(json.dumps(v),flush=True)
text='BEGIN\n'+'日志🌱\n'*20000+'\nEND'
for line in sys.stdin:
 q=json.loads(line)
 if agent=='codex':
  method=q.get('method')
  if method=='initialize':result={'userAgent':'fixture'}
  elif method=='model/list':result={'data':[{'model':'fixture','displayName':'Fixture','defaultReasoningEffort':'low','supportedReasoningEfforts':[{'reasoningEffort':'low'}]}]}
  elif method in ('thread/start','thread/resume'):result={'thread':{'id':'native'}}
  elif method=='turn/start':result={'turn':{'id':'turn'}}
  else:result={}
  if 'id' in q:send({'jsonrpc':'2.0','id':q['id'],'result':result})
  if method=='turn/start':
   def notify(method,**params):send({'jsonrpc':'2.0','method':method,'params':{'threadId':'native','turnId':'turn',**params}})
   item={'id':'cmd','type':'commandExecution','command':'fixture-command','status':'inProgress'}
   notify('item/started',item=item)
   notify('item/commandExecution/outputDelta',itemId='cmd',delta='PREVIEW '+text)
   notify('item/commandExecution/outputDelta',threadId='other',itemId='cmd',delta='FOREIGN')
   final={**item,'status':'completed','exitCode':0}
   if 'stream-only' not in str(q):final['aggregatedOutput']=text
   notify('item/completed',item=final)
   notify('turn/completed',turn={'id':'turn','status':'completed'})
 elif q.get('type')=='control_request':
  r=q['request'];sub=r.get('subtype');result={}
  if sub=='initialize':result={'models':[{'value':'default','displayName':'Fixture'}]}
  send({'type':'control_response','response':{'subtype':'success','request_id':q['request_id'],'response':result}})
 elif q.get('type')=='user':
  native=sys.argv[sys.argv.index('--session-id')+1] if '--session-id' in sys.argv else 'native'
  path=Path(os.environ['HOME'])/'.claude/projects/fixture'/native/'tool-results/output.txt'
  path.parent.mkdir(parents=True,exist_ok=True);path.write_text(text)
  send({'type':'assistant','parent_tool_use_id':None,'message':{'content':[{'type':'tool_use','id':'cmd','name':'Bash','input':{'command':'fixture-command'}}]}})
  if 'invalid' in str(q):path=path.parents[2]/'outside.txt';path.write_text('OUTSIDE')
  send({'type':'user','message':{'content':[{'type':'tool_result','tool_use_id':'cmd','content':'BEGIN\npreview\nEND'}]},'tool_use_result':{'stdout':'BEGIN\npreview\nEND','stderr':'','persistedOutputPath':str(path),'persistedOutputSize':len(text.encode())}})
  send({'type':'result','subtype':'success','result':'done','is_error':False,'stop_reason':'completed'})
"#;

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .unwrap()
}

async fn exercise(agent: &str, prompt: &str) {
    let root = tempfile::tempdir().unwrap();
    let fixture = root.path().join("fixture");
    std::fs::write(&fixture, FIXTURE).unwrap();
    std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env(
            if agent == "codex" {
                "SYNCHORD_CODEX_PATH"
            } else {
                "SYNCHORD_CLAUDE_PATH"
            },
            &fixture,
        )
        .env("FIXTURE_AGENT", agent)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (client, mut inbox) =
        connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let created = rpc(
        &client,
        "session.create",
        json!({"workspacePath":root.path(),"agent":agent,"transport":"native"}),
    )
    .await;
    let session = &created["snapshot"]["sessionId"];
    rpc(
        &client,
        "turn.start",
        json!({"sessionId":session,"prompt":prompt}),
    )
    .await;
    let mut tool = Value::Null;
    let mut readable = false;
    timeout(Duration::from_secs(10), async {
        while let Some(inbound) = inbox.recv().await {
            if let RpcInbound::Notification(notification) = inbound {
                let event = &notification.params["event"]["event"];
                if event["type"] == "tool_call" && event["status"] == "completed" {
                    tool = event["tool_call_id"].clone();
                    readable = event["detail"]["output"]["outputReadable"] == true;
                    assert!(
                        prompt == "invalid"
                            || event["detail"]["output"]["omittedBytes"]
                                .as_u64()
                                .unwrap_or(0)
                                > 0
                    );
                }
                if event["type"] == "turn_completed" {
                    break;
                }
            }
        }
    })
    .await
    .unwrap();
    assert!(tool.is_string());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    if prompt == "invalid" {
        assert!(!readable);
        assert!(
            client
                .call(
                    "session.readToolOutput",
                    json!({"sessionId":session,"toolCallId":tool})
                )
                .await
                .is_err()
        );
    } else {
        assert!(readable);
        let expected = format!(
            "{}BEGIN\n{}\nEND",
            if prompt == "stream-only" {
                "PREVIEW "
            } else {
                ""
            },
            OUTPUT.repeat(20_000)
        );
        rpc(&client, "session.close", json!({"sessionId":session})).await;
        let mut offset = 0;
        let mut whole = String::new();
        loop {
            let page = rpc(
                &client,
                "session.readToolOutput",
                json!({"sessionId":session,"toolCallId":tool,"offset":offset}),
            )
            .await;
            whole.push_str(page["text"].as_str().unwrap());
            let next = page["nextOffset"].as_u64().unwrap();
            assert!(next > offset);
            offset = next;
            if page["end"] == true {
                break;
            }
        }
        assert_eq!(whole, expected);
        assert_eq!(offset, expected.len() as u64);
        assert!(
            client
                .call(
                    "session.readToolOutput",
                    json!({"sessionId":session,"toolCallId":"other"})
                )
                .await
                .is_err()
        );
        let other = rpc(
            &client,
            "session.create",
            json!({"workspacePath":root.path(),"agent":agent,"transport":"native"}),
        )
        .await;
        assert!(
            client
                .call(
                    "session.readToolOutput",
                    json!({"sessionId":other["snapshot"]["sessionId"],"toolCallId":tool})
                )
                .await
                .is_err()
        );
        let replay = rpc(
            &client,
            "session.events",
            json!({"sessionId":session,"afterSeq":0}),
        )
        .await;
        assert!(replay.to_string().contains("outputReadable"));
        assert!(!replay.to_string().contains("FOREIGN"));
    }
    rpc(&client, "agentd.shutdown", json!({})).await;
    timeout(Duration::from_secs(3), child.wait())
        .await
        .unwrap()
        .unwrap();
    if prompt != "invalid" {
        // The passive reader after a daemon restart has no vendor executable.
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        let page = rpc(
            &client,
            "session.readToolOutput",
            json!({"sessionId":session,"toolCallId":tool}),
        )
        .await;
        assert!(page["text"].as_str().unwrap().contains("BEGIN"));
        rpc(&client, "session.delete", json!({"sessionId":session})).await;
        assert!(
            client
                .call(
                    "session.readToolOutput",
                    json!({"sessionId":session,"toolCallId":tool})
                )
                .await
                .is_err()
        );
        rpc(&client, "agentd.shutdown", json!({})).await;
        timeout(Duration::from_secs(3), child.wait())
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn codex_final_output_is_whole_authoritative_and_readable_after_closing() {
    exercise("codex", "final").await;
}
#[tokio::test]
async fn codex_stream_remains_whole_without_a_final_aggregate() {
    exercise("codex", "stream-only").await;
}
#[tokio::test]
async fn claude_persisted_output_is_whole_and_readable_after_closing() {
    exercise("claude", "final").await;
}
#[tokio::test]
async fn claude_cannot_advertise_or_read_an_unowned_path() {
    exercise("claude", "invalid").await;
}
