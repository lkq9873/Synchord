//! Muse Code takes a folder mid-conversation (`/add-dir`): the change is
//! kept per conversation and the next turn names the new root set
//! (`turn/start.workspaceRoots`, measured on Muse Code 1.4.24). The
//! stand-in reports the roots each turn was given; no model.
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

async fn roots_of_turn(rpc: &RpcClient, session: &Value, turn: &Value) -> String {
    timeout(Duration::from_secs(10), async {
        loop {
            let events = call(
                rpc,
                "session.events",
                json!({"sessionId":session,"afterSeq":0}),
            )
            .await
            .unwrap()["events"]
                .as_array()
                .unwrap()
                .clone();
            if let Some(event) = events.iter().rev().find(|event| {
                event["turnId"] == *turn
                    && event["event"]["text"]
                        .as_str()
                        .is_some_and(|text| text.starts_with("roots:"))
            }) {
                return event["event"]["text"].as_str().unwrap().to_owned();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the turn reports its roots")
}

#[tokio::test]
async fn a_folder_added_mid_conversation_is_named_on_the_next_turn() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = root.path().join("muse");
    std::fs::write(&stand_in, include_str!("fixtures/muse-health.py")).unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let workspace = root.path().join("workspace");
    let extra = root.path().join("extra");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::create_dir(&extra).unwrap();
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

    // Before the change, a fresh session names no roots on its first turn.
    let first = call(
        &rpc,
        "turn.start",
        json!({"sessionId":session,"prompt":"One."}),
    )
    .await
    .unwrap();
    assert_eq!(
        roots_of_turn(&rpc, &session, &first["turnId"]).await,
        "roots:null"
    );

    let changed = call(
        &rpc,
        "session.directories.change",
        json!({"sessionId":session,"directory":extra}),
    )
    .await
    .expect("Muse Code takes the folder mid-conversation");
    assert_eq!(
        changed["directories"],
        json!([extra.to_string_lossy().into_owned()])
    );
    let read = call(
        &rpc,
        "session.directories.read",
        json!({"sessionId":session}),
    )
    .await
    .unwrap();
    assert_eq!(read["directories"], changed["directories"]);
    assert_eq!(read["running"], true);

    // The next turn names the workspace and the added folder.
    let second = call(
        &rpc,
        "turn.start",
        json!({"sessionId":session,"prompt":"Two."}),
    )
    .await
    .unwrap();
    let roots = roots_of_turn(&rpc, &session, &second["turnId"]).await;
    assert!(
        roots.contains(workspace.to_string_lossy().as_ref()),
        "{roots}"
    );
    assert!(roots.contains(extra.to_string_lossy().as_ref()), "{roots}");

    // Removing it names the workspace alone again.
    call(
        &rpc,
        "session.directories.change",
        json!({"sessionId":session,"directory":extra,"remove":true}),
    )
    .await
    .unwrap();
    let third = call(
        &rpc,
        "turn.start",
        json!({"sessionId":session,"prompt":"Three."}),
    )
    .await
    .unwrap();
    let roots = roots_of_turn(&rpc, &session, &third["turnId"]).await;
    assert!(
        roots.contains(workspace.to_string_lossy().as_ref()),
        "{roots}"
    );
    assert!(!roots.contains(extra.to_string_lossy().as_ref()), "{roots}");
}

// ---------------------------------------------------------------------
// Review round 14: failing proof. Muse Code 1.4.24 keeps a session's root
// set in its own record: a turn naming roots replaces the set, and a
// `session/resume` naming none resumes with the latest recorded set
// (measured on the installed binary in an isolated home, echo provider:
// after a turn naming [workspace, added], the host killed and the session
// resumed with no roots named, the next turn's record still read
// `workspace_roots: [workspace, added]`; only a turn naming [workspace]
// took the folder out). The stand-in holds the set the same way.
// ---------------------------------------------------------------------

async fn held_by_muse(rpc: &RpcClient, session: &Value, turn: &Value) -> String {
    timeout(Duration::from_secs(10), async {
        loop {
            let events = call(
                rpc,
                "session.events",
                json!({"sessionId":session,"afterSeq":0}),
            )
            .await
            .unwrap()["events"]
                .as_array()
                .unwrap()
                .clone();
            if let Some(event) = events.iter().rev().find(|event| {
                event["turnId"] == *turn
                    && event["event"]["text"]
                        .as_str()
                        .is_some_and(|text| text.starts_with("holds:"))
            }) {
                return event["event"]["text"].as_str().unwrap().to_owned();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the turn reports the roots Muse holds")
}

/// The person takes a folder away again and the conversation is closed
/// before another message is sent (or the folder is taken away while the
/// conversation is closed). Reopened, the list shows no extra folder --
/// and nothing tells Muse Code, which goes on holding it.
#[tokio::test]
async fn a_folder_taken_away_is_not_left_with_muse_after_a_reopen() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = root.path().join("muse");
    std::fs::write(&stand_in, include_str!("fixtures/muse-roots.py")).unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let workspace = root.path().join("workspace");
    let extra = root.path().join("extra");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::create_dir(&extra).unwrap();
    let extra_text = extra.to_string_lossy().into_owned();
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

    // The folder is added and a turn hands it to Muse Code.
    call(
        &rpc,
        "session.directories.change",
        json!({"sessionId":session,"directory":extra}),
    )
    .await
    .unwrap();
    let first = call(
        &rpc,
        "turn.start",
        json!({"sessionId":session,"prompt":"One."}),
    )
    .await
    .unwrap();
    let held = held_by_muse(&rpc, &session, &first["turnId"]).await;
    assert!(held.contains(&extra_text), "{held}");

    // The person takes it away; the conversation is closed before another
    // message, and opened again.
    let after = call(
        &rpc,
        "session.directories.change",
        json!({"sessionId":session,"directory":extra,"remove":true}),
    )
    .await
    .unwrap();
    assert_eq!(after["directories"], json!([]));
    call(&rpc, "session.close", json!({"sessionId":session}))
        .await
        .unwrap();
    call(&rpc, "session.open", json!({"sessionId":session}))
        .await
        .expect("the conversation reopens");
    let listed = call(
        &rpc,
        "session.directories.read",
        json!({"sessionId":session}),
    )
    .await
    .unwrap();
    assert_eq!(listed["directories"], json!([]));

    let second = call(
        &rpc,
        "turn.start",
        json!({"sessionId":session,"prompt":"Two."}),
    )
    .await
    .unwrap();
    let held = held_by_muse(&rpc, &session, &second["turnId"]).await;
    assert!(
        !held.contains(&extra_text),
        "Synchord lists no extra folder for this conversation, and Muse Code still holds the one taken away: {held}"
    );
}

/// Failing proof. Muse Code 1.4.24 refuses a turn whose
/// `workspaceRoots` names a folder by a path with a link in it (measured
/// on the installed binary: `-32602 invalid turn/start workspaceRoots
/// entry ".../ws-link": expected a canonical path (resolves to ...)`),
/// though it takes the same path as `session/start.workspaceRoot`. The
/// extra folders are canonicalized before they are named; the workspace
/// is named as the conversation has it. In a workspace reached through a
/// link, the turn after `/add-dir` is therefore refused, and so is every
/// turn after it -- taking the folder away names the same path again.
#[tokio::test]
async fn a_workspace_reached_through_a_link_is_named_to_muse_by_its_real_path() {
    let root = tempfile::tempdir().unwrap();
    let stand_in = root.path().join("muse");
    std::fs::write(&stand_in, include_str!("fixtures/muse-health.py")).unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let real = root.path().join("real-workspace");
    let linked = root.path().join("workspace-link");
    let extra = root.path().join("extra");
    std::fs::create_dir(&real).unwrap();
    std::fs::create_dir(&extra).unwrap();
    std::os::unix::fs::symlink(&real, &linked).unwrap();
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
        json!({"agent":"muse","workspacePath":linked,"transport":"msp"}),
    )
    .await
    .unwrap();
    let session = created["snapshot"]["sessionId"].clone();
    call(
        &rpc,
        "session.directories.change",
        json!({"sessionId":session,"directory":extra}),
    )
    .await
    .unwrap();
    let turn = call(
        &rpc,
        "turn.start",
        json!({"sessionId":session,"prompt":"One."}),
    )
    .await
    .unwrap();
    let roots = roots_of_turn(&rpc, &session, &turn["turnId"]).await;
    let named: Vec<String> = serde_json::from_str(roots.strip_prefix("roots:").unwrap()).unwrap();
    let canonical = std::fs::canonicalize(&real)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(
        named.first(),
        Some(&canonical),
        "Muse Code refuses a root that is not a canonical path: {named:?}"
    );
}
