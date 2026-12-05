//! Production RPC on Linux and Windows, with a synthetic SQLite store and
//! vendors unavailable or owned stand-ins. No real profile, account or model.
use std::{path::PathBuf, process::Stdio, time::Duration};

use rusqlite::Connection;
use serde_json::{Value, json};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::process::{Child, Command};

fn identity() -> Value {
    json!({"agent":"antigravity","transport":"native","nativeSessionId":"synthetic-alpha"})
}

/// Each fixture row's conversation file, empty: History lists only a row
/// whose conversation exists, and an empty one still reads as
/// unavailable.
fn bodies(catalog: &std::path::Path) {
    let directory = catalog.parent().unwrap().join("conversations");
    std::fs::create_dir_all(&directory).unwrap();
    for id in ["synthetic-alpha", "synthetic-beta", "synthetic-unknown"] {
        std::fs::write(directory.join(format!("{id}.db")), b"").unwrap();
    }
}

fn store(h: &Harness) -> Connection {
    let path = h.database_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    bodies(&path);
    let writer = Connection::open(path).unwrap();
    writer
        .execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    writer
        .execute_batch(include_str!("fixtures/antigravity-native-history.sql"))
        .unwrap();
    let uris = json!([reqwest::Url::from_file_path(h.root.path())
        .unwrap()
        .as_str()]);
    writer.execute("UPDATE conversation_summaries SET workspace_uris=?1 WHERE conversation_id='synthetic-alpha'", [uris.to_string()]).unwrap();
    writer
}

fn transcript_store(h: &Harness) -> Connection {
    Connection::open(h.database_path()).unwrap().execute("UPDATE conversation_summaries SET step_count=6 WHERE conversation_id='synthetic-alpha'", []).unwrap();
    let directory = h.database_path().parent().unwrap().join("conversations");
    std::fs::create_dir_all(&directory).unwrap();
    let writer = Connection::open(directory.join("synthetic-alpha.db")).unwrap();
    writer
        .execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    writer
        .execute_batch(include_str!("fixtures/antigravity-native-transcript.sql"))
        .unwrap();
    writer
}

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    rpc: RpcClient,
    _inbox: RpcInbox,
}

impl Harness {
    fn start() -> Self {
        let root = tempfile::tempdir().unwrap();
        let (child, rpc, inbox) = Self::spawn(root.path());
        Self {
            root,
            child,
            rpc,
            _inbox: inbox,
        }
    }

    fn spawn(root: &std::path::Path) -> (Child, RpcClient, RpcInbox) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("HOME", root)
            .env("USERPROFILE", root)
            .env("SYNCHORD_STATE_DIR", root.join("state"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        if let Some(system_root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", system_root);
        }
        for name in ["CODEX", "CLAUDE", "GROK", "MUSE", "ANTIGRAVITY"] {
            command.env(format!("SYNCHORD_{name}_PATH"), root.join("missing-vendor"));
        }
        let mut child = command.spawn().unwrap();
        let (rpc, inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        (child, rpc, inbox)
    }

    async fn restart(&mut self) {
        self.call("agentd.shutdown", json!({})).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), self.child.wait())
            .await
            .unwrap()
            .unwrap();
        (self.child, self.rpc, self._inbox) = Self::spawn(self.root.path());
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        tokio::time::timeout(Duration::from_secs(10), self.rpc.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("agentd did not answer {method}"))
            .map_err(|error| error.to_string())
    }

    fn database_path(&self) -> PathBuf {
        self.root
            .path()
            .join(".gemini/antigravity-cli/conversation_summaries.db")
    }

