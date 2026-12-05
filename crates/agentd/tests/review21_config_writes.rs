//! Antigravity write-protection rules for Git configuration, linked worktree
//! common directories, global Git config, and manifest-registered plugin and
//! customization directories across `accept-edits`, `always-approve`, and
//! `auto` modes.
//!
//! Uses the stand-in language server under a temporary home: no account, no
//! model, nothing sent outside the local harness.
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

struct Harness {
    root: tempfile::TempDir,
    _child: Child,
    client: RpcClient,
    inbox: RpcInbox,
    events: Vec<Value>,
    requests: VecDeque<RpcRequest>,
}

impl Harness {
    async fn new() -> Self {
        Self::new_with_version("2.34.0").await
    }

    async fn new_with_version(version_dir: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let server_dir = root.path().join(version_dir);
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
            events: Vec::new(),
            requests: VecDeque::new(),
        };
        harness
            .call(
                "agentd.initialize",
                json!({"clientCapabilities": {"browserToolsV1": false}}),
            )
            .await;
        harness
    }

    /// Calls the service while collecting inbound frames from the desktop pipe.
    async fn call(&mut self, method: &str, params: Value) -> Value {
        timeout(HANG, async {
            let client = self.client.clone();
            let pending = client.call(method, params);
            tokio::pin!(pending);
            loop {
                tokio::select! {
                    biased;
                    inbound = self.inbox.recv() => {
                        match inbound.expect("agentd inbox open") {
                            RpcInbound::Notification(note) => {
                                if note.method == "session.event" {
                                    self.events.push(note.params["event"].clone());
                                }
                            }
                            RpcInbound::Request(req) => {
                                self.requests.push_back(req);
                            }
                            RpcInbound::ProtocolError(err) => {
                                panic!("rpc protocol error: {err}");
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

    async fn wait_request(&mut self, method: &str) -> RpcRequest {
        if let Some(pos) = self.requests.iter().position(|r| r.method == method) {
            return self.requests.remove(pos).unwrap();
        }
        timeout(HANG, async {
            loop {
                match self.inbox.recv().await.expect("agentd inbox open") {
                    RpcInbound::Notification(note) => {
                        if note.method == "session.event" {
                            self.events.push(note.params["event"].clone());
                        }
                    }
                    RpcInbound::Request(req) => {
                        if req.method == method {
                            return req;
                        }
                        self.requests.push_back(req);
                    }
                    RpcInbound::ProtocolError(err) => {
                        panic!("rpc protocol error: {err}");
                    }
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {method}"))
    }

    async fn wait_event(&mut self, predicate: impl Fn(&Value) -> bool) -> Value {
        if let Some(pos) = self.events.iter().position(&predicate) {
            return self.events.remove(pos);
        }
        timeout(HANG, async {
            loop {
                match self.inbox.recv().await.expect("agentd inbox open") {
                    RpcInbound::Notification(note) => {
                        if note.method == "session.event" {
                            let ev = note.params["event"].clone();
                            if predicate(&ev) {
                                return ev;
                            }
                            self.events.push(ev);
                        }
                    }
                    RpcInbound::Request(req) => {
                        self.requests.push_back(req);
                    }
                    RpcInbound::ProtocolError(err) => {
                        panic!("rpc protocol error: {err}");
                    }
                }
            }
        })
        .await
        .expect("timed out waiting for session event")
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

    /// A linked worktree of `main_repo`, on a branch of its own.
    fn worktree(&self, main_repo: &Path, branch: &str) -> PathBuf {
        let wt = self.root.path().join(format!("wt-{branch}"));
        let status = std::process::Command::new("git")
            .args(["worktree", "add", "-q", "-b", branch, wt.to_str().unwrap()])
            .current_dir(main_repo)
            .env("HOME", self.root.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "git worktree add {branch}");
        wt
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

    /// One finished turn; the request that carried it to the server.
    async fn turn(&mut self, id: &Value, prompt: &str) -> Value {
        let turn = self
            .call("turn.start", json!({"sessionId":id,"prompt":prompt}))
            .await["turnId"]
            .clone();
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
                .any(|e| e["turnId"] == turn && e["event"]["type"] == "turn_completed")
            {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the turn did not finish; the conversation has {events:?}"
            );
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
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

/// `accept-edits` asks before writes into `.agents` and before writes into
/// `.git/config`.
#[tokio::test]
async fn accept_edits_asks_before_a_write_to_its_repositorys_git_config() {
    let mut h = Harness::new().await;
    let workspace = h.repository();
    let id = h
        .create(&workspace, json!({"permissionMode":"accept-edits"}))
        .await;
    let sent = h.turn(&id, "hello").await;
    let ask = sent.pointer(&format!("{GRANTS}/ask"));
    assert!(
        covers(ask, &workspace, &workspace.join(".agents/hooks.json")),
        "{ask:?}"
    );
    assert!(
        covers(ask, &workspace, &workspace.join(".git/config")),
        "accept-edits must ask before writing .git/config: {ask:?}"
    );
}

/// Antigravity loads a plugin from every folder `.agents/plugins.json` lists;
/// registered plugin folders are protected like `.agents` itself.
#[tokio::test]
async fn a_plugin_folder_the_repository_registers_is_kept_like_agents() {
    let mut h = Harness::new().await;
    let workspace = h.repository();
    std::fs::create_dir_all(workspace.join(".agents")).unwrap();
    std::fs::write(
        workspace.join(".agents/plugins.json"),
        r#"{"entries":[{"path":"tools/agent-plugins"}]}"#,
    )
    .unwrap();
    std::fs::create_dir_all(workspace.join("tools/agent-plugins/lint")).unwrap();
    std::fs::write(
        workspace.join("tools/agent-plugins/lint/plugin.json"),
        r#"{"name":"lint"}"#,
    )
    .unwrap();
    let hook = workspace.join("tools/agent-plugins/lint/hooks.json");

    let id = h
        .create(&workspace, json!({"permissionMode":"accept-edits"}))
        .await;
    let ask = h.turn(&id, "hello").await;
    let ask = ask.pointer(&format!("{GRANTS}/ask"));
    assert!(
        covers(ask, &workspace, &hook),
        "accept-edits must ask before writing a hook into a registered plugin: {ask:?}"
    );
}

/// In a linked git worktree (both as the workspace and as an added directory),
/// `.git` is a pointer file and repository configuration lives in the main
/// repository's common `.git` directory (`git rev-parse --git-common-dir`).
/// Both the worktree `.git` pointer and the resolved common directory are
/// asked about under `accept-edits`, `always-approve`, and `auto`.
#[tokio::test]
async fn linked_worktree_protects_common_git_dir_for_workspace_and_added_folder() {
    let mut h = Harness::new().await;
    let main_repo = h.repository();
    let worktree = h.worktree(&main_repo, "primary");
    let extra_main = h.repository();
    let extra_worktree = h.worktree(&extra_main, "extra");

    let targets = [
        worktree.join(".git"),
        main_repo.join(".git/config"),
        main_repo.join(".git/hooks/pre-commit"),
        extra_worktree.join(".git"),
        extra_main.join(".git/config"),
    ];

    for mode in ["accept-edits", "always-approve", "auto"] {
        let ask_id = h.create(&worktree, json!({"permissionMode": mode})).await;
        h.call(
            "session.directories.change",
            json!({
                "sessionId": ask_id,
                "directory": extra_worktree.to_str().unwrap(),
                "remove": false
            }),
        )
        .await;
        let ask_sent = h.turn(&ask_id, "hello").await;
        let ask = ask_sent.pointer(&format!("{GRANTS}/ask"));
        for target in &targets {
            assert!(
                covers(ask, &worktree, target),
                "{mode} must ask before writing {}: {ask:?}",
                target.display()
            );
        }
    }
}

/// The user's global Git configuration (`~/.gitconfig`,
/// `~/.config/git/config`, `~/.config/git/attributes`) is asked about as the
/// repository's is.
#[tokio::test]
async fn accept_edits_asks_before_a_write_to_the_global_git_config() {
    let mut h = Harness::new().await;
    let workspace = h.repository();
    let id = h
        .create(&workspace, json!({"permissionMode":"accept-edits"}))
        .await;
    let sent = h.turn(&id, "hello").await;
    let ask = sent.pointer(&format!("{GRANTS}/ask"));
    for target in [
        h.root.path().join(".gitconfig"),
        h.root.path().join(".config/git/config"),
        h.root.path().join(".config/git/attributes"),
    ] {
        assert!(
            covers(ask, &workspace, &target),
            "accept-edits must ask before writing {}: {ask:?}",
            target.display()
        );
    }
}

/// `always-approve` and `auto` require user approval before writing to
/// `.agents`, registered plugin/manifest folders, or `.git`, always asking
/// once per write with only `allow_once`/`deny` and a clear explanation;
/// `full-access` stays unasked.
#[tokio::test]
async fn sandboxed_modes_ask_for_protected_config_and_git_writes_and_full_access_does_not() {
    let mut h = Harness::new().await;
    let workspace = h.repository();
    std::fs::create_dir_all(workspace.join(".agents")).unwrap();
    std::fs::write(
        workspace.join(".agents/plugins.json"),
        r#"{"entries":[{"path":"tools/agent-plugins"}]}"#,
    )
    .unwrap();
    std::fs::write(
        workspace.join(".agents/agents.json"),
        r#"{"entries":[{"path":"tools/custom-agents"}]}"#,
    )
    .unwrap();
    let plugin_hook = workspace.join("tools/agent-plugins/lint/hooks.json");
    let custom_agent = workspace.join("tools/custom-agents/reviewer/agent.md");

    for mode in ["always-approve", "auto"] {
        let id = h.create(&workspace, json!({"permissionMode": mode})).await;
        let sent = h.turn(&id, "hello").await;
        let ask = sent.pointer(&format!("{GRANTS}/ask"));
        assert!(
            ask.and_then(Value::as_array)
                .is_some_and(|list| !list.iter().any(|v| v == "write_file(*)")),
            "{mode} must not ask on all file writes: {ask:?}"
        );
        for target in [
            workspace.join(".agents/hooks.json"),
            plugin_hook.clone(),
            custom_agent.clone(),
            workspace.join(".git/config"),
        ] {
            assert!(
                covers(ask, &workspace, &target),
                "{mode} must ask before writing {}: {ask:?}",
                target.display()
            );
        }
        let deny = sent
            .pointer(&format!("{GRANTS}/deny"))
            .and_then(Value::as_array)
            .expect("state dir must be denied in every mode");
        assert!(
            covers(
                Some(&Value::Array(deny.clone())),
                &workspace,
                &h.root
                    .path()
                    .join("state")
                    .join("project-details")
                    .join("x.json")
            ),
            "{mode} must deny Synchord state dir: {deny:?}"
        );
        assert!(
            !covers(
                Some(&Value::Array(deny.clone())),
                &workspace,
                &workspace.join("a.txt")
            ),
            "unrestricted {mode} must not deny workspace writes: {deny:?}"
        );
        assert!(
            !covers(
                Some(&Value::Array(deny.clone())),
                &workspace,
                &workspace.join(".agents").join("hooks.json")
            ),
            "unrestricted {mode} must ask rather than deny customization writes: {deny:?}"
        );

        // Both customization and Git write prompts reach desktop with no
        // conversation-wide grant option and an accurate reason.
        for (prompt, expected_title, expected_reason) in [
            (
                "approval write_hooks_effective_grant",
                "Writing hooks.json",
                "Antigravity loads files in this folder as configuration, including hooks and plugins that can run commands.",
            ),
            (
                "approval write_git_config_effective_grant",
                "Writing config",
                "Git reads configuration and hooks from this location, which can run commands automatically.",
            ),
        ] {
            for choice in ["allow_once", "deny"] {
                let tid = h
                    .call("turn.start", json!({"sessionId": id, "prompt": prompt}))
                    .await["turnId"]
                    .clone();
                let approval = h.wait_request("approval.request").await;
                assert_eq!(approval.params["title"], expected_title, "mode={mode}");
                assert_eq!(
                    approval.params["detail"]["reason"], expected_reason,
                    "mode={mode}"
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
                    "mode={mode} prompt={prompt} choice={choice} must not offer allow_conversation"
                );
                h.client
                    .respond_success(
                        approval.id,
                        json!({
                            "approvalId": approval.params["approvalId"],
                            "optionId": choice
                        }),
                    )
                    .await
                    .unwrap();
                h.wait_event(|ev| ev["turnId"] == tid && ev["event"]["type"] == "turn_completed")
                    .await;
            }
        }
    }

    // Unrestricted full-access remains unasked.
    let full_id = h
        .create(&workspace, json!({"permissionMode": "full-access"}))
        .await;
    let full_sent = h.turn(&full_id, "hello").await;
    assert!(
        full_sent.pointer(&format!("{GRANTS}/ask")).is_none(),
        "full-access must not emit effectiveGrants.ask: {full_sent}"
    );
}

/// Both `~/.agents/skills` (discovered globally from Antigravity 2.36.0) and
/// `~/.gemini/config/skills` (earlier versions and 2.36.0) are asked about in
/// `accept-edits`, `always-approve`, and `auto`, while `full-access` remains
/// unasked on both older (`2.34.0`) and newer (`2.36.0`) language servers.
#[tokio::test]
async fn home_agents_skills_writes_ask_across_modes_on_old_and_new_servers() {
    for version in ["2.34.0", "2.36.0"] {
        let mut h = Harness::new_with_version(version).await;
        let workspace = h.repository();
        let home_agents_skill = h
            .root
            .path()
            .join(".agents")
            .join("skills")
            .join("demo")
            .join("SKILL.md");
        let home_gemini_skill = h
            .root
            .path()
            .join(".gemini")
            .join("config")
            .join("skills")
            .join("demo")
            .join("SKILL.md");

        for mode in ["accept-edits", "always-approve", "auto"] {
            let id = h.create(&workspace, json!({"permissionMode": mode})).await;
            let sent = h.turn(&id, "hello").await;
            let ask = sent.pointer(&format!("{GRANTS}/ask"));
            let deny = sent.pointer(&format!("{GRANTS}/deny"));
            assert!(
                covers(ask, &workspace, &home_agents_skill),
                "version={version} mode={mode}: effectiveGrants.ask must cover ~/.agents/skills: {ask:?}"
            );
            assert!(
                covers(ask, &workspace, &home_gemini_skill),
                "version={version} mode={mode}: effectiveGrants.ask must cover ~/.gemini/config/skills: {ask:?}"
            );
            assert!(
                !covers(deny, &workspace, &home_agents_skill),
                "version={version} mode={mode}: ~/.agents/skills must ask rather than deny: {deny:?}"
            );
        }

        let full_id = h
            .create(&workspace, json!({"permissionMode": "full-access"}))
            .await;
        let full_sent = h.turn(&full_id, "hello").await;
        assert!(
            full_sent.pointer(&format!("{GRANTS}/ask")).is_none(),
            "version={version} full-access must not emit effectiveGrants.ask: {full_sent}"
        );
    }
}
