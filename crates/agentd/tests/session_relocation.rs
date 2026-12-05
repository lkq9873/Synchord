//! Same native identity, content-sensitive review and restart recovery. Synthetic peers only.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command as SyncCommand, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};
use synchord_protocol::{RpcClient, RpcInbound, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};
fn install(root: &Path, name: &str, source: &str) {
    let p = root.join(name);
    fs::write(&p, source).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
}
fn git(root: &Path, args: &[&str]) -> String {
    let o = SyncCommand::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{:?}: {}",
        args,
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap().trim().into()
}
fn repo(root: &Path) {
    fs::create_dir_all(root).unwrap();
    git(root, &["init"]);
    git(root, &["config", "user.name", "Move Test"]);
    git(root, &["config", "user.email", "test@example.invalid"]);
    fs::write(root.join("a"), "base\n").unwrap();
    git(root, &["add", "a"]);
    git(root, &["commit", "-m", "base"]);
}
struct Harness {
    child: Child,
    rpc: RpcClient,
    directory_changes: Arc<Mutex<Vec<Value>>>,
}
impl Harness {
    async fn start(root: &Path) -> Self {
        install(root,"codex",&include_str!("fixtures/run-codex.py").replace("    method, params = frame.get('method'), frame.get('params', {})", "    method, params = frame.get('method'), frame.get('params', {})\n    if method == 'thread/resume' and (root / 'deny-move-resume').exists():\n        send({'jsonrpc':'2.0','id':frame['id'],'error':{'code':-32000,'message':'fixture native resume unavailable'}})\n        continue"));
        install(root, "claude", include_str!("fixtures/run-claude.py"));
        for a in ["grok", "muse"] {
            install(
                root,
                a,
                &include_str!("fixtures/review-agents.py")
                    .replace("f'grok-{uuid.uuid4()}'", "str(uuid.uuid4())")
                    .replace("1.0.0-review-fixture", "1.4.24-review-fixture"),
            );
        }
        install(
            root,
            "antigravity-server",
            include_str!("fixtures/antigravity-server.py"),
        );
        fs::write(
            root.join("antigravity-server-user-status.json"),
            include_str!("fixtures/antigravity-server-user-status.json"),
        )
        .unwrap();
        fs::write(
            root.join("antigravity-server-quota-summary-recorded.json"),
            include_str!("fixtures/antigravity-server-quota-summary-recorded.json"),
        )
        .unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("HOME", root)
            .env("PATH", "/usr/bin:/bin")
            .env("SYNCHORD_STATE_DIR", root.join("state"))
            .env("SYNCHORD_CODEX_PATH", root.join("codex"))
            .env("SYNCHORD_CLAUDE_PATH", root.join("claude"))
            .env("SYNCHORD_GROK_PATH", root.join("grok"))
            .env("SYNCHORD_MUSE_PATH", root.join("muse"))
            .env(
                "SYNCHORD_ANTIGRAVITY_SERVER_PATH",
                root.join("antigravity-server"),
            )
            .env("SYNCHORD_FIXTURE_REVIEW", "1")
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
        let directory_changes = Arc::new(Mutex::new(Vec::new()));
        let changes = directory_changes.clone();
        tokio::spawn(async move {
            while let Some(frame) = inbox.recv().await {
                match frame {
                    RpcInbound::Request(r) => {
                        let _ = answers
                            .respond_error(r.id, -32601, "No desktop tools in relocation test")
                            .await;
                    }
                    RpcInbound::Notification(n) if n.method == "state.changed" => {
                        changes.lock().unwrap().push(n.params);
                    }
                    _ => {}
                }
            }
        });
        Self {
            child,
            rpc,
            directory_changes,
        }
    }
    async fn call(&self, m: &str, p: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(45), self.rpc.call(m, p))
            .await
            .unwrap_or_else(|_| panic!("{m} timed out"))
            .map_err(|e| e.to_string())
    }
    async fn ok(&self, m: &str, p: Value) -> Value {
        self.call(m, p).await.unwrap_or_else(|e| panic!("{m}: {e}"))
    }
    async fn stop(mut self) {
        self.ok("agentd.shutdown", json!({})).await;
        timeout(Duration::from_secs(10), self.child.wait())
            .await
            .unwrap()
            .unwrap();
    }
    async fn create(&self, repo: &Path, agent: &str) -> Value {
        self.ok("session.create",json!({"workspacePath":repo,"agent":agent,"transport":match agent{"grok"=>"acp","muse"=>"msp","antigravity"=>"antigravity_server",_=>"native"}})).await["snapshot"]["sessionId"].clone()
    }
    async fn worktree(&self, repo: &Path) -> Value {
        let list = self
            .ok("git.worktree.list", json!({"workspacePath":repo}))
            .await;
        self.ok("git.worktree.create",json!({"workspacePath":repo,"expectedRepositoryRevision":list["repositoryRevision"],"branch":"move-test"})).await["worktree"].clone()
    }
}
fn native(root: &Path, id: &Value) -> Value {
    let s: Value =
        serde_json::from_slice(&fs::read(root.join("state/state.json")).unwrap()).unwrap();
    s["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["sessionId"] == *id)
        .unwrap()["nativeSessionId"]
        .clone()
}
/// The move snapshots still kept: folders in the service's state, private refs in the repository.
fn recovery_left(root: &Path, repo: &Path) -> (usize, usize) {
    let folders = fs::read_dir(root.join("state/workspace-recovery"))
        .map(|entries| entries.count())
        .unwrap_or(0);
    let refs = git(repo, &["for-each-ref", "refs/synchord/recovery"])
        .lines()
        .count();
    (folders, refs)
}
fn encoded(path: &str) -> String {
    path.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

async fn wait_for_turn(h: &Harness, id: &Value, turn: &Value) {
    timeout(Duration::from_secs(12), async {
        loop {
            let view = h.ok("session.snapshot", json!({"sessionId":id})).await;
            if view["turns"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["turnId"] == *turn && row["status"] != "running")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn change_directory_refuses_busy_conversations_and_a_failed_bind_keeps_the_old_project() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let target = root.path().join("nested");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&target).unwrap();
    let h = Harness::start(root.path()).await;
    let id = h.create(&source, "codex").await;
    let move_to = json!({"sessionId":id,"path":target,"addProject":true});
    let invalid = h
        .call(
            "session.changeDirectory",
            json!({"sessionId":id,"path":"missing"}),
        )
        .await
        .unwrap_err();
    assert!(invalid.contains("Choose an existing folder"));
    let queued = h
        .ok("turn.enqueue", json!({"sessionId":id,"prompt":"queued"}))
        .await;
    assert!(
        h.call("session.changeDirectory", move_to.clone())
            .await
            .unwrap_err()
            .contains("queued messages")
    );
    h.ok(
        "turn.unqueue",
        json!({"sessionId":id,"queuedId":queued["queued"][0]["id"]}),
    )
    .await;
    let terminal = h
        .ok(
            "terminal.open",
            json!({"owner":{"type":"session","session_id":id},"cols":80,"rows":24,"profile":"sh"}),
        )
        .await;
    assert!(
        h.call("session.changeDirectory", move_to.clone())
            .await
            .unwrap_err()
            .contains("terminals")
    );
    h.ok(
        "terminal.close",
        json!({"terminalId":terminal["terminalId"]}),
    )
    .await;
    h.ok(
        "session.setConfigOption",
        json!({"sessionId":id,"configId":"model","value":"hold"}),
    )
    .await;
    let turn = h
        .ok("turn.start", json!({"sessionId":id,"prompt":"held"}))
        .await["turnId"]
        .clone();
    assert!(
        h.call("session.changeDirectory", move_to.clone())
            .await
            .unwrap_err()
            .contains("current work")
    );
    h.ok("turn.cancel", json!({"sessionId":id,"turnId":turn}))
        .await;
    wait_for_turn(&h, &id, &turn).await;
    fs::write(root.path().join("deny-directory-change"), "1").unwrap();
    assert!(
        h.call("session.changeDirectory", move_to)
            .await
            .unwrap_err()
            .contains("fixture refused")
    );
    let state = h.ok("state.snapshot", json!({})).await;
    assert_eq!(state["projects"].as_array().unwrap().len(), 1);
    assert_eq!(state["sessions"][0]["workspacePath"], json!(source));
    assert!(h.directory_changes.lock().unwrap().is_empty());
    assert_eq!(
        h.ok("session.snapshot", json!({"sessionId":id})).await["workspacePath"],
        json!(source)
    );
    h.stop().await;
}

#[tokio::test]
async fn change_directory_follows_the_project_and_retains_identity_after_restart() {
    for agent in ["codex", "claude", "grok", "muse", "antigravity"] {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let project = root.path().join("target project");
        let target = project.join("nested");
        fs::create_dir(&source).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(source.join("original"), "retain").unwrap();
        let h = Harness::start(root.path()).await;
        let id = h.create(&source, agent).await;
        let nid = native(root.path(), &id);
        let request = json!({"sessionId":id,"path":"../target project/nested"});
        if agent == "antigravity" {
            assert!(
                h.call("session.changeDirectory", request)
                    .await
                    .unwrap_err()
                    .contains("Antigravity cannot replace")
            );
            h.stop().await;
            continue;
        }
        let missing = h
            .call("session.changeDirectory", request.clone())
            .await
            .unwrap_err();
        assert!(missing.contains("-32055"), "{missing}");
        let project_id = if agent == "codex" {
            h.ok("project.add", json!({"workspacePath":project})).await["project"]["workspaceRoot"]
                .clone()
        } else {
            Value::Null
        };
        if agent == "grok" {
            let folder = root
                .path()
                .join(".grok/sessions")
                .join(encoded(source.to_str().unwrap()))
                .join(nid.as_str().unwrap());
            fs::create_dir_all(&folder).unwrap();
            fs::write(
                folder.join("summary.json"),
                json!({"info":{"id":nid,"cwd":source}}).to_string(),
            )
            .unwrap();
        }
        let extra = root.path().join("extra");
        if agent == "codex" {
            fs::create_dir(&extra).unwrap();
            h.ok(
                "session.directories.change",
                json!({"sessionId":id,"directory":extra}),
            )
            .await;
        }
        let before = h.ok("session.snapshot", json!({"sessionId":id})).await;
        for (name, action) in [
            ("cd", "change_directory"),
            ("pwd", "show_working_directory"),
        ] {
            assert!(
                before["commands"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|command| command["name"] == name && command["action"]["type"] == action),
                "{agent} /{name}"
            );
        }
        let mut request = request;
        request["addProject"] = json!(agent != "codex");
        let moved = h.ok("session.changeDirectory", request).await;
        assert_eq!(moved["workspacePath"], json!(target));
        assert_eq!(moved["projectAdded"], agent != "codex");
        assert_eq!(moved["projectId"], moved["workspaceRoot"]);
        if agent == "codex" {
            assert_eq!(moved["projectId"], project_id);
            assert_eq!(
                h.ok("session.directories.read", json!({"sessionId":id}))
                    .await["directories"],
                json!([extra])
            );
            let turn = h
                .ok(
                    "turn.start",
                    json!({"sessionId":id,"prompt":"EDIT here.txt :: new-cwd"}),
                )
                .await["turnId"]
                .clone();
            wait_for_turn(&h, &id, &turn).await;
            assert_eq!(
                fs::read_to_string(target.join("here.txt")).unwrap(),
                "new-cwd\n"
            );
        }
        timeout(Duration::from_secs(5), async {
            while !h.directory_changes.lock().unwrap().contains(&moved) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let live = h.ok("session.snapshot", json!({"sessionId":id})).await;
        assert_eq!(live["workspacePath"], json!(target));
        let state = h.ok("state.snapshot", json!({})).await;
        assert_eq!(state["sessions"][0]["projectId"], moved["projectId"]);
        assert_eq!(native(root.path(), &id), nid);
        assert_eq!(
            fs::read_to_string(source.join("original")).unwrap(),
            "retain"
        );
        h.stop().await;
        let h = Harness::start(root.path()).await;
        let reopened = h.ok("session.open", json!({"sessionId":id})).await;
        assert_eq!(reopened["nativeResumed"], true, "{agent}: {reopened}");
        assert_eq!(reopened["snapshot"]["workspacePath"], json!(target));
        assert_eq!(reopened["snapshot"]["workspaceRoot"], moved["projectId"]);
        assert_eq!(native(root.path(), &id), nid);
        h.stop().await;
    }
}
#[tokio::test]
async fn an_unused_codex_conversation_can_reopen_or_change_directory_without_its_thread() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let nested = source.join("nested");
    fs::create_dir_all(&nested).unwrap();
    let h = Harness::start(root.path()).await;
    let reopen = h.create(&source, "codex").await;
    let change_while_closed = h.create(&source, "codex").await;
    let used = h.create(&source, "codex").await;
    let turn = h
        .ok(
            "turn.start",
            json!({"sessionId":used,"prompt":"first turn"}),
        )
        .await;
    wait_for_turn(&h, &used, &turn["turnId"]).await;
    for id in [&reopen, &change_while_closed, &used] {
        h.ok(
            "session.changeDirectory",
            json!({"sessionId":id,"path":"nested"}),
        )
        .await;
    }
    let old_reopen_id = native(root.path(), &reopen);
    let old_dormant_id = native(root.path(), &change_while_closed);
    let used_id = native(root.path(), &used);
    h.stop().await;

    // The real Codex app-server has no saved thread to resume until a turn runs.
    fs::write(root.path().join("deny-move-resume"), "").unwrap();
    let h = Harness::start(root.path()).await;
    let opened = h.ok("session.open", json!({"sessionId":reopen})).await;
    assert_eq!(opened["nativeResumed"], false);
    assert_eq!(opened["snapshot"]["workspacePath"], json!(nested));
    assert_eq!(opened["snapshot"]["turns"], json!([]));
    assert_ne!(native(root.path(), &reopen), old_reopen_id);

    let moved = h
        .ok(
            "session.changeDirectory",
            json!({"sessionId":change_while_closed,"path":".."}),
        )
        .await;
    assert_eq!(moved["workspacePath"], json!(source));
    let rebound_id = native(root.path(), &change_while_closed);
    assert_ne!(rebound_id, old_dormant_id);

    let rejected = h
        .call("session.open", json!({"sessionId":used}))
        .await
        .unwrap_err();
    assert!(rejected.contains("native thread/resume"), "{rejected}");
    let rejected = h
        .call(
            "session.changeDirectory",
            json!({"sessionId":used,"path":".."}),
        )
        .await
        .unwrap_err();
    assert!(rejected.contains("Could not resume the same conversation"));
    assert_eq!(native(root.path(), &used), used_id);
    h.stop().await;

    fs::remove_file(root.path().join("deny-move-resume")).unwrap();
    let h = Harness::start(root.path()).await;
    let opened = h
        .ok("session.open", json!({"sessionId":change_while_closed}))
        .await;
    assert_eq!(opened["nativeResumed"], true);
    assert_eq!(opened["snapshot"]["workspacePath"], json!(source));
    assert_eq!(native(root.path(), &change_while_closed), rebound_id);
    h.stop().await;
}

#[tokio::test]
async fn five_agents_move_both_ways_keep_native_identity_and_rebind_after_service_restart() {
    for agent in ["codex", "claude", "grok", "muse", "antigravity"] {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("repo");
        repo(&source);
        let h = Harness::start(root.path()).await;
        let w = h.worktree(&source).await;
        let target = Path::new(w["workspacePath"].as_str().unwrap());
        let id = h.create(&source, agent).await;
        let nid = native(root.path(), &id);
        if agent == "grok" {
            let folder = root
                .path()
                .join(".grok/sessions")
                .join(encoded(source.to_str().unwrap()))
                .join(nid.as_str().unwrap());
            fs::create_dir_all(&folder).unwrap();
            fs::write(
                folder.join("summary.json"),
                serde_json::to_vec(&json!({"info":{"id":nid,"cwd":source}})).unwrap(),
            )
            .unwrap();
        }
        fs::write(source.join("a"), "staged\n").unwrap();
        git(&source, &["add", "a"]);
        fs::write(source.join("a"), "working\n").unwrap();
        fs::write(source.join("untracked"), "keep\n").unwrap();
        let p = json!({"sessionId":id,"targetPath":target});
        let preview = h.ok("session.move.preview", p.clone()).await;
        assert_eq!(preview["blockedReasons"], json!([]), "{agent}: {preview}");
        let mut request = p;
        request["expectedRevision"] = preview["revision"].clone();
        let moved = h.ok("session.move", request).await;
        assert_eq!(moved["phase"], "completed", "{agent}: {moved}");
        assert_eq!(native(root.path(), &id), nid);
        assert_eq!(git(&source, &["status", "--porcelain"]), "");
        assert_eq!(recovery_left(root.path(), &source), (0, 0), "{agent}");
        assert_eq!(git(target, &["show", ":a"]), "staged");
        assert_eq!(fs::read_to_string(target.join("a")).unwrap(), "working\n");
        assert_eq!(
            h.ok("session.snapshot", json!({"sessionId":id})).await["workspacePath"],
            json!(target)
        );
        h.stop().await;
        let h = Harness::start(root.path()).await;
        let opened = h
            .ok(
                "session.open",
                json!({"sessionId":id,"allowReplacement":false}),
            )
            .await;
        assert_eq!(opened["nativeResumed"], true, "{agent}: {opened}");
        let p = json!({"sessionId":id,"targetPath":source});
        let preview = h.ok("session.move.preview", p.clone()).await;
        let mut request = p;
        request["expectedRevision"] = preview["revision"].clone();
        let back = h.ok("session.move", request).await;
        assert_eq!(back["phase"], "completed", "{agent}: {back}");
        assert_eq!(native(root.path(), &id), nid);
        assert_eq!(recovery_left(root.path(), &source), (0, 0), "{agent}");
        assert_eq!(
            fs::read_to_string(source.join("untracked")).unwrap(),
            "keep\n"
        );
        h.stop().await;
    }
}
#[tokio::test]
async fn stale_bytes_and_dirty_destination_refuse_without_moving() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("repo");
    repo(&source);
    let h = Harness::start(root.path()).await;
    let w = h.worktree(&source).await;
    let target = w["workspacePath"].as_str().unwrap();
    let id = h.create(&source, "codex").await;
    fs::write(source.join("a"), "first\n").unwrap();
    let preview = h
        .ok(
            "session.move.preview",
            json!({"sessionId":id,"targetPath":target}),
        )
        .await;
    fs::write(source.join("a"), "later\n").unwrap();
    let refusal = h
        .call(
            "session.move",
            json!({"sessionId":id,"targetPath":target,"expectedRevision":preview["revision"]}),
        )
        .await
        .unwrap_err();
    assert!(refusal.contains("changed after review"));
    fs::write(Path::new(target).join("collision"), "keep").unwrap();
    let preview = h
        .ok(
            "session.move.preview",
            json!({"sessionId":id,"targetPath":target}),
        )
        .await;
    assert!(!preview["blockedReasons"].as_array().unwrap().is_empty());
    assert_eq!(fs::read_to_string(source.join("a")).unwrap(), "later\n");
    h.stop().await;
}

#[tokio::test]
async fn a_running_turn_requires_explicit_interrupt_and_old_terminals_are_closed() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("repo");
    repo(&source);
    let h = Harness::start(root.path()).await;
    let w = h.worktree(&source).await;
    let target = w["workspacePath"].as_str().unwrap();
    let id = h.create(&source, "codex").await;
    h.ok(
        "session.setConfigOption",
        json!({"sessionId":id,"configId":"model","value":"hold"}),
    )
    .await;
    let terminal = h
        .ok(
            "terminal.open",
            json!({"owner":{"type":"session","session_id":id},"cols":80,"rows":24,"profile":"sh"}),
        )
        .await;
    h.ok(
        "turn.start",
        json!({"sessionId":id,"prompt":"Wait until interrupted"}),
    )
    .await;
    let p = json!({"sessionId":id,"targetPath":target});
    let preview = h.ok("session.move.preview", p.clone()).await;
    assert_eq!(preview["requiresInterrupt"], true);
    let mut request = p;
    request["expectedRevision"] = preview["revision"].clone();
    assert!(
        h.call("session.move", request.clone())
            .await
            .unwrap_err()
            .contains("explicit interrupt")
    );
    request["interrupt"] = json!(true);
    let moved = h.ok("session.move", request).await;
    assert_eq!(moved["phase"], "completed", "{moved}");
    assert_eq!(moved["interrupted"], true);
    assert!(
        h.call(
            "terminal.write",
            json!({"terminalId":terminal["terminalId"],"data":"echo should-not-run\n"})
        )
        .await
        .is_err()
    );
    let snapshot = h.ok("session.snapshot", json!({"sessionId":id})).await;
    assert!(
        snapshot["turns"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["status"] != "running")
    );
    h.stop().await;
}

#[tokio::test]
async fn native_refusal_retains_transaction_and_restart_recovers_same_identity() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("repo");
    repo(&source);
    let h = Harness::start(root.path()).await;
    let w = h.worktree(&source).await;
    let target = w["workspacePath"].as_str().unwrap();
    let id = h.create(&source, "codex").await;
    let nid = native(root.path(), &id);
    fs::write(source.join("carried"), "survives restart\n").unwrap();
    let preview = h
        .ok(
            "session.move.preview",
            json!({"sessionId":id,"targetPath":target}),
        )
        .await;
    fs::write(root.path().join("deny-move-resume"), "").unwrap();
    let moved = h
        .ok(
            "session.move",
            json!({"sessionId":id,"targetPath":target,"expectedRevision":preview["revision"]}),
        )
        .await;
    assert_eq!(moved["phase"], "committed", "{moved}");
    assert_eq!(moved["requiresRecovery"], true);
    assert!(moved["error"].as_str().unwrap().contains("resume failed"));
    assert_eq!(native(root.path(), &id), nid);
    // A move that stopped keeps both snapshots and their refs for its recovery.
    assert_eq!(recovery_left(root.path(), &source), (2, 2));
    assert!(
        h.call(
            "session.open",
            json!({"sessionId":id,"allowReplacement":true})
        )
        .await
        .unwrap_err()
        .contains("recover")
    );
    assert!(
        h.call("session.delete", json!({"sessionId":id}))
            .await
            .unwrap_err()
            .contains("recover")
    );
    h.stop().await;
    fs::remove_file(root.path().join("deny-move-resume")).unwrap();
    let h = Harness::start(root.path()).await;
    let list = h.ok("session.move.list", json!({})).await;
    assert_eq!(list[0]["operationId"], moved["operationId"]);
    let recovered = h
        .ok(
            "session.move.recover",
            json!({"operationId":moved["operationId"]}),
        )
        .await;
    assert_eq!(recovered["phase"], "completed", "{recovered}");
    assert_eq!(native(root.path(), &id), nid);
    assert_eq!(
        fs::read_to_string(Path::new(target).join("carried")).unwrap(),
        "survives restart\n"
    );
    assert!(!source.join("carried").exists());
    assert_eq!(recovery_left(root.path(), &source), (0, 0));
    let finished = h.ok("session.move.list", json!({})).await;
    assert_eq!(finished[0]["phase"], "completed");
    let repeated = h
        .ok(
            "session.move.recover",
            json!({"operationId":moved["operationId"]}),
        )
        .await;
    assert_eq!(repeated["phase"], "completed");
    h.stop().await;
}

#[tokio::test]
async fn a_move_record_changed_while_synchord_runs_is_not_recovered() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("repo");
    repo(&source);
    let h = Harness::start(root.path()).await;
    let w = h.worktree(&source).await;
    let target = w["workspacePath"].as_str().unwrap().to_owned();
    let id = h.create(&source, "codex").await;
    fs::write(source.join("carried"), "moves\n").unwrap();
    let preview = h
        .ok(
            "session.move.preview",
            json!({"sessionId":id,"targetPath":target}),
        )
        .await;
    fs::write(root.path().join("deny-move-resume"), "").unwrap();
    let moved = h
        .ok(
            "session.move",
            json!({"sessionId":id,"targetPath":target,"expectedRevision":preview["revision"]}),
        )
        .await;
    assert_eq!(moved["requiresRecovery"], true, "{moved}");
    fs::remove_file(root.path().join("deny-move-resume")).unwrap();
    // Another program sends the move's snapshot somewhere else, as one not yet applied.
    let record = root.path().join(format!(
        "state/workspace-moves/{}.json",
        moved["operationId"].as_str().unwrap()
    ));
    let elsewhere = root.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let mut tx: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    tx["status"]["phase"] = json!("prepared");
    tx["status"]["sourcePath"] = json!(target);
    tx["status"]["targetPath"] = json!(elsewhere);
    fs::write(&record, serde_json::to_vec(&tx).unwrap()).unwrap();
    let refused = h
        .call(
            "session.move.recover",
            json!({"operationId":moved["operationId"]}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("changed outside Synchord"), "{refused}");
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    assert!(
        h.call(
            "session.move.release",
            json!({"operationId":moved["operationId"]}),
        )
        .await
        .unwrap_err()
        .contains("changed outside Synchord")
    );
    h.stop().await;
}

#[tokio::test]
async fn different_target_head_is_detached_without_adopting_or_losing_its_branch() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("repo");
    repo(&source);
    let h = Harness::start(root.path()).await;
    let w = h.worktree(&source).await;
    let target = Path::new(w["workspacePath"].as_str().unwrap());
    fs::write(target.join("target-only"), "keep on original branch\n").unwrap();
    git(target, &["add", "target-only"]);
    git(target, &["commit", "-m", "destination commit"]);
    let original = git(target, &["rev-parse", "HEAD"]);
    let id = h.create(&source, "codex").await;
    fs::write(source.join("a"), "carried\n").unwrap();
    let preview = h
        .ok(
            "session.move.preview",
            json!({"sessionId":id,"targetPath":target}),
        )
        .await;
    assert_eq!(preview["detachesTarget"], true);
    let moved = h
        .ok(
            "session.move",
            json!({"sessionId":id,"targetPath":target,"expectedRevision":preview["revision"]}),
        )
        .await;
    assert_eq!(moved["phase"], "completed", "{moved}");
    assert!(!target.join("target-only").exists());
    assert_eq!(
        git(target, &["rev-parse", "refs/heads/move-test"]),
        original
    );
    assert_eq!(git(target, &["rev-parse", "--abbrev-ref", "HEAD"]), "HEAD");
    h.stop().await;
}

#[tokio::test]
async fn archive_rpc_closes_workspace_terminal_preserves_chat_and_restore_reopens_same_thread() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("repo");
    repo_with_subfolder(&source);
    let h = Harness::start(root.path()).await;
    let w = h.worktree(&source).await;
    let target = w["workspacePath"].as_str().unwrap();
    let id = h.create(&source, "codex").await;
    let nid = native(root.path(), &id);
    let p = h
        .ok(
            "session.move.preview",
            json!({"sessionId":id,"targetPath":target}),
        )
        .await;
    let moved = h
        .ok(
            "session.move",
            json!({"sessionId":id,"targetPath":target,"expectedRevision":p["revision"]}),
        )
        .await;
    assert_eq!(moved["phase"], "completed");
    h.ok(
        "session.changeDirectory",
        json!({"sessionId":id,"path":"sub"}),
    )
    .await;
    h.ok("session.close", json!({"sessionId":id})).await;
    let nested = Path::new(target).join("sub");
    h.ok("project.add", json!({"workspacePath":nested})).await;
    let terminal=h.ok("terminal.open",json!({"owner":{"type":"workspace","workspace_path":nested},"cols":80,"rows":24,"profile":"sh"})).await;
    let preview = h
        .ok("git.worktree.archivePreview", json!({"id":w["id"]}))
        .await;
    let archived = h
        .ok(
            "git.worktree.archive",
            json!({"id":w["id"],"expectedRevision":preview["revision"]}),
        )
        .await;
    assert_eq!(archived["archived"], true);
    assert!(
        h.call(
            "terminal.write",
            json!({"terminalId":terminal["terminalId"],"data":"echo no\n"})
        )
        .await
        .is_err()
    );
    let recorded = h
        .ok("session.open", json!({"sessionId":id,"deferStart":true}))
        .await;
    assert!(
        recorded["unavailableReason"]
            .as_str()
            .unwrap()
            .contains("archived")
    );
    assert_eq!(native(root.path(), &id), nid);
    let restored = h
        .ok(
            "git.worktree.restore",
            json!({"id":w["id"],"expectedRevision":preview["revision"]}),
        )
        .await;
    assert_eq!(restored["id"], w["id"]);
    let opened = h
        .ok(
            "session.open",
            json!({"sessionId":id,"allowReplacement":false}),
        )
        .await;
    assert_eq!(opened["nativeResumed"], true);
    assert_eq!(opened["snapshot"]["workspacePath"], json!(nested));
    assert_eq!(native(root.path(), &id), nid);
    h.stop().await;
}

