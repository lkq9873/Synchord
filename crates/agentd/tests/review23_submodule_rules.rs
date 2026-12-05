//! A submodule's `.git` file is where every git finds that repository and
//! its configuration: pointed at a folder of plain files a model wrote, it
//! names a program git would run. Where Antigravity's modes ask before a
//! write into `.git`, they ask before one to it too (Synchord's own git: `review23_submodule_fetch.rs`).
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

    /// One finished turn; the request that carried it to the server.
    async fn turn(&mut self, id: &Value, prompt: &str) -> Value {
        let turn = self
            .try_call("turn.start", json!({"sessionId": id, "prompt": prompt}))
            .await
            .expect("turn.start")["turnId"]
            .clone();
        let deadline = tokio::time::Instant::now() + HANG;
        loop {
            let events = self
                .try_call("session.events", json!({"sessionId": id, "afterSeq": 0}))
                .await
                .expect("session.events")["events"]
                .as_array()
                .unwrap()
                .clone();
            if events
                .iter()
                .any(|e| e["turnId"] == turn && e["event"]["type"] == "turn_completed")
            {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the turn did not finish"
            );
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        std::fs::read_to_string(self.root.path().join("fixture-requests"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|request| request["method"] == "SendUserCascadeMessage")
            .map(|request| request["body"].clone())
            .next_back()
            .expect("the turn's request")
    }
}

const GRANTS: &str = "/cascadeConfig/plannerConfig/toolConfig/permissionConfig/effectiveGrants";

/// Whether one of these `write_file(...)` rules covers `target`, as the
/// server reads them: `*` every path, an absolute folder or file itself and
/// what is under it, a relative one that folder under the workspace.
fn covers(rules: Option<&Value>, workspace: &Path, target: &Path) -> bool {
    rules
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|rule| rule.strip_prefix("write_file(")?.strip_suffix(')'))
        .any(|folder| {
            folder == "*" || {
                let folder = Path::new(folder);
                if folder.is_absolute() {
                    target.starts_with(folder)
                } else {
                    target.starts_with(workspace.join(folder))
                }
            }
        })
}

impl Harness {
    async fn create(&mut self, workspace: &Path, more: Value) -> Value {
        let mut params = json!({"agent":"antigravity","transport":"antigravity_server",
            "workspacePath":workspace,"model":"Gemini 3.6 Flash (Low)"});
        params
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        self.try_call("session.create", params)
            .await
            .expect("session.create")["snapshot"]["sessionId"]
            .clone()
    }

    fn uninitialized_clone(&self, origin: &Path) -> PathBuf {
        let clone = self.root.path().join(uuid::Uuid::new_v4().to_string());
        self.git(
            self.root.path(),
            &[
                "clone",
                "-q",
                origin.to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        clone
    }
}

/// Checked out or not, in the workspace or in an added folder; ordinary
/// files are not asked about, and full access asks nothing.
#[tokio::test]
async fn a_submodules_git_file_is_asked_about_where_git_writes_are() {
    let mut h = Harness::new().await;
    let origin = h.repository_with_submodule();
    let workspace = h.uninitialized_clone(&origin);
    let extra = h.repository_with_submodule();
    assert!(!workspace.join("sub").join(".git").exists());

    for mode in ["accept-edits", "always-approve", "auto", "full-access"] {
        let id = h.create(&workspace, json!({"permissionMode": mode})).await;
        h.try_call(
            "session.directories.change",
            json!({"sessionId": id, "directory": extra.to_str().unwrap(), "remove": false}),
        )
        .await
        .expect("add extra dir");
        let sent = h.turn(&id, "hello").await;
        let ask = sent.pointer(&format!("{GRANTS}/ask"));
        for pointer in [workspace.join("sub/.git"), extra.join("sub/.git")] {
            assert_eq!(
                covers(ask, &workspace, &pointer),
                mode != "full-access",
                "{mode}, {}: {ask:?}",
                pointer.display()
            );
        }
        for plain in [
            workspace.join("src/main.rs"),
            workspace.join(".gitignore"),
            workspace.join(".github/workflows/ci.yml"),
            extra.join("notes.md"),
        ] {
            assert!(
                !covers(ask, &workspace, &plain),
                "{mode} asks about {}: {ask:?}",
                plain.display()
            );
        }
    }
}
