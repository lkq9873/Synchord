use super::tests::{record, three_turns, view};
use super::*;
use crate::session_snapshot::{clear_turn_index_cache, read_metrics};
use synchord_protocol::{ReadSessionEventsResponse, TurnStatus};

fn wire(page: ReplayPage, omitted: Option<u64>) -> Vec<u8> {
    serde_json::to_vec(&ReadSessionEventsResponse {
        events: page.events,
        has_more: page.has_more,
        snapshot_seq: page.snapshot_seq,
        compacted_prefix_omitted: page.compacted_prefix_omitted,
        snapshot: page.snapshot,
        earlier_turns_omitted: omitted,
    })
    .unwrap()
}

fn sealed(id: &SessionId, count: usize) -> Vec<SessionEvent> {
    let mut events = Vec::new();
    for i in 0..count {
        for event in [
            SessionEventKind::TurnStarted {
                prompt: format!("turn-{i}"),
                skill: None,
                attachments: vec![],
                mentions: Vec::new(),
                origin: None,
            },
            SessionEventKind::AgentMessageChunk {
                text: format!("answer-{i}"),
            },
            SessionEventKind::TurnCompleted {
                status: TurnStatus::Completed,
                stop_reason: "end_turn".into(),
            },
        ] {
            let mut e = record(id, events.len() as u64 + 1, event);
            e.turn_id = Some(TurnId::parse(format!("native-{i}")).unwrap());
            events.push(e);
        }
    }
    events
}

fn install(root: &Path, id: &SessionId, events: &[SessionEvent], seq: u64) {
    session_snapshot::replace(root, &view(id, seq), events).unwrap();
}

fn compare_all_windows(root: &Path, id: &SessionId, cursors: &[u64]) {
    let full = EventJournal::read_passive_all(root, id).unwrap();
    for &after in cursors {
        let old = EventJournal::read_passive(root, id, after).unwrap();
        let (none, omitted) =
            EventJournal::read_passive_with_turn_limit(root, id, after, None).unwrap();
        assert_eq!(wire(old, None), wire(none, omitted));
        for latest in [0, 1, 2, 3, 30, u64::MAX] {
            let filtered = full
                .events
                .iter()
                .filter(|e| e.seq > after)
                .cloned()
                .collect();
            let (expected, omitted) = latest_turn_window(filtered, latest);
            let (first, count) =
                EventJournal::read_passive_with_turn_limit(root, id, after, Some(latest)).unwrap();
            assert_eq!(count, Some(omitted));
            assert_eq!(first.events, expected);
            assert!(!first.has_more);
            assert_eq!(first.snapshot_seq, full.snapshot_seq);
            let old = EventJournal::read_passive(root, id, after).unwrap();
            assert_eq!(first.compacted_prefix_omitted, old.compacted_prefix_omitted);
        }
    }
}

#[test]
fn empty_journal_only_and_preface_windows_keep_the_existing_cursor_semantics() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    compare_all_windows(root.path(), &id, &[0, 1, u64::MAX]);
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    for event in three_turns(&id) {
        journal.append(&event).unwrap();
    }
    compare_all_windows(root.path(), &id, &[0, 1, 3, 4, 7, 8]);
    assert!(!root.path().join("snapshots").exists());
}

#[test]
fn windows_include_the_running_and_retracted_turn_and_follow_a_physical_rewind() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let mut events = sealed(&id, 4);
    events.push(record(
        &id,
        13,
        SessionEventKind::TurnStarted {
            prompt: "withdrawn".into(),
            skill: None,
            attachments: vec![],
            mentions: Vec::new(),
            origin: None,
        },
    ));
    events.push(record(
        &id,
        14,
        SessionEventKind::TurnRetracted {
            prompt: "withdrawn".into(),
        },
    ));
    events.push(record(
        &id,
        15,
        SessionEventKind::TurnStarted {
            prompt: "running".into(),
            skill: None,
            attachments: vec![],
            mentions: Vec::new(),
            origin: None,
        },
    ));
    events.push(record(
        &id,
        16,
        SessionEventKind::AgentMessageChunk {
            text: "live".into(),
        },
    ));
    install(root.path(), &id, &events, 16);
    compare_all_windows(root.path(), &id, &[0, 1, 9, 12, 13, 15, 16]);
    let (latest, omitted) =
        EventJournal::read_passive_with_turn_limit(root.path(), &id, 0, Some(2)).unwrap();
    assert_eq!(omitted, Some(4));
    assert_eq!(latest.events, events[12..]);
    // Orphan blocks/indices from removed turns remain on disk but no longer
    // contribute; a partial last block gets a different source hash.
    install(root.path(), &id, &events[..7], 7);
    compare_all_windows(root.path(), &id, &[0, 3, 6, 7]);
}

