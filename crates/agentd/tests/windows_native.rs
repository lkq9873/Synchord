//! Real native process ownership, identities and state ACLs; no accounts/models.
#![cfg(windows)]
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use synchord_platform::ProcessObserver;
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{Instant, timeout},
};

#[path = "windows_native/claude_project_purge.rs"]
mod claude_project_purge;
#[path = "windows_native/grok_history_holders.rs"]
mod grok_history_holders;

async fn call(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    call_with_timeout(client, method, params, Duration::from_secs(15)).await
}

async fn call_with_timeout(
    client: &RpcClient,
    method: &str,
    params: Value,
    wait: Duration,
) -> Result<Value, String> {
    timeout(wait, client.call(method, params))
        .await
        .map_err(|_| format!("{method}: client deadline"))?
        .map_err(|e| e.to_string())
}

struct Service {
    child: Child,
    client: RpcClient,
    inbox: RpcInbox,
}
impl Service {
    async fn start(root: &Path, agent: &str, entry: &Path, mode: &str) -> Self {
        Self::start_with_shell(root, agent, entry, mode, None).await
    }
    async fn start_with_shell(
        root: &Path,
        agent: &str,
        entry: &Path,
        mode: &str,
        shell: Option<&Path>,
    ) -> Self {
        Self::start_at(root, root, agent, entry, mode, shell).await
    }
    async fn start_at(
        root: &Path,
        cwd: &Path,
        agent: &str,
        entry: &Path,
        mode: &str,
        shell: Option<&Path>,
    ) -> Self {
        Self::start_with_state(root, cwd, &root.join("state"), agent, entry, mode, shell).await
    }
    async fn start_with_state(
        root: &Path,
        cwd: &Path,
        state: &Path,
        agent: &str,
        entry: &Path,
        mode: &str,
        shell: Option<&Path>,
    ) -> Self {
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(home.join("Roaming")).unwrap();
        std::fs::create_dir_all(home.join("Local")).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .current_dir(cwd)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("APPDATA", home.join("Roaming"))
            .env("LOCALAPPDATA", home.join("Local"))
            .env("CODEX_HOME", home.join(".codex"))
            .env("SYNCHORD_STATE_DIR", state)
            .env("SYNCHORD_FIXTURE_MODE", mode)
            .env("SYNCHORD_FIXTURE_PIDS", root.join("pids.jsonl"))
            .env(
                "SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS",
                if agent == "MUSE" { "60000" } else { "8000" },
            );
        if agent == "GIT" && entry == Path::new("git.exe") {
            // Real Git listing and target validation run several commands.
            command.env_remove("SYNCHORD_BOUNDED_RPC_TIMEOUT_MS");
        } else {
            command.env(
                "SYNCHORD_BOUNDED_RPC_TIMEOUT_MS",
                match agent {
                    "GIT" => "1200",
                    "MUSE" => "75000",
                    _ => "10000",
                },
            );
        }
        for key in ["CODEX", "CLAUDE", "MUSE", "GROK", "ANTIGRAVITY_SERVER"] {
            command.env(format!("SYNCHORD_{key}_PATH"), root.join("missing.exe"));
        }
        command.env(format!("SYNCHORD_{agent}_PATH"), entry);
        if agent == "CLAUDE" {
            command.env("CLAUDE_CONFIG_DIR", root.join("claude-config"));
        }
        if agent == "GROK" {
            command
                .env("GROK_HOME", root.join("grok-home"))
                .env("GROK_DISABLE_AUTOUPDATER", "1");
        }
        if let Some(shell) = shell {
            command.env("SYNCHORD_SHELL_PATH", shell);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        call(&client, "agentd.initialize", json!({})).await.unwrap();
        Self {
            child,
            client,
            inbox,
        }
    }
    async fn stop(&mut self) {
        call(&self.client, "agentd.shutdown", json!({}))
            .await
            .unwrap();
        assert!(
            timeout(Duration::from_secs(10), self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
    async fn create(&self, workspace: &str) -> Value {
        call(
            &self.client,
            "session.create",
            json!({"agent":"codex","transport":"native",
            "workspacePath":workspace,"model":"gpt-fixture","reasoningEffort":"low"}),
        )
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn long_project_and_worktree_directories_are_refused_before_git_or_agent_mutation() {
    let root = tempfile::tempdir().unwrap();
    let mut long = root.path().join("long project 版本");
    while long.to_string_lossy().encode_utf16().count() < 280 {
        long = long.join("long-directory-xxxxxxxxxxxxxxxxxxxxxxxx");
    }
    std::fs::create_dir_all(&long).unwrap();
    let mut service = Service::start(
        root.path(),
        "GIT",
        &root.path().join("must-not-start.exe"),
        "unused",
    )
    .await;
    let path = synchord_protocol::AgentPath::new(
        std::fs::canonicalize(&long)
            .unwrap()
            .to_string_lossy()
            .into_owned(),
    )
    .unwrap();
    for (method, params) in [
        ("project.add", json!({"workspacePath":path})),
        (
            "session.create",
            json!({"agent":"codex","workspacePath":path}),
        ),
        ("git.worktree.list", json!({"workspacePath":path})),
        (
            "git.worktree.create",
            json!({"workspacePath":path,"expectedRepositoryRevision":"stale","branch":"must-not-create"}),
        ),
    ] {
        let reason = call(&service.client, method, params).await.unwrap_err();
        assert!(reason.contains(path.as_str()), "{method}: {reason}");
        assert!(reason.contains("UTF-16"), "{method}: {reason}");
        assert!(
            reason.contains("Git for Windows") && reason.contains("MAX_PATH"),
            "{method}: {reason}"
        );
        assert!(!reason.contains("cannot start Git"), "{method}: {reason}");
    }
    assert!(!long.join(".git").exists());
    assert!(!root.path().join("state/worktrees").exists());
    let durable = call(&service.client, "state.snapshot", json!({}))
        .await
        .unwrap();
    assert_eq!(durable["projects"].as_array().unwrap().len(), 0);
    assert_eq!(durable["sessions"].as_array().unwrap().len(), 0);
    service.stop().await;

    // A short source can still produce an unusable target when Synchord's
    // state root is long. Refuse before creating either the branch or tree.
    let repository = root.path().join("short repository");
    std::fs::create_dir(&repository).unwrap();
    std::fs::write(repository.join("base.txt"), "base\n").unwrap();
    for arguments in [
        vec!["init", "-q", "-b", "main"],
        vec!["add", "base.txt"],
        vec![
            "-c",
            "user.name=Probe",
            "-c",
            "user.email=probe@example.invalid",
            "commit",
            "-qm",
            "base",
        ],
    ] {
        let output = timeout(
            Duration::from_secs(15),
            Command::new("git.exe")
                .arg("-C")
                .arg(&repository)
                .args(arguments)
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let mut service = Service::start_with_state(
        root.path(),
        root.path(),
        &long.join("state"),
        "GIT",
        Path::new("git.exe"),
        "unused",
        None,
    )
    .await;
    let git_call = |method, params| {
        call_with_timeout(&service.client, method, params, Duration::from_secs(60))
    };
    let listing = git_call("git.worktree.list", json!({"workspacePath":repository}))
        .await
        .unwrap();
    // Git expands the temporary directory's 8.3 spelling. Use the identity
    // returned by listing, as the Desktop does, to reach target validation.
    let error = git_call(
        "git.worktree.create",
        json!({
            "workspacePath": listing["repositoryPath"],
            "expectedRepositoryRevision": listing["repositoryRevision"],
            "branch": "must-not-create",
        }),
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("Git for Windows") && error.contains("MAX_PATH"),
        "{error}"
    );
    assert!(error.contains("worktrees"), "{error}");
    assert!(!long.join("state/worktrees").exists());
    let output = timeout(
        Duration::from_secs(15),
        Command::new("git.exe")
            .arg("-C")
            .arg(&repository)
            .args(["branch", "--list", "must-not-create"])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(output.status.success() && output.stdout.is_empty());
    service.stop().await;
}

fn chain(root: &Path) -> PathBuf {
    let binary = root.join("native helper.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_agentd-native-fixture"), &binary).unwrap();
    let quote = |p: &Path| p.to_string_lossy().replace('\'', "''");
    // The native fixture records its shell ancestors from a process snapshot.
    // A cold PowerShell WMI query used to consume the readiness budget before
    // the native/leaf processes had even started.
    let script = format!("& '{}'", quote(&binary));
    let encoded = STANDARD.encode(
        script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let launcher = root.join("launcher.cmd");
    std::fs::write(&launcher, format!("@echo off\r\nif \"%~1\"==\"--version\" (echo codex-cli 0.164.0-native-fixture& exit /b 0)\r\nset SYNCHORD_FIXTURE_RECORD_ANCESTORS=1\r\npowershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand {encoded}\r\n")).unwrap();
    launcher
}

async fn observers(root: &Path, expected: usize) -> Vec<ProcessObserver> {
    timeout(Duration::from_secs(45), async {
        loop {
            let text = std::fs::read_to_string(root.join("pids.jsonl")).unwrap_or_default();
            let ids: HashSet<u32> = text
                .split_inclusive('\n')
                .filter(|s| s.ends_with('\n'))
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .filter_map(|v| v["pid"].as_u64().and_then(|p| u32::try_from(p).ok()))
                .collect();
            if ids.len() >= expected {
                return ids
                    .into_iter()
                    .map(|id| ProcessObserver::open_owned(id).unwrap())
                    .collect();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("complete native PID readiness records")
}
async fn all_exited(processes: &[ProcessObserver]) {
    timeout(Duration::from_secs(5), async {
        while !processes.iter().all(|p| p.exited().unwrap()) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("owned launcher and every descendant must exit")
}

#[tokio::test]
async fn shared_host_close_shutdown_and_crash_reap_cmd_powershell_native_descendants() {
    for ending in ["close", "shutdown", "crash"] {
        let root = tempfile::tempdir().unwrap();
        let entry = chain(root.path());
        let mut service = Service::start(root.path(), "CODEX", &entry, "codex").await;
        let session = service.create(root.path().to_str().unwrap()).await;
        let processes = observers(root.path(), 4).await;
        if ending == "crash" {
            service.child.kill().await.unwrap();
        } else if ending == "shutdown" {
            service.stop().await;
        } else {
            let other = service.create(root.path().to_str().unwrap()).await;
            assert_ne!(
                session["snapshot"]["sessionId"],
                other["snapshot"]["sessionId"]
            );
            call(
                &service.client,
                "session.close",
                json!({"sessionId":session["snapshot"]["sessionId"]}),
            )
            .await
            .unwrap();
            assert!(
                processes.iter().all(|process| !process.exited().unwrap()),
                "another session still owns the shared host"
            );
            call(
                &service.client,
                "session.close",
                json!({"sessionId":other["snapshot"]["sessionId"]}),
            )
            .await
            .unwrap();
        }
        all_exited(&processes).await;
        if ending == "close" {
            service.stop().await;
        }
    }
}

#[tokio::test]
async fn msp_startup_timeout_reaps_the_real_launcher_shape() {
    let root = tempfile::tempdir().unwrap();
    let entry = chain(root.path());
    let mut service = Service::start(root.path(), "MUSE", &entry, "hang").await;
    let client = service.client.clone();
    let workspace = root.path().to_str().unwrap().to_owned();
    let opening = tokio::spawn(async move {
        // Keep the client budget outside the service startup timeout, so
        // this observes service-owned cancellation of the full native chain.
        timeout(
            Duration::from_secs(90),
            client.call(
                "session.create",
                json!({"agent":"muse","transport":"msp","workspacePath":workspace}),
            ),
        )
        .await
        .expect("MSP startup RPC deadline")
        .map_err(|error| error.to_string())
    });
    let processes = observers(root.path(), 4).await;
    let error = opening.await.unwrap().unwrap_err();
    assert!(
        error.contains("timed out") || error.contains("timeout"),
        "{error}"
    );
    all_exited(&processes).await;
    service.stop().await;
}

#[tokio::test]
async fn phone_authentication_prints_without_a_terminal_emulator_answering_conpty() {
    let root = tempfile::tempdir().unwrap();
    let mut service = Service::start(
        root.path(),
        "CODEX",
        Path::new(env!("CARGO_BIN_EXE_agentd-native-fixture")),
        "auth-ready",
    )
    .await;
    let auth = call(
        &service.client,
        "agent.auth.start",
        json!({"agent":"codex","action":"sign_in","cols":1000,"rows":40,"pasteCode":true}),
    )
    .await
    .unwrap();
    let id = auth["terminalId"].clone();
    let mut screen = Vec::new();
    timeout(Duration::from_secs(15), async {
        while let Some(message) = service.inbox.recv().await {
            if let RpcInbound::Notification(note) = message
                && note.method == "terminal.output"
                && note.params["terminalId"] == id
            {
                screen.extend(
                    serde_json::from_value::<Vec<u8>>(note.params["data"].clone()).unwrap(),
                );
                if String::from_utf8_lossy(&screen).contains("https://example.invalid/device") {
                    return;
                }
            }
        }
        panic!("authentication output ended before its link");
    })
    .await
    .expect("the phone sends no cursor-position response");
    assert!(!screen.windows(4).any(|w| w == b"\x1b[6n"));
    let processes = observers(root.path(), 1).await;
    call(&service.client, "terminal.close", json!({"terminalId":id}))
        .await
        .unwrap();
    all_exited(&processes).await;
    service.stop().await;
}

#[tokio::test]
async fn bounded_git_rpc_cancels_the_owned_git_tree() {
    let root = tempfile::tempdir().unwrap();
    let mut service = Service::start(
        root.path(),
        "GIT",
        Path::new(env!("CARGO_BIN_EXE_agentd-native-fixture")),
        "hang",
    )
    .await;
    let client = service.client.clone();
    let workspace = root.path().to_str().unwrap().to_owned();
    let began = Instant::now();
    let listing = tokio::spawn(async move {
        call(
            &client,
            "git.worktree.list",
            json!({"workspacePath":workspace}),
        )
        .await
    });
    let processes = observers(root.path(), 2).await;
    let error = listing.await.unwrap().unwrap_err();
    assert!(began.elapsed() < Duration::from_secs(8));
    assert!(
        error.contains("timed out") || error.contains("timeout"),
        "{error}"
    );
    all_exited(&processes).await;
    service.stop().await;
}

#[tokio::test]
async fn exited_git_launcher_cannot_leave_its_stdout_open_in_a_descendant() {
    let root = tempfile::tempdir().unwrap();
    let mut service = Service::start(
        root.path(),
        "GIT",
        Path::new(env!("CARGO_BIN_EXE_agentd-native-fixture")),
        "leader-exit",
    )
    .await;
    let client = service.client.clone();
    let workspace = root.path().to_str().unwrap().to_owned();
    let reading = tokio::spawn(async move {
        call(
            &client,
            "git.worktree.list",
            json!({"workspacePath":workspace}),
        )
        .await
    });
    let processes = observers(root.path(), 2).await;
    std::fs::write(root.path().join("pids.release"), "release\n").unwrap();
    let result = reading.await.unwrap();
    if let Err(error) = result {
        assert!(
            !error.contains("timed out") && !error.contains("deadline"),
            "{error}"
        );
    }
    all_exited(&processes).await;
    service.stop().await;
}

#[tokio::test]
async fn folder_spellings_share_project_session_and_git_revision() {
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("project space 版本");
    std::fs::create_dir(&workspace).unwrap();
    // Exercise the trust preflight on any Windows host, including a clean one.
    std::fs::create_dir(root.path().join(".codex")).unwrap();
    for args in [
        ["init", "-q"].as_slice(),
        ["config", "core.autocrlf", "false"].as_slice(),
    ] {
        let result = timeout(
            Duration::from_secs(10),
            Command::new("git.exe")
                .current_dir(&workspace)
                .args(args)
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(result.status.success());
    }
    let mut service = Service::start(
        root.path(),
        "CODEX",
        Path::new(env!("CARGO_BIN_EXE_agentd-native-fixture")),
        "codex",
    )
    .await;
    let raw = workspace.to_str().unwrap();
    let registered = synchord_protocol::AgentPath::new(raw).unwrap();
    let resolved = workspace.canonicalize().unwrap();
    let launch_path = synchord_protocol::AgentPath::new(resolved.to_str().unwrap()).unwrap();
    let variants = [
        raw.to_owned(),
        raw.replace('\\', "/"),
        format!("\\\\?\\{raw}"),
        format!("{}{}", raw[..1].to_ascii_lowercase(), &raw[1..]),
    ];
    let mut roots = Vec::new();
    let mut revisions = Vec::new();
    for variant in variants {
        let project = call(
            &service.client,
            "project.add",
            json!({"workspacePath":variant}),
        )
        .await
        .unwrap();
        assert_eq!(project["project"]["workspacePath"], registered.as_str());
        roots.push(project["project"]["workspaceRoot"].clone());
        let session = service.create(&variant).await;
        assert_eq!(session["snapshot"]["workspaceRoot"], roots[0]);
        assert_eq!(session["snapshot"]["workspacePath"], launch_path.as_str());
        let git = call(
            &service.client,
            "git.status",
            json!({"sessionId":session["snapshot"]["sessionId"],"repository":variant}),
        )
        .await
        .unwrap();
        revisions.push(git["revision"].clone());
        call(
            &service.client,
            "session.close",
            json!({"sessionId":session["snapshot"]["sessionId"]}),
        )
        .await
        .unwrap();
    }
    assert!(roots.iter().all(|id| !id.is_null() && id == &roots[0]));
    assert!(revisions.iter().all(|r| !r.is_null() && r == &revisions[0]));
    let state = call(&service.client, "state.snapshot", json!({}))
        .await
        .unwrap();
    assert_eq!(state["projects"].as_array().unwrap().len(), 1);
    let sessions = state["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), roots.len());
    for session in sessions {
        assert_eq!(session["workspaceRoot"], roots[0]);
        assert_eq!(session["workspacePath"], registered.as_str());
    }
    service.stop().await;
}

#[tokio::test]
async fn private_state_acl_covers_old_children_new_state_and_atomic_replacement() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    std::fs::create_dir_all(state.join("old")).unwrap();
    std::fs::write(state.join("old/data.txt"), "fixture").unwrap();
    let mut service = Service::start(
        root.path(),
        "CODEX",
        Path::new(env!("CARGO_BIN_EXE_agentd-native-fixture")),
        "codex",
    )
    .await;
    call(
        &service.client,
        "settings.update",
        json!({"settings":{"generateSessionTitles":false}}),
    )
    .await
    .unwrap();
    for path in [
        &state,
        state.join("old").as_path(),
        state.join("old/data.txt").as_path(),
        state.join("state.json").as_path(),
        state.join("agentd.lock").as_path(),
    ] {
        assert!(
            synchord_platform::is_user_private(path).unwrap(),
            "{}",
            path.display()
        );
    }
    service.stop().await;
}

#[tokio::test]
async fn state_reopens_with_long_worktree_descendants_and_long_state_root() {
    let root = tempfile::tempdir().unwrap();
    let long = root
        .path()
        .join("long state space 版本")
        .join("nested".repeat(36));
    assert!(long.as_os_str().len() > 260);
    synchord_platform::ensure_private_directory(&long).unwrap();
    let descendant = long.join("run-worktrees").join("member space 版本");
    std::fs::create_dir_all(&descendant).unwrap();
    let file = descendant.join("file.txt");
    std::fs::write(&file, "CRLF state\r\n").unwrap();
    // Both the root and its existing descendants pass the same traversal
    // startup uses. No symlink resolution is needed for their long names.
    for _ in 0..2 {
        synchord_platform::secure_state_tree(&long).unwrap();
        assert!(synchord_platform::is_user_private(&file).unwrap());
        // A state directory is independent of the host's cwd. Launch from
        // the short scratch root so CreateProcess's cwd limit cannot mask
        // the ordinary long state path this regression is exercising.
        let mut service = Service::start_at(
            &long,
            root.path(),
            "CODEX",
            Path::new(env!("CARGO_BIN_EXE_agentd-native-fixture")),
            "codex",
            None,
        )
        .await;
        service.create(root.path().to_str().unwrap()).await;
        service.stop().await;
    }
    assert_eq!(std::fs::read_to_string(file).unwrap(), "CRLF state\r\n");
}

#[test]
fn state_acl_refuses_a_hardlink_without_making_the_outside_file_private() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let file = outside.path().join("outside.txt");
    std::fs::write(&file, "outside bytes").unwrap();
    let before = synchord_platform::is_user_private(&file).unwrap();
    std::fs::hard_link(&file, root.path().join("linked.txt")).unwrap();
    let error = synchord_platform::secure_state_tree(root.path())
        .unwrap_err()
        .to_string();
    assert!(error.contains("hard links"), "{error}");
    assert_eq!(synchord_platform::is_user_private(&file).unwrap(), before);
    assert_eq!(std::fs::read_to_string(file).unwrap(), "outside bytes");
}

#[tokio::test]
async fn state_acl_refuses_junctions_without_changing_the_outside_target() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let file = outside.path().join("outside.txt");
    std::fs::write(&file, "outside bytes").unwrap();
    let before = synchord_platform::is_user_private(&file).unwrap();
    let link = root.path().join("junction");
    let result = timeout(
        Duration::from_secs(10),
        Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(outside.path())
            .creation_flags(0x08000000)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let error = synchord_platform::secure_state_tree(root.path())
        .unwrap_err()
        .to_string();
    assert!(error.contains("reparse points"), "{error}");
    assert!(synchord_platform::ensure_private_directory(&link).is_err());
    assert_eq!(synchord_platform::is_user_private(&file).unwrap(), before);
    assert_eq!(std::fs::read_to_string(file).unwrap(), "outside bytes");
    std::fs::remove_dir(link).unwrap();
}

#[tokio::test]
async fn app_execution_aliases_are_rejected_for_explicit_agent_and_terminal_entries() {
    let root = tempfile::tempdir().unwrap();
    let fixture = Path::new(env!("CARGO_BIN_EXE_agentd-native-fixture"));
    assert!(!synchord_platform::is_app_execution_alias(fixture).unwrap());
    // Exercise a real installed broker entry when present. Other Windows
    // machines still run every standalone fixture and terminal lifecycle case.
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let alias = PathBuf::from(local).join("Microsoft/WindowsApps/pwsh.exe");
    if !alias.exists() {
        return;
    }
    assert!(synchord_platform::is_app_execution_alias(&alias).unwrap());
    for terminal in [false, true] {
        let case = root
            .path()
            .join(if terminal { "terminal" } else { "agent" });
        std::fs::create_dir(&case).unwrap();
        let mut service = Service::start_with_shell(
            &case,
            "CODEX",
            if terminal { fixture } else { &alias },
            "codex",
            terminal.then_some(alias.as_path()),
        )
        .await;
        let result = if terminal {
            let session = service.create(case.to_str().unwrap()).await;
            call(&service.client,"terminal.open",json!({"owner":{"type":"session","session_id":session["snapshot"]["sessionId"]},"profile":"default_shell","cols":80,"rows":24})).await
        } else {
            call(
                &service.client,
                "session.create",
                json!({"agent":"codex","transport":"native","workspacePath":case}),
            )
            .await
        };
        // Clean up even if a regression unexpectedly activated the entry.
        service.stop().await;
        let error = result.unwrap_err();
        assert!(
            error.contains("App Execution Alias") && error.contains("native executable"),
            "{error}"
        );
    }
}

#[tokio::test]
async fn conpty_io_close_shutdown_and_crash_leave_no_terminal_command() {
    let package = std::env::var_os("LOCALAPPDATA")
        .map(|local| PathBuf::from(local).join("Microsoft/WindowsApps/pwsh.exe"))
        .filter(|alias| alias.exists())
        .and_then(|alias| synchord_platform::powershell_alias_target(&alias).unwrap());
    for ending in ["close", "shutdown", "crash", "leader-exit"] {
        let root = tempfile::tempdir().unwrap();
        // Exercise the Store shell's lifecycle when it is installed even if a
        // different native pwsh precedes its alias on the test runner's PATH.
        let mut service = Service::start_with_shell(
            root.path(),
            "CODEX",
            Path::new(env!("CARGO_BIN_EXE_agentd-native-fixture")),
            "codex",
            package.as_deref(),
        )
        .await;
        let created = service.create(root.path().to_str().unwrap()).await;
        let tty=call(&service.client,"terminal.open",json!({"owner":{"type":"session","session_id":created["snapshot"]["sessionId"]},"profile":"default_shell","cols":80,"rows":24})).await.unwrap();
        let client = service.client.clone();
        let mut output = String::new();
        let mut cursor = 0;
        let mut sent = false;
        let observed = timeout(Duration::from_secs(20), async {
            while let Some(frame) = service.inbox.recv().await {
                if let RpcInbound::Notification(note) = frame
                    && note.method == "terminal.output"
                {
                    let data: Vec<u8> =
                        serde_json::from_value(note.params["data"].clone()).unwrap();
                    output.push_str(&String::from_utf8_lossy(&data));
                    let requested = output.matches("\u{1b}[6n").count();
                    while cursor < requested {
                        call(
                            &client,
                            "terminal.write",
                            json!({"terminalId":tty["terminalId"],"data":"\u{1b}[1;1R"}),
                        )
                        .await
                        .unwrap();
                        cursor += 1;
                    }
                    if !sent && output.contains("PS ") && output.contains('>') {
                        let program =
                            env!("CARGO_BIN_EXE_agentd-native-fixture").replace('\'', "''");
                        let marker = root.path().join("pids.jsonl").to_string_lossy().replace('\'',"''");
                        let info = root.path().join("terminal-shell.json").to_string_lossy().replace('\'',"''");
                        let record = format!("[IO.File]::AppendAllText('{marker}', ('{{\"pid\":'+$PID+',\"role\":\"terminal-shell\"}}')+[Environment]::NewLine); @{{pid=$PID;version=$PSVersionTable.PSVersion.ToString();path=(Get-Process -Id $PID).Path}} | ConvertTo-Json | Set-Content -Encoding UTF8 -LiteralPath '{info}'; ");
                        let action = if ending == "leader-exit" {
                            format!("Start-Process -NoNewWindow -FilePath '{program}' -ArgumentList '--leaf'; Write-Output ('PTY_' + 'OWNED_OK')\r\n")
                        } else {
                            format!("Write-Output ('PTY_' + 'OWNED_OK'); & '{program}' --leaf\r\n")
                        };
                        let command = record + &action;
                        call(
                            &client,
                            "terminal.write",
                            json!({"terminalId":tty["terminalId"],"data":command}),
                        )
                        .await
                        .unwrap();
                        sent = true;
                    }
                    if sent && output.contains("PTY_OWNED_OK") {
                        break;
                    }
                }
            }
        })
        .await;
        assert!(
            observed.is_ok() && output.contains("PTY_OWNED_OK"),
            "real PowerShell output through ConPTY: {output:?}"
        );
        // Retain shell and leaf handles as well as both native host processes.
        let processes = observers(root.path(), 4).await;
        let shell: Value = serde_json::from_str(
            std::fs::read_to_string(root.path().join("terminal-shell.json"))
                .unwrap()
                .trim_start_matches('\u{feff}'),
        )
        .unwrap();
        if let Some(package) = &package {
            assert_eq!(PathBuf::from(shell["path"].as_str().unwrap()), *package);
            assert!(
                shell["version"].as_str().unwrap().starts_with("7."),
                "{shell}"
            );
        }
        eprintln!("ConPTY {ending}: {} {}", shell["version"], shell["path"]);
        if ending == "crash" {
            service.child.kill().await.unwrap();
        } else if ending == "shutdown" {
            service.stop().await;
        } else {
            call(
                &client,
                "terminal.resize",
                json!({"terminalId":tty["terminalId"],"cols":100,"rows":30}),
            )
            .await
            .unwrap();
            if ending == "leader-exit" {
                call(
                    &client,
                    "terminal.write",
                    json!({"terminalId":tty["terminalId"],"data":"exit\r\n"}),
                )
                .await
                .unwrap();
            } else {
                assert_eq!(
                    call(
                        &client,
                        "terminal.close",
                        json!({"terminalId":tty["terminalId"]})
                    )
                    .await
                    .unwrap()["closed"],
                    true
                );
            }
            timeout(Duration::from_secs(5), async {
                while processes.iter().filter(|p| p.exited().unwrap()).count() != 2 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("terminal descendant exited while Agent host still runs");
            // Only the terminal command should stop; the shared Agent still lives.
            assert!(processes.iter().any(|p| !p.exited().unwrap()));
            call(
                &client,
                "session.close",
                json!({"sessionId":created["snapshot"]["sessionId"]}),
            )
            .await
            .unwrap();
        }
        all_exited(&processes).await;
        if ending == "close" || ending == "leader-exit" {
            service.stop().await;
        }
    }
}

#[tokio::test]
async fn store_powershell_starts_suspended_and_keeps_itself_and_its_child_in_the_job() {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let alias = PathBuf::from(local).join("Microsoft/WindowsApps/pwsh.exe");
    if !alias.exists() {
        return;
    }
    let Some(target) = synchord_platform::powershell_alias_target(&alias).unwrap() else {
        return;
    };
    assert!(!synchord_platform::is_app_execution_alias(&target).unwrap());
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let work = root.path().join("space 🧪 folder");
    std::fs::create_dir_all(&work).unwrap();
    let program = env!("CARGO_BIN_EXE_agentd-native-fixture").replace('\'', "''");
    let marker = root
        .path()
        .join("pids.jsonl")
        .to_string_lossy()
        .replace('\'', "''");
    let contract = root
        .path()
        .join("contract.json")
        .to_string_lossy()
        .replace('\'', "''");
    let script = format!(
        "[IO.File]::AppendAllText('{marker}', ('{{\"pid\":'+$PID+',\"role\":\"package-shell\"}}')+[Environment]::NewLine); [IO.File]::WriteAllText('{contract}', (@{{cwd=(Get-Location).Path;value=$env:SYNCHORD_PACKAGE_TEST}}|ConvertTo-Json)); Start-Process -NoNewWindow -FilePath '{program}' -ArgumentList '--leaf'; Start-Sleep -Seconds 30"
    );
    let job = synchord_platform::Job::new().unwrap();
    let keys = [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "CODEX_HOME",
        "SYNCHORD_FIXTURE_PIDS",
        "SYNCHORD_PACKAGE_TEST",
    ];
    let mut environment: Vec<_> = std::env::vars_os()
        .filter(|(key, _)| {
            !keys
                .iter()
                .any(|name| key.eq_ignore_ascii_case(std::ffi::OsStr::new(name)))
        })
        .collect();
    for name in &keys[..5] {
        environment.push(((*name).into(), home.clone().into_os_string()));
    }
    let value = "quoted \"field\" C:\\tail\\ 🧪";
    environment.push((
        "SYNCHORD_FIXTURE_PIDS".into(),
        root.path().join("pids.jsonl").into_os_string(),
    ));
    environment.push(("SYNCHORD_PACKAGE_TEST".into(), value.into()));
    let args: Vec<_> = [
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        &script,
    ]
    .map(std::ffi::OsString::from)
    .into();
    let null = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(r"\\.\NUL")
        .unwrap();
    let mut child = job
        .spawn_package_console_suspended(
            target.as_os_str(),
            &args,
            &work,
            &environment,
            [&null, &null, &null],
            true,
        )
        .unwrap();
    let pid = child.id();
    assert!(job.contains(pid).unwrap());
    assert!(
        !root.path().join("pids.jsonl").exists(),
        "package code cannot run while suspended"
    );
    child.resume().unwrap();
    let processes = observers(root.path(), 2).await;
    let contract: Value =
        serde_json::from_slice(&std::fs::read(root.path().join("contract.json")).unwrap()).unwrap();
    assert_eq!(
        contract["value"], value,
        "exact Unicode environment and quote/backslash argument handling"
    );
    assert_eq!(
        std::fs::canonicalize(contract["cwd"].as_str().unwrap()).unwrap(),
        std::fs::canonicalize(&work).unwrap()
    );
    let pids: Vec<u32> = std::fs::read_to_string(root.path().join("pids.jsonl"))
        .unwrap()
        .lines()
        .map(|line| {
            serde_json::from_str::<Value>(line).unwrap()["pid"]
                .as_u64()
                .unwrap() as u32
        })
        .collect();
    eprintln!(
        "CreateProcess PID {pid}; payload records: {}",
        std::fs::read_to_string(root.path().join("pids.jsonl")).unwrap()
    );
    for _ in 0..30 {
        for pid in &pids {
            assert!(
                job.contains(*pid).unwrap(),
                "payload PID {pid} escaped the specified Job"
            );
        }
        assert!(processes.iter().all(|process| !process.exited().unwrap()));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    job.terminate().unwrap();
    all_exited(&processes).await;
    child.wait().unwrap();
    eprintln!(
        "Direct package {}: suspended -> assigned -> resumed; shell + child owned until Job termination",
        target.display()
    );
}
