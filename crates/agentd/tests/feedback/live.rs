use super::*;
use std::os::unix::fs::PermissionsExt;

fn git(root: &Path, args: &[&str]) {
    let result = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("HOME", root)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
async fn setup(root: &Path) -> (Child, RpcClient, Value) {
    let workspace = root.join("repo");
    std::fs::create_dir(&workspace).unwrap();
    let fixture = root.join("codex");
    std::fs::write(&fixture, include_str!("../fixtures/run-codex.py")).unwrap();
    std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(&workspace, &["init", "-q"]);
    git(
        &workspace,
        &["config", "user.email", "fixture@example.invalid"],
    );
    git(&workspace, &["config", "user.name", "Fixture"]);
    std::fs::write(workspace.join("file.txt"), "before\ncontext\n").unwrap();
    git(&workspace, &["add", "file.txt"]);
    git(&workspace, &["commit", "-qm", "Base"]);
    let (child, rpc) = launch(root).await;
    let id = call(
        &rpc,
        "session.create",
        json!({"agent":"codex","transport":"native","workspacePath":workspace,"model":"fixture"}),
    )
    .await
    .unwrap()["snapshot"]["sessionId"]
        .clone();
    (child, rpc, id)
}
async fn add_diff(
    rpc: &RpcClient,
    root: &Path,
    id: &Value,
    revision: u32,
    side: &str,
    text: &str,
) -> Value {
    let diff = call(
        rpc,
        "git.readDiff",
        json!({"sessionId":id,"path":"file.txt"}),
    )
    .await
    .unwrap();
    call(rpc,"session.feedback.add",json!({"sessionId":id,"revision":revision,"target":{"type":"diff","repository":root,"path":"file.txt","revision":diff["revision"],"layer":"unstaged","side":side,"start_line":1,"end_line":1},"selectedText":text,"comment":"Revise this line"})).await.unwrap()
}

#[tokio::test]
async fn diff_feedback_rechecks_revision_and_sends_one_normalized_turn_with_retry_receipt() {
    let root = tempfile::tempdir().unwrap();
    let (mut child, rpc, id) = setup(root.path()).await;
    let workspace = root.path().join("repo");
    std::fs::write(workspace.join("file.txt"), "after\ncontext\n").unwrap();
    add_diff(&rpc, &workspace, &id, 0, "old", "before").await;
    add_diff(&rpc, &workspace, &id, 1, "new", "after").await;
    std::fs::write(workspace.join("file.txt"), "changed again\ncontext\n").unwrap();
    assert!(
        call(
            &rpc,
            "session.feedback.send",
            json!({"sessionId":id,"revision":2})
        )
        .await
        .unwrap_err()
        .contains("revision changed")
    );
    let kept = call(&rpc, "session.feedback.list", json!({"sessionId":id}))
        .await
        .unwrap();
    assert_eq!(kept["revision"], 2);
    assert_eq!(kept["drafts"].as_array().unwrap().len(), 2);
    let a = call(
        &rpc,
        "session.feedback.remove",
        json!({"sessionId":id,"revision":2,"id":kept["drafts"][0]["id"]}),
    )
    .await
    .unwrap();
    call(
        &rpc,
        "session.feedback.remove",
        json!({"sessionId":id,"revision":a["revision"],"id":a["drafts"][0]["id"]}),
    )
    .await
    .unwrap();
    add_diff(&rpc, &workspace, &id, 4, "new", "changed again").await;
    let pending = add_diff(&rpc, &workspace, &id, 5, "old", "before").await;
    let sent = call(
        &rpc,
        "session.feedback.send",
        json!({"sessionId":id,"revision":6,"prompt":"Please fix it"}),
    )
    .await
    .unwrap();
    assert_eq!(sent["drafts"], json!([]));
    assert_eq!(sent["lastSend"]["status"], "sent");
    assert_eq!(
        call(
            &rpc,
            "session.feedback.send",
            json!({"sessionId":id,"revision":6,"prompt":"Please fix it"})
        )
        .await
        .unwrap(),
        sent
    );
    stop(&mut child, &rpc).await;
    let frames: Vec<Value> = std::fs::read_to_string(root.path().join("run-codex-requests.jsonl"))
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    let turns: Vec<_> = frames
        .iter()
        .filter(|r| r["method"] == "turn/start")
        .collect();
    assert_eq!(turns.len(), 1);
    let text = turns[0]["params"]["input"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("file.txt:1–1")
            && text.contains("> changed again")
            && text.contains("> Revise this line")
            && text.contains("Please fix it"),
        "{text}"
    );
    assert!(
        text.contains("Feedback 1") && text.contains("Feedback 2") && text.contains("> before")
    );
    // Restore the crash boundary after native acceptance, before final receipt.
    let record_path = root.path().join("state/feedback").join(format!(
        "{}.json",
        URL_SAFE_NO_PAD.encode(id.as_str().unwrap())
    ));
    let mut record: Value = serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
    record["lastSend"]["status"] = json!("sending");
    record["sentPrompt"] = json!(text);
    record["drafts"] = pending["drafts"].clone();
    std::fs::write(&record_path, serde_json::to_vec(&record).unwrap()).unwrap();
    let (mut child, rpc) = launch(root.path()).await;
    assert_eq!(
        call(
            &rpc,
            "session.feedback.send",
            json!({"sessionId":id,"revision":6})
        )
        .await
        .unwrap(),
        sent
    );
    stop(&mut child, &rpc).await;
}
