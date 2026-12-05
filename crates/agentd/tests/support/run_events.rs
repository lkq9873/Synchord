use super::*;

#[tokio::test]
async fn large_run_changes_have_compact_invalidations_and_keep_full_paged_evidence() {
    let mut h = Harness::new().await;
    assert_eq!(
        h.rpc("run.capabilities", json!({})).await["runInvalidationEvents"],
        true
    );
    // Creating an idle discussion prepares real retained worktrees but makes
    // no native turn. Seed only synthetic retained text after clean shutdown.
    let run = h.discussion(&["fixture", "claude"]).await;
    let id = run["runId"].clone();
    h.rpc("run.stop", json!({"runId":id,"memberId":null})).await;
    h.until(&id, |r| r["status"] == "stopped").await;
    h.rpc("agentd.shutdown", json!({})).await;
    timeout(Duration::from_secs(5), h.child.wait())
        .await
        .unwrap()
        .unwrap();
    let file = h
        .root
        .path()
        .join("state/runs")
        .join(format!("{}.json", id.as_str().unwrap()));
    let mut record: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    // Escaped bytes, not character count, govern the relay's 1 MiB ceiling.
    let evidence = "\u{1}".repeat(230_000);
    record["run"]["detail"] = json!(evidence);
    let bytes = serde_json::to_vec(&record).unwrap();
    assert!(bytes.len() > 1024 * 1024 && bytes.len() < 2 * 1024 * 1024);
    std::fs::write(file, bytes).unwrap();
    let h = Harness::start(h.root).await;
    let before = h.run(&id).await;
    assert_eq!(before["detail"], evidence);
    assert!(h.changes.lock().unwrap().is_empty());
    assert!(h.invalidations.lock().unwrap().is_empty());
    let discarded = h.rpc("run.discard", json!({"runId":id})).await["run"].clone();
    assert_eq!(discarded["status"], "discarded");
    assert!(
        discarded["members"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| { m["sessionId"].is_null() && m["turnId"].is_null() })
    );
    timeout(Duration::from_secs(5), async {
        loop {
            let full_done = h
                .changes
                .lock()
                .unwrap()
                .last()
                .is_some_and(|r| r["runId"] == id && r["version"] == discarded["version"]);
            let compact_done = h
                .invalidations
                .lock()
                .unwrap()
                .last()
                .is_some_and(|r| r["runId"] == id && r["version"] == discarded["version"]);
            if full_done && compact_done {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("both forms of the terminal change must arrive");
    let full = h.changes.lock().unwrap().clone();
    let compact = h.invalidations.lock().unwrap().clone();
    assert_eq!(full.len(), compact.len());
    assert!(!full.is_empty());
    let mut sizes = Vec::new();
    for (run, notice) in full.iter().zip(&compact) {
        assert_eq!(run["detail"], evidence);
        assert_eq!(notice, &json!({"runId":id,"version":run["version"]}));
        let full_bytes = serde_json::to_vec(&json!({"jsonrpc":"2.0",
            "method":"run.changed","params":{"run":run}}))
        .unwrap()
        .len();
        let compact_bytes = serde_json::to_vec(&json!({"jsonrpc":"2.0",
            "method":"run.invalidated","params":notice}))
        .unwrap()
        .len();
        assert!(full_bytes > 1024 * 1024);
        assert!(compact_bytes < 1024);
        sizes.push((full_bytes, compact_bytes));
    }
    let page = h.rpc("run.list", json!({"limit":1})).await;
    assert_eq!(page["runs"], json!([discarded]));
    assert_eq!(h.run(&id).await, discarded);
    assert_eq!(h.invalidations.lock().unwrap().len(), compact.len());
    assert!(h.discussion_native_turns().is_empty());
    println!("Full/compact JSON-RPC bytes per change: {sizes:?}");
    h.stop().await;
}
