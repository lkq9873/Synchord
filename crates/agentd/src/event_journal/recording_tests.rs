//! Each test states
//! what should hold and fails on `origin/main` 51d7c74b; they go with the
//! fixes.
use super::*;
use synchord_protocol::{SessionEventKind, TurnId, TurnStatus};

/// As `EventJournal::emit` does it: the event takes the live snapshot's next
/// sequence, the snapshot applies it, and only then is it persisted. A failed
/// write is logged by `emit` and the conversation goes on.
fn emit(
    journal: &EventJournal,
    snapshot: &mut SessionSnapshot,
    turn: &TurnId,
    kind: SessionEventKind,
) -> Result<(), EventJournalError> {
    let event = SessionEvent {
        session_id: snapshot.session_id.clone(),
        seq: snapshot.seq + 1,
        turn_id: Some(turn.clone()),
        event: kind,
    };
    snapshot.apply_event(&event);
    journal.persist_emitted(snapshot, &event)
}

fn started(prompt: String) -> SessionEventKind {
    SessionEventKind::TurnStarted {
        skill: None,
        prompt,
        attachments: vec![],
        mentions: Vec::new(),
        origin: None,
    }
}

fn said(text: &str) -> SessionEventKind {
    SessionEventKind::AgentMessageChunk {
        text: text.to_owned(),
    }
}

fn completed() -> SessionEventKind {
    SessionEventKind::TurnCompleted {
        status: TurnStatus::Completed,
        stop_reason: "end_turn".into(),
    }
}

fn recorded(root: &Path, id: &SessionId, text: &str) -> bool {
    EventJournal::read_passive_all(root, id).is_ok_and(|page| {
        page.events.iter().any(|event| {
            matches!(&event.event, SessionEventKind::AgentMessageChunk { text: kept } if kept == text)
        })
    })
}

/// F1. One event that cannot be written -- here a prompt over the 1 MiB an
/// event may be -- must not end the recording of everything after it. Today
/// the live snapshot's sequence has moved on and the journal's has not, so
/// every later event is refused ("event sequence is N; expected M") until the
/// conversation is reopened, without its turns since.
#[test]
fn an_event_too_large_to_save_does_not_end_the_recording() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    let mut snapshot = super::tests::view(&id, 0);
    let turn = TurnId::new();

    // Whatever becomes of the large event itself (cut, or left out and said
    // so), the small ones after it are the turn's answer and its end.
    let _ = emit(
        &journal,
        &mut snapshot,
        &turn,
        started("x".repeat(MAX_EVENT_BYTES)),
    );
    let answer = emit(&journal, &mut snapshot, &turn, said("the answer"));
    let done = emit(&journal, &mut snapshot, &turn, completed());
    assert!(
        answer.is_ok() && done.is_ok(),
        "events after one that could not be saved are refused: {answer:?}, {done:?}"
    );
    assert!(
        recorded(root.path(), &id, "the answer"),
        "a reopened conversation has lost the turn's answer"
    );
}

/// F1, the other way in: a write that fails once (a full disk, an I/O error)
/// and then works again. The file here refuses one append and takes the next.
#[cfg(unix)]
#[test]
fn a_write_that_failed_once_does_not_end_the_recording() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    let mut snapshot = super::tests::view(&id, 0);
    let turn = TurnId::new();
    emit(&journal, &mut snapshot, &turn, started("inspect".into())).unwrap();

    fs::set_permissions(&journal.path, fs::Permissions::from_mode(0o400)).unwrap();
    let refused = emit(&journal, &mut snapshot, &turn, said("while it failed"));
    fs::set_permissions(&journal.path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(
        refused.is_err(),
        "the test's write was meant to fail (does it run as root?)"
    );

    let answer = emit(
        &journal,
        &mut snapshot,
        &turn,
        said("after it worked again"),
    );
    let done = emit(&journal, &mut snapshot, &turn, completed());
    assert!(
        answer.is_ok() && done.is_ok(),
        "one failed write stops every later one: {answer:?}, {done:?}"
    );
    assert!(
        recorded(root.path(), &id, "after it worked again"),
        "a reopened conversation has lost what came after the failed write"
    );
}

/// F3. A snapshot that cannot be read at one moment (here: permission denied;
/// in the service: too many open files, an I/O error) is not a corrupt one.
/// `session_snapshot::load` moves it aside as corrupt all the same, and the
/// next checkpoint -- every turn's end -- then writes a new snapshot holding
/// only the journal's tail: the earlier turns' events are gone from the
/// record. The journal's own open treats an I/O error as no evidence of
/// corruption and leaves the file for a retry.
#[cfg(unix)]
#[test]
fn a_snapshot_that_cannot_be_read_once_keeps_the_earlier_turns() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    let mut snapshot = super::tests::view(&id, 0);
    let first = TurnId::new();
    emit(&journal, &mut snapshot, &first, started("one".into())).unwrap();
    emit(&journal, &mut snapshot, &first, said("first answer")).unwrap();
    emit(&journal, &mut snapshot, &first, completed()).unwrap();
    assert!(recorded(root.path(), &id, "first answer"));

    // The second turn's checkpoint cannot read the snapshot this once.
    let path = session_snapshot::snapshot_path(root.path(), &id);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    let second = TurnId::new();
    emit(&journal, &mut snapshot, &second, started("two".into())).unwrap();
    emit(&journal, &mut snapshot, &second, said("second answer")).unwrap();
    let _ = emit(&journal, &mut snapshot, &second, completed());
    if path.exists() {
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    assert!(
        recorded(root.path(), &id, "first answer"),
        "one failed read of the snapshot dropped the first turn from the record"
    );
}
