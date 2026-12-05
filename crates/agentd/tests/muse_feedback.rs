//! Muse Code's `/feedback` in two steps: the preview shows everything
//! that will be sent, whole; only a confirmed submit sends it. The
//! stand-in records what it was sent instead of uploading anything; no
//! feedback reaches Meta from here.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{process::Command, time::timeout};

async fn call(rpc: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(30), rpc.call(method, params))
        .await
        .unwrap()
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn feedback_is_previewed_whole_and_sent_only_once_confirmed() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = root.path().join("muse");
    std::fs::write(&stand_in, include_str!("fixtures/muse-feedback.py")).unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_MUSE_PATH", &stand_in)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, mut inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    let created = call(
        &rpc,
        "session.create",
        json!({"agent":"muse","workspacePath":workspace,"transport":"msp"}),
    )
    .await
    .unwrap();
    let session = created["snapshot"]["sessionId"].clone();

    // A long report is previewed whole, tail and all, in one payload.
    let note = format!("{} TAIL-MARKER", "It broke. ".repeat(600));
    let preview = call(
        &rpc,
        "session.museFeedback.preview",
        json!({"sessionId":session,"classification":"bug","note":note,"withFiles":true,"attachSessionRecord":true}),
    )
    .await
    .unwrap();
    assert!(preview["payload"].as_str().unwrap().contains("TAIL-MARKER"));
    assert_eq!(preview["note"], json!(note));
    assert!(
        preview["payload"]
            .as_str()
            .unwrap()
            .contains("muse-feedback-session")
    );
    assert!(
        preview["explanation"]
            .as_str()
            .unwrap()
            .contains("cannot show the bundle")
    );
    // Nothing was sent for a preview.
    assert!(!workspace.join(".muse-feedback-last.json").exists());

    // Muse's own rules refuse before anything can be confirmed.
    let attached = call(
        &rpc,
        "session.museFeedback.preview",
        json!({"sessionId":session,"classification":"good_result","note":"great","withFiles":false,"attachSessionRecord":true}),
    )
    .await
    .unwrap_err();
    assert!(
        attached.contains("only with a bug or a bad result"),
        "{attached}"
    );
    let empty_bug = call(
        &rpc,
        "session.museFeedback.preview",
        json!({"sessionId":session,"classification":"bug","note":"  ","withFiles":false,"attachSessionRecord":false}),
    )
    .await
    .unwrap_err();
    assert!(empty_bug.contains("needs its note"), "{empty_bug}");

    // Unconfirmed, nothing goes; confirmed, exactly what was previewed.
    let refused = call(
        &rpc,
        "session.museFeedback.submit",
        json!({"sessionId":session,"classification":"bug","note":note,"withFiles":true,"attachSessionRecord":true,"confirmed":false}),
    )
    .await
    .unwrap_err();
    assert!(refused.contains("Confirm this"), "{refused}");
    assert!(!workspace.join(".muse-feedback-last.json").exists());
    let sent = call(
        &rpc,
        "session.museFeedback.submit",
        json!({"sessionId":session,"classification":"bug","note":note,"withFiles":true,"attachSessionRecord":true,"confirmed":true}),
    )
    .await
    .unwrap();
    assert_eq!(sent["outcome"], "recorded");
    assert_eq!(sent["sessionRecordAttached"], true);
    let received: Value =
        serde_json::from_slice(&std::fs::read(workspace.join(".muse-feedback-last.json")).unwrap())
            .unwrap();
    assert_eq!(received["classification"], "bug");
    assert_eq!(received["note"], json!(note));
    assert_eq!(received["withFiles"], true);
    assert_eq!(received["attachSessionRecord"], true);
    assert_eq!(received["sessionId"], "muse-feedback-session");
}

// ---------------------------------------------------------------------
// Review round 14: failing proofs. The stand-in above models the schema;
// `fixtures/muse-feedback-gated.py` answers as the installed Muse Code
// 1.4.24 binary itself did (isolated home, no sign-in, echo provider, the
// host inside a network namespace without any interface: nothing could
// leave the computer, and nothing was sent to Meta).
// ---------------------------------------------------------------------

async fn gated() -> (tempfile::TempDir, tokio::process::Child, RpcClient, Value) {
    let root = tempfile::tempdir().unwrap();
    let stand_in = root.path().join("muse");
    std::fs::write(&stand_in, include_str!("fixtures/muse-feedback-gated.py")).unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_MUSE_PATH", &stand_in)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, mut inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    let created = call(
        &rpc,
        "session.create",
        json!({"agent":"muse","workspacePath":workspace,"transport":"msp"}),
    )
    .await
    .unwrap();
    let session = created["snapshot"]["sessionId"].clone();
    (root, child, rpc, session)
}

/// Muse Code serves `feedback/submit` only to a connection that asked for
/// the `feedback` capability at `initialize`: without it the real binary
/// answers `-32010 capabilityRequired` ("feedback/submit requires the
/// feedback capability"); asked for, it is granted. Synchord asks for
/// `userShell` (and `sessionMcp`) alone, so every confirmed submit is
/// refused after the person has filled the form in and confirmed it.
#[tokio::test]
async fn a_confirmed_feedback_is_taken_by_muse_which_serves_it_only_to_a_host_that_asked() {
    let (_root, _child, rpc, session) = gated().await;
    let sent = call(
        &rpc,
        "session.museFeedback.submit",
        json!({"sessionId":session,"classification":"other","note":"A note.","withFiles":false,"attachSessionRecord":false,"confirmed":true}),
    )
    .await;
    assert!(
        sent.is_ok(),
        "the person confirmed, and Muse Code refused the call itself: {sent:?}"
    );
}

/// Muse Code refuses the session record without the files consent
/// (`-32602 feedback/submit attachSessionRecord requires withFiles and a
/// bug/badResult classification`). The preview checks the classification
/// half of that rule and not the other, so it shows a document as ready
/// to confirm that Muse Code will refuse once confirmed.
#[tokio::test]
async fn a_record_without_the_files_consent_is_refused_at_the_preview() {
    let (_root, _child, rpc, session) = gated().await;
    let preview = call(
        &rpc,
        "session.museFeedback.preview",
        json!({"sessionId":session,"classification":"bug","note":"It broke.","withFiles":false,"attachSessionRecord":true}),
    )
    .await;
    assert!(
        preview.is_err(),
        "shown as ready to confirm, though Muse Code refuses this combination: {preview:?}"
    );
}