#[test]
fn a_window_reports_original_compaction_gaps_and_keeps_snapshot_preference_over_journal_overlap() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let all = sealed(&id, 4);
    let kept = all
        .iter()
        .filter(|e| e.seq >= 4 && e.seq != 8)
        .cloned()
        .collect::<Vec<_>>();
    install(root.path(), &id, &kept, 12);
    let (page, omitted) =
        EventJournal::read_passive_with_turn_limit(root.path(), &id, 0, Some(1)).unwrap();
    assert_eq!(page.events, all[9..]);
    assert_eq!(omitted, Some(2));
    assert!(page.compacted_prefix_omitted);
    let dir = root.path().join(EVENTS_DIRECTORY);
    fs::create_dir_all(&dir).unwrap();
    let mut bytes =
        format!("{{\"schemaVersion\":1,\"sessionId\":\"{id}\",\"compactedThrough\":0}}\n")
            .into_bytes();
    for e in &all {
        bytes.extend(serde_json::to_vec(e).unwrap());
        bytes.push(b'\n');
    }
    fs::write(journal_path(&dir, &id), bytes).unwrap();
    compare_all_windows(root.path(), &id, &[0, 1, 6, 9, 12]);
}

fn sidecars(root: &Path, id: &SessionId) -> Vec<PathBuf> {
    fs::read_dir(
        root.join("snapshots")
            .join(format!("{}.segments", encoded_session_id(id))),
    )
    .unwrap()
    .map(|e| e.unwrap().path())
    .filter(|p| {
        p.file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with(".turns.json")
    })
    .collect()
}

#[test]
fn indexed_windows_open_only_intersecting_blocks_and_bad_indices_rebuild_without_writing() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let events = sealed(&id, 8);
    install(root.path(), &id, &events, 24);
    clear_turn_index_cache(root.path(), &id);
    read_metrics::reset();
    let (latest, count) =
        EventJournal::read_passive_with_turn_limit(root.path(), &id, 0, Some(2)).unwrap();
    assert_eq!(latest.events, events[18..]);
    assert_eq!(count, Some(6));
    let reads = read_metrics::take();
    assert_eq!(reads.blocks.len(), 2);
    let head_path = session_snapshot::snapshot_path(root.path(), &id);
    let original = fs::read(&head_path).unwrap();
    let indices = sidecars(root.path(), &id);
    assert_eq!(indices.len(), 8);
    // Empty window needs metadata only when the indices are present.
    read_metrics::reset();
    EventJournal::read_passive_with_turn_limit(root.path(), &id, 0, Some(0)).unwrap();
    assert!(read_metrics::take().blocks.is_empty());
    for mode in ["missing", "damaged", "stale", "well-formed-bad-checksum"] {
        let p = &indices[0];
        let old = fs::read(p).unwrap();
        if mode == "missing" {
            fs::remove_file(p).unwrap();
        } else if mode == "damaged" {
            fs::write(p, b"{bad").unwrap();
        } else {
            let mut value: serde_json::Value = serde_json::from_slice(&old).unwrap();
            if mode == "stale" {
                value["data"]["segment"]["sha256"] = serde_json::json!("0".repeat(64));
            } else {
                value["data"]["starts"] = serde_json::json!([]);
            }
            fs::write(p, serde_json::to_vec(&value).unwrap()).unwrap();
        }
        clear_turn_index_cache(root.path(), &id);
        read_metrics::reset();
        let (page, count) =
            EventJournal::read_passive_with_turn_limit(root.path(), &id, 0, Some(2)).unwrap();
        assert_eq!(page.events, events[18..]);
        assert_eq!(count, Some(6));
        assert_eq!(read_metrics::take().blocks.len(), 8);
        assert_eq!(fs::read(&head_path).unwrap(), original);
        if mode == "missing" {
            assert!(!p.exists());
        } else {
            assert_ne!(fs::read(p).unwrap(), old);
        }
        // The memory-only rebuild makes the next request selective too.
        read_metrics::reset();
        EventJournal::read_passive_with_turn_limit(root.path(), &id, 0, Some(2)).unwrap();
        assert_eq!(read_metrics::take().blocks.len(), 2);
        fs::write(p, &old).unwrap();
    }
}

