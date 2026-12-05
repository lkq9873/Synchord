//! It states what should hold and fails on `origin/main` ce155a5d; it
//! goes with the fix.
//!
//! The production service, started once on a state directory of its own. No
//! Agent, no account.

use base64::Engine;
use serde_json::json;
use std::{process::Stdio, time::Duration};
use synchord_protocol::connect_rpc;
use tokio::{process::Command, time::timeout};

/// D1, by way of the index. `state.json` does not parse, so the service
/// starts with an empty index and sets the conversations' files aside in
/// `recovered-<id>`, the team records among them. No team is loaded then, and the sweep that runs
/// before the service answers anything removes every member's worktree as a
/// stray: the one place a member's unmerged changes are.
#[tokio::test]
async fn an_index_that_is_reset_does_not_cost_the_members_their_worktrees() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    // A member's kept worktree, where `team/heads.rs` puts one.
    let worktree = state.join("team-worktrees").join("head-1");
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(worktree.join("unmerged.txt"), "the member's work").unwrap();
    // Its team's record, as `team/record.rs` writes one.
    let lead = "11111111-1111-4111-8111-111111111111";
    let path = worktree.to_string_lossy();
    let record = json!({
        "schemaVersion": 1, "leadSessionId": lead,
        "settings": {"enabled": true, "members": [], "minutesPerHead": 30, "worktrees": true},
        "handlesIssued": 1,
        "heads": [{
            "handle": "h1", "sessionId": "22222222-2222-4222-8222-222222222222", "agent": "codex",
            "title": "Member", "status": "interrupted", "startedAtUnixMs": 1, "finishedAtUnixMs": 2,
            "collected": false,
            "worktree": {"repository": root.path().join("repository").to_string_lossy(),
                "path": path, "workspace": path, "base": ""}
        }]
    });
    let teams = state.join("teams");
    std::fs::create_dir_all(&teams).unwrap();
    let name = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(lead);
    std::fs::write(
        teams.join(format!("{name}.json")),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
    // The index, damaged.
    std::fs::write(state.join("state.json"), "{ damaged").unwrap();

    // Recovery and the next two starts: the warning is no longer present,
    // but the worktrees must still be retained.
    for _ in 0..3 {
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env(
                "SystemRoot",
                std::env::var_os("SystemRoot").unwrap_or_default(),
            )
            .env("USERPROFILE", root.path())
            .env("CODEX_HOME", root.path().join("native"))
            .env("CODEX_SQLITE_HOME", root.path().join("sqlite"))
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", &state)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        timeout(
            Duration::from_secs(30),
            rpc.call("agentd.shutdown", json!({})),
        )
        .await
        .expect("the service answers")
        .unwrap();
        let _ = timeout(Duration::from_secs(10), child.wait()).await;
        assert!(worktree.join("unmerged.txt").exists());
    }

    // The control: this start did reset the index and set the records aside.
    let set_aside = std::fs::read_dir(&state)
        .unwrap()
        .filter_map(Result::ok)
        .any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("recovered-")
                && entry.path().join("teams").is_dir()
        });
    assert!(set_aside, "the team records were not set aside");

    assert!(
        worktree.join("unmerged.txt").exists(),
        "the start that reset the index removed a member's worktree and the unmerged work in it"
    );
}
