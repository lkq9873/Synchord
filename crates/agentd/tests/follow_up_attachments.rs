//! Production queue/steer dispatch, owned files and process recovery; no account.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

async fn call(rpc: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(20), rpc.call(method, params))
        .await
        .unwrap()
        .map_err(|e| e.to_string())
}

async fn launch(root: &Path) -> (Child, RpcClient) {
    let fixture = root.join("codex");
    let source = include_str!("fixtures/run-codex.py").replace("'defaultReasoningEffort': 'low',", "**({'inputModalities': ['text', 'image'] if m != 'bad' else ['text']} if m != 'judge' else {}), 'defaultReasoningEffort': 'low',");
    std::fs::write(&fixture, source).unwrap();
    std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root)
        .env("SYNCHORD_STATE_DIR", root.join("state"))
        .env("SYNCHORD_CODEX_PATH", fixture)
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

async fn create(rpc: &RpcClient, workspace: &Path) -> Value {
    call(
        rpc,
        "session.create",
        json!({"agent":"codex","transport":"native","workspacePath":workspace,"model":"fixture"}),
    )
    .await
    .unwrap()["snapshot"]["sessionId"]
        .clone()
}

fn attachments() -> Value {
    json!([
        {"type":"text","name":"note.txt","media_type":"text/plain","text":"PRIVATE_ATTACHMENT_BODY"},
        {"type":"image","name":"one.png","media_type":"image/png","data_base64":"iVBORw0KGgo="}
    ])
}

