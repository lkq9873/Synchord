use super::tests::view;
use super::*;
use synchord_protocol::{SessionEventKind, TurnId, TurnStatus};

fn turns(id: &SessionId, count: usize, text: &str) -> Vec<SessionEvent> {
    let mut events = Vec::new();
    for i in 0..count {
        let turn_id = Some(TurnId::parse(format!("native-turn-{i}")).unwrap());
        for event in [
            SessionEventKind::TurnStarted {
                prompt: format!("question-{i}"),
                skill: None,
                attachments: vec![],
                mentions: Vec::new(),
                origin: None,
            },
            SessionEventKind::AgentMessageChunk {
                text: format!("{text} answer-{i}"),
            },
            SessionEventKind::TurnCompleted {
                status: TurnStatus::Completed,
                stop_reason: "end_turn".into(),
            },
        ] {
            events.push(SessionEvent {
                session_id: id.clone(),
                turn_id: turn_id.clone(),
                seq: events.len() as u64 + 1,
                event,
            });
        }
    }
    events
}

fn head(root: &Path, id: &SessionId) -> serde_json::Value {
    serde_json::from_slice(&fs::read(snapshot_path(root, id)).unwrap()).unwrap()
}

fn segment_path(root: &Path, id: &SessionId, hash: &str) -> PathBuf {
    root.join(SNAPSHOTS_DIRECTORY)
        .join(format!("{}.segments", encoded_session_id(id)))
        .join(format!("{hash}.json"))
}

#[test]
fn completed_history_can_exceed_64_mib_while_its_live_head_stays_small() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let mut events = turns(&id, 90, &"x".repeat(800_000));
    let complete = events.len() as u64;
    events.extend([
        SessionEvent {
            session_id: id.clone(),
            turn_id: Some(TurnId::parse("live").unwrap()),
            seq: complete + 1,
            event: SessionEventKind::TurnStarted {
                prompt: "live question".into(),
                skill: None,
                attachments: vec![],
                mentions: Vec::new(),
                origin: None,
            },
        },
        SessionEvent {
            session_id: id.clone(),
            turn_id: Some(TurnId::parse("live").unwrap()),
            seq: complete + 2,
            event: SessionEventKind::AgentMessageChunk {
                text: "LIVE ANSWER".into(),
            },
        },
    ]);
    let snapshot = view(&id, complete + 2);
    replace(root.path(), &snapshot, &events).unwrap();
    assert!(fs::metadata(snapshot_path(root.path(), &id)).unwrap().len() < 100_000);
    let h = head(root.path(), &id);
    assert_eq!(h["events"].as_array().unwrap().len(), 2);
    let total: u64 = h["segments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["bytes"].as_u64().unwrap())
        .sum();
    assert!(total > MAX_SNAPSHOT_BYTES);
    let page = read_passive_page(root.path(), &id, complete, 1024, 4 * 1024 * 1024)
        .unwrap()
        .unwrap();
    assert_eq!(page.record.events, events[complete as usize..]);
    assert!(!page.has_more && !page.compacted_prefix_omitted);
    assert_eq!(
        read_passive(root.path(), &id).unwrap().unwrap().events,
        events
    );
}

#[test]
fn a_late_page_skips_old_blocks_and_a_damaged_selected_block_preserves_the_head() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let events = turns(&id, 3, "reply");
    replace(root.path(), &view(&id, 9), &events).unwrap();
    let h = head(root.path(), &id);
    let first = segment_path(
        root.path(),
        &id,
        h["segments"][0]["sha256"].as_str().unwrap(),
    );
    fs::write(first, b"damaged old segment").unwrap();
    let before = fs::read(snapshot_path(root.path(), &id)).unwrap();
    let page = read_passive_page(root.path(), &id, 3, 2, 4 * 1024 * 1024)
        .unwrap()
        .unwrap();
    assert_eq!(
        page.record.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
        [4, 5, 6]
    );
    assert!(page.has_more);
    assert!(!page.compacted_prefix_omitted);
    assert!(matches!(
        read_passive_page(root.path(), &id, 0, 2, 4 * 1024 * 1024),
        Err(SessionSnapshotError::History(_))
    ));
    assert!(matches!(
        load(root.path(), &id),
        Err(SessionSnapshotError::History(_))
    ));
    assert_eq!(fs::read(snapshot_path(root.path(), &id)).unwrap(), before);
}

