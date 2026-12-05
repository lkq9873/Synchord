use super::{Service, all_exited, call};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use synchord_platform::ProcessObserver;
use synchord_protocol::{RpcInbound, native_path_identity};
use tokio::time::{interval, timeout};

const SESSION: &str = "grok-native-1";
const FIXTURE: &str = env!("CARGO_BIN_EXE_agentd-native-fixture");

fn identity(id: &str) -> Value {
    json!({"agent":"grok","transport":"acp","nativeSessionId":id})
}

fn history(root: &Path) -> PathBuf {
    let record = root.join("grok-home/sessions/bucket").join(SESSION);
    fs::create_dir_all(&record).unwrap();
    fs::write(
        record.join("summary.json"),
        json!({
            "info":{"id":SESSION,"cwd":root},
            "generated_title":"Fixture history","num_messages":1
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        record.join("updates.jsonl"),
        format!(
            "{}\n",
            json!({"method":"session/update","params":{"sessionId":SESSION,
                "update":{"sessionUpdate":"user_message_chunk",
                    "content":{"type":"text","text":"Fixture prompt"},"_meta":{"promptIndex":0}}}})
        ),
    )
    .unwrap();
    fs::write(record.join("events.jsonl"), "{}\n").unwrap();
    record
}

fn calls(root: &Path, method: &str) -> Vec<u32> {
    fs::read_to_string(root.join("grok-home/calls.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|call| call["method"] == method)
        .map(|call| call["pid"].as_u64().unwrap().try_into().unwrap())
        .collect()
}

#[tokio::test]
async fn grok_history_in_a_windows_terminal_is_reported_and_protected() {
    let temp = tempfile::tempdir().unwrap();
    let root = native_path_identity(&temp.path().canonicalize().unwrap());
    let record = history(&root);
    let events = record.join("events.jsonl");
    let ready = root.join("grok-home/holder-ready");
    let mut service = Service::start_with_shell(
        &root,
        "GROK",
        Path::new(FIXTURE),
        "grok-history",
        Some(Path::new(FIXTURE)),
    )
    .await;
    call(
        &service.client,
        "project.add",
        json!({"workspacePath":root}),
    )
    .await
    .unwrap();
    let terminal = call(
        &service.client,
        "terminal.open",
        json!({"owner":{"type":"workspace","workspace_path":root},
        "profile":"default_shell","cols":80,"rows":24}),
    )
    .await
    .unwrap();
    let terminal = &terminal["terminalId"];
    let client = service.client.clone();
    let mut output = String::new();
    let pid = timeout(Duration::from_secs(15), async {
        let mut poll = interval(Duration::from_millis(20));
        let mut cursors = 0;
        loop {
            tokio::select! {
                _ = poll.tick() => {
                    if let Ok(contents) = fs::read_to_string(&ready)
                        && let Ok(pid) = contents.parse::<u32>()
                    {
                        break pid;
                    }
                }
                Some(RpcInbound::Notification(note)) = service.inbox.recv() => {
                    if note.method != "terminal.output" {
                        continue;
                    }
                    let data: Vec<u8> = serde_json::from_value(note.params["data"].clone()).unwrap();
                    output.push_str(&String::from_utf8_lossy(&data));
                    // As in the other ConPTY tests, let the terminal finish
                    // startup by answering its cursor position queries.
                    let requested = output.matches("\u{1b}[6n").count();
                    while cursors < requested {
                        call(
                            &client, "terminal.write",
                            json!({"terminalId":terminal,"data":"\u{1b}[1;1R"}),
                        ).await.unwrap();
                        cursors += 1;
                    }
                }
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the terminal did not open the history file. Output: {output:?}"));
    let holder = ProcessObserver::open(pid).unwrap();
    let service_pid = service.child.id().unwrap();
    let mut ancestor = pid;
    for _ in 0..8 {
        if ancestor == service_pid {
            break;
        }
        ancestor = synchord_platform::parent_process_id(ancestor)
            .unwrap()
            .unwrap();
    }
    assert_eq!(
        ancestor, service_pid,
        "the holder descends from this service"
    );

    let identity = identity(SESSION);
    let params = json!({"identity":identity});
    let catalog = call(
        &service.client,
        "nativeHistory.list",
        json!({"agent":"grok"}),
    )
    .await
    .unwrap();
    assert_eq!(catalog["sessions"][0]["identity"], identity);
    assert_eq!(catalog["sessions"][0]["busy"], true);
    let preview = call(&service.client, "nativeHistory.read", params.clone())
        .await
        .unwrap();
    let message = format!("Another process (process {pid}) has files open");
    assert_eq!(preview["session"]["busy"], true);
    assert!(
        preview["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note.as_str().unwrap().starts_with(&message))
    );
    let updates = record.join("updates.jsonl");
    let parked = root.join("parked-updates");
    fs::rename(&updates, &parked).unwrap();
    let fallback = call(&service.client, "nativeHistory.read", params.clone())
        .await
        .unwrap_err();
    fs::rename(parked, updates).unwrap();
    assert!(fallback.contains(&message), "{fallback}");
    assert!(calls(&root, "session/load").is_empty());
    for method in ["nativeHistory.import", "nativeHistory.delete"] {
        let reason = call(&service.client, method, params.clone())
            .await
            .unwrap_err();
        assert!(reason.contains(&message), "{reason}");
    }
    let batch = call(
        &service.client,
        "nativeHistory.deleteMany",
        json!({"identities":[identity]}),
    )
    .await
    .unwrap();
    assert!(
        batch["results"][0]["reason"]
            .as_str()
            .unwrap()
            .contains(&message)
    );
    assert!(calls(&root, "_x.ai/session/delete").is_empty());
    assert_eq!(fs::read_to_string(&events).unwrap(), "{}\n");
    call(
        &service.client,
        "terminal.close",
        json!({"terminalId":terminal}),
    )
    .await
    .unwrap();
    all_exited(&[holder]).await;

    let removed = call(&service.client, "nativeHistory.delete", params)
        .await
        .unwrap();
    assert_eq!(removed["success"], true);
    assert!(!record.exists());
    assert_eq!(calls(&root, "_x.ai/session/delete").len(), 1);
    service.stop().await;
}

#[tokio::test]
async fn grok_history_checks_the_store_and_children_before_deleting_on_the_managed_host() {
    let temp = tempfile::tempdir().unwrap();
    let root = native_path_identity(&temp.path().canonicalize().unwrap());
    let record = history(&root);
    let mut service = Service::start(&root, "GROK", Path::new(FIXTURE), "grok-history").await;
    let missing = call(
        &service.client,
        "nativeHistory.delete",
        json!({"identity":identity("missing-record")}),
    )
    .await
    .unwrap_err();
    assert!(
        missing.contains("could not verify which processes"),
        "{missing}"
    );
    assert!(missing.contains("no local directory"), "{missing}");
    assert!(calls(&root, "initialize").is_empty());

    call(
        &service.client,
        "session.create",
        json!({"agent":"grok","transport":"acp","workspacePath":root}),
    )
    .await
    .unwrap();
    let hosts = calls(&root, "session/new");
    assert_eq!(hosts.len(), 1);
    assert!(
        synchord_platform::file_users(&[record.join("events.jsonl")])
            .unwrap()
            .contains(&hosts[0]),
        "the managed Grok Build process holds the file"
    );
    let params = json!({"identity":identity(SESSION)});
    let preview = call(&service.client, "nativeHistory.read", params.clone())
        .await
        .unwrap();
    assert_eq!(preview["session"]["busy"], false);

    // The parent deletion also removes the child. A busy sibling needs to
    // prevent the vendor call on the otherwise eligible managed connection.
    let child_id = "grok-child";
    fs::create_dir_all(record.join("subagents").join(child_id)).unwrap();
    let child = record.parent().unwrap().join(child_id);
    fs::create_dir(&child).unwrap();
    fs::write(
        child.join("summary.json"),
        json!({"session_kind":"subagent"}).to_string(),
    )
    .unwrap();
    let held = fs::File::open(child.join("summary.json")).unwrap();
    let refused = call(&service.client, "nativeHistory.delete", params.clone())
        .await
        .unwrap_err();
    assert!(
        refused.contains(&format!("Another process (process {})", std::process::id())),
        "{refused}"
    );
    assert!(calls(&root, "_x.ai/session/delete").is_empty());
    assert!(record.is_dir() && child.is_dir());
    drop(held);

    let removed = call(&service.client, "nativeHistory.delete", params)
        .await
        .unwrap();
    assert_eq!(removed["success"], true);
    assert_eq!(calls(&root, "_x.ai/session/delete"), hosts);
    assert!(!record.exists() && !child.exists());
    service.stop().await;
}
