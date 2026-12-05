//! Review round 17 (the conversation record): proofs that fail on the code as
//! it stands. Each test states what a reader of the record is owed.
use super::tests::{apply_all, record, view};
use super::*;
use synchord_protocol::TurnStatus;

/// A record as a build before the thought merge wrote it: every thinking
/// delta an event of its own, so each turn holds a run of adjacent ones.
fn unmerged_turns(id: &SessionId, turns: usize, thoughts: usize) -> Vec<SessionEvent> {
    let mut events = Vec::new();
    for turn in 0..turns {
        let mut kinds = vec![SessionEventKind::TurnStarted {
            prompt: format!("turn-{turn}"),
            skill: None,
            attachments: vec![],
            mentions: vec![],
            origin: None,
        }];
        kinds.extend(
            (0..thoughts).map(|part| SessionEventKind::AgentThoughtChunk {
                text: format!("<{turn}.{part}>"),
            }),
        );
        kinds.push(SessionEventKind::AgentMessageChunk {
            text: format!("answer-{turn}"),
        });
        kinds.push(SessionEventKind::TurnCompleted {
            status: TurnStatus::Completed,
            stop_reason: "end_turn".into(),
        });
        for kind in kinds {
            let mut event = record(id, events.len() as u64 + 1, kind);
            event.turn_id = Some(TurnId::parse(format!("native-{turn}")).unwrap());
            events.push(event);
        }
    }
    events
}

/// Page as the desktop, the phone and the test client do: from the last
/// returned event's seq for as long as the page says there is more.
fn page_through(root: &Path, id: &SessionId, latest: Option<u64>) -> Vec<SessionEvent> {
    let mut all = Vec::new();
    let mut after = 0;
    for _ in 0..64 {
        let (page, _) =
            EventJournal::read_passive_with_turn_limit(root, id, after, latest).unwrap();
        let last = page.events.last().map(|event| event.seq);
        all.extend(page.events);
        if !page.has_more {
            return all;
        }
        after = last.expect("a page that reports more returns progress");
    }
    panic!("paging did not end");
}