#[test]
fn coverage_holes_are_reported_without_reading_an_earlier_block() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let events = turns(&id, 2, "reply")
        .into_iter()
        .filter(|e| e.seq != 3 && e.seq != 4)
        .collect::<Vec<_>>();
    replace(root.path(), &view(&id, 6), &events).unwrap();
    assert!(
        read_passive_page(root.path(), &id, 2, 1024, 4 * 1024 * 1024)
            .unwrap()
            .unwrap()
            .compacted_prefix_omitted
    );
    assert!(
        !read_passive_page(root.path(), &id, 4, 1024, 4 * 1024 * 1024)
            .unwrap()
            .unwrap()
            .compacted_prefix_omitted
    );
}

#[test]
fn v1_is_passive_until_an_active_checkpoint_migrates_it() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let snapshot = view(&id, 6);
    let events = turns(&id, 2, "reply");
    fs::create_dir_all(root.path().join(SNAPSHOTS_DIRECTORY)).unwrap();
    let original = serde_json::to_vec(&SnapshotFileV1 {
        schema_version: 1,
        session_id: id.clone(),
        seq: 6,
        snapshot: snapshot.clone(),
        events: events.clone(),
    })
    .unwrap();
    fs::write(snapshot_path(root.path(), &id), &original).unwrap();
    let page = read_passive_page(root.path(), &id, 3, 1024, 4 * 1024 * 1024)
        .unwrap()
        .unwrap();
    assert_eq!(page.record.events, events[3..]);
    assert_eq!(fs::read(snapshot_path(root.path(), &id)).unwrap(), original);
    assert_eq!(load(root.path(), &id).unwrap().unwrap().events, events);
    assert_eq!(head(root.path(), &id)["schemaVersion"], 2);
    assert_eq!(
        read_passive(root.path(), &id).unwrap().unwrap().snapshot,
        snapshot
    );
    let backups = migration_bundles(root.path(), &id);
    assert_eq!(backups.len(), 1);
    assert_eq!(
        fs::read(backups[0].join("snapshot.json")).unwrap(),
        original
    );
    assert!(!backups[0].join("journal.jsonl").exists());
}

fn migration_bundles(root: &Path, id: &SessionId) -> Vec<PathBuf> {
    fs::read_dir(segments::directory(root, id))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("pre-migration-schema-")
        })
        .collect()
}

fn legacy_bytes(id: &SessionId, seq: u64, events: &[SessionEvent]) -> Vec<u8> {
    let mut bytes = serde_json::to_vec_pretty(&SnapshotFileV1 {
        schema_version: 1,
        session_id: id.clone(),
        seq,
        snapshot: view(id, seq),
        events: events.to_vec(),
    })
    .unwrap();
    bytes.extend_from_slice(b"\n\n");
    bytes
}