#[test]
fn legacy_windows_are_read_only_and_optional_index_failure_never_fails_a_checkpoint() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let events = sealed(&id, 3);
    let dir = root.path().join("snapshots");
    fs::create_dir_all(&dir).unwrap();
    let original=serde_json::to_vec(&serde_json::json!({"schemaVersion":1,"sessionId":id,"seq":9,"snapshot":view(&id,9),"events":events})).unwrap();
    fs::write(session_snapshot::snapshot_path(root.path(), &id), &original).unwrap();
    compare_all_windows(root.path(), &id, &[0, 2, 3, 6, 9]);
    assert_eq!(
        fs::read(session_snapshot::snapshot_path(root.path(), &id)).unwrap(),
        original
    );
    assert!(
        !dir.join(format!("{}.segments", encoded_session_id(&id)))
            .exists()
    );
    install(root.path(), &id, &events, 9);
    let first = sidecars(root.path(), &id).pop().unwrap();
    fs::remove_file(&first).unwrap();
    fs::create_dir(&first).unwrap();
    // An unwritable derived index does not weaken the authoritative result.
    install(root.path(), &id, &events, 9);
    clear_turn_index_cache(root.path(), &id);
    compare_all_windows(root.path(), &id, &[0, 3, 9]);
}

#[test]
fn a_large_last_turn_pages_without_duplicates_and_can_skip_an_unavailable_old_block() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let mut events = sealed(&id, 3);
    events.push(record(
        &id,
        10,
        SessionEventKind::TurnStarted {
            prompt: "long live turn".into(),
            skill: None,
            attachments: vec![],
            mentions: Vec::new(),
            origin: None,
        },
    ));
    for seq in 11..=1310 {
        events.push(record(
            &id,
            seq,
            SessionEventKind::AgentMessageChunk {
                text: format!("row-{seq}"),
            },
        ));
    }
    events.push(record(
        &id,
        1311,
        SessionEventKind::TurnCompleted {
            status: TurnStatus::Completed,
            stop_reason: "end_turn".into(),
        },
    ));
    install(root.path(), &id, &events, 1311);
    let h: serde_json::Value = serde_json::from_slice(
        &fs::read(session_snapshot::snapshot_path(root.path(), &id)).unwrap(),
    )
    .unwrap();
    let old_hash = h["segments"][0]["sha256"].as_str().unwrap();
    fs::remove_file(
        root.path()
            .join("snapshots")
            .join(format!("{}.segments", encoded_session_id(&id)))
            .join(format!("{old_hash}.json")),
    )
    .unwrap();
    clear_turn_index_cache(root.path(), &id);
    read_metrics::reset();
    let (first, count) =
        EventJournal::read_passive_with_turn_limit(root.path(), &id, 0, Some(1)).unwrap();
    assert_eq!(count, Some(3));
    assert_eq!(first.events.len(), MAX_REPLAY_EVENTS);
    assert!(first.has_more);
    let cursor = first.events.last().unwrap().seq;
    let (second, count) =
        EventJournal::read_passive_with_turn_limit(root.path(), &id, cursor, Some(1)).unwrap();
    assert_eq!(count, Some(0));
    assert!(!second.has_more);
    assert_eq!([first.events, second.events].concat(), events[9..]);
    assert!(
        read_metrics::take()
            .blocks
            .iter()
            .all(|(hash, _)| hash != old_hash)
    );
}
