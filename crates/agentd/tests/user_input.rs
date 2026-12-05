//! End-to-end stdio callbacks on the actual adapters, with isolated protocol
//! fixtures. No vendor account, model request or user configuration is used.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, connect_rpc};
use tokio::process::{Child, Command};

const FIXTURE: &str = r#"#!/usr/bin/python3
import sys,json,os,threading
# Synchord asks for a conversation's title in a Muse host of its own, started
# with --disable-shell (muse_title.rs); this stand-in serves conversations.
if '--disable-shell' in sys.argv: sys.exit(0)
mode=os.environ['FIXTURE_PROTOCOL']
root=os.environ['HOME']
if '--version' in sys.argv:
 print('1.0.3');sys.exit(0)
def send(v):
 print(json.dumps(v),flush=True)
def reply(q,v):send({'jsonrpc':'2.0','id':q['id'],'result':v})
def notify(m,p):send({'jsonrpc':'2.0','method':m,'params':p})
native='native'; turn='native-turn'; prompt=None; acknowledged=False; last_question=None
form={'sessionId':native,'mode':'form','message':'Which style?','requestedSchema':{'type':'object','properties':{'style':{'type':'string','oneOf':[{'const':'A','title':'A'},{'const':'B','title':'B'}]}},'required':['style']}}
questions=[{'id':'style','header':'Style','question':'Which style?','isOther':True,'options':[{'label':'A'},{'label':'B'}]}]
kind=os.environ.get('FIXTURE_ASK','')
page={'mode':'url','message':'Sign in to Probe','url':'https://probe.example/login?state=1','elicitationId':'e-1'}
mcp_form={k:v for k,v in form.items() if k!='sessionId'}
def finish():
 if mode=='acp': reply(prompt,{'stopReason':'end_turn'})
 elif mode=='codex':notify('turn/completed',{'threadId':native,'turn':{'id':turn,'status':'completed'}})
 elif mode=='claude':send({'type':'result','subtype':'success','result':'done','is_error':False})
 else:notify('turn/completed',{'sessionId':native,'turnId':turn,'terminal':'completed'})
def withdraw():
 if mode=='acp':notify('$/cancel_request',{'requestId':900})
 elif mode=='codex':notify('serverRequest/resolved',{'threadId':native,'requestId':900})
 elif mode=='claude':send({'type':'control_cancel_request','request_id':'question'})
 else:notify('userInput/settled',{'sessionId':native,'userInputId':'input-1','outcome':'timedOut'})
 finish()
def ask():
 global acknowledged,last_question
 if mode=='acp':send({'jsonrpc':'2.0','id':900,'method':'elicitation/create','params':form})
 elif mode=='codex' and kind:
  asked=mcp_form if kind=='mcp-form' else page
  send({'jsonrpc':'2.0','id':900,'method':'mcpServer/elicitation/request','params':{'threadId':native,'turnId':turn,'serverName':'probe',**asked}})
 elif mode=='codex':send({'jsonrpc':'2.0','id':900,'method':'item/tool/requestUserInput','params':{'threadId':native,'turnId':turn,'questions':questions}})
 elif mode=='claude' and kind=='mcp-form':send({'type':'control_request','request_id':'question','request':{'subtype':'elicitation','mcp_server_name':'probe','message':'Which style?','mode':'form','requested_schema':form['requestedSchema']}})
 elif mode=='claude' and kind=='mcp-url':send({'type':'control_request','request_id':'question','request':{'subtype':'elicitation','mcp_server_name':'probe','message':page['message'],'mode':'url','url':page['url'],'elicitation_id':'e-1'}})
 elif mode=='claude':send({'type':'control_request','request_id':'question','request':{'subtype':'can_use_tool','tool_name':'AskUserQuestion','input':{'questions':questions},'requires_user_interaction':True}})
 else:
  q={**questions[0],'selection':{'mode':'single'}}
  p={'sessionId':native,'turnId':turn,'userInputId':'input-1','questions':[q]};last_question=p
  send({'jsonrpc':'2.0','id':900,'method':'userInput/request','params':p})
  notify('userInput/requested',p)
 if os.environ.get('FIXTURE_WITHDRAW')=='1':threading.Timer(.15,withdraw).start()