#[test]
fn legacy_checkpoint_and_matching_journal_restore_the_original_full_record() {
    use crate::event_journal::{EVENTS_DIRECTORY, EventJournal, journal_path};
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let events = turns(&id, 3, "original evidence");
    let original = legacy_bytes(&id, 6, &events[..6]);
    fs::create_dir_all(root.path().join(SNAPSHOTS_DIRECTORY)).unwrap();
    fs::write(snapshot_path(root.path(), &id), &original).unwrap();
    fs::create_dir_all(root.path().join(EVENTS_DIRECTORY)).unwrap();
    let journal_path = journal_path(&root.path().join(EVENTS_DIRECTORY), &id);
    let mut journal_bytes =
        format!("{{\"schemaVersion\":1,\"sessionId\":\"{id}\",\"compactedThrough\":6}}\n")
            .into_bytes();
    for event in &events[6..] {
        journal_bytes.extend(serde_json::to_vec(event).unwrap());
        journal_bytes.push(b'\n');
    }
    fs::write(&journal_path, &journal_bytes).unwrap();
    let before = EventJournal::read_passive_all(root.path(), &id)
        .unwrap()
        .events;
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    let bundles = migration_bundles(root.path(), &id);
    assert_eq!(bundles.len(), 1);
    let bundle = &bundles[0];
    assert_eq!(fs::read(bundle.join("snapshot.json")).unwrap(), original);
    assert_eq!(
        fs::read(bundle.join("journal.jsonl")).unwrap(),
        journal_bytes
    );
    let stamp = file_stamp(&bundle.join("snapshot.json")).unwrap();
    journal.compact(&view(&id, 9)).unwrap();
    assert_eq!(file_stamp(&bundle.join("snapshot.json")).unwrap(), stamp);
    assert_eq!(migration_bundles(root.path(), &id).len(), 1);
    drop(journal);
    // Restoring only the old head would leave an incompatible newer journal.
    fs::copy(
        bundle.join("snapshot.json"),
        snapshot_path(root.path(), &id),
    )
    .unwrap();
    assert!(EventJournal::read_passive_all(root.path(), &id).is_err());
    fs::copy(bundle.join("journal.jsonl"), &journal_path).unwrap();
    let old: SnapshotFileV1 =
        serde_json::from_slice(&fs::read(bundle.join("snapshot.json")).unwrap()).unwrap();
    assert_eq!(old.schema_version, 1);
    assert_eq!(old.events, events[..6]);
    assert_eq!(
        EventJournal::read_passive_all(root.path(), &id)
            .unwrap()
            .events,
        before
    );
    // Re-upgrading that restored pair reuses the original backup unchanged.
    EventJournal::open(root.path(), id.clone()).unwrap();
    assert_eq!(migration_bundles(root.path(), &id).len(), 1);
    assert_eq!(file_stamp(&bundle.join("snapshot.json")).unwrap(), stamp);
    assert_eq!(
        EventJournal::read_passive_all(root.path(), &id)
            .unwrap()
            .events,
        before
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(bundle).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(bundle.join("snapshot.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}

#[test]
fn direct_publication_and_a_new_legacy_generation_never_overwrite_the_first_backup() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let events = turns(&id, 3, "reply");
    fs::create_dir_all(root.path().join(SNAPSHOTS_DIRECTORY)).unwrap();
    let original = legacy_bytes(&id, 3, &events[..3]);
    fs::write(snapshot_path(root.path(), &id), &original).unwrap();
    replace(root.path(), &view(&id, 6), &events[..6]).unwrap();
    let first = migration_bundles(root.path(), &id).pop().unwrap();
    let stamp = file_stamp(&first.join("snapshot.json")).unwrap();
    replace(root.path(), &view(&id, 9), &events).unwrap();
    assert_eq!(migration_bundles(root.path(), &id).len(), 1);
    let newer_legacy = legacy_bytes(&id, 6, &events[..6]);
    fs::write(snapshot_path(root.path(), &id), &newer_legacy).unwrap();
    load(root.path(), &id).unwrap();
    assert_eq!(migration_bundles(root.path(), &id).len(), 2);
    assert_eq!(fs::read(first.join("snapshot.json")).unwrap(), original);
    assert_eq!(file_stamp(&first.join("snapshot.json")).unwrap(), stamp);
}

#[test]
fn a_changed_backup_refuses_migration_and_preserves_the_legacy_head() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let events = turns(&id, 1, "reply");
    fs::create_dir_all(root.path().join(SNAPSHOTS_DIRECTORY)).unwrap();
    let original = legacy_bytes(&id, 3, &events);
    fs::write(snapshot_path(root.path(), &id), &original).unwrap();
    // Simulate a crash after the backup but before publishing schema 2.
    migration_backup::preserve(root.path(), &id).unwrap();
    let bundle = migration_bundles(root.path(), &id).pop().unwrap();
    fs::write(bundle.join("snapshot.json"), b"damaged backup").unwrap();
    assert!(load(root.path(), &id).is_err());
    assert_eq!(fs::read(snapshot_path(root.path(), &id)).unwrap(), original);
    assert_eq!(
        fs::read(bundle.join("snapshot.json")).unwrap(),
        b"damaged backup"
    );
}

#[test]
fn legacy_backups_live_until_their_own_session_is_deleted_or_expires() {
    let root = tempfile::tempdir().unwrap();
    let keep = SessionId::new();
    let expire = SessionId::new();
    fs::create_dir_all(root.path().join(SNAPSHOTS_DIRECTORY)).unwrap();
    for id in [&keep, &expire] {
        fs::write(
            snapshot_path(root.path(), id),
            legacy_bytes(id, 3, &turns(id, 1, "reply")),
        )
        .unwrap();
        load(root.path(), id).unwrap();
    }
    let kept = migration_bundles(root.path(), &keep).pop().unwrap();
    let expired = migration_bundles(root.path(), &expire).pop().unwrap();
    prune_except(root.path(), std::slice::from_ref(&keep)).unwrap();
    assert!(kept.join("snapshot.json").exists());
    assert!(!expired.exists());
    remove(root.path(), &keep).unwrap();
    assert!(!kept.exists());
}

#[test]
fn legacy_migration_refuses_linked_backup_storage_without_writing_outside() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    fs::create_dir_all(root.path().join(SNAPSHOTS_DIRECTORY)).unwrap();
    let original = legacy_bytes(&id, 0, &[]);
    fs::write(snapshot_path(root.path(), &id), &original).unwrap();
    crate::test_paths::directory_link(outside.path(), &segments::directory(root.path(), &id));
    assert!(load(root.path(), &id).is_err());
    assert_eq!(fs::read(snapshot_path(root.path(), &id)).unwrap(), original);
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[test]
fn an_unpublished_checkpoint_and_retries_keep_the_last_head_and_sealed_blocks() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let first = turns(&id, 1, "reply");
    replace(root.path(), &view(&id, 3), &first).unwrap();
    let original = head(root.path(), &id);
    let first_path = segment_path(
        root.path(),
        &id,
        original["segments"][0]["sha256"].as_str().unwrap(),
    );
    let stamp = file_stamp(&first_path).unwrap();
    let extended = turns(&id, 3, "reply");
    segments::prepare(root.path(), &id, &extended).unwrap();
    assert_eq!(
        read_passive(root.path(), &id).unwrap().unwrap().events,
        first
    );
    replace(root.path(), &view(&id, 9), &extended).unwrap();
    replace(root.path(), &view(&id, 9), &extended).unwrap();
    assert_eq!(file_stamp(&first_path).unwrap(), stamp);
    assert_eq!(
        head(root.path(), &id)["segments"][0],
        original["segments"][0]
    );
    assert_eq!(
        read_passive(root.path(), &id).unwrap().unwrap().events,
        extended
    );
}

#[test]
fn forked_and_rewound_prefixes_keep_native_turn_ids_without_changing_the_source() {
    let root = tempfile::tempdir().unwrap();
    let parent = SessionId::new();
    let child = SessionId::new();
    let original = turns(&parent, 3, "reply");
    replace(root.path(), &view(&parent, 9), &original).unwrap();
    let before = fs::read(snapshot_path(root.path(), &parent)).unwrap();
    let kept = original[..6]
        .iter()
        .cloned()
        .map(|mut e| {
            e.session_id = child.clone();
            e
        })
        .collect::<Vec<_>>();
    replace(root.path(), &view(&child, 6), &kept).unwrap();
    assert_eq!(
        read_passive(root.path(), &child).unwrap().unwrap().events,
        kept
    );
    replace(root.path(), &view(&child, 3), &kept[..3]).unwrap();
    assert_eq!(
        read_passive(root.path(), &child).unwrap().unwrap().events,
        kept[..3]
    );
    assert_eq!(
        read_passive(root.path(), &parent).unwrap().unwrap().events,
        original
    );
    assert_eq!(
        fs::read(snapshot_path(root.path(), &parent)).unwrap(),
        before
    );
}

#[test]
fn deletion_and_retention_remove_only_their_sessions_segment_directories() {
    let root = tempfile::tempdir().unwrap();
    let keep = SessionId::new();
    let expire = SessionId::new();
    for id in [&keep, &expire] {
        replace(root.path(), &view(id, 3), &turns(id, 1, "reply")).unwrap();
    }
    let keep_h = head(root.path(), &keep);
    let expire_h = head(root.path(), &expire);
    let keep_path = segment_path(
        root.path(),
        &keep,
        keep_h["segments"][0]["sha256"].as_str().unwrap(),
    );
    let expire_path = segment_path(
        root.path(),
        &expire,
        expire_h["segments"][0]["sha256"].as_str().unwrap(),
    );
    prune_except(root.path(), std::slice::from_ref(&keep)).unwrap();
    assert!(keep_path.exists() && !expire_path.exists());
    remove(root.path(), &keep).unwrap();
    assert!(!keep_path.exists());
}

#[test]
fn a_segment_directory_link_cannot_redirect_an_owned_write() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    fs::create_dir_all(root.path().join(SNAPSHOTS_DIRECTORY)).unwrap();
    crate::test_paths::directory_link(
        outside.path(),
        &root
            .path()
            .join(SNAPSHOTS_DIRECTORY)
            .join(format!("{}.segments", encoded_session_id(&id))),
    );
    assert!(replace(root.path(), &view(&id, 3), &turns(&id, 1, "reply")).is_err());
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}