    async fn stop(mut self) {
        self.call("agentd.shutdown", json!({})).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(5), self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
}

#[tokio::test]
async fn catalog_and_search_are_passive_and_missing_transcripts_are_explicit() {
    let h = Harness::start();
    let path = h.database_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // The credential is a deliberate trap; each conversation file is empty.
    std::fs::create_dir(path.parent().unwrap().join("antigravity-oauth-token")).unwrap();
    bodies(&path);
    let writer = Connection::open(&path).unwrap();
    writer
        .execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    writer
        .execute_batch(include_str!("fixtures/antigravity-native-history.sql"))
        .unwrap();
    let before_db = std::fs::read(&path).unwrap();
    let before_wal = std::fs::read(path.with_extension("db-wal")).unwrap();
    let initialized = h
        .call("agentd.initialize", json!({"protocolVersion":1}))
        .await
        .unwrap();
    assert!(
        initialized["capabilities"]["nativeHistoryAgents"]
            .as_array()
            .unwrap()
            .contains(&json!("antigravity"))
    );
    // What the desktop shows is what the service says it offers, and the
    // refusals below agree with it.
    let offers = initialized["capabilities"]["nativeHistory"]
        .as_array()
        .unwrap();
    let offer = |agent| offers.iter().find(|offer| offer["agent"] == agent).unwrap();
    let antigravity = offer("antigravity");
    assert_eq!(antigravity["copyToContinue"], true);
    assert_eq!(antigravity["importReadOnly"], true);
    assert_eq!(antigravity["resume"], false);
    assert_eq!(antigravity["search"], true);
    assert_eq!(antigravity["preview"], true);
    assert!(antigravity.get("deletion").is_none());
    assert!(
        antigravity["deletionUnavailableReason"]
            .as_str()
            .unwrap()
            .contains("native writer")
    );
    let codex = offer("codex");
    assert_eq!(codex["search"], true);
    assert_eq!(codex["preview"], true);
    assert_eq!(codex["resume"], true);
    assert_eq!(codex["deletion"]["operation"], "delete");
    assert_eq!(codex["deletion"]["reversible"], false);
    assert_eq!(codex["deletion"]["requiresNativeClientsClosed"], false);
    assert_eq!(
        offer("claude")["deletion"]["requiresNativeClientsClosed"],
        true
    );
    assert_eq!(offer("grok")["deletion"]["operation"], "delete");
    // The service refuses an open Codex or Claude Code holder, and deletes
    // Grok Build's through it: the offer says which the interface closes.
    assert_eq!(codex["deletion"]["requiresClosedHere"], true);
    assert_eq!(offer("claude")["deletion"]["requiresClosedHere"], true);
    assert_eq!(offer("grok")["deletion"]["requiresClosedHere"], false);
    assert_eq!(offer("muse")["deletion"]["operation"], "delete");
    assert_eq!(offer("muse")["deletion"]["reversible"], false);
    assert_eq!(offer("muse")["deletion"]["requiresClosedHere"], true);
    assert_eq!(
        offer("muse")["deletion"]["requiresNativeClientsClosed"],
        false
    );
    let state = h.call("state.snapshot", json!({})).await.unwrap();
    let listed = h
        .call("nativeHistory.list", json!({"agent":"antigravity"}))
        .await
        .unwrap();
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 3);
    let found = h
        .call(
            "nativeHistory.list",
            json!({"agent":"antigravity","query":"HIDDEN NEEDLE"}),
        )
        .await
        .unwrap();
    assert_eq!(found["sessions"].as_array().unwrap().len(), 1);
    let identity =
        json!({"agent":"antigravity","transport":"native","nativeSessionId":"synthetic-alpha"});
    assert_eq!(found["sessions"][0]["identity"], identity);
    let read = h
        .call("nativeHistory.read", json!({"identity":identity}))
        .await
        .unwrap();
    assert_eq!(read["historyComplete"], false);
    assert_eq!(read["events"], json!([]));
    let error = h
        .call("nativeHistory.import", json!({"identity":identity}))
        .await
        .unwrap_err();
    assert!(error.contains("did not report its workspace"), "{error}");
    for method in ["nativeHistory.read", "nativeHistory.import"] {
        let wrong_transport = h.call(method, json!({"identity":{"agent":"antigravity","transport":"acp","nativeSessionId":"synthetic-alpha"}})).await.unwrap_err();
        assert!(wrong_transport.contains("transport"), "{wrong_transport}");
    }
    // All five Agents now offer search. An empty Claude Code store is a
    // passive empty result, not an unsupported-query error.
    let claude = h
        .call(
            "nativeHistory.list",
            json!({"agent":"claude","query":"needle"}),
        )
        .await
        .unwrap();
    assert_eq!(claude["sessions"], json!([]));
    assert_eq!(h.call("state.snapshot", json!({})).await.unwrap(), state);
    assert_eq!(std::fs::read(&path).unwrap(), before_db);
    assert_eq!(
        std::fs::read(path.with_extension("db-wal")).unwrap(),
        before_wal
    );
    // Reading wrote nothing beside the three conversation files.
    assert_eq!(
        std::fs::read_dir(path.parent().unwrap().join("conversations"))
            .unwrap()
            .count(),
        3
    );
    drop(writer);
    h.stop().await;
}

