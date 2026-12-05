//! Review round 18 (the removal of block files a published head no longer
//! names): probes of what a reader and a later open are owed while blocks are
//! being removed.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::tests::{apply_all, record};
use super::*;
use synchord_protocol::TurnStatus;

/// One turn as a day's work goes: its task list changes twice, so a later
/// checkpoint empties the older lists and writes their blocks again under
/// other names -- which is what leaves a block for the removal to take.
fn turn(id: &SessionId, turn: usize, first_seq: u64) -> Vec<SessionEvent> {
    let turn_id = TurnId::parse(format!("native-{turn}")).unwrap();
    let task_list = |text: String| SessionEventKind::TasksChanged {
        tasks: serde_json::from_value(serde_json::json!({
            "items": [{"id": "task", "description": text, "ambient": false}],
            "liveBackground": [],
            "observing": true,
        }))
        .unwrap(),
    };
    vec![
        SessionEventKind::TurnStarted {
            prompt: format!("turn-{turn}"),
            skill: None,
            attachments: vec![],
            mentions: vec![],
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
    ]
    .into_iter()
    .enumerate()
    .map(|(at, kind)| {
        let mut event = record(id, first_seq + at as u64, kind);
        event.turn_id = Some(turn_id.clone());
        event
    })
    .collect()
}

fn whole(seqs: &[u64], what: &str) {
    assert_eq!(
        seqs,
        (1..=seqs.len() as u64).collect::<Vec<_>>(),
        "{what} returned a record with a hole or out of order"
    );
}

/// Every way the service reads a conversation, while its live journal ends
/// turns and checkpoints: none may meet a block the checkpoint removed, and
/// each returns the record whole as far as it had been written.
#[test]
fn readers_of_every_kind_meet_no_removed_block_while_checkpoints_rewrite_blocks() {
    const TURNS: usize = 60;
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let reads = Arc::new(AtomicUsize::new(0));
    let writer = {
        let (journal, id, done) = (journal.clone(), id.clone(), done.clone());
        std::thread::spawn(move || {
            let mut events: Vec<SessionEvent> = Vec::new();
            for number in 0..TURNS {
                for event in turn(&id, number, events.len() as u64 + 1) {
                    journal.append(&event).unwrap();
                    events.push(event);
                }
                journal.compact(&apply_all(&id, &events)).unwrap();
            }
            done.store(true, Ordering::SeqCst);
            events
        })
    };
    let mut readers = Vec::new();
    for kind in 0..6 {
        let (root, id, done, reads) = (
            root.path().to_path_buf(),
            id.clone(),
            done.clone(),
            reads.clone(),
        );
        readers.push(std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                match kind {
                    0 => {
                        let (mut seqs, mut after) = (Vec::new(), 0);
                        loop {
                            let page = EventJournal::read_passive(&root, &id, after).unwrap();
                            seqs.extend(page.events.iter().map(|event| event.seq));
                            after = seqs.last().copied().unwrap_or(after);
                            if !page.has_more {
                                break;
                            }
                        }
                        whole(&seqs, "session.events paging");
                    }
                    1 => {
                        let (page, _) =
                            EventJournal::read_passive_with_turn_limit(&root, &id, 0, Some(4))
                                .unwrap();
                        let seqs: Vec<u64> = page.events.iter().map(|event| event.seq).collect();
                        assert!(
                            seqs.windows(2).all(|pair| pair[0] + 1 == pair[1]),
                            "the newest turns came back with a hole: {seqs:?}"
                        );
                    }
                    2 => {
                        let seqs = EventJournal::with_passive_history(&root, &id, |history| {
                            // The files lock is released here: let checkpoints pass.
                            std::thread::sleep(std::time::Duration::from_millis(2));
                            let mut seqs = Vec::new();
                            history.visit(1, u64::MAX, |event| {
                                seqs.push(event.seq);
                                true
                            })?;
                            Ok(seqs)
                        })
                        .unwrap();
                        whole(&seqs, "search's capture");
                    }
                    3 => {
                        let seqs: Vec<u64> = read_session(&root, &id)
                            .iter()
                            .map(|event| event.seq)
                            .collect();
                        whole(&seqs, "read_session");
                    }
                    4 => {
                        let page = EventJournal::read_passive_all(&root, &id).unwrap();
                        let seqs: Vec<u64> = page.events.iter().map(|event| event.seq).collect();
                        whole(&seqs, "the whole record");
                    }
                    _ => {
                        // As a workspace move's preview loads it: no files lock.
                        if let Some(record) = session_snapshot::load(&root, &id).unwrap() {
                            let seqs: Vec<u64> =
                                record.events.iter().map(|event| event.seq).collect();
                            whole(&seqs, "an active load");
                        }
                    }
                }
                reads.fetch_add(1, Ordering::SeqCst);
            }
        }));
    }
    let events = writer.join().unwrap();
    for reader in readers {
        reader.join().unwrap();
    }
    assert!(reads.load(Ordering::SeqCst) > 0);
    // Nothing was set aside as corrupt, and the record is whole.
    let set_aside: Vec<String> = [EVENTS_DIRECTORY, session_snapshot::SNAPSHOTS_DIRECTORY]
        .iter()
        .flat_map(|directory| fs::read_dir(root.path().join(directory)).unwrap())
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".corrupt-"))
        .collect();
    assert_eq!(set_aside, Vec::<String>::new());
    let stored = session_snapshot::load(root.path(), &id).unwrap().unwrap();
    assert_eq!(stored.events.len(), events.len());
    // With every reader gone, one more checkpoint leaves only named blocks.
    journal.compact(&apply_all(&id, &events)).unwrap();
    let head: serde_json::Value = serde_json::from_slice(
        &fs::read(session_snapshot::snapshot_path(root.path(), &id)).unwrap(),
    )
    .unwrap();
    let mut named: Vec<String> = head["segments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|segment| format!("{}.json", segment["sha256"].as_str().unwrap()))
        .collect();
    named.sort();
    let blocks = root
        .path()
        .join(session_snapshot::SNAPSHOTS_DIRECTORY)
        .join(format!("{}.segments", encoded_session_id(&id)));
    let mut files: Vec<String> = fs::read_dir(&blocks)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| !name.ends_with(".turns.json"))
        .collect();
    files.sort();
    assert_eq!(files, named);
}
