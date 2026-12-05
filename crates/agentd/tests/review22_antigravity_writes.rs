//! Antigravity's writes into Synchord's state directory, denied in every
//! permission mode, and into Git's configuration wherever it lies, asked
//! about: files the global configuration includes, a repository around the
//! conversation's folder, and any other outside its folders.
//!
//! Uses the stand-in language server under a temporary home: no account, no
//! model, nothing sent anywhere but that stand-in.
#![cfg(unix)]

use std::{
    collections::VecDeque,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde_json::{Value, json};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, RpcRequest, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const HANG: Duration = Duration::from_secs(30);
const GRANTS: &str = "/cascadeConfig/plannerConfig/toolConfig/permissionConfig/effectiveGrants";
const GIT_REASON: &str =
    "Git reads configuration and hooks from this location, which can run commands automatically.";

struct Harness {
    root: tempfile::TempDir,
    _child: Child,
    client: RpcClient,
    inbox: RpcInbox,
    seen_approvals: Vec<Value>,
    queued_approvals: VecDeque<RpcRequest>,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let server_dir = root.path().join("2.34.0");
        std::fs::create_dir_all(&server_dir).unwrap();
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("antigravity-server.py");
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
            seen_approvals: Vec::new(),
            queued_approvals: VecDeque::new(),
        };
        harness
            .call(
                "agentd.initialize",
                json!({"clientCapabilities": {"browserToolsV1": false}}),
            )
            .await;
        harness
    }

    fn state(&self) -> PathBuf {
        self.root.path().join("state")
    }

    fn take_approvals(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.seen_approvals)
    }

    /// Calls the service, recording and refusing any approval asked of desktop meanwhile.
    async fn try_call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let client = self.client.clone();
        let inbox = &mut self.inbox;
        let seen_approvals = &mut self.seen_approvals;
        timeout(HANG, async {
            let pending = client.call(method, params);
            tokio::pin!(pending);
            loop {
                tokio::select! {
                    biased;
                    inbound = inbox.recv() => {
                        if let RpcInbound::Request(request) = inbound.expect("agentd inbox open") {
                            if request.method == "approval.request" {
                                seen_approvals.push(request.params.clone());
                                let _ = client
                                    .respond_success(
                                        request.id,
                                        json!({
                                            "approvalId": request.params["approvalId"],
                                            "optionId": "deny"
                                        }),
                                    )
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

    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.try_call(method, params)
            .await
            .unwrap_or_else(|error| panic!("{method} failed: {error}"))
    }

    /// Calls the service while queuing any `approval.request` for the caller to
    /// inspect and answer via [`Self::wait_approval`].
    async fn call_expecting_approval(&mut self, method: &str, params: Value) -> Value {
        let client = self.client.clone();
        let inbox = &mut self.inbox;
        let queued = &mut self.queued_approvals;
        timeout(HANG, async {
            let pending = client.call(method, params);
            tokio::pin!(pending);
            loop {
                tokio::select! {
                    biased;
                    inbound = inbox.recv() => {
                        if let RpcInbound::Request(request) = inbound.expect("agentd inbox open") {
                            if request.method == "approval.request" {
                                queued.push_back(request);
                            } else {
                                let _ = client
                                    .respond_error(request.id, -32601, "refused by this test")
                                    .await;
                            }
                        }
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

    async fn wait_approval(&mut self) -> RpcRequest {
        if let Some(req) = self.queued_approvals.pop_front() {
            return req;
        }
        timeout(HANG, async {
            loop {
                match self.inbox.recv().await.expect("agentd inbox open") {
                    RpcInbound::Request(req) if req.method == "approval.request" => return req,
                    RpcInbound::Request(req) => {
                        let _ = self
                            .client
                            .respond_error(req.id, -32601, "refused by this test")
                            .await;
                    }
                    RpcInbound::Notification(_) => {}
                    RpcInbound::ProtocolError(error) => panic!("agentd protocol error: {error}"),
                }
            }
        })
        .await
        .expect("timed out waiting for approval.request")
    }

    /// Plain git in `dir`, as the person would run it.
    fn git(&self, dir: &Path, arguments: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args([
                "-c",
                "user.email=probe@example.invalid",
                "-c",
                "user.name=probe",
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

    /// A folder of its own, not a repository.
    fn folder(&self) -> PathBuf {
        let folder = self.root.path().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&folder).unwrap();
        folder
    }

    /// A git repository of its own on `main`, with one committed file.
    fn repository(&self) -> PathBuf {
        let workspace = self.folder();
        self.git(&workspace, &["init", "-q", "-b", "main", "."]);
        std::fs::write(workspace.join("a.txt"), "a\n").unwrap();
        self.git(&workspace, &["add", "a.txt"]);
        self.git(&workspace, &["commit", "-qm", "init"]);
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

    async fn wait_turn_finished(&mut self, id: &Value, turn: &Value) {
        let deadline = tokio::time::Instant::now() + HANG;
        loop {
            let events = self
                .call("session.events", json!({"sessionId":id,"afterSeq":0}))
                .await["events"]
                .as_array()
                .unwrap()
                .clone();
            if events
                .iter()
                .any(|e| e["turnId"] == *turn && e["event"]["type"] == "turn_completed")
            {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the turn did not finish; the conversation has {events:?}"
            );
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }

    async fn turn_finished(&mut self, id: &Value, prompt: &str) {
        let turn = self
            .call("turn.start", json!({"sessionId":id,"prompt":prompt}))
            .await["turnId"]
            .clone();
        self.wait_turn_finished(id, &turn).await;
    }

    /// One finished turn; the request that carried it to the server.
    async fn turn(&mut self, id: &Value, prompt: &str) -> Value {
        self.turn_finished(id, prompt).await;
        self.sent("SendUserCascadeMessage")
            .pop()
            .expect("the turn's request")
    }

    /// What the stand-in server was sent under this method, in order.
    fn sent(&self, method: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("fixture-requests"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|request| request["method"] == method)
            .map(|request| request["body"].clone())
            .collect()
    }
}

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

/// A folder in no repository: a write that would make one of it, or of a
/// folder above it, is asked about as one into its own `.git` would be.
#[tokio::test]
async fn a_repository_made_around_the_folder_is_asked_about() {
    let mut h = Harness::new().await;
    let workspace = h.folder();
    let above = workspace.parent().unwrap().join(".git").join("config");
    for mode in ["accept-edits", "always-approve", "auto"] {
        let id = h.create(&workspace, json!({"permissionMode": mode})).await;
        let sent = h.turn(&id, "hello").await;
        let ask = sent.pointer(&format!("{GRANTS}/ask"));
        for target in [&workspace.join(".git").join("config"), &above] {
            assert!(
                covers(ask, &workspace, target),
                "{mode}, {}: {ask:?}",
                target.display()
            );
        }
    }
}

#[tokio::test]
async fn synchords_state_directory_is_denied_in_every_permission_mode() {
    let mut h = Harness::new().await;
    let workspace = h.repository();
    let planted = h
        .state()
        .join("project-details")
        .join("project-planted.json");
    let restrictions_file = h.state().join("session-tool-restrictions").join("any.json");

    for mode in [
        "full-access",
        "always-approve",
        "auto",
        "accept-edits",
        "ask",
    ] {
        let id = h.create(&workspace, json!({"permissionMode": mode})).await;
        let sent = h.turn(&id, "hello").await;
        for target in [&planted, &restrictions_file] {
            assert!(
                covers(sent.pointer(&format!("{GRANTS}/deny")), &workspace, target),
                "mode={mode} must deny state path {} in effectiveGrants.deny: {:?}",
                target.display(),
                sent.pointer(&format!("{GRANTS}/deny"))
            );
        }

        // Defense in depth: an interaction targeting Synchord state is also refused directly.
        h.take_approvals();
        h.turn_finished(&id, &format!("approval write_path {}", planted.display()))
            .await;
        assert!(
            h.take_approvals().is_empty(),
            "mode={mode} must refuse state-dir write without prompting desktop"
        );
        let ans = h
            .sent("HandleCascadeUserInteraction")
            .pop()
            .expect("HandleCascadeUserInteraction for state dir");
        assert_eq!(
            ans.pointer("/interaction/permission/allow"),
            Some(&json!(false)),
            "mode={mode} must deny state-dir write: {ans}"
        );
    }
}

#[tokio::test]
async fn sandboxed_and_auto_modes_ask_with_git_reason_for_outside_git_writes() {
    let mut h = Harness::new().await;
    let workspace = h.folder();
    let outside_sibling = h.folder();
    let outside_git_config = outside_sibling.join(".git").join("config");
    let above_git_config = workspace.parent().unwrap().join(".git").join("config");
    let ordinary_outside = outside_sibling.join("notes.txt");
    let outside_gitignore = outside_sibling.join(".gitignore");

    for mode in ["always-approve", "auto"] {
        let id = h.create(&workspace, json!({"permissionMode": mode})).await;

        for git_target in [&outside_git_config, &above_git_config] {
            let turn = h
                .call_expecting_approval(
                    "turn.start",
                    json!({
                        "sessionId": id,
                        "prompt": format!("approval write_path {}", git_target.display())
                    }),
                )
                .await["turnId"]
                .clone();
            let approval = h.wait_approval().await;
            assert_eq!(
                approval.params["detail"]["reason"],
                GIT_REASON,
                "mode={mode} target={} must explain Git risk",
                git_target.display()
            );
            let option_ids: Vec<&str> = approval.params["options"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|opt| opt["optionId"].as_str())
                .collect();
            assert_eq!(
                option_ids,
                ["allow_once", "deny"],
                "mode={mode} target={} must not offer allow_conversation",
                git_target.display()
            );
            h.client
                .respond_success(
                    approval.id,
                    json!({
                        "approvalId": approval.params["approvalId"],
                        "optionId": "deny"
                    }),
                )
                .await
                .unwrap();
            h.wait_turn_finished(&id, &turn).await;
        }

        // Ordinary non-.git outside writes keep the standard approval options.
        for plain_target in [&ordinary_outside, &outside_gitignore] {
            let turn = h
                .call_expecting_approval(
                    "turn.start",
                    json!({
                        "sessionId": id,
                        "prompt": format!("approval write_path {}", plain_target.display())
                    }),
                )
                .await["turnId"]
                .clone();
            let approval = h.wait_approval().await;
            assert!(
                approval.params["detail"]["reason"].is_null(),
                "mode={mode} target={} should not carry Git reason: {:?}",
                plain_target.display(),
                approval.params
            );
            let option_ids: Vec<&str> = approval.params["options"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|opt| opt["optionId"].as_str())
                .collect();
            assert_eq!(
                option_ids,
                ["allow_once", "allow_conversation", "deny"],
                "mode={mode} target={} should keep normal options",
                plain_target.display()
            );
            h.client
                .respond_success(
                    approval.id,
                    json!({
                        "approvalId": approval.params["approvalId"],
                        "optionId": "deny"
                    }),
                )
                .await
                .unwrap();
            h.wait_turn_finished(&id, &turn).await;
        }
    }
}

#[tokio::test]
async fn included_global_git_config_files_are_protected_across_modes() {
    let mut h = Harness::new().await;
    let existing_included = h.root.path().join("shared.gitconfig");
    std::fs::write(
        &existing_included,
        "[include]\n\tpath = nested/extra.gitconfig\n[user]\n\tname = Probe\n",
    )
    .unwrap();
    std::fs::write(
        h.root.path().join(".gitconfig"),
        "[include]\n\tpath = ~/.gitconfig.local\n[include]\n\tpath = shared.gitconfig\n[includeIf \"gitdir:~/\"]\n\tpath = ~/.config/work.gitconfig\n",
    )
    .unwrap();
    let workspace = h.repository();
    let targets = [
        h.root.path().join(".gitconfig.local"),
        existing_included,
        h.root.path().join("nested").join("extra.gitconfig"),
        h.root.path().join(".config").join("work.gitconfig"),
    ];

    // Every included file asks.
    for mode in ["accept-edits", "always-approve", "auto"] {
        let id = h.create(&workspace, json!({"permissionMode": mode})).await;
        let sent = h.turn(&id, "hello").await;
        for target in &targets {
            assert!(
                covers(sent.pointer(&format!("{GRANTS}/ask")), &workspace, target),
                "mode={mode} must ask before writing included git config {}: {:?}",
                target.display(),
                sent.pointer(&format!("{GRANTS}/ask"))
            );
        }
    }
}
