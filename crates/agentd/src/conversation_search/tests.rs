use super::*;
use synchord_protocol::{AgentKind, AgentPath, SessionTransport, TurnStatus, WorkspaceRootId};

fn event(id: &SessionId, turn: &TurnId, seq: u64, kind: SessionEventKind) -> SessionEvent {
    SessionEvent {
        session_id: id.clone(),
        turn_id: Some(turn.clone()),
        seq,
        event: kind,
    }
}
fn start(prompt: &str) -> SessionEventKind {
    SessionEventKind::TurnStarted {
        prompt: prompt.into(),
        attachments: vec![],
        mentions: Vec::new(),
        skill: None,
        origin: None,
    }
}
fn chunk(text: &str) -> SessionEventKind {
    SessionEventKind::AgentMessageChunk { text: text.into() }
}
fn complete() -> SessionEventKind {
    SessionEventKind::TurnCompleted {
        status: TurnStatus::Completed,
        stop_reason: "done".into(),
    }
}
fn publish(root: &Path, id: &SessionId, events: &[SessionEvent]) {
    let identity = crate::session::SessionIdentity {
        attached_to: None,
        session_id: id.clone(),
        workspace_root: WorkspaceRootId::new(),
        native_session_id: None,
        transport: SessionTransport::Native,
        restored_snapshot: None,
        allow_replacement: false,
    };
    let mut snapshot = crate::session::initial_session_snapshot(
        &identity,
        AgentPath::new(root.to_string_lossy()).unwrap(),
        vec![],
        vec![],
        crate::session::SessionCapabilities::default(),
    );
    snapshot.apply_events(events);
    crate::session_snapshot::replace(root, &snapshot, events).unwrap();
}
fn query(
    id: &SessionId,
    word: &str,
    limit: u32,
    cursor: Option<String>,
) -> SearchConversationParams {
    SearchConversationParams {
        session_id: id.clone(),
        query: word.into(),
        limit: Some(limit),
        cursor,
        case_sensitive: false,
    }
}
fn window_params(id: &SessionId, hit: &ConversationOccurrence) -> ReadSearchWindowParams {
    ReadSearchWindowParams {
        session_id: id.clone(),
        occurrence_id: hit.id.clone(),
        before_events: Some(1),
        after_events: Some(1),
    }
}

#[test]
fn streamed_unicode_steers_and_literal_paging_keep_exact_utf16_source_ranges() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let turn = TurnId::new();
    let events = vec![
        event(&id, &turn, 1, start("😀城市 CITY")),
        event(&id, &turn, 2, chunk("前😀城")),
        event(&id, &turn, 3, chunk("市 CITY city")),
        event(
            &id,
            &turn,
            4,
            SessionEventKind::AgentThoughtChunk {
                text: "private 城市".into(),
            },
        ),
        event(
            &id,
            &turn,
            5,
            SessionEventKind::TurnSteered {
                prompt: "继续城市".into(),
                attachments: vec![],
                mentions: Vec::new(),
                skill: None,
            },
        ),
        event(&id, &turn, 6, complete()),
    ];
    publish(root.path(), &id, &events);
    let hits = search(root.path(), &query(&id, "城市", 20, None)).unwrap();
    assert_eq!(hits.occurrences.len(), 3);
    assert_eq!(
        hits.occurrences[0].ranges,
        vec![ConversationMatchRange {
            seq: 1,
            offset: 2,
            length: 2
        }]
    );
    assert_eq!(
        hits.occurrences[1].ranges,
        vec![
            ConversationMatchRange {
                seq: 2,
                offset: 3,
                length: 1
            },
            ConversationMatchRange {
                seq: 3,
                offset: 0,
                length: 1
            }
        ]
    );
    assert_eq!(
        (hits.occurrences[1].offset, hits.occurrences[1].length),
        (3, 2)
    );
    assert_eq!(hits.occurrences[2].seq, 5);
    let mut narrow = window_params(&id, &hits.occurrences[1]);
    narrow.before_events = Some(0);
    narrow.after_events = Some(0);
    let window = window(root.path(), &narrow).unwrap();
    assert_eq!(
        window.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
        vec![2, 3]
    );
    let a = search(root.path(), &query(&id, "city", 2, None)).unwrap();
    assert_eq!(a.occurrences.len(), 2);
    assert!(a.next_cursor.is_some());
    let b = search(root.path(), &query(&id, "CITY", 2, a.next_cursor.clone())).unwrap();
    assert_eq!(b.occurrences.len(), 1);
    assert!(b.next_cursor.is_none());
    assert_eq!(
        b.occurrences[0].ranges,
        vec![ConversationMatchRange {
            seq: 3,
            offset: 7,
            length: 4
        }]
    );
    assert_ne!(a.occurrences[1].id, b.occurrences[0].id);
    assert!(search(root.path(), &query(&id, "other", 2, a.next_cursor)).is_err());
    let mut exact = query(&id, "city", 20, None);
    exact.case_sensitive = true;
    assert_eq!(search(root.path(), &exact).unwrap().occurrences.len(), 1);
}

