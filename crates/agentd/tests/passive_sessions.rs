//! Isolated production RPC dispatch. No vendor, account, credential or network.
use base64::Engine;
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use synchord_protocol::{UserSettings, WorkspaceRootId, connect_rpc};
use tokio::{process::Command, time::timeout};

#[tokio::test]
async fn catalog_inspection_and_history_preserve_identity_files_and_full_tail() {
    let root = tempfile::tempdir().unwrap();
    let state_dir = root.path().join("state");
    std::fs::create_dir_all(state_dir.join("snapshots")).unwrap();
    std::fs::create_dir(state_dir.join("events")).unwrap();
    let workspace = WorkspaceRootId::new();
    let routes = [
        ("codex", "native"),
        ("claude", "native"),
        ("antigravity", "native"),
        ("grok", "acp"),
        ("muse", "msp"),
        ("claude", "acp"),
    ];
    let sessions: Vec<_> = routes.iter().enumerate().map(|(i, (agent, transport))| json!({
        "sessionId":format!("saved-{i}"), "workspaceRoot":workspace, "workspacePath":root.path(),
        "agent":agent,"transport":transport,"agentVersion":"fixture", "nativeSessionId":format!("original-{i}"),
        "title":format!("Conversation {i}"), "favorite":i==0, "archived":i==1,
        "createdAtUnixMs":1,"updatedAtUnixMs":if i==0 { 2 } else { 1 }
    })).collect();
    let state = json!({"schemaVersion":1,"settings":UserSettings::default(),
        "projects":[{"workspaceRoot":workspace,"workspacePath":root.path(),"lastOpenedAtUnixMs":1}],"sessions":sessions});
    let index = state_dir.join("state.json");
    std::fs::write(&index, serde_json::to_vec(&state).unwrap()).unwrap();
    let path = |id: &str, folder: &str, extension: &str| {
        state_dir.join(folder).join(format!(
            "{}.{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(id),
            extension
        ))
    };
    // A legacy snapshot must migrate in memory without being replaced on disk.
    let legacy = path("saved-1", "snapshots", "json");
    let retained_worktree = root.path().join("kept-worktree");
    std::fs::create_dir(&retained_worktree).unwrap();
    let legacy_bytes = serde_json::to_vec(&json!({"sessionId":"saved-1", "workspaceRoot":workspace,
        "workspacePath":retained_worktree, "seq":0, "runtime":"ready", "configOptions":[],"commands":[],"turns":[]})).unwrap();
    std::fs::write(&legacy, &legacy_bytes).unwrap();
    let journal = path("saved-0", "events", "jsonl");
    let mut lines =
        vec![json!({"schemaVersion":1,"sessionId":"saved-0","compactedThrough":0}).to_string()];
    for seq in 1..=1100 {
        let event = if seq == 1 {
            json!({"type":"turn_started","prompt":"Keep this turn", "attachments":[]})
        } else {
            json!({"type":"agent_message_chunk","text":format!("part-{seq}")})
        };
        lines.push(
            json!({"sessionId":"saved-0","seq":seq,"turnId":"interrupted","event":event})
                .to_string(),
        );
    }
    let journal_bytes = format!("{}\n", lines.join("\n")).into_bytes();
    std::fs::write(&journal, &journal_bytes).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
    command.env_clear();
    #[cfg(windows)]
    command.env("SystemRoot", std::env::var("SystemRoot").unwrap());
    let mut child = command
        .arg("--stdio")
        .env("SYNCHORD_STATE_DIR", &state_dir)
        .env("HOME", root.path())
        .env("USERPROFILE", root.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (client, mut inbox) =
        connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    client.call("agentd.initialize", json!({})).await.unwrap();
    let before_index = std::fs::read(&index).unwrap();
    let list: Value = client.call("session.list", json!({})).await.unwrap();
    assert!(list.get("settings").is_none());
    assert_eq!(list["sessions"].as_array().unwrap().len(), 6);
    assert_eq!(list["sessions"][0]["sessionId"], "saved-0");
    assert_eq!(list["sessions"][1]["archived"], true);
    for item in list["sessions"].as_array().unwrap() {
        assert_eq!(item["live"], false);
        assert!(item.get("nativeSessionId").is_none());
        assert!(item.get("queuedPrompts").is_none());
    }
    assert_eq!(list["sessions"][5]["runtime"], "exited");
    assert!(
        list["sessions"][5]["unavailableReason"]
            .as_str()
            .unwrap()
            .contains("retired")
    );
    let view: Value = client
        .call("session.inspect", json!({"sessionId":"saved-0"}))
        .await
        .unwrap();
    assert_eq!(
        view["snapshot"]["seq"], 1100,
        "inspection lost the tail after the first page"
    );
    assert_eq!(view["snapshot"]["turns"][0]["status"], "cancelled");
    assert_eq!(view["snapshot"]["runtime"], "ready");
    let archived: Value = client
        .call("session.inspect", json!({"sessionId":"saved-1"}))
        .await
        .unwrap();
    assert_eq!(
        archived["snapshot"]["workspacePath"],
        retained_worktree.to_str().unwrap()
    );
    assert_eq!(
        archived["session"]["workspacePath"],
        root.path().to_str().unwrap()
    );
    let first: Value = client
        .call(
            "session.events",
            json!({"sessionId":"saved-0","afterSeq":0}),
        )
        .await
        .unwrap();
    assert_eq!(first["events"].as_array().unwrap().len(), 1024);
    assert_eq!(first["hasMore"], true);
    let second: Value = client
        .call(
            "session.events",
            json!({"sessionId":"saved-0","afterSeq":1024}),
        )
        .await
        .unwrap();
    assert_eq!(second["events"].as_array().unwrap().len(), 76);
    assert_eq!(second["events"][0]["seq"], 1025);
    assert_eq!(second["hasMore"], false);
    // Cached dormant metadata must notice a changed journal.
    lines.push(json!({"sessionId":"saved-0","seq":1101,"turnId":"interrupted","event":{"type":"turn_completed","status":"completed","stop_reason":"done"}}).to_string());
    let updated_journal = format!("{}\n", lines.join("\n")).into_bytes();
    std::fs::write(&journal, &updated_journal).unwrap();
    let updated: Value = client.call("session.list", json!({})).await.unwrap();
    assert_eq!(updated["sessions"][0]["seq"], 1101);
    for (method, params) in [
        ("session.list", json!({"launch":true})),
        ("session.inspect", json!({"sessionId":"missing"})),
        (
            "session.inspect",
            json!({"sessionId":"saved-1","deferStart":true}),
        ),
    ] {
        assert!(client.call(method, params).await.is_err());
    }
    assert_eq!(std::fs::read(&legacy).unwrap(), legacy_bytes);
    assert_eq!(std::fs::read(&index).unwrap(), before_index);
    assert_eq!(std::fs::read(&journal).unwrap(), updated_journal);
    assert_eq!(
        std::fs::read_dir(state_dir.join("events")).unwrap().count(),
        1,
        "a read initialized another journal"
    );
    // A corrupt recorded snapshot stays intact; passive reads do not quarantine it.
    let corrupt = path("saved-2", "snapshots", "json");
    std::fs::write(&corrupt, b"broken").unwrap();
    assert!(
        client
            .call("session.inspect", json!({"sessionId":"saved-2"}))
            .await
            .is_err()
    );
    let broken: Value = client.call("session.list", json!({})).await.unwrap();
    assert_eq!(broken["sessions"][2]["runtime"], "protocol_error");
    assert_eq!(std::fs::read(&corrupt).unwrap(), b"broken");
    assert_eq!(
        std::fs::read_dir(state_dir.join("snapshots"))
            .unwrap()
            .count(),
        2
    );
    client.call("agentd.shutdown", json!({})).await.unwrap();
    timeout(Duration::from_secs(5), child.wait())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn interrupted_turn_and_approval_survive_a_partial_journal_tail_and_second_restart() {
    let root = tempfile::tempdir().unwrap();
    let state_dir = root.path().join("state");
    std::fs::create_dir_all(state_dir.join("events")).unwrap();
    let workspace = WorkspaceRootId::new();
    let id = "crashed-session";
    let state = json!({"schemaVersion":1,"settings":UserSettings::default(),
        "projects":[{"workspaceRoot":workspace,"workspacePath":root.path(),"lastOpenedAtUnixMs":1}],
        "sessions":[{"sessionId":id,"workspaceRoot":workspace,"workspacePath":root.path(),
            "agent":"codex","transport":"native","agentVersion":"fixture",
            "nativeSessionId":"native-original","createdAtUnixMs":1,"updatedAtUnixMs":1}]});
    std::fs::write(
        state_dir.join("state.json"),
        serde_json::to_vec(&state).unwrap(),
    )
    .unwrap();
    let journal = state_dir.join("events").join(format!(
        "{}.jsonl",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(id)
    ));
    let lines = [
        json!({"schemaVersion":1,"sessionId":id,"compactedThrough":0}),
        json!({"sessionId":id,"seq":1,"turnId":"crashed-turn",
            "event":{"type":"turn_started","prompt":"Keep this turn","attachments":[]}}),
        json!({"sessionId":id,"seq":2,"turnId":"crashed-turn",
            "event":{"type":"approval_requested","approval_id":"approval-before-crash",
                "title":"Write a file","options":[]}}),
    ];
    let mut partial = lines
        .iter()
        .map(|line| format!("{line}\n"))
        .collect::<String>()
        .into_bytes();
    partial.extend_from_slice(b"{\"sessionId\":\"unfinished-\xe4\xb8");
    std::fs::write(&journal, &partial).unwrap();

    for restart in 0..2 {
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command.env_clear();
        #[cfg(windows)]
        command.env("SystemRoot", std::env::var("SystemRoot").unwrap());
        let mut child = command
            .arg("--stdio")
            .env("SYNCHORD_STATE_DIR", &state_dir)
            .env("HOME", root.path())
            .env("USERPROFILE", root.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        client.call("agentd.initialize", json!({})).await.unwrap();

        if restart == 0 {
            let listed: Value = client.call("session.list", json!({})).await.unwrap();
            assert_eq!(listed["sessions"][0]["sessionId"], id);
            assert_eq!(listed["sessions"][0]["runtime"], "ready");
            let before: Value = client
                .call("session.events", json!({"sessionId":id,"afterSeq":0}))
                .await
                .unwrap();
            assert_eq!(before["events"].as_array().unwrap().len(), 2);
            assert_eq!(std::fs::read(&journal).unwrap(), partial);
        }
        let opened: Value = client
            .call("session.open", json!({"sessionId":id,"deferStart":true}))
            .await
            .unwrap();
        assert_eq!(opened["dormant"], true);
        assert_eq!(opened["interruptedTurn"], restart == 0);
        assert_eq!(opened["pendingApprovalsDropped"], restart == 0);
        assert_eq!(opened["snapshot"]["turns"][0]["status"], "cancelled");
        let events: Value = client
            .call("session.events", json!({"sessionId":id,"afterSeq":0}))
            .await
            .unwrap();
        let events = events["events"].as_array().unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[2]["turnId"], "crashed-turn");
        assert_eq!(events[2]["event"]["type"], "turn_completed");
        assert_eq!(events[2]["event"]["status"], "cancelled");
        assert_eq!(events[2]["event"]["stop_reason"], "service_interrupted");
        assert!(
            !std::fs::read_dir(state_dir.join("events"))
                .unwrap()
                .filter_map(Result::ok)
                .any(|entry| entry.file_name().to_string_lossy().contains(".corrupt-"))
        );
        client.call("agentd.shutdown", json!({})).await.unwrap();
        timeout(Duration::from_secs(5), child.wait())
            .await
            .unwrap()
            .unwrap();
    }
}
