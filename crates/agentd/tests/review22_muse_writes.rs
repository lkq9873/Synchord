//! Synchord's state folder -- its conversations' records and limits among
//! them -- is no Muse Code conversation's to write: a write Muse asks about
//! is refused there without a dialog, and any other is the person's.
//! Owned stand-in host; no account, no model.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::PathBuf, process::Stdio, sync::Arc, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, connect_rpc};
use tokio::{
    process::{Child, Command},
    sync::Mutex,
    time::{sleep, timeout},
};

const FIXTURE: &str = r#"#!/usr/bin/python3
import sys,json,os
# The title host is another process with nothing kept; it is not served here.
if '--no-session-log' in sys.argv: sys.exit(0)
if '--version' in sys.argv: print('Muse Code 1.4.24');sys.exit(0)
home=os.environ['HOME'];native='fixture-session';turn=None
writes=json.loads(os.environ.get('FIXTURE_WRITES','[]'))
pending=[0]
def log(v):open(home+'/calls.jsonl','a').write(json.dumps(v)+'\n')
def send(v):print(json.dumps(v),flush=True)
def reply(q,v):send({'jsonrpc':'2.0','id':q['id'],'result':v})
def notify(m,p):send({'jsonrpc':'2.0','method':m,'params':p})
for line in sys.stdin:
 q=json.loads(line);m=q.get('method');p=q.get('params',{})
 if m:log({'method':m,'params':p})
 if m=='initialize':reply(q,{'schema':{'version':1},'serverInfo':{'version':'1.4.24'},'grantedCapabilities':[],'sandboxAvailability':'available','platformOs':'linux'})
 elif m=='session/start':reply(q,{'session':{'sessionId':native,'modelId':p.get('modelId') or 'fixture','approvalMode':{'mode':'promptUnmatched'}},'viewCursor':'v1'})
 elif m=='model/list':reply(q,{'models':[{'modelId':'fixture'}]})
 elif m=='session/setApprovalMode':reply(q,{'effectiveMode':{'mode':p['mode']},'status':'accepted'})
 elif m=='turn/start':
  turn=p['commandId'];pending[0]=len(writes)
  reply(q,{'turnId':turn,'status':'accepted','disposition':'started'})
  notify('turn/started',{'sessionId':native,'turnId':turn})
  for i,path in enumerate(writes):
   aid='approval-%d'%i
   notify('approval/requested',{'approvalId':aid,'sessionId':native,'turnId':turn,'itemId':aid,'taskId':aid,'toolCallId':'call-%d'%i,'toolName':'write_file','protectedWrite':True,'judgeEscalated':False,'subject':{'kind':'fileAccess','access':'write','path':path,'toolName':'write_file'},'rawArgs':json.dumps({'path':path,'content':'probe'}),'currentRequirementId':{'approvalId':aid,'sourceIndex':0},'availableChoices':[{'choiceId':'allow_once','label':'Allow once','decision':'approved','scope':'once'},{'choiceId':'abort','label':'Reject','decision':'abort','scope':'once'}]})
  if not writes:notify('turn/completed',{'sessionId':native,'turnId':turn,'terminal':'completed'})
 elif m=='approval/decide':
  reply(q,{'status':'accepted'})
  pending[0]-=1
  if pending[0]==0 and turn:notify('turn/completed',{'sessionId':native,'turnId':turn,'terminal':'completed'})
 elif 'id' in q:reply(q,{})
"#;

struct Harness {
    root: tempfile::TempDir,
    _child: Child,
    rpc: RpcClient,
    asked: Arc<Mutex<Vec<Value>>>,
}

