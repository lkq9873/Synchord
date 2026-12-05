use super::tests::{event, view};
use super::*;

#[test]
fn passive_readers_and_failed_opens_do_not_take_ownership_but_a_successor_does() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let old = EventJournal::open(root.path(), id.clone()).unwrap();
    let clone = old.clone();
    old.append(&event(&id, 1)).unwrap();
    EventJournal::read_passive_all(root.path(), &id).unwrap();
    clone.append(&event(&id, 2)).unwrap();
    // Invalid future snapshots refuse open without revoking a healthy owner.
    let path = session_snapshot::snapshot_path(root.path(), &id);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, r#"{"schemaVersion":999}"#).unwrap();
    assert!(EventJournal::open(root.path(), id.clone()).is_err());
    clone.append(&event(&id, 3)).unwrap();
    fs::remove_file(path).unwrap();
    let successor = EventJournal::open(root.path(), id.clone()).unwrap();
    successor.append(&event(&id, 4)).unwrap();
    let before = fs::read(&successor.path).unwrap();
    assert!(matches!(
        old.append(&event(&id, 4)),
        Err(EventJournalError::Superseded)
    ));
    assert!(matches!(
        clone.compact(&view(&id, 3)),
        Err(EventJournalError::Superseded)
    ));
    assert!(matches!(
        old.coalesce_in_place(),
        Err(EventJournalError::Superseded)
    ));
    assert_eq!(fs::read(&successor.path).unwrap(), before);
    assert_eq!(
        EventJournal::read_passive_all(root.path(), &id)
            .unwrap()
            .events
            .len(),
        4
    );
    // Same session id under another isolated state directory is independent.
    let isolated = tempfile::tempdir().unwrap();
    EventJournal::open(isolated.path(), id.clone()).unwrap();
    successor.append(&event(&id, 5)).unwrap();
}

#[cfg(unix)]
#[test]
fn a_failed_append_recovers_even_a_partial_tail_and_saves_the_new_permission() {
    use std::os::unix::fs::PermissionsExt;
    use synchord_protocol::{SessionConfigValue, SessionEventKind};
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    let mut snapshot = view(&id, 1);
    journal.append(&event(&id, 1)).unwrap();
    journal.compact(&snapshot).unwrap();
    fs::set_permissions(&journal.path, fs::Permissions::from_mode(0o400)).unwrap();
    snapshot.seq = 2;
    assert!(journal.persist_emitted(&snapshot, &event(&id, 2)).is_err());
    let head = session_snapshot::snapshot_path(root.path(), &id);
    fs::set_permissions(&head, fs::Permissions::from_mode(0o000)).unwrap();
    snapshot.seq = 3;
    assert!(journal.persist_emitted(&snapshot, &event(&id, 3)).is_err());
    fs::set_permissions(&journal.path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::set_permissions(&head, fs::Permissions::from_mode(0o600)).unwrap();
    // A write_all that writes part of a line before failing can leave this
    // tail if even rollback failed. No process restart is needed to repair it.
    OpenOptions::new()
        .append(true)
        .open(&journal.path)
        .unwrap()
        .write_all(b"{\"partial\":")
        .unwrap();
    let mut options = crate::session::snapshot_saved_in("default").config_options;
    options[0].current_value = SessionConfigValue::String("default".into());
    let changed = SessionEvent {
        session_id: id.clone(),
        seq: 4,
        turn_id: None,
        event: SessionEventKind::ConfigOptionsChanged {
            config_options: options.clone(),
        },
    };
    snapshot.apply_event(&changed);
    journal.persist_emitted(&snapshot, &changed).unwrap();
    journal.append(&event(&id, 5)).unwrap();
    let page = EventJournal::read_passive_all(root.path(), &id).unwrap();
    assert_eq!(page.snapshot.unwrap().config_options, options);
    assert!(page.events.iter().any(|event| matches!(&event.event, SessionEventKind::Notice { text, .. } if text.contains("2–3"))));
    let reopened = EventJournal::open(root.path(), id.clone()).unwrap();
    assert_eq!(reopened.next_seq().unwrap(), 6);
}

#[test]
fn a_missing_checkpoint_cannot_be_overwritten_by_a_later_live_checkpoint() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    journal.append(&event(&id, 1)).unwrap();
    journal.compact(&view(&id, 1)).unwrap();
    let path = session_snapshot::snapshot_path(root.path(), &id);
    fs::remove_file(&path).unwrap();
    journal.append(&event(&id, 2)).unwrap();
    assert!(journal.compact(&view(&id, 2)).is_err());
    assert!(!path.exists());
    assert!(EventJournal::read_passive_all(root.path(), &id).is_err());
}

#[cfg(unix)]
#[test]
fn an_inaccessible_or_over_capacity_snapshot_stays_in_place_for_retry() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    session_snapshot::replace(root.path(), &view(&id, 0), &[]).unwrap();
    let path = session_snapshot::snapshot_path(root.path(), &id);
    let bytes = fs::read(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    assert!(matches!(
        session_snapshot::load(root.path(), &id),
        Err(SessionSnapshotError::Io(_))
    ));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let file = OpenOptions::new().write(true).open(&path).unwrap();
    file.set_len(64 * 1024 * 1024 + 1).unwrap();
    assert!(matches!(
        session_snapshot::load(root.path(), &id),
        Err(SessionSnapshotError::Capacity(_))
    ));
    assert_eq!(fs::metadata(&path).unwrap().len(), 64 * 1024 * 1024 + 1);
}

#[test]
fn recovery_checkpoint_survives_a_crash_before_the_journal_is_replaced() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    journal.append(&event(&id, 1)).unwrap();
    let old_journal = fs::read(&journal.path).unwrap();
    // The recovery checkpoint was committed but its journal rewrite was not.
    let events = vec![event(&id, 1), event(&id, 2), event(&id, 3)];
    let snapshot = super::tests::apply_all(&id, &events);
    session_snapshot::replace(root.path(), &snapshot, &events).unwrap();
    fs::write(&journal.path, old_journal).unwrap();
    let resumed = EventJournal::open(root.path(), id.clone()).unwrap();
    assert_eq!(resumed.next_seq().unwrap(), 4);
    assert_eq!(
        EventJournal::read_passive_all(root.path(), &id)
            .unwrap()
            .events,
        events
    );
}

#[test]
fn an_oversized_config_event_still_checkpoints_the_permission_before_a_crash() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    let mut snapshot = view(&id, 0);
    let mut options = crate::session::snapshot_saved_in("default").config_options;
    options[0].description = Some("x".repeat(MAX_EVENT_BYTES));
    let changed = SessionEvent {
        session_id: id.clone(),
        seq: 1,
        turn_id: None,
        event: SessionEventKind::ConfigOptionsChanged {
            config_options: options.clone(),
        },
    };
    snapshot.apply_event(&changed);
    assert!(matches!(
        journal.persist_emitted(&snapshot, &changed),
        Err(EventJournalError::Capacity(_))
    ));
    let reopened = EventJournal::open(root.path(), id.clone()).unwrap();
    assert_eq!(reopened.next_seq().unwrap(), 2);
    assert_eq!(
        EventJournal::read_passive_all(root.path(), &id)
            .unwrap()
            .snapshot
            .unwrap()
            .config_options,
        options
    );
}
