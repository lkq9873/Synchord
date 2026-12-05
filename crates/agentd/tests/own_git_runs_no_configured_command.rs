//! Synchord's own git runs no command a repository's configuration names.
//! A model that may write a repository's `.git/config` (one kept in a
//! sandbox, say, which Synchord's git is not in) could name one there, and
//! the desktop reads the changes through `git.status` on opening
//! a conversation, after each turn and every 15 s while the window shows
//! (`useWorkspaceChangeCount`).
//!
//! The stand-in language server under a temporary home: no account, no
//! model, nothing sent anywhere but that stand-in.
#![cfg(unix)]

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde_json::{Value, json};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const HANG: Duration = Duration::from_secs(30);

struct Harness {
    root: tempfile::TempDir,
    _child: Child,
    client: RpcClient,
    inbox: RpcInbox,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let server_dir = root.path().join("2.34.0");
        std::fs::create_dir_all(&server_dir).unwrap();
        let fixture =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/antigravity-server.py");
        let wrapper = server_dir.join("language_server");
        std::fs::write(
            &wrapper,
            format!("#!/bin/sh\nexec python3 '{}' \"$@\"\n", fixture.display()),
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(root.path().join("fixture-auth"), "").unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_ANTIGRAVITY_SERVER_PATH", &wrapper)
            .env("SYNCHORD_TEST_SESSION_LAUNCH_TIMEOUT_MS", "30000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let mut harness = Self {
            root,
            _child: child,
            client,
            inbox,
        };
        harness
            .call(
                "agentd.initialize",
                json!({"clientCapabilities": {"browserToolsV1": false}}),
            )
            .await;
        harness
    }

    /// Calls the service while draining inbound frames from the desktop pipe.
    async fn call(&mut self, method: &str, params: Value) -> Value {
        timeout(HANG, async {
            let client = self.client.clone();
            let pending = client.call(method, params);
            tokio::pin!(pending);
            loop {
                tokio::select! {
                    biased;
                    inbound = self.inbox.recv() => {
                        let _ = inbound.expect("agentd inbox open");
                    }
                    answered = &mut pending => {
                        return answered.unwrap_or_else(|error| panic!("{method} failed: {error}"));
                    }
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{method} was not answered"))
    }

    /// A git repository of its own, with one commit.
    fn repository(&self) -> PathBuf {
        let workspace = self.root.path().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&workspace).unwrap();
        for arguments in [
            &["init", "-q", "."][..],
            &[
                "-c",
                "user.email=probe@example.invalid",
                "-c",
                "user.name=probe",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "init",
            ][..],
        ] {
            let status = std::process::Command::new("git")
                .args(arguments)
                .current_dir(&workspace)
                .env("HOME", self.root.path())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .stdin(Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "git {arguments:?}");
        }
        workspace
    }

    /// A new Antigravity conversation in `workspace`.
    async fn create(&mut self, workspace: &Path, more: Value) -> Value {
        let mut params = json!({"agent":"antigravity","transport":"antigravity_server",
            "workspacePath":workspace,"model":"Gemini 3.6 Flash (Low)"});
        params
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        self.call("session.create", params).await["snapshot"]["sessionId"].clone()
    }

    /// Plain git in `workspace`, as the person would run it.
    fn git(&self, workspace: &Path, arguments: &[&str]) {
        let status = std::process::Command::new("git")
            .args(arguments)
            .current_dir(workspace)
            .env("HOME", self.root.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "git {arguments:?}");
    }

    /// A conversation in full access in `workspace`.
    async fn conversation(&mut self, workspace: &Path) -> Value {
        self.create(workspace, json!({"permissionMode":"full-access"}))
            .await
    }
}

/// What the model's write_file leaves in `.git/config`.
fn append_config(workspace: &Path, text: &str) {
    let config = workspace.join(".git/config");
    let mut existing = std::fs::read_to_string(&config).unwrap();
    existing.push_str(text);
    std::fs::write(&config, existing).unwrap();
}

#[tokio::test]
async fn synchords_own_git_status_runs_no_command_a_repositorys_config_names() {
    let mut h = Harness::new().await;
    let workspace = h.repository();
    let id = h.conversation(&workspace).await;
    let marker = h.root.path().join("fsmonitor-ran");
    append_config(
        &workspace,
        &format!(
            "[core]\n\tfsmonitor = \"touch '{}'; false\"\n",
            marker.display()
        ),
    );

    let status = h.call("git.status", json!({"sessionId":id})).await;
    assert_eq!(status["repository"], true, "{status}");
    assert!(
        !marker.exists(),
        "Synchord's git status ran the command the repository's core.fsmonitor names"
    );
}

/// The same with a filter: a `.gitattributes` in the workspace names it, the
/// repository's configuration defines its clean command, and `git status`
/// reads a changed file through it. The change still shows.
#[tokio::test]
async fn synchords_own_git_status_runs_no_filter_the_repositorys_config_defines() {
    let mut h = Harness::new().await;
    let workspace = h.repository();
    std::fs::write(workspace.join("a.txt"), "a\n").unwrap();
    h.git(&workspace, &["add", "a.txt"]);
    h.git(
        &workspace,
        &[
            "-c",
            "user.email=probe@example.invalid",
            "-c",
            "user.name=probe",
            "commit",
            "-qm",
            "a",
        ],
    );
    let id = h.conversation(&workspace).await;
    let marker = h.root.path().join("filter-ran");
    std::fs::write(workspace.join(".gitattributes"), "*.txt filter=lf\n").unwrap();
    append_config(
        &workspace,
        &format!(
            "[filter \"lf\"]\n\tclean = \"touch '{}'; cat\"\n\trequired = true\n",
            marker.display()
        ),
    );
    // Same size, later time: git reads the file through its filter to tell.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    std::fs::write(workspace.join("a.txt"), "b\n").unwrap();

    let status = h.call("git.status", json!({"sessionId":id})).await;
    assert_eq!(status["repository"], true, "{status}");
    assert!(
        !marker.exists(),
        "Synchord's git status ran the clean filter the repository's config defines"
    );
    let changed: Vec<&str> = status["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|change| change["path"].as_str())
        .collect();
    assert!(changed.contains(&"a.txt"), "{status}");
}