#[tokio::test]
async fn absent_store_is_empty_but_corrupt_store_and_bad_cursors_are_errors() {
    let h = Harness::start();
    let empty = h
        .call("nativeHistory.list", json!({"agent":"antigravity"}))
        .await
        .unwrap();
    assert_eq!(empty, json!({"sessions":[]}));
    let path = h.database_path();
    assert!(!path.parent().unwrap().exists());
    let error = h
        .call(
            "nativeHistory.list",
            json!({"agent":"antigravity","cursor":"offset:50"}),
        )
        .await
        .unwrap_err();
    assert!(
        error.contains("Invalid Antigravity history cursor"),
        "{error}"
    );
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"a corrupt database").unwrap();
    let error = h
        .call("nativeHistory.list", json!({"agent":"antigravity"}))
        .await
        .unwrap_err();
    assert!(
        error.contains("Could not read Antigravity history"),
        "{error}"
    );
    h.stop().await;
}

#[tokio::test]
async fn read_only_import_keeps_one_origin_across_restart_without_fabricating_history() {
    let mut h = Harness::start();
    let writer = store(&h);
    let path = h.database_path();
    // C2 also leaves credential and conversation directories alone.
    std::fs::create_dir(path.parent().unwrap().join("antigravity-oauth-token")).unwrap();
    std::fs::create_dir_all(path.parent().unwrap().join("conversations")).unwrap();
    let before_db = std::fs::read(&path).unwrap();
    let before_wal = std::fs::read(path.with_extension("db-wal")).unwrap();
    let params = json!({"identity": identity()});
    let (first, second) = tokio::join!(
        h.call("nativeHistory.import", params.clone()),
        h.call("nativeHistory.import", params.clone())
    );
    let first = first.unwrap();
    let second = second.unwrap();
    assert_eq!(
        first["session"]["sessionId"],
        second["session"]["sessionId"]
    );
    assert_ne!(first["alreadyImported"], second["alreadyImported"]);
    assert_eq!(first["session"]["nativeOrigin"], identity());
    assert_eq!(first["session"]["transport"], "native");
    assert_eq!(first["session"]["workspacePath"], json!(h.root.path()));
    let id = &first["session"]["sessionId"];
    let unopened = h
        .call("session.open", json!({"sessionId": id,"deferStart":true}))
        .await
        .unwrap();
    assert_eq!(unopened["nativeResumed"], false);
    assert_eq!(unopened["snapshot"]["transport"], "native");
    assert!(
        unopened["unavailableReason"]
            .as_str()
            .unwrap()
            .contains("retired")
    );
    assert_eq!(unopened["snapshot"]["turns"], json!([]));
    assert!(
        h.call("session.events", json!({"sessionId":id,"afterSeq":0}))
            .await
            .unwrap()["events"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    h.restart().await;
    let again = h.call("nativeHistory.import", params).await.unwrap();
    assert_eq!(again["alreadyImported"], true);
    assert_eq!(again["session"]["sessionId"], *id);
    assert_eq!(again["session"]["nativeOrigin"], identity());
    let listed = h
        .call(
            "nativeHistory.list",
            json!({"agent":"antigravity","query":"synthetic-alpha"}),
        )
        .await
        .unwrap();
    assert_eq!(listed["sessions"][0]["importedSessionId"], *id);
    assert_eq!(
        h.call("nativeHistory.read", json!({"identity":identity()}))
            .await
            .unwrap()["historyComplete"],
        false
    );
    let saved = h.call("state.snapshot", json!({})).await.unwrap();
    assert_eq!(saved["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(saved["projects"].as_array().unwrap().len(), 1);
    assert_eq!(std::fs::read(&path).unwrap(), before_db);
    assert_eq!(
        std::fs::read(path.with_extension("db-wal")).unwrap(),
        before_wal
    );
    drop(writer);
    h.stop().await;
}

#[tokio::test]
async fn read_only_import_rechecks_activity_identity_and_workspace_instead_of_trusting_the_list() {
    let h = Harness::start();
    let writer = store(&h);
    let before = h.call("state.snapshot", json!({})).await.unwrap();
    let listed = h
        .call(
            "nativeHistory.list",
            json!({"agent":"antigravity","query":"synthetic-alpha"}),
        )
        .await
        .unwrap();
    assert_eq!(listed["sessions"][0]["busy"], false);
    for update in [
        "not_fully_idle=1",
        "not_fully_idle=0, status='CASCADE_RUN_STATUS_RUNNING'",
        "status='UNKNOWN_STATUS'",
    ] {
        writer.execute(&format!("UPDATE conversation_summaries SET {update} WHERE conversation_id='synthetic-alpha'"), []).unwrap();
        let error = h
            .call("nativeHistory.import", json!({"identity":identity()}))
            .await
            .unwrap_err();
        assert!(error.contains("active turn or pending request"), "{error}");
        assert_eq!(h.call("state.snapshot", json!({})).await.unwrap(), before);
    }
    writer.execute_batch("UPDATE conversation_summaries SET status='CASCADE_RUN_STATUS_IDLE', workspace_uris='[]' WHERE conversation_id='synthetic-alpha'").unwrap();
    assert!(
        h.call("nativeHistory.import", json!({"identity":identity()}))
            .await
            .unwrap_err()
            .contains("did not report its workspace")
    );
    let missing = h.root.path().join("missing-workspace");
    let uris = json!([reqwest::Url::from_file_path(&missing).unwrap().as_str()]);
    writer.execute("UPDATE conversation_summaries SET workspace_uris=?1 WHERE conversation_id='synthetic-alpha'", [uris.to_string()]).unwrap();
    assert!(
        h.call("nativeHistory.import", json!({"identity":identity()}))
            .await
            .unwrap_err()
            .contains("workspace is unavailable")
    );
    assert!(!missing.exists());
    let mut foreign = identity();
    foreign["nativeSessionId"] = json!("synthetic-alpha' OR 1=1 --");
    assert!(
        h.call("nativeHistory.import", json!({"identity":foreign}))
            .await
            .unwrap_err()
            .contains("no longer lists")
    );
    assert!(
        h.call(
            "nativeHistory.import",
            json!({"identity":identity(),"workspacePath":h.root.path()})
        )
        .await
        .is_err()
    );
    assert_eq!(h.call("state.snapshot", json!({})).await.unwrap(), before);
    // A valid import also takes its title and workspace from the new reading.
    let workspace = h.root.path().join("Current workspace 修复");
    std::fs::create_dir(&workspace).unwrap();
    let uris = json!([reqwest::Url::from_file_path(&workspace).unwrap().as_str()]);
    writer.execute("UPDATE conversation_summaries SET title='Current title', workspace_uris=?1 WHERE conversation_id='synthetic-alpha'", [uris.to_string()]).unwrap();
    let imported = h
        .call("nativeHistory.import", json!({"identity":identity()}))
        .await
        .unwrap();
    assert_eq!(imported["session"]["title"], "Current title");
    assert_eq!(imported["session"]["workspacePath"], json!(workspace));
    drop(writer);
    h.stop().await;
}

#[path = "antigravity_native_history/transcript.rs"]
mod transcript;

#[tokio::test]
async fn host_desktop_store_wins_over_home_and_stays_read_only_across_import_and_restart() {
    let mut h = Harness::start();
    let foreign = h.root.path().join("windows-home/.gemini/antigravity");
    let local = h.root.path().join(".gemini/antigravity");
    for directory in [&foreign, &local] {
        std::fs::create_dir_all(directory.join("conversations")).unwrap();
        let c = Connection::open(directory.join("conversation_summaries.db")).unwrap();
        c.execute_batch(include_str!("fixtures/antigravity-native-history.sql"))
            .unwrap();
        c.execute("UPDATE conversation_summaries SET title=?1,step_count=6,workspace_uris='[\"file:///C:/Windows%20workspace\"]' WHERE conversation_id='synthetic-alpha'",[if directory==&foreign {"Windows desktop"} else {"Wrong local desktop"}]).unwrap();
        let t = Connection::open(directory.join("conversations/synthetic-alpha.db")).unwrap();
        t.execute_batch(include_str!("fixtures/antigravity-native-transcript.sql"))
            .unwrap();
    }
    let catalog_path = foreign.join("conversation_summaries.db");
    let writer = Connection::open(&catalog_path).unwrap();
    writer.execute_batch("PRAGMA journal_mode=WAL;PRAGMA wal_autocheckpoint=0;UPDATE conversation_summaries SET title='Windows WAL desktop' WHERE conversation_id='synthetic-alpha';").unwrap();
    let before = std::fs::read(&catalog_path).unwrap();
    let wal = std::fs::read(catalog_path.with_extension("db-wal")).unwrap();
    let transcript = foreign.join("conversations/synthetic-alpha.db");
    let transcript_before = std::fs::read(&transcript).unwrap();
    let locations = json!({"nativeHistoryLocations":[
        {"agent":"codex","sourceId":"desktop","directory":h.root.path().join("codex-desktop")},
        {"agent":"antigravity","sourceId":"desktop","directory":foreign}
    ]});
    h.call("agentd.initialize", locations.clone())
        .await
        .unwrap();
    let listed = h
        .call(
            "nativeHistory.list",
            json!({"agent":"antigravity","sourceId":"desktop","query":"synthetic-alpha"}),
        )
        .await
        .unwrap();
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 1);
    let row = &listed["sessions"][0];
    assert_eq!(row["title"], "Windows WAL desktop");
    assert!(row.get("workspacePath").is_none());
    assert!(
        row["sourceWorkspacePath"]
            .as_str()
            .unwrap()
            .contains("Windows workspace")
    );
    let identity = json!({"agent":"antigravity","transport":"native","nativeSessionId":"desktop:synthetic-alpha"});
    let read = h
        .call("nativeHistory.read", json!({"identity":identity}))
        .await
        .unwrap();
    assert_eq!(read["historyComplete"], true);
    assert_eq!(read["session"]["title"], row["title"]);
    assert_eq!(read["events"].as_array().unwrap().len(), 9);
    let saved = h
        .call(
            "nativeHistory.import",
            json!({"identity":identity,"workspacePath":h.root.path()}),
        )
        .await
        .unwrap();
    assert_eq!(saved["session"]["transport"], "native");
    assert_eq!(saved["session"]["workspacePath"], json!(h.root.path()));
    assert!(
        h.call("nativeHistory.delete", json!({"identity":identity}))
            .await
            .unwrap_err()
            .contains("not available")
    );
    assert_eq!(std::fs::read(&catalog_path).unwrap(), before);
    assert_eq!(
        std::fs::read(catalog_path.with_extension("db-wal")).unwrap(),
        wal
    );
    assert_eq!(std::fs::read(&transcript).unwrap(), transcript_before);
    h.restart().await;
    h.call("agentd.initialize", locations).await.unwrap();
    assert_eq!(
        h.call("nativeHistory.read", json!({"identity":identity}))
            .await
            .unwrap()["session"]["title"],
        row["title"]
    );
    assert_eq!(
        h.call(
            "session.delete",
            json!({"sessionId":saved["session"]["sessionId"]})
        )
        .await
        .unwrap()["deleted"],
        true
    );
    assert_eq!(std::fs::read(&catalog_path).unwrap(), before);
    assert_eq!(
        std::fs::read(catalog_path.with_extension("db-wal")).unwrap(),
        wal
    );
    assert_eq!(std::fs::read(&transcript).unwrap(), transcript_before);
    // A configured but absent Windows store must never silently show WSL's.
    h.call("agentd.initialize",json!({"nativeHistoryLocations":[{"agent":"antigravity","sourceId":"desktop","directory":h.root.path().join("absent-windows-store")}]})).await.unwrap();
    assert!(
        h.call(
            "nativeHistory.list",
            json!({"agent":"antigravity","sourceId":"desktop"})
        )
        .await
        .unwrap()["sessions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        h.call("nativeHistory.read", json!({"identity":identity}))
            .await
            .is_err()
    );
    drop(writer);
    h.stop().await;
}

#[tokio::test]
async fn desktop_without_host_location_uses_its_own_home_and_rejects_duplicate_locations() {
    let h = Harness::start();
    let c = store(&h);
    drop(c);
    let t = transcript_store(&h);
    drop(t);
    let local = h.root.path().join(".gemini/antigravity");
    std::fs::rename(h.database_path().parent().unwrap(), &local).unwrap();
    h.call("agentd.initialize", json!({})).await.unwrap();
    let list = h
        .call(
            "nativeHistory.list",
            json!({"agent":"antigravity","sourceId":"desktop"}),
        )
        .await
        .unwrap();
    assert_eq!(list["sessions"].as_array().unwrap().len(), 3);
    let identity = json!({"agent":"antigravity","transport":"native","nativeSessionId":"desktop:synthetic-alpha"});
    assert_eq!(
        h.call("nativeHistory.read", json!({"identity":identity}))
            .await
            .unwrap()["historyComplete"],
        true
    );
    let entry = json!({"agent":"antigravity","sourceId":"desktop","directory":local});
    assert!(
        h.call(
            "agentd.initialize",
            json!({"nativeHistoryLocations":[entry,entry]})
        )
        .await
        .is_err()
    );
    assert_eq!(
        h.call(
            "nativeHistory.list",
            json!({"agent":"antigravity","sourceId":"desktop"})
        )
        .await
        .unwrap()["sessions"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    h.stop().await;
}

#[tokio::test]
async fn source_pagination_and_search_are_independent_and_do_not_start_a_writer() {
    let h = Harness::start();
    let catalog = store(&h);
    drop(catalog);
    let directory = h.root.path().join(".gemini/antigravity-synchord");
    std::fs::create_dir_all(directory.join("conversations")).unwrap();
    let server = Connection::open(directory.join("conversation_summaries.db")).unwrap();
    server
        .execute_batch(include_str!("fixtures/antigravity-native-history.sql"))
        .unwrap();
    server
        .execute("DELETE FROM conversation_summaries", [])
        .unwrap();
    for n in 0..55 {
        let id = uuid::Uuid::new_v4().to_string();
        server.execute("INSERT INTO conversation_summaries (conversation_id,title,workspace_uris,last_modified_time,last_user_input_time,status,not_fully_idle) VALUES (?1,?2,'[]','','','CASCADE_RUN_STATUS_IDLE',0)",(&id,format!("Server row {n}"))).unwrap();
        std::fs::write(
            directory.join("conversations").join(format!("{id}.db")),
            b"owned catalog fixture",
        )
        .unwrap();
    }
    let first = h
        .call(
            "nativeHistory.list",
            json!({"agent":"antigravity","sourceId":"server"}),
        )
        .await
        .unwrap();
    assert_eq!(first["sessions"].as_array().unwrap().len(), 50);
    assert!(
        first["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["sourceId"] == "server")
    );
    let cursor = first["nextCursor"].clone();
    let second = h
        .call(
            "nativeHistory.list",
            json!({"agent":"antigravity","sourceId":"server","cursor":cursor}),
        )
        .await
        .unwrap();
    assert_eq!(second["sessions"].as_array().unwrap().len(), 5);
    assert!(
        h.call(
            "nativeHistory.list",
            json!({"agent":"antigravity","sourceId":"cli","cursor":cursor})
        )
        .await
        .is_err()
    );
    assert!(
        h.call(
            "nativeHistory.list",
            json!({"agent":"antigravity","sourceId":"server","query":"row 54","cursor":cursor})
        )
        .await
        .is_err()
    );
    let searched = h
        .call(
            "nativeHistory.list",
            json!({"agent":"antigravity","sourceId":"server","query":"row 54"}),
        )
        .await
        .unwrap();
    assert_eq!(searched["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(
        h.call(
            "nativeHistory.list",
            json!({"agent":"antigravity","sourceId":"cli"})
        )
        .await
        .unwrap()["sessions"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(
        h.call(
            "nativeHistory.list",
            json!({"agent":"antigravity","sourceId":"unknown"})
        )
        .await
        .is_err()
    );
    drop(server);
    h.stop().await;
}

#[tokio::test]
async fn migrated_ide_store_is_listed_read_imported_and_refused_for_deletion() {
    let h = Harness::start();
    let cli = store(&h);
    drop(cli);
    let ide_dir = h.root.path().join(".gemini/antigravity-ide");
    bodies(&ide_dir.join("conversation_summaries.db"));
    let ide = Connection::open(ide_dir.join("conversation_summaries.db")).unwrap();
    ide.execute_batch(include_str!("fixtures/antigravity-native-history.sql"))
        .unwrap();
    let uris = json!([reqwest::Url::from_file_path(h.root.path())
        .unwrap()
        .as_str()]);
    ide.execute(
        "UPDATE conversation_summaries SET title='IDE migrated', step_count=6, workspace_uris=?1 WHERE conversation_id='synthetic-alpha'",
        [uris.to_string()],
    )
    .unwrap();
    let transcript = Connection::open(ide_dir.join("conversations/synthetic-alpha.db")).unwrap();
    transcript
        .execute_batch(include_str!("fixtures/antigravity-native-transcript.sql"))
        .unwrap();

    let initialized = h
        .call("agentd.initialize", json!({"protocolVersion":1}))
        .await
        .unwrap();
    let sources = initialized["capabilities"]["nativeHistory"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["agent"] == "antigravity")
        .unwrap()["sources"]
        .as_array()
        .unwrap();
    assert!(sources.iter().any(|s| s["id"] == "ide"
        && s["name"] == "Antigravity IDE"
        && s["copyToContinue"] == true));

    let ide_only = h
        .call(
            "nativeHistory.list",
            json!({"agent":"antigravity","sourceId":"ide"}),
        )
        .await
        .unwrap();
    assert_eq!(ide_only["sessions"].as_array().unwrap().len(), 3);
    assert!(
        ide_only["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["sourceId"] == "ide" && r["sourceName"] == "Antigravity IDE")
    );

    let all = h
        .call(
            "nativeHistory.list",
            json!({"agent":"antigravity","query":"synthetic-alpha"}),
        )
        .await
        .unwrap();
    assert_eq!(all["sessions"].as_array().unwrap().len(), 2);

    let ide_identity =
        json!({"agent":"antigravity","transport":"native","nativeSessionId":"ide:synthetic-alpha"});
    let read = h
        .call("nativeHistory.read", json!({"identity":ide_identity}))
        .await
        .unwrap();
    assert_eq!(read["historyComplete"], true);
    assert_eq!(read["session"]["identity"], ide_identity);
    assert_eq!(read["session"]["sourceId"], "ide");
    assert_eq!(read["session"]["sourceName"], "Antigravity IDE");
    assert_eq!(read["events"].as_array().unwrap().len(), 9);

    let imported = h
        .call("nativeHistory.import", json!({"identity":ide_identity}))
        .await
        .unwrap();
    assert_eq!(imported["session"]["nativeOrigin"], ide_identity);
    assert_eq!(imported["session"]["title"], "IDE migrated");

    let denied = h
        .call("nativeHistory.delete", json!({"identity":ide_identity}))
        .await
        .unwrap_err();
    assert!(denied.contains("native writer"), "{denied}");

    drop(transcript);
    drop(ide);
    h.stop().await;
}
