//! The production inventory RPC against isolated stand-in CLIs. No installed
//! vendor executable, account, network request or model turn is used.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const CLI: &str = r#"#!/usr/bin/python3
import os,sys,json,subprocess,time
from pathlib import Path
agent=Path(sys.argv[0]).name
args=sys.argv[1:]
case=os.environ.get('FIXTURE_CASE','normal')
def send(v): print(json.dumps(v),flush=True)
def log(v):
    with open(Path(os.environ['HOME'])/'calls.jsonl','a') as f:f.write(json.dumps([agent,v])+'\n')
log(args)
if '--version' in args: print('2.1.280');sys.exit(0)
private={'command':'PRIVATE_SENTINEL','env':{'TOKEN':'PRIVATE_SENTINEL'},'url':'https://PRIVATE_SENTINEL','headers':{'Authorization':'PRIVATE_SENTINEL'}}
row={'name':'sample-'+agent,'enabled':False,'version':'1.2.3','scope':'project','description':'Fixture metadata','config':private}
if args[:2]==['app-server','--stdio'] or '--input-format' in args:
    for line in sys.stdin:
        q=json.loads(line);log(q)
        if agent=='claude':
            if q.get('type')!='control_request': raise Exception('Unexpected model input')
            sub=q['request']['subtype'];data={}
            if sub=='initialize':data={'models':[{'value':'default','displayName':'Fixture'}],'commands':[{'name':'review-fixture','description':'User skill'}],'terminal_slash_commands':[{'name':'terminal-fixture'}]}
            if sub=='mcp_status':
                if case=='mcp-failed':
                    send({'type':'control_response','response':{'subtype':'error','request_id':q['request_id'],'error':'PRIVATE_SENTINEL'}});continue
                if case=='child':
                    child=subprocess.Popen(['/usr/bin/python3','-c','import time;time.sleep(60)'],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
                    (Path(os.environ['HOME'])/'owned-child').write_text(str(child.pid))
                # Failed rows as 2.1.306 reports them: a code for the causes a host can fix, an error text never read.
                failed=lambda name,code=None:{'name':name,'status':'failed','config':private,'error':'PRIVATE_SENTINEL',**({'error_code':code} if code else {})}
                data={'mcpServers':[{'name':'my-server','status':'connected','config':private,'error':'PRIVATE_SENTINEL','error_code':'APPROVAL_REQUIRED'},
                    failed('connector','CLAUDEAI_BEARER_REJECTED'),failed('design','FIRST_PARTY_AUTH_REJECTED'),failed('project-server','APPROVAL_REQUIRED'),
                    failed('newer-cause','SOMETHING_NEW'),failed('no-cause')]}
            send({'type':'control_response','response':{'subtype':'success','request_id':q['request_id'],'response':data}})
        else:
            method=q['method']
            if method=='initialized':continue
            if method=='initialize':data={}
            elif method=='skills/list':
                data={'data':[{'cwd':q['params']['cwds'][0],'skills':[row],'errors':[]}]}
                if case=='malformed':data={'unexpected':[]}
            else:raise Exception('Unexpected method '+method)
            send({'id':q['id'],'result':data})
elif args[:2] in [['plugin','list'],['plugins','list']]:
    if case=='failed-plugin':sys.exit(1)
    # Muse Code 1.4.2 lists a plugin as what it is and its installed record.
    muse={'active':False,'valid':True,'warning':None,'plugin':{'id':row['name'],'display_name':None,'version':row['version'],'description':row['description'],'capabilities':{'skills':[{'id':'s','source_path':'PRIVATE_SENTINEL'}],'hooks':[],'mcp_servers':[],'commands':[],'reminders':[]}},'record':{'id':row['name'],'enabled':False,'cache_path':'PRIVATE_SENTINEL','source':{'path':'PRIVATE_SENTINEL','provenance':'foreign-import'}}}
    send({'installed':[row],'available':[{'name':'not-installed'}]} if agent=='codex' else {'plugins':[muse]} if agent=='muse' else [row])
elif args[:2]==['mcp','list']:send([row])
elif args[:2]==['skills','list']:send({'skills':[row],'diagnostics':[{'message':'PRIVATE_SENTINEL'}]})
else:raise Exception('Unexpected CLI invocation')
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    rpc: RpcClient,
}
impl Harness {
    async fn new(case: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("FIXTURE_CASE", case);
        for (kind, name) in [
            ("CODEX", "codex"),
            ("CLAUDE", "claude"),
            ("GROK", "grok"),
            ("MUSE", "muse"),
        ] {
            let path = root.path().join(name);
            std::fs::write(&path, CLI).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            command.env(format!("SYNCHORD_{kind}_PATH"), path);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        let h = Self { root, child, rpc };
        h.call(
            "agentd.initialize",
            json!({"clientCapabilities":{"browserToolsV1":true}}),
        )
        .await;
        h
    }
    async fn call(&self, method: &str, params: Value) -> Value {
        timeout(Duration::from_secs(25), self.rpc.call(method, params))
            .await
            .unwrap()
            .unwrap()
    }
    async fn read(&self, agent: &str) -> Value {
        self.call(
            "agent.extensions",
            json!({"agent":agent,"workspacePath":self.root.path()}),
        )
        .await
    }
    async fn stop(mut self) {
        self.call("agentd.shutdown", json!({})).await;
        timeout(Duration::from_secs(5), self.child.wait())
            .await
            .unwrap()
            .unwrap();
    }
}
fn section<'a>(value: &'a Value, kind: &str) -> &'a Value {
    value["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|section| section["kind"] == kind)
        .unwrap()
}

