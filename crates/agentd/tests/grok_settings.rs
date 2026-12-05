//! Grok Build's config page (`session.grokSettings.*`) against the local
//! stand-in. No credentials, model or live Grok are used.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::{process::Command, time::timeout};

struct Harness {
    root: tempfile::TempDir,
    child: tokio::process::Child,
    client: RpcClient,
    inbox: RpcInbox,
    workspace: std::path::PathBuf,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let fixture = root.path().join("grok-fixture");
        std::fs::write(&fixture, include_str!("fixtures/grok-controls.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_GROK_PATH", &fixture)
            .env("SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS", "20000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        Self {
            root,
            child,
            client,
            inbox,
            workspace,
        }
    }

    fn drain(&mut self) {
        while self.inbox.try_recv().is_some() {}
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(25), client.call(method, params))
        .await
        .expect("the call returns")
        .unwrap_or_else(|error| panic!("{method} failed: {error}"))
}

async fn try_rpc(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(25), client.call(method, params))
        .await
        .map_err(|_| format!("{method} client wait timed out"))?
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn grok_settings_round_trip_keeps_the_file_and_refuses_the_prompt() {
    let mut harness = Harness::new().await;
    let user = harness.root.path().join(".grok");
    std::fs::create_dir_all(&user).unwrap();
    let user_config = user.join("config.toml");
    std::fs::write(
        &user_config,
        "# kept\n[features]\nfeedback = false # stay\n[compat.claude]\nskills = true\n",
    )
    .unwrap();
    harness.drain();
    let created = rpc(
        &harness.client,
        "session.create",
        json!({"workspacePath": harness.workspace, "agent": "grok"}),
    )
    .await;
    let session = created["snapshot"]["sessionId"].clone();
    assert_eq!(
        created["snapshot"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|command| command["name"] == "settings")
            .unwrap()["action"]["type"],
        "manage_grok_settings"
    );

    harness.drain();
    let read = rpc(
        &harness.client,
        "session.grokSettings.read",
        json!({"sessionId": session}),
    )
    .await;
    assert_eq!(read["values"]["features.feedback"], json!(false));
    assert_eq!(read["values"]["compat.claude.skills"], json!(true));
    assert_eq!(read["values"]["workflows.runtime"], json!("deno"));
    assert_eq!(read["sources"][0]["applied"], json!(true));
    assert_eq!(read["sources"][1]["applied"], json!(false));
    assert!(read["note"].as_str().unwrap().contains("1.0.89"));

    harness.drain();
    let written = rpc(
        &harness.client,
        "session.grokSettings.set",
        json!({"sessionId": session, "key": "features.feedback", "scope": "user", "value": true}),
    )
    .await;
    assert_eq!(written["readBack"], json!(true));
    assert_eq!(written["effective"], json!(true));
    assert_eq!(written["previousEffective"], json!(false));
    assert_eq!(
        std::fs::read_to_string(&user_config).unwrap(),
        "# kept\n[features]\nfeedback = true # stay\n[compat.claude]\nskills = true\n"
    );

    harness.drain();
    let project = rpc(
        &harness.client,
        "session.grokSettings.set",
        json!({
            "sessionId": session,
            "key": "compat.claude.skills",
            "scope": "project",
            "value": false
        }),
    )
    .await;
    assert_eq!(project["readBack"], json!(false));
    // The user file still says true, and that is what applies.
    assert_eq!(project["effective"], json!(true));
    let project_file = harness.workspace.join(".grok").join("config.toml");
    assert_eq!(
        std::fs::read_to_string(&project_file).unwrap(),
        "[compat.claude]\nskills = false\n"
    );
    assert!(
        std::fs::read_to_string(&user_config)
            .unwrap()
            .contains("skills = true")
    );

    let refused = try_rpc(
        &harness.client,
        "session.grokSettings.set",
        json!({"sessionId": session, "key": "session.auto_compact_threshold_percent", "scope": "user", "value": 200}),
    )
    .await
    .unwrap_err();
    assert!(refused.contains("0 to 100"), "{refused}");

    let prompt = try_rpc(
        &harness.client,
        "turn.start",
        json!({"sessionId": session, "prompt": "/settings"}),
    )
    .await
    .unwrap_err();
    assert!(prompt.contains("session.grokSettings"), "{prompt}");
}
