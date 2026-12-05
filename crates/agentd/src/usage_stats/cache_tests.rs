use super::*;
use std::{
    cell::{Cell, RefCell},
    io::Write,
    time::{Instant, SystemTime},
};

thread_local! { static UNCACHED: Cell<bool> = const { Cell::new(false) }; }
thread_local! { static PREFIXES: RefCell<Option<HashMap<PathBuf,(u64,SystemTime)>>> = const { RefCell::new(None) }; }
pub(super) fn uncached() -> bool {
    UNCACHED.get()
}

pub(super) fn prefix(path: &Path) -> Option<(u64, SystemTime)> {
    PREFIXES.with_borrow(|files| files.as_ref()?.get(path).copied())
}
pub(super) fn included(path: &Path) -> bool {
    PREFIXES.with_borrow(|files| files.as_ref().is_none_or(|files| files.contains_key(path)))
}

#[test]
fn codex_records_use_userprofile_when_the_native_service_has_no_home() {
    let profile = PathBuf::from(crate::test_paths::absolute("native-profile"));
    assert_eq!(
        codex_sessions_from(|key| (key == "USERPROFILE").then(|| profile.clone().into_os_string())),
        Some(profile.join(".codex/sessions"))
    );
}

#[test]
fn persisted_lines_resume_and_discard_corrupt_or_old_caches() {
    let root = tempfile::tempdir().unwrap();
    let records = root.path().join("record.jsonl");
    let state = root.path().join("cache");
    fs::create_dir(&state).unwrap();
    let make = || {
        let mut files = LineFiles::<ClaudeFile>::new("claude");
        files.disk.directory = Some(state.clone());
        files
    };
    let line = |n| {
        json!({"type":"assistant","timestamp":"2026-10-26T01:00:00Z","sessionId":"session","requestId":format!("r{n}"),"message":{"id":format!("m{n}"),"model":"model","usage":{"input_tokens":n,"cache_read_input_tokens":1000,"cache_creation_input_tokens":100,"output_tokens":10}}}).to_string()+"\n"
    };
    fs::write(&records, line(1) + "{\"type\":\"assistant\",\"message\":").unwrap();
    let files = make();
    let file = files.read(&records, &["\"usage\""], claude_line);
    let mut tally = Tally::default();
    let changed = tally.count_cached(
        &file.kept.calls.calls,
        &file.kept.calls,
        &mut Seen::default(),
        offset(0),
        false,
    );
    files.save(&records, &file, changed);
    let expected = serde_json::to_value(tally.stats(AgentKind::Claude, false, true)).unwrap();
    let restored = make();
    let file = restored.read(&records, &["\"usage\""], |_, _| {
        panic!("unchanged source was reread")
    });
    let mut tally = Tally::default();
    assert!(!tally.count_cached(
        &file.kept.calls.calls,
        &file.kept.calls,
        &mut Seen::default(),
        offset(0),
        false
    ));
    assert_eq!(
        serde_json::to_value(tally.stats(AgentKind::Claude, false, true)).unwrap(),
        expected
    );
    // Finish the previous partial line (not a usage entry) and add a call.
    let mut writer = fs::OpenOptions::new().append(true).open(&records).unwrap();
    writer
        .write_all(("null}\n".to_owned() + &line(2)).as_bytes())
        .unwrap();
    let mut parsed = 0;
    let file = restored.read(&records, &["\"usage\""], |file, line| {
        parsed += 1;
        claude_line(file, line)
    });
    assert_eq!(parsed, 1);
    assert_eq!(file.kept.calls.calls.len(), 2);
    let mut tally = Tally::default();
    let changed = tally.count_cached(
        &file.kept.calls.calls,
        &file.kept.calls,
        &mut Seen::default(),
        offset(0),
        false,
    );
    assert_eq!(tally.totals.tokens(), 2223);
    restored.save(&records, &file, changed);
    let cache = fs::read_dir(&state)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let bytes = fs::read(&cache).unwrap();
    for bad in [
        b"broken".to_vec(),
        {
            let mut entry: Value = serde_json::from_slice(&bytes).unwrap();
            entry["version"] = json!(99);
            serde_json::to_vec(&entry).unwrap()
        },
        {
            let mut entry: Value = serde_json::from_slice(&bytes).unwrap();
            entry["body"] = json!("{}");
            serde_json::to_vec(&entry).unwrap()
        },
    ] {
        fs::write(&cache, bad).unwrap();
        let rebuilt = make();
        let mut parsed = 0;
        let file = rebuilt.read(&records, &["\"usage\""], |file, line| {
            parsed += 1;
            claude_line(file, line)
        });
        assert_eq!((parsed, file.kept.calls.calls.len()), (2, 2));
    }
}

