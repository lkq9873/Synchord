//! Muse Code's read-only health (`session.museMaintenance.read`): the
//! configuration's state and the conversation's model profile from Muse's
//! own CLI. A stand-in answers as 1.4.24 does in an isolated home; no
//! model, nothing written.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{process::Command, time::timeout};

async fn call(rpc: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(30), rpc.call(method, params))
        .await
        .unwrap()
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn muse_health_reads_config_and_model_without_changing_anything() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = root.path().join("muse");
    std::fs::write(&stand_in, include_str!("fixtures/muse-health.py")).unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_MUSE_PATH", &stand_in)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, mut inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    let created = call(
        &rpc,
        "session.create",
        json!({"agent":"muse","workspacePath":root.path(),"transport":"msp"}),
    )
    .await
    .unwrap();
    let session = created["snapshot"]["sessionId"].clone();
    let page = call(
        &rpc,
        "session.museMaintenance.read",
        json!({"sessionId":session}),
    )
    .await
    .unwrap();
    assert_eq!(page["version"], "Muse Code 1.4.24 (1.4.24-R9131.1)");
    assert_eq!(page["config"]["generation"], "sha256:fixture");
    assert_eq!(page["config"]["sources"][0]["plane"], "defaults");
    assert_eq!(page["config"]["sources"][1]["state"], "absent");
    assert_eq!(page["modelProfile"]["model"], "fixture");
    assert!(
        page["modelProfile"]["text"]
            .as_str()
            .unwrap()
            .contains("default_reasoning_effort")
    );
    // Nothing to validate, and no doctor to invent: the note says both.
    assert!(page["note"].as_str().unwrap().contains("config validate"));
    assert!(page["note"].as_str().unwrap().contains("no doctor section"));
    assert!(page["note"].as_str().unwrap().contains("nothing to check"));

    let missing = call(
        &rpc,
        "session.museMaintenance.read",
        json!({"sessionId":"00000000-0000-4000-8000-000000000099"}),
    )
    .await
    .unwrap_err();
    assert!(missing.contains("open it first"), "{missing}");
}
