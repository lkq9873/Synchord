//! Claude Code's plan mode ends with a plan to approve: `ExitPlanMode` comes
//! as `can_use_tool` with `requires_user_interaction` and no input, the plan
//! being the session's plan file (`get_plan`). Through production dispatch,
//! against a stand-in `claude` that answers as Claude Code 2.1.289 did on
//! 2026-10-04; no account, model or subscription use.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, RpcRequest, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const CLAUDE: &str = r#"#!/usr/bin/python3
import sys,json,os
if '--version' in sys.argv:
    print('2.1.289 (Claude Code)');sys.exit(0)
home=os.environ['HOME']
def send(v):print(json.dumps(v),flush=True)
def record(v):open(home+'/answers.jsonl','a').write(json.dumps(v)+'\n')
waiting=False
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    if q.get('type')=='control_request':
        rid=q.get('request_id');sub=q.get('request',{}).get('subtype')
        if sub=='initialize':
            resp={'models':[{'value':'default','displayName':'Stand-in'}]}
        elif sub=='get_plan':
            resp={'exists':True,'content':'# Plan\n\n1. Add a failing test.\n2. Fix the bug.','path':home+'/.claude/plans/plan.md'}
        else:
            resp={}
        send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
        continue
    if q.get('type')=='control_response' and waiting:
        answer=q['response'].get('response') or {}
        record(answer)
        waiting=False
        updates=answer.get('updatedPermissions') or []
        if answer.get('behavior')=='allow' and updates:
            send({'type':'system','subtype':'status','permissionMode':updates[0]['mode'],'status':None})
        send({'type':'result','subtype':'success','result':'done','is_error':False,'stop_reason':'completed'})
        continue
    if q.get('type')=='user':
        send({'type':'system','subtype':'init','permissionMode':'plan','model':'default'})
        send({'type':'control_request','request_id':'exit-plan','request':{'subtype':'can_use_tool','tool_name':'ExitPlanMode','display_name':'ExitPlanMode','input':{},'tool_use_id':'toolu_plan','requires_user_interaction':True}})
        waiting=True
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
            json!({"workspacePath":root.path(),"agent":"claude","transport":"native","permissionMode":"plan"}),
        )
        .await;
        let session_id = created["snapshot"]["sessionId"].clone();
        Self {
            root,
            _child: child,
            client,
            inbox,
            session_id,
        }
    }

    /// The plan's approval as the desktop receives it.
    async fn approval(&mut self) -> RpcRequest {
        rpc(
            &self.client,
            "turn.start",
            json!({"sessionId":self.session_id,"prompt":"Plan it."}),
        )
        .await;
        timeout(Duration::from_secs(10), async {
            loop {
                match self.inbox.recv().await.expect("agentd stays connected") {
                    RpcInbound::Request(request) if request.method == "approval.request" => {
                        return request;
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("the plan is put to the person")
    }

    /// What Synchord answered the stand-in's `ExitPlanMode`.
    async fn answered(&self) -> Value {
        let path = self.root.path().join("answers.jsonl");
        timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(text) = std::fs::read_to_string(&path)
                    && let Some(line) = text.lines().next()
                {
                    return serde_json::from_str(line).unwrap();
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the stand-in is answered")
    }

    async fn permission_mode(&self) -> Value {
        let snapshot = rpc(
            &self.client,
            "session.snapshot",
            json!({"sessionId":self.session_id}),
        )
        .await;
        snapshot["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|option| option["id"] == "permission_mode")
            .unwrap()["currentValue"]
            .clone()
    }
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn an_approved_plan_sets_the_mode_chosen_and_the_conversation_shows_it() {
    let mut h = Harness::new().await;
    assert_eq!(h.permission_mode().await, "plan");
    let request = h.approval().await;
    let params = &request.params;
    assert_eq!(params["title"], "Approve the plan");
    assert_eq!(
        params["detail"]["plan"],
        "# Plan\n\n1. Add a failing test.\n2. Fix the bug."
    );
    assert_eq!(params["detail"]["feedbackOption"], "plan_keep_planning");
    let options = params["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|option| option["optionId"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        options,
        [
            "plan_accept_edits",
            "plan_ask_before_edits",
            "plan_bypass_permissions",
            "plan_keep_planning"
        ]
    );
    h.client
        .respond_success(request.id, json!({"optionId":"plan_accept_edits"}))
        .await
        .unwrap();
    let answer = h.answered().await;
    assert_eq!(answer["behavior"], "allow");
    assert_eq!(
        answer["updatedPermissions"],
        json!([{"type":"setMode","mode":"acceptEdits","destination":"session"}])
    );
    // Claude Code reports the mode it now runs in, and the conversation's
    // own control follows.
    timeout(Duration::from_secs(5), async {
        while h.permission_mode().await != "acceptEdits" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the mode shown follows Claude Code's");
}

#[tokio::test]
async fn keep_planning_passes_the_persons_words_on() {
    let mut h = Harness::new().await;
    let request = h.approval().await;
    h.client
        .respond_success(
            request.id,
            json!({"optionId":"plan_keep_planning","feedback":"Cover the empty list too."}),
        )
        .await
        .unwrap();
    let answer = h.answered().await;
    assert_eq!(answer["behavior"], "deny");
    let message = answer["message"].as_str().unwrap();
    assert!(
        message.ends_with("To tell you how to proceed, the user said:\nCover the empty list too."),
        "{message}"
    );
    assert_eq!(h.permission_mode().await, "plan");
}