fn segment_files(root: &Path, id: &SessionId) -> (Vec<String>, Vec<String>) {
    let mut blocks = Vec::new();
    let mut indexes = Vec::new();
    for entry in fs::read_dir(segments::directory(root, id)).unwrap() {
        let entry = entry.unwrap();
        if !entry.file_type().unwrap().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(stem) = name.strip_suffix(".turns.json") {
            indexes.push(stem.to_owned());
        } else if let Some(stem) = name.strip_suffix(".json") {
            blocks.push(stem.to_owned());
        }
    }
    blocks.sort();
    indexes.sort();
    (blocks, indexes)
}

#[test]
fn replacement_removes_unreferenced_blocks_and_indexes_while_keeping_backups_and_live_blocks() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let initial = turns(&id, 3, "before");
    fs::create_dir_all(root.path().join(SNAPSHOTS_DIRECTORY)).unwrap();
    fs::write(
        snapshot_path(root.path(), &id),
        legacy_bytes(&id, 9, &initial),
    )
    .unwrap();
    load(root.path(), &id).unwrap();
    assert_eq!(migration_bundles(root.path(), &id).len(), 1);
    let (before_blocks, before_indexes) = segment_files(root.path(), &id);
    assert_eq!(before_blocks.len(), 3);
    assert_eq!(before_indexes, before_blocks);

    // Prepare an unpublished set of blocks first: the current head and its
    // blocks stay untouched until a head referencing the replacement publishes.
    let rewritten = turns(&id, 2, "after");
    segments::prepare(root.path(), &id, &rewritten).unwrap();
    assert_eq!(
        read_passive(root.path(), &id).unwrap().unwrap().events,
        initial
    );
    assert_eq!(segment_files(root.path(), &id).0.len(), 5);

    // Publishing the replacement removes both the replaced blocks and their
    // turn indices, while keeping the pre-migration backup intact.
    replace(root.path(), &view(&id, 6), &rewritten).unwrap();
    let expected: Vec<String> = {
        let mut hashes: Vec<String> = head(root.path(), &id)["segments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["sha256"].as_str().unwrap().to_owned())
            .collect();
        hashes.sort();
        hashes
    };
    assert_eq!(
        segment_files(root.path(), &id),
        (expected.clone(), expected)
    );
    assert_eq!(migration_bundles(root.path(), &id).len(), 1);
    assert_eq!(
        read_passive(root.path(), &id).unwrap().unwrap().events,
        rewritten
    );

    // Rewinding to no completed turns removes every block and index file.
    replace(root.path(), &view(&id, 1), &rewritten[..1]).unwrap();
    assert_eq!(segment_files(root.path(), &id), (Vec::new(), Vec::new()));
    assert_eq!(migration_bundles(root.path(), &id).len(), 1);
    assert_eq!(
        read_passive(root.path(), &id).unwrap().unwrap().events,
        rewritten[..1]
    );
}

