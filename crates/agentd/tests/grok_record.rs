//! One Grok turn that repeats its command list and the notifications 1.0.46
//! sends beside the transcript. The journal keeps a command list only when it
//! changed, and does not keep the fragments.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    inbox: RpcInbox,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("grok-fixture");
        std::fs::write(&fixture, include_str!("fixtures/grok-record.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_GROK_PATH", &fixture)
            .env("SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS", "20000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        Self {
            root,
            child,
            client,
            inbox,
        }
    }

    async fn create(&self) -> Value {
        rpc(
            &self.client,
            "session.create",
            json!({"workspacePath": self.root.path(), "agent": "grok"}),
        )
        .await
    }

    async fn events(&mut self, session: &Value) -> Vec<Value> {
        while self.inbox.try_recv().is_some() {}
        rpc(
            &self.client,
            "session.events",
            json!({"sessionId": session, "afterSeq": 0}),
        )
        .await["events"]
            .as_array()
            .unwrap()
            .clone()
    }

    async fn until(&mut self, session: &Value, ready: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        timeout(Duration::from_secs(20), async {
            loop {
                let events = self.events(session).await;
                if ready(&events) {
                    return events;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the turn's record settles")
    }

    fn journal_bytes(&self) -> u64 {
        journal_bytes(&self.root.path().join("state"))
    }

    async fn stop(mut self) {
        let _ = timeout(
            Duration::from_secs(3),
            rpc(&self.client, "agentd.shutdown", json!({})),
        )
        .await;
        let _ = timeout(Duration::from_secs(3), self.child.wait()).await;
    }
}

fn journal_bytes(root: &Path) -> u64 {
    let directory = root.join("events");
    std::fs::read_dir(&directory)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("jsonl") {
                std::fs::metadata(path).unwrap().len()
            } else {
                0
            }
        })
        .sum()
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(30), client.call(method, params))
        .await
        .unwrap_or_else(|_| panic!("{method} client wait timed out"))
        .unwrap_or_else(|error| panic!("{method} failed: {error}"))
}

fn of_type<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|event| event["event"]["type"] == kind)
        .collect()
}

fn names(snapshot: &Value) -> Vec<&str> {
    snapshot["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|command| command["name"].as_str().unwrap())
        .collect()
}

/// 400 copies of the list already loaded at launch, 50 copies after one real
/// addition, and 517 argument fragments. The record keeps the one addition.
#[tokio::test]
async fn a_repeated_command_list_and_its_fragments_are_not_recorded() {
    let mut harness = Harness::new().await;
    let created = harness.create().await;
    let session = created["snapshot"]["sessionId"].clone();
    let before = names(&created["snapshot"]);
    assert!(before.contains(&"cmd0"), "{before:?}");
    assert!(before.contains(&"model"), "{before:?}");
    assert!(!before.contains(&"extra"), "{before:?}");

    rpc(
        &harness.client,
        "turn.start",
        json!({"sessionId": session, "prompt": "measure"}),
    )
    .await;
    let events = harness
        .until(&session, |events| {
            of_type(events, "commands_changed").len() == 1
                && of_type(events, "notice").len() == 1
                && of_type(events, "unknown")
                    .iter()
                    .any(|event| event["event"]["name"] == "_x.ai/session_notification")
        })
        .await;

    let commands_changed = of_type(&events, "commands_changed");
    assert_eq!(commands_changed.len(), 1, "{events:?}");
    let notices = of_type(&events, "notice");
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0]["event"]["level"], "warning");
    assert_eq!(notices[0]["event"]["text"], "model transport failed");
    let unknown_names: Vec<_> = of_type(&events, "unknown")
        .into_iter()
        .map(|event| event["event"]["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        unknown_names,
        vec!["_x.ai/session_notification".to_owned()],
        "only the unmapped kind stays"
    );

    let snapshot = rpc(
        &harness.client,
        "session.snapshot",
        json!({"sessionId": session}),
    )
    .await;
    let after = names(&snapshot);
    assert!(after.contains(&"cmd0"), "{after:?}");
    assert!(after.contains(&"extra"), "{after:?}");
    assert!(after.contains(&"goal"), "{after:?}");

    let one_list = serde_json::to_vec(commands_changed[0]).unwrap().len();
    // Drain anything still queued, then measure the durable journal.
    let events = harness.events(&session).await;
    assert_eq!(of_type(&events, "commands_changed").len(), 1);
    let journal_bytes = harness.journal_bytes();
    // The fixture sent the launch list 400 more times and the new list 50
    // more times. Recording each copy, as before, is that many full lists.
    let repeated_copies = 450u64;
    let naive_command_bytes = one_list as u64 * repeated_copies;
    let report = format!(
        "events={} commands_changed=1 unknown={} journal_bytes={journal_bytes} one_list_bytes={one_list} naive_command_bytes={naive_command_bytes}",
        events.len(),
        unknown_names.len()
    );
    assert!(
        journal_bytes * 10 < naive_command_bytes,
        "the journal is not smaller than recording every copy: {report}"
    );
    eprintln!("{report}");
    harness.stop().await;
}
