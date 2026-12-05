//! The name Claude Code's requests go out under: Claude Code's own (`sdk-cli`
//! in the mode Synchord runs it in) until the person chooses Synchord's, then
//! `synchord` for every Claude Code process started after the choice, kept
//! across a restart of the service. A name the service itself inherited (one
//! started from inside another Claude session) never reaches Claude Code.
//!
//! The production native adapter over stdio against a stand-in `claude` that
//! records the name it was given. No login, model or allowance is involved.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const CLAUDE: &str = r#"#!/usr/bin/python3
import sys,json,os
if '--version' in sys.argv:
    print('2.1.329 (Claude Code)');sys.exit(0)
with open(os.environ['HOME']+'/names.jsonl','a') as f:
    f.write(json.dumps({'name':os.environ.get('CLAUDE_CODE_ENTRYPOINT')})+'\n')
def send(v):print(json.dumps(v),flush=True)
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    if q.get('type')=='control_request':
        send({'type':'control_response','response':{'subtype':'success','request_id':q.get('request_id'),'response':{'models':[{'value':'default','displayName':'Opus'}]}}})
"#;

struct Service {
    child: Child,
    client: RpcClient,
}

async fn start(root: &Path) -> Service {
    let claude = root.join("claude");
    if !claude.exists() {
        std::fs::write(&claude, CLAUDE).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root)
        .env("SYNCHORD_STATE_DIR", root.join("state"))
        .env("SYNCHORD_CLAUDE_PATH", &claude)
        // As when the service is started from inside the Claude desktop app.
        .env("CLAUDE_CODE_ENTRYPOINT", "claude-desktop")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (client, mut inbox) =
        connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    Service { child, client }
}

impl Service {
    async fn call(&self, method: &str, params: Value) -> Value {
        timeout(Duration::from_secs(10), self.client.call(method, params))
            .await
            .unwrap()
            .unwrap()
    }

    async fn settings(&self) -> Value {
        self.call("state.snapshot", json!({})).await["settings"].clone()
    }

    async fn choose(&self, synchord: bool) -> Value {
        let mut settings = self.settings().await;
        settings["claudeRequestsAsSynchord"] = json!(synchord);
        self.call("settings.update", json!({"settings": settings}))
            .await["settings"]
            .clone()
    }

    async fn launch(&self, root: &Path) {
        self.call(
            "session.create",
            json!({"workspacePath":root,"agent":"claude","transport":"native"}),
        )
        .await;
    }

    async fn stop(mut self) {
        let _ = self.client.call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

fn names(root: &Path) -> Vec<Value> {
    std::fs::read_to_string(root.join("names.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["name"].clone())
        .collect()
}

#[tokio::test]
async fn claude_code_names_its_requests_itself_until_synchord_is_chosen() {
    let root = tempfile::tempdir().unwrap();
    let service = start(root.path()).await;
    // Not chosen: reported as missing, so the desktop asks; the inherited
    // name is removed and Claude Code picks its own.
    assert!(
        service
            .settings()
            .await
            .get("claudeRequestsAsSynchord")
            .is_none()
    );
    service.launch(root.path()).await;
    assert_eq!(names(root.path()), [Value::Null]);

    assert_eq!(service.choose(true).await["claudeRequestsAsSynchord"], true);
    service.launch(root.path()).await;
    assert_eq!(names(root.path())[1], "synchord");
    service.stop().await;

    // Kept across a restart of the service.
    let service = start(root.path()).await;
    assert_eq!(service.settings().await["claudeRequestsAsSynchord"], true);
    service.launch(root.path()).await;
    assert_eq!(names(root.path())[2], "synchord");

    // Chosen off: Claude Code's own name again, and said as a choice made.
    assert_eq!(
        service.choose(false).await["claudeRequestsAsSynchord"],
        false
    );
    service.launch(root.path()).await;
    assert_eq!(names(root.path())[3], Value::Null);
    service.stop().await;
}
