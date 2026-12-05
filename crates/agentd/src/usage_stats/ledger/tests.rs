use super::*;
use crate::usage_stats::{
    ClaudeFile, LineFiles, across, claude, claude_line, grok, muse, today_response,
};
use rusqlite::Connection;
use serde_json::json;
use std::fs;
use std::io::Write;
use synchord_protocol::ReadUsageStatsResponse;

fn line(id: &str, session: &str, at: &str, model: &str, input: u64) -> String {
    json!({"type":"assistant","sessionId":session,"timestamp":at,"requestId":id,
        "message":{"id":id,"model":model,"usage":{"input_tokens":input,"output_tokens":2,"cache_read_input_tokens":1}}}).to_string() + "\n"
}

fn grok_record(path: &Path, turns: &[(&str, u64)], sum: Option<u64>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let at = "2026-10-24T18:54:00Z";
    let turn =
        |at: &str, input: u64| json!({"endedAt":at,"inputTokens":input,"primaryModelId":"grok"});
    let data = json!({"sessionId":"same","updatedAt":at,"session":sum.map(|n|turn(at,n)),
        "turns":turns.iter().map(|(at,n)|turn(at,*n)).collect::<Vec<_>>()});
    fs::write(path, data.to_string()).unwrap();
}

#[test]
fn every_live_view_matches_the_record_reader_and_deleted_calls_follow_the_offset() {
    let state = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let roots = vec![files.path().to_owned(), other.path().to_owned()];
    let a = line("a", "one", "2026-10-25T23:31:05.003Z", "big", 100);
    let b = line("b", "one", "2026-10-26T00:01:00Z", "small", 5);
    let c = line("c", "two", "2026-10-26T00:11:00Z", "big", 20);
    fs::write(files.path().join("a.jsonl"), a.clone() + &b).unwrap();
    fs::write(other.path().join("b.jsonl"), a + &c).unwrap();
    let ledger = Ledger::new(state.path());
    for minutes in [0, 345, -480] {
        let zone = offset(minutes);
        let direct = across(&roots, zone, claude)
            .unwrap()
            .stats(AgentKind::Claude, false, true);
        let (live, info) = ledger.read(AgentKind::Claude, &roots, zone, claude, None);
        assert!(info.is_none());
        assert_eq!(
            serde_json::to_value(live.unwrap().stats(AgentKind::Claude, false, true)).unwrap(),
            serde_json::to_value(direct).unwrap()
        );
    }
    fs::remove_file(files.path().join("a.jsonl")).unwrap();
    let read = |roots: &[PathBuf], minutes, today| {
        ledger.read(AgentKind::Claude, roots, offset(minutes), claude, today)
    };
    let (tally, info) = read(&roots, 0, None);
    let stats = tally.unwrap().stats(AgentKind::Claude, false, true);
    assert_eq!(stats.totals.tokens, 134);
    assert_eq!(info.unwrap().deleted_conversations, 1);
    assert_eq!(
        stats
            .hours
            .iter()
            .map(|h| (h.hour, h.tokens))
            .collect::<Vec<_>>(),
        [(23, 103), (0, 31)]
    );
    // The shared call is live in the other home. Only the second day has retained usage.
    let (tally, info) = read(&roots, 0, Some("2026-10-25"));
    assert!(info.is_none());
    assert_eq!(tally.unwrap().days["2026-10-25"], 103);
    let (tally, info) = read(&roots, 345, Some("2026-10-26"));
    assert_eq!(info.unwrap().deleted_conversations, 1);
    let today = today_response(
        ReadUsageStatsResponse {
            agents: vec![tally.unwrap().stats(AgentKind::Claude, false, true)],
        },
        "2026-10-26".to_owned(),
        &BTreeMap::new(),
    );
    assert_eq!(today.agents[0].counts.tokens, 134);
    assert_eq!(today.agents[0].counts.cached, Some(3));
    assert_eq!(read(&roots[1..], 0, None).0.unwrap().totals.tokens(), 126);
    // A different conversation can reuse a retired path.
    fs::write(
        files.path().join("a.jsonl"),
        line("fresh", "three", "2026-10-25T19:00:00Z", "third", 10),
    )
    .unwrap();
    assert_eq!(read(&roots, 0, None).0.unwrap().totals.tokens(), 147);
}