#[tokio::test]
async fn reads_each_agents_inventory_without_creating_conversations_or_returning_configuration() {
    let h = Harness::new("normal").await;
    // Antigravity's is its desktop server's: `antigravity_server_extensions`.
    for agent in ["codex", "claude", "grok", "muse"] {
        let data = h.read(agent).await;
        assert_eq!(data["agent"], agent);
        assert!(
            !data.to_string().contains("PRIVATE_SENTINEL"),
            "private configuration escaped: {agent}"
        );
        assert_eq!(section(&data, "plugins")["status"], "ready");
        assert_eq!(
            section(&data, "plugins")["entries"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            section(&data, "plugins")["entries"][0]["status"],
            "disabled"
        );
        assert_eq!(data["browserBridge"], true);
        if agent == "claude" {
            assert_eq!(
                section(&data, "commands_and_skills")["entries"]
                    .as_array()
                    .unwrap()
                    .len(),
                2
            );
            assert_eq!(
                section(&data, "mcp_servers")["entries"][0]["status"],
                "connected"
            );
            // A failed server's cause where Claude Code names one the person
            // can fix; nothing for any other, nor for a server not failed.
            let failures = section(&data, "mcp_servers")["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| {
                    (
                        entry["name"].as_str().unwrap(),
                        entry.get("failure").cloned(),
                    )
                })
                .collect::<Vec<_>>();
            assert_eq!(
                failures,
                vec![
                    ("my-server", None),
                    ("connector", Some(json!("claude_ai_sign_in_rejected"))),
                    ("design", Some(json!("anthropic_sign_in_rejected"))),
                    ("project-server", Some(json!("approval_required"))),
                    ("newer-cause", None),
                    ("no-cause", None),
                ]
            );
        } else if agent == "muse" {
            // Its servers are its settings', of which there are none here.
            assert_eq!(section(&data, "mcp_servers")["status"], "ready");
            assert!(
                section(&data, "mcp_servers")["entries"]
                    .as_array()
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(section(&data, "skills")["issueCount"], 1);
        }
    }
    let state = h.call("state.snapshot", json!({})).await;
    assert!(state["sessions"].as_array().unwrap().is_empty());
    h.stop().await;
}

#[tokio::test]
async fn malformed_and_failed_sections_preserve_other_readings_and_are_never_empty_successes() {
    let h = Harness::new("malformed").await;
    let data = h.read("codex").await;
    assert_eq!(section(&data, "skills")["status"], "error");
    assert_eq!(section(&data, "mcp_servers")["status"], "ready");
    h.stop().await;
    let h = Harness::new("mcp-failed").await;
    let data = h.read("claude").await;
    assert_eq!(section(&data, "commands_and_skills")["status"], "ready");
    assert_eq!(section(&data, "mcp_servers")["status"], "error");
    assert!(!data.to_string().contains("PRIVATE_SENTINEL"));
    h.stop().await;
    let h = Harness::new("failed-plugin").await;
    let data = h.read("muse").await;
    assert_eq!(section(&data, "plugins")["status"], "error");
    assert_eq!(section(&data, "skills")["status"], "ready");
    h.stop().await;
}

#[tokio::test]
async fn a_live_claude_inventory_keeps_session_identity_and_uses_its_existing_process() {
    let h = Harness::new("normal").await;
    let created = h
        .call(
            "session.create",
            json!({"agent":"claude","transport":"native","workspacePath":h.root.path()}),
        )
        .await;
    let id = &created["snapshot"]["sessionId"];
    let data = h
        .call(
            "agent.extensions",
            json!({"agent":"claude","workspacePath":h.root.path(),"sessionId":id}),
        )
        .await;
    assert_eq!(data["sessionId"], *id);
    assert_eq!(section(&data, "mcp_servers")["status"], "ready");
    let invalid = h
        .rpc
        .call(
            "agent.extensions",
            json!({"agent":"codex","workspacePath":h.root.path(),"sessionId":id}),
        )
        .await;
    assert!(invalid.is_err());
    let snapshot = h.call("session.snapshot", json!({"sessionId":id})).await;
    assert!(snapshot["turns"].as_array().unwrap().is_empty());
    let calls = std::fs::read_to_string(h.root.path().join("calls.jsonl")).unwrap();
    assert!(
        !calls.contains("--no-session-persistence"),
        "inventory launched a second Claude process"
    );
    h.stop().await;
}

#[tokio::test]
async fn finishing_a_metadata_probe_stops_its_owned_mcp_child() {
    let h = Harness::new("child").await;
    h.read("claude").await;
    let pid = std::fs::read_to_string(h.root.path().join("owned-child")).unwrap();
    timeout(Duration::from_secs(3), async {
        loop {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"));
            if stat.is_err() || stat.unwrap().split_whitespace().nth(2) == Some("Z") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("owned MCP child must not survive inventory");
    h.stop().await;
}
