//! The start page's branch menu: a project's branches with the checkout that
//! has each, and its checkout switched before a conversation starts there.
//! Synthetic repositories and a fixture Codex only.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command as SyncCommand, Stdio},
    time::Duration,
};
use synchord_protocol::{RpcClient, RpcInbound, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

fn git(root: &Path, args: &[&str]) -> String {
    let output = SyncCommand::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{:?}: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

/// main, feature, and other -- the last checked out in a worktree beside it.
fn repository(root: &Path) -> std::path::PathBuf {
    let repo = root.join("repo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.name", "Branch Test"]);
    git(&repo, &["config", "user.email", "test@example.invalid"]);
    fs::write(repo.join("a"), "base\n").unwrap();
    git(&repo, &["add", "a"]);
    git(&repo, &["commit", "-m", "base"]);
    git(&repo, &["branch", "feature"]);
    git(&repo, &["branch", "other"]);
    let elsewhere = root.join("elsewhere");
    git(
        &repo,
        &["worktree", "add", elsewhere.to_str().unwrap(), "other"],
    );
    repo
}

struct Harness {
    child: Child,
    rpc: RpcClient,
}

impl Harness {
    async fn start(root: &Path) -> Self {
        let codex = root.join("codex");
        fs::write(&codex, include_str!("fixtures/run-codex.py")).unwrap();
        fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("HOME", root)
            .env("PATH", "/usr/bin:/bin")
            .env("SYNCHORD_STATE_DIR", root.join("state"))
            .env("SYNCHORD_CODEX_PATH", &codex)
            .env("SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS", "10000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let answers = rpc.clone();
        tokio::spawn(async move {
            while let Some(frame) = inbox.recv().await {
                if let RpcInbound::Request(request) = frame {
                    let _ = answers
                        .respond_error(request.id, -32601, "No desktop tools in this test")
                        .await;
                }
            }
        });
        let harness = Self { child, rpc };
        harness.ok("agentd.initialize", json!({})).await;
        harness
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(45), self.rpc.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} timed out"))
            .map_err(|error| error.to_string())
    }

    async fn ok(&self, method: &str, params: Value) -> Value {
        self.call(method, params)
            .await
            .unwrap_or_else(|error| panic!("{method}: {error}"))
    }

    async fn listing(&self, repo: &Path) -> Value {
        self.ok("git.worktree.list", json!({"workspacePath": repo}))
            .await
    }

    async fn switch(&self, repo: &Path, branch: &str) -> Result<Value, String> {
        let revision = self.listing(repo).await["repositoryRevision"].clone();
        self.call(
            "git.switchBranch",
            json!({"workspacePath": repo, "expectedRepositoryRevision": revision, "branch": branch}),
        )
        .await
    }

    async fn stop(mut self) {
        self.ok("agentd.shutdown", json!({})).await;
        timeout(Duration::from_secs(10), self.child.wait())
            .await
            .unwrap()
            .unwrap();
    }
}

fn branch<'a>(listing: &'a Value, name: &str) -> &'a Value {
    listing["branches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|candidate| candidate["name"] == name)
        .unwrap_or_else(|| panic!("no {name} in {listing}"))
}

#[tokio::test]
async fn the_branches_say_which_checkout_has_each_and_a_clean_one_switches() {
    let root = tempfile::tempdir().unwrap();
    let repo = repository(root.path());
    let elsewhere = root.path().join("elsewhere");
    let h = Harness::start(root.path()).await;

    let listing = h.listing(&repo).await;
    assert_eq!(branch(&listing, "main")["current"], true);
    assert_eq!(branch(&listing, "main")["checkedOutAt"], json!(repo));
    assert_eq!(branch(&listing, "feature")["current"], false);
    assert!(branch(&listing, "feature").get("checkedOutAt").is_none());
    assert_eq!(branch(&listing, "other")["current"], false);
    assert_eq!(branch(&listing, "other")["checkedOutAt"], json!(elsewhere));

    // Chosen from what was read: a folder changed since is read again.
    fs::write(repo.join("new.txt"), "untracked\n").unwrap();
    let stale = h
        .call(
            "git.switchBranch",
            json!({"workspacePath": repo, "expectedRepositoryRevision": listing["repositoryRevision"], "branch": "feature"}),
        )
        .await
        .unwrap_err();
    assert!(
        stale.contains("changed after its branches were read"),
        "{stale}"
    );
    // Another worktree's branch, and one that is not there.
    let other = h.switch(&repo, "other").await.unwrap_err();
    assert!(other.contains("checked out in another worktree"), "{other}");
    let missing = h.switch(&repo, "nowhere").await.unwrap_err();
    assert!(missing.contains("existing local branch"), "{missing}");
    // A tracked change stays where it is, on its branch.
    fs::write(repo.join("a"), "changed\n").unwrap();
    let dirty = h.switch(&repo, "feature").await.unwrap_err();
    assert!(dirty.contains("clean index"), "{dirty}");
    assert_eq!(git(&repo, &["symbolic-ref", "--short", "HEAD"]), "main");
    assert_eq!(fs::read_to_string(repo.join("a")).unwrap(), "changed\n");

    // Clean (an untracked file goes along), it switches.
    git(&repo, &["checkout", "--", "a"]);
    let switched = h.switch(&repo, "feature").await.unwrap();
    assert_eq!(switched["branch"], "feature");
    assert_eq!(git(&repo, &["symbolic-ref", "--short", "HEAD"]), "feature");
    let listing = h.listing(&repo).await;
    assert_eq!(listing["workspaceBranch"], "feature");
    assert_eq!(branch(&listing, "feature")["current"], true);
    assert_eq!(branch(&listing, "main")["current"], false);
    h.stop().await;
}

#[tokio::test]
async fn a_conversation_at_work_in_the_checkout_keeps_its_branch() {
    let root = tempfile::tempdir().unwrap();
    let repo = repository(root.path());
    let h = Harness::start(root.path()).await;
    let session = h
        .ok(
            "session.create",
            json!({"workspacePath": repo, "agent": "codex", "transport": "native"}),
        )
        .await["snapshot"]["sessionId"]
        .clone();
    h.ok(
        "session.setConfigOption",
        json!({"sessionId": session, "configId": "model", "value": "hold"}),
    )
    .await;
    let turn = h
        .ok(
            "turn.start",
            json!({"sessionId": session, "prompt": "Wait until interrupted"}),
        )
        .await["turnId"]
        .clone();

    let refused = h.switch(&repo, "feature").await.unwrap_err();
    assert!(refused.contains("at work in this folder"), "{refused}");
    assert_eq!(git(&repo, &["symbolic-ref", "--short", "HEAD"]), "main");

    // Once it has stopped, the folder is the person's to switch.
    h.ok("turn.cancel", json!({"sessionId": session, "turnId": turn}))
        .await;
    let mut switched = Err(String::new());
    for _ in 0..50 {
        switched = h.switch(&repo, "feature").await;
        if switched.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    switched.unwrap();
    assert_eq!(git(&repo, &["symbolic-ref", "--short", "HEAD"]), "feature");
    h.stop().await;
}
