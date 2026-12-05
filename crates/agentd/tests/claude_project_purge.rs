//! `agent.claudePurge.*` and a conversation that has left the folder.
//!
//! Claude Code files a conversation's transcript under the folder it began in.
//! After `/cd` (`session.changeDirectory`), or a move into a worktree
//! (`session.move`), Synchord lists the conversation under its new folder and
//! resumes it there, and the CLI keeps appending to the transcript under the old
//! one (measured with the real 2.1.329 CLI and a real service in an isolated
//! HOME: the review's `purge_after_cd.py` and `purge_after_move.py`). Purging the
//! old folder then deletes it: every check passes, since the transcript's first
//! line names the old folder and the conversation is not open.
//!
//! Stand-ins only. `purge` is answered as the real CLI answers it for a folder
//! with one project directory.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::process::{Child, Command};

const PURGE: &str = r#"
if len(sys.argv) > 1 and sys.argv[1] == 'purge':
    import shutil
    folder = sys.argv[-1]
    project = Path(os.environ['HOME']) / '.claude' / 'projects' / re.sub(r'[^A-Za-z0-9]', '-', folder)
    if not project.is_dir():
        print(f'No Claude Code project data found for {folder}.', file=sys.stderr)
        sys.exit(1)
    print(f'\nPurge plan for {folder}:\n\n  dir:    {project}\n           project transcripts (.jsonl) and memory/\n\n')
    print('Purging deletes data only on this computer, not anything stored by Anthropic.')
    if '--dry-run' in sys.argv:
        print('Dry run: 1 item(s) would be deleted.')
    elif (Path(os.environ['HOME']) / 'fail-purge').exists():
        print('EACCES: permission denied', file=sys.stderr)
        sys.exit(1)
    else:
        shutil.rmtree(project)
        print(f'Purged 1 item for {folder}.')
    sys.exit(0)

HOME = Path(os.environ['HOME'])"#;

struct Service {
    child: Child,
    rpc: RpcClient,
    _inbox: RpcInbox,
}

impl Service {
    fn start(root: &Path) -> Self {
        let claude = root.join("claude");
        let source = include_str!("fixtures/run-claude.py");
        assert!(source.contains("\nHOME = Path(os.environ['HOME'])"));
        std::fs::write(
            &claude,
            source.replacen("\nHOME = Path(os.environ['HOME'])", PURGE, 1),
        )
        .unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("HOME", root)
            .env("PATH", "/usr/bin:/bin")
            .env("SYNCHORD_STATE_DIR", root.join("state"))
            .env("SYNCHORD_CLAUDE_PATH", &claude)
            .env("SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS", "10000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        Self {
            child,
            rpc,
            _inbox: inbox,
        }
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        tokio::time::timeout(Duration::from_secs(45), self.rpc.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} timed out"))
            .map_err(|error| error.to_string())
    }

    async fn ok(&self, method: &str, params: Value) -> Value {
        self.call(method, params)
            .await
            .unwrap_or_else(|error| panic!("{method}: {error}"))
    }

    async fn stop(mut self) {
        let _ = self.call("agentd.shutdown", json!({})).await;
        let _ = tokio::time::timeout(Duration::from_secs(10), self.child.wait()).await;
    }
}