impl Harness {
    /// `writes` are path segments under this harness's root, joined here
    /// so the stand-in host is told the paths of the run that serves it.
    async fn new(writes: &[&[&str]]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let muse = root.path().join("muse");
        std::fs::write(&muse, FIXTURE).unwrap();
        std::fs::set_permissions(&muse, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::create_dir_all(root.path().join("home")).unwrap();
        std::fs::create_dir_all(root.path().join("ws")).unwrap();
        let writes: Vec<String> = writes
            .iter()
            .map(|segments| {
                segments
                    .iter()
                    .fold(root.path().to_path_buf(), |path, segment| {
                        path.join(segment)
                    })
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path().join("home"))
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("XDG_DATA_HOME", root.path().join("data"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_MUSE_PATH", &muse)
            .env("FIXTURE_WRITES", serde_json::to_string(&writes).unwrap())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        // The person at this desktop allows whatever they are asked, so a
        // write that went through says it was forwarded, not approved here.
        let (client, seen) = (rpc.clone(), asked.clone());
        tokio::spawn(async move {
            while let Some(inbound) = inbox.recv().await {
                if let RpcInbound::Request(request) = inbound {
                    if request.method == "approval.request" {
                        seen.lock().await.push(request.params.clone());
                        let _ = client
                            .respond_success(request.id, json!({"optionId": "allow_once"}))
                            .await;
                    } else {
                        let _ = client
                            .respond_error(request.id, -32601, "refused by this test")
                            .await;
                    }
                }
            }
        });
        Self {
            root,
            _child: child,
            rpc,
            asked,
        }
    }

    fn ws(&self) -> PathBuf {
        self.root.path().join("ws")
    }

    async fn try_call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(20), self.rpc.call(method, params))
            .await
            .unwrap()
            .map_err(|error| error.to_string())
    }

    async fn call(&self, method: &str, params: Value) -> Value {
        self.try_call(method, params)
            .await
            .unwrap_or_else(|error| panic!("{method} failed: {error}"))
    }

    async fn create(&self, mode: &str) -> Value {
        self.call(
            "session.create",
            json!({"agent":"muse","transport":"msp","workspacePath":self.ws(),
                   "permissionMode":mode}),
        )
        .await["snapshot"]["sessionId"]
            .clone()
    }

    async fn turn(&self, session: &Value) {
        self.call("turn.start", json!({"sessionId":session,"prompt":"go"}))
            .await;
        timeout(Duration::from_secs(15), async {
            loop {
                let snapshot = self
                    .call("session.snapshot", json!({"sessionId":session}))
                    .await;
                if snapshot["runtime"] == "ready" {
                    break;
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the turn finishes");
    }

    fn log(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("home").join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn calls(&self, method: &str) -> Vec<Value> {
        self.log()
            .into_iter()
            .filter(|entry| entry["method"] == method)
            .map(|entry| entry["params"].clone())
            .collect()
    }

    /// The choice Synchord sent back for each scripted write, in order.
    fn decisions(&self) -> Vec<Value> {
        let mut by_id: Vec<(String, Value)> = self
            .calls("approval/decide")
            .into_iter()
            .map(|params| {
                (
                    params["approvalId"].as_str().unwrap().to_owned(),
                    params["choiceId"].clone(),
                )
            })
            .collect();
        by_id.sort_by(|left, right| left.0.cmp(&right.0));
        by_id.into_iter().map(|(_, choice)| choice).collect()
    }
}

/// The writes one scripted turn asks for, as segments under a harness
/// root: Synchord's state, then elsewhere, inside the workspace and out.
const WRITES: &[&[&str]] = &[
    &["state", "session-tool-restrictions", "probe.json"],
    &["ws", ".git", "config"],
    &["ws", ".claude", "settings.json"],
    &["outside", "elsewhere.txt"],
    &["ws", "ok.txt"],
];

#[tokio::test]
async fn a_write_into_synchords_state_is_refused_and_any_other_is_the_persons() {
    let h = Harness::new(WRITES).await;
    let session = h.create("promptUnmatched").await;
    h.turn(&session).await;
    assert_eq!(
        h.decisions(),
        [
            json!("abort"),
            json!("allow_once"),
            json!("allow_once"),
            json!("allow_once"),
            json!("allow_once"),
        ]
    );
    // All but the first reached the desktop, which allowed them.
    assert_eq!(h.asked.lock().await.len(), 4);
}