#[test]
fn active_passive_history_pins_its_blocks_against_concurrent_checkpoint_cleanup() {
    use crate::event_journal::EventJournal;

    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    let initial = turns(&id, 2, "original");
    for event in &initial {
        journal.append(event).unwrap();
    }
    let mut snapshot = view(&id, 0);
    snapshot.apply_events(&initial);
    journal.compact(&snapshot).unwrap();
    let old_hashes = segment_files(root.path(), &id).0;
    assert_eq!(old_hashes.len(), 2);

    // `with_passive_history` releases the journal files lock before invoking
    // the callback. Replacing the snapshot inside the callback must keep the
    // pinned old blocks readable until the reader finishes.
    let visited = EventJournal::with_passive_history(root.path(), &id, |history| {
        let rewritten = turns(&id, 1, "replaced");
        replace(root.path(), &view(&id, 3), &rewritten).unwrap();
        let (blocks_during_read, indexes_during_read) = segment_files(root.path(), &id);
        for hash in &old_hashes {
            assert!(
                blocks_during_read.contains(hash),
                "pinned block {hash} was removed while a passive reader held it"
            );
            assert!(
                indexes_during_read.contains(hash),
                "pinned turn index {hash} was removed while a passive reader held it"
            );
        }
        let mut seen = Vec::new();
        history.visit(1, 6, |event| {
            seen.push(event.clone());
            true
        })?;
        Ok(seen)
    })
    .unwrap();
    assert_eq!(visited, initial);

    // Once the reader drops its pin, the next publication sweeps the old files.
    let final_events = turns(&id, 1, "replaced");
    replace(root.path(), &view(&id, 3), &final_events).unwrap();
    let (blocks_after, indexes_after) = segment_files(root.path(), &id);
    assert_eq!(blocks_after.len(), 1);
    assert_eq!(indexes_after, blocks_after);
    for hash in &old_hashes {
        assert!(!blocks_after.contains(hash));
    }
}

