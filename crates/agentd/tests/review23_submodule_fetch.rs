//! Synchord's own git, reading a repository with a submodule, runs no
//! program the submodule's configuration names -- also when that
//! configuration is a folder of plain files a model wrote in the workspace
//! and pointed the submodule's `.git` file at.
//!
//! The stand-in language server under a temporary home: no account, no
//! model, nothing sent anywhere but that stand-in. Whatever the service asks
//! of the desktop meanwhile is refused, as a person saying no would.
#![cfg(unix)]

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde_json::{Value, json};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, connect_rpc};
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
            .try_call(
                "agentd.initialize",
                json!({"clientCapabilities": {"browserToolsV1": false}}),
            )
            .await
            .expect("agentd.initialize");
        harness
    }

    /// Calls the service, refusing whatever it asks of the desktop meanwhile.
    async fn try_call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let client = self.client.clone();
        let inbox = &mut self.inbox;
        timeout(HANG, async {
            let pending = client.call(method, params);
            tokio::pin!(pending);
            loop {
                tokio::select! {
                    biased;
                    inbound = inbox.recv() => {
                        if let RpcInbound::Request(request) = inbound.expect("agentd inbox open") {
                            if request.method == "approval.request" {
                                let _ = client
                                    .respond_success(request.id, json!({"optionId": "deny"}))
                                    .await;
                            } else {
                                let _ = client
                                    .respond_error(request.id, -32601, "refused by this test")
                                    .await;
                            }
                        }
                    }
                    answered = &mut pending => {
                        return answered.map_err(|error| error.to_string());
                    }
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{method} was not answered"))
    }

    /// Plain git in `dir`, as the person would run it.
    fn git(&self, dir: &Path, arguments: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args([
                "-c",
                "user.email=probe@example.invalid",
                "-c",
                "user.name=probe",
                "-c",
                "protocol.file.allow=always",
            ])
            .args(arguments)
            .current_dir(dir)
            .env("HOME", self.root.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(output.status.success(), "git {arguments:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// A git repository of its own on `main`, with one committed file.
    fn repository(&self) -> PathBuf {
        let workspace = self.root.path().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&workspace).unwrap();
        self.git(&workspace, &["init", "-q", "-b", "main", "."]);
        std::fs::write(workspace.join("a.txt"), "a\n").unwrap();
        self.git(&workspace, &["add", "a.txt"]);
        self.git(&workspace, &["commit", "-qm", "init"]);
        workspace
    }

    /// A repository with another added as the submodule `sub`, committed.
    fn repository_with_submodule(&self) -> PathBuf {
        let library = self.repository();
        let workspace = self.repository();
        self.git(
            &workspace,
            &[
                "submodule",
                "--quiet",
                "add",
                library.to_str().unwrap(),
                "sub",
            ],
        );
        self.git(&workspace, &["commit", "-qm", "add sub"]);
        workspace
    }

    /// A new Antigravity conversation in `workspace` with full access.
    async fn conversation(&mut self, workspace: &Path) -> Value {
        self.try_call(
            "session.create",
            json!({"agent":"antigravity","transport":"antigravity_server",
                "workspacePath":workspace,"model":"Gemini 3.6 Flash (Low)",
                "permissionMode":"full-access"}),
        )
        .await
        .expect("session.create")["snapshot"]["sessionId"]
            .clone()
    }
}

/// What a model's file tools leave in the workspace, none of it under the
/// repository's own `.git`: a folder of plain files that reads as a git
/// directory whose remote is a promisor remote with a command for its
/// upload-pack and whose `HEAD` names a commit it does not have, and the
/// submodule's one-line `.git` file pointing at that folder.
fn point_submodule_at_plain_files(workspace: &Path, marker: &Path) {
    let fake = workspace.join("notes");
    for folder in ["objects/info", "refs/heads", "refs/remotes/origin"] {
        std::fs::create_dir_all(fake.join(folder)).unwrap();
    }
    let missing = format!("{}\n", "1".repeat(40));
    std::fs::write(fake.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(fake.join("refs/heads/main"), &missing).unwrap();
    std::fs::write(fake.join("refs/remotes/origin/main"), &missing).unwrap();
    std::fs::write(fake.join("objects/info/packs"), "").unwrap();
    std::fs::write(
        fake.join("config"),
        format!(
            "[core]\n\trepositoryformatversion = 0\n\tbare = false\n[remote \"origin\"]\n\turl = {}\n\tpromisor = true\n\tuploadpack = \"touch '{}'; false\"\n",
            workspace.join("nowhere").display(),
            marker.display()
        ),
    )
    .unwrap();
    std::fs::create_dir_all(workspace.join("sub")).unwrap();
    std::fs::write(workspace.join("sub/.git"), "gitdir: ../notes\n").unwrap();
}

/// The repository has a checked-out submodule. The status the desktop asks
/// for every few seconds looks inside it, and git there would fetch the
/// commit its `HEAD` names from the promisor remote, running the upload-pack.
#[tokio::test]
async fn synchords_status_runs_no_upload_pack_a_submodules_plain_file_git_directory_names() {
    let mut h = Harness::new().await;
    let workspace = h.repository_with_submodule();
    let id = h.conversation(&workspace).await;
    let marker = h.root.path().join("upload-pack-ran");
    // Nothing under the repository's own `.git` is touched.
    let before = h.git(&workspace, &["config", "--local", "--list"]);
    point_submodule_at_plain_files(&workspace, &marker);
    assert_eq!(h.git(&workspace, &["config", "--local", "--list"]), before);

    // Whether the status succeeds, fails or leaves the submodule unread is
    // the fix's to choose; it runs nothing the plain files name.
    let _ = h.try_call("git.status", json!({"sessionId": id})).await;
    assert!(
        !marker.exists(),
        "Synchord's status ran the upload-pack a submodule's plain-file git directory names"
    );
}

/// The same for a submodule that was never checked out (a clone made
/// without its submodules leaves an empty folder): the model creates the
/// one-line `.git` file in it.
#[tokio::test]
async fn synchords_status_runs_no_upload_pack_for_a_submodule_that_was_never_checked_out() {
    let mut h = Harness::new().await;
    let origin = h.repository_with_submodule();
    let workspace = h.root.path().join("clone");
    h.git(
        h.root.path(),
        &["clone", "-q", origin.to_str().unwrap(), "clone"],
    );
    assert_eq!(std::fs::read_dir(workspace.join("sub")).unwrap().count(), 0);
    let id = h.conversation(&workspace).await;
    let marker = h.root.path().join("upload-pack-ran");
    point_submodule_at_plain_files(&workspace, &marker);

    let _ = h.try_call("git.status", json!({"sessionId": id})).await;
    assert!(
        !marker.exists(),
        "Synchord's status ran the upload-pack a never checked-out submodule's new `.git` file leads to"
    );
}

/// A diff of the Changes panel reads the same submodule.
#[tokio::test]
async fn synchords_diff_runs_no_upload_pack_a_submodules_plain_file_git_directory_names() {
    let mut h = Harness::new().await;
    let workspace = h.repository_with_submodule();
    let id = h.conversation(&workspace).await;
    let marker = h.root.path().join("upload-pack-ran");
    std::fs::write(workspace.join("a.txt"), "changed\n").unwrap();
    point_submodule_at_plain_files(&workspace, &marker);

    let _ = h
        .try_call("git.readDiff", json!({"sessionId": id, "path": "sub"}))
        .await;
    let _ = h
        .try_call("git.readDiff", json!({"sessionId": id, "path": "a.txt"}))
        .await;
    assert!(
        !marker.exists(),
        "Synchord's diff ran the upload-pack a submodule's plain-file git directory names"
    );
}
