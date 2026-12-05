//! Saved history deletion with no vendor installation, login or running server.
//! Uses the production RPC and persistent index on Linux and native Windows.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbox, UserSettings, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

fn start(root: &Path, unready_server: bool) -> (Child, RpcClient, RpcInbox) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
    command.env_clear();
    if let Some(system_root) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", system_root);
    }
    if unready_server {
        command
            .env(
                "SYNCHORD_ANTIGRAVITY_SERVER_PATH",
                env!("CARGO_BIN_EXE_agentd-native-fixture"),
            )
            .env("SYNCHORD_FIXTURE_MODE", "hang");
    }
    let mut child = command
        .arg("--stdio")
        .env("HOME", root)
        .env("USERPROFILE", root)
        .env("SYNCHORD_STATE_DIR", root.join("state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    (child, rpc, inbox)
}

async fn call(rpc: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(15), rpc.call(method, params))
        .await
        .unwrap_or_else(|_| panic!("{method} timed out"))
        .unwrap()
}

async fn check(agent: &str, transport: &str) {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    std::fs::create_dir_all(state.join("events")).unwrap();
    let workspace = uuid::Uuid::new_v4().to_string();
    let saved = |id: &str| {
        json!({"sessionId":id,"workspaceRoot":workspace,
        "workspacePath":root.path(),"agent":agent,"transport":transport,"agentVersion":"fixture",
        "nativeSessionId":uuid::Uuid::new_v4().to_string(),"title":"saved",
        "createdAtUnixMs":1,"updatedAtUnixMs":1})
    };
    std::fs::write(state.join("state.json"), serde_json::to_vec(&json!({
        "schemaVersion":1,"settings":UserSettings::default(),
        "projects":[{"workspaceRoot":workspace,"workspacePath":root.path(),"lastOpenedAtUnixMs":1}],
        "sessions":[saved("delete-me"),saved("keep-me")]
    })).unwrap()).unwrap();
    let journal = state
        .join("events")
        .join(format!("{}.jsonl", URL_SAFE_NO_PAD.encode("delete-me")));
    std::fs::write(
        &journal,
        "{\"schemaVersion\":1,\"sessionId\":\"delete-me\",\"compactedThrough\":0}\n",
    )
    .unwrap();
    // No auth files, executable or server. A native file, if there is one,
    // belongs to the vendor and is not a prerequisite for the saved record.
    let native = root.path().join("native-history-sentinel");
    std::fs::write(&native, "native history must survive unavailable cleanup").unwrap();
    let (mut child, rpc, _inbox) = start(root.path(), false);
    call(&rpc, "agentd.initialize", json!({})).await;
    let result = call(&rpc, "session.delete", json!({"sessionId":"delete-me"})).await;
    assert_eq!(result["deleted"], true, "{agent}: {result}");
    assert!(!journal.exists());
    assert!(!result["retained"].as_array().unwrap().is_empty());
    if transport == "antigravity_server" {
        assert!(
            result["warnings"][0]
                .as_str()
                .unwrap()
                .contains("not installed")
        );
    } else {
        assert!(result["warnings"].as_array().unwrap().is_empty());
    }
    assert_eq!(
        std::fs::read_to_string(&native).unwrap(),
        "native history must survive unavailable cleanup"
    );
    assert_eq!(
        call(&rpc, "session.list", json!({})).await["sessions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        call(&rpc, "session.delete", json!({"sessionId":"delete-me"})).await["deleted"],
        false
    );
    // The native record is already gone, and the service is restarted with
    // the same saved index. Neither condition can prevent the next deletion.
    std::fs::remove_file(native).unwrap();
    call(&rpc, "agentd.shutdown", json!({})).await;
    assert!(
        timeout(Duration::from_secs(10), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    let (mut child, rpc, _inbox) = start(root.path(), false);
    call(&rpc, "agentd.initialize", json!({})).await;
    let list = call(&rpc, "session.list", json!({})).await;
    assert_eq!(list["sessions"][0]["sessionId"], "keep-me");
    assert_eq!(list["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(
        call(&rpc, "session.delete", json!({"sessionId":"keep-me"})).await["deleted"],
        true
    );
    assert!(
        call(&rpc, "session.list", json!({})).await["sessions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    call(&rpc, "agentd.shutdown", json!({})).await;
    assert!(
        timeout(Duration::from_secs(10), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
}

#[tokio::test]
async fn codex_saved_history_deletes_without_vendor_or_native_record() {
    check("codex", "native").await;
}
#[tokio::test]
async fn claude_saved_history_deletes_without_vendor_or_native_record() {
    check("claude", "native").await;
}
#[tokio::test]
async fn grok_saved_history_deletes_without_vendor_or_native_record() {
    check("grok", "acp").await;
}
#[tokio::test]
async fn muse_saved_history_deletes_without_vendor_or_native_record() {
    check("muse", "msp").await;
}
#[tokio::test]
async fn antigravity_saved_history_deletes_without_server_login_or_native_record() {
    check("antigravity", "antigravity_server").await;
}

#[tokio::test]
async fn an_installed_but_unresponsive_server_cannot_outwait_the_desktop_deletion() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let workspace = uuid::Uuid::new_v4().to_string();
    std::fs::write(state.join("state.json"),serde_json::to_vec(&json!({
        "schemaVersion":1,"settings":UserSettings::default(),
        "projects":[{"workspaceRoot":workspace,"workspacePath":root.path(),"lastOpenedAtUnixMs":1}],
        "sessions":[{"sessionId":"unready-server","workspaceRoot":workspace,"workspacePath":root.path(),
        "agent":"antigravity","transport":"antigravity_server","agentVersion":"fixture",
        "nativeSessionId":uuid::Uuid::new_v4().to_string(),"title":"saved","createdAtUnixMs":1,"updatedAtUnixMs":1}]
    })).unwrap()).unwrap();
    let (mut child, rpc, _inbox) = start(root.path(), true);
    call(&rpc, "agentd.initialize", json!({})).await;
    // The real desktop's budget is 15 seconds. This owned native component
    // starts, but never publishes a port; its own startup budget is 30 seconds.
    let response = timeout(
        Duration::from_secs(12),
        rpc.call("session.delete", json!({"sessionId":"unready-server"})),
    )
    .await
    .expect("native cleanup outwaited the desktop")
    .unwrap();
    assert_eq!(response["deleted"], true);
    assert!(
        response["warnings"][0]
            .as_str()
            .unwrap()
            .contains("timed out")
    );
    assert!(!response["retained"].as_array().unwrap().is_empty());
    assert!(
        call(&rpc, "session.list", json!({})).await["sessions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    call(&rpc, "agentd.shutdown", json!({})).await;
    assert!(
        timeout(Duration::from_secs(10), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
}