#[tokio::test]
async fn a_committed_move_retries_only_the_resume_and_can_be_released_where_it_stands() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("repo");
    repo_with_subfolder(&source);
    let h = Harness::start(root.path()).await;
    let w = h.worktree(&source).await;
    let target = w["workspacePath"].as_str().unwrap().to_owned();
    let id = h.create(&source, "codex").await;
    let nid = native(root.path(), &id);
    fs::write(source.join("carried"), "moves\n").unwrap();
    let preview = h
        .ok(
            "session.move.preview",
            json!({"sessionId":id,"targetPath":target}),
        )
        .await;
    // Only what the move changes in the destination, not every file of the snapshot.
    assert_eq!(preview["changedPaths"], json!(["carried"]), "{preview}");
    fs::write(root.path().join("deny-move-resume"), "").unwrap();
    let moved = h
        .ok(
            "session.move",
            json!({"sessionId":id,"targetPath":target,"expectedRevision":preview["revision"]}),
        )
        .await;
    assert_eq!(moved["phase"], "committed", "{moved}");
    assert_eq!(moved["requiresRecovery"], true);
    let refused = h
        .call(
            "session.create",
            json!({"workspacePath":Path::new(&target).join("sub"), "agent":"codex", "transport":"native"}),
        )
        .await
        .unwrap_err();
    assert!(
        refused.contains("is pending; recover it before using this workspace"),
        "{refused}"
    );
    // The person edits the moved file in their own editor: the files are
    // across, so recovery retries the resume and never the transfer.
    fs::write(Path::new(&target).join("carried"), "edited since\n").unwrap();
    let again = h
        .ok(
            "session.move.recover",
            json!({"operationId":moved["operationId"]}),
        )
        .await;
    assert_eq!(again["phase"], "committed", "{again}");
    assert!(
        again["error"].as_str().unwrap().contains("resume failed"),
        "{again}"
    );
    assert_eq!(
        fs::read_to_string(Path::new(&target).join("carried")).unwrap(),
        "edited since\n"
    );
    // A vendor that keeps refusing: the person ends the move where it stands.
    let released = h
        .ok(
            "session.move.release",
            json!({"operationId":moved["operationId"]}),
        )
        .await;
    assert_eq!(released["released"], true, "{released}");
    assert_eq!(released["requiresRecovery"], false);
    assert_eq!(released["phase"], "committed");
    assert_eq!(native(root.path(), &id), nid);
    let listed = h.ok("session.move.list", json!({})).await;
    assert_eq!(listed[0]["released"], true);
    // Released twice is the same answer; recovering a released move does nothing.
    let twice = h
        .ok(
            "session.move.release",
            json!({"operationId":moved["operationId"]}),
        )
        .await;
    assert_eq!(twice, released);
    let recovered = h
        .ok(
            "session.move.recover",
            json!({"operationId":moved["operationId"]}),
        )
        .await;
    assert_eq!(recovered["released"], true);
    // The folders and the conversation are no longer held: it opens from its record
    // where the move left it, and its files are as the person left them.
    let opened = h
        .ok(
            "session.open",
            json!({"sessionId":id,"allowReplacement":false,"deferStart":true}),
        )
        .await;
    assert_eq!(opened["snapshot"]["workspacePath"], target.as_str());
    assert!(!source.join("carried").exists());
    assert_eq!(
        fs::read_to_string(Path::new(&target).join("carried")).unwrap(),
        "edited since\n"
    );
    h.stop().await;
}