#[test]
fn snapshots_retractions_hidden_context_and_rewind_do_not_create_phantom_hits() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let turn = TurnId::new();
    let dropped = TurnId::new();
    let events = vec![
        event(
            &id,
            &turn,
            1,
            start("ask\n\n---\nSynchord team: HIDDEN_NOTE"),
        ),
        event(&id, &turn, 2, chunk("obsolete")),
        event(
            &id,
            &turn,
            3,
            SessionEventKind::AgentMessageSnapshot {
                text: "fresh".into(),
            },
        ),
        event(&id, &turn, 4, chunk(" answer")),
        event(&id, &turn, 5, complete()),
        event(&id, &dropped, 6, start("RETRACTED")),
        event(
            &id,
            &dropped,
            7,
            SessionEventKind::TurnRetracted {
                prompt: "RETRACTED".into(),
            },
        ),
    ];
    publish(root.path(), &id, &events);
    for word in ["obsolete", "HIDDEN_NOTE", "RETRACTED"] {
        assert!(
            search(root.path(), &query(&id, word, 20, None))
                .unwrap()
                .occurrences
                .is_empty()
        );
    }
    let result = search(root.path(), &query(&id, "fresh answer", 20, None)).unwrap();
    assert_eq!(result.occurrences.len(), 1);
    let old = window_params(&id, &result.occurrences[0]);
    publish(root.path(), &id, &events[..2]);
    assert!(
        window(root.path(), &old)
            .unwrap_err()
            .to_string()
            .contains("restart search")
    );
    assert_eq!(
        search(root.path(), &query(&id, "obsolete", 20, None))
            .unwrap()
            .occurrences
            .len(),
        1
    );
}

#[test]
fn no_agent_process_is_needed_and_foreign_or_stale_tokens_are_refused() {
    for agent in [
        AgentKind::Codex,
        AgentKind::Claude,
        AgentKind::Muse,
        AgentKind::Grok,
        AgentKind::Antigravity,
    ] {
        let root = tempfile::tempdir().unwrap();
        let id = SessionId::parse(format!("{agent:?}-saved")).unwrap();
        let turn = TurnId::new();
        let events = vec![
            event(&id, &turn, 1, start("find me twice find me")),
            event(&id, &turn, 2, complete()),
        ];
        publish(root.path(), &id, &events);
        let result = search(root.path(), &query(&id, "find me", 1, None)).unwrap();
        assert!(result.next_cursor.is_some());
        let p = window_params(&SessionId::new(), &result.occurrences[0]);
        assert!(window(root.path(), &p).is_err());
        let w = window(root.path(), &window_params(&id, &result.occurrences[0])).unwrap();
        assert_eq!(w.target_seq, 1);
        assert_eq!(w.events.len(), 2);
        let mut changed = events.clone();
        changed.push(event(&id, &TurnId::new(), 3, start("later")));
        publish(root.path(), &id, &changed);
        assert!(
            search(root.path(), &query(&id, "find me", 1, result.next_cursor))
                .unwrap_err()
                .to_string()
                .contains("restart search")
        );
        assert!(search(root.path(), &query(&id, "", 20, None)).is_err());
        assert!(search(root.path(), &query(&id, "find", 101, None)).is_err());
    }
}

