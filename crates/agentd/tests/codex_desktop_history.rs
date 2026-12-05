//! Foreign stores stay immutable; the native profile owns the copied fork.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::process::{Child, Command};
struct Harness {
    root: tempfile::TempDir,
    child: Child,
    rpc: RpcClient,
    _inbox: RpcInbox,
}
const ID: &str = "550e8400-e29b-41d4-a716-446655440001";
fn rollout(root: &Path, id: &str) -> std::path::PathBuf {
    let path = root
        .join("sessions/2026/10/01")
        .join(format!("rollout-2026-10-01T12-00-00-{id}.jsonl"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path,format!("{}\n{}\n",json!({"type":"session_meta","payload":{"id":id,"cwd":r"\\wsl.localhost\Ubuntu\home\example\project","cli_version":"0.162.0-alpha.2","originator":"Codex Desktop"}}),json!({"type":"event_msg","payload":{"type":"user_message","message":"Original desktop question"}}))).unwrap();
    path
}
impl Harness {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("codex");
        std::fs::write(&fixture, include_str!("fixtures/codex-desktop-history.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CODEX_PATH", fixture)
            .env("DESKTOP_TEST_ROOT", root.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        Self {
            root,
            child,
            rpc,
            _inbox: inbox,
        }
    }
    async fn call(&self, m: &str, p: Value) -> Value {
        tokio::time::timeout(Duration::from_secs(15), self.rpc.call(m, p))
            .await
            .unwrap()
            .unwrap()
    }
    async fn initialize(&self) -> Value {
        self.call("agentd.initialize",json!({"nativeHistoryLocations":[{"agent":"codex","sourceId":"desktop","directory":self.root.path().join("foreign")}]})).await
    }
    async fn stop(mut self) {
        self.call("agentd.shutdown", json!({})).await;
        self.child.wait().await.unwrap();
    }
}
fn identity() -> Value {
    json!({"agent":"codex","transport":"native","nativeSessionId":format!("desktop:{ID}")})
}
/// Codex's desktop app keeps a WSL project's conversations in WSL's own
/// catalog since its update of 2026-11-20: listed with the CLI's, where the
/// host names the Windows desktop store too, each still says it is the app's.
#[tokio::test]
async fn the_desktop_apps_threads_in_this_catalog_keep_saying_so() {
    let h = Harness::new();
    h.initialize().await;
    let list = h
        .call(
            "nativeHistory.list",
            json!({"agent":"codex","sourceId":"cli"}),
        )
        .await;
    let rows: Vec<(&str, &str)> = list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["title"].as_str().unwrap(),
                row["sourceId"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [("Asked in the app", "app"), ("Asked in a terminal", "cli")]
    );
    h.stop().await;
}

#[tokio::test]
async fn host_locations_are_additive_and_desktop_reads_copies_and_deletes_are_separate() {
    let h = Harness::new();
    let source = rollout(&h.root.path().join("foreign"), ID);
    let bytes = std::fs::read(&source).unwrap();
    std::fs::write(
        h.root.path().join("foreign/state_5.sqlite"),
        "Incompatible foreign database; do not initialize it",
    )
    .unwrap();
    let initialized = h.initialize().await;
    let offer = initialized["capabilities"]["nativeHistory"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["agent"] == "codex")
        .unwrap();
    assert_eq!(offer["sources"][1]["id"], "desktop");
    assert_eq!(offer["sources"][1]["copyToContinue"], true);
    assert!(offer["sources"][1].get("deletion").is_none());
    let list = h
        .call(
            "nativeHistory.list",
            json!({"agent":"codex","sourceId":"desktop"}),
        )
        .await;
    assert_eq!(list["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(list["sessions"][0]["sourceId"], "desktop");
    assert_eq!(list["sessions"][0]["title"], "Original desktop question");
    assert!(list["sessions"][0].get("workspacePath").is_none());
    assert!(
        list["sessions"][0]["sourceWorkspacePath"]
            .as_str()
            .unwrap()
            .contains("wsl.localhost")
    );
    assert!(!h.root.path().join("vendor-calls.jsonl").exists());
    let read = h
        .call("nativeHistory.read", json!({"identity":identity()}))
        .await;
    assert_eq!(read["historyComplete"], true);
    assert!(read.to_string().contains("Desktop original answer"));
    assert_eq!(read["session"]["identity"], identity());
    assert!(
        h.rpc
            .call("nativeHistory.continue", json!({"identity":identity()}))
            .await
            .is_err()
    );
    assert!(
        h.rpc
            .call("nativeHistory.import", json!({"identity":identity()}))
            .await
            .is_err()
    );
    let error = h
        .rpc
        .call(
            "nativeHistory.delete",
            json!({"identity":identity(),"nativeClientsClosed":true}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("exclusive ownership"));
    let workspace = h.root.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let params = json!({"identity":identity(),"workspacePath":workspace,"model":"fixture","reasoningEffort":"low"});
    let copy = h.call("nativeHistory.continue", params.clone()).await;
    assert_eq!(copy["copiedToContinue"], true);
    assert_eq!(copy["session"]["transport"], "native");
    assert_eq!(copy["session"]["nativeOrigin"], identity());
    assert_eq!(
        copy["session"]["workspacePath"],
        workspace.to_str().unwrap()
    );
    assert_eq!(std::fs::read(&source).unwrap(), bytes);
    let archived = h
        .root
        .path()
        .join(".codex/archived_sessions")
        .join(source.file_name().unwrap());
    assert_eq!(std::fs::read(archived).unwrap(), bytes);
    let duplicate = h.call("nativeHistory.continue", params).await;
    assert_eq!(duplicate["alreadyImported"], true);
    assert_eq!(
        duplicate["session"]["sessionId"],
        copy["session"]["sessionId"]
    );
    let listed = h
        .call(
            "nativeHistory.list",
            json!({"agent":"codex","sourceId":"desktop"}),
        )
        .await;
    assert_eq!(
        listed["sessions"][0]["importedSessionId"],
        copy["session"]["sessionId"]
    );
    let calls = std::fs::read_to_string(h.root.path().join("vendor-calls.jsonl")).unwrap();
    assert!(
        calls
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .all(|c| c["home"] != h.root.path().join("foreign").to_str().unwrap())
    );
    h.stop().await;
}
#[tokio::test]
async fn copying_never_replaces_or_archives_an_existing_predecessor() {
    let h = Harness::new();
    rollout(&h.root.path().join("foreign"), ID);
    let own = rollout(&h.root.path().join(".codex"), ID);
    let before = std::fs::read(&own).unwrap();
    h.initialize().await;
    let error = h
        .rpc
        .call(
            "nativeHistory.continue",
            json!({"identity":identity(),"workspacePath":h.root.path()}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("already exists"));
    assert_eq!(std::fs::read(own).unwrap(), before);
    assert!(!h.root.path().join("vendor-calls.jsonl").exists());
    h.stop().await;
}
#[tokio::test]
async fn source_and_search_cursors_are_bound_without_starting_a_writer() {
    let h = Harness::new();
    for i in 0..105 {
        rollout(
            &h.root.path().join("foreign"),
            &uuid::Uuid::from_u128(i + 1).to_string(),
        );
    }
    h.initialize().await;
    let page = h
        .call(
            "nativeHistory.list",
            json!({"agent":"codex","sourceId":"desktop"}),
        )
        .await;
    assert_eq!(page["sessions"].as_array().unwrap().len(), 100);
    let cursor = page["nextCursor"].clone();
    let last = h
        .call(
            "nativeHistory.list",
            json!({"agent":"codex","sourceId":"desktop","cursor":cursor}),
        )
        .await;
    assert_eq!(last["sessions"].as_array().unwrap().len(), 5);
    for p in [
        json!({"agent":"codex","sourceId":"cli","cursor":cursor}),
        json!({"agent":"codex","sourceId":"desktop","query":"changed","cursor":cursor}),
    ] {
        assert!(h.rpc.call("nativeHistory.list", p).await.is_err());
    }
    assert!(!h.root.path().join("vendor-calls.jsonl").exists());
    h.stop().await;
}

#[tokio::test]
async fn sqlite_only_history_previews_from_a_snapshot_and_never_fabricates_continuation() {
    let h = Harness::new();
    let foreign = h.root.path().join("foreign");
    std::fs::create_dir(&foreign).unwrap();
    let state = rusqlite::Connection::open(foreign.join("state_5.sqlite")).unwrap();
    state.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE threads(id TEXT,title TEXT,cwd TEXT,updated_at INTEGER,source TEXT,archived INTEGER);").unwrap();
    state.execute("INSERT INTO threads VALUES(?1,'Indexed desktop conversation','C:\\project',1790000000,'vscode',0)",[ID]).unwrap();
    let history = rusqlite::Connection::open(foreign.join("thread_history_1.sqlite")).unwrap();
    history.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE thread_turns(thread_id TEXT,turn_id TEXT,status TEXT); CREATE TABLE thread_items(thread_id TEXT,turn_id TEXT,item_json TEXT,rollout_ordinal INTEGER);").unwrap();
    history
        .execute(
            "INSERT INTO thread_turns VALUES(?1,'indexed-turn','completed')",
            [ID],
        )
        .unwrap();
    for (at,item) in [json!({"type":"userMessage","id":"q","content":[{"type":"text","text":"Indexed original question"}]}),json!({"type":"commandExecution","id":"cmd","command":"fixture-indexed-command","status":"completed","aggregatedOutput":"Indexed command result","exitCode":0}),json!({"type":"agentMessage","id":"a","text":"Indexed original answer"})].iter().enumerate() {
        history.execute("INSERT INTO thread_items VALUES(?1,'indexed-turn',?2,?3)",rusqlite::params![ID,item.to_string(),at as i64]).unwrap();
    }
    let files = [
        "state_5.sqlite",
        "state_5.sqlite-wal",
        "thread_history_1.sqlite",
        "thread_history_1.sqlite-wal",
    ];
    let before = files.map(|f| std::fs::read(foreign.join(f)).unwrap());
    h.initialize().await;
    let page = h
        .call(
            "nativeHistory.list",
            json!({"agent":"codex","sourceId":"desktop"}),
        )
        .await;
    assert_eq!(page["sessions"].as_array().unwrap().len(), 1);
    assert!(
        page["sessions"][0]["copyToContinueUnavailableReason"]
            .as_str()
            .unwrap()
            .contains("model context")
    );
    let read = h
        .call("nativeHistory.read", json!({"identity":identity()}))
        .await;
    assert_eq!(read["historyComplete"], true);
    assert!(read.to_string().contains("Indexed original answer"));
    assert!(read.to_string().contains("Indexed command result"));
    assert!(
        read["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n.as_str().unwrap().contains("cannot be copied"))
    );
    let error = h
        .rpc
        .call(
            "nativeHistory.continue",
            json!({"identity":identity(),"workspacePath":h.root.path()}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("model context"));
    for (f, bytes) in files.iter().zip(before) {
        assert_eq!(std::fs::read(foreign.join(f)).unwrap(), bytes)
    }
    assert!(!h.root.path().join("vendor-calls.jsonl").exists());
    assert_eq!(
        h.call("state.snapshot", json!({})).await["sessions"],
        json!([])
    );
    h.stop().await;
}

#[tokio::test]
async fn archived_desktop_rollouts_are_copied_as_new_active_conversations() {
    let h = Harness::new();
    let foreign = h.root.path().join("foreign");
    let source = rollout(&foreign, ID);
    let archive = foreign.join("archived_sessions");
    std::fs::create_dir(&archive).unwrap();
    let target = archive.join(source.file_name().unwrap());
    std::fs::rename(source, &target).unwrap();
    let before = std::fs::read(&target).unwrap();
    h.initialize().await;
    let page = h
        .call(
            "nativeHistory.list",
            json!({"agent":"codex","sourceId":"desktop"}),
        )
        .await;
    assert_eq!(page["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(page["sessions"][0]["archived"], true);
    let read = h
        .call("nativeHistory.read", json!({"identity":identity()}))
        .await;
    assert!(read.to_string().contains("Desktop original answer"));
    let copy=h.call("nativeHistory.continue",json!({"identity":identity(),"workspacePath":h.root.path(),"model":"fixture","reasoningEffort":"low"})).await;
    assert_eq!(copy["copiedToContinue"], true);
    assert_eq!(copy["session"]["archived"], false);
    assert_eq!(std::fs::read(target).unwrap(), before);
    h.stop().await;
}
