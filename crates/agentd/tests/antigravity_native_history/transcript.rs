use super::*;

#[tokio::test]
async fn previews_and_imports_a_transcript_without_a_cli_then_preserves_it_on_reimport() {
    let mut h = Harness::start();
    let catalog = store(&h);
    let writer = transcript_store(&h);
    let path = h
        .database_path()
        .parent()
        .unwrap()
        .join("conversations/synthetic-alpha.db");
    let db = std::fs::read(&path).unwrap();
    let wal = std::fs::read(path.with_extension("db-wal")).unwrap();
    let before = h.call("state.snapshot", json!({})).await.unwrap();
    let read = h
        .call("nativeHistory.read", json!({"identity":identity()}))
        .await
        .unwrap();
    assert_eq!(read["historyComplete"], true);
    assert_eq!(read["session"]["identity"], identity());
    assert_eq!(read["events"].as_array().unwrap().len(), 9);
    assert_eq!(h.call("state.snapshot", json!({})).await.unwrap(), before);
    let imported = h
        .call("nativeHistory.import", json!({"identity":identity()}))
        .await
        .unwrap();
    let id = &imported["session"]["sessionId"];
    assert_eq!(imported["session"]["nativeOrigin"], identity());
    let opened = h
        .call("session.open", json!({"sessionId":id,"deferStart":true}))
        .await
        .unwrap();
    assert_eq!(opened["nativeResumed"], false);
    assert_eq!(opened["snapshot"]["transport"], "native");
    assert!(
        opened["unavailableReason"]
            .as_str()
            .unwrap()
            .contains("retired")
    );
    assert_eq!(opened["snapshot"]["turns"].as_array().unwrap().len(), 2);
    assert_eq!(opened["snapshot"]["turns"][0]["status"], "completed");
    assert_eq!(opened["snapshot"]["turns"][1]["status"], "cancelled");
    let saved = h
        .call("session.events", json!({"sessionId":id,"afterSeq":0}))
        .await
        .unwrap();
    assert_eq!(saved["events"].as_array().unwrap().len(), 9);
    for event in saved["events"].as_array().unwrap() {
        assert_eq!(event["sessionId"], *id);
    }
    h.restart().await;
    let again = h
        .call("nativeHistory.import", json!({"identity":identity()}))
        .await
        .unwrap();
    assert_eq!(again["session"]["sessionId"], *id);
    assert_eq!(again["alreadyImported"], true);
    assert_eq!(
        h.call("session.events", json!({"sessionId":id,"afterSeq":0}))
            .await
            .unwrap(),
        saved
    );
    assert_eq!(std::fs::read(&path).unwrap(), db);
    assert_eq!(std::fs::read(path.with_extension("db-wal")).unwrap(), wal);
    drop(writer);
    drop(catalog);
    h.stop().await;
}

#[tokio::test]
async fn an_incomplete_or_undecodable_transcript_keeps_c2_continuation_without_partial_import() {
    for sql in [
        "UPDATE steps SET step_format=99 WHERE idx=1",
        "UPDATE steps SET step_payload=X'ff' WHERE idx=1",
        "DELETE FROM steps WHERE idx=5",
        "UPDATE trajectory_meta SET cascade_id='foreign'",
    ] {
        let h = Harness::start();
        let catalog = store(&h);
        let writer = transcript_store(&h);
        writer.execute_batch(sql).unwrap();
        let read = h
            .call("nativeHistory.read", json!({"identity":identity()}))
            .await
            .unwrap();
        assert_eq!(read["historyComplete"], false, "{sql}");
        assert!(!read["notes"].as_array().unwrap().is_empty());
        let imported = h
            .call("nativeHistory.import", json!({"identity":identity()}))
            .await
            .unwrap();
        let id = &imported["session"]["sessionId"];
        assert_eq!(imported["session"]["nativeOrigin"], identity());
        let opened = h
            .call("session.open", json!({"sessionId":id,"deferStart":true}))
            .await
            .unwrap();
        assert_eq!(opened["snapshot"]["turns"], json!([]));
        let events = h
            .call("session.events", json!({"sessionId":id,"afterSeq":0}))
            .await
            .unwrap();
        assert_eq!(events["events"], json!([]));
        drop(writer);
        drop(catalog);
        h.stop().await;
    }
}

#[tokio::test]
async fn step_activity_prevents_import_even_with_an_idle_summary() {
    let h = Harness::start();
    let catalog = store(&h);
    let writer = transcript_store(&h);
    let mut blob: Vec<u8> = writer
        .query_row("SELECT step_payload FROM steps WHERE idx=2", [], |row| {
            row.get(0)
        })
        .unwrap();
    blob[4] = 9; // CORTEX_STEP_STATUS_WAITING, independently of catalog activity.
    writer
        .execute(
            "UPDATE steps SET status=9,step_payload=?1 WHERE idx=2",
            [blob],
        )
        .unwrap();
    let before = h.call("state.snapshot", json!({})).await.unwrap();
    let read = h
        .call("nativeHistory.read", json!({"identity":identity()}))
        .await
        .unwrap();
    assert_eq!(read["session"]["busy"], true);
    let error = h
        .call("nativeHistory.import", json!({"identity":identity()}))
        .await
        .unwrap_err();
    assert!(error.contains("active turn or pending request"), "{error}");
    assert_eq!(h.call("state.snapshot", json!({})).await.unwrap(), before);
    drop(writer);
    drop(catalog);
    h.stop().await;
}
