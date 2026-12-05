//! Real service and adapter, with an empty HOME and synthetic MSP only.
#![cfg(unix)]
use base64::Engine;
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::process::{Child, Command};

#[path = "native_history/delete_many.rs"]
mod delete_many;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    rpc: RpcClient,
    _inbox: RpcInbox,
}
impl Harness {
    fn start(root: &std::path::Path, scenario: &str) -> (Child, RpcClient, RpcInbox) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("HOME", root)
            .env("PATH", "/usr/bin:/bin")
            .env("SYNCHORD_STATE_DIR", root.join("state"))
            .env("HISTORY_SCENARIO", scenario)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        for name in ["CODEX", "CLAUDE", "GROK", "ANTIGRAVITY"] {
            command.env(format!("SYNCHORD_{name}_PATH"), root.join("missing-vendor"));
        }
        command.env("SYNCHORD_MUSE_PATH", root.join("muse-fixture"));
        if root.join("codex-fixture").exists() {
            command.env("SYNCHORD_CODEX_PATH", root.join("codex-fixture"));
        }
        let mut child = command.spawn().unwrap();
        let (rpc, inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        (child, rpc, inbox)
    }
    fn new(scenario: &str) -> Self {
        Self::with_vendor(scenario, false)
    }
    fn with_vendor(scenario: &str, codex: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("muse-fixture");
        std::fs::write(&fixture, include_str!("fixtures/muse-native-history.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o700)).unwrap();
        if codex {
            let path = root.path().join("codex-fixture");
            std::fs::write(&path, include_str!("fixtures/codex-native-history.py")).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        std::fs::write(
            root.path().join("native"),
            "Native store must remain unchanged",
        )
        .unwrap();
        let (child, rpc, inbox) = Self::start(root.path(), scenario);
        Self {
            root,
            child,
            rpc,
            _inbox: inbox,
        }
    }
    async fn call(&self, method: &str, params: Value) -> Value {
        tokio::time::timeout(Duration::from_secs(10), self.rpc.call(method, params))
            .await
            .unwrap()
            .unwrap()
    }
    fn calls(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
    async fn restart(&mut self) {
        self.call("agentd.shutdown", json!({})).await;
        tokio::time::timeout(Duration::from_secs(5), self.child.wait())
            .await
            .unwrap()
            .unwrap();
        let (child, rpc, inbox) = Self::start(self.root.path(), "inline");
        self.child = child;
        self.rpc = rpc;
        self._inbox = inbox;
    }
}
fn identity() -> Value {
    json!({"agent":"muse","transport":"msp","nativeSessionId":"original-native-id"})
}

#[tokio::test]
async fn a_long_muse_preview_retains_the_latest_turn_and_imports_a_marked_excerpt() {
    let h = Harness::new("long");
    let read = h
        .call("nativeHistory.read", json!({"identity":identity()}))
        .await;
    assert_eq!(read["truncated"], true);
    assert_eq!(read["historyComplete"], false);
    assert!(
        read["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n.as_str().is_some_and(|s| s.contains("newest bounded")))
    );
    assert!(read["events"].as_array().unwrap().iter().any(|e| {
        e["event"]["text"]
            .as_str()
            .is_some_and(|s| s.contains("answer-2999"))
    }));
    let imported = h
        .call("nativeHistory.import", json!({"identity":identity()}))
        .await;
    let snapshot = h
        .call(
            "session.open",
            json!({"sessionId":imported["session"]["sessionId"]}),
        )
        .await;
    assert_eq!(snapshot["nativeResumed"], true);
    // The omission notice survives import and reopening the native identity.
    let page = h
        .call(
            "session.events",
            json!({"sessionId":imported["session"]["sessionId"],"afterSeq":0}),
        )
        .await;
    assert!(page["events"].as_array().unwrap().iter().any(|e| {
        e["event"]["text"]
            .as_str()
            .is_some_and(|s| s.contains("newest bounded"))
    }));
    assert_eq!(imported["session"]["nativeOrigin"], identity());
    h.call("agentd.shutdown", json!({})).await;
}

/// Whether a process is still running. An exited child that nobody has reaped
/// yet keeps its `/proc` entry as a zombie; a sandbox whose init does not reap
/// orphans leaves it there after agentd exits, so it counts as stopped, as in
/// the other process checks.
fn running(pid: &str) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    stat.rsplit_once(')')
        .is_some_and(|(_, rest)| rest.split_whitespace().next() != Some("Z"))
}

/// Whether a process stops within a few seconds. Closing a conversation kills
/// its process without waiting for it, and a busy machine can still list a
/// killed process for a moment; one that was never killed keeps running.
async fn stops(pid: &str) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while running(pid) {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    true
}

#[tokio::test]
async fn catalog_and_read_are_passive_and_all_reader_processes_exit() {
    let h = Harness::new("inline");
    let before = h.call("state.snapshot", json!({})).await;
    let first = h.call("nativeHistory.list", json!({"agent":"muse"})).await;
    assert_eq!(first["sessions"][0]["identity"], identity());
    assert_eq!(first["nextCursor"], "opaque:next");
    let second = h
        .call(
            "nativeHistory.list",
            json!({"agent":"muse","cursor":first["nextCursor"]}),
        )
        .await;
    assert_eq!(
        second["sessions"][0]["identity"]["nativeSessionId"],
        "second-native-id"
    );
    let read = h
        .call("nativeHistory.read", json!({"identity":identity()}))
        .await;
    assert_eq!(read["historyComplete"], true);
    assert!(read.to_string().contains("Original answer"));
    assert!(read.to_string().contains("Recorded output"));
    assert!(!read.to_string().contains("turn_completed"));
    assert_eq!(h.call("state.snapshot", json!({})).await, before);
    assert!(h.calls().iter().all(|call| !matches!(
        call["method"].as_str(),
        Some("session/start" | "session/resume" | "turn/start")
    )));
    for pid in std::fs::read_to_string(h.root.path().join("reader-pids"))
        .unwrap()
        .lines()
    {
        assert!(stops(pid).await, "reader {pid} leaked");
    }
}

#[tokio::test]
async fn import_deduplicates_persists_origin_and_resumes_the_original_native_id() {
    let mut h = Harness::new("inline");
    let imported = h
        .call("nativeHistory.import", json!({"identity":identity()}))
        .await;
    let id = imported["session"]["sessionId"].clone();
    assert_eq!(imported["alreadyImported"], false);
    assert_eq!(imported["session"]["nativeOrigin"], identity());
    let again = h
        .call("nativeHistory.import", json!({"identity":identity()}))
        .await;
    assert_eq!(again["alreadyImported"], true);
    assert_eq!(again["session"]["sessionId"], id);
    assert_eq!(
        h.calls()
            .iter()
            .filter(|call| call["method"] == "session/read")
            .count(),
        1
    );
    let index: Value =
        serde_json::from_slice(&std::fs::read(h.root.path().join("state/state.json")).unwrap())
            .unwrap();
    assert!(
        index["sessions"][0].get("nativeOrigin").is_none(),
        "old services must still parse the index"
    );
    assert_eq!(
        index["sessions"][0]["nativeSessionId"],
        "original-native-id"
    );
    h.restart().await;
    let state = h.call("state.snapshot", json!({})).await;
    assert_eq!(state["sessions"][0]["nativeOrigin"], identity());
    let events = h
        .call("session.events", json!({"sessionId":id,"afterSeq":0}))
        .await;
    assert!(events.to_string().contains("Original question"));
    let opened = h.call("session.open", json!({"sessionId":id})).await;
    assert_eq!(opened["nativeResumed"], true);
    assert_eq!(opened["interruptedTurn"], false);
    assert_eq!(opened["snapshot"]["transport"], "msp");
    assert!(
        h.calls()
            .iter()
            .any(|call| call["method"] == "session/resume"
                && call["params"]["sessionId"] == "original-native-id")
    );
    assert!(
        !h.calls()
            .iter()
            .any(|call| call["method"] == "session/start")
    );
    h.call("session.delete", json!({"sessionId":id})).await;
    assert_eq!(
        std::fs::read_to_string(h.root.path().join("native")).unwrap(),
        "Native store must remain unchanged"
    );
    assert_eq!(
        std::fs::read_dir(h.root.path().join("state/native-origins"))
            .unwrap()
            .count(),
        0
    );
}

#[tokio::test]
async fn paged_history_obeys_opaque_cursors_and_stops_at_the_read_boundary() {
    let h = Harness::new("paged");
    let read = h
        .call("nativeHistory.read", json!({"identity":identity()}))
        .await;
    assert_eq!(read["historyComplete"], true);
    assert!(read.to_string().contains("Original answer"));
    assert!(read.to_string().contains("turn_completed"));
    assert!(!read.to_string().contains("Beyond the read boundary"));
    assert_eq!(
        h.calls()
            .iter()
            .filter(|call| call["method"] == "view/page")
            .count(),
        2
    );
}

#[tokio::test]
async fn unknown_progress_and_foreign_ownership_never_become_an_empty_import() {
    for scenario in ["busy", "pending", "wrong-read", "loop", "empty"] {
        let h = Harness::new(scenario);
        let result = tokio::time::timeout(
            Duration::from_secs(10),
            h.rpc
                .call("nativeHistory.import", json!({"identity":identity()})),
        )
        .await
        .unwrap();
        assert!(result.is_err(), "{scenario}: {result:?}");
        assert_eq!(
            h.call("state.snapshot", json!({})).await["sessions"],
            json!([])
        );
        assert!(
            !h.calls()
                .iter()
                .any(|call| call["method"] == "session/resume")
        );
    }
}

#[tokio::test]
async fn snapshot_items_are_read_and_a_wrong_resume_cannot_replace_the_import() {
    let h = Harness::new("snapshot");
    let read = h
        .call("nativeHistory.read", json!({"identity":identity()}))
        .await;
    assert!(read.to_string().contains("Recorded output"));
    assert_eq!(read["historyComplete"], true);
    let h = Harness::new("wrong-resume");
    let imported = h
        .call("nativeHistory.import", json!({"identity":identity()}))
        .await;
    let id = imported["session"]["sessionId"].clone();
    assert!(
        h.rpc
            .call("session.open", json!({"sessionId":id}))
            .await
            .is_err()
    );
    let state = h.call("state.snapshot", json!({})).await;
    assert_eq!(state["sessions"][0]["nativeOrigin"], identity());
    assert!(
        !h.calls()
            .iter()
            .any(|call| call["method"] == "session/start")
    );
}

fn codex_identity() -> Value {
    json!({"agent":"codex","transport":"native","nativeSessionId":"original-native-id"})
}

fn deletion_identity() -> Value {
    json!({"agent":"codex","transport":"native","nativeSessionId":"550e8400-e29b-41d4-a716-446655440000"})
}

#[tokio::test]
async fn codex_deletion_uses_native_lock_without_loading_or_erasing_synchords_journal() {
    let h = Harness::with_vendor("delete", true);
    let imported = h
        .call(
            "nativeHistory.import",
            json!({"identity":deletion_identity()}),
        )
        .await;
    let id = imported["session"]["sessionId"].clone();
    let before = h
        .call("session.events", json!({"sessionId":id,"afterSeq":0}))
        .await;
    let call_count = h.calls().len();
    let deleted = h
        .call(
            "nativeHistory.delete",
            json!({"identity":deletion_identity()}),
        )
        .await;
    assert_eq!(deleted["success"], true);
    assert_eq!(deleted["operation"], "delete");
    assert_eq!(deleted["reversible"], false);
    assert!(!h.root.path().join("native").exists());
    let calls = h.calls();
    let methods: Vec<_> = calls[call_count..]
        .iter()
        .map(|call| call["method"].as_str().unwrap())
        .collect();
    assert_eq!(methods, ["initialize", "initialized", "thread/delete"]);
    assert_eq!(
        h.call("session.events", json!({"sessionId":id,"afterSeq":0}))
            .await,
        before
    );
    assert_eq!(
        h.call("state.snapshot", json!({})).await["sessions"][0]["sessionId"],
        id
    );
    assert_eq!(
        h.call("nativeHistory.list", json!({"agent":"codex"})).await["sessions"],
        json!([])
    );
    assert!(
        h.rpc
            .call(
                "nativeHistory.read",
                json!({"identity":deletion_identity()})
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn closed_codex_history_is_deleted_by_its_existing_shared_writer() {
    retained_codex_writer_deletion(false).await;
}

#[tokio::test]
async fn batch_deletion_uses_the_retained_codex_writer_and_protects_its_live_family() {
    retained_codex_writer_deletion(true).await;
}

async fn retained_codex_writer_deletion(batch: bool) {
    let mut h = Harness::with_vendor("delete-retained", true);
    let target = h
        .call(
            "nativeHistory.import",
            json!({"identity": deletion_identity()}),
        )
        .await["session"]["sessionId"]
        .clone();
    h.call("session.open", json!({"sessionId": target})).await;
    let mut other_identity = deletion_identity();
    other_identity["nativeSessionId"] = json!("550e8400-e29b-41d4-a716-446655440001");
    let other = h
        .call("nativeHistory.import", json!({"identity": other_identity}))
        .await["session"]["sessionId"]
        .clone();
    h.call("session.open", json!({"sessionId": other})).await;
    h.call("session.close", json!({"sessionId": target})).await;
    let journal = h
        .call(
            "session.events",
            json!({"sessionId": target, "afterSeq": 0}),
        )
        .await;
    let writer = std::fs::read_to_string(
        h.root
            .path()
            .join("writer-550e8400-e29b-41d4-a716-446655440000"),
    )
    .unwrap();
    let deleted = if batch {
        h.call(
            "nativeHistory.deleteMany",
            json!({"identities": [deletion_identity()]}),
        )
        .await["results"][0]["response"]
            .clone()
    } else {
        h.call(
            "nativeHistory.delete",
            json!({"identity": deletion_identity()}),
        )
        .await
    };
    assert_eq!(deleted["success"], true, "{deleted}");
    assert!(!h.root.path().join("native").exists());
    let deletes: Vec<_> = h
        .calls()
        .into_iter()
        .filter(|c| c["method"] == "thread/delete")
        .collect();
    assert_eq!(deletes.len(), 1);
    assert_eq!(deletes[0]["pid"].to_string(), writer);
    assert_eq!(
        h.call(
            "session.events",
            json!({"sessionId": target, "afterSeq": 0})
        )
        .await,
        journal
    );
    let mut child_identity = deletion_identity();
    child_identity["nativeSessionId"] = json!("550e8400-e29b-41d4-a716-446655440003");
    assert!(
        h.rpc
            .call("nativeHistory.delete", json!({"identity": child_identity}))
            .await
            .is_err()
    );
    assert!(h.calls().iter().all(|c| c["method"] != "thread/delete"
        || c["params"]["threadId"] != child_identity["nativeSessionId"]));
    // An adopted journal can still project Exited before its first live turn.
    // Completing a real request on the same writer proves it was not closed.
    let continued = h
        .call(
            "turn.start",
            json!({"sessionId": other, "prompt": "Continue the unaffected sibling"}),
        )
        .await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let snapshot = h
                .call("session.snapshot", json!({"sessionId": other}))
                .await;
            if snapshot["turns"]
                .as_array()
                .unwrap()
                .iter()
                .any(|turn| turn["turnId"] == continued["turnId"] && turn["status"] == "completed")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let turn = h
        .calls()
        .into_iter()
        .find(|call| call["method"] == "turn/start")
        .unwrap();
    assert_eq!(turn["pid"].to_string(), writer);
    h.call("agentd.shutdown", json!({})).await;
    tokio::time::timeout(Duration::from_secs(5), h.child.wait())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn deletion_propagates_codex_owner_refusals_and_never_substitutes_archive() {
    for scenario in ["delete-foreign", "delete-unsupported"] {
        let h = Harness::with_vendor(scenario, true);
        let refused = h
            .rpc
            .call(
                "nativeHistory.delete",
                json!({"identity":deletion_identity()}),
            )
            .await
            .unwrap_err();
        let expected = if scenario == "delete-foreign" {
            "active writer"
        } else {
            "Unknown method"
        };
        assert!(refused.to_string().contains(expected), "{refused}");
        assert!(h.root.path().join("native").exists());
        assert!(h.calls().iter().all(|call| !matches!(
            call["method"].as_str(),
            Some("thread/archive" | "thread/resume" | "thread/start")
        )));
    }
    let h = Harness::with_vendor("delete", true);
    for params in [
        json!({"identity":{"agent":"codex","transport":"native","nativeSessionId":"../../other"}}),
        json!({"identity":{"agent":"antigravity","transport":"native","nativeSessionId":"550e8400-e29b-41d4-a716-446655440000"},"nativeClientsClosed":true}),
    ] {
        assert!(h.rpc.call("nativeHistory.delete", params).await.is_err());
    }
    assert!(
        h.calls().is_empty(),
        "unsupported identities start no reader"
    );
    assert!(h.root.path().join("native").exists());
}

#[tokio::test]
async fn codex_history_cannot_be_deleted_while_its_synchord_holder_is_open_or_opening() {
    let h = Harness::with_vendor("delete-opening", true);
    let imported = h
        .call(
            "nativeHistory.import",
            json!({"identity":deletion_identity()}),
        )
        .await;
    let id = imported["session"]["sessionId"].clone();
    let open_rpc = h.rpc.clone();
    let open_id = id.clone();
    let opening = tokio::spawn(async move {
        open_rpc
            .call("session.open", json!({"sessionId":open_id}))
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        while !h
            .calls()
            .iter()
            .any(|call| call["method"] == "thread/resume")
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let refused = h
        .rpc
        .call(
            "nativeHistory.delete",
            json!({"identity":deletion_identity()}),
        )
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("opening"), "{refused}");
    let batch = h
        .call(
            "nativeHistory.deleteMany",
            json!({"identities":[deletion_identity()]}),
        )
        .await;
    assert!(
        refused
            .to_string()
            .contains(batch["results"][0]["reason"].as_str().unwrap())
    );
    std::fs::write(h.root.path().join("allow-resume"), "continue").unwrap();
    let opened = tokio::time::timeout(Duration::from_secs(10), opening)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(opened["nativeResumed"], true);
    let refused = h
        .rpc
        .call(
            "nativeHistory.delete",
            json!({"identity":deletion_identity()}),
        )
        .await
        .unwrap_err();
    assert!(
        refused.to_string().contains("Close this Codex"),
        "{refused}"
    );
    let batch = h
        .call(
            "nativeHistory.deleteMany",
            json!({"identities":[deletion_identity()]}),
        )
        .await;
    assert!(
        refused
            .to_string()
            .contains(batch["results"][0]["reason"].as_str().unwrap())
    );
    assert!(
        h.calls()
            .iter()
            .all(|call| call["method"] != "thread/delete")
    );
    h.call("session.close", json!({"sessionId":id})).await;
    assert_eq!(
        h.call(
            "nativeHistory.delete",
            json!({"identity":deletion_identity()})
        )
        .await["success"],
        true
    );
}

#[tokio::test]
async fn claude_delete_requires_closed_clients_and_retains_other_histories_and_saved_journal() {
    let root = tempfile::tempdir().unwrap();
    claude_store(root.path());
    let config = root.path().join(".claude");
    let project = config.join("projects/-work");
    let child = project.join(CLAUDE_ID).join("subagents/agent-1.jsonl");
    std::fs::create_dir_all(child.parent().unwrap()).unwrap();
    std::fs::write(&child, "child transcript").unwrap();
    std::fs::create_dir_all(project.join("memory")).unwrap();
    std::fs::write(project.join("memory/MEMORY.md"), "shared memory").unwrap();
    let sibling = project.join("9d1e2f3a-4b5c-4d6e-8f70-8192a3b4c5d6.jsonl");
    let sibling_bytes = std::fs::read(&sibling).unwrap();
    let (mut process, rpc, mut inbox) = Harness::start(root.path(), "inline");
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    let identity = json!({"agent":"claude","transport":"native","nativeSessionId":CLAUDE_ID});
    let imported = rpc
        .call("nativeHistory.import", json!({"identity":identity}))
        .await
        .unwrap();
    let id = imported["session"]["sessionId"].clone();
    let before = rpc
        .call("session.events", json!({"sessionId":id,"afterSeq":0}))
        .await
        .unwrap();
    let refused = rpc
        .call("nativeHistory.delete", json!({"identity":identity}))
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("nativeClientsClosed"));
    assert!(child.exists());
    let deleted = rpc
        .call(
            "nativeHistory.delete",
            json!({"identity":identity,"nativeClientsClosed":true}),
        )
        .await
        .unwrap();
    assert_eq!(deleted["success"], true);
    assert_eq!(deleted["operation"], "delete");
    assert_eq!(deleted["reversible"], false);
    assert_eq!(deleted["removed"].as_array().unwrap().len(), 2);
    assert!(!project.join(format!("{CLAUDE_ID}.jsonl")).exists());
    assert!(!project.join(CLAUDE_ID).exists());
    assert_eq!(std::fs::read(&sibling).unwrap(), sibling_bytes);
    assert_eq!(
        std::fs::read_to_string(project.join("memory/MEMORY.md")).unwrap(),
        "shared memory"
    );
    assert_eq!(
        rpc.call("session.events", json!({"sessionId":id,"afterSeq":0}))
            .await
            .unwrap(),
        before
    );
    assert_eq!(
        rpc.call("nativeHistory.list", json!({"agent":"claude"}))
            .await
            .unwrap()["sessions"],
        json!([])
    );
    rpc.call("agentd.shutdown", json!({})).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), process.wait())
        .await
        .unwrap()
        .unwrap();
}

/// A Claude Code conversation another Claude Code has open -- Claude Code's
/// own register of live sessions names it, its process alive -- is said to be
/// open there, in History's list and preview, and is not deleted while it is:
/// that client would write it back (the person's audit of
/// History). Once that process has ended, it is neither, and the register
/// leaves nothing unknown to say.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn claude_history_held_by_another_claude_code_is_said_and_kept() {
    let root = tempfile::tempdir().unwrap();
    claude_store(root.path());
    let config = root.path().join(".claude");
    let transcript = config.join(format!("projects/-work/{CLAUDE_ID}.jsonl"));
    // A terminal's Claude Code: a process of this test's, not the service's.
    let mut terminal = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let pid = terminal.id();
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let start = stat[stat.rfind(')').unwrap() + 1..]
        .split_whitespace()
        .nth(19)
        .unwrap()
        .to_owned();
    std::fs::create_dir_all(config.join("sessions")).unwrap();
    std::fs::write(
        config.join(format!("sessions/{pid}.json")),
        json!({"pid":pid,"sessionId":CLAUDE_ID,"procStart":start,"entrypoint":"cli","kind":"interactive"}).to_string(),
    )
    .unwrap();
    let (mut process, rpc, mut inbox) = Harness::start(root.path(), "inline");
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    let identity = json!({"agent":"claude","transport":"native","nativeSessionId":CLAUDE_ID});
    let open = format!(
        "This Claude Code conversation is open in a terminal (process {pid}); finish it there before continuing or deleting it here."
    );
    let read = rpc
        .call("nativeHistory.read", json!({"identity":identity}))
        .await
        .unwrap();
    assert_eq!(read["session"]["busy"], true);
    assert!(
        read["notes"].as_array().unwrap().contains(&json!(open)),
        "{read}"
    );
    let listed = rpc
        .call("nativeHistory.list", json!({"agent":"claude"}))
        .await
        .unwrap();
    assert_eq!(listed["sessions"][0]["busy"], true);
    let refused = rpc
        .call(
            "nativeHistory.delete",
            json!({"identity":identity,"nativeClientsClosed":true}),
        )
        .await
        .unwrap_err();
    assert!(refused.to_string().contains(&open), "{refused}");
    assert!(transcript.exists());

    terminal.kill().unwrap();
    terminal.wait().unwrap();
    let read = rpc
        .call("nativeHistory.read", json!({"identity":identity}))
        .await
        .unwrap();
    assert_eq!(read["session"]["busy"], false);
    assert!(
        !read["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note.as_str().unwrap().contains("another app")),
        "{read}"
    );
    let deleted = rpc
        .call(
            "nativeHistory.delete",
            json!({"identity":identity,"nativeClientsClosed":true}),
        )
        .await
        .unwrap();
    assert_eq!(deleted["success"], true);
    assert!(!transcript.exists());
    rpc.call("agentd.shutdown", json!({})).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), process.wait())
        .await
        .unwrap()
        .unwrap();
}

/// Codex's history is searched by Codex (`thread/search`): what it finds,
/// with the passage, and nothing for words no thread holds.
#[tokio::test]
async fn codex_history_is_searched_by_codex_with_the_passage_found() {
    let h = Harness::with_vendor("inline", true);
    let found = h
        .call(
            "nativeHistory.list",
            json!({"agent": "codex", "query": "parser"}),
        )
        .await;
    assert_eq!(found["sessions"][0]["identity"], codex_identity());
    assert_eq!(
        found["sessions"][0]["snippet"],
        "the parser timeout came from the pool"
    );
    let none = h
        .call(
            "nativeHistory.list",
            json!({"agent": "codex", "query": "zebra"}),
        )
        .await;
    assert_eq!(none["sessions"], json!([]));
    assert!(
        h.calls()
            .iter()
            .any(|call| call["method"] == "thread/search"
                && call["params"]["searchTerm"] == "parser")
    );
}

#[tokio::test]
async fn codex_history_keeps_explicit_native_permissions_and_asks_when_no_mode_was_saved() {
    for scenario in ["inline", "paged"] {
        let mut h = Harness::with_vendor(scenario, true);
        let catalog = h.call("nativeHistory.list", json!({"agent":"codex"})).await;
        assert_eq!(catalog["sessions"][0]["identity"], codex_identity());
        let read = h
            .call("nativeHistory.read", json!({"identity":codex_identity()}))
            .await;
        assert!(read.to_string().contains("Original Codex answer"));
        assert!(read.to_string().contains("Recorded command output"));
        assert_eq!(read["historyComplete"], true);
        assert!(h.calls().iter().all(|call| !matches!(
            call["method"].as_str(),
            Some("thread/resume" | "thread/start" | "turn/start")
        )));
        let imported = h
            .call("nativeHistory.import", json!({"identity":codex_identity()}))
            .await;
        let id = imported["session"]["sessionId"].clone();
        let known_native = scenario == "inline";
        if known_native {
            // A snapshot saved by an older Synchord after using the native CLI
            // policy has an explicit mode identity. Keep that policy on reopen.
            let head = std::fs::read_dir(h.root.path().join("state/snapshots"))
                .unwrap()
                .filter_map(Result::ok)
                .map(|e| e.path())
                .find(|p| p.extension().is_some_and(|x| x == "json"))
                .unwrap();
            let mut value: Value = serde_json::from_slice(&std::fs::read(&head).unwrap()).unwrap();
            value["snapshot"]["configOptions"] = json!([{"id":"permission_mode","name":"Permissions","currentValue":"cli-policy","choices":[],"changeBehavior":"live"}]);
            std::fs::write(head, serde_json::to_vec(&value).unwrap()).unwrap();
            // That Synchord kept no record of the settings beside it, and
            // the service that finds its snapshot starts after it was saved:
            // one rewritten while a service runs is not reopened from.
            std::fs::remove_dir_all(h.root.path().join("state/session-settings")).unwrap();
            h.restart().await;
        }
        let opened = h.call("session.open", json!({"sessionId":id})).await;
        let config = opened["snapshot"]["configOptions"].as_array().unwrap();
        assert_eq!(
            config
                .iter()
                .find(|option| option["id"] == "permission_mode")
                .unwrap()["currentValue"],
            if known_native {
                "cli-policy"
            } else {
                "read-only"
            }
        );
        h.call(
            "turn.start",
            json!({"sessionId":id,"prompt":"A fixture-only continuation"}),
        )
        .await;
        let calls = h.calls();
        let turn = calls
            .iter()
            .find(|call| call["method"] == "turn/start")
            .unwrap();
        assert_eq!(
            turn["params"]["approvalPolicy"],
            if known_native {
                "untrusted"
            } else {
                "on-request"
            }
        );
        assert_eq!(turn["params"]["approvalsReviewer"], "user");
        assert_eq!(
            turn["params"]["sandboxPolicy"]["networkAccess"],
            known_native
        );
        assert!(!calls.iter().any(|call| call["method"] == "thread/start"));
    }
}

#[tokio::test]
async fn codex_foreign_busy_wrong_identity_and_abbreviated_history_do_not_import() {
    for scenario in ["busy", "wrong-read", "summary", "loop", "changed"] {
        let h = Harness::with_vendor(scenario, true);
        let result = tokio::time::timeout(
            Duration::from_secs(10),
            h.rpc
                .call("nativeHistory.import", json!({"identity":codex_identity()})),
        )
        .await
        .unwrap();
        assert!(result.is_err(), "{scenario}: {result:?}");
        assert_eq!(
            h.call("state.snapshot", json!({})).await["sessions"],
            json!([])
        );
    }
    let h = Harness::with_vendor("wrong-resume", true);
    let imported = h
        .call("nativeHistory.import", json!({"identity":codex_identity()}))
        .await;
    assert!(
        h.rpc
            .call(
                "session.open",
                json!({"sessionId":imported["session"]["sessionId"]})
            )
            .await
            .is_err()
    );
    assert_eq!(
        h.call("state.snapshot", json!({})).await["sessions"][0]["nativeOrigin"],
        codex_identity()
    );
    assert!(
        !h.calls()
            .iter()
            .any(|call| call["method"] == "thread/start")
    );
}

const CLAUDE_ID: &str = "4b2c8f0e-1d2a-4c3b-9e8f-0a1b2c3d4e5f";

/// Claude Code's own store under an isolated HOME: one interactive session, one
/// headless SDK session, and a credentials file whose content must never leave.
fn claude_store(root: &std::path::Path) -> std::path::PathBuf {
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let config = root.join(".claude");
    let project = config.join("projects").join("-work");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        config.join(".credentials.json"),
        r#"{"marker":"CREDENTIAL-MARKER-7f3a"}"#,
    )
    .unwrap();
    let cwd = work.to_string_lossy().into_owned();
    let lines = [
        json!({"type":"user","uuid":"u1","parentUuid":null,"entrypoint":"cli","cwd":cwd,"sessionId":CLAUDE_ID,"message":{"role":"user","content":"Explain the build"}}),
        json!({"type":"attachment","uuid":"at","parentUuid":"u1","sessionId":CLAUDE_ID}),
        json!({"type":"assistant","uuid":"a1","parentUuid":"at","cwd":cwd,"message":{"role":"assistant","model":"claude-opus-5-5","content":[{"type":"text","text":"Original Claude answer"}]}}),
        json!({"type":"ai-title","aiTitle":"Build explanation","sessionId":CLAUDE_ID}),
        json!({"type":"last-prompt","lastPrompt":"Explain the build","leafUuid":"a1","sessionId":CLAUDE_ID}),
    ];
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(project.join(format!("{CLAUDE_ID}.jsonl")), text).unwrap();
    std::fs::write(
        project.join("9d1e2f3a-4b5c-4d6e-8f70-8192a3b4c5d6.jsonl"),
        format!("{}\n", json!({"type":"user","uuid":"h","entrypoint":"sdk-cli","message":{"content":"headless"}})),
    )
    .unwrap();
    work
}

#[tokio::test]
async fn claude_history_lists_reads_and_imports_from_its_own_store_only() {
    let root = tempfile::tempdir().unwrap();
    let work = claude_store(root.path());
    let (mut child, rpc, _inbox) = Harness::start(root.path(), "inline");
    let call = |method: &'static str, params: Value| {
        let rpc = rpc.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(10), rpc.call(method, params))
                .await
                .unwrap()
                .unwrap()
        }
    };
    let identity = json!({"agent":"claude","transport":"native","nativeSessionId":CLAUDE_ID});
    let catalog = call("nativeHistory.list", json!({"agent":"claude"})).await;
    let sessions = catalog["sessions"].as_array().unwrap();
    assert_eq!(
        sessions.len(),
        1,
        "headless sessions stay out, as in /resume: {catalog}"
    );
    assert_eq!(sessions[0]["identity"], identity);
    assert_eq!(sessions[0]["title"], "Build explanation");
    assert_eq!(
        sessions[0]["workspacePath"],
        work.to_string_lossy().as_ref()
    );
    assert_eq!(sessions[0]["model"], "claude-opus-5-5");
    let blank = call("nativeHistory.list", json!({"agent":"claude","query":"  "})).await;
    assert_eq!(
        catalog, blank,
        "a blank query preserves the existing catalog"
    );
    for query in [
        "BUILD EXPLANATION",
        "Original Claude answer",
        "Explain the build",
    ] {
        let found = call(
            "nativeHistory.list",
            json!({"agent":"claude","query":query}),
        )
        .await;
        assert_eq!(found["sessions"].as_array().unwrap().len(), 1, "{found}");
        assert_eq!(found["sessions"][0]["identity"], identity);
    }
    for query in [
        "entrypoint",
        "claude-opus-5-5",
        "headless",
        "CREDENTIAL-MARKER-7f3a",
    ] {
        let found = call(
            "nativeHistory.list",
            json!({"agent":"claude","query":query}),
        )
        .await;
        assert_eq!(found["sessions"], json!([]), "{query}: {found}");
    }
    assert!(
        rpc.call(
            "nativeHistory.list",
            json!({"agent":"claude","query":"build","cursor":"offset:50"})
        )
        .await
        .is_err()
    );
    let read = call("nativeHistory.read", json!({"identity":identity})).await;
    assert!(read.to_string().contains("Explain the build"));
    assert!(read.to_string().contains("Original Claude answer"));
    assert_eq!(read["historyComplete"], true);
    let imported = call("nativeHistory.import", json!({"identity":identity})).await;
    assert_eq!(imported["alreadyImported"], false);
    assert_eq!(imported["session"]["agent"], "claude");
    assert_eq!(imported["session"]["transport"], "native");
    let again = call("nativeHistory.import", json!({"identity":identity})).await;
    assert_eq!(again["alreadyImported"], true);
    assert_eq!(
        again["session"]["sessionId"],
        imported["session"]["sessionId"]
    );
    let traversal = rpc
        .call(
            "nativeHistory.read",
            json!({"identity":{"agent":"claude","transport":"native","nativeSessionId":"../.credentials"}}),
        )
        .await;
    assert!(traversal.is_err(), "a session ID must not name a path");
    for response in [&catalog, &read, &imported] {
        assert!(!response.to_string().contains("CREDENTIAL-MARKER-7f3a"));
    }
    let _ = call("agentd.shutdown", json!({})).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
}