#[test]
fn jump_reads_selected_blocks_even_when_an_unrelated_old_block_is_unavailable() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let mut events = Vec::new();
    for i in 0..12 {
        let turn = TurnId::new();
        let seq = events.len() as u64 + 1;
        events.push(event(&id, &turn, seq, start(&format!("turn {i}"))));
        let text = if i == 10 {
            "NEEDLE".into()
        } else {
            "x".repeat(800_000)
        };
        events.push(event(&id, &turn, seq + 1, chunk(&text)));
        events.push(event(&id, &turn, seq + 2, complete()));
    }
    publish(root.path(), &id, &events);
    let hits = search(root.path(), &query(&id, "NEEDLE", 20, None)).unwrap();
    assert_eq!(hits.occurrences.len(), 1);
    let path = crate::session_snapshot::snapshot_path(root.path(), &id);
    let before = std::fs::read(&path).unwrap();
    let head: serde_json::Value = serde_json::from_slice(&before).unwrap();
    let directory = path.parent().unwrap().join(format!(
        "{}.segments",
        crate::event_journal::encoded_session_id(&id)
    ));
    std::fs::remove_file(directory.join(format!(
        "{}.json",
        head["segments"][0]["sha256"].as_str().unwrap()
    )))
    .unwrap();
    crate::session_snapshot::read_metrics::reset();
    let result = window(root.path(), &window_params(&id, &hits.occurrences[0])).unwrap();
    assert!(result.events.iter().any(|e| e.seq == 32));
    assert!(result.has_more_before && result.has_more_after);
    assert!(serde_json::to_vec(&result).unwrap().len() < 4 * 1024 * 1024);
    assert_eq!(std::fs::read(path).unwrap(), before);
    let metrics = crate::session_snapshot::read_metrics::take();
    assert!(metrics.blocks.len() == 1, "{:?}", metrics.blocks);
    assert!(search(root.path(), &query(&id, "NEEDLE", 20, None)).is_err());
}

#[test]
fn unicode_lowercase_expansion_maps_back_to_one_original_character() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let turn = TurnId::new();
    publish(
        root.path(),
        &id,
        &[
            event(&id, &turn, 1, start("😀İ")),
            event(&id, &turn, 2, complete()),
        ],
    );
    let hit = &search(root.path(), &query(&id, "i", 20, None))
        .unwrap()
        .occurrences[0];
    assert_eq!(hit.offset, 2);
    assert_eq!(hit.length, 1);
    assert_eq!(hit.ranges[0].offset, 2);
}

#[test]
fn omitted_sequences_are_reported_and_never_join_unknown_missing_text() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let turn = TurnId::new();
    publish(
        root.path(),
        &id,
        &[
            event(&id, &turn, 1, start("ask")),
            event(&id, &turn, 2, chunk("cit")),
            event(&id, &turn, 4, chunk("y")),
            event(&id, &turn, 5, complete()),
        ],
    );
    let result = search(root.path(), &query(&id, "city", 20, None)).unwrap();
    assert!(result.compacted_prefix_omitted);
    assert!(result.occurrences.is_empty());
}