fn answers(events: &[SessionEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match &event.event {
            SessionEventKind::AgentMessageChunk { text } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn thinking_of(events: &[SessionEvent], turn: usize) -> String {
    let turn = TurnId::parse(format!("native-{turn}")).unwrap();
    events
        .iter()
        .filter(|event| event.turn_id.as_ref() == Some(&turn))
        .filter_map(|event| match &event.event {
            SessionEventKind::AgentThoughtChunk { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// F1. A conversation recorded before the merge, longer than one page, with
/// anything at all in its journal after the last checkpoint: the read merges
/// the stored page's thought runs, the page is then short of its limit, and
/// the journal's tail (which lies after everything stored) is returned in the
/// same page. The reader's next cursor is the tail's seq, and the stored
/// history between the first page and the tail is never returned.
#[test]
fn paging_an_unmerged_record_with_a_journal_tail_returns_every_answer() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let stored = unmerged_turns(&id, 300, 6);
    let through = stored.len() as u64;
    session_snapshot::replace(root.path(), &view(&id, through), &stored).unwrap();
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    let mut tail = record(&id, through + 1, SessionEventKind::SkillsChanged);
    tail.turn_id = None;
    journal.append(&tail).unwrap();

    let read = page_through(root.path(), &id, None);
    let expected: Vec<String> = (0..300).map(|turn| format!("answer-{turn}")).collect();
    let got = answers(&read);
    assert_eq!(
        got.len(),
        expected.len(),
        "answers returned: {} of {}; the last one returned was {:?}",
        got.len(),
        expected.len(),
        got.last()
    );
    assert_eq!(got, expected);
}

/// F1, the window of the newest turns (`latestTurns`, the history page's
/// preview): the same page limit after the same merge.
#[test]
fn the_newest_turns_of_an_unmerged_record_with_a_journal_tail_are_all_returned() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let stored = unmerged_turns(&id, 300, 6);
    let through = stored.len() as u64;
    session_snapshot::replace(root.path(), &view(&id, through), &stored).unwrap();
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    let mut tail = record(&id, through + 1, SessionEventKind::SkillsChanged);
    tail.turn_id = None;
    journal.append(&tail).unwrap();

    let read = page_through(root.path(), &id, Some(200));
    let expected: Vec<String> = (100..300).map(|turn| format!("answer-{turn}")).collect();
    let got = answers(&read);
    assert_eq!(
        got.len(),
        expected.len(),
        "answers returned: {} of {}; the last one returned was {:?}",
        got.len(),
        expected.len(),
        got.last()
    );
    assert_eq!(got, expected);
}

/// F2. The same kind of record with nothing in its journal: a page whose raw
/// end falls inside a thought run returns that run merged into its first
/// chunk, so the reader's next cursor is the run's first seq, and the next
/// page returns the rest of the run again, merged into its second chunk.
#[test]
fn paging_an_unmerged_record_repeats_no_thinking() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    // 13 events a turn: the 1025th stored event is a turn's tenth thought.
    let stored = unmerged_turns(&id, 200, 10);
    let through = stored.len() as u64;
    session_snapshot::replace(root.path(), &view(&id, through), &stored).unwrap();

    let read = page_through(root.path(), &id, None);
    for turn in 0..200 {
        assert_eq!(
            thinking_of(&read, turn),
            thinking_of(&stored, turn),
            "turn {turn}'s thinking as read back"
        );
    }
}

/// F3. Merged thinking is not missing history. A checkpoint merges a turn's
/// adjacent thought chunks into the first, and the seqs of the others are no
/// longer in the record; every reader then reports an omitted prefix, which
/// export writes into the file ("Some earlier conversation history is
/// unavailable") and a saved side conversation shows as omitted events.
#[test]
fn merged_thinking_is_not_reported_as_missing_history() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    let events = unmerged_turns(&id, 1, 2);
    for event in &events {
        journal.append(event).unwrap();
    }
    journal.compact(&apply_all(&id, &events)).unwrap();

    let all = EventJournal::read_passive_all(root.path(), &id).unwrap();
    assert_eq!(thinking_of(&all.events, 0), "<0.0><0.1>");
    assert_eq!(answers(&all.events), ["answer-0"]);
    let page = EventJournal::read_passive(root.path(), &id, 0).unwrap();
    let (window, _) =
        EventJournal::read_passive_with_turn_limit(root.path(), &id, 0, Some(1)).unwrap();
    let search = EventJournal::with_passive_history(root.path(), &id, |history| {
        Ok(history.compacted_prefix_omitted)
    })
    .unwrap();
    assert_eq!(
        (
            all.compacted_prefix_omitted,
            page.compacted_prefix_omitted,
            window.compacted_prefix_omitted,
            search,
        ),
        (false, false, false, false),
        "missing history as reported by the whole read (export, a saved side conversation), \
         the paged read (session.events), the newest-turns read, and search and feedback's reader"
    );
}

/// F4. A checkpoint writes the record first and the shortened journal second.
/// When the second did not happen (the process ended between the two, or the
/// journal's replacement failed), the journal still holds the thought chunks
/// the record has merged. They were harmless duplicates of the record's own
/// events until the merge; now they fill the "gaps" the merge left and are
/// appended to the merged chunk again, on every read and for good at the next
/// checkpoint.
#[test]
fn a_checkpoint_without_its_journal_rewrite_repeats_no_thinking() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    let events = unmerged_turns(&id, 1, 3);
    // Everything but the turn's end: started, three thoughts, the answer.
    let (running, end) = events.split_at(events.len() - 1);
    for event in running {
        journal.append(event).unwrap();
    }
    let before_checkpoint = fs::read(&journal.path).unwrap();
    journal.compact(&apply_all(&id, running)).unwrap();
    // The record is written; the journal is as it was before its rewrite.
    fs::write(&journal.path, before_checkpoint).unwrap();
    drop(journal);

    let reopened = EventJournal::open(root.path(), id.clone()).unwrap();
    let read = reopened.read_after(0).unwrap();
    assert_eq!(
        thinking_of(&read.events, 0),
        "<0.0><0.1><0.2>",
        "as read after reopening"
    );
    reopened.append(&end[0]).unwrap();
    reopened.compact(&apply_all(&id, &events)).unwrap();
    let record = session_snapshot::read_passive(root.path(), &id)
        .unwrap()
        .expect("checkpoint record");
    assert_eq!(
        thinking_of(&record.events, 0),
        "<0.0><0.1><0.2>",
        "as the next checkpoint stored it"
    );
}

/// F5. A reader that continues from the last seq it holds (the phone's feed
/// after its connection came back, a side conversation read again) holds the
/// first chunks of a thought run as they arrived. The turn ends meanwhile; the
/// checkpoint merges the run into its first chunk, whose seq is at or before
/// the reader's cursor. Nothing after the cursor carries the rest of the run,
/// so that reader's turn keeps only the beginning of its thinking.
#[test]
fn a_reader_continuing_from_its_cursor_is_given_the_rest_of_a_turns_thinking() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    let events = unmerged_turns(&id, 1, 3);
    // Started and the first thought have arrived when the reader reads.
    for event in &events[..2] {
        journal.append(event).unwrap();
    }
    let first = EventJournal::read_passive(root.path(), &id, 0).unwrap();
    let cursor = first.events.last().expect("the first read").seq;
    for event in &events[2..] {
        journal.append(event).unwrap();
    }
    journal.compact(&apply_all(&id, &events)).unwrap();

    let next = EventJournal::read_passive(root.path(), &id, cursor).unwrap();
    let mut held = first.events;
    held.extend(next.events);
    assert_eq!(
        thinking_of(&held, 0),
        "<0.0><0.1><0.2>",
        "the reader's turn after catching up from seq {cursor}"
    );
}

/// F5. Every reader joins a replay with the stream by seq (the desktop's and
/// the phone's `mergeSessionEvents`): an event in both is one event. A read
/// while a turn is thinking returns the journal's tail merged into the run's
/// first chunk, so a later chunk that also arrives on the stream is in the
/// replay's text under another seq, and its text is shown twice.
#[test]
fn a_replay_joined_with_the_stream_by_seq_repeats_no_thinking() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    let events = unmerged_turns(&id, 1, 2);
    // The turn is running: started and two thought chunks are journaled.
    for event in &events[..3] {
        journal.append(event).unwrap();
    }
    // The reader attached before the second chunk was delivered, and its
    // read was answered after it: the chunk is in both.
    let replayed = EventJournal::read_passive(root.path(), &id, 0).unwrap();
    let streamed = [events[2].clone()];
    let mut joined = std::collections::BTreeMap::new();
    for event in replayed.events.into_iter().chain(streamed) {
        joined.insert(event.seq, event);
    }
    let joined: Vec<SessionEvent> = joined.into_values().collect();
    assert_eq!(thinking_of(&joined, 0), "<0.0><0.1>");
}