/// Grok Build's own history (1.0.40): listed with `session/list`, read by a
/// replaying `session/load` that the reader closes again, imported and then
/// continued under the original native ID. Nothing asks the model.
#[tokio::test]
async fn grok_history_lists_reads_and_imports_through_a_replaying_load() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("grok-work")).unwrap();
    let fixture = root.path().join("grok-fixture");
    std::fs::write(&fixture, include_str!("fixtures/grok-native-history.py")).unwrap();
    std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("HOME", root.path())
        .env("PATH", "/usr/bin:/bin")
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_GROK_PATH", &fixture)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, _inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let call = |method: &'static str, params: Value| {
        let rpc = rpc.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(20), rpc.call(method, params))
                .await
                .unwrap()
                .unwrap()
        }
    };
    let calls = || -> Vec<Value> {
        std::fs::read_to_string(root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    };
    let identity = json!({"agent":"grok","transport":"acp","nativeSessionId":"grok-native-1"});
    let catalog = call("nativeHistory.list", json!({"agent":"grok"})).await;
    let sessions = catalog["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2, "{catalog}");
    assert_eq!(sessions[0]["identity"], identity);
    assert_eq!(sessions[0]["title"], "Grok history example");
    assert_eq!(
        sessions[0]["workspacePath"],
        root.path().join("grok-work").to_string_lossy().as_ref()
    );
    assert_eq!(sessions[0]["busy"], false);
    assert_eq!(
        sessions[1]["title"], "grok-native-2",
        "an untitled session is named by its ID"
    );

    let read = call("nativeHistory.read", json!({"identity":identity})).await;
    assert_eq!(read["historyComplete"], true);
    let events = read["events"].as_array().unwrap();
    let started: Vec<&str> = events
        .iter()
        .filter(|event| event["event"]["type"] == "turn_started")
        .map(|event| event["event"]["prompt"].as_str().unwrap())
        .collect();
    assert_eq!(started, ["Explain the parser", "And the lexer?"]);
    assert!(read.to_string().contains("Original Grok answer"));
    assert!(read.to_string().contains("read_file"));
    assert!(
        read["notes"][0].as_str().unwrap().contains("does not lock"),
        "{}",
        read["notes"]
    );
    let methods: Vec<String> = calls()
        .iter()
        .filter_map(|call| call["method"].as_str().map(str::to_owned))
        .collect();
    let load = methods
        .iter()
        .position(|method| method == "session/load")
        .unwrap();
    assert!(
        methods[load..]
            .iter()
            .any(|method| method == "session/close"),
        "the reader closes what it loaded: {methods:?}"
    );
    assert!(
        !methods
            .iter()
            .any(|method| method == "session/prompt" || method == "session/new"),
        "reading never starts a session or a turn: {methods:?}"
    );

    let imported = call("nativeHistory.import", json!({"identity":identity})).await;
    assert_eq!(imported["alreadyImported"], false);
    assert_eq!(imported["session"]["agent"], "grok");
    assert_eq!(imported["session"]["transport"], "acp");
    let again = call("nativeHistory.import", json!({"identity":identity})).await;
    assert_eq!(again["alreadyImported"], true);
    let id = imported["session"]["sessionId"].clone();
    let opened = call("session.open", json!({"sessionId":id})).await;
    assert_eq!(opened["nativeResumed"], true);
    assert!(
        calls()
            .iter()
            .rev()
            .any(|call| call["method"] == "session/load"
                && call["params"]["sessionId"] == "grok-native-1"),
        "the conversation continues under the original ID"
    );
    assert!(!calls().iter().any(|call| call["method"] == "session/new"));
    let _ = call("agentd.shutdown", json!({})).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    for pid in std::fs::read_to_string(root.path().join("reader-pids"))
        .unwrap()
        .lines()
    {
        assert!(stops(pid).await, "Grok process {pid} leaked");
    }
}

/// Windows 1.0.70 answered `session/list` with no rows for conversations that
/// were already on disk. The catalog keeps a disk row the vendor page omitted,
/// and reading it loads that summary's cwd.
#[tokio::test]
async fn grok_history_lists_a_disk_session_the_vendor_omitted() {
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("grok-work");
    std::fs::create_dir(&workspace).unwrap();
    let cwd = workspace.to_string_lossy().into_owned();
    let session = root.path().join(".grok/sessions/workspace/disk-only-1");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::write(
        session.join("summary.json"),
        serde_json::to_vec(&json!({
            "info": {"id": "disk-only-1", "cwd": cwd},
            "generated_title": "Kept on disk",
            "updated_at": "2026-10-25T00:00:00Z",
            "num_messages": 0,
            "num_chat_messages": 2
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::create_dir_all(root.path().join(".grok/sessions/workspace/empty-husk")).unwrap();
    std::fs::write(
        root.path()
            .join(".grok/sessions/workspace/empty-husk/summary.json"),
        serde_json::to_vec(&json!({
            "info": {"id": "empty-husk", "cwd": cwd},
            "num_messages": 0,
            "num_chat_messages": 0
        }))
        .unwrap(),
    )
    .unwrap();
    let fixture = root.path().join("grok-fixture");
    std::fs::write(&fixture, include_str!("fixtures/grok-native-history.py")).unwrap();
    std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("HOME", root.path())
        .env("PATH", "/usr/bin:/bin")
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_GROK_PATH", &fixture)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, _inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let call = |method: &'static str, params: Value| {
        let rpc = rpc.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(20), rpc.call(method, params))
                .await
                .unwrap()
                .unwrap()
        }
    };
    let catalog = call("nativeHistory.list", json!({"agent": "grok"})).await;
    let sessions = catalog["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 3, "{catalog}");
    assert_eq!(sessions[2]["identity"]["nativeSessionId"], "disk-only-1");
    assert_eq!(sessions[2]["title"], "Kept on disk");
    assert_eq!(sessions[2]["workspacePath"], cwd);
    assert!(
        !catalog.to_string().contains("empty-husk"),
        "an unprompted directory stays out of the catalog"
    );
    let read = call(
        "nativeHistory.read",
        json!({"identity": {"agent": "grok", "transport": "acp", "nativeSessionId": "disk-only-1"}}),
    )
    .await;
    assert_eq!(read["session"]["title"], "Kept on disk");
    let calls: Vec<Value> = std::fs::read_to_string(root.path().join("calls.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(
        calls.iter().any(|call| {
            call["method"] == "session/load"
                && call["params"]["sessionId"] == "disk-only-1"
                && call["params"]["cwd"] == cwd
        }),
        "load uses the cwd stored in the summary: {calls:?}"
    );
    let _ = call("agentd.shutdown", json!({})).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
}

/// `nativeHistory.delete` is Grok's `_x.ai/session/delete`. A history row uses
/// a short-lived reader that does not load the session. An open conversation
/// is deleted on the process that holds it. A path-shaped id never starts a
/// process.
#[tokio::test]
async fn grok_history_delete_uses_the_holder_when_the_conversation_is_open() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("grok-work")).unwrap();
    let fixture = root.path().join("grok-fixture");
    std::fs::write(&fixture, include_str!("fixtures/grok-native-history.py")).unwrap();
    std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("HOME", root.path())
        .env("PATH", "/usr/bin:/bin")
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_GROK_PATH", &fixture)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, _inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let call = |method: &'static str, params: Value| {
        let rpc = rpc.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(20), rpc.call(method, params))
                .await
                .unwrap()
        }
    };
    let calls = || -> Vec<Value> {
        std::fs::read_to_string(root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    };
    let pids = || -> Vec<String> {
        std::fs::read_to_string(root.path().join("reader-pids"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    };
    let identity = |id: &str| json!({"identity": {"agent": "grok", "transport": "acp", "nativeSessionId": id}});

    for id in ["../x", "a/b", r"a\b", ".", ".."] {
        let refused = call("nativeHistory.delete", identity(id)).await;
        assert!(
            refused.is_err(),
            "a path-shaped id is refused before a process starts: {id}"
        );
    }
    let other = call(
        "nativeHistory.delete",
        json!({"identity": {"agent": "muse", "transport": "msp", "nativeSessionId": "original-native-id"}}),
    )
    .await;
    let other = other.expect_err("a non-UUID Muse id is refused before any lookup");
    assert!(
        other.to_string().contains("canonical conversation UUID"),
        "{other}"
    );
    let child_id = "01a12600-0000-7000-8000-0000000000aa";
    let record = root
        .path()
        .join(".grok/sessions/cwd/parent-session/subagents")
        .join(child_id);
    let sibling = root.path().join(".grok/sessions/cwd").join(child_id);
    std::fs::create_dir_all(&record).unwrap();
    std::fs::create_dir_all(&sibling).unwrap();
    std::fs::write(
        sibling.join("summary.json"),
        r#"{"session_kind":"subagent","info":{"id":"01a12600-0000-7000-8000-0000000000aa"}}"#,
    )
    .unwrap();
    let removed = call("nativeHistory.delete", identity(child_id))
        .await
        .expect("a subagent directory is removed without a vendor call");
    assert_eq!(removed, json!({"success": true}));
    assert!(!record.exists(), "the parent's subagents record stays");
    assert!(!sibling.exists(), "the child's session directory stays");
    assert!(
        pids().is_empty(),
        "removing a subagent starts no Grok process: {:?}",
        pids()
    );
    assert!(
        !std::fs::read_to_string(root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .contains("_x.ai/session/delete"),
        "a subagent delete is not sent to Grok"
    );

    let real_parent_child = "01a12600-0000-7000-8000-0000000000ab";
    let non_subagent_sibling = "01a12600-0000-7000-8000-0000000000ac";
    for id in [real_parent_child, non_subagent_sibling] {
        std::fs::create_dir_all(
            root.path()
                .join(".grok/sessions/cwd/grok-native-2/subagents")
                .join(id),
        )
        .unwrap();
        std::fs::create_dir_all(root.path().join(".grok/sessions/cwd").join(id)).unwrap();
    }
    std::fs::write(
        root.path()
            .join(".grok/sessions/cwd")
            .join(real_parent_child)
            .join("summary.json"),
        r#"{"session_kind":"subagent"}"#,
    )
    .unwrap();
    std::fs::write(
        root.path()
            .join(".grok/sessions/cwd")
            .join(non_subagent_sibling)
            .join("summary.json"),
        r#"{"generated_title":"ordinary conversation"}"#,
    )
    .unwrap();

    let removed = call("nativeHistory.delete", identity("grok-native-2"))
        .await
        .expect("an unloaded id deletes through the reader");
    assert_eq!(removed, json!({"success": true}));
    assert!(
        !root
            .path()
            .join(".grok/sessions/cwd")
            .join(real_parent_child)
            .exists(),
        "a genuine subagent sibling is removed with its parent"
    );
    assert!(
        root.path()
            .join(".grok/sessions/cwd")
            .join(non_subagent_sibling)
            .join("summary.json")
            .is_file(),
        "a sibling conversation without subagent session_kind is preserved"
    );
    let unloaded: Vec<_> = calls()
        .into_iter()
        .filter(|call| call["params"]["sessionId"] == "grok-native-2")
        .collect();
    assert_eq!(unloaded.len(), 1, "{unloaded:?}");
    assert_eq!(unloaded[0]["method"], "_x.ai/session/delete");
    let reader_pid = unloaded[0]["pid"].clone();
    let logged = calls();
    let reader_methods: Vec<_> = logged
        .iter()
        .filter(|call| call["pid"] == reader_pid)
        .filter_map(|call| call["method"].as_str())
        .collect();
    assert_eq!(
        reader_methods,
        ["initialize", "_x.ai/session/delete"],
        "the reader does not load the session it deletes: {reader_methods:?}"
    );

    let unknown = call(
        "nativeHistory.delete",
        identity("01a12600-0000-7000-8000-000000000000"),
    )
    .await
    .expect("an unknown id is the vendor's idempotent success");
    assert_eq!(unknown, json!({"success": true}));

    let refused = call("nativeHistory.delete", identity("refuse-delete"))
        .await
        .expect_err("success false is a refusal");
    assert!(refused.to_string().contains("did not delete"), "{refused}");

    let kept = identity("grok-native-1");
    let imported = call("nativeHistory.import", kept.clone())
        .await
        .expect("import");
    let before_open = pids();
    let opened = call(
        "session.open",
        json!({"sessionId": imported["session"]["sessionId"]}),
    )
    .await
    .expect("open");
    assert_eq!(opened["nativeResumed"], true);
    let holder_pids: Vec<_> = pids()
        .into_iter()
        .filter(|pid| !before_open.contains(pid))
        .collect();
    assert!(
        !holder_pids.is_empty(),
        "opening starts the holding process"
    );
    let after_open = pids();
    let setup_prompts = calls()
        .iter()
        .filter(|c| c["method"] == "session/prompt")
        .count();
    assert_eq!(
        setup_prompts, 1,
        "opening applies the missing-mode asking fallback with one local command"
    );
    let deleted = call("nativeHistory.delete", kept)
        .await
        .expect("the open conversation deletes on its own process");
    assert_eq!(deleted, json!({"success": true}));
    assert_eq!(
        pids(),
        after_open,
        "deleting the open conversation starts no second process"
    );
    let holder_delete = calls()
        .into_iter()
        .rev()
        .find(|call| {
            call["method"] == "_x.ai/session/delete"
                && call["params"]["sessionId"] == "grok-native-1"
        })
        .expect("delete was sent");
    assert!(
        holder_pids
            .iter()
            .any(|pid| holder_delete["pid"].as_u64() == pid.parse().ok()),
        "delete went to {holder_pids:?}, call was {holder_delete}"
    );
    assert!(
        calls()
            .iter()
            .filter(|c| c["method"] == "session/prompt")
            .count()
            == setup_prompts,
        "delete is not a prompt"
    );

    let session_id = imported["session"]["sessionId"].clone();
    let refused = call(
        "turn.start",
        json!({"sessionId": session_id, "prompt": "hello"}),
    )
    .await
    .expect_err("a deleted open conversation takes no further message");
    assert!(
        refused
            .to_string()
            .contains("will not send it another message"),
        "{refused}"
    );
    assert!(
        calls()
            .iter()
            .filter(|c| c["method"] == "session/prompt")
            .count()
            == setup_prompts,
        "the refusal is not sent to Grok"
    );
    let events = call(
        "session.events",
        json!({"sessionId": session_id, "afterSeq": 0}),
    )
    .await
    .expect("events");
    let notice = events["events"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|event| {
            event["event"]["type"] == "notice"
                && event["event"]["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("will not send it another message"))
        })
        .expect("the open conversation is told its history is gone");
    assert!(
        notice["turnId"].as_str().is_some(),
        "the notice stays on the last turn, where the transcript shows it: {notice}"
    );
    let closed = "This Grok Build conversation was deleted from Grok Build's own history. Synchord kept this transcript and will not send it another message.";
    let live = call("session.snapshot", json!({"sessionId": session_id}))
        .await
        .expect("snapshot");
    assert_eq!(
        live["messagesClosed"], closed,
        "the open snapshot says why it no longer accepts messages"
    );

    let before_reopen = calls().len();
    let pids_before_reopen = pids();
    call("session.close", json!({"sessionId": session_id}))
        .await
        .expect("close");
    let recorded = call(
        "session.open",
        json!({"sessionId": session_id, "deferStart": true}),
    )
    .await
    .expect("cold open from the record");
    assert_eq!(recorded["dormant"], true);
    assert_eq!(
        recorded["snapshot"]["messagesClosed"], closed,
        "a cold open from the record still carries the reason"
    );
    assert_eq!(
        pids(),
        pids_before_reopen,
        "reading the record starts no Grok process"
    );
    let resumed = call("session.open", json!({"sessionId": session_id}))
        .await
        .expect("reopen");
    assert_eq!(resumed["snapshot"]["messagesClosed"], closed);
    let refused = call(
        "turn.start",
        json!({"sessionId": session_id, "prompt": "again"}),
    )
    .await
    .expect_err("a reopened deleted conversation still takes no message");
    assert!(
        refused
            .to_string()
            .contains("will not send it another message"),
        "{refused}"
    );
    let sent: Vec<_> = calls()
        .into_iter()
        .skip(before_reopen)
        .filter(|call| {
            matches!(
                call["method"].as_str(),
                Some("session/load" | "session/new" | "session/prompt")
            )
        })
        .collect();
    assert!(
        sent.is_empty(),
        "reopening a closed conversation does not load, replace, or prompt: {sent:?}"
    );

    let _ = call("agentd.shutdown", json!({})).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    for pid in pids() {
        assert!(stops(&pid).await, "Grok process {pid} leaked");
    }
}

const MUSE_ID: &str = "01a12675-2416-79b2-9f1a-059374ec4fdc";
const MUSE_NEIGHBOR: &str = "01a12675-2416-79b2-9f1a-059374ec4f00";

fn seed_muse_store(root: &std::path::Path) {
    let session = root
        .join(".local/share/muse/sessions/2026/10/11")
        .join(MUSE_ID);
    std::fs::create_dir_all(session.join("tool-outputs")).unwrap();
    std::fs::write(session.join("session.jsonl"), "record").unwrap();
    std::fs::write(session.join(".session.lock"), "").unwrap();
    let view = root
        .join(".local/share/muse/sessions/.msp-view-g6")
        .join(MUSE_ID);
    std::fs::create_dir_all(&view).unwrap();
    std::fs::write(view.join("HEAD.json"), "head").unwrap();
    let neighbor = root
        .join(".local/share/muse/sessions/2026/10/11")
        .join(MUSE_NEIGHBOR);
    std::fs::create_dir_all(&neighbor).unwrap();
    std::fs::write(neighbor.join("session.jsonl"), "neighbor").unwrap();
}

/// `nativeHistory.delete` for Muse removes the conversation directory and
/// its cached view from the data home, and only those: a neighbor keeps
/// every byte, and a second delete reports it missing. The harness home
/// is a temp dir, so no real conversation is at stake, and the shape
/// starts no Muse process.
#[tokio::test]
async fn muse_history_delete_removes_the_conversation_and_its_cached_view() {
    let root = tempfile::tempdir().unwrap();
    seed_muse_store(root.path());
    let (_child, rpc, _inbox) = Harness::start(root.path(), "inline");
    let call = |method: &'static str, params: Value| {
        let rpc = rpc.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(20), rpc.call(method, params))
                .await
                .unwrap()
        }
    };
    let removed = call(
        "nativeHistory.delete",
        json!({"identity": {"agent": "muse", "transport": "msp", "nativeSessionId": MUSE_ID}}),
    )
    .await
    .unwrap();
    assert_eq!(removed["success"], true);
    assert_eq!(removed["operation"], "delete");
    assert_eq!(removed["reversible"], false);
    assert_eq!(removed["removed"].as_array().unwrap().len(), 2);
    assert!(removed["retained"].as_array().unwrap().len() >= 2);
    assert!(
        removed
            .get("warnings")
            .is_none_or(|warnings| warnings.as_array().is_some_and(Vec::is_empty)),
        "{removed}"
    );
    let sessions = root.path().join(".local/share/muse/sessions");
    assert!(!sessions.join("2026/10/11").join(MUSE_ID).exists());
    assert!(!sessions.join(".msp-view-g6").join(MUSE_ID).exists());
    assert_eq!(
        std::fs::read_to_string(
            sessions
                .join("2026/10/11")
                .join(MUSE_NEIGHBOR)
                .join("session.jsonl")
        )
        .unwrap(),
        "neighbor"
    );
    let missing = call(
        "nativeHistory.delete",
        json!({"identity": {"agent": "muse", "transport": "msp", "nativeSessionId": MUSE_ID}}),
    )
    .await;
    let missing = missing.expect_err("a deleted conversation reports missing");
    assert!(missing.to_string().contains("was not found"), "{missing}");
}

/// A blank query is `session/list`'s page, then the conversations on disk
/// that page left out, newest first (Windows' 1.0.70 left out every one). A text query reads those files and does not start Grok.
#[tokio::test]
async fn grok_history_search_reads_session_files_and_the_blank_catalog_adds_what_list_left_out() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("grok-work")).unwrap();
    let fixture = root.path().join("grok-fixture");
    std::fs::write(&fixture, include_str!("fixtures/grok-native-history.py")).unwrap();
    std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o700)).unwrap();
    let plant = |id: &str, title: &str, updated: &str, chat: &str| {
        let dir = root.path().join(".grok/sessions/workspace").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("summary.json"),
            serde_json::to_vec(&json!({
                "info": {"id": id, "cwd": "/tmp/grok-search-workspace"},
                "generated_title": title,
                "updated_at": updated,
                "session_summary": "session-summary-only-token"
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(dir.join("chat_history.jsonl"), chat).unwrap();
    };
    // Directory order is aaa then zzz. Recency is the other way.
    plant(
        "aaa-old",
        "其他",
        "2026-01-15T00:00:00Z",
        "{\"type\":\"user\",\"content\":\"请看解析器 shared-token\"}\n",
    );
    plant(
        "zzz-new",
        "Parser notes",
        "2026-08-01T00:00:00Z",
        "{\"type\":\"assistant\",\"content\":\"Explain the parser shared-token\"}\n",
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("HOME", root.path())
        .env("PATH", "/usr/bin:/bin")
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_GROK_PATH", &fixture)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, _inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let call = |method: &'static str, params: Value| {
        let rpc = rpc.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(20), rpc.call(method, params))
                .await
                .unwrap()
        }
    };
    let log = || std::fs::read_to_string(root.path().join("calls.jsonl")).unwrap_or_default();
    let pids = || std::fs::read_to_string(root.path().join("reader-pids")).unwrap_or_default();
    let initialized = call("agentd.initialize", json!({"protocolVersion": 1}))
        .await
        .unwrap();
    let offers = initialized["capabilities"]["nativeHistory"]
        .as_array()
        .unwrap();
    let offer = |agent: &str| offers.iter().find(|offer| offer["agent"] == agent).unwrap();
    assert_eq!(offer("grok")["search"], true);
    assert_eq!(offer("claude")["search"], true);
    let workspace = root.path().join("grok-work");
    let expected = json!({
        "sessions": [
            {
                "identity": {"agent": "grok", "transport": "acp", "nativeSessionId": "grok-native-1"},
                "title": "Grok history example",
                "workspacePath": workspace.to_string_lossy(),
                "updatedAt": "2026-09-24T05:57:16Z",
                "busy": false
            },
            {
                "identity": {"agent": "grok", "transport": "acp", "nativeSessionId": "grok-native-2"},
                "title": "grok-native-2",
                "workspacePath": "/nonexistent-grok-dir",
                "busy": false
            },
            {
                "identity": {"agent": "grok", "transport": "acp", "nativeSessionId": "zzz-new"},
                "title": "Parser notes",
                "workspacePath": "/tmp/grok-search-workspace",
                "updatedAt": "2026-08-01T00:00:00Z",
                "busy": false
            },
            {
                "identity": {"agent": "grok", "transport": "acp", "nativeSessionId": "aaa-old"},
                "title": "其他",
                "workspacePath": "/tmp/grok-search-workspace",
                "updatedAt": "2026-01-15T00:00:00Z",
                "busy": false
            }
        ]
    });
    let catalog = call("nativeHistory.list", json!({"agent": "grok"}))
        .await
        .unwrap();
    assert_eq!(
        catalog, expected,
        "the vendor's page, then the planted chats it left out"
    );
    let blank = call(
        "nativeHistory.list",
        json!({"agent": "grok", "query": "  "}),
    )
    .await
    .unwrap();
    assert_eq!(blank, expected);
    let listed = log();
    assert!(listed.contains("session/list"));
    assert!(!listed.contains("session/search"));
    let readers = pids();
    assert!(!readers.is_empty());

    let searched = call(
        "nativeHistory.list",
        json!({"agent": "grok", "query": "shared-token"}),
    )
    .await
    .unwrap();
    assert_eq!(
        searched["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["identity"]["nativeSessionId"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["zzz-new", "aaa-old"]
    );
    assert!(searched.get("notes").is_none());
    assert!(searched.get("nextCursor").is_none());
    assert_eq!(log(), listed, "a query does not start the Grok reader");
    assert_eq!(pids(), readers);
    let english = call(
        "nativeHistory.list",
        json!({"agent": "grok", "query": "PARSER"}),
    )
    .await
    .unwrap();
    assert_eq!(english["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(
        english["sessions"][0]["identity"]["nativeSessionId"],
        "zzz-new"
    );
    assert_eq!(english["sessions"][0]["title"], "Parser notes");
    let chinese = call(
        "nativeHistory.list",
        json!({"agent": "grok", "query": "解析器"}),
    )
    .await
    .unwrap();
    assert_eq!(chinese["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(
        chinese["sessions"][0]["identity"]["nativeSessionId"],
        "aaa-old"
    );
    let hidden = call(
        "nativeHistory.list",
        json!({"agent": "grok", "query": "session-summary-only-token"}),
    )
    .await
    .unwrap();
    assert_eq!(hidden["sessions"].as_array().unwrap().len(), 0);
    assert_eq!(log(), listed);
    assert_eq!(pids(), readers);

    let cursor = format!(
        "grok:v1:{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(br#"{"offset":0,"query":"shared-token"}"#)
    );
    let reused = call(
        "nativeHistory.list",
        json!({"agent": "grok", "query": "SHARED-TOKEN", "cursor": &cursor}),
    )
    .await
    .unwrap();
    assert_eq!(reused["sessions"].as_array().unwrap().len(), 2);
    let mismatched = call(
        "nativeHistory.list",
        json!({"agent": "grok", "query": "解析器", "cursor": &cursor}),
    )
    .await
    .expect_err("another query cannot reuse this cursor");
    assert!(
        mismatched
            .to_string()
            .contains("does not match this search"),
        "{mismatched}"
    );
    let blank_cursor = call(
        "nativeHistory.list",
        json!({"agent": "grok", "cursor": &cursor}),
    )
    .await
    .expect_err("a search cursor is not a session/list cursor");
    assert!(
        blank_cursor
            .to_string()
            .contains("does not match this search"),
        "{blank_cursor}"
    );
    assert_eq!(log(), listed, "a rejected cursor starts no reader");
    assert_eq!(pids(), readers);
    let _ = call("agentd.shutdown", json!({})).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
}

fn seed_muse_search_bodies(root: &std::path::Path) {
    let day = root.join(".local/share/muse/sessions/2026/10/11");
    let write = |id: &str, body: &str| {
        let session = day.join(id);
        std::fs::create_dir_all(&session).unwrap();
        std::fs::write(session.join("session.jsonl"), body).unwrap();
    };
    write(
        "search-007",
        "{\"payload_type\":\"runtime.session\",\"payload\":{\"kind\":\"run\",\"event\":{\"kind\":\"assistant_message_committed\",\"text\":\"A garden GnOmE story\"}}}\n",
    );
    write(
        "search-009",
        "{\"payload_type\":\"runtime.user_intent.accepted\",\"payload\":{\"model_messages\":[{\"content\":[{\"kind\":\"text\",\"text\":\"中文正文番茄炒蛋\"}]}],\"refill_blocks\":[{\"kind\":\"text\",\"text\":\"中文正文番茄炒蛋\"}]}}\n",
    );
    // search-011 keeps no transcript: it matches on titles only, never errors.
    let mut big = String::from(
        "{\"payload_type\":\"runtime.session\",\"payload\":{\"kind\":\"run\",\"event\":{\"kind\":\"started\",\"prompt\":\"nearbyword\"}}}\n",
    );
    let filler = "{\"payload_type\":\"runtime.session\",\"payload\":{\"kind\":\"run\",\"event\":{\"kind\":\"status\"}}}\n";
    while big.len() < 2_100_000 {
        big.push_str(filler);
    }
    big.push_str("{\"payload_type\":\"runtime.session\",\"payload\":{\"kind\":\"run\",\"event\":{\"kind\":\"assistant_message_committed\",\"text\":\"fillerfar\"}}}\n");
    write("search-013", &big);
}

/// Without a query the Muse catalog is the vendor page untouched: the
/// exact canonical bytes the interface already renders, cursor
/// included. A blank query is the same listing.
#[tokio::test]
async fn muse_list_without_query_returns_the_vendor_page_byte_identical() {
    let h = Harness::new("inline");
    let root = h.root.path().to_string_lossy().into_owned();
    let expected = json!({
        "sessions": [{
            "identity": {"agent": "muse", "transport": "msp", "nativeSessionId": "original-native-id"},
            "title": "A CLI conversation",
            "workspacePath": root,
            "updatedAt": "2026-09-22T00:00:00Z",
            "model": "fixture-model",
            "busy": false,
        }],
        "nextCursor": "opaque:next",
    });
    let plain = h.call("nativeHistory.list", json!({"agent":"muse"})).await;
    assert_eq!(plain.to_string(), expected.to_string(), "{plain}");
    let blank = h
        .call("nativeHistory.list", json!({"agent":"muse","query":"  "}))
        .await;
    assert_eq!(blank.to_string(), expected.to_string(), "{blank}");
}

/// A query searches titles and message text before pagination: matches
/// keep catalog order across pages, in both languages, and a missing
/// transcript never errors.
#[tokio::test]
async fn muse_search_matches_titles_and_bodies_in_catalog_order() {
    let h = Harness::new("search-many");
    seed_muse_search_bodies(h.root.path());
    let ids = |page: &Value| {
        page["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|session| {
                session["identity"]["nativeSessionId"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect::<Vec<_>>()
    };
    let all: Vec<String> = (0..120).map(|i| format!("search-{i:03}")).collect();
    // Case-insensitive across the whole catalog, over two pages; the
    // cursor binds the normalized query, so another case still pages.
    let first = h
        .call(
            "nativeHistory.list",
            json!({"agent":"muse","query":"garden"}),
        )
        .await;
    assert_eq!(ids(&first), all[..100]);
    assert!(
        first
            .get("notes")
            .is_none_or(|notes| notes.as_array().is_some_and(Vec::is_empty)),
        "{first}"
    );
    let cursor = first["nextCursor"].clone();
    let second = h
        .call(
            "nativeHistory.list",
            json!({"agent":"muse","query":"GARDEN","cursor":cursor}),
        )
        .await;
    assert_eq!(ids(&second), all[100..]);
    assert!(second.get("nextCursor").is_none(), "{second}");
    // A title-only subset keeps order on one page.
    let logs = h
        .call("nativeHistory.list", json!({"agent":"muse","query":"log"}))
        .await;
    let expected_logs: Vec<String> = (0..120)
        .step_by(2)
        .map(|i| format!("search-{i:03}"))
        .collect();
    assert_eq!(ids(&logs), expected_logs);
    assert!(logs.get("nextCursor").is_none(), "{logs}");
    // Body-only: search-007 matches, transcript-less search-011 does not.
    let gnome = h
        .call(
            "nativeHistory.list",
            json!({"agent":"muse","query":"gnome"}),
        )
        .await;
    assert_eq!(ids(&gnome), ["search-007"]);
    // Chinese in a title and in a body.
    let chinese = h
        .call("nativeHistory.list", json!({"agent":"muse","query":"中文"}))
        .await;
    assert_eq!(ids(&chinese), ["search-005", "search-009"]);
}

/// A transcript longer than the search reads is searched over its
/// newest part and says so; text before the cap never matches.
#[tokio::test]
async fn muse_search_notes_a_transcript_past_its_read_cap() {
    let h = Harness::new("search-many");
    seed_muse_search_bodies(h.root.path());
    let note = "Muse Code history search reads only the newest 2 MiB of a conversation's message text; older parts were not searched.";
    let old = h
        .call(
            "nativeHistory.list",
            json!({"agent":"muse","query":"nearbyword"}),
        )
        .await;
    assert!(old["sessions"].as_array().unwrap().is_empty(), "{old}");
    assert_eq!(old["notes"], json!([note]), "{old}");
    let new = h
        .call(
            "nativeHistory.list",
            json!({"agent":"muse","query":"fillerfar"}),
        )
        .await;
    assert_eq!(
        new["sessions"][0]["identity"]["nativeSessionId"],
        "search-013"
    );
    assert_eq!(new["notes"], json!([note]), "{new}");
}

/// Only message text matches: a field name stored in every seeded
/// transcript finds nothing.
#[tokio::test]
async fn muse_search_ignores_field_names_and_metadata() {
    let h = Harness::new("search-many");
    seed_muse_search_bodies(h.root.path());
    let keys = h
        .call(
            "nativeHistory.list",
            json!({"agent":"muse","query":"payload_type"}),
        )
        .await;
    assert!(keys["sessions"].as_array().unwrap().is_empty(), "{keys}");
    let kinds = h
        .call(
            "nativeHistory.list",
            json!({"agent":"muse","query":"assistant_message_committed"}),
        )
        .await;
    assert!(kinds["sessions"].as_array().unwrap().is_empty(), "{kinds}");
}

/// A search cursor belongs to its query: another query is refused, and
/// a foreign cursor is invalid.
#[tokio::test]
async fn muse_search_cursor_rejects_another_query() {
    let h = Harness::new("search-many");
    let first = h
        .call(
            "nativeHistory.list",
            json!({"agent":"muse","query":"garden"}),
        )
        .await;
    let cursor = first["nextCursor"].clone();
    let call = |params: Value| {
        let rpc = h.rpc.clone();
        async move {
            tokio::time::timeout(
                Duration::from_secs(10),
                rpc.call("nativeHistory.list", params),
            )
            .await
            .unwrap()
        }
    };
    let wrong = call(json!({"agent":"muse","query":"notes","cursor":cursor}))
        .await
        .unwrap_err();
    assert!(
        wrong.to_string().contains("does not match this search"),
        "{wrong}"
    );
    let bogus = call(json!({"agent":"muse","query":"garden","cursor":"bogus"}))
        .await
        .unwrap_err();
    assert!(
        bogus
            .to_string()
            .contains("Invalid Muse Code history cursor"),
        "{bogus}"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn grok_disk_preview_leaves_directory_untouched_and_external_holder_blocks_deletion() {
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("grok-work");
    std::fs::create_dir_all(&workspace).unwrap();
    let cwd = workspace.to_string_lossy().into_owned();
    let session_id = "01a205fe-5029-75e0-9ee1-eb023362854e";
    let session_dir = root
        .path()
        .join(".grok/sessions/workspace")
        .join(session_id);
    std::fs::create_dir_all(&session_dir).unwrap();
    let summary_bytes = serde_json::to_vec(&json!({
        "info": {"id": session_id, "cwd": cwd},
        "generated_title": "Live TUI session",
        "updated_at": "2026-11-23T01:20:19Z",
        "num_messages": 4,
        "num_chat_messages": 2
    }))
    .unwrap();
    let updates_bytes = format!(
        "{}\n{}\n",
        json!({
            "timestamp": 1795396819,
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": {"type": "text", "text": "TUI_TURN_ONE"},
                    "_meta": {"promptIndex": 0}
                }
            }
        }),
        json!({
            "timestamp": 1795396819,
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "TUI_REPLY_ONE"}
                }
            }
        }),
    )
    .into_bytes();
    std::fs::write(session_dir.join("summary.json"), &summary_bytes).unwrap();
    std::fs::write(session_dir.join("updates.jsonl"), &updates_bytes).unwrap();
    std::fs::write(session_dir.join("events.jsonl"), b"{}\n").unwrap();

    let fixture = root.path().join("grok-fixture");
    std::fs::write(&fixture, include_str!("fixtures/grok-native-history.py")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("HOME", root.path())
        .env("PATH", "/usr/bin:/bin")
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_GROK_PATH", &fixture)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, _inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let call = |method: &'static str, params: Value| {
        let rpc = rpc.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(20), rpc.call(method, params))
                .await
                .unwrap()
        }
    };
    let ident = json!({"agent": "grok", "transport": "acp", "nativeSessionId": session_id});

    // Hold `events.jsonl` open from this test process (outside `agentd`'s process tree),
    // matching how an open `grok` TUI or external `grok agent` holds its session.
    let held_events = std::fs::OpenOptions::new()
        .append(true)
        .open(session_dir.join("events.jsonl"))
        .unwrap();
    let summary_mtime_before = std::fs::metadata(session_dir.join("summary.json"))
        .unwrap()
        .modified()
        .unwrap();
    let updates_mtime_before = std::fs::metadata(session_dir.join("updates.jsonl"))
        .unwrap()
        .modified()
        .unwrap();

    // 1. Disk preview starts zero Grok processes, leaves files & mtimes untouched,
    //    and reports the external holder PID as busy.
    let preview = call("nativeHistory.read", json!({"identity": ident}))
        .await
        .expect("disk preview succeeds while held elsewhere");
    assert!(
        !root.path().join("reader-pids").exists(),
        "disk preview must not spawn a Grok HistoryReader process"
    );
    assert_eq!(preview["session"]["busy"], true);
    let own_pid = std::process::id().to_string();
    assert!(
        preview["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note.as_str().unwrap_or_default().contains(&own_pid)),
        "preview notes must name the holding PID: {}",
        preview["notes"]
    );
    assert_eq!(
        std::fs::read(session_dir.join("summary.json")).unwrap(),
        summary_bytes
    );
    assert_eq!(
        std::fs::read(session_dir.join("updates.jsonl")).unwrap(),
        updates_bytes
    );
    assert_eq!(
        std::fs::metadata(session_dir.join("summary.json"))
            .unwrap()
            .modified()
            .unwrap(),
        summary_mtime_before
    );
    assert_eq!(
        std::fs::metadata(session_dir.join("updates.jsonl"))
            .unwrap()
            .modified()
            .unwrap(),
        updates_mtime_before
    );

    // 2. Listing also marks the held session `busy: true`.
    let listed = call("nativeHistory.list", json!({"agent": "grok"}))
        .await
        .unwrap();
    let held_row = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["identity"]["nativeSessionId"] == session_id)
        .expect("disk session is listed");
    assert_eq!(held_row["busy"], true);

    // 3. Importing and deleting (single and batch) are refused while held elsewhere.
    let import_err = call("nativeHistory.import", json!({"identity": ident}))
        .await
        .expect_err("continuing a session open elsewhere is refused");
    assert!(
        import_err
            .to_string()
            .contains("current client before importing"),
        "{import_err}"
    );

    let del_err = call("nativeHistory.delete", json!({"identity": ident}))
        .await
        .expect_err("deleting a session open elsewhere is refused");
    assert!(
        del_err
            .to_string()
            .contains("open in another Grok Build process"),
        "{del_err}"
    );
    let batch = call("nativeHistory.deleteMany", json!({"identities": [ident]}))
        .await
        .unwrap();
    assert_eq!(batch["results"][0]["status"], "refused");
    assert!(
        batch["results"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("open in another Grok Build process")
    );
    assert!(
        session_dir.join("summary.json").is_file(),
        "session directory stays intact"
    );

    // 4. Once the external process closes `events.jsonl`, deletion succeeds.
    drop(held_events);
    let deleted = call("nativeHistory.delete", json!({"identity": ident}))
        .await
        .expect("closed session deletes cleanly");
    assert_eq!(deleted, json!({"success": true}));

    let _ = call("agentd.shutdown", json!({})).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
}
