//! Durable annotations and the actual follow-up route, without accounts/models.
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
        .env("PATH", "/usr/bin:/bin")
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
    #[cfg(unix)]
    if root.join("codex").exists() {
        command.env("SYNCHORD_CODEX_PATH", root.join("codex"));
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
    timeout(Duration::from_secs(20), rpc.call(method, params))
        .await
        .unwrap()
        .map_err(|e| e.to_string())
}
async fn stop(child: &mut Child, rpc: &RpcClient) {
    call(rpc, "agentd.shutdown", json!({})).await.unwrap();
    child.wait().await.unwrap();
}
fn target() -> Value {
    json!({"type":"answer","turn_id":"answer-turn","ranges":[{"seq":2,"offset":1,"length":2},{"seq":3,"offset":0,"length":1}]})
}
fn seed(root: &Path) -> Vec<Value> {
    let state = root.join("state");
    std::fs::create_dir_all(state.join("snapshots")).unwrap();
    let project = WorkspaceRootId::new();
    let mut sessions = Vec::new();
    for (agent, transport) in [
        ("codex", "native"),
        ("claude", "native"),
        ("muse", "msp"),
        ("grok", "acp"),
        ("antigravity", "antigravity_server"),
    ] {
        let id = SessionId::new();
        sessions.push(json!({"sessionId":id,"workspaceRoot":project,"workspacePath":root,"agent":agent,"agentVersion":"saved","nativeSessionId":"saved-native","transport":transport,"title":"Saved","createdAtUnixMs":1,"updatedAtUnixMs":1}));
        let record = json!({"schemaVersion":1,"sessionId":id,"seq":4,"snapshot":{"sessionId":id,"workspaceRoot":project,"workspacePath":root,"transport":transport,"seq":4,"runtime":"ready","configOptions":[],"commands":[],"turns":[{"turnId":"answer-turn","status":"completed"}]},"events":[
            {"sessionId":id,"seq":1,"turnId":"answer-turn","event":{"type":"turn_started","prompt":"Question","attachments":[]}},
            {"sessionId":id,"seq":2,"turnId":"answer-turn","event":{"type":"agent_message_chunk","text":"a😀"}},
            {"sessionId":id,"seq":3,"turnId":"answer-turn","event":{"type":"agent_message_chunk","text":"中z"}},
            {"sessionId":id,"seq":4,"turnId":"answer-turn","event":{"type":"turn_completed","status":"completed","stop_reason":"done"}}
        ]});
        std::fs::write(
            state
                .join("snapshots")
                .join(format!("{}.json", URL_SAFE_NO_PAD.encode(id.as_str()))),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
    }
    std::fs::write(state.join("state.json"),serde_json::to_vec(&json!({"schemaVersion":1,"settings":UserSettings::default(),"projects":[{"workspaceRoot":project,"workspacePath":root,"lastOpenedAtUnixMs":1}],"sessions":sessions})).unwrap()).unwrap();
    sessions
}

#[tokio::test]
async fn all_five_agents_keep_scoped_immutable_drafts_across_restart() {
    let root = tempfile::tempdir().unwrap();
    let sessions = seed(root.path());
    let (mut child, rpc) = launch(root.path()).await;
    let mut saved = Vec::new();
    for session in &sessions {
        let id = &session["sessionId"];
        assert!(call(&rpc,"session.feedback.add",json!({"sessionId":id,"revision":0,"target":target(),"selectedText":"forged","comment":"Fix"})).await.unwrap_err().contains("does not match"));
        let added = call(&rpc,"session.feedback.add",json!({"sessionId":id,"revision":0,"target":target(),"selectedText":"😀中","comment":"Explain this"})).await.unwrap();
        assert_eq!(added["revision"], 1);
        assert!(
            call(
                &rpc,
                "session.feedback.remove",
                json!({"sessionId":id,"revision":0,"id":added["drafts"][0]["id"]})
            )
            .await
            .is_err()
        );
        let edited = call(&rpc,"session.feedback.edit",json!({"sessionId":id,"revision":1,"id":added["drafts"][0]["id"],"comment":"Explain precisely"})).await.unwrap();
        assert_eq!(edited["drafts"][0]["target"], target());
        let preview = call(
            &rpc,
            "session.feedback.preview",
            json!({"sessionId":id,"revision":2}),
        )
        .await
        .unwrap();
        assert!(
            preview["prompt"]
                .as_str()
                .unwrap()
                .contains("> 😀中\nYour comment:\n> Explain precisely")
        );
        saved.push(edited);
    }
    assert!(call(&rpc,"session.feedback.remove",json!({"sessionId":sessions[1]["sessionId"],"revision":2,"id":saved[0]["drafts"][0]["id"]})).await.unwrap_err().contains("not found"));
    stop(&mut child, &rpc).await;
    let (mut child, rpc) = launch(root.path()).await;
    for (session, expected) in sessions.iter().zip(&saved) {
        let id = &session["sessionId"];
        assert_eq!(
            &call(&rpc, "session.feedback.list", json!({"sessionId":id}))
                .await
                .unwrap(),
            expected
        );
        // Native absence cannot discard the drafts or silently create a new session.
        assert!(
            call(
                &rpc,
                "session.feedback.send",
                json!({"sessionId":id,"revision":2})
            )
            .await
            .is_err()
        );
        let kept = call(&rpc, "session.feedback.list", json!({"sessionId":id}))
            .await
            .unwrap();
        assert_eq!(kept["drafts"], expected["drafts"]);
        let removed = call(
            &rpc,
            "session.feedback.remove",
            json!({"sessionId":id,"revision":kept["revision"],"id":expected["drafts"][0]["id"]}),
        )
        .await
        .unwrap();
        assert_eq!(removed["drafts"], json!([]));
    }
    stop(&mut child, &rpc).await;
}

#[tokio::test]
async fn rewritten_retracted_rewound_or_incomplete_answers_are_refused() {
    for change in [
        "agent_message_snapshot",
        "turn_retracted",
        "conversation_rewound",
        "unfinished",
        "surrogate",
    ] {
        let root = tempfile::tempdir().unwrap();
        let sessions = seed(root.path());
        let id = &sessions[0]["sessionId"];
        let path = root.path().join("state/snapshots").join(format!(
            "{}.json",
            URL_SAFE_NO_PAD.encode(id.as_str().unwrap())
        ));
        let mut record: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        if change == "unfinished" {
            record["events"].as_array_mut().unwrap().pop();
        } else if change != "surrogate" {
            let event = match change {
                "agent_message_snapshot" => json!({"type":change,"text":"Replacement"}),
                "turn_retracted" => json!({"type":change,"prompt":"Question"}),
                _ => json!({"type":change,"to_before":"answer-turn"}),
            };
            record["events"]
                .as_array_mut()
                .unwrap()
                .push(json!({"sessionId":id,"seq":5,"turnId":"answer-turn","event":event}));
            record["seq"] = json!(5);
            record["snapshot"]["seq"] = json!(5);
        }
        std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        let (mut child, rpc) = launch(root.path()).await;
        let mut t = target();
        if change == "surrogate" {
            t["ranges"][0]["offset"] = json!(2);
            t["ranges"][0]["length"] = json!(1);
        }
        assert!(call(&rpc,"session.feedback.add",json!({"sessionId":id,"revision":0,"target":t,"selectedText":"😀中","comment":"Fix"})).await.is_err(),"{change}");
        stop(&mut child, &rpc).await;
    }
}

#[cfg(unix)]
#[path = "feedback/live.rs"]
mod live;

#[tokio::test]
async fn an_unproven_crash_receipt_retains_drafts_and_never_replays_automatically() {
    let root = tempfile::tempdir().unwrap();
    let sessions = seed(root.path());
    let id = &sessions[0]["sessionId"];
    let (mut child, rpc) = launch(root.path()).await;
    let added = call(&rpc,"session.feedback.add",json!({"sessionId":id,"revision":0,"target":target(),"selectedText":"😀中","comment":"Explain"})).await.unwrap();
    stop(&mut child, &rpc).await;
    let path = root.path().join("state/feedback").join(format!(
        "{}.json",
        URL_SAFE_NO_PAD.encode(id.as_str().unwrap())
    ));
    let mut record: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    record["revision"] = json!(2);
    record["lastSend"] = json!({"id":"crashed-batch","draftRevision":1,"status":"sending"});
    record["sentPrompt"] = json!("Request with no retained acceptance");
    std::fs::write(path, serde_json::to_vec(&record).unwrap()).unwrap();
    let (mut child, rpc) = launch(root.path()).await;
    let recovered = call(&rpc, "session.feedback.list", json!({"sessionId":id}))
        .await
        .unwrap();
    assert_eq!(recovered["lastSend"]["status"], "uncertain");
    assert_eq!(recovered["drafts"], added["drafts"]);
    assert_eq!(
        call(
            &rpc,
            "session.feedback.send",
            json!({"sessionId":id,"revision":1})
        )
        .await
        .unwrap(),
        recovered
    );
    stop(&mut child, &rpc).await;
}
