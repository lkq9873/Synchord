//! A Git trust refusal must be distinguishable from a folder without Git.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command as StdCommand, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use synchord_protocol::{RpcClient, RpcTransportError, connect_rpc};
use tokio::process::{Child, Command};
use tokio::time::timeout;

const DIAGNOSTIC: &str = "fatal: detected dubious ownership in repository at '//wsl.localhost/Ubuntu/probe'\nTo add an exception for this directory, call:\n\n\tgit config --global --add safe.directory '%(prefix)///wsl.localhost/Ubuntu/probe'";

fn executable(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

async fn call(client: &RpcClient, method: &str, params: Value) -> Result<Value, RpcTransportError> {
    timeout(Duration::from_secs(20), client.call(method, params))
        .await
        .unwrap_or_else(|_| panic!("{method} timed out"))
}

async fn start(root: &Path, git_script: &str) -> (Child, RpcClient, synchord_protocol::RpcInbox) {
    let codex = root.join("codex");
    executable(&codex, include_str!("fixtures/run-codex.py"));
    let git = root.join("git");
    executable(&git, git_script);
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .current_dir(root)
        .env_clear()
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("SYNCHORD_STATE_DIR", root.join("state"))
        .env("SYNCHORD_CODEX_PATH", codex)
        .env("SYNCHORD_GIT_PATH", git)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (client, inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    call(&client, "agentd.initialize", json!({})).await.unwrap();
    (child, client, inbox)
}

async fn stop(mut child: Child, client: &RpcClient) {
    call(client, "agentd.shutdown", json!({})).await.unwrap();
    assert!(
        timeout(Duration::from_secs(10), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
}

#[tokio::test]
async fn changes_and_worktrees_report_git_ownership_refusal() {
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let (child, client, _inbox) = start(
        root.path(),
        &format!("#!/bin/sh\ncat >&2 <<'END'\n{DIAGNOSTIC}\nEND\nexit 128\n"),
    )
    .await;
    let session = call(
        &client,
        "session.create",
        json!({"agent":"codex", "transport":"native", "workspacePath":workspace}),
    )
    .await
    .unwrap();
    let session_id = &session["snapshot"]["sessionId"];
    for (method, code, params) in [
        ("git.status", -32011, json!({"sessionId":session_id})),
        (
            "git.worktree.list",
            -32020,
            json!({"workspacePath":workspace}),
        ),
        (
            "git.worktree.create",
            -32020,
            json!({"workspacePath":workspace,"expectedRepositoryRevision":"stale","branch":"probe"}),
        ),
    ] {
        let result = call(&client, method, params).await;
        let Err(RpcTransportError::Remote {
            code: actual,
            message,
            data,
        }) = result
        else {
            panic!("{method} did not return a Git refusal: {result:?}");
        };
        assert_eq!(actual, code, "{method}");
        assert_eq!(message, DIAGNOSTIC, "{method}");
        assert_eq!(data, Some(json!({"kind":"dubious_ownership"})), "{method}");
    }
    stop(child, &client).await;
}

#[tokio::test]
async fn a_created_linked_checkout_keeps_its_own_git_refusal_on_refresh() {
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    for args in [
        &["init", "-b", "main"][..],
        &[
            "-c",
            "user.name=Probe",
            "-c",
            "user.email=probe@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "base",
        ][..],
    ] {
        let output = StdCommand::new("git")
            .args(args)
            .current_dir(&workspace)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    let git = format!(
        "#!/bin/sh\ncase \"$PWD\" in\n  \"$SYNCHORD_STATE_DIR\"/worktrees/*)\ncat >&2 <<'END'\n{DIAGNOSTIC}\nEND\nexit 128;;\nesac\nexec git \"$@\"\n"
    );
    let (child, client, _inbox) = start(root.path(), &git).await;
    let params = json!({"workspacePath":workspace});
    let before = call(&client, "git.worktree.list", params.clone())
        .await
        .unwrap();
    let created = call(
        &client,
        "git.worktree.create",
        json!({"workspacePath":workspace,"expectedRepositoryRevision":before["repositoryRevision"],"branch":"probe"}),
    )
    .await
    .unwrap();
    let after = call(&client, "git.worktree.list", params).await.unwrap();
    for row in [&created["worktree"], &after["worktrees"][0]] {
        assert!(Path::new(row["workspacePath"].as_str().unwrap()).is_dir());
        assert_eq!(
            row["statusError"],
            json!({"message":DIAGNOSTIC,"data":{"kind":"dubious_ownership"}})
        );
    }
    stop(child, &client).await;
}
