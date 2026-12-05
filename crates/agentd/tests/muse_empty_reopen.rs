//! A Muse Code conversation that has taken no turn and is moved to
//! another folder still opens there: Muse holds an empty session only
//! under its first folder (measured on 1.4.24), so the reopen starts
//! fresh where the conversation now lives. Nothing was ever said in it,
//! so nothing is substituted. A stand-in models that refusal; no model.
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
async fn an_unused_muse_conversation_changed_before_its_first_message_reopens() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = root.path().join("muse");
    std::fs::write(&stand_in, include_str!("fixtures/muse-empty.py")).unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let first = root.path().join("first");
    let second = root.path().join("second");
    std::fs::create_dir(&first).unwrap();
    std::fs::create_dir(&second).unwrap();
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
        json!({"agent":"muse","workspacePath":first,"transport":"msp"}),
    )
    .await
    .unwrap();
    let session = created["snapshot"]["sessionId"].clone();
    // No message yet: the move itself must take, and so must the reopen.
    let moved = call(
        &rpc,
        "session.changeDirectory",
        json!({"sessionId":session,"path":second,"addProject":true}),
    )
    .await
    .expect("an unused conversation changes folder");
    assert_eq!(
        moved["workspacePath"],
        json!(second.to_string_lossy().into_owned())
    );
    call(&rpc, "session.close", json!({"sessionId":session}))
        .await
        .unwrap();
    let reopened = call(&rpc, "session.open", json!({"sessionId":session}))
        .await
        .expect("the moved, still unused conversation reopens");
    assert_eq!(
        reopened["snapshot"]["workspacePath"],
        json!(second.to_string_lossy().into_owned())
    );
    // And it takes its first message there.
    let started = call(
        &rpc,
        "turn.start",
        json!({"sessionId":session,"prompt":"First message."}),
    )
    .await
    .unwrap();
    let turn = started["turnId"].clone();
    timeout(Duration::from_secs(10), async {
        loop {
            let view = call(&rpc, "session.snapshot", json!({"sessionId":session}))
                .await
                .unwrap();
            if view["turns"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["turnId"] == turn && row["status"] != "running")
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the first turn completes after the reopen");
}
