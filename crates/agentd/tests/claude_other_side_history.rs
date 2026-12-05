//! Finding 1: what one side's Synchord saved is not
//! "another program's" to the other side's service.
//!
//! With both services running, the WSL service reads the Windows user's
//! `.claude` as Claude Code's desktop store (`claudeDesktopStore.ts`), and
//! with WSL in front that read is the whole Windows list History shows
//! (`historySides.ts`). A conversation the Windows service started is filed
//! there as `sdk-cli`, Claude Code's own name for `claude -p`, and is saved
//! only in the Windows service's state. The WSL service knows nothing of
//! that state: it lists the conversation as hidden, "other program", offers
//! its deletion, and deletes the transcript the saved conversation continues
//! from.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::process::{Child, Command};

const ID: &str = "550e8400-e29b-41d4-a716-446655440041";

struct Service {
    child: Child,
    rpc: RpcClient,
    _inbox: RpcInbox,
}

impl Service {
    fn start(home: &Path, state: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", home)
            .env("SYNCHORD_STATE_DIR", state)
            .env("SYNCHORD_CLAUDE_PATH", home.join("missing-claude"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        Self {
            child,
            rpc,
            _inbox: inbox,
        }
    }

    async fn call(&self, method: &str, params: Value) -> Value {
        tokio::time::timeout(Duration::from_secs(15), self.rpc.call(method, params))
            .await
            .unwrap()
            .unwrap()
    }

    async fn stop(mut self) {
        self.call("agentd.shutdown", json!({})).await;
        let _ = tokio::time::timeout(Duration::from_secs(15), self.child.wait()).await;
    }
}

/// A conversation as a Synchord service's own launch files it: every entry
/// names the entrypoint `sdk-cli`.
fn synchord_transcript(cwd: &str) -> String {
    [
        json!({"type":"user","uuid":"u1","parentUuid":null,"entrypoint":"sdk-cli","cwd":cwd,"sessionId":ID,"message":{"role":"user","content":"Windows-side question"}}),
        json!({"type":"assistant","uuid":"a1","parentUuid":"u1","entrypoint":"sdk-cli","cwd":cwd,"sessionId":ID,"message":{"role":"assistant","model":"claude-haiku-4-5","content":[{"type":"text","text":"Windows-side answer"}]}}),
        json!({"type":"last-prompt","lastPrompt":"Windows-side question","leafUuid":"a1","sessionId":ID}),
    ]
    .iter()
    .map(|line| format!("{line}\n"))
    .collect()
}

#[tokio::test]
async fn the_other_sides_saved_conversation_is_not_deleted_as_another_programs() {
    let root = tempfile::tempdir().unwrap();
    // The Windows user's profile: the Windows service's own Claude Code store.
    let windows_home = root.path().join("windows-profile");
    let windows_store = windows_home.join(".claude");
    let project = root.path().join("windows-project");
    std::fs::create_dir_all(&project).unwrap();
    let filed = windows_store.join("projects").join("C--Users-Test-project");
    std::fs::create_dir_all(&filed).unwrap();
    let transcript = filed.join(format!("{ID}.jsonl"));
    std::fs::write(&transcript, synchord_transcript(&project.to_string_lossy())).unwrap();
    let wsl_home = root.path().join("wsl-home");
    std::fs::create_dir_all(&wsl_home).unwrap();

    // The Windows service holds the conversation as one of its own.
    let windows = Service::start(&windows_home, &root.path().join("state-windows"));
    windows.call("agentd.initialize", json!({})).await;
    let identity = json!({"agent":"claude","transport":"native","nativeSessionId":ID});
    let saved = windows
        .call("nativeHistory.import", json!({"identity": identity}))
        .await;
    let saved_id = saved["session"]["sessionId"].as_str().unwrap().to_owned();
    let own = windows
        .call("nativeHistory.list", json!({"agent":"claude"}))
        .await;
    let own_row = own["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["identity"]["nativeSessionId"] == ID)
        .expect("the Windows service lists its own conversation");
    assert_eq!(own_row["importedSessionId"], saved_id.as_str());
    assert!(own_row.get("hiddenReason").is_none_or(Value::is_null));

    // The WSL service reads the same store as Claude Code's desktop store.
    let wsl = Service::start(&wsl_home, &root.path().join("state-wsl"));
    wsl.call(
        "agentd.initialize",
        json!({"nativeHistoryLocations":[{"agent":"claude","sourceId":"desktop","directory":windows_store}]}),
    )
    .await;
    let listed = wsl
        .call(
            "nativeHistory.list",
            json!({"agent":"claude","sourceId":"desktop","includeHidden":true}),
        )
        .await;
    let row = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["identity"]["nativeSessionId"] == format!("desktop:{ID}"))
        .expect("the WSL service lists the Windows store's conversation")
        .clone();
    let answer = tokio::time::timeout(
        Duration::from_secs(15),
        wsl.rpc.call(
            "nativeHistory.delete",
            json!({"identity": row["identity"], "nativeClientsClosed": true}),
        ),
    )
    .await
    .unwrap();

    // The Windows service still has the conversation saved; what it continues
    // from must still be there.
    let still = windows
        .call("nativeHistory.list", json!({"agent":"claude"}))
        .await;
    let kept = transcript.exists();
    wsl.stop().await;
    windows.stop().await;
    assert!(
        kept,
        "the WSL-side service listed the Windows-side service's saved conversation as {} and deleted its transcript (answer: {answer:?}); the Windows side now lists {} of it",
        row["hiddenReason"],
        still["sessions"].as_array().map_or(0, |rows| rows
            .iter()
            .filter(|row| row["identity"]["nativeSessionId"] == ID)
            .count())
    );
}

fn transcript_with(id: &str, entrypoint: &str, cwd: &str, prompt: &str) -> String {
    [
        json!({"type":"user","uuid":"u1","parentUuid":null,"entrypoint":entrypoint,"cwd":cwd,"sessionId":id,"message":{"role":"user","content":prompt}}),
        json!({"type":"assistant","uuid":"a1","parentUuid":"u1","entrypoint":entrypoint,"cwd":cwd,"sessionId":id,"message":{"role":"assistant","model":"claude-haiku-4-5","content":[{"type":"text","text":"Answer"}]}}),
        json!({"type":"last-prompt","lastPrompt":prompt,"leafUuid":"a1","sessionId":id}),
    ]
    .iter()
    .map(|line| format!("{line}\n"))
    .collect()
}

#[tokio::test]
async fn other_program_rows_in_desktop_store_still_list_but_refuse_delete_while_gone_from_desktop_still_deletes()
 {
    let root = tempfile::tempdir().unwrap();
    let windows_store = root.path().join("windows-profile/.claude");
    let filed = windows_store.join("projects/C--Users-Test-project");
    std::fs::create_dir_all(&filed).unwrap();
    let project = root.path().join("windows-project");
    std::fs::create_dir_all(&project).unwrap();
    let cwd = project.to_string_lossy();

    let other_program_id = ID;
    let gone_id = "550e8400-e29b-41d4-a716-446655440042";
    let kept_desktop_id = "550e8400-e29b-41d4-a716-446655440043";
    let other_path = filed.join(format!("{other_program_id}.jsonl"));
    let gone_path = filed.join(format!("{gone_id}.jsonl"));
    let kept_path = filed.join(format!("{kept_desktop_id}.jsonl"));
    std::fs::write(
        &other_path,
        transcript_with(other_program_id, "sdk-cli", &cwd, "Programmatic question"),
    )
    .unwrap();
    std::fs::write(
        &gone_path,
        transcript_with(gone_id, "claude-desktop", &cwd, "Deleted in desktop app"),
    )
    .unwrap();
    std::fs::write(
        &kept_path,
        transcript_with(
            kept_desktop_id,
            "claude-desktop",
            &cwd,
            "Still in desktop app",
        ),
    )
    .unwrap();

    // Desktop app list only contains kept_desktop_id, so gone_id is GoneFromDesktop.
    let desktop_list = root.path().join("claude-code-sessions/acc/org");
    std::fs::create_dir_all(&desktop_list).unwrap();
    std::fs::write(
        desktop_list.join("local_1.json"),
        json!({"cliSessionId": kept_desktop_id}).to_string(),
    )
    .unwrap();

    let wsl_home = root.path().join("wsl-home");
    std::fs::create_dir_all(&wsl_home).unwrap();
    let wsl = Service::start(&wsl_home, &root.path().join("state-wsl"));
    wsl.call(
        "agentd.initialize",
        json!({
            "nativeHistoryLocations": [
                {"agent": "claude", "sourceId": "desktop", "directory": windows_store},
                {"agent": "claude", "sourceId": "desktop-list", "directory": root.path().join("claude-code-sessions")},
            ]
        }),
    )
    .await;

    // Without includeHidden, neither OtherProgram nor GoneFromDesktop is shown.
    let plain = wsl
        .call(
            "nativeHistory.list",
            json!({"agent": "claude", "sourceId": "desktop"}),
        )
        .await;
    let plain_ids: Vec<&str> = plain["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["identity"]["nativeSessionId"].as_str())
        .collect();
    assert_eq!(plain_ids, [format!("desktop:{kept_desktop_id}")]);

    // With includeHidden, OtherProgram still lists with hiddenReason = "other_program".
    let hidden = wsl
        .call(
            "nativeHistory.list",
            json!({"agent": "claude", "sourceId": "desktop", "includeHidden": true}),
        )
        .await;
    let find_reason = |id: &str| {
        hidden["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["identity"]["nativeSessionId"] == format!("desktop:{id}"))
            .map(|row| row["hiddenReason"].clone())
    };
    assert_eq!(find_reason(other_program_id), Some(json!("other_program")));
    assert_eq!(find_reason(gone_id), Some(json!("gone_from_desktop")));

    // Single delete refuses OtherProgram with a clear reason and keeps the file.
    let err = tokio::time::timeout(
        Duration::from_secs(15),
        wsl.rpc.call(
            "nativeHistory.delete",
            json!({
                "identity": {"agent": "claude", "transport": "native", "nativeSessionId": format!("desktop:{other_program_id}")},
                "nativeClientsClosed": true,
            }),
        ),
    )
    .await
    .unwrap()
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("other side"),
        "expected explanation naming the other side: {err}"
    );
    assert!(other_path.exists());

    // Batch delete refuses OtherProgram while still deleting GoneFromDesktop.
    let batch = wsl
        .call(
            "nativeHistory.deleteMany",
            json!({
                "identities": [
                    {"agent": "claude", "transport": "native", "nativeSessionId": format!("desktop:{other_program_id}")},
                    {"agent": "claude", "transport": "native", "nativeSessionId": format!("desktop:{gone_id}")},
                ],
                "nativeClientsClosed": true,
            }),
        )
        .await;
    let results = batch["results"].as_array().unwrap();
    assert_eq!(results[0]["status"], "refused", "{batch}");
    assert!(
        results[0]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("other side"),
        "{batch}"
    );
    assert_eq!(results[1]["status"], "response", "{batch}");
    assert_eq!(results[1]["response"]["success"], true, "{batch}");
    assert!(other_path.exists());
    assert!(!gone_path.exists());
    assert!(kept_path.exists());

    wsl.stop().await;
}

#[tokio::test]
async fn host_supplied_claimed_native_ids_are_counted_as_claimed_in_desktop_store() {
    let root = tempfile::tempdir().unwrap();
    let windows_store = root.path().join("windows-profile/.claude");
    let filed = windows_store.join("projects/C--Users-Test-project");
    std::fs::create_dir_all(&filed).unwrap();
    let project = root.path().join("windows-project");
    std::fs::create_dir_all(&project).unwrap();
    let cwd = project.to_string_lossy();

    let peer_saved_id = ID;
    let unclaimed_id = "550e8400-e29b-41d4-a716-446655440044";
    let peer_path = filed.join(format!("{peer_saved_id}.jsonl"));
    let unclaimed_path = filed.join(format!("{unclaimed_id}.jsonl"));
    std::fs::write(
        &peer_path,
        transcript_with(peer_saved_id, "sdk-cli", &cwd, "Saved on Windows side"),
    )
    .unwrap();
    std::fs::write(
        &unclaimed_path,
        transcript_with(unclaimed_id, "sdk-cli", &cwd, "Another script"),
    )
    .unwrap();

    let wsl_home = root.path().join("wsl-home");
    std::fs::create_dir_all(&wsl_home).unwrap();
    let wsl = Service::start(&wsl_home, &root.path().join("state-wsl"));
    wsl.call(
        "agentd.initialize",
        json!({
            "nativeHistoryLocations": [{
                "agent": "claude",
                "sourceId": "desktop",
                "directory": windows_store,
                "claimedNativeSessionIds": [peer_saved_id],
            }]
        }),
    )
    .await;

    // Claimed peer conversation shows up in the normal list without hiddenReason.
    let plain = wsl
        .call(
            "nativeHistory.list",
            json!({"agent": "claude", "sourceId": "desktop"}),
        )
        .await;
    let rows = plain["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{plain}");
    assert_eq!(
        rows[0]["identity"]["nativeSessionId"],
        format!("desktop:{peer_saved_id}")
    );
    assert!(rows[0].get("hiddenReason").is_none_or(Value::is_null));

    // With includeHidden, the unclaimed one still shows as other_program while
    // the claimed one has no hiddenReason.
    let all = wsl
        .call(
            "nativeHistory.list",
            json!({"agent": "claude", "sourceId": "desktop", "includeHidden": true}),
        )
        .await;
    let peer_row = all["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["identity"]["nativeSessionId"] == format!("desktop:{peer_saved_id}"))
        .unwrap();
    assert!(peer_row.get("hiddenReason").is_none_or(Value::is_null));
    let unclaimed_row = all["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["identity"]["nativeSessionId"] == format!("desktop:{unclaimed_id}"))
        .unwrap();
    assert_eq!(unclaimed_row["hiddenReason"], "other_program");

    // Neither can be deleted from this service.
    let peer_err = tokio::time::timeout(
        Duration::from_secs(15),
        wsl.rpc.call(
            "nativeHistory.delete",
            json!({"identity": peer_row["identity"], "nativeClientsClosed": true}),
        ),
    )
    .await
    .unwrap()
    .unwrap_err()
    .to_string();
    assert!(peer_err.contains("read-only"), "{peer_err}");
    let unclaimed_err = tokio::time::timeout(
        Duration::from_secs(15),
        wsl.rpc.call(
            "nativeHistory.delete",
            json!({"identity": unclaimed_row["identity"], "nativeClientsClosed": true}),
        ),
    )
    .await
    .unwrap()
    .unwrap_err()
    .to_string();
    assert!(unclaimed_err.contains("other side"), "{unclaimed_err}");
    assert!(peer_path.exists());
    assert!(unclaimed_path.exists());

    // Invalid claimedNativeSessionIds are rejected during agentd.initialize.
    assert!(
        tokio::time::timeout(
            Duration::from_secs(15),
            wsl.rpc.call(
                "agentd.initialize",
                json!({
                    "nativeHistoryLocations": [{
                        "agent": "claude",
                        "sourceId": "desktop",
                        "directory": windows_store,
                        "claimedNativeSessionIds": [""],
                    }]
                }),
            ),
        )
        .await
        .unwrap()
        .is_err()
    );

    wsl.stop().await;
}