#[test]
fn missing_grok_original_and_a_shorter_live_copy_keep_unique_turns_or_session_growth() {
    for cumulative in [false, true] {
        let state = tempfile::tempdir().unwrap();
        let files = tempfile::tempdir().unwrap();
        let roots = [files.path().to_owned()];
        let a = files.path().join("a/usage.json");
        let b = files.path().join("b/usage.json");
        let turns = [("2026-10-24T12:00:00Z", 110), ("2026-10-24T13:00:00Z", 20)];
        if cumulative {
            grok_record(&a, &[], Some(130));
            grok_record(&b, &[], Some(110));
            // A session-wide sum can acquire a different primary model label.
            let mut stale: serde_json::Value =
                serde_json::from_slice(&fs::read(&b).unwrap()).unwrap();
            stale["session"]["primaryModelId"] = json!("older-label");
            fs::write(&b, stale.to_string()).unwrap();
        } else {
            grok_record(&a, &turns, None);
            grok_record(&b, &turns[..1], None);
        }
        let ledger = Ledger::new(state.path());
        let read = || ledger.read(AgentKind::Grok, &roots, offset(0), grok, None);
        assert_eq!(read().0.unwrap().totals.tokens(), 130);
        fs::remove_file(&a).unwrap();
        let (tally, info) = read();
        assert_eq!(tally.unwrap().totals.tokens(), 130);
        assert_eq!(info.unwrap().deleted_conversations, 1);
        fs::remove_file(&b).unwrap();
        let (tally, info) = read();
        assert_eq!(tally.unwrap().totals.tokens(), 130);
        assert_eq!(info.unwrap().deleted_conversations, 1);
    }
}