/// F6. A completed block is a file named by its bytes. A checkpoint that
/// changes an event in one (an earlier task list emptied once nine newer
/// ones exist, a thought run merged) writes the block again under another
/// name, and nothing removes the file the record no longer names: a
/// conversation's folder grows by a block for every block rewritten, for as
/// long as it is kept.
#[test]
fn a_checkpoint_leaves_no_block_file_the_record_no_longer_names() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let journal = EventJournal::open(root.path(), id.clone()).unwrap();
    let mut events: Vec<SessionEvent> = Vec::new();
    // Twenty turns as a day's work goes: each changes the task list twice.
    for turn in 0..20 {
        let turn_id = TurnId::parse(format!("native-{turn}")).unwrap();
        let task_list = |text: String| SessionEventKind::TasksChanged {
            tasks: serde_json::from_value(serde_json::json!({
                "items": [{"id": "task", "description": text, "ambient": false}],
                "liveBackground": [],
                "observing": true,
            }))
            .unwrap(),
        };
        let kinds = vec![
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
        ];
        for kind in kinds {
            let mut event = record(&id, events.len() as u64 + 1, kind);
            event.turn_id = Some(turn_id.clone());
            journal.append(&event).unwrap();
            events.push(event);
        }
        // The turn's end is a checkpoint, as `persist_emitted` makes it.
        journal.compact(&apply_all(&id, &events)).unwrap();
    }
    let head: serde_json::Value = serde_json::from_slice(
        &fs::read(session_snapshot::snapshot_path(root.path(), &id)).unwrap(),
    )
    .unwrap();
    let named = head["segments"].as_array().map_or(0, Vec::len);
    let blocks = root
        .path()
        .join(session_snapshot::SNAPSHOTS_DIRECTORY)
        .join(format!("{}.segments", encoded_session_id(&id)));
    let (mut files, mut bytes, mut turn_indexes) = (0usize, 0u64, 0usize);
    for entry in fs::read_dir(&blocks).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.ends_with(".turns.json") {
            turn_indexes += 1;
        } else if name.ends_with(".json") {
            files += 1;
            bytes += entry.metadata().unwrap().len();
        }
    }
    let named_bytes: u64 = head["segments"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|segment| segment["bytes"].as_u64().unwrap())
        .sum();
    assert_eq!(
        (files, bytes, turn_indexes),
        (named, named_bytes, named),
        "block files, their bytes, and turn-index sidecars in the folder, against those the record names"
    );
}
