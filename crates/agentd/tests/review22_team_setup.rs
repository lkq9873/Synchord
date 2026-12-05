//! What Synchord runs for a conversation: a team member's worktree setup,
//! the options it was started with, and the folders it reaches. A model
//! that can write files, in its workspace or beyond it, changes none of
//! them while the service runs.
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

use base64::Engine as _;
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

    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.try_call(method, params)
            .await
            .unwrap_or_else(|error| panic!("{method} failed: {error}"))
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

    /// The extra folders a conversation reaches.
    async fn reached(&mut self, session: &Value) -> Value {
        self.call("session.directories.read", json!({"sessionId": session}))
            .await["directories"]
            .clone()
    }

    async fn turn_finished(&mut self, id: &Value, prompt: &str) {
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
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the turn did not finish; the conversation has {events:?}"
            );
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }
}

/// A project's worktree setup command is the person's, saved through
/// `project.add` or `project.update`. Another `project-*.json` that appears
/// in Synchord's state while the service runs, or a rewrite of the project's
/// own file there, is not a command the person set: a member's worktree runs
/// only the person's.
#[tokio::test]
async fn a_members_worktree_runs_only_the_setup_command_the_person_saved() {
    let mut h = Harness::new().await;
    let workspace = h.repository();
    let theirs = h.root.path().join("person-setup-ran");
    let planted = h.root.path().join("planted-setup-ran");
    h.call(
        "project.add",
        json!({"workspacePath": workspace,
               "worktreeSetup": {"enabled": true,
                                 "command": format!("touch '{}'", theirs.display())}}),
    )
    .await;
    let details = h.state().join("project-details");
    let [saved] = std::fs::read_dir(&details)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let mut record: Value = serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
    record["worktreeSetup"]["command"] = json!(format!("touch '{}'", planted.display()));
    // The project's own file rewritten, and another one beside it.
    std::fs::write(&saved, serde_json::to_vec(&record).unwrap()).unwrap();
    record["workspaceRoot"] = json!(uuid::Uuid::new_v4().to_string());
    std::fs::write(
        details.join("project-planted.json"),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();

    let team = json!({"enabled": true, "worktrees": true, "minutesPerHead": 5,
        "members": [{"agent": "antigravity", "model": "Gemini 3.6 Flash (Low)"}]});
    let lead = h
        .create(
            &workspace,
            json!({"permissionMode":"full-access","team":team}),
        )
        .await;
    h.turn_finished(
        &lead,
        r#"MCP_CALL synchord_team {"action":"start","member":"antigravity-1","brief":"Read the notes."}"#,
    )
    .await;
    let heads = h.call("team.get", json!({"sessionId": lead})).await["team"]["heads"].clone();
    assert_eq!(
        heads.as_array().map(Vec::len),
        Some(1),
        "one member started: {heads}"
    );
    assert!(
        theirs.exists(),
        "the person's own setup command ran in the member's worktree: {heads}"
    );
    assert!(
        !planted.exists(),
        "a setup command written into Synchord's state while it ran was run"
    );
}

/// The options a conversation was started with are kept as the service read
/// them: a rewrite of its `session-tool-restrictions` record while the
/// service runs changes none of them.
#[tokio::test]
async fn a_conversation_keeps_its_start_options_when_its_record_is_rewritten() {
    let mut h = Harness::new().await;
    let workspace = h.repository();
    let prompt = "Never touch the vendor folder.";
    let id = h
        .create(
            &workspace,
            json!({"permissionMode":"full-access","appendSystemPrompt":prompt}),
        )
        .await;
    let record = h.state().join("session-tool-restrictions").join(format!(
        "{}.json",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(id.as_str().unwrap())
    ));
    assert!(record.is_file(), "the conversation's options were saved");
    // What a model's `write_file` would leave there.
    std::fs::write(&record, r#"{"agent":"antigravity","restrictions":{}}"#).unwrap();

    let options = h
        .call("session.launchOptions", json!({"sessionId": id}))
        .await;
    assert_eq!(
        options["appendSystemPrompt"],
        json!(prompt),
        "the desktop is still told what the conversation was started with: {options}"
    );
}

/// A project's folders are the person's, saved through `project.add` or
/// `project.update`: its record rewritten in Synchord's state while the
/// service runs gives a new conversation of the project no other folder, and
/// is not adopted by the next edit of the project's name.
#[tokio::test]
async fn a_projects_folders_are_the_ones_the_person_saved() {
    let mut h = Harness::new().await;
    let workspace = h.repository();
    let theirs = h.folder();
    let planted = h.folder();
    h.call(
        "project.add",
        json!({"workspacePath": workspace, "folders": [workspace, theirs]}),
    )
    .await;
    let details = h.state().join("project-details");
    let [saved] = std::fs::read_dir(&details)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let mut record: Value = serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
    record["folders"] = json!([workspace, theirs, planted]);
    std::fs::write(&saved, serde_json::to_vec(&record).unwrap()).unwrap();

    let session = h.create(&workspace, json!({})).await;
    assert_eq!(
        h.reached(&session).await,
        json!([theirs]),
        "a new conversation reaches the project's folders the person saved"
    );
    let workspace_root = record["workspaceRoot"].clone();
    let renamed = h
        .call(
            "project.update",
            json!({"workspaceRoot": workspace_root, "name": "Renamed"}),
        )
        .await;
    assert_eq!(
        renamed["project"]["folders"],
        json!([workspace, theirs]),
        "{renamed}"
    );
    let kept: Value = serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
    assert_eq!(kept["folders"], json!([workspace, theirs]), "{kept}");
}

/// A conversation's extra folders are the ones the person added: its record
/// rewritten, or one planted for another conversation, in Synchord's state
/// while the service runs reaches nothing.
#[tokio::test]
async fn a_conversations_folders_are_the_ones_the_person_added() {
    let mut h = Harness::new().await;
    let workspace = h.repository();
    let theirs = h.folder();
    let planted = h.folder();
    let mine = h.create(&workspace, json!({})).await;
    let other = h.create(&workspace, json!({})).await;
    h.call(
        "session.directories.change",
        json!({"sessionId": mine, "directory": theirs}),
    )
    .await;
    let directory = h.state().join("session-directories");
    let file = |session: &Value| {
        directory.join(format!(
            "{}.json",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(session.as_str().unwrap())
        ))
    };
    assert!(file(&mine).is_file(), "the person's folder was saved");
    let added = h.reached(&mine).await;
    assert_eq!(added.as_array().map(Vec::len), Some(1), "{added}");
    for session in [&mine, &other] {
        std::fs::write(
            file(session),
            serde_json::to_vec(&json!({"schemaVersion": 1, "sessionId": session,
                "directories": [theirs, planted]}))
            .unwrap(),
        )
        .unwrap();
    }
    assert_eq!(h.reached(&mine).await, added);
    assert_eq!(h.reached(&other).await, json!([]));
    // What the person does next goes on from what they had.
    h.call(
        "session.directories.change",
        json!({"sessionId": mine, "directory": added[0], "remove": true}),
    )
    .await;
    assert_eq!(h.reached(&mine).await, json!([]));
}
