//! Multi-turn saved side conversations (/btw) for Antigravity server sessions.
#![cfg(unix)]
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{path::PathBuf, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcNotification, connect_rpc};
use tokio::{
    process::{Child, Command},
    sync::Mutex,
    time::timeout,
};

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    rpc: RpcClient,
    notifications: Mutex<tokio::sync::mpsc::Receiver<RpcNotification>>,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let (child, rpc, notifications) = Self::spawn(root.path());
        std::fs::write(root.path().join("fixture-auth"), "").unwrap();
        Self {
            root,
            child,
            rpc,
            notifications: Mutex::new(notifications),
        }
    }

    fn spawn(
        root: &std::path::Path,
    ) -> (
        Child,
        RpcClient,
        tokio::sync::mpsc::Receiver<RpcNotification>,
    ) {
        use std::os::unix::fs::PermissionsExt;
        let fixture =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/antigravity-server.py");
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let retired_cli = bin.join("agy");
        if !retired_cli.exists() {
            std::fs::write(&retired_cli, "#!/bin/sh\nexit 1\n").unwrap();
            std::fs::set_permissions(&retired_cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env(
                "PATH",
                std::env::join_paths([bin.as_path(), "/usr/bin".as_ref(), "/bin".as_ref()])
                    .unwrap(),
            )
            .env("HOME", root)
            .env("SYNCHORD_STATE_DIR", root.join("state"))
            .env("SYNCHORD_ANTIGRAVITY_SERVER_PATH", fixture)
            .env("SYNCHORD_ANTIGRAVITY_PATH", retired_cli)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let (notif_tx, notif_rx) = tokio::sync::mpsc::channel(256);
        tokio::spawn(async move {
            while let Some(frame) = inbox.recv().await {
                if let RpcInbound::Notification(n) = frame {
                    let _ = notif_tx.send(n).await;
                }
            }
        });
        (child, rpc, notif_rx)
    }

    async fn restart(&mut self) {
        self.call("agentd.shutdown", json!({})).await;
        assert!(
            timeout(Duration::from_secs(10), self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
        let (child, rpc, rx) = Self::spawn(self.root.path());
        self.child = child;
        self.rpc = rpc;
        self.notifications = Mutex::new(rx);
    }

    async fn try_call(&self, method: &str, body: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(15), self.rpc.call(method, body))
            .await
            .unwrap_or_else(|_| panic!("timed out calling {method}"))
            .map_err(|e| e.to_string())
    }

    async fn call(&self, method: &str, body: Value) -> Value {
        self.try_call(method, body).await.unwrap()
    }

    async fn create_parent(&self) -> (Value, PathBuf) {
        let workspace = self.root.path().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&workspace).unwrap();
        let created = self
            .call(
                "session.create",
                json!({
                    "agent": "antigravity",
                    "transport": "antigravity_server",
                    "workspacePath": workspace,
                    "model": "Gemini 3.6 Flash (Low)"
                }),
            )
            .await;
        (created, workspace)
    }

    async fn wait_turn_done(&self, session_id: &Value, turn_id: &Value) -> Vec<Value> {
        timeout(Duration::from_secs(15), async {
            loop {
                let events = self
                    .call(
                        "session.events",
                        json!({"sessionId": session_id, "afterSeq": 0}),
                    )
                    .await["events"]
                    .as_array()
                    .unwrap()
                    .clone();
                if events
                    .iter()
                    .any(|e| e["turnId"] == *turn_id && e["event"]["type"] == "turn_completed")
                {
                    return events;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("turn completion")
    }

    async fn wait_side_turn_done(
        &self,
        parent: &Value,
        side: &Value,
        turn_id: &Value,
    ) -> Vec<Value> {
        timeout(Duration::from_secs(15), async {
            loop {
                let read = self
                    .call(
                        "session.side.read",
                        json!({"sessionId": parent, "sideSessionId": side, "afterSeq": 0}),
                    )
                    .await;
                let events = read["side"]["events"].as_array().unwrap().clone();
                if events
                    .iter()
                    .any(|e| e["turnId"] == *turn_id && e["event"]["type"] == "turn_completed")
                {
                    return events;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("side turn completion")
    }

    fn requests(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("fixture-requests"))
            .unwrap_or_default()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect()
    }

    async fn stop(mut self) {
        self.call("agentd.shutdown", json!({})).await;
        assert!(
            timeout(Duration::from_secs(10), self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
}

fn push_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

fn push_bytes(out: &mut Vec<u8>, field: u32, payload: &[u8]) {
    push_varint(out, u64::from(field) << 3 | 2);
    push_varint(out, payload.len() as u64);
    out.extend_from_slice(payload);
}

fn raw_summary_blob(trajectory_type: u64, side_ids: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    if !side_ids.is_empty() {
        let mut annotations = Vec::new();
        for id in side_ids {
            push_bytes(&mut annotations, 17, id.as_bytes());
        }
        push_bytes(&mut out, 15, &annotations);
    }
    push_varint(&mut out, u64::from(22u32) << 3);
    push_varint(&mut out, trajectory_type);
    out
}

#[tokio::test]
async fn antigravity_side_supports_running_parent_fork_multi_turn_reopen_and_safe_deletion() {
    let h = Harness::new().await;
    let (created, _workspace) = h.create_parent().await;
    let parent_id = created["snapshot"]["sessionId"].clone();
    let parent_native = h
        .requests()
        .into_iter()
        .find(|r| r["method"] == "StartCascade")
        .unwrap()["body"]["cascadeId"]
        .as_str()
        .unwrap()
        .to_owned();

    // Parent advertises /btw (alias /side).
    let commands = created["snapshot"]["commands"].as_array().unwrap();
    let btw = commands
        .iter()
        .find(|c| c["name"] == "btw")
        .expect("/btw command");
    assert_eq!(btw["action"]["type"], "open_side_conversation");
    assert!(btw["aliases"].as_array().unwrap().contains(&json!("side")));

    // Parent command refusal protects /btw and /side on turn.start; temporary-only save=false refused.
    for cmd in ["/btw quick", "/side quick"] {
        let err = h
            .try_call("turn.start", json!({"sessionId": parent_id, "prompt": cmd}))
            .await
            .unwrap_err();
        assert!(err.contains("session.side.open"), "{err}");
    }
    let save_err = h
        .try_call(
            "session.side.open",
            json!({"sessionId": parent_id, "prompt": "hi", "save": false}),
        )
        .await
        .unwrap_err();
    assert!(save_err.contains("temporary-side"), "{save_err}");

    // Complete Turn 1 on parent so there is a completed turn boundary, then start long Turn 2.
    std::fs::write(
        h.root.path().join("fixture-title"),
        "Inherited parent summary",
    )
    .unwrap();
    let p_turn1 = h
        .call(
            "turn.start",
            json!({"sessionId": parent_id, "prompt": "parent first turn"}),
        )
        .await["turnId"]
        .clone();
    h.wait_turn_done(&parent_id, &p_turn1).await;

    let p_turn2 = h
        .call(
            "turn.start",
            json!({"sessionId": parent_id, "prompt": "hold until released"}),
        )
        .await["turnId"]
        .clone();
    // Ensure parent has entered Turn 2 (running) on server before opening side.
    timeout(Duration::from_secs(10), async {
        loop {
            let events = h
                .call(
                    "session.events",
                    json!({"sessionId": parent_id, "afterSeq": 0}),
                )
                .await["events"]
                .as_array()
                .unwrap()
                .clone();
            if events
                .iter()
                .any(|e| e["turnId"] == p_turn2 && e["event"]["type"] == "turn_started")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    // Open side while parent Turn 2 is running -> must use StartCascade(SIDE_QUESTION, forkFrom at Turn 1 boundary).
    let opened = h
        .call(
            "session.side.open",
            json!({"sessionId": parent_id, "prompt": "first side question"}),
        )
        .await;
    let side_id = opened["side"]["snapshot"]["sessionId"].clone();
    let s_turn1 = opened["turnId"].clone();
    assert_eq!(opened["side"]["parentSessionId"], parent_id);
    assert_eq!(opened["side"]["retention"]["type"], "saved");
    assert!(
        !opened["side"]["snapshot"]["acceptsTurnSteering"]
            .as_bool()
            .unwrap_or(false)
    );
    assert!(
        !opened["side"]["snapshot"]["rewindsConversation"]
            .as_bool()
            .unwrap_or(false)
    );
    assert!(
        !opened["side"]["snapshot"]["acceptsImagePrompts"]
            .as_bool()
            .unwrap_or(false)
    );
    assert!(
        !opened["side"]["snapshot"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["action"]["type"] == "open_side_conversation")
    );

    let s1_events = h.wait_side_turn_done(&parent_id, &side_id, &s_turn1).await;
    assert!(
        s1_events
            .iter()
            .any(|e| e["event"]["type"] == "agent_message_chunk"
                && e["event"]["text"]
                    .as_str()
                    .unwrap()
                    .contains("first side question")),
        "{s1_events:?}"
    );
    // Parent's Turn 1 response ("Hello fixture") must not leak into side transcript.
    assert!(!s1_events.iter().any(|e| {
        e["event"]["text"]
            .as_str()
            .unwrap_or("")
            .contains("Hello fixture")
    }));

    // Multi-turn follow-up while parent Turn 2 is STILL running.
    let s_turn2 = h
        .call(
            "session.side.startTurn",
            json!({"sessionId": parent_id, "sideSessionId": side_id, "prompt": "second side question"}),
        )
        .await["turnId"]
        .clone();
    let s2_events = h.wait_side_turn_done(&parent_id, &side_id, &s_turn2).await;
    assert!(s2_events.iter().any(|e| {
        e["turnId"] == s_turn2
            && e["event"]["text"]
                .as_str()
                .unwrap_or("")
                .contains("second side question")
    }));

    // Release parent Turn 2 and wait for it to finish cleanly.
    std::fs::write(h.root.path().join("fixture-release-turn"), "").unwrap();
    h.wait_turn_done(&parent_id, &p_turn2).await;

    // Inspect StartCascade & annotations requests sent to server.
    let requests = h.requests();
    let side_start = requests
        .iter()
        .find(|r| {
            r["method"] == "StartCascade"
                && r["body"]["trajectoryType"] == "CORTEX_TRAJECTORY_TYPE_SIDE_QUESTION"
        })
        .expect("StartCascade SIDE_QUESTION");
    let side_native = side_start["body"]["cascadeId"].as_str().unwrap().to_owned();
    assert_ne!(side_native, parent_native);
    assert!(side_start["body"].get("parentConversationId").is_none());
    assert_eq!(
        side_start["body"]["baseTrajectoryIdentifier"]["forkFrom"]["cascadeId"],
        parent_native
    );
    assert_eq!(
        side_start["body"]["baseTrajectoryIdentifier"]["forkFrom"]["referenceType"],
        "CORTEX_TRAJECTORY_REFERENCE_TYPE_FORK"
    );
    // Turn 1 had steps [0: USER_INPUT, 1: PLANNER_RESPONSE, 2: RUN_COMMAND], so completed boundary is step 2.
    assert_eq!(
        side_start["body"]["baseTrajectoryIdentifier"]["forkFrom"]["stepIndex"],
        2
    );
    // Permission preset annotation must NOT be sent on a SIDE_QUESTION cascade.
    assert!(!requests.iter().any(|r| {
        r["method"] == "UpdateConversationAnnotations"
            && r["body"]["cascadeId"] == side_native
            && r["body"]["annotations"].get("permissionPreset").is_some()
    }));

    // Side session.sideEvent and session.contextChanged notifications fired automatically.
    let mut saw_side_event = false;
    let mut pushed_side_context: Option<Value> = None;
    timeout(Duration::from_secs(5), async {
        loop {
            {
                let mut rx = h.notifications.lock().await;
                while let Ok(n) = rx.try_recv() {
                    if n.method == "session.sideEvent"
                        && n.params["parentSessionId"] == parent_id
                        && n.params["event"]["sessionId"] == side_id
                    {
                        saw_side_event = true;
                    } else if n.method == "session.contextChanged"
                        && n.params["sessionId"] == side_id
                        && n.params["totalUsage"]["input"] == 10200
                    {
                        pushed_side_context = Some(n.params);
                    }
                }
            }
            if saw_side_event && pushed_side_context.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("expected session.sideEvent and auto-pushed session.contextChanged for side");
    let pushed = pushed_side_context.unwrap();
    // Side ran 2 completed turns (5100 input, 9 output each); parent's 14144 input / 12 output / 1 tool must NOT be mixed in.
    assert_eq!(pushed["usedTokens"], 19535);
    assert_eq!(pushed["lastUsage"]["input"], 5100);
    assert_eq!(pushed["lastUsage"]["output"], 9);
    assert_eq!(pushed["totalUsage"]["input"], 10200);
    assert_eq!(pushed["totalUsage"]["output"], 18);
    assert_eq!(pushed["messageCount"], 4);
    assert_eq!(pushed["toolCallCount"], 0);
    assert_eq!(pushed["compactSupported"], false);

    // Parent's context has its own 2 completed turns (14144 * 2 = 28288 input, 24 output), never the side's 5100 * 2.
    let parent_ctx = h
        .call("session.context", json!({"sessionId": parent_id}))
        .await;
    assert_eq!(parent_ctx["totalUsage"]["input"], 28288);
    assert_eq!(parent_ctx["totalUsage"]["output"], 24);

    // Permission mode change on side is refused cleanly rather than hitting 400 preset error.
    let perm_err = h
        .try_call(
            "session.setConfigOption",
            json!({"sessionId": side_id, "configId": "permission_mode", "value": "full-access"}),
        )
        .await
        .unwrap_err();
    assert!(perm_err.contains("inherit permissions"), "{perm_err}");

    // Test cancelTurn on side Turn 3.
    let _ = std::fs::remove_file(h.root.path().join("fixture-release-turn"));
    let s_turn3 = h
        .call(
            "session.side.startTurn",
            json!({"sessionId": parent_id, "sideSessionId": side_id, "prompt": "hold until released"}),
        )
        .await["turnId"]
        .clone();
    assert_eq!(
        h.call(
            "session.side.cancelTurn",
            json!({"sessionId": parent_id, "sideSessionId": side_id, "turnId": s_turn3}),
        )
        .await["cancelled"],
        true
    );
    let s3_events = h.wait_side_turn_done(&parent_id, &side_id, &s_turn3).await;
    assert!(
        s3_events
            .iter()
            .any(|e| e["turnId"] == s_turn3 && e["event"]["status"] == "cancelled")
    );

    // Close side -> startTurn refused -> reopen or restart service -> reopen without parent open -> follow-up Turn 4.
    assert_eq!(
        h.call(
            "session.side.close",
            json!({"sessionId": parent_id, "sideSessionId": side_id}),
        )
        .await["closed"],
        true
    );
    let closed_err = h
        .try_call(
            "session.side.startTurn",
            json!({"sessionId": parent_id, "sideSessionId": side_id, "prompt": "while closed"}),
        )
        .await
        .unwrap_err();
    assert!(closed_err.contains("Reopen"), "{closed_err}");

    let mut h = h;
    h.restart().await;

    // After service restart (neither parent nor side opened), list + read + passive context work, and parent deletion is refused.
    let closed_side_ctx = h
        .call("session.context", json!({"sessionId": side_id}))
        .await;
    assert_eq!(closed_side_ctx["stale"], true);
    assert_eq!(closed_side_ctx["usedTokens"], 19535);
    assert_eq!(closed_side_ctx["totalUsage"]["input"], 10200);
    assert_eq!(closed_side_ctx["totalUsage"]["output"], 18);

    let listed = h
        .call("session.side.list", json!({"sessionId": parent_id}))
        .await;
    let sides = listed["sides"].as_array().unwrap();
    assert_eq!(sides.len(), 1);
    assert_eq!(sides[0]["sessionId"], side_id);
    assert_eq!(sides[0]["attachedToSessionId"], parent_id);
    assert_eq!(sides[0]["title"], "first side question");

    let parent_del_err = h
        .try_call("session.delete", json!({"sessionId": parent_id}))
        .await
        .unwrap_err();
    assert!(
        parent_del_err.contains("saved side conversations first"),
        "{parent_del_err}"
    );

    let native_del_err = h
        .try_call(
            "nativeHistory.delete",
            json!({
                "identity": {
                    "agent": "antigravity",
                    "transport": "antigravity_server",
                    "nativeSessionId": parent_native
                }
            }),
        )
        .await
        .unwrap_err();
    assert!(
        native_del_err.contains("saved side conversations before"),
        "{native_del_err}"
    );

    // Reopen side directly (parent stays closed!) and send follow-up Turn 4.
    let reopened = h
        .call(
            "session.side.reopen",
            json!({"sessionId": parent_id, "sideSessionId": side_id}),
        )
        .await;
    assert_eq!(reopened["side"]["snapshot"]["sessionId"], side_id);
    assert_eq!(reopened["side"]["retention"]["type"], "saved");

    // Nested side inside reopened side is refused.
    let nested_err = h
        .try_call(
            "session.side.open",
            json!({"sessionId": side_id, "prompt": "nested"}),
        )
        .await
        .unwrap_err();
    assert!(nested_err.contains("cannot be opened"), "{nested_err}");

    let s_turn4 = h
        .call(
            "session.side.startTurn",
            json!({"sessionId": parent_id, "sideSessionId": side_id, "prompt": "after restart follow up"}),
        )
        .await["turnId"]
        .clone();
    let s4_events = h.wait_side_turn_done(&parent_id, &side_id, &s_turn4).await;
    assert!(s4_events.iter().any(|e| {
        e["turnId"] == s_turn4
            && e["event"]["text"]
                .as_str()
                .unwrap_or("")
                .contains("after restart follow up")
    }));

    // Close first side, open parent cleanly, open a second side when parent is IDLE (uses {"cascadeId": parent_native}).
    h.call(
        "session.side.close",
        json!({"sessionId": parent_id, "sideSessionId": side_id}),
    )
    .await;
    h.call("session.open", json!({"sessionId": parent_id}))
        .await;
    let opened2 = h
        .call(
            "session.side.open",
            json!({"sessionId": parent_id, "prompt": "idle parent side"}),
        )
        .await;
    let side2_id = opened2["side"]["snapshot"]["sessionId"].clone();
    let s2_turn1 = opened2["turnId"].clone();
    h.wait_side_turn_done(&parent_id, &side2_id, &s2_turn1)
        .await;

    let idle_side_start = h
        .requests()
        .into_iter()
        .rev()
        .find(|r| {
            r["method"] == "StartCascade"
                && r["body"]["trajectoryType"] == "CORTEX_TRAJECTORY_TYPE_SIDE_QUESTION"
        })
        .unwrap();
    assert_eq!(
        idle_side_start["body"]["baseTrajectoryIdentifier"]["cascadeId"],
        parent_native
    );
    assert!(
        idle_side_start["body"]["baseTrajectoryIdentifier"]
            .get("forkFrom")
            .is_none()
    );

    // Delete side 1: if DeleteCascadeTrajectory fails, local record MUST be preserved.
    let db_dir = h
        .root
        .path()
        .join(".gemini/antigravity-synchord/conversations");
    std::fs::create_dir_all(&db_dir).unwrap();
    std::fs::write(db_dir.join(format!("{side_native}.db")), b"synthetic").unwrap();
    std::fs::write(h.root.path().join("fixture-delete-cascade-fails"), "").unwrap();
    let fail_err = h
        .try_call(
            "session.side.delete",
            json!({"sessionId": parent_id, "sideSessionId": side_id}),
        )
        .await
        .unwrap_err();
    assert!(fail_err.contains("saved record was retained"), "{fail_err}");
    std::fs::remove_file(h.root.path().join("fixture-delete-cascade-fails")).unwrap();
    assert_eq!(
        h.call("session.side.list", json!({"sessionId": parent_id}))
            .await["sides"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // If native DB file remains on disk, deletion also refuses and retains local record.
    std::fs::write(h.root.path().join("fixture-delete-leaves-database"), "").unwrap();
    let db_err = h
        .try_call(
            "session.side.delete",
            json!({"sessionId": parent_id, "sideSessionId": side_id}),
        )
        .await
        .unwrap_err();
    assert!(db_err.contains("database remains"), "{db_err}");
    std::fs::remove_file(h.root.path().join("fixture-delete-leaves-database")).unwrap();

    // Remove native DB and delete side 1 + side 2 cleanly.
    std::fs::write(db_dir.join(format!("{side_native}.db")), b"synthetic").unwrap();
    let deleted1 = h
        .call(
            "session.side.delete",
            json!({"sessionId": parent_id, "sideSessionId": side_id}),
        )
        .await;
    assert_eq!(deleted1["deleted"], true);
    assert!(!db_dir.join(format!("{side_native}.db")).exists());
    assert!(h.requests().iter().any(|r| {
        r["method"] == "DeleteCascadeTrajectory" && r["body"]["cascadeId"] == side_native
    }));

    let deleted2 = h
        .call(
            "session.side.delete",
            json!({"sessionId": parent_id, "sideSessionId": side2_id}),
        )
        .await;
    assert_eq!(deleted2["deleted"], true);
    assert_eq!(
        h.call("session.side.list", json!({"sessionId": parent_id}))
            .await["sides"],
        json!([])
    );

    // Check nativeHistory.list filtering for server summaries.
    let catalog_path = h
        .root
        .path()
        .join(".gemini/antigravity-synchord/conversation_summaries.db");
    let conn = Connection::open(&catalog_path).unwrap();
    conn.execute_batch(include_str!("fixtures/antigravity-native-history.sql"))
        .unwrap();
    std::fs::write(db_dir.join(format!("{parent_native}.db")), b"synthetic").unwrap();
    let side2_native = idle_side_start["body"]["cascadeId"].as_str().unwrap();
    std::fs::write(db_dir.join(format!("{side2_native}.db")), b"synthetic").unwrap();
    let parent_blob = raw_summary_blob(4, &[&side_native]);
    let side2_blob = raw_summary_blob(22, &[]);
    let plain_blob = raw_summary_blob(4, &[]);
    conn.execute(
        "INSERT OR REPLACE INTO conversation_summaries
            (conversation_id, title, preview, workspace_uris, last_modified_time, last_user_input_time, status, raw_summary)
         VALUES (?1, 'Visible parent', '', '[]', '2026-11-18T00:00:00Z', '', 'CASCADE_RUN_STATUS_IDLE', ?2),
                (?3, 'Hidden side by parent annotation', '', '[]', '2026-11-18T00:01:00Z', '', 'CASCADE_RUN_STATUS_IDLE', ?4),
                (?5, 'Hidden side by type', '', '[]', '2026-11-18T00:02:00Z', '', 'CASCADE_RUN_STATUS_IDLE', ?6)",
        rusqlite::params![parent_native, parent_blob, side_native, plain_blob, side2_native, side2_blob],
    )
    .unwrap();
    drop(conn);
    let listed_history = h
        .call(
            "nativeHistory.list",
            json!({"agent": "antigravity", "sourceId": "server"}),
        )
        .await;
    let listed_ids: Vec<&str> = listed_history["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["identity"]["nativeSessionId"].as_str().unwrap())
        .collect();
    assert_eq!(listed_ids, vec![parent_native.as_str()]);

    // Finally, parent deletion succeeds after all saved sides are deleted.
    assert_eq!(
        h.call("session.delete", json!({"sessionId": parent_id}))
            .await["deleted"],
        true
    );

    h.stop().await;
}

#[tokio::test]
async fn opening_side_on_running_first_turn_is_refused_until_completed_turn_exists() {
    let h = Harness::new().await;
    let (created, _) = h.create_parent().await;
    let parent_id = created["snapshot"]["sessionId"].clone();
    let turn1 = h
        .call(
            "turn.start",
            json!({"sessionId": parent_id, "prompt": "hold until released"}),
        )
        .await["turnId"]
        .clone();
    timeout(Duration::from_secs(10), async {
        loop {
            let events = h
                .call(
                    "session.events",
                    json!({"sessionId": parent_id, "afterSeq": 0}),
                )
                .await["events"]
                .as_array()
                .unwrap()
                .clone();
            if events
                .iter()
                .any(|e| e["turnId"] == turn1 && e["event"]["type"] == "turn_started")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    let err = h
        .try_call(
            "session.side.open",
            json!({"sessionId": parent_id, "prompt": "too early"}),
        )
        .await
        .unwrap_err();
    assert!(err.contains("finish before opening"), "{err}");

    std::fs::write(h.root.path().join("fixture-release-turn"), "").unwrap();
    h.wait_turn_done(&parent_id, &turn1).await;
    h.stop().await;
}
