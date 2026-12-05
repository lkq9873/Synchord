//! Who History takes for "another Grok Build process".
//!
//! A conversation another Grok Build holds open is not deleted under it: the
//! vendor's delete from a second process loses its history and its later turns
//! (measured on 1.0.89). Two ways past that guard,
//! with stand-ins only -- the holder is a `sleep` with `events.jsonl` open, as
//! the `grok` TUI and `grok agent` keep it.
#![cfg(target_os = "linux")]
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::process::{Child, Command};

const SESSION: &str = "01a205fe-5029-75e0-9ee1-eb023362854e";

struct Service {
    child: Child,
    rpc: RpcClient,
    _inbox: RpcInbox,
}

impl Service {
    fn start(root: &Path, grok_home: Option<&Path>) -> Self {
        let fixture = root.join("grok-fixture");
        std::fs::write(&fixture, include_str!("fixtures/grok-native-history.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("HOME", root)
            .env("PATH", "/usr/bin:/bin")
            .env("SYNCHORD_STATE_DIR", root.join("state"))
            .env("SYNCHORD_GROK_PATH", &fixture)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        if let Some(home) = grok_home {
            command.env("GROK_HOME", home);
        }
        let mut child = command.spawn().unwrap();
        let (rpc, inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        Self {
            child,
            rpc,
            _inbox: inbox,
        }
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        tokio::time::timeout(Duration::from_secs(20), self.rpc.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} timed out"))
            .map_err(|error| error.to_string())
    }

    async fn stop(mut self) {
        let _ = self.call("agentd.shutdown", json!({})).await;
        let _ = tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

/// One conversation as Grok Build 1.0.89 leaves it on disk.
fn conversation(sessions: &Path, workspace: &Path) -> PathBuf {
    let directory = sessions.join("workspace").join(SESSION);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(
        directory.join("summary.json"),
        json!({
            "info": {"id": SESSION, "cwd": workspace},
            "generated_title": "Open in a terminal",
            "updated_at": "2026-11-23T01:20:19Z",
            "num_messages": 4,
            "num_chat_messages": 2
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        directory.join("updates.jsonl"),
        format!(
            "{}\n",
            json!({"timestamp": 1795396819, "method": "session/update", "params": {
                "sessionId": SESSION,
                "update": {"sessionUpdate": "user_message_chunk",
                    "content": {"type": "text", "text": "TURN_ONE"}, "_meta": {"promptIndex": 0}}
            }})
        ),
    )
    .unwrap();
    std::fs::write(directory.join("events.jsonl"), b"{}\n").unwrap();
    directory
}

/// The process, other than this test, that has `path` open.
fn holder_of(path: &Path) -> Option<u32> {
    let own = std::process::id();
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == own {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
            continue;
        };
        if fds
            .flatten()
            .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|target| target == path))
        {
            return Some(pid);
        }
    }
    None
}

fn parent_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = stat.get(stat.rfind(')')? + 1..)?;
    rest.split_whitespace().nth(1)?.parse().ok()
}

fn asked_grok_to_delete(root: &Path) -> bool {
    std::fs::read_to_string(root.join("calls.jsonl"))
        .unwrap_or_default()
        .contains("_x.ai/session/delete")
}

/// The person runs `grok` in a terminal of Synchord's own and leaves a
/// conversation open there. `linux_holders::holders` leaves out every process
/// below this service, and the service's terminals are below it: History shows
/// the conversation as free and deletes it under the TUI.
#[tokio::test]
async fn a_conversation_open_in_synchords_own_terminal_is_held_by_another_grok() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let workspace = root.join("grok-work");
    std::fs::create_dir_all(&workspace).unwrap();
    let directory = conversation(&root.join(".grok/sessions"), &workspace);
    let events = directory.join("events.jsonl");
    let service = Service::start(&root, None);
    service
        .call("project.add", json!({"workspacePath": workspace}))
        .await
        .expect("the folder becomes a project");
    let terminal = service
        .call(
            "terminal.open",
            json!({"owner": {"type": "workspace", "workspace_path": workspace},
                "cols": 80, "rows": 24, "profile": "sh"}),
        )
        .await
        .expect("a terminal of the service's own opens in the project");
    // What stands for the TUI: a child of the terminal's shell with the
    // conversation's `events.jsonl` open.
    service
        .call(
            "terminal.write",
            json!({"terminalId": terminal["terminalId"],
                "data": format!("sleep 60 3>>'{}' &\n", events.display())}),
        )
        .await
        .expect("the terminal takes the command");
    let holder = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(pid) = holder_of(&events) {
                break pid;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the command in the terminal holds the conversation open");
    let service_pid = service.child.id().unwrap();
    let mut ancestor = holder;
    let mut below_the_service = false;
    for _ in 0..8 {
        match parent_of(ancestor) {
            Some(parent) if parent == service_pid => {
                below_the_service = true;
                break;
            }
            Some(parent) if parent > 1 => ancestor = parent,
            _ => break,
        }
    }
    assert!(
        below_the_service,
        "the holder runs in the service's own terminal"
    );

    let identity = json!({"agent": "grok", "transport": "acp", "nativeSessionId": SESSION});
    let preview = service
        .call("nativeHistory.read", json!({"identity": identity}))
        .await;
    let deleted = service
        .call("nativeHistory.delete", json!({"identity": identity}))
        .await;
    let asked = asked_grok_to_delete(&root);
    let _ = std::process::Command::new("kill")
        .arg(holder.to_string())
        .status();
    let _ = service
        .call(
            "terminal.close",
            json!({"terminalId": terminal["terminalId"]}),
        )
        .await;
    service.stop().await;

    assert!(
        deleted.is_err() && !asked,
        "a conversation the person has open in Synchord's terminal was deleted under it: {deleted:?}"
    );
    assert_eq!(
        preview.expect("the disk preview")["session"]["busy"],
        true,
        "History shows the conversation as open elsewhere"
    );
}

/// Grok Build keeps its sessions under `$GROK_HOME/sessions` when that is set
/// (the lane's own measurements ran so), and Synchord's `/cd` for Grok Build
/// (`acp_session/relocation.rs`), its settings and its memory files all look
/// there. History's `sessions_root` looks under `HOME/.grok` only, so with
/// `GROK_HOME` set it sees no holder and deletes a conversation open elsewhere.
#[tokio::test]
async fn a_conversation_under_grok_home_open_elsewhere_is_not_deleted() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let workspace = root.join("grok-work");
    std::fs::create_dir_all(&workspace).unwrap();
    let grok_home = root.join("grok-home");
    let directory = conversation(&grok_home.join("sessions"), &workspace);
    let service = Service::start(&root, Some(&grok_home));
    // Held from this test's process: outside the service, as a `grok` in any
    // other terminal is.
    let held = std::fs::OpenOptions::new()
        .append(true)
        .open(directory.join("events.jsonl"))
        .unwrap();
    let identity = json!({"agent": "grok", "transport": "acp", "nativeSessionId": SESSION});
    let deleted = service
        .call("nativeHistory.delete", json!({"identity": identity}))
        .await;
    let asked = asked_grok_to_delete(&root);
    drop(held);
    service.stop().await;
    assert!(
        deleted.is_err() && !asked,
        "a conversation open in another Grok Build process was deleted: {deleted:?}"
    );
}

/// 2.x keeps a conversation's lease open while it is open, and the file stays
/// when it is closed (2.0.6): the process that has it open holds it, and the
/// file alone does not. The strict and minimal sandboxes keep their own.
#[tokio::test]
async fn a_2x_conversation_is_held_by_the_process_with_its_lease_open() {
    for store in ["agent-host", "daemon/run/strict"] {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join(".grok/sessions")).unwrap();
        std::fs::create_dir_all(root.join("grok-work")).unwrap();
        let leases = root.join(".grok").join(store).join("session-leases");
        std::fs::create_dir_all(&leases).unwrap();
        let lease = leases.join(format!("{SESSION}.lock"));
        std::fs::write(&lease, "1\n/a/daemon.sock\n").unwrap();
        let service = Service::start(&root, None);
        let identity = json!({"agent": "grok", "transport": "acp", "nativeSessionId": SESSION});
        let delete = || service.call("nativeHistory.delete", json!({"identity": identity}));

        let held = std::fs::OpenOptions::new()
            .append(true)
            .open(&lease)
            .unwrap();
        let refused = delete().await.expect_err("held, so not deleted");
        assert!(
            refused.contains(&format!("process {}", std::process::id())),
            "{store}: {refused}"
        );
        assert!(!asked_grok_to_delete(&root), "{store}");
        drop(held);

        delete().await.expect("nothing holds it any more");
        assert!(asked_grok_to_delete(&root), "{store}");
        assert!(lease.exists());
        service.stop().await;
    }
}

/// 2.0.6 refuses to load a conversation another process has open, and says
/// which process. History says so rather than "Invalid request".
#[tokio::test]
async fn a_2x_conversation_open_elsewhere_names_the_process_that_has_it() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("grok-work")).unwrap();
    std::fs::write(root.join("one-process"), "867871").unwrap();
    let service = Service::start(&root, None);
    let identity = json!({"agent": "grok", "transport": "acp", "nativeSessionId": "grok-native-1"});
    let refused = service
        .call("nativeHistory.read", json!({"identity": identity}))
        .await
        .expect_err("another process has it open");
    assert!(
        refused.contains("open in another Grok Build process (process 867871)"),
        "{refused}"
    );
    assert!(!refused.contains("Invalid request"), "{refused}");
    service.stop().await;
}