/// The project of each workspace folder in the service's state.
async fn project_folders(h: &Harness) -> Vec<String> {
    h.ok("state.snapshot", json!({})).await["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["workspacePath"].as_str().unwrap().to_owned())
        .collect()
}

/// Removes the one Synchord worktree of `repo`, as listed now.
async fn remove_worktree(h: &Harness, repo: &Path) {
    let list = h
        .ok("git.worktree.list", json!({"workspacePath":repo}))
        .await;
    let w = &list["worktrees"][0];
    let removed = h
        .ok(
            "git.worktree.remove",
            json!({"id":w["id"],"expectedRevision":w["revision"],"deleteBranch":true}),
        )
        .await;
    assert_eq!(removed["removed"], true, "{removed}");
}

// Seen in a release check: a conversation
// moved into a worktree gave its folder a project, which outlived the move
// back and the worktree's removal and came first as the start page's folder.
#[tokio::test]
async fn a_removed_worktree_leaves_no_project_behind_that_no_conversation_needs() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("repo");
    repo(&source);
    let h = Harness::start(root.path()).await;
    let w = h.worktree(&source).await;
    let target = w["workspacePath"].as_str().unwrap().to_owned();
    let id = h.create(&source, "codex").await;
    for to in [target.as_str(), source.to_str().unwrap()] {
        let p = json!({"sessionId":id,"targetPath":to});
        let preview = h.ok("session.move.preview", p.clone()).await;
        let mut request = p;
        request["expectedRevision"] = preview["revision"].clone();
        assert_eq!(h.ok("session.move", request).await["phase"], "completed");
    }
    assert!(project_folders(&h).await.contains(&target));
    remove_worktree(&h, &source).await;
    let folders = project_folders(&h).await;
    assert!(!folders.contains(&target), "{folders:?}");
    assert!(folders.contains(&source.to_str().unwrap().to_owned()));

    // A worktree a conversation still runs in keeps its project when removed.
    let w = h.worktree(&source).await;
    let target = w["workspacePath"].as_str().unwrap().to_owned();
    let p = json!({"sessionId":id,"targetPath":target});
    let preview = h.ok("session.move.preview", p.clone()).await;
    let mut request = p;
    request["expectedRevision"] = preview["revision"].clone();
    assert_eq!(h.ok("session.move", request).await["phase"], "completed");
    h.ok("session.close", json!({"sessionId":id})).await;
    remove_worktree(&h, &source).await;
    assert!(project_folders(&h).await.contains(&target));
    h.stop().await;
}

