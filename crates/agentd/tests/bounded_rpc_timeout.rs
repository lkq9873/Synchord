//! Account-free session/RPC deadline regression on Unix and native Windows.
#[path = "support/hanging_program.rs"]
mod hanging_program;

use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use synchord_protocol::{AgentPath, RpcClient, connect_rpc};
use tokio::process::Command;
use tokio::time::timeout;

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(8), client.call(method, params))
        .await
        .map_err(|_| format!("{method} client wait timed out"))?
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn hung_git_worktree_list_fails_at_the_overall_rpc_budget() {
    let state = tempfile::tempdir().unwrap();
    let hang = hanging_program::install(state.path(), "hang-git");
    let workspace = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
    hanging_program::isolate(&mut command, state.path());
    let mut child = command
        .arg("--stdio")
        .env("SYNCHORD_STATE_DIR", state.path())
        .env("SYNCHORD_GIT_PATH", &hang)
        .env("SYNCHORD_BOUNDED_RPC_TIMEOUT_MS", "400")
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

    let started = Instant::now();
    let error = rpc(
        &client,
        "git.worktree.list",
        json!({
            "workspacePath": AgentPath::new(workspace.path().to_string_lossy().into_owned())
                .unwrap()
                .as_str()
        }),
    )
    .await
    .expect_err("hung git must not list worktrees");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "git.worktree.list waited {:?}; overall budget must beat the 30s Git subprocess timeout",
        started.elapsed()
    );
    assert!(
        error.contains("timed out") || error.contains("timeout"),
        "unexpected list failure: {error}"
    );

    let _ = timeout(
        Duration::from_secs(2),
        rpc(&client, "agentd.shutdown", json!({})),
    )
    .await;
    let _ = child.kill().await;
}
