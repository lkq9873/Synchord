//! Search dormant records over production RPC, across all five Agents, without
//! any installed CLI or account. Legacy reads remain byte-for-byte passive.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, SessionId, UserSettings, WorkspaceRootId, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

async fn launch(root: &Path) -> (Child, RpcClient) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
    command
        .arg("--stdio")
        .env_clear()
        .env("HOME", root)
        .env("SYNCHORD_STATE_DIR", root.join("state"));
    if let Some(system) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", system);
    }
    for agent in [
        "CODEX",
        "CLAUDE",
        "MUSE",
        "GROK",
        "ANTIGRAVITY",
        "ANTIGRAVITY_SERVER",
    ] {
        command.env(
            format!("SYNCHORD_{agent}_PATH"),
            root.join("must-not-launch"),
        );
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, mut inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    (child, rpc)
}
async fn call(rpc: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(10), rpc.call(method, params))
        .await
        .unwrap()
        .map_err(|e| e.to_string())
}

#[tokio::test]
async fn all_agents_search_and_jump_dormant_persisted_history_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let state_dir = root.path().join("state");
    std::fs::create_dir_all(state_dir.join("snapshots")).unwrap();
    let project = WorkspaceRootId::new();
    let agents = [
        ("codex", "native"),
        ("claude", "native"),
        ("muse", "msp"),
        ("grok", "acp"),
        ("antigravity", "antigravity_server"),
    ];
    let mut sessions = Vec::new();
    let mut originals = Vec::new();
    for (agent, transport) in agents {
        let id = SessionId::new();
        sessions.push(json!({"sessionId":id,"workspaceRoot":project,"workspacePath":root.path(),"agent":agent,"agentVersion":"saved","nativeSessionId":"private-native-identity","transport":transport,"title":"Saved","createdAtUnixMs":1,"updatedAtUnixMs":1}));
        let record = json!({"schemaVersion":1,"sessionId":id,"seq":5,
        "snapshot":{"sessionId":id,"workspaceRoot":project,"workspacePath":root.path(),"transport":transport,"seq":5,"runtime":"ready","configOptions":[],"commands":[],"turns":[{"turnId":"held-turn","status":"completed"}]},
        "events":[
            {"sessionId":id,"seq":1,"turnId":"held-turn","event":{"type":"turn_started","prompt":"Needle in a question","attachments":[]}},
            {"sessionId":id,"seq":2,"turnId":"held-turn","event":{"type":"agent_message_chunk","text":"streamed nee"}},
            {"sessionId":id,"seq":3,"turnId":"held-turn","event":{"type":"agent_message_chunk","text":"dle in the answer"}},
            {"sessionId":id,"seq":4,"turnId":"held-turn","event":{"type":"agent_thought_chunk","text":"unsearchable needle"}},
            {"sessionId":id,"seq":5,"turnId":"held-turn","event":{"type":"turn_completed","status":"completed","stop_reason":"done"}}
        ]});
        let path = state_dir
            .join("snapshots")
            .join(format!("{}.json", URL_SAFE_NO_PAD.encode(id.as_str())));
        let bytes = serde_json::to_vec(&record).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        originals.push((path, bytes));
    }
    std::fs::write(state_dir.join("state.json"),serde_json::to_vec(&json!({"schemaVersion":1,"settings":UserSettings::default(),"projects":[{"workspaceRoot":project,"workspacePath":root.path(),"lastOpenedAtUnixMs":1}],"sessions":sessions})).unwrap()).unwrap();
    let (mut child, rpc) = launch(root.path()).await;
    let mut hits = Vec::new();
    for saved in &sessions {
        let id = &saved["sessionId"];
        let first = call(
            &rpc,
            "session.searchOccurrences",
            json!({"sessionId":id,"query":"needle","limit":1}),
        )
        .await
        .unwrap();
        assert_eq!(first["occurrences"].as_array().unwrap().len(), 1);
        assert!(first["nextCursor"].is_string());
        let second = call(
            &rpc,
            "session.searchOccurrences",
            json!({"sessionId":id,"query":"needle","limit":1,"cursor":first["nextCursor"]}),
        )
        .await
        .unwrap();
        assert_eq!(second["occurrences"].as_array().unwrap().len(), 1);
        assert!(second["nextCursor"].is_null());
        let hit = &second["occurrences"][0];
        assert_eq!(hit["ranges"].as_array().unwrap().len(), 2);
        assert!(
            !serde_json::to_string(&second)
                .unwrap()
                .contains("private-native-identity")
        );
        hits.push(hit["id"].clone());
    }
    assert!(
        call(
            &rpc,
            "session.readSearchWindow",
            json!({"sessionId":sessions[1]["sessionId"],"occurrenceId":hits[0]})
        )
        .await
        .is_err()
    );
    call(&rpc, "agentd.shutdown", json!({})).await.unwrap();
    child.wait().await.unwrap();
    let (mut child, rpc) = launch(root.path()).await;
    for (saved, hit) in sessions.iter().zip(hits.iter()) {
        let window=call(&rpc,"session.readSearchWindow",json!({"sessionId":saved["sessionId"],"occurrenceId":hit,"beforeEvents":1,"afterEvents":1})).await.unwrap();
        assert_eq!(window["targetSeq"], 3);
        assert_eq!(window["turnStart"]["seq"], 1);
        assert_eq!(window["events"].as_array().unwrap().len(), 3);
        assert_eq!(window["nextAfterSeq"], 4);
        assert!(window["hasMoreBefore"].as_bool().unwrap());
        assert!(window["hasMoreAfter"].as_bool().unwrap());
    }
    for (path, bytes) in originals {
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    call(&rpc, "agentd.shutdown", json!({})).await.unwrap();
    child.wait().await.unwrap();
}