/// Asks to remove the one Synchord worktree of `repo`, as listed now.
async fn ask_to_remove_worktree(h: &Harness, repo: &Path) -> Result<Value, String> {
    let list = h
        .ok("git.worktree.list", json!({"workspacePath":repo}))
        .await;
    let w = &list["worktrees"][0];
    h.call(
        "git.worktree.remove",
        json!({"id":w["id"],"expectedRevision":w["revision"],"deleteBranch":true}),
    )
    .await
}

/// A repository with a tracked folder `sub`, so its worktrees have it too.
fn repo_with_subfolder(root: &Path) {
    repo(root);
    fs::create_dir(root.join("sub")).unwrap();
    fs::write(root.join("sub/b"), "b\n").unwrap();
    git(root, &["add", "sub/b"]);
    git(root, &["commit", "-m", "sub"]);
}

// A worktree is not removed while a live conversation
// runs in it. One that changed into a folder inside it still runs in it.
#[tokio::test]
async fn a_conversation_changed_into_a_folder_of_a_worktree_still_keeps_it_from_removal() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("repo");
    repo_with_subfolder(&source);
    let h = Harness::start(root.path()).await;
    let w = h.worktree(&source).await;
    let folder = Path::new(w["workspacePath"].as_str().unwrap()).to_owned();
    let id = h.create(&folder, "codex").await;
    let refused = ask_to_remove_worktree(&h, &source).await.unwrap_err();
    assert!(refused.contains("close every live session"), "{refused}");

    let moved = h
        .ok(
            "session.changeDirectory",
            json!({"sessionId":id,"path":"sub"}),
        )
        .await;
    assert_eq!(moved["workspacePath"], json!(folder.join("sub")));
    let list = h
        .ok("git.worktree.list", json!({"workspacePath":source}))
        .await;
    assert_eq!(list["worktrees"][0]["sessionIds"], json!([id]));
    let archive = h
        .ok("git.worktree.archivePreview", json!({"id":w["id"]}))
        .await;
    assert!(
        archive["blockedReasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason
                .as_str()
                .is_some_and(|text| text.contains("close every live conversation")))
    );
    let plan = h
        .ok("git.worktree.planIntegration", json!({"id":w["id"]}))
        .await;
    assert!(
        plan["blockedReasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason.as_str().is_some_and(
                |text| text.contains("close live sessions using the managed worktree")
            ))
    );
    let outcome = ask_to_remove_worktree(&h, &source).await;
    assert!(
        folder.join("sub").is_dir(),
        "the folder the live conversation runs in was removed: {outcome:?}"
    );
    assert!(
        outcome
            .as_ref()
            .is_err_and(|refused| refused.contains("close every live session")),
        "{outcome:?}"
    );
    h.stop().await;
}

