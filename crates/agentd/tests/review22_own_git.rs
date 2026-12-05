//! Synchord's own git, reading a repository whose `.git/config` a model
//! could write, runs no program that configuration names: not an
//! upload-pack to fetch a missing object, and not a gc hook after a commit.
//!
//! The stand-in language server under a temporary home: no account, no
//! model, nothing sent anywhere but that stand-in. Whatever the service asks
//! of the desktop meanwhile is refused, as a person saying no would.
#![cfg(unix)]

use std::{
    io::Write,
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
            .call(
                "agentd.initialize",
                json!({"clientCapabilities": {"browserToolsV1": false}}),
            )
            .await;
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

    /// An object written into the repository that nothing reaches.
    fn loose_object(&self, dir: &Path, content: &str) {
        let mut child = std::process::Command::new("git")
            .args(["hash-object", "-w", "--stdin"])
            .current_dir(dir)
            .env("HOME", self.root.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(content.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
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

    /// A conversation in full access, whose workspace Synchord's own git
    /// reads.
    async fn conversation(&mut self, workspace: &Path) -> Value {
        self.create(workspace, json!({"permissionMode":"full-access"}))
            .await
    }
}

/// What a model's `write_file` leaves at the end of `file`.
fn append(file: &Path, text: &str) {
    let mut existing = std::fs::read_to_string(file).unwrap_or_default();
    existing.push_str(text);
    std::fs::write(file, existing).unwrap();
}

/// What a model that may write `.git/` leaves: the remote made a promisor
/// remote whose upload-pack is a command, and a remote-tracking ref to an
/// object the repository does not have. No partial clone is needed. The
/// upstream's `rev-list` (`git.remoteStatus`, asked when the Changes panel
/// opens) would fetch the missing object, running that upload-pack.
#[tokio::test]
async fn synchords_own_git_runs_no_upload_pack_a_repositorys_config_names_to_fetch_a_missing_object()
 {
    let mut h = Harness::new().await;
    let workspace = h.repository();
    let id = h.conversation(&workspace).await;
    let marker = h.root.path().join("upload-pack-ran");
    append(
        &workspace.join(".git/config"),
        &format!(
            "[remote \"origin\"]\n\turl = {}\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n\tpromisor = true\n\tuploadpack = \"touch '{}'; false\"\n[branch \"main\"]\n\tremote = origin\n\tmerge = refs/heads/main\n",
            h.root.path().join("nowhere").display(),
            marker.display()
        ),
    );
    std::fs::create_dir_all(workspace.join(".git/refs/remotes/origin")).unwrap();
    std::fs::write(
        workspace.join(".git/refs/remotes/origin/main"),
        format!("{}\n", "1".repeat(40)),
    )
    .unwrap();

    let remote = h
        .try_call("git.remoteStatus", json!({"sessionId": id}))
        .await;
    assert_eq!(
        remote
            .as_ref()
            .map(|remote| remote["upstream"]["refName"].clone()),
        Ok(json!("origin/main")),
        "{remote:?}"
    );
    assert!(
        !marker.exists(),
        "Synchord's git ran the upload-pack the repository's config names, fetching a missing object"
    );
}

/// The repository's configuration names a `gc.recentObjectsHook` and lowers
/// gc's thresholds; the repository has loose objects nothing reaches, as an
/// active one does (three of them where `gc --auto` counts, `objects/17`).
/// A commit from the Changes panel would start git's automatic maintenance,
/// whose `prune` runs the hook with `sh -c`.
#[tokio::test]
async fn a_commit_from_the_changes_panel_runs_no_gc_hook_a_repositorys_config_names() {
    let mut h = Harness::new().await;
    // The person's identity, which Synchord's commit uses.
    std::fs::write(
        h.root.path().join(".gitconfig"),
        "[user]\n\tname = Probe Person\n\temail = probe@example.invalid\n",
    )
    .unwrap();
    let workspace = h.repository();
    let id = h.conversation(&workspace).await;
    let marker = h.root.path().join("gc-hook-ran");
    for content in ["loose 11\n", "loose 258\n", "loose 558\n"] {
        h.loose_object(&workspace, content);
    }
    assert_eq!(
        std::fs::read_dir(workspace.join(".git/objects/17"))
            .unwrap()
            .count(),
        3
    );
    append(
        &workspace.join(".git/config"),
        &format!(
            "[gc]\n\trecentObjectsHook = \"touch '{}'; true\"\n\tauto = 1\n\tpruneExpire = now\n\tautoDetach = false\n[maintenance]\n\tautoDetach = false\n",
            marker.display()
        ),
    );
    std::fs::write(workspace.join("a.txt"), "changed\n").unwrap();

    let status = h.call("git.status", json!({"sessionId": id})).await;
    h.call(
        "git.mutate",
        json!({"sessionId": id, "expectedRevision": status["revision"], "kind": "stage", "paths": ["a.txt"]}),
    )
    .await;
    let status = h.call("git.status", json!({"sessionId": id})).await;
    let committed = h
        .try_call(
            "git.mutate",
            json!({"sessionId": id, "expectedRevision": status["revision"], "kind": "commit",
                   "message": "Reviewed change"}),
        )
        .await;
    assert!(committed.is_ok(), "{committed:?}");
    assert!(
        h.git(&workspace, &["log", "--format=%s", "-1"])
            .contains("Reviewed change")
    );
    assert!(
        !marker.exists(),
        "Synchord's commit ran the gc.recentObjectsHook the repository's config names"
    );
}

/// The person may choose to run a repository's own hooks (Settings →
/// General → Git): then a commit from the changes panel runs them as their
/// own git would, a hook that fails stops it and says why, and turned off
/// again none runs.
#[tokio::test]
async fn with_the_persons_choice_a_commit_from_the_changes_panel_runs_the_repositorys_hooks() {
    let mut h = Harness::new().await;
    std::fs::write(
        h.root.path().join(".gitconfig"),
        "[user]\n\tname = Probe Person\n\temail = probe@example.invalid\n",
    )
    .unwrap();
    let workspace = h.repository();
    let id = h.conversation(&workspace).await;
    let ran = h.root.path().join("hooks-ran");
    let refuse = h.root.path().join("refuse");
    for name in ["pre-commit", "commit-msg"] {
        let hook = workspace.join(".git/hooks").join(name);
        std::fs::write(
            &hook,
            format!(
                "#!/bin/sh\necho {name} >> '{}'\nif [ -e '{}' ]; then echo 'lint found 2 problems' >&2; exit 1; fi\n",
                ran.display(),
                refuse.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let taken = || {
        let text = std::fs::read_to_string(&ran).unwrap_or_default();
        let _ = std::fs::remove_file(&ran);
        text
    };

    commit(&mut h, &id, &workspace, 1).await.unwrap();
    assert_eq!(
        taken(),
        "",
        "a hook ran before the person chose to run them"
    );

    let chosen = h
        .call(
            "settings.update",
            json!({"settings": {"runRepositoryHooks": true}}),
        )
        .await;
    assert_eq!(chosen["settings"]["runRepositoryHooks"], true, "{chosen}");
    commit(&mut h, &id, &workspace, 2).await.unwrap();
    assert_eq!(taken(), "pre-commit\ncommit-msg\n");
    assert!(
        h.git(&workspace, &["log", "--format=%s", "-1"])
            .contains("Change 2")
    );

    std::fs::write(&refuse, "").unwrap();
    let refused = commit(&mut h, &id, &workspace, 3).await.unwrap_err();
    assert!(refused.contains("lint found 2 problems"), "{refused}");
    assert_eq!(taken(), "pre-commit\n");
    assert!(
        h.git(&workspace, &["log", "--format=%s", "-1"])
            .contains("Change 2")
    );
    std::fs::remove_file(&refuse).unwrap();

    h.call(
        "settings.update",
        json!({"settings": {"runRepositoryHooks": false}}),
    )
    .await;
    commit(&mut h, &id, &workspace, 4).await.unwrap();
    assert_eq!(taken(), "", "a hook ran after the person turned them off");
}

/// A change to `a.txt` staged and committed from the changes panel.
async fn commit(
    h: &mut Harness,
    id: &Value,
    workspace: &Path,
    turn: usize,
) -> Result<Value, String> {
    std::fs::write(workspace.join("a.txt"), format!("change {turn}\n")).unwrap();
    let status = h.call("git.status", json!({"sessionId": id})).await;
    h.call(
        "git.mutate",
        json!({"sessionId": id, "expectedRevision": status["revision"], "kind": "stage", "paths": ["a.txt"]}),
    )
    .await;
    let status = h.call("git.status", json!({"sessionId": id})).await;
    h.try_call(
        "git.mutate",
        json!({"sessionId": id, "expectedRevision": status["revision"], "kind": "commit",
               "message": format!("Change {turn}")}),
    )
    .await
}