#[cfg(unix)]
#[test]
fn unreferenced_cleanup_ignores_symlinks_in_the_segment_directory() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let target = outside.path().join("kept.txt");
    fs::write(&target, b"do not touch").unwrap();
    let initial = turns(&id, 1, "first");
    replace(root.path(), &view(&id, 3), &initial).unwrap();
    let link = segments::directory(root.path(), &id).join(format!("{}.json", "a".repeat(64)));
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let next = turns(&id, 1, "second");
    replace(root.path(), &view(&id, 3), &next).unwrap();
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read(&target).unwrap(), b"do not touch");
}

fn corrupt_backups(root: &Path, id: &SessionId) -> Vec<PathBuf> {
    let prefix = format!("{}.corrupt-", encoded_session_id(id));
    fs::read_dir(root.join(SNAPSHOTS_DIRECTORY))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&prefix)
        })
        .collect()
}

#[test]
fn decodable_quarantined_head_keeps_its_blocks_while_sweeping_other_orphans() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let gen1 = turns(&id, 2, "gen1");
    replace(root.path(), &view(&id, 6), &gen1).unwrap();
    let gen1_hashes = segment_files(root.path(), &id).0;
    assert_eq!(gen1_hashes.len(), 2);

    // Mutate `seq` so `load` quarantines the head while leaving the v2 JSON
    // structure and segment manifest decodable.
    let mut bad_head = head(root.path(), &id);
    bad_head["seq"] = serde_json::json!(999);
    fs::write(
        snapshot_path(root.path(), &id),
        serde_json::to_vec(&bad_head).unwrap(),
    )
    .unwrap();
    assert!(load(root.path(), &id).unwrap().is_none());
    let backups = corrupt_backups(root.path(), &id);
    assert_eq!(backups.len(), 1);

    // Publishing gen2 keeps gen1's blocks alongside gen2's.
    let gen2 = turns(&id, 1, "gen2");
    replace(root.path(), &view(&id, 3), &gen2).unwrap();
    let gen2_hashes: Vec<String> = head(root.path(), &id)["segments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["sha256"].as_str().unwrap().to_owned())
        .collect();
    let (blocks, indexes) = segment_files(root.path(), &id);
    for hash in gen1_hashes.iter().chain(&gen2_hashes) {
        assert!(blocks.contains(hash));
        assert!(indexes.contains(hash));
    }

    // Publishing gen3 sweeps gen2 (neither live nor referenced by the
    // quarantined head) while retaining gen1 and gen3.
    let gen3 = turns(&id, 1, "gen3");
    replace(root.path(), &view(&id, 3), &gen3).unwrap();
    let gen3_hashes: Vec<String> = head(root.path(), &id)["segments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["sha256"].as_str().unwrap().to_owned())
        .collect();
    let (blocks, indexes) = segment_files(root.path(), &id);
    for hash in gen1_hashes.iter().chain(&gen3_hashes) {
        assert!(blocks.contains(hash), "missing retained block {hash}");
        assert!(indexes.contains(hash), "missing retained index {hash}");
    }
    for hash in &gen2_hashes {
        assert!(!blocks.contains(hash), "orphan block {hash} was not swept");
        assert!(!indexes.contains(hash), "orphan index {hash} was not swept");
    }

    // A decodable legacy v1 corrupt backup names no segments and does not stop
    // unreferenced v2 blocks from being reclaimed.
    let legacy_corrupt = root
        .path()
        .join(SNAPSHOTS_DIRECTORY)
        .join(format!("{}.corrupt-legacy-v1", encoded_session_id(&id)));
    fs::write(&legacy_corrupt, legacy_bytes(&id, 3, &gen3)).unwrap();
    let gen4 = turns(&id, 1, "gen4");
    replace(root.path(), &view(&id, 3), &gen4).unwrap();
    let gen4_hashes: Vec<String> = head(root.path(), &id)["segments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["sha256"].as_str().unwrap().to_owned())
        .collect();
    let (blocks, indexes) = segment_files(root.path(), &id);
    for hash in gen1_hashes.iter().chain(&gen4_hashes) {
        assert!(blocks.contains(hash));
        assert!(indexes.contains(hash));
    }
    for hash in &gen3_hashes {
        assert!(!blocks.contains(hash));
        assert!(!indexes.contains(hash));
    }

    // Once the quarantined backups are gone, a subsequent publication reclaims
    // gen1's blocks as well.
    for backup in corrupt_backups(root.path(), &id) {
        fs::remove_file(backup).unwrap();
    }
    replace(root.path(), &view(&id, 3), &gen4).unwrap();
    assert_eq!(
        segment_files(root.path(), &id),
        (gen4_hashes.clone(), gen4_hashes)
    );
}

#[test]
fn undecodable_quarantined_head_skips_cleaning_its_session_directory_only() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let other = SessionId::new();

    let gen1 = turns(&id, 2, "gen1");
    replace(root.path(), &view(&id, 6), &gen1).unwrap();
    let gen1_hashes = segment_files(root.path(), &id).0;

    let other1 = turns(&other, 1, "other1");
    replace(root.path(), &view(&other, 3), &other1).unwrap();
    let other1_hashes = segment_files(root.path(), &other).0;

    // Truncated JSON is quarantined and cannot be decoded.
    fs::write(snapshot_path(root.path(), &id), b"{ truncated head").unwrap();
    assert!(load(root.path(), &id).unwrap().is_none());
    assert_eq!(corrupt_backups(root.path(), &id).len(), 1);

    let gen2 = turns(&id, 1, "gen2");
    replace(root.path(), &view(&id, 3), &gen2).unwrap();
    let gen2_hashes: Vec<String> = head(root.path(), &id)["segments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["sha256"].as_str().unwrap().to_owned())
        .collect();

    // Even blocks from gen2 (which are neither live nor from before quarantine)
    // stay untouched while an undecodable corrupt backup exists for `id`.
    let gen3 = turns(&id, 1, "gen3");
    replace(root.path(), &view(&id, 3), &gen3).unwrap();
    let gen3_hashes: Vec<String> = head(root.path(), &id)["segments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["sha256"].as_str().unwrap().to_owned())
        .collect();
    let (blocks, indexes) = segment_files(root.path(), &id);
    for hash in gen1_hashes.iter().chain(&gen2_hashes).chain(&gen3_hashes) {
        assert!(
            blocks.contains(hash),
            "block {hash} should stay while corrupt backup is undecodable"
        );
        assert!(
            indexes.contains(hash),
            "index {hash} should stay while corrupt backup is undecodable"
        );
    }

    // Another session without corrupt backups still reclaims its old blocks.
    let other2 = turns(&other, 1, "other2");
    replace(root.path(), &view(&other, 3), &other2).unwrap();
    let other2_hashes: Vec<String> = head(root.path(), &other)["segments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["sha256"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        segment_files(root.path(), &other),
        (other2_hashes.clone(), other2_hashes)
    );
    for hash in &other1_hashes {
        assert!(!segment_files(root.path(), &other).0.contains(hash));
    }

    // Removing the undecodable corrupt backup lets the next checkpoint sweep.
    for backup in corrupt_backups(root.path(), &id) {
        fs::remove_file(backup).unwrap();
    }
    replace(root.path(), &view(&id, 3), &gen3).unwrap();
    assert_eq!(
        segment_files(root.path(), &id),
        (gen3_hashes.clone(), gen3_hashes)
    );
}

#[cfg(unix)]
#[test]
fn symlinked_corrupt_backup_is_not_followed_and_skips_cleanup() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let id = SessionId::new();

    let gen1 = turns(&id, 1, "gen1");
    replace(root.path(), &view(&id, 3), &gen1).unwrap();
    let gen1_hashes = segment_files(root.path(), &id).0;

    // Put a valid-looking empty v2 snapshot outside and symlink it as a corrupt
    // backup; cleanup must treat the symlink as unreadable rather than reading
    // through it and reclaiming gen1.
    let outside_head = outside.path().join("empty.json");
    let empty_v2 = SnapshotFileV2 {
        schema_version: SNAPSHOT_SCHEMA_VERSION,
        session_id: id.clone(),
        seq: 0,
        snapshot: view(&id, 0),
        segments: Vec::new(),
        events: Vec::new(),
    };
    fs::write(&outside_head, serde_json::to_vec(&empty_v2).unwrap()).unwrap();
    let corrupt_link = root
        .path()
        .join(SNAPSHOTS_DIRECTORY)
        .join(format!("{}.corrupt-link", encoded_session_id(&id)));
    std::os::unix::fs::symlink(&outside_head, &corrupt_link).unwrap();

    let gen2 = turns(&id, 1, "gen2");
    replace(root.path(), &view(&id, 3), &gen2).unwrap();
    let (blocks, _) = segment_files(root.path(), &id);
    for hash in &gen1_hashes {
        assert!(blocks.contains(hash));
    }
}

#[cfg(windows)]
#[test]
fn checkpoint_succeeds_when_an_old_block_lacks_delete_sharing_and_reclaims_after_release() {
    use std::os::windows::fs::OpenOptionsExt;

    use crate::event_journal::EventJournal;

    // FILE_SHARE_READ | FILE_SHARE_WRITE without FILE_SHARE_DELETE (0x4):
    // readers (including the checkpoint's load) can still open the old block,
    // while DeleteFileW fails with ERROR_SHARING_VIOLATION until the handle drops.
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;

    fn append_turn(
        journal: &EventJournal,
        id: &SessionId,
        events: &mut Vec<SessionEvent>,
        turn: usize,
    ) {
        let turn_id = Some(TurnId::parse(format!("native-turn-{turn}")).unwrap());
        let task_list = |text: String| SessionEventKind::TasksChanged {
            tasks: serde_json::from_value(serde_json::json!({
                "items": [{"id": "task", "description": text, "ambient": false}],
                "liveBackground": [],
                "observing": true,
            }))
            .unwrap(),
        };
        let kinds = [
            SessionEventKind::TurnStarted {
                prompt: format!("turn-{turn}"),
                skill: None,
                attachments: Vec::new(),
                mentions: Vec::new(),
                origin: None,
            },
            task_list(format!("step one of turn {turn}")),
            SessionEventKind::AgentMessageChunk {
                text: format!("answer-{turn}"),
            },
            task_list(format!("step two of turn {turn}")),
            SessionEventKind::TurnCompleted {
                status: TurnStatus::Completed,
                stop_reason: "end_turn".into(),
            },
        ];
        for kind in kinds {
            let event = SessionEvent {
                session_id: id.clone(),
                turn_id: turn_id.clone(),
                seq: events.len() as u64 + 1,
                event: kind,
            };
            journal.append(&event).unwrap();
            events.push(event);
        }
    }

    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    let mut events = Vec::new();
    append_turn(&journal, &id, &mut events, 0);
    let mut snapshot = view(&id, 0);
    snapshot.apply_events(&events);
    journal.compact(&snapshot).unwrap();

    let old_hashes = segment_files(root.path(), &id).0;
    assert_eq!(old_hashes.len(), 1);
    let old_hash = old_hashes.into_iter().next().unwrap();
    let old_path = segment_path(root.path(), &id, &old_hash);
    assert!(old_path.exists());

    // Hold the old block open without FILE_SHARE_DELETE while enough newer turns
    // with task lists arrive to coalesce turn 0's tasks and rewrite its block.
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&old_path)
        .unwrap();

    for turn in 1..=5 {
        append_turn(&journal, &id, &mut events, turn);
    }
    snapshot.apply_events(&events);
    journal.compact(&snapshot).unwrap();

    let live_hashes: Vec<String> = {
        let mut hashes: Vec<String> = head(root.path(), &id)["segments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["sha256"].as_str().unwrap().to_owned())
            .collect();
        hashes.sort();
        hashes
    };
    assert!(
        !live_hashes.contains(&old_hash),
        "expected turn 0's block to be rewritten to a new hash"
    );
    assert!(
        old_path.exists(),
        "held block should remain on disk when DeleteFileW hits a sharing violation"
    );
    assert_eq!(
        EventJournal::read_passive_all(root.path(), &id)
            .unwrap()
            .events
            .len(),
        events.len()
    );

    // Once the handle is released, the next checkpoint removes the stale block.
    drop(held);
    journal.compact(&snapshot).unwrap();
    assert!(
        !old_path.exists(),
        "stale block should be removed once the handle without FILE_SHARE_DELETE is released"
    );
    assert_eq!(
        segment_files(root.path(), &id),
        (live_hashes.clone(), live_hashes)
    );
}