fn native(root: &Path, id: &Value) -> String {
    let state: Value =
        serde_json::from_slice(&std::fs::read(root.join("state/state.json")).unwrap()).unwrap();
    state["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["sessionId"] == *id)
        .unwrap()["nativeSessionId"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Claude Code's directory name for a folder: every character that is not an
/// ASCII letter or digit becomes `-`.
fn key(folder: &Path) -> String {
    folder
        .to_str()
        .unwrap()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

#[tokio::test]
async fn purging_a_folder_keeps_the_conversation_that_moved_out_of_it() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let source = root.join("source");
    let other = root.join("other");
    std::fs::create_dir(&source).unwrap();
    std::fs::create_dir(&other).unwrap();
    let service = Service::start(&root);
    let id = service
        .ok(
            "session.create",
            json!({"workspacePath": source, "agent": "claude", "transport": "native"}),
        )
        .await["snapshot"]["sessionId"]
        .clone();
    let turn = service
        .ok("turn.start", json!({"sessionId": id, "prompt": "hello"}))
        .await["turnId"]
        .clone();
    tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let view = service
                .ok("session.snapshot", json!({"sessionId": id}))
                .await;
            if view["turns"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["turnId"] == turn && row["status"] != "running")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the first turn ends");
    // What the real CLI has written by now: the transcript, under the folder
    // the conversation began in.
    let native = native(&root, &id);
    let project = root.join(".claude/projects").join(key(&source));
    std::fs::create_dir_all(&project).unwrap();
    // The real CLI keeps its register of open conversations from its first run.
    std::fs::create_dir_all(root.join(".claude/sessions")).unwrap();
    let transcript = project.join(format!("{native}.jsonl"));
    let line = |cwd: &Path| {
        format!(
            "{}\n",
            json!({"type": "user", "uuid": "u", "parentUuid": null, "cwd": cwd, "sessionId": native,
                "message": {"role": "user", "content": "hello"}})
        )
    };
    std::fs::write(&transcript, line(&source)).unwrap();

    let moved = service
        .ok(
            "session.changeDirectory",
            json!({"sessionId": id, "path": other, "addProject": true}),
        )
        .await;
    assert_eq!(moved["workspacePath"], json!(other));
    // Resumed from the new folder, the real CLI appends to the same file.
    std::fs::write(&transcript, line(&source) + &line(&other)).unwrap();
    assert_eq!(
        service
            .ok("session.snapshot", json!({"sessionId": id}))
            .await["workspacePath"],
        json!(other),
        "Synchord lists the conversation under the folder it moved to"
    );
    service.ok("session.close", json!({"sessionId": id})).await;

    let purge = match service
        .call(
            "agent.claudePurge.preview",
            json!({"workspacePath": source}),
        )
        .await
    {
        Ok(preview) => {
            service
                .call(
                    "agent.claudePurge.run",
                    json!({"workspacePath": source, "confirmation": preview["confirmation"],
                        "confirmed": true}),
                )
                .await
        }
        Err(refusal) => Err(refusal),
    };
    let kept = transcript.is_file();
    assert!(
        kept && purge.is_err(),
        "purging the folder a conversation left deleted the conversation that now works in another: {purge:?}"
    );
    let refusal = purge.unwrap_err();
    assert!(
        refusal.contains(other.to_str().unwrap()) && refusal.contains(id.as_str().unwrap()),
        "the refusal names the conversation and where it is now: {refusal}"
    );

    // Back in the folder it began in, the conversation is this folder's again.
    service
        .ok(
            "session.changeDirectory",
            json!({"sessionId": id, "path": source}),
        )
        .await;
    let preview = service
        .ok(
            "agent.claudePurge.preview",
            json!({"workspacePath": source}),
        )
        .await;
    service
        .ok(
            "agent.claudePurge.run",
            json!({"workspacePath": source, "confirmation": preview["confirmation"],
                "confirmed": true}),
        )
        .await;
    assert!(!transcript.exists());
    service.stop().await;
}

async fn finished_conversation(service: &Service, root: &Path, folder: &Path) -> (String, PathBuf) {
    let id = service
        .ok(
            "session.create",
            json!({"workspacePath": folder, "agent": "claude", "transport": "native"}),
        )
        .await["snapshot"]["sessionId"]
        .clone();
    let turn = service
        .ok("turn.start", json!({"sessionId": id, "prompt": "hello"}))
        .await["turnId"]
        .clone();
    tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let view = service
                .ok("session.snapshot", json!({"sessionId": id}))
                .await;
            if view["turns"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["turnId"] == turn && row["status"] != "running")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the turn ends");
    service.ok("session.close", json!({"sessionId": id})).await;
    let native = native(root, &id);
    let project = root.join(".claude/projects").join(key(folder));
    std::fs::create_dir_all(&project).unwrap();
    let transcript = project.join(format!("{native}.jsonl"));
    std::fs::write(
        &transcript,
        json!({"type": "user", "uuid": "u", "parentUuid": null, "cwd": folder, "sessionId": native,
            "message": {"role": "user", "content": "hello"}})
        .to_string()
            + "\n",
    )
    .unwrap();
    (native, transcript)
}

async fn purge(service: &Service, folder: &Path) -> Result<Value, String> {
    let preview = service
        .call(
            "agent.claudePurge.preview",
            json!({"workspacePath": folder}),
        )
        .await?;
    service
        .call(
            "agent.claudePurge.run",
            json!({"workspacePath": folder, "confirmation": preview["confirmation"],
                "confirmed": true}),
        )
        .await
}

/// The CLI's purge does not mind another Claude Code
/// holding a conversation of the project; Synchord reads the CLI's
/// register of open conversations first, and refuses when it cannot.
#[tokio::test]
async fn a_purge_reads_the_register_of_open_conversations_and_refuses_without_it() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let source = root.join("source");
    std::fs::create_dir(&source).unwrap();
    let service = Service::start(&root);
    let (native, transcript) = finished_conversation(&service, &root, &source).await;

    let unread = purge(&service, &source).await.unwrap_err();
    assert!(
        unread.contains("register of open conversations"),
        "{unread}"
    );
    assert!(transcript.is_file());

    // This test's process stands for a Claude Code in a terminal: it lives,
    // and the service is not its parent.
    let pid = std::process::id();
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let start = stat[stat.rfind(')').unwrap() + 1..]
        .split_whitespace()
        .nth(19)
        .unwrap()
        .to_owned();
    let register = root.join(".claude/sessions");
    std::fs::create_dir_all(&register).unwrap();
    let entry = register.join(format!("{pid}.json"));
    std::fs::write(
        &entry,
        json!({"pid": pid, "sessionId": native, "procStart": start, "entrypoint": "cli"})
            .to_string(),
    )
    .unwrap();
    let held = purge(&service, &source).await.unwrap_err();
    assert!(
        held.contains(&format!("open in a terminal (process {pid})")),
        "{held}"
    );
    assert!(transcript.is_file());

    std::fs::remove_file(&entry).unwrap();
    purge(&service, &source).await.unwrap();
    assert!(!transcript.exists());
    service.stop().await;
}

/// The preview names the Synchord conversations whose native record goes, and
/// after the purge they stay listed with their history, read-only, saying
/// why. A purge that did not happen leaves them as they were.
#[tokio::test]
async fn a_purge_names_the_conversations_it_ends_and_leaves_them_read_only() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let source = root.join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::create_dir_all(root.join(".claude/sessions")).unwrap();
    let service = Service::start(&root);
    let (native, transcript) = finished_conversation(&service, &root, &source).await;
    let state: Value =
        serde_json::from_slice(&std::fs::read(root.join("state/state.json")).unwrap()).unwrap();
    let id = state["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["nativeSessionId"] == native.as_str())
        .unwrap()["sessionId"]
        .clone();
    // One begun in the terminal goes too, though Synchord never ran it.
    let terminal = "550e8400-e29b-41d4-a716-446655440009";
    std::fs::write(
        transcript.with_file_name(format!("{terminal}.jsonl")),
        json!({"type": "user", "cwd": source, "sessionId": terminal}).to_string() + "\n",
    )
    .unwrap();

    let preview = service
        .ok(
            "agent.claudePurge.preview",
            json!({"workspacePath": source}),
        )
        .await;
    assert_eq!(preview["sessionCount"], json!(2), "{preview}");
    let listed = preview["conversations"].as_array().unwrap();
    assert_eq!(listed.len(), 1, "{preview}");
    assert_eq!(listed[0]["sessionId"], id);
    assert_eq!(listed[0]["workspacePath"], json!(source));
    assert!(listed[0]["title"].is_string());

    // A purge the CLI does not finish takes nothing away.
    std::fs::write(root.join("fail-purge"), "").unwrap();
    let failed = service
        .call(
            "agent.claudePurge.run",
            json!({"workspacePath": source, "confirmation": preview["confirmation"],
                "confirmed": true}),
        )
        .await;
    assert!(failed.is_err() && transcript.is_file(), "{failed:?}");
    let reopened = service.ok("session.open", json!({"sessionId": id})).await;
    assert!(
        reopened.get("unavailableReason").is_none(),
        "a purge that failed leaves the conversation as it was: {reopened}"
    );
    service.ok("session.close", json!({"sessionId": id})).await;
    std::fs::remove_file(root.join("fail-purge")).unwrap();

    purge(&service, &source).await.unwrap();
    assert!(!transcript.exists());
    let opened = service.ok("session.open", json!({"sessionId": id})).await;
    let reason = opened["unavailableReason"].as_str().unwrap_or_default();
    assert!(
        reason.contains("was purged") && reason.contains("read-only"),
        "{opened}"
    );
    assert_eq!(opened["snapshot"]["runtime"], "exited");
    assert_eq!(
        opened["snapshot"]["turns"].as_array().map(Vec::len),
        Some(1),
        "Synchord keeps its own record"
    );
    let replaced = service
        .call(
            "session.open",
            json!({"sessionId": id, "allowReplacement": true}),
        )
        .await
        .unwrap();
    assert!(
        replaced["unavailableReason"].is_string(),
        "a purged conversation is not replaced by a new one: {replaced}"
    );
    assert!(
        service
            .call("turn.start", json!({"sessionId": id, "prompt": "again"}))
            .await
            .is_err()
    );
    service.stop().await;
}

/// A folder deleted from disk keeps Claude Code's records of it; the real CLI
/// (2.1.329) purges them by the path as given. So does Synchord, which needs
/// it for a subfolder that a purge of its parent is refused for.
#[tokio::test]
async fn a_folder_no_longer_on_disk_is_purged() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let parent = root.join("parent");
    let gone = parent.join("gone");
    std::fs::create_dir_all(&gone).unwrap();
    std::fs::create_dir_all(root.join(".claude/sessions")).unwrap();
    let service = Service::start(&root);
    let (_, transcript) = finished_conversation(&service, &root, &gone).await;
    std::fs::remove_dir_all(&parent).unwrap();

    let preview = service
        .ok("agent.claudePurge.preview", json!({"workspacePath": gone}))
        .await;
    assert_eq!(preview["workspacePath"], json!(gone));
    assert_eq!(preview["conversations"].as_array().map(Vec::len), Some(1));
    purge(&service, &gone).await.unwrap();
    assert!(!transcript.exists());
    let relative = service
        .call(
            "agent.claudePurge.preview",
            json!({"workspacePath": "parent/gone"}),
        )
        .await;
    assert!(relative.is_err());
    service.stop().await;
}
