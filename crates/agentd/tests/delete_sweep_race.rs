//! A conversation
//! created while another is being deleted loses the record it had begun.
//!
//! `session.create` makes the new conversation's journal before it reserves
//! the launch under the lifecycle lock (`main.rs`, `create_session_with_access`);
//! `session.delete` holds that lock and then sweeps every conversation file
//! that neither the index nor a reserved launch names
//! (`persistence.rs`, `delete_session` and `prune_session_files`).
//!
//! Completed from the unfinished proof: pausing the sweep with
//! stale files did not establish overlap (the sweep also holds the store
//! mutex). The owned Agent instead gates its close response, so deletion
//! holds the lifecycle lock while create can still reach the store. No model.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

async fn daemon(root: &Path) -> (Child, RpcClient) {
    let fixture = root.join("grok-fixture");
    if !fixture.exists() {
        // Each conversation's Agent names its own native conversation.
        let script = include_str!("fixtures/grok-titles.py")
            .replace("\"grok-title-1\"", "\"grok-\" + str(os.getpid())")
            .replace(
                "\n    else:\n        reply(frame, {})",
                r#"
    elif method == 'session/close':
        if (ROOT / 'hold-close').exists():
            import time
            (ROOT / 'close-entered').write_text('lifecycle lock held')
            deadline = time.monotonic() + 1.8
            while not (ROOT / 'release-close').exists() and time.monotonic() < deadline:
                time.sleep(0.005)
        reply(frame, {})
    else:
        reply(frame, {})"#,
            );
        assert!(script.contains("str(os.getpid())"));
        assert!(script.contains("close-entered"));
        std::fs::write(&fixture, script).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root)
        .env("SYNCHORD_STATE_DIR", root.join("state"))
        .env("SYNCHORD_GROK_PATH", &fixture)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (client, mut inbox) =
        connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    tokio::spawn(async move { while inbox.recv().await.is_some() {} });
    (child, client)
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(60), client.call(method, params))
        .await
        .unwrap_or_else(|_| panic!("{method} timed out"))
        .unwrap_or_else(|error| panic!("{method} failed: {error}"))
}

async fn create(client: &RpcClient, root: &Path) -> Value {
    rpc(
        client,
        "session.create",
        json!({"workspacePath": root, "agent": "grok"}),
    )
    .await["snapshot"]["sessionId"]
        .clone()
}

/// Wait for the live turn to end. Persistence is checked after the restart,
/// so a missing journal cannot prevent the test reaching its loss assertion.
async fn turn(client: &RpcClient, session: &Value, prompt: &str) {
    let started = rpc(
        client,
        "turn.start",
        json!({"sessionId": session, "prompt": prompt}),
    )
    .await;
    timeout(Duration::from_secs(10), async {
        loop {
            let snapshot = rpc(client, "session.snapshot", json!({"sessionId": session})).await;
            if snapshot["turns"]
                .as_array()
                .unwrap()
                .iter()
                .any(|turn| turn["turnId"] == started["turnId"] && turn["status"] == "completed")
            {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the turn {prompt:?} did not end"));
}

async fn stop(mut child: Child, client: RpcClient) {
    rpc(&client, "agentd.shutdown", json!({})).await;
    let _ = timeout(Duration::from_secs(10), child.wait()).await;
}

fn journals(state: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(state.join("events"))
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
                .collect()
        })
        .unwrap_or_default()
}

/// What the person typed is read back from the record after a restart.
async fn prompts_after_restart(root: &Path, session: &Value) -> Vec<String> {
    let (child, client) = daemon(root).await;
    let events = timeout(
        Duration::from_secs(20),
        client.call(
            "session.events",
            json!({"sessionId": session, "afterSeq": 0}),
        ),
    )
    .await
    .expect("session.events answers");
    stop(child, client).await;
    match events {
        Ok(events) => events["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["event"]["type"] == "turn_started")
            .map(|event| event["event"]["prompt"].as_str().unwrap().to_owned())
            .collect(),
        Err(error) => vec![format!("session.events failed: {error}")],
    }
}

/// The control: the same steps one after the other keep the new record.
#[tokio::test]
async fn control_a_conversation_created_after_a_delete_keeps_its_record() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let (child, client) = daemon(root.path()).await;
    let doomed = create(&client, root.path()).await;
    let deleted = rpc(&client, "session.delete", json!({"sessionId": doomed})).await;
    assert_eq!(deleted["deleted"], true);
    let kept = create(&client, root.path()).await;
    assert_eq!(journals(&state).len(), 1);
    turn(&client, &kept, "what I asked").await;
    stop(child, client).await;
    assert_eq!(
        prompts_after_restart(root.path(), &kept).await,
        ["what I asked"]
    );
}

/// The finding: the create arrives while the delete is under way.
#[tokio::test]
async fn a_conversation_created_while_another_is_deleted_keeps_its_record() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let (child, client) = daemon(root.path()).await;
    let doomed = create(&client, root.path()).await;
    std::fs::write(root.path().join("hold-close"), "").unwrap();

    let delete = rpc(&client, "session.delete", json!({"sessionId": doomed}));
    let create_during = async {
        timeout(Duration::from_secs(1), async {
            while !root.path().join("close-entered").exists() {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("delete must enter native close under the lifecycle lock");
        let release = async {
            // Before the fix, create writes its journal and then waits for
            // the lifecycle lock. After the fix it waits before writing.
            let early = timeout(Duration::from_millis(500), async {
                while journals(&state).len() < 2 {
                    sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .is_ok();
            std::fs::write(root.path().join("release-close"), "").unwrap();
            eprintln!("journal written before launch admission: {early}");
        };
        let (created, ()) = tokio::join!(create(&client, root.path()), release);
        created
    };
    let (deleted, kept) = tokio::join!(delete, create_during);
    assert_eq!(deleted["deleted"], true);

    // The new conversation is listed and answers.
    let listed = rpc(&client, "session.list", json!({})).await;
    assert!(
        listed.to_string().contains(kept.as_str().unwrap()),
        "the new conversation is listed"
    );
    eprintln!("journals after the create: {:?}", journals(&state));
    turn(&client, &kept, "what I asked").await;
    eprintln!("journals after the turn: {:?}", journals(&state));
    stop(child, client).await;

    assert_eq!(
        prompts_after_restart(root.path(), &kept).await,
        ["what I asked"],
        "the conversation's record after a restart"
    );
}
