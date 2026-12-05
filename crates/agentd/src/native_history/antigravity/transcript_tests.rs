use super::*;
use rusqlite::Connection;
use synchord_protocol::{
    AgentKind, SessionEventKind, SessionTransport, ToolCallStatus, ToolDetail, TurnStatus,
};

fn identity() -> NativeSessionIdentity {
    NativeSessionIdentity {
        agent: AgentKind::Antigravity,
        transport: SessionTransport::Native,
        native_session_id: "synthetic-alpha".into(),
    }
}

fn fixture() -> (tempfile::TempDir, PathBuf, Connection) {
    let root = tempfile::tempdir().unwrap();
    let summary = root.path().join("conversation_summaries.db");
    let catalog = Connection::open(&summary).unwrap();
    catalog
        .execute_batch(include_str!(
            "../../../tests/fixtures/antigravity-native-history.sql"
        ))
        .unwrap();
    catalog.execute("UPDATE conversation_summaries SET step_count=6 WHERE conversation_id='synthetic-alpha'", []).unwrap();
    let directory = root.path().join("conversations");
    std::fs::create_dir(&directory).unwrap();
    let writer = Connection::open(directory.join("synthetic-alpha.db")).unwrap();
    writer
        .execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    writer
        .execute_batch(include_str!(
            "../../../tests/fixtures/antigravity-native-transcript.sql"
        ))
        .unwrap();
    (root, summary, writer)
}

#[test]
fn decodes_prompts_display_thinking_tools_replies_and_terminals_from_wal() {
    let (_root, summary, writer) = fixture();
    let path = conversation_path(&summary, "synthetic-alpha").unwrap();
    let before = std::fs::read(&path).unwrap();
    let wal = std::fs::read(path.with_extension("db-wal")).unwrap();
    let read = read_blocking(&summary, &identity()).unwrap();
    assert!(read.history_complete, "{:?}", read.notes);
    assert!(!read.session.busy);
    assert_eq!(read.events.len(), 9);
    assert!(
        matches!(&read.events[0].event, SessionEventKind::TurnStarted { prompt, .. } if prompt == "Inspect notes.txt 🧪")
    );
    assert!(
        matches!(&read.events[1].event, SessionEventKind::AgentThoughtChunk { text } if text == "Check the file.")
    );
    assert!(matches!(
        &read.events[2].event,
        SessionEventKind::ToolCall {
            status: ToolCallStatus::InProgress,
            ..
        }
    ));
    assert!(
        matches!(&read.events[3].event, SessionEventKind::ToolCall { status: ToolCallStatus::Completed,
        detail: Some(ToolDetail::Command { command, output: Some(output), exit_code: None, .. }), .. }
        if command == "cat notes.txt" && output.text == "synthetic output\n")
    );
    assert!(
        matches!(&read.events[4].event, SessionEventKind::AgentMessageChunk { text } if text == "Checked notes.txt.")
    );
    assert!(matches!(
        &read.events[5].event,
        SessionEventKind::TurnCompleted {
            status: TurnStatus::Completed,
            ..
        }
    ));
    assert!(matches!(
        &read.events[8].event,
        SessionEventKind::TurnCompleted {
            status: TurnStatus::Cancelled,
            ..
        }
    ));
    let encoded = serde_json::to_string(&read).unwrap();
    for absent in [
        "PRIVATE_CONFIG",
        "SIGNATURE_NOT_TEXT",
        "RAW_THINKING",
        "OPAQUE_TOOL_PAYLOAD",
        "Unedited response.",
        "file:///never-read-output",
    ] {
        assert!(!encoded.contains(absent), "{absent}");
    }
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(std::fs::read(path.with_extension("db-wal")).unwrap(), wal);
    writer.execute_batch("BEGIN; DELETE FROM steps;").unwrap();
    assert_eq!(
        read_blocking(&summary, &identity()).unwrap().events,
        read.events
    );
    writer.execute_batch("ROLLBACK;").unwrap();
}

#[test]
fn unknown_steps_and_missing_terminals_are_partial_not_invented_success() {
    let (_root, summary, writer) = fixture();
    // Unknown type 999, status DONE, no guessed nested strings.
    writer
        .execute("INSERT INTO steps VALUES (6,999,3,0,X'08e7072003')", [])
        .unwrap();
    let read = read_blocking(&summary, &identity()).unwrap();
    assert!(!read.history_complete);
    assert!(
        read.notes
            .iter()
            .any(|note| note.contains("unsupported type 999"))
    );
    assert!(!matches!(
        read.events.last().unwrap().event,
        SessionEventKind::TurnCompleted { .. }
    ));
    writer
        .execute("DELETE FROM steps WHERE idx>=5", [])
        .unwrap();
    let read = read_blocking(&summary, &identity()).unwrap();
    assert!(!read.history_complete);
    assert!(matches!(
        read.events.last().unwrap().event,
        SessionEventKind::TurnStarted { .. }
    ));
    assert!(
        read.notes
            .iter()
            .any(|note| note.contains("no verified terminal"))
    );
}