// Two conversations' turns do not run in one folder at
// once ("use a separate Git worktree path"). A conversation that changed into
// a folder inside it works on the same checkout.
#[tokio::test]
async fn a_turn_in_a_folder_inside_a_workspace_waits_for_the_turn_running_in_that_workspace() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("repo");
    repo_with_subfolder(&source);
    let h = Harness::start(root.path()).await;
    let first = h.create(&source, "codex").await;
    let second = h.create(&source, "codex").await;
    h.ok(
        "session.setConfigOption",
        json!({"sessionId":first,"configId":"model","value":"hold"}),
    )
    .await;
    let held = h
        .ok("turn.start", json!({"sessionId":first,"prompt":"held"}))
        .await["turnId"]
        .clone();
    let refused = h
        .call("turn.start", json!({"sessionId":second,"prompt":"second"}))
        .await
        .unwrap_err();
    assert!(
        refused.contains("already running in this workspace"),
        "{refused}"
    );

    h.ok(
        "session.changeDirectory",
        json!({"sessionId":second,"path":"sub"}),
    )
    .await;
    let outcome = h
        .call("turn.start", json!({"sessionId":second,"prompt":"second"}))
        .await;
    assert!(
        outcome
            .as_ref()
            .is_err_and(|refused| refused.contains("already running in this workspace")),
        "{outcome:?}"
    );
    h.ok("turn.cancel", json!({"sessionId":first,"turnId":held}))
        .await;
    wait_for_turn(&h, &first, &held).await;
    h.stop().await;
}