fn requests(root: &Path) -> Vec<Value> {
    std::fs::read_to_string(root.join("run-codex-requests.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[tokio::test]
async fn image_input_capability_tracks_the_selected_model_and_omits_unknown_modalities() {
    let root = tempfile::tempdir().unwrap();
    let (mut child, rpc) = launch(root.path()).await;
    let session = create(&rpc, root.path()).await;
    for (model, declared) in [
        ("fixture", Some(true)),
        ("bad", Some(false)),
        ("judge", None),
        ("fixture", Some(true)),
    ] {
        call(
            &rpc,
            "session.setConfigOption",
            json!({"sessionId":session,"configId":"model","value":model}),
        )
        .await
        .unwrap();
        let snapshot = call(&rpc, "session.snapshot", json!({"sessionId":session}))
            .await
            .unwrap();
        assert_eq!(
            snapshot["acceptsImagePrompts"], true,
            "existing process-wide acceptance is unchanged"
        );
        assert_eq!(
            snapshot.get("imageInputSupported"),
            declared.map(Value::Bool).as_ref()
        );
        call(&rpc, "session.close", json!({"sessionId":session}))
            .await
            .unwrap();
        let saved = call(&rpc, "session.inspect", json!({"sessionId":session}))
            .await
            .unwrap();
        assert_eq!(
            saved["snapshot"].get("imageInputSupported"),
            declared.map(Value::Bool).as_ref()
        );
        let reopened = call(&rpc, "session.open", json!({"sessionId":session}))
            .await
            .unwrap();
        // This peer resumes on its native default, fixture. Its declaration
        // replaces the saved model's, rather than retaining a stale false or
        // unknown capability from the previous process.
        assert_eq!(
            reopened["snapshot"]["configOptions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|option| option["id"] == "model")
                .unwrap()["currentValue"],
            "fixture"
        );
        assert_eq!(reopened["snapshot"]["imageInputSupported"], true);
    }
    call(&rpc, "agentd.shutdown", json!({})).await.unwrap();
    timeout(Duration::from_secs(10), child.wait())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn replacing_queued_attachments_preserves_the_entry_and_reclaims_old_handles() {
    let root = tempfile::tempdir().unwrap();
    let (mut child, rpc) = launch(root.path()).await;
    let session = create(&rpc, root.path()).await;
    let queued = call(
        &rpc,
        "turn.enqueue",
        json!({"sessionId":session,"prompt":"","attachments":attachments()}),
    )
    .await
    .unwrap()["queued"][0]
        .clone();
    assert!(
        call(
            &rpc,
            "turn.editQueued",
            json!({"sessionId":session,"queuedId":queued["id"],"prompt":"","attachments":[]})
        )
        .await
        .is_err()
    );
    let replacement = json!([{"type":"text","name":"new.txt","media_type":"text/plain","text":"NEW_PRIVATE_BODY"}]);
    let edited = call(&rpc, "turn.editQueued", json!({"sessionId":session,"queuedId":queued["id"],"prompt":"edited","attachments":replacement})).await.unwrap()["queued"][0].clone();
    assert_eq!(edited["id"], queued["id"]);
    assert_eq!(edited["queuedAtUnixMs"], queued["queuedAtUnixMs"]);
    assert_eq!(edited["attachments"].as_array().unwrap().len(), 1);
    assert_eq!(
        call(
            &rpc,
            "turn.readQueuedAttachments",
            json!({"sessionId":session,"queuedId":queued["id"]})
        )
        .await
        .unwrap()["attachments"],
        replacement
    );
    let old_handle = queued["attachments"][0]["id"].clone();
    assert!(call(&rpc, "turn.steer", json!({"sessionId":session,"turnId":"none","prompt":"old handle","attachmentIds":[old_handle]})).await.unwrap_err().contains("not owned"));
    call(
        &rpc,
        "turn.editQueued",
        json!({"sessionId":session,"queuedId":queued["id"],"prompt":"text alone","attachments":[]}),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_dir(root.path().join("state/queued-attachments"))
            .unwrap()
            .flat_map(|e| std::fs::read_dir(e.unwrap().path()).unwrap())
            .count(),
        0
    );
    call(&rpc, "agentd.shutdown", json!({})).await.unwrap();
    child.wait().await.unwrap();
}

#[tokio::test]
async fn queued_bodies_survive_restart_edit_failure_and_are_removed_only_after_delivery() {
    let root = tempfile::tempdir().unwrap();
    let (mut child, rpc) = launch(root.path()).await;
    let session = create(&rpc, root.path()).await;
    let queued = call(
        &rpc,
        "turn.enqueue",
        json!({"sessionId":session,"prompt":"follow-up","attachments":attachments()}),
    )
    .await
    .unwrap()["queued"][0]
        .clone();
    assert_eq!(queued["attachments"].as_array().unwrap().len(), 2);
    let index = std::fs::read_to_string(root.path().join("state/state.json")).unwrap();
    assert!(!index.contains("PRIVATE_ATTACHMENT_BODY") && !index.contains("iVBOR"));
    call(
        &rpc,
        "turn.editQueued",
        json!({"sessionId":session,"queuedId":queued["id"],"prompt":"edited"}),
    )
    .await
    .unwrap();
    call(&rpc, "agentd.shutdown", json!({})).await.unwrap();
    timeout(Duration::from_secs(10), child.wait())
        .await
        .unwrap()
        .unwrap();
    let (mut child, rpc) = launch(root.path()).await;
    let read = call(
        &rpc,
        "turn.readQueuedAttachments",
        json!({"sessionId":session,"queuedId":queued["id"]}),
    )
    .await
    .unwrap();
    assert_eq!(read["attachments"], attachments());
    // A dormant session cannot send: the original queue and bodies must return.
    assert!(
        call(&rpc, "turn.startNextQueued", json!({"sessionId":session}))
            .await
            .is_err()
    );
    assert_eq!(
        call(
            &rpc,
            "turn.readQueuedAttachments",
            json!({"sessionId":session,"queuedId":queued["id"]})
        )
        .await
        .unwrap(),
        read
    );
    call(&rpc, "session.open", json!({"sessionId":session}))
        .await
        .unwrap();
    // Re-resolve image capability after the user changes the queued model.
    call(
        &rpc,
        "session.setConfigOption",
        json!({"sessionId":session,"configId":"model","value":"bad"}),
    )
    .await
    .unwrap();
    assert!(
        call(&rpc, "turn.startNextQueued", json!({"sessionId":session}))
            .await
            .unwrap_err()
            .contains("image")
    );
    call(
        &rpc,
        "session.setConfigOption",
        json!({"sessionId":session,"configId":"model","value":"fixture"}),
    )
    .await
    .unwrap();
    let started = call(&rpc, "turn.startNextQueued", json!({"sessionId":session}))
        .await
        .unwrap();
    assert!(started["turnId"].is_string());
    assert!(
        call(&rpc, "turn.startNextQueued", json!({"sessionId":session}))
            .await
            .unwrap()["turnId"]
            .is_null()
    );
    assert!(
        call(
            &rpc,
            "turn.readQueuedAttachments",
            json!({"sessionId":session,"queuedId":queued["id"]})
        )
        .await
        .is_err()
    );
    let sent = requests(root.path())
        .into_iter()
        .find(|r| r["method"] == "turn/start")
        .unwrap();
    assert!(
        sent["params"]["input"][0]["text"]
            .as_str()
            .unwrap()
            .contains("PRIVATE_ATTACHMENT_BODY")
    );
    assert_eq!(sent["params"]["input"][1]["type"], "image");
    let payload_dir = root.path().join("state/queued-attachments");
    assert_eq!(
        std::fs::read_dir(payload_dir)
            .unwrap()
            .flat_map(|e| std::fs::read_dir(e.unwrap().path()).unwrap())
            .count(),
        0
    );
    call(&rpc, "agentd.shutdown", json!({})).await.unwrap();
    child.wait().await.unwrap();
}

#[tokio::test]
async fn steering_reuses_only_its_own_handles_and_records_summaries_not_bodies() {
    let root = tempfile::tempdir().unwrap();
    let (mut child, rpc) = launch(root.path()).await;
    let session = create(&rpc, root.path()).await;
    let other_dir = root.path().join("other");
    std::fs::create_dir(&other_dir).unwrap();
    let other = create(&rpc, &other_dir).await;
    let queued = call(
        &rpc,
        "turn.enqueue",
        json!({"sessionId":session,"prompt":"queued","attachments":attachments()}),
    )
    .await
    .unwrap()["queued"][0]
        .clone();
    call(
        &rpc,
        "session.setConfigOption",
        json!({"sessionId":session,"configId":"model","value":"hold"}),
    )
    .await
    .unwrap();
    let turn = call(
        &rpc,
        "turn.start",
        json!({"sessionId":session,"prompt":"hold"}),
    )
    .await
    .unwrap()["turnId"]
        .clone();
    let ids: Vec<Value> = queued["attachments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].clone())
        .collect();
    assert!(
        call(
            &rpc,
            "turn.steer",
            json!({"sessionId":other,"turnId":turn,"prompt":"foreign","attachmentIds":ids})
        )
        .await
        .is_err()
    );
    let refused = call(
        &rpc,
        "turn.steerQueued",
        json!({"sessionId":session,"turnId":"wrong-turn","queuedId":queued["id"]}),
    )
    .await;
    assert!(refused.is_err());
    assert_eq!(
        call(
            &rpc,
            "turn.readQueuedAttachments",
            json!({"sessionId":session,"queuedId":queued["id"]})
        )
        .await
        .unwrap()["attachments"],
        attachments()
    );
    call(
        &rpc,
        "turn.steerQueued",
        json!({"sessionId":session,"turnId":turn,"queuedId":queued["id"]}),
    )
    .await
    .unwrap();
    let sent = requests(root.path())
        .into_iter()
        .find(|r| r["method"] == "turn/steer")
        .unwrap();
    assert_eq!(sent["params"]["input"][1]["type"], "image");
    let events = call(
        &rpc,
        "session.events",
        json!({"sessionId":session,"afterSeq":0}),
    )
    .await
    .unwrap();
    let steered = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["event"]["type"] == "turn_steered")
        .unwrap();
    assert_eq!(steered["event"]["prompt"], "queued");
    assert_eq!(steered["event"]["attachments"].as_array().unwrap().len(), 2);
    assert!(
        !serde_json::to_string(steered)
            .unwrap()
            .contains("PRIVATE_ATTACHMENT_BODY")
    );
    let image = steered["event"]["attachments"][1]["image"]["imageId"].clone();
    assert!(image.is_string());
    call(
        &rpc,
        "turn.cancel",
        json!({"sessionId":session,"turnId":turn}),
    )
    .await
    .unwrap();
    let removed = call(
        &rpc,
        "turn.enqueue",
        json!({"sessionId":session,"prompt":"","attachments":attachments()}),
    )
    .await
    .unwrap()["queued"][0]
        .clone();
    call(
        &rpc,
        "turn.unqueue",
        json!({"sessionId":session,"queuedId":removed["id"]}),
    )
    .await
    .unwrap();
    assert!(
        call(
            &rpc,
            "turn.readQueuedAttachments",
            json!({"sessionId":session,"queuedId":removed["id"]})
        )
        .await
        .is_err()
    );
    call(&rpc, "agentd.shutdown", json!({})).await.unwrap();
    child.wait().await.unwrap();
}