for line in sys.stdin:
 q=json.loads(line);m=q.get('method');p=q.get('params',{})
 if q.get('type')=='control_request':
  send({'type':'control_response','response':{'subtype':'success','request_id':q['request_id'],'response':{'models':[{'value':'default','displayName':'Fixture','supportedEffortLevels':['high']}]}}});continue
 if q.get('type')=='user':ask();continue
 if q.get('type')=='control_response':
  open(root+'/answer.json','w').write(json.dumps(q['response']['response']))
  if os.environ.get('FIXTURE_WITHDRAW')!='1':finish()
  continue
 if q.get('id')==900 and 'result' in q:
  if mode=='muse':
   assert q['result']=={};acknowledged=True
  else:
   open(root+'/answer.json','w').write(json.dumps(q['result']))
   if os.environ.get('FIXTURE_WITHDRAW')!='1':finish()
  continue
 if m=='initialize':
  if mode=='acp':
   assert p['clientCapabilities']['elicitation']=={'form':{},'url':{}}
   reply(q,{'protocolVersion':1,'agentInfo':{'name':'fixture','version':'1.0.3'},'agentCapabilities':{}})
  elif mode=='muse':reply(q,{'schema':{'version':1},'serverInfo':{'version':'1.0.3'}})
  else:reply(q,{'userAgent':'fixture/1.0.3'})
 elif m=='session/new':reply(q,{'sessionId':native})
 elif m=='thread/start':reply(q,{'thread':{'id':native}})
 elif m=='session/start':reply(q,{'session':{'sessionId':native,'modelId':'fixture','approvalMode':{'mode':'promptUnmatched'}}})
 elif m=='model/list':reply(q,{'data':[{'model':'fixture','defaultReasoningEffort':'medium','supportedReasoningEfforts':[{'reasoningEffort':'medium'}]}],'models':[{'modelId':'fixture'}]})
 elif m=='session/prompt':prompt=q;ask()
 elif m=='turn/start':
  if mode=='muse':turn=p['commandId']
  reply(q,{'turnId':turn,'turn':{'id':turn},'commandId':p.get('commandId'),'status':'accepted'});ask()
 elif m in ['userInput/answer','userInput/cancel','userInput/clarify']:
  assert acknowledged, 'MSP requires delivery acknowledgement before answering'
  assert os.environ.get('FIXTURE_WITHDRAW')!='1','withdrawn Muse question must not send another mutation'
  assert p['commandId'][14]=='7','MSP commands must use UUIDv7'
  open(root+'/answer.json','w').write(json.dumps(p))
  reply(q,{'status':'accepted','userInputId':'input-1'})
  notify('userInput/requested',last_question)
  notify('userInput/settled',{'sessionId':native,'userInputId':'input-1','outcome':'answered'})
  finish()
 elif m in ['turn/interrupt','session/cancel']:
  if 'id' in q:reply(q,{})
 elif 'id' in q:reply(q,{})