// A worktree's conversation is listed under its project,
// not under the worktree's own folder. Changing into a folder of the same
// worktree leaves it where it is listed.
#[tokio::test]
async fn a_worktree_conversation_stays_listed_under_its_project_when_it_changes_folder() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("repo");
    repo_with_subfolder(&source);
    let h = Harness::start(root.path()).await;
    let project =
        h.ok("project.add", json!({"workspacePath":source})).await["project"]["workspaceRoot"]
            .clone();
    let section = h
        .ok("sidebar.createSection", json!({"name":"Pinned tasks"}))
        .await["section"]["id"]
        .clone();
    let w = h.worktree(&source).await;
    let folder = Path::new(w["workspacePath"].as_str().unwrap()).to_owned();
    let id = h
        .ok(
            "session.create",
            json!({"workspacePath":folder,"projectId":project,"sectionId":section,"agent":"codex","transport":"native"}),
        )
        .await["snapshot"]["sessionId"]
        .clone();
    let listed = |state: &Value| state["sessions"][0]["projectId"].clone();
    assert_eq!(listed(&h.ok("state.snapshot", json!({})).await), project);

    let moved = h
        .ok(
            "session.changeDirectory",
            json!({"sessionId":id,"path":"sub"}),
        )
        .await;
    assert_eq!(moved["workspacePath"], json!(folder.join("sub")));
    assert_eq!(moved["projectAdded"], false);
    assert_eq!(
        listed(&h.ok("state.snapshot", json!({})).await),
        project,
        "the conversation left its project for the worktree folder's own heading"
    );
    assert_eq!(moved["projectId"], project);
    let state = h.ok("state.snapshot", json!({})).await;
    assert_eq!(state["sessions"][0]["sectionId"], section);

    let elsewhere = root.path().join("another-project");
    fs::create_dir(&elsewhere).unwrap();
    let filed = h
        .ok("project.add", json!({"workspacePath":elsewhere}))
        .await["project"]["workspaceRoot"]
        .clone();
    h.ok(
        "session.update",
        json!({"sessionId":id, "projectId":filed, "sectionId":section}),
    )
    .await;
    let back = h
        .ok(
            "session.changeDirectory",
            json!({"sessionId":id, "path":".."}),
        )
        .await;
    assert_eq!(back["projectId"], filed);
    let state = h.ok("state.snapshot", json!({})).await;
    assert_eq!(state["sessions"][0]["sectionId"], section);
    assert_eq!(state["sessions"][0]["projectId"], filed);

    let arriving = h.create(&elsewhere, "codex").await;
    let cross = h
        .ok(
            "session.changeDirectory",
            json!({"sessionId":arriving, "path":folder.join("sub")}),
        )
        .await;
    assert_eq!(cross["projectId"], project);
    assert_ne!(cross["workspaceRoot"], project);
    assert_eq!(cross["projectAdded"], false);
    timeout(Duration::from_secs(5), async {
        while !h.directory_changes.lock().unwrap().contains(&cross) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    h.stop().await;
}

#[tokio::test]
async fn entering_a_worktree_of_an_unlisted_repository_adds_its_primary_project_with_consent() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("repo");
    repo_with_subfolder(&source);
    let elsewhere = root.path().join("another-project");
    fs::create_dir(&elsewhere).unwrap();
    let h = Harness::start(root.path()).await;
    let w = h.worktree(&source).await;
    let folder = Path::new(w["workspacePath"].as_str().unwrap()).join("sub");
    let id = h.create(&elsewhere, "codex").await;
    let refused = h
        .call(
            "session.changeDirectory",
            json!({"sessionId":id,"path":folder}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("-32055"), "{refused}");
    assert_eq!(project_folders(&h).await, [elsewhere.to_str().unwrap()]);

    let moved = h
        .ok(
            "session.changeDirectory",
            json!({"sessionId":id,"path":folder,"addProject":true}),
        )
        .await;
    let state = h.ok("state.snapshot", json!({})).await;
    let projects = state["projects"].as_array().unwrap();
    let primary = projects
        .iter()
        .find(|p| p["workspacePath"] == json!(source))
        .unwrap();
    assert_eq!(moved["workspacePath"], json!(folder));
    assert_eq!(moved["projectId"], primary["workspaceRoot"]);
    assert_eq!(moved["projectAdded"], true);
    assert_ne!(moved["projectId"], moved["workspaceRoot"]);
    h.stop().await;
}

// A directory change within an owned workspace leaves it projectless.
// Both cleanup paths preserve projects and conversations already in the folder.
#[tokio::test]
async fn a_project_added_inside_a_projectless_conversations_folder_outlives_that_conversation() {
    let root = tempfile::tempdir().unwrap();
    let h = Harness::start(root.path()).await;
    let first = h
        .ok(
            "session.create",
            json!({"projectless":true,"agent":"codex","transport":"native"}),
        )
        .await["snapshot"]
        .clone();
    let id = first["sessionId"].clone();
    let own = Path::new(first["workspacePath"].as_str().unwrap()).to_owned();
    // The Agent made an app in the conversation's folder; the person goes on in it.
    let app = own.join("my-app");
    fs::create_dir(&app).unwrap();
    let moved = h
        .ok(
            "session.changeDirectory",
            json!({"sessionId":id,"path":"my-app"}),
        )
        .await;
    assert_eq!(moved["projectAdded"], false);
    assert_eq!(moved["projectless"], true);
    assert_eq!(moved["workspaceRoot"], first["workspaceRoot"]);
    assert_eq!(moved["projectId"], first["workspaceRoot"]);
    assert_eq!(moved["workspacePath"], json!(app));
    let listed = app.to_str().unwrap().to_owned();
    let repeated = h
        .ok(
            "session.changeDirectory",
            json!({"sessionId":id,"path":".","addProject":true}),
        )
        .await;
    assert_eq!(repeated["projectAdded"], false);
    assert!(!project_folders(&h).await.contains(&listed));
    // Seed the project record a previous directory change could have made.
    h.ok("project.add", json!({"workspacePath":app})).await;
    // The project has another conversation and the person's work.
    let other = h.create(&app, "codex").await;
    fs::write(app.join("main.rs"), "fn main() {}\n").unwrap();
    h.ok("session.close", json!({"sessionId":id})).await;
    h.ok("session.delete", json!({"sessionId":id})).await;
    assert!(app.join("main.rs").is_file(), "gone with the conversation");
    h.stop().await;

    let h = Harness::start(root.path()).await;
    assert!(project_folders(&h).await.contains(&listed));
    let state = h.ok("state.snapshot", json!({})).await;
    assert_eq!(state["sessions"][0]["sessionId"], other);
    assert!(
        app.join("main.rs").is_file(),
        "the next start deleted a listed project's folder, with a conversation still in it"
    );
    h.ok("session.close", json!({"sessionId":other})).await;
    h.ok("session.delete", json!({"sessionId":other})).await;
    // An existing project record also protects its folder on an immediate delete.
    let last = h
        .ok(
            "session.create",
            json!({"projectless":true,"agent":"codex","transport":"native"}),
        )
        .await["snapshot"]["sessionId"]
        .clone();
    let into_legacy_project = h
        .ok(
            "session.changeDirectory",
            json!({"sessionId":last,"path":app,"addProject":true}),
        )
        .await;
    assert_eq!(into_legacy_project["projectless"], true);
    assert_eq!(into_legacy_project["projectAdded"], false);
    h.ok("session.close", json!({"sessionId":last})).await;
    h.ok("session.delete", json!({"sessionId":last})).await;
    assert!(
        app.join("main.rs").is_file(),
        "the project still owns its files"
    );
    h.stop().await;

    let h = Harness::start(root.path()).await;
    assert!(project_folders(&h).await.contains(&listed));
    assert!(
        app.join("main.rs").is_file(),
        "the idle project still owns its files"
    );
    h.stop().await;
}