#[test]
fn active_steps_prevent_ownership_even_when_summary_reports_idle() {
    let (_root, summary, writer) = fixture();
    let mut blob: Vec<u8> = writer
        .query_row("SELECT step_payload FROM steps WHERE idx=2", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(&blob[..5], &[8, 132, 1, 32, 3]);
    blob[4] = 2;
    writer
        .execute(
            "UPDATE steps SET status=2,step_payload=?1 WHERE idx=2",
            [blob],
        )
        .unwrap();
    let read = read_blocking(&summary, &identity()).unwrap();
    assert!(read.session.busy);
    assert!(!read.history_complete);
    // A corrupt earlier row cannot conceal the pending native tool.
    writer
        .execute("UPDATE steps SET step_payload=X'ff' WHERE idx=0", [])
        .unwrap();
    let read = read_blocking(&summary, &identity()).unwrap();
    assert!(read.session.busy);
    assert!(!read.history_complete);
    assert!(read.events.is_empty());
}

#[test]
fn corrupt_foreign_gapped_and_unsupported_stores_remain_continuable_without_a_transcript() {
    for sql in [
        "UPDATE trajectory_meta SET cascade_id='different'",
        "INSERT INTO trajectory_meta VALUES('other','synthetic-alpha')",
        "UPDATE steps SET step_payload=X'0a02ff' WHERE idx=1",
        "UPDATE steps SET status=7 WHERE idx=1",
        "UPDATE steps SET step_format=1 WHERE idx=1",
        "DELETE FROM steps WHERE idx=1",
        "UPDATE steps SET step_payload=zeroblob(1048577) WHERE idx=1",
    ] {
        let (_root, summary, writer) = fixture();
        writer.execute_batch(sql).unwrap();
        let read = read_blocking(&summary, &identity()).unwrap();
        assert!(!read.history_complete, "{sql}");
        assert!(read.events.is_empty(), "{sql}");
        assert_eq!(read.session.identity, identity());
        assert!(
            read.notes
                .iter()
                .any(|note| note.contains("Continue can still")),
            "{sql}"
        );
    }
}

#[test]
fn step_limits_and_missing_databases_do_not_claim_an_empty_complete_history() {
    let (_root, summary, writer) = fixture();
    writer.execute_batch("WITH RECURSIVE n(i) AS (SELECT 6 UNION ALL SELECT i+1 FROM n WHERE i<4096) INSERT INTO steps SELECT i,101,3,0,X'08652003' FROM n;").unwrap();
    let read = read_blocking(&summary, &identity()).unwrap();
    assert!(!read.history_complete);
    assert!(read.session.copy_to_continue_unavailable_reason.is_none());
    assert!(
        read.notes
            .iter()
            .any(|note| note.contains("newest bounded"))
    );
    drop(writer);
    std::fs::remove_file(conversation_path(&summary, "synthetic-alpha").unwrap()).unwrap();
    let read = read_blocking(&summary, &identity()).unwrap();
    assert!(!read.history_complete);
    assert!(read.events.is_empty());
    assert!(
        read.session
            .copy_to_continue_unavailable_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("unavailable"))
    );
}

#[test]
fn a_complete_looking_suffix_or_empty_table_cannot_hide_missing_steps() {
    let (_root, summary, writer) = fixture();
    writer
        .execute("DELETE FROM steps WHERE idx>=4", [])
        .unwrap();
    let read = read_blocking(&summary, &identity()).unwrap();
    assert!(!read.history_complete);
    assert!(
        read.notes
            .iter()
            .any(|note| note.contains("step count differs"))
    );
    writer.execute("DELETE FROM steps", []).unwrap();
    let read = read_blocking(&summary, &identity()).unwrap();
    assert!(!read.history_complete);
    assert!(read.events.is_empty());
}