#[test]
fn same_size_and_timestamp_rewrites_invalidate_old_occurrences() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let turn = TurnId::new();
    publish(
        root.path(),
        &id,
        &[
            event(&id, &turn, 1, start("old old")),
            event(&id, &turn, 2, complete()),
        ],
    );
    let result = search(root.path(), &query(&id, "old", 1, None)).unwrap();
    let path = crate::session_snapshot::snapshot_path(root.path(), &id);
    let original = std::fs::metadata(&path).unwrap();
    publish(
        root.path(),
        &id,
        &[
            event(&id, &turn, 1, start("new new")),
            event(&id, &turn, 2, complete()),
        ],
    );
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(original.modified().unwrap()))
        .unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), original.len());
    assert!(
        window(root.path(), &window_params(&id, &result.occurrences[0]))
            .unwrap_err()
            .to_string()
            .contains("restart search")
    );
    assert!(
        search(root.path(), &query(&id, "old", 1, result.next_cursor))
            .unwrap_err()
            .to_string()
            .contains("restart search")
    );
}

#[test]
fn a_match_across_distant_chunks_loads_all_its_text_without_intervening_blocks() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let turn = TurnId::new();
    let mut events = vec![
        event(&id, &turn, 1, start("ask")),
        event(&id, &turn, 2, chunk("nee")),
    ];
    for i in 0..600 {
        events.push(event(
            &id,
            &turn,
            i + 3,
            SessionEventKind::AgentThoughtChunk {
                text: "x".repeat(10_000),
            },
        ));
    }
    events.push(event(&id, &turn, 603, chunk("dle")));
    events.push(event(&id, &turn, 604, complete()));
    publish(root.path(), &id, &events);
    let result = search(root.path(), &query(&id, "needle", 20, None)).unwrap();
    assert_eq!(result.occurrences.len(), 1);
    let path = crate::session_snapshot::snapshot_path(root.path(), &id);
    let head: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(head["segments"].as_array().unwrap().len() >= 3);
    let directory = path.parent().unwrap().join(format!(
        "{}.segments",
        crate::event_journal::encoded_session_id(&id)
    ));
    std::fs::remove_file(directory.join(format!(
        "{}.json",
        head["segments"][1]["sha256"].as_str().unwrap()
    )))
    .unwrap();
    crate::session_snapshot::read_metrics::reset();
    let window = window(root.path(), &window_params(&id, &result.occurrences[0])).unwrap();
    let sequences: Vec<_> = window.events.iter().map(|e| e.seq).collect();
    assert!(sequences.contains(&2) && sequences.contains(&603));
    assert!(window.events.len() < 10);
    assert_eq!(
        crate::session_snapshot::read_metrics::take().blocks.len(),
        2
    );
}

#[test]
fn append_only_streaming_keeps_frozen_hits_and_later_text_replacement_expires_them() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let turn = TurnId::new();
    publish(
        root.path(),
        &id,
        &[
            event(&id, &turn, 1, start("find find")),
            event(&id, &turn, 2, chunk("answer")),
        ],
    );
    let original = search(root.path(), &query(&id, "find", 1, None)).unwrap();
    let directory = root.path().join("events");
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join(format!(
        "{}.jsonl",
        crate::event_journal::encoded_session_id(&id)
    ));
    let header = serde_json::json!({"schemaVersion":1,"sessionId":id,"compactedThrough":2});
    let extra = event(&id, &turn, 3, chunk(" and more"));
    let journal = format!("{header}\n{}\n", serde_json::to_string(&extra).unwrap());
    std::fs::write(&path, &journal).unwrap();
    let next = search(
        root.path(),
        &query(&id, "find", 1, original.next_cursor.clone()),
    )
    .unwrap();
    assert_eq!(next.searched_through_seq, 2);
    assert_eq!(next.revision, original.revision);
    let frozen_window = window(root.path(), &window_params(&id, &original.occurrences[0])).unwrap();
    assert!(frozen_window.events.iter().all(|e| e.seq <= 2));
    let replacement = event(
        &id,
        &turn,
        4,
        SessionEventKind::AgentMessageSnapshot {
            text: "revised".into(),
        },
    );
    std::fs::write(
        &path,
        format!(
            "{journal}{}\n",
            serde_json::to_string(&replacement).unwrap()
        ),
    )
    .unwrap();
    assert!(
        window(root.path(), &window_params(&id, &original.occurrences[0]))
            .unwrap_err()
            .to_string()
            .contains("restart search")
    );
}