#[test]
fn an_append_writes_only_the_header_and_changed_blocks_and_an_unchanged_scan_writes_nothing() {
    let state = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let roots = [files.path().to_owned()];
    let path = files.path().join("stream.jsonl");
    let mut writer = fs::File::create(&path).unwrap();
    let at = "2026-10-23T01:00:00Z";
    for i in 0..512 {
        write!(writer, "{}", line(&format!("r{i}"), "one", at, "model", 10)).unwrap();
    }
    let ledger = Ledger::new(state.path());
    let read = || {
        ledger
            .read(AgentKind::Claude, &roots, offset(0), claude, None)
            .0
            .unwrap()
            .totals
            .tokens()
    };
    assert_eq!(read(), 512 * 13);
    let path_db = state.path().join("usage-ledger.sqlite3");
    assert!(fs::metadata(&path_db).unwrap().len() < fs::metadata(&path).unwrap().len());
    let db = Connection::open(&path_db).unwrap();
    db.execute_batch("CREATE TABLE writes(seq INTEGER);
        CREATE TRIGGER inserted AFTER INSERT ON blocks BEGIN INSERT INTO writes VALUES(NEW.seq); END;
        CREATE TRIGGER updated AFTER UPDATE ON blocks BEGIN INSERT INTO writes VALUES(NEW.seq); END;").unwrap();
    let written = || {
        db.prepare("SELECT seq FROM writes ORDER BY seq")
            .unwrap()
            .query_map([], |r| r.get::<_, i64>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    assert_eq!(read(), 512 * 13);
    assert!(written().is_empty());
    write!(writer, "{}", line("added", "one", at, "model", 14)).unwrap();
    assert_eq!(read(), 512 * 13 + 17);
    assert_eq!(written(), [0, 3]);
}

#[test]
fn damaged_retained_block_is_discarded_and_a_future_schema_is_preserved() {
    let state = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let roots = [files.path().to_owned()];
    let db = state.path().join("usage-ledger.sqlite3");
    let path = files.path().join("stream.jsonl");
    fs::write(
        &path,
        line("one", "one", "2026-10-23T00:00:00Z", "model", 5),
    )
    .unwrap();
    let read =
        || Ledger::new(state.path()).read(AgentKind::Claude, &roots, offset(0), claude, None);
    assert_eq!(read().0.unwrap().totals.tokens(), 8);
    fs::remove_file(&path).unwrap();
    Connection::open(&db)
        .unwrap()
        .execute(
            "UPDATE blocks SET data=zeroblob(length(data)) WHERE seq=1",
            [],
        )
        .unwrap();
    let (_, info) = read();
    assert_eq!(info.unwrap().warning.as_deref(), Some(CORRUPT));
    let (_, info) = read();
    assert_eq!(info.unwrap().warning.as_deref(), Some(CORRUPT));
    Connection::open(&db)
        .unwrap()
        .execute_batch("PRAGMA user_version=99")
        .unwrap();
    let bytes = fs::read(&db).unwrap();
    let (result, info) = read();
    assert_eq!(result.unwrap_err(), UsageGap::Unreadable);
    assert_eq!(info.unwrap().warning.as_deref(), Some(UNAVAILABLE));
    assert_eq!(fs::read(db).unwrap(), bytes);
}

#[test]
fn upgrade_recovers_an_already_deleted_record_from_the_old_cache_once() {
    let state = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let projects = home.path().join("projects");
    fs::create_dir_all(&projects).unwrap();
    let file = projects.join("old.jsonl");
    fs::write(
        &file,
        line("r1", "old", "2026-10-24T23:50:00Z", "old-model", 10),
    )
    .unwrap();
    let cache = state.path().join("usage-cache");
    fs::create_dir(&cache).unwrap();
    let mut old = LineFiles::<ClaudeFile>::new("claude");
    old.disk.directory = Some(cache);
    let saved = old.read(&file, &["\"usage\""], claude_line);
    old.save(&file, &saved, true);
    fs::remove_file(file).unwrap();
    let roots = [projects];
    let ledger = Ledger::new(state.path());
    let read = || ledger.read(AgentKind::Claude, &roots, offset(60), claude, None);
    let (tally, info) = read();
    assert_eq!(tally.unwrap().days["2026-10-25"], 13);
    assert_eq!(info.unwrap().deleted_conversations, 1);
    ledger.store.reset(&[AgentKind::Claude], &mut []).unwrap();
    assert_eq!(read().0.unwrap().totals.tokens(), 0);
}

#[test]
fn muse_child_and_parent_count_as_one_deleted_conversation_and_reappearing_streams_count_once() {
    let state = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let roots = [files.path().to_owned()];
    let parent = files.path().join("2026/03/04/p/session.jsonl");
    let child = parent.parent().unwrap().join("subagent/c/session.jsonl");
    fs::create_dir_all(child.parent().unwrap()).unwrap();
    let completed = |id: Option<&str>| {
        json!({"id":id,"recorded_at":1_773_360_000_000_500_i64,"payload":{"event":{"kind":"model_completed","model":"muse",
        "usage":{"input_tokens":20,"output_tokens":5,"reasoning_tokens":3}}}}).to_string()+"\n"
    };
    fs::write(&child, completed(Some("child-id"))).unwrap();
    let original = completed(None);
    fs::write(&parent, &original).unwrap();
    let ledger = Ledger::new(state.path());
    let read = || ledger.read(AgentKind::Muse, &roots, offset(0), muse, None);
    let first = read().0.unwrap().stats(AgentKind::Muse, true, false);
    assert_eq!(first.totals.tokens, 56);
    fs::remove_file(&parent).unwrap();
    fs::remove_file(&child).unwrap();
    let (tally, info) = read();
    assert_eq!(tally.unwrap().totals.tokens(), 56);
    assert_eq!(info.unwrap().deleted_conversations, 1);
    fs::write(&parent, original + &completed(Some("new-id"))).unwrap();
    let (tally, info) = read();
    assert_eq!(tally.unwrap().totals.tokens(), 84);
    assert_eq!(info.unwrap().deleted_conversations, 1);
}