#[test]
fn a_long_verified_transcript_retains_latest_turns_with_original_step_coordinates() {
    let (_root, summary, writer) = fixture();
    writer.execute_batch("CREATE TEMP TABLE seed AS SELECT * FROM steps; DELETE FROM steps;
        WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i<5999)
        INSERT INTO steps SELECT n.i,s.step_type,s.status,s.step_format,s.step_payload FROM n JOIN seed s ON s.idx=n.i%6;").unwrap();
    Connection::open(&summary).unwrap().execute("UPDATE conversation_summaries SET step_count=6000 WHERE conversation_id='synthetic-alpha'", []).unwrap();
    let read = read_blocking(&summary, &identity()).unwrap();
    assert!(!read.history_complete && read.truncated, "{:?}", read.notes);
    assert!(read.events.iter().any(|e| {
        e.turn_id
            .as_ref()
            .is_some_and(|id| id.as_str() == "antigravity-history-turn-5998")
    }));
    assert!(!read.events.iter().any(|e| {
        e.turn_id
            .as_ref()
            .is_some_and(|id| id.as_str() == "antigravity-history-turn-0")
    }));
    assert!(read.events.iter().any(|e| matches!(&e.event, SessionEventKind::AgentMessageChunk { text } if text.contains("Stopped"))));
    assert!(read.events.len() <= super::super::super::tail::MAX_ITEMS);
    assert!(serde_json::to_vec(&read.events).unwrap().len() < super::super::super::tail::MAX_BYTES);
    assert!(read.notes.iter().any(|n| n.contains("newest bounded")));
}

#[test]
fn conversation_paths_cannot_escape_the_store() {
    let (_root, summary, _writer) = fixture();
    for id in [
        "../antigravity-oauth-token",
        "..",
        "/tmp/x",
        "C:\\x",
        "file:///x",
        "x/y",
        "x\\y",
        "x.db",
    ] {
        assert!(conversation_path(&summary, id).is_err(), "{id}");
    }
}

#[cfg(unix)]
#[test]
fn transcript_and_directory_symlinks_are_refused() {
    use std::os::unix::fs::symlink;
    let (_root, summary, writer) = fixture();
    let path = conversation_path(&summary, "synthetic-alpha").unwrap();
    drop(writer);
    let moved = path.with_extension("kept");
    std::fs::rename(&path, &moved).unwrap();
    symlink(&moved, &path).unwrap();
    assert!(
        !read_blocking(&summary, &identity())
            .unwrap()
            .history_complete
    );
    std::fs::remove_file(&path).unwrap();
    std::fs::rename(&moved, &path).unwrap();
    let dir = path.parent().unwrap();
    let moved = dir.with_extension("kept");
    std::fs::rename(dir, &moved).unwrap();
    symlink(&moved, dir).unwrap();
    assert!(
        !read_blocking(&summary, &identity())
            .unwrap()
            .history_complete
    );
}

#[test]
fn invalid_and_cleared_steps_are_terminal_and_not_busy() {
    fn varint(mut v: u64) -> Vec<u8> {
        let mut out = Vec::new();
        while v > 127 {
            out.push((v as u8 & 127) | 128);
            v >>= 7;
        }
        out.push(v as u8);
        out
    }
    fn num(field: u64, value: u64) -> Vec<u8> {
        [varint(field << 3), varint(value)].concat()
    }
    fn bytes(field: u64, value: &[u8]) -> Vec<u8> {
        [
            varint((field << 3) | 2),
            varint(value.len() as u64),
            value.to_vec(),
        ]
        .concat()
    }

    let (_root, summary, writer) = fixture();
    let call = [
        bytes(1, b"call-invalid"),
        bytes(2, b"edit_file"),
        bytes(3, br#"{"Path":"/ws/x.rs"}"#),
    ]
    .concat();
    let user = [num(1, 14), num(4, 3), bytes(19, &bytes(2, b"Try edit"))].concat();
    let planner = [num(1, 15), num(4, 3), bytes(20, &bytes(7, &call))].concat();
    let invalid = [
        num(1, 132),
        num(4, 4),
        bytes(5, &bytes(4, &call)),
        bytes(31, &bytes(2, b"invalid arguments")),
        bytes(140, &[]),
    ]
    .concat();
    let cleared = [num(1, 15), num(4, 5)].concat();
    for (idx, kind, status, payload) in [
        (6_i64, 14_i64, 3_i64, user),
        (7, 15, 3, planner),
        (8, 132, 4, invalid),
        (9, 15, 5, cleared),
    ] {
        writer
            .execute(
                "INSERT INTO steps VALUES (?1, ?2, ?3, 0, ?4)",
                (idx, kind, status, payload),
            )
            .unwrap();
    }
    Connection::open(&summary)
        .unwrap()
        .execute(
            "UPDATE conversation_summaries SET step_count=10 WHERE conversation_id='synthetic-alpha'",
            [],
        )
        .unwrap();

    let read = read_blocking(&summary, &identity()).unwrap();
    assert!(read.history_complete, "{:?}", read.notes);
    assert!(!read.session.busy);
    assert!(read.events.iter().any(|e| matches!(
        &e.event,
        SessionEventKind::ToolCall {
            status: ToolCallStatus::Failed,
            detail: Some(ToolDetail::Text {
                output: Some(out),
                ..
            }),
            ..
        } if out.text == "invalid arguments"
    )));
    assert!(read.events.iter().any(|e| matches!(
        &e.event,
        SessionEventKind::TurnCompleted {
            status: TurnStatus::Cancelled,
            ..
        }
    )));
}