#[test]
fn summaries_preserve_cross_home_dedup_offsets_and_today_gaps() {
    let mut names = Calls::default();
    names.push(
        Some(1),
        seconds("2026-10-25T20:00:00Z"),
        "model",
        Some("session"),
        Parts {
            input: 100,
            output: 10,
            ..Parts::default()
        },
    );
    names.push(
        Some(2),
        seconds("2026-10-26T20:00:00Z"),
        "model",
        Some("session"),
        Parts {
            input: 200,
            output: 20,
            ..Parts::default()
        },
    );
    for minutes in [0, 540, -300, 540] {
        let mut seen = Seen::default();
        let mut cached = Tally::default();
        cached.count_cached(&names.calls, &names, &mut seen, offset(minutes), false);
        // A copy under another home adds neither tokens nor sessions.
        cached.count_cached(&names.calls, &names, &mut seen, offset(minutes), false);
        let mut plain = Tally::default();
        plain.count(&names.calls, &names, &mut Seen::default(), offset(minutes));
        let stats = cached.stats(AgentKind::Codex, true, false);
        assert_eq!(
            serde_json::to_value(&stats).unwrap(),
            serde_json::to_value(plain.stats(AgentKind::Codex, true, false)).unwrap()
        );
        let answer = today_response(
            ReadUsageStatsResponse {
                agents: vec![
                    stats,
                    unavailable(AgentKind::Muse, UsageSource::Records, UsageGap::NoRecords),
                ],
            },
            "2026-10-26".into(),
            &BTreeMap::new(),
        );
        assert_eq!(
            answer.agents[0].counts.tokens,
            if minutes == 540 { 110 } else { 220 }
        );
        assert_eq!(answer.agents[1].unavailable, Some(UsageGap::NoRecords));
    }
}

/// Explicit, read-only diagnostic. Runs alone with --ignored --exact; no
/// account probe, executable or credential file is touched.
#[test]
#[ignore = "reads the person's real usage records only with explicit opt-in"]
fn measure_real_records() {
    let out = PathBuf::from(
        std::env::var_os("SYNCHORD_USAGE_MEASURE_DIR").expect("set an owned evidence directory"),
    );
    fs::create_dir_all(&out).unwrap();
    initialize(&out);
    let others = std::env::var_os("SYNCHORD_USAGE_OTHER_HOME")
        .map(PathBuf::from)
        .into_iter()
        .collect::<Vec<_>>();
    type MeasuredReader = (AgentKind, Option<PathBuf>, &'static str, Reader, bool, bool);
    let readers: [MeasuredReader; 5] = [
        (
            AgentKind::Codex,
            codex_sessions(),
            ".codex/sessions",
            codex_local,
            true,
            false,
        ),
        (
            AgentKind::Claude,
            claude_projects(),
            ".claude/projects",
            claude,
            false,
            true,
        ),
        (
            AgentKind::Grok,
            crate::grok_update::grok_home().map(|home| home.join("sessions")),
            ".grok/sessions",
            grok,
            true,
            false,
        ),
        (
            AgentKind::Muse,
            muse_sessions(),
            ".local/share/muse/sessions",
            muse,
            true,
            false,
        ),
        (
            AgentKind::Antigravity,
            antigravity::gemini_home(),
            ".gemini",
            antigravity::antigravity,
            true,
            true,
        ),
    ];
    let mut measured = Vec::new();
    for (agent, own, relative, reader, reasoning, writes) in readers {
        let paths = roots(own, &others, relative);
        // Active JSONL writers may append while the four reads run. Keep
        // exactly the existing files and complete lines within their initial
        // lengths, on the real paths (including the Windows drive). This
        // preserves real I/O timing without copying or modifying transcripts.
        if matches!(
            agent,
            AgentKind::Codex | AgentKind::Claude | AgentKind::Muse
        ) {
            let mut prefixes = HashMap::new();
            for path in paths.iter().flat_map(|root| {
                record_files(
                    root,
                    if agent == AgentKind::Muse {
                        "session.jsonl"
                    } else {
                        ""
                    },
                )
                .0
            }) {
                let metadata = fs::metadata(&path).unwrap();
                prefixes.insert(path, (metadata.len(), metadata.modified().unwrap()));
            }
            fs::write(
                out.join(format!("{agent:?}-prefixes.json")),
                serde_json::to_vec_pretty(&prefixes).unwrap(),
            )
            .unwrap();
            PREFIXES.with_borrow_mut(|files| *files = Some(prefixes));
        }
        let mut results = Vec::new();
        let mut times = Vec::new();
        for (step, cold) in [true, false, false, false].into_iter().enumerate() {
            if step == 3 {
                CODEX_FILES.clear_memory();
                CLAUDE_FILES.clear_memory();
                GROK_FILES.clear_memory();
                MUSE_FILES.clear_memory();
                antigravity::clear_memory();
            }
            UNCACHED.set(cold);
            let started = Instant::now();
            let stats = match across(&paths, offset(540), reader) {
                Ok(tally) => tally.stats(agent, reasoning, writes),
                Err(gap) => unavailable(agent, UsageSource::Records, gap),
            };
            times.push(started.elapsed().as_secs_f64());
            results.push(serde_json::to_value(stats).unwrap());
        }
        UNCACHED.set(false);
        PREFIXES.with_borrow_mut(|files| *files = None);
        fs::write(
            out.join(format!("{agent:?}.json")),
            serde_json::to_vec_pretty(&results).unwrap(),
        )
        .unwrap();
        assert_eq!(results[0], results[1], "{agent:?}: uncached/cold");
        assert_eq!(results[1], results[2], "{agent:?}: cold/warm");
        assert_eq!(results[2], results[3], "{agent:?}: warm/restarted");
        let row = json!({"agent":agent,"uncachedSeconds":times[0],"firstSeconds":times[1],"secondSeconds":times[2],"restartSeconds":times[3],"equal":true,"stats":results[2]});
        println!(
            "{agent:?}: uncached={}s first={}s second={}s restart={}s; all fields equal",
            times[0], times[1], times[2], times[3]
        );
        measured.push(row);
    }
    fs::write(
        out.join("measurement.json"),
        serde_json::to_vec_pretty(&measured).unwrap(),
    )
    .unwrap();
}
