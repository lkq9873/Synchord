//! Retired identities remain readable without starting any vendor process,
//! and conversations with a removed Agent keep their history outside the index.
use base64::Engine;
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use synchord_protocol::{SessionId, UserSettings, WorkspaceRootId, connect_rpc};
use tokio::{process::Command, time::timeout};

#[tokio::test]
async fn retired_routes_refuse_creation_and_open_history_without_replacement() {
    let root = tempfile::tempdir().unwrap();
    let state_dir = root.path().join("state");
    std::fs::create_dir(&state_dir).unwrap();
    let workspace = WorkspaceRootId::new();
    // Retired routes of Agents that remain. Antigravity's ACP route retired
    // on 2026-09-24; print mode retired on 2026-10-07 in favor of
    // the desktop server. Both retain their original opaque IDs.
    let routes = [
        ("claude", "acp"),
        ("codex", "acp"),
        ("muse", "native"),
        ("antigravity", "acp"),
        ("antigravity", "native"),
    ];
    // Agents removed outright on 2026-09-23: Copilot and "My Agents".
    let removed_agents = [("copilot", "acp"), ("custom", "acp")];
    let row = |(agent, transport): &(&str, &str)| {
        let mut row = json!({
            "sessionId":SessionId::new(), "workspaceRoot":workspace,
            "workspacePath":root.path(), "agent":agent,"agentVersion":"saved-version",
            "nativeSessionId":format!("{agent}-original-id"),"transport":transport,
            "title":"Keep my history", "favorite":false, "archived":false, "createdAtUnixMs":1,"updatedAtUnixMs":1
        });
        if *agent == "custom" {
            row["agentDefinitionId"] = json!("local-acp");
        }
        row
    };
    let sessions: Vec<Value> = routes.iter().map(row).collect();
    let removed_sessions: Vec<Value> = removed_agents.iter().map(row).collect();
    let state = json!({
        "schemaVersion":1,"settings":UserSettings::default(),
        "projects":[{"workspaceRoot":workspace,"workspacePath":root.path(),"lastOpenedAtUnixMs":1}],
        "sessions":sessions.iter().chain(&removed_sessions).collect::<Vec<_>>(),"myAgents":[]
    });
    let state_path = state_dir.join("state.json");
    std::fs::write(&state_path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();
    let snapshots = state_dir.join("snapshots");
    std::fs::create_dir(&snapshots).unwrap();
    let snapshot_file = |saved: &Value| {
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(saved["sessionId"].as_str().unwrap());
        snapshots.join(format!("{encoded}.json"))
    };
    for saved in sessions.iter().chain(&removed_sessions) {
        let record = json!({
            "schemaVersion":1,"sessionId":saved["sessionId"],"seq":3,
            "snapshot":{"sessionId":saved["sessionId"],"workspaceRoot":workspace,"workspacePath":root.path(),
                "transport":saved["transport"],"seq":3,"runtime":"ready","configOptions":[],"commands":[],
                "turns":[{"turnId":"old-turn","status":"completed"}]},
            "events":[
                {"sessionId":saved["sessionId"],"seq":1,"turnId":"old-turn","event":{"type":"turn_started","prompt":"Old question","attachments":[]}},
                {"sessionId":saved["sessionId"],"seq":2,"turnId":"old-turn","event":{"type":"agent_message_chunk","text":"Keep this answer"}},
                {"sessionId":saved["sessionId"],"seq":3,"turnId":"old-turn","event":{"type":"turn_completed","status":"completed","stop_reason":"end_turn"}}
            ]
        });
        std::fs::write(snapshot_file(saved), serde_json::to_vec(&record).unwrap()).unwrap();
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"));
    child
        .arg("--stdio")
        .env("HOME", root.path())
        .env("SYNCHORD_STATE_DIR", &state_dir);
    for key in [
        "SYNCHORD_CLAUDE_PATH",
        "SYNCHORD_CODEX_PATH",
        "SYNCHORD_MUSE_PATH",
        "SYNCHORD_CLAUDE_ACP_PATH",
        "SYNCHORD_CODEX_ACP_PATH",
        "SYNCHORD_ANTIGRAVITY_PATH",
        "SYNCHORD_ANTIGRAVITY_ACP_PATH",
        "SYNCHORD_ANTIGRAVITY_SERVER_PATH",
    ] {
        child.env(key, root.path().join("must-not-be-launched"));
    }
    let mut child = child
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (client, _inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    for ((agent, transport), saved) in routes.iter().zip(sessions.iter()) {
        let error = timeout(
            Duration::from_secs(5),
            client.call(
                "session.create",
                json!({"workspacePath":root.path(),"agent":agent,"transport":transport}),
            ),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert!(error.to_string().contains("retired"), "{error}");
        for allow in [false, true] {
            let opened = timeout(
                Duration::from_secs(5),
                client.call(
                    "session.open",
                    json!({"sessionId":saved["sessionId"], "allowReplacement":allow}),
                ),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(
                opened["unavailableReason"]
                    .as_str()
                    .unwrap()
                    .contains("retired"),
                "{opened}"
            );
            assert_eq!(opened["snapshot"]["transport"], *transport);
            assert_eq!(opened["snapshot"]["sessionId"], saved["sessionId"]);
            assert_eq!(opened["snapshot"]["runtime"], "exited");
            assert_eq!(opened["nativeResumed"], false);
            assert_eq!(opened["agent"]["version"], "saved-version");
            let started = client
                .call(
                    "turn.start",
                    json!({"sessionId":saved["sessionId"],"prompt":"must not run"}),
                )
                .await;
            assert!(
                started.is_err(),
                "historical identity acquired a live process"
            );
            let events = client
                .call(
                    "session.events",
                    json!({"sessionId":saved["sessionId"],"afterSeq":0}),
                )
                .await
                .unwrap();
            assert_eq!(opened["snapshot"]["turns"][0]["status"], "completed");
            assert!(events.to_string().contains("Keep this answer"), "{events}");
        }
    }
    for ((agent, transport), saved) in removed_agents.iter().zip(&removed_sessions) {
        let created = client
            .call(
                "session.create",
                json!({"workspacePath":root.path(),"agent":agent,"transport":transport}),
            )
            .await;
        assert!(created.is_err(), "a removed Agent was accepted: {agent}");
        let opened = client
            .call("session.open", json!({"sessionId":saved["sessionId"]}))
            .await;
        assert!(opened.is_err(), "a removed Agent's conversation reopened");
    }
    for target in ["codex_acp", "claude_acp", "copilot_cli", "antigravity_acp"] {
        let response = client
            .call("agent.update.check", json!({"target":target}))
            .await;
        assert!(response.is_err(), "retired wrapper remained installable");
    }
    client.call("agentd.shutdown", json!({})).await.unwrap();
    timeout(Duration::from_secs(5), child.wait())
        .await
        .unwrap()
        .unwrap();
    let after: Value = serde_json::from_slice(&std::fs::read(state_path).unwrap()).unwrap();
    let by_id = |rows: &Value| {
        rows.as_array()
            .unwrap()
            .iter()
            .map(|row| (row["sessionId"].as_str().unwrap().to_owned(), row.clone()))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    assert_eq!(
        by_id(&after["sessions"]),
        by_id(&json!(sessions)),
        "reading retired history changed its identity or content"
    );
    let kept: Value = serde_json::from_slice(
        &std::fs::read(state_dir.join("removed-agent-sessions.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(kept["sessions"], json!(removed_sessions));
    for saved in &removed_sessions {
        assert!(
            snapshot_file(saved).exists(),
            "removed Agent history was pruned"
        );
    }
}