/// The process that has it open can be Synchord's: History shows Synchord's
/// own record then, as no other process may open the conversation.
#[tokio::test]
async fn a_2x_conversation_open_in_synchord_shows_its_own_record() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("grok-work")).unwrap();
    std::fs::write(root.join("one-process"), "").unwrap();
    let service = Service::start(&root, None);
    let identity = json!({"agent": "grok", "transport": "acp", "nativeSessionId": "grok-native-1"});
    let read = || service.call("nativeHistory.read", json!({"identity": identity}));
    let closed = read().await.expect("nothing has it open");
    let prompts = |read: &Value| -> Vec<String> {
        read["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["event"]["type"] == "turn_started")
            .map(|event| event["event"]["prompt"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(prompts(&closed), ["Explain the parser", "And the lexer?"]);

    let imported = service
        .call("nativeHistory.import", json!({"identity": identity}))
        .await
        .expect("the conversation is taken into Synchord");
    let session = imported["session"]["sessionId"].clone();
    service
        .call("session.open", json!({"sessionId": session}))
        .await
        .expect("and opened, in a process of its own");
    let holder = std::fs::read_to_string(root.join("one-process")).unwrap();
    assert!(!holder.is_empty(), "the open conversation holds it");

    let open = read().await.expect("read while it is open");
    assert_eq!(prompts(&open), ["Explain the parser", "And the lexer?"]);
    let notes = open["notes"].to_string();
    assert!(notes.contains("Synchord's own record"), "{notes}");
    assert_eq!(open["session"]["importedSessionId"], session);
    assert!(
        open["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|event| event["sessionId"] == "native-history-preview"),
        "a preview's id is no handle to the live conversation"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("one-process")).unwrap(),
        holder,
        "and the conversation stayed where it was open"
    );
    service.stop().await;
}

/// Opening a conversation that another process has open is not a failure to
/// recover it, which offers a new conversation in its place: the Agent's own
/// is still there. It is not replaced even when that was allowed.
#[tokio::test]
async fn a_2x_conversation_open_elsewhere_is_never_replaced() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("grok-work")).unwrap();
    std::fs::write(root.join("one-process"), "").unwrap();
    let service = Service::start(&root, None);
    let identity = json!({"agent": "grok", "transport": "acp", "nativeSessionId": "grok-native-1"});
    let imported = service
        .call("nativeHistory.import", json!({"identity": identity}))
        .await
        .expect("the conversation is taken into Synchord");
    let session = imported["session"]["sessionId"].clone();
    std::fs::write(root.join("one-process"), "867871").unwrap();
    for replace in [false, true] {
        let refused = service
            .call(
                "session.open",
                json!({"sessionId": session, "allowReplacement": replace}),
            )
            .await
            .expect_err("another process has it open");
        assert!(
            refused.contains("open in another Grok Build process (process 867871)"),
            "{refused}"
        );
        assert!(refused.contains("then open it here again"), "{refused}");
        assert!(!refused.contains("could not recover"), "{refused}");
    }
    let calls = std::fs::read_to_string(root.join("calls.jsonl")).unwrap();
    assert!(
        !calls.contains("session/new"),
        "it was never replaced: {calls}"
    );

    std::fs::write(root.join("one-process"), "").unwrap();
    let opened = service
        .call("session.open", json!({"sessionId": session}))
        .await
        .expect("once it is closed there, it opens");
    assert_eq!(opened["nativeResumed"], true, "{opened}");
    service.stop().await;
}

/// What an installer of 2.x leaves for `grok` to run.
fn install_2x(home: &Path) {
    let grok = home.join(".grok");
    for directory in ["bin", "downloads", "sessions"] {
        std::fs::create_dir_all(grok.join(directory)).unwrap();
    }
    let program = "agent-host-2.0.6-linux-x86_64";
    std::fs::write(grok.join("downloads").join(program), "").unwrap();
    std::os::unix::fs::symlink(
        format!("../downloads/{program}"),
        grok.join("bin/agent-host"),
    )
    .unwrap();
    std::os::unix::fs::symlink("agent-host", grok.join("bin/grok")).unwrap();
}

/// On 2.x a search is Grok Build's own for the conversations it keeps, beside
/// the one over 1.x's records. Nothing found while it makes its index is not
/// an answer, and where it does not answer that is said.
#[tokio::test]
async fn a_search_on_2x_covers_its_conversations_and_1xs() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let workspace = root.join("grok-work");
    std::fs::create_dir_all(&workspace).unwrap();
    conversation(&root.join(".grok/sessions"), &workspace);
    let service = Service::start(&root, None);
    let search = || async {
        let found = service
            .call(
                "nativeHistory.list",
                json!({"agent": "grok", "query": "terminal"}),
            )
            .await
            .expect("the search answers");
        let mut ids: Vec<String> = found["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                row["identity"]["nativeSessionId"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        ids.sort();
        (ids, found["notes"].to_string())
    };
    let (ids, _) = search().await;
    assert_eq!(ids, [SESSION], "1.x searches its records alone");
    assert!(!root.join("searched").exists());

    install_2x(&root);
    let (ids, notes) = search().await;
    assert_eq!(ids, [SESSION, "grok-native-1"]);
    assert!(!notes.contains("did not search"), "{notes}");
    assert_eq!(
        std::fs::read_to_string(root.join("searched")).unwrap(),
        "terminal"
    );

    std::fs::write(root.join("search-fails"), "").unwrap();
    let (ids, notes) = search().await;
    assert_eq!(ids, [SESSION]);
    assert!(
        notes.contains("did not search its own conversations"),
        "{notes}"
    );
    service.stop().await;
}

/// History reads a 2.x conversation in a process of its own, which may still
/// have it when the read is answered. That is no other Grok Build: called one,
/// the conversation could not be continued here.
#[tokio::test]
async fn reading_a_2x_conversation_does_not_hold_it_against_itself() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("grok-work")).unwrap();
    install_2x(&root);
    let store = root.join(".grok/agent-host");
    let record = store.join("sessions/grok-native-1");
    std::fs::create_dir_all(&record).unwrap();
    std::fs::write(
        record.join("meta.json"),
        json!({"sessionId": "grok-native-1", "workspacePaths": [root.join("grok-work")]})
            .to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(store.join("session-leases")).unwrap();
    let service = Service::start(&root, None);
    let identity = json!({"agent": "grok", "transport": "acp", "nativeSessionId": "grok-native-1"});
    let read = service
        .call("nativeHistory.read", json!({"identity": identity}))
        .await
        .expect("nothing else has it open");
    assert!(
        store.join("session-leases/grok-native-1.lock").exists(),
        "the reader had it"
    );
    assert_eq!(read["session"]["busy"], false, "{}", read["session"]);
    let notes = read["notes"].to_string();
    assert!(!notes.contains("another Grok Build process"), "{notes}");
    assert!(!notes.contains("does not lock"), "{notes}");
    service.stop().await;
}
