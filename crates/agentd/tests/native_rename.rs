//! Renaming a live conversation names the Agent's own conversation too, where
//! the Agent keeps a name: Codex's thread, Muse Code's session, Claude Code's
//! session (`rename_session`) and Grok Build's session. Owned stand-ins; no model.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::connect_rpc;
use tokio::{
    process::Command,
    time::{sleep, timeout},
};

/// Rename a fresh conversation of `agent` and return the requests its
/// stand-in received afterwards, having waited for a rename to arrive.
async fn rename(agent: &str, title: &str) -> Vec<Value> {
    let root = tempfile::tempdir().unwrap();
    let (variable, file, transport) = match agent {
        "codex" => ("SYNCHORD_CODEX_PATH", "codex", "native"),
        "muse" => ("SYNCHORD_MUSE_PATH", "muse", "msp"),
        "claude" => ("SYNCHORD_CLAUDE_PATH", "claude", "native"),
        _ => ("SYNCHORD_GROK_PATH", "grok", "acp"),
    };
    let stand_in = root.path().join(file);
    std::fs::write(&stand_in, include_str!("fixtures/session-fork.py")).unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env(variable, &stand_in)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, mut inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    let call = |method: &'static str, params: Value| {
        let rpc = rpc.clone();
        async move {
            timeout(Duration::from_secs(20), rpc.call(method, params))
                .await
                .unwrap()
                .unwrap()
        }
    };
    let created = call(
        "session.create",
        json!({"agent":agent,"workspacePath":root.path(),"transport":transport}),
    )
    .await;
    let session = created["snapshot"]["sessionId"].clone();
    let log = || -> Vec<Value> {
        std::fs::read_to_string(root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter_map(|call| call.get("request").cloned())
            .collect()
    };
    let before = log().len();
    let updated = call("session.update", json!({"sessionId":session,"title":title})).await;
    assert_eq!(updated["title"], title, "Synchord's own title stands");
    // The native rename runs after the answer; give it time to arrive.
    let _ = timeout(Duration::from_millis(1500), async {
        loop {
            if log()[before..].iter().any(|request| {
                matches!(
                    request["method"].as_str(),
                    Some("thread/name/set" | "session/rename" | "_x.ai/session/rename")
                ) || request["request"]["subtype"] == "rename_session"
            }) {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    let after = log()[before..].to_vec();
    call("agentd.shutdown", json!({})).await;
    let _ = timeout(Duration::from_secs(5), child.wait()).await;
    after
}

#[tokio::test]
async fn a_live_codex_thread_is_renamed_with_the_conversation() {
    let requests = rename("codex", "Release checklist").await;
    let set: Vec<&Value> = requests
        .iter()
        .filter(|request| request["method"] == "thread/name/set")
        .collect();
    assert_eq!(set.len(), 1, "{requests:?}");
    assert_eq!(set[0]["params"]["name"], "Release checklist");
    assert_eq!(set[0]["params"]["threadId"], "source-thread");
}

#[tokio::test]
async fn a_live_muse_session_is_renamed_with_the_conversation() {
    let requests = rename("muse", "  Release checklist ").await;
    let renamed: Vec<&Value> = requests
        .iter()
        .filter(|request| request["method"] == "session/rename")
        .collect();
    assert_eq!(renamed.len(), 1, "{requests:?}");
    assert_eq!(renamed[0]["params"]["name"], "Release checklist");
    assert_eq!(renamed[0]["params"]["sessionId"], "source-session");
    assert!(renamed[0]["params"]["commandId"].is_string());
}

#[tokio::test]
async fn a_live_grok_session_is_retitled_with_the_conversation() {
    let requests = rename("grok", "Release checklist").await;
    let renamed: Vec<&Value> = requests
        .iter()
        .filter(|request| request["method"] == "_x.ai/session/rename")
        .collect();
    assert_eq!(renamed.len(), 1, "{requests:?}");
    assert_eq!(renamed[0]["params"]["title"], "Release checklist");
    assert_eq!(renamed[0]["params"]["sessionId"], "source-grok");
}

#[tokio::test]
async fn a_live_claude_code_session_is_renamed_with_the_conversation() {
    let requests = rename("claude", "Release checklist").await;
    let renamed: Vec<&Value> = requests
        .iter()
        .filter(|request| request["request"]["subtype"] == "rename_session")
        .collect();
    assert_eq!(renamed.len(), 1, "{requests:?}");
    assert_eq!(renamed[0]["request"]["title"], "Release checklist");
    assert_eq!(renamed[0]["request"]["source"], "host");
    assert!(
        renamed[0]["request"]["session_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty()),
        "{renamed:?}"
    );
}