"#;
struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    inbox: RpcInbox,
    session: Value,
}
impl Harness {
    async fn new(agent: &str, transport: &str, mode: &str, withdraw: bool) -> Self {
        Self::asking(agent, transport, mode, withdraw, "").await
    }
    /// `ask` picks what the fixture asks instead of its own question: an MCP
    /// server's form (`mcp-form`) or page (`mcp-url`).
    async fn asking(agent: &str, transport: &str, mode: &str, withdraw: bool, ask: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let entry = root.path().join("fixture");
        std::fs::write(&entry, FIXTURE).unwrap();
        std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("FIXTURE_PROTOCOL", mode)
            .env("FIXTURE_WITHDRAW", if withdraw { "1" } else { "0" })
            .env("FIXTURE_ASK", ask);
        for key in [
            "SYNCHORD_CODEX_PATH",
            "SYNCHORD_CLAUDE_PATH",
            "SYNCHORD_GROK_PATH",
            "SYNCHORD_MUSE_PATH",
        ] {
            command.env(key, &entry);
        }
        let mut child = command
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
            json!({"workspacePath":root.path(),"agent":agent,"transport":transport}),
        )
        .await;
        let session = created["snapshot"]["sessionId"].clone();
        assert!(session.is_string(), "{created}");
        Self {
            root,
            child,
            client,
            inbox,
            session,
        }
    }
    async fn start(&self) {
        rpc(
            &self.client,
            "turn.start",
            json!({"sessionId":self.session,"prompt":"fixture question"}),
        )
        .await;
    }
    async fn question(&mut self) -> synchord_protocol::RpcRequest {
        tokio::time::timeout(Duration::from_secs(6), async {
            loop {
                if let Some(RpcInbound::Request(r)) = self.inbox.recv().await {
                    assert_eq!(r.method, "input.request");
                    return r;
                }
            }
        })
        .await
        .unwrap()
    }
    async fn dismiss(&mut self, input: &Value) {
        tokio::time::timeout(Duration::from_secs(6), async {
            loop {
                match self.inbox.recv().await {
                    Some(RpcInbound::Notification(n)) if n.method == "input.dismiss" => {
                        assert_eq!(&n.params["inputId"], input);
                        return;
                    }
                    Some(RpcInbound::Request(r)) => panic!("Duplicate question: {r:?}"),
                    _ => {}
                }
            }
        })
        .await
        .unwrap();
    }
    async fn answer_file(&self) -> Value {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(bytes) = std::fs::read(self.root.path().join("answer.json"))
                    && let Ok(v) = serde_json::from_slice(&bytes)
                {
                    return v;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap()
    }
    async fn stop(mut self) {
        rpc(&self.client, "agentd.shutdown", json!({})).await;
        assert!(
            tokio::time::timeout(Duration::from_secs(5), self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
}
async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    tokio::time::timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .unwrap_or_else(|e| panic!("{method}: {e}"))
}
// Antigravity's form questions came only from its ACP route, retired on
// 2026-09-24; its native CLI has no headless question channel.
const ROUTES: [(&str, &str, &str); 4] = [
    ("grok", "acp", "acp"),
    ("codex", "native", "codex"),
    ("claude", "native", "claude"),
    ("muse", "msp", "muse"),
];
#[tokio::test]
async fn all_question_adapters_deliver_the_users_answer_without_blocking_stdio() {
    for (agent, transport, mode) in ROUTES {
        let mut h = Harness::new(agent, transport, mode, false).await;
        h.start().await;
        let q = h.question().await;
        assert_eq!(q.params["sessionId"], h.session);
        let field = if mode == "claude" {
            "question_0"
        } else {
            "style"
        };
        // Another RPC remains responsive while the Agent awaits the user's answer.
        rpc(
            &h.client,
            "agent.update.status",
            json!({"target":"codex_cli"}),
        )
        .await;
        h.client
            .respond_success(q.id, json!({"action":"accept","values":{field:"B"}}))
            .await
            .unwrap();
        h.dismiss(&q.params["inputId"]).await;
        let actual = h.answer_file().await;
        if mode == "muse" {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    match h.inbox.recv().await {
                        Some(RpcInbound::Request(r)) => panic!("Answered question reopened: {r:?}"),
                        Some(RpcInbound::Notification(n))
                            if n.params
                                .pointer("/event/event/type")
                                .and_then(Value::as_str)
                                == Some("turn_completed") =>
                        {
                            break;
                        }
                        _ => {}
                    }
                }
            })
            .await
            .unwrap();
        }
        match mode {
            "acp" => assert_eq!(actual, json!({"action":"accept","content":{"style":"B"}})),
            "codex" => assert_eq!(actual, json!({"answers":{"style":{"answers":["B"]}}})),
            "claude" => {
                assert_eq!(actual["behavior"], "allow");
                assert_eq!(
                    actual["updatedInput"]["answers"],
                    json!({"Which style?":"B"})
                );
            }
            "muse" => assert_eq!(
                actual["answers"],
                json!([{"questionId":"style","selectedLabel":"B"}])
            ),
            _ => unreachable!(),
        }
        h.stop().await;
    }
}
#[tokio::test]
async fn mcp_servers_ask_their_forms_and_pages_through_the_same_dialog() {
    for (agent, mode) in [("codex", "codex"), ("claude", "claude")] {
        for kind in ["mcp-form", "mcp-url"] {
            let mut h = Harness::asking(agent, "native", mode, false, kind).await;
            h.start().await;
            let q = h.question().await;
            assert_eq!(q.params["askedBy"], "probe", "{agent} {kind}");
            let values = if kind == "mcp-url" {
                assert_eq!(q.params["title"], "Sign in to Probe");
                assert_eq!(q.params["url"], "https://probe.example/login?state=1");
                assert_eq!(q.params["fields"], json!([]));
                json!({})
            } else {
                assert_eq!(q.params["title"], "Which style?");
                assert!(q.params.get("url").is_none());
                json!({"style":"B"})
            };
            h.client
                .respond_success(q.id, json!({"action":"accept","values":values}))
                .await
                .unwrap();
            h.dismiss(&q.params["inputId"]).await;
            let expected = match (mode, kind) {
                (_, "mcp-form") => json!({"action":"accept","content":{"style":"B"}}),
                ("codex", _) => json!({"action":"accept","content":null}),
                _ => json!({"action":"accept"}),
            };
            assert_eq!(h.answer_file().await, expected, "{agent} {kind}");
            h.stop().await;
        }
    }
}

#[tokio::test]
async fn muse_takes_a_reply_in_the_persons_own_words_instead_of_answers() {
    let mut h = Harness::new("muse", "msp", "muse", false).await;
    h.start().await;
    let q = h.question().await;
    assert_eq!(q.params["clarifies"], true);
    h.client
        .respond_success(
            q.id,
            json!({"action":"accept","values":{},"clarification":"Neither: keep the current style."}),
        )
        .await
        .unwrap();
    h.dismiss(&q.params["inputId"]).await;
    let sent = h.answer_file().await;
    assert_eq!(
        sent["clarification"],
        json!({"content":"Neither: keep the current style.","format":"text"})
    );
    assert!(sent.get("answers").is_none());
    h.stop().await;

    // Only where it was offered: another Agent's question takes none.
    let mut h = Harness::new("codex", "native", "codex", false).await;
    h.start().await;
    let q = h.question().await;
    assert!(q.params.get("clarifies").is_none());
    h.client
        .respond_success(
            q.id,
            json!({"action":"accept","values":{},"clarification":"Words."}),
        )
        .await
        .unwrap();
    h.dismiss(&q.params["inputId"]).await;
    let sent = h.answer_file().await;
    assert!(!sent.to_string().contains("Words."), "{sent}");
    h.stop().await;
}

#[tokio::test]
async fn withdrawn_questions_close_without_a_user_response() {
    for (agent, transport, mode) in ROUTES {
        eprintln!("withdraw {agent}/{transport}");
        let mut h = Harness::new(agent, transport, mode, true).await;
        h.start().await;
        let q = h.question().await;
        h.dismiss(&q.params["inputId"]).await;
        if mode == "muse" {
            assert!(!h.root.path().join("answer.json").exists());
        }
        h.stop().await;
    }
}
