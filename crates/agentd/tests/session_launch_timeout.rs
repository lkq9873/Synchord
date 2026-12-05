//! Account-free session/RPC deadline regression on Unix and native Windows.
#[path = "support/hanging_program.rs"]
mod hanging_program;

use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use synchord_protocol::{AgentKind, AgentPath, CreateSessionParams, RpcClient, connect_rpc};
use tokio::process::Command;
use tokio::time::timeout;

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(8), client.call(method, params))
        .await
        .map_err(|_| format!("{method} client wait timed out"))?
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn hanging_session_create_times_out_without_blocking_other_rpcs() {
    let state = tempfile::tempdir().unwrap();
    let hang = hanging_program::install(state.path(), "hang-acp");
    let workspace = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
    hanging_program::isolate(&mut command, state.path());
    let mut child = command
        .arg("--stdio")
        .env("SYNCHORD_STATE_DIR", state.path())
        .env("SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS", "800")
        // Grok Build is the remaining ACP Agent; its launch is the hanging
        // script. (This used a custom "My Agent" until those were removed.)
        .env("SYNCHORD_GROK_PATH", &hang)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (client, _inbox) = connect_rpc(stdout, stdin);

    rpc(&client, "agentd.initialize", json!({}))
        .await
        .expect("initialize");

    let create_client = client.clone();
    let workspace_path = AgentPath::new(workspace.path().to_string_lossy().into_owned()).unwrap();
    let create = tokio::spawn(async move {
        rpc(
            &create_client,
            "session.create",
            serde_json::to_value(CreateSessionParams {
                workspace_path: Some(workspace_path),
                agent: AgentKind::Grok,
                model: None,
                reasoning_effort: None,
                transport: None,
                permission_mode: None,
                team: None,
                web_search: None,
                plugin_dir: None,
                start_choices: None,
                tool_restrictions: None,
                append_system_prompt: None,
                codex_project_trust: None,
                project_id: None,
                section_id: None,
                projectless: false,
            })
            .unwrap(),
        )
        .await
    });

    tokio::time::sleep(Duration::from_millis(50)).await;
    let close_started = Instant::now();
    let closed = rpc(
        &client,
        "session.close",
        json!({"sessionId": "00000000-0000-0000-0000-000000000001"}),
    )
    .await
    .expect("session.close during hanging create");
    assert!(
        close_started.elapsed() < Duration::from_millis(500),
        "session.close waited {:?}; session_lifecycle must not be held for the native handshake",
        close_started.elapsed()
    );
    assert_eq!(closed["closed"], false);

    let created = create.await.expect("create task");
    let error = created.expect_err("hanging ACP must not create a session");
    assert!(
        error.contains("timed out") || error.contains("timeout"),
        "unexpected create failure: {error}"
    );

    let _ = timeout(
        Duration::from_secs(2),
        rpc(&client, "agentd.shutdown", json!({})),
    )
    .await;
    let _ = child.kill().await;
}
