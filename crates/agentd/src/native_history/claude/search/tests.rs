use super::*;
use serde_json::json;

fn id(n: usize) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

fn plant(root: &Path, n: usize, entries: &[Value]) -> PathBuf {
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let path = project.join(format!("{}.jsonl", id(n)));
    let text = entries.iter().map(|e| format!("{e}\n")).collect::<String>();
    std::fs::write(&path, text).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1234))
        .unwrap();
    path
}

fn entries(title: &str, body: &str) -> Vec<Value> {
    let cwd = if cfg!(windows) {
        r"C:\metadata-workspace"
    } else {
        "/metadata-workspace"
    };
    vec![
        json!({"type":"custom-title","customTitle":title}),
        json!({"type":"user","entrypoint":"cli","uuid":"metadata-id","cwd":cwd,"message":{"content":body}}),
    ]
}

fn budget(page: usize) -> Budget {
    Budget {
        deadline: Instant::now() + Duration::from_secs(30),
        page,
        ..Budget::standard()
    }
}

fn search(root: &Path, query: &str) -> ListNativeSessionsResponse {
    run(root, Cursor::parse(None, query).unwrap(), budget(50)).unwrap()
}

#[test]
fn cursor_is_bound_to_normalized_query_and_rejects_other_cursor_kinds() {
    let cursor = Cursor {
        offset: 50,
        query: "中文 build".into(),
        source: None,
        store: String::new(),
    }
    .encode()
    .unwrap();
    assert_eq!(
        Cursor::parse(Some(&cursor), " 中文 BUILD ").unwrap().offset,
        50
    );
    for query in ["another", "", "build\n", "build\0"] {
        assert!(Cursor::parse(Some(&cursor), query).is_err());
    }
    for cursor in ["offset:50", "grok:v1:fake", "claude:v1:not-base64"] {
        assert!(Cursor::parse(Some(cursor), "build").is_err());
    }
    assert!(Cursor::parse(None, &"x".repeat(1025)).is_err());
    let too_far = Cursor {
        offset: MAX_SESSIONS + 1,
        query: "build".into(),
        source: None,
        store: String::new(),
    }
    .encode()
    .unwrap();
    assert!(Cursor::parse(Some(&too_far), "build").is_err());
}

#[test]
fn titles_and_real_message_bodies_match_but_keys_and_tool_metadata_do_not() {
    let root = tempfile::tempdir().unwrap();
    let mut data = entries("Build 中文 notes", "Ordinary USER text");
    data.push(
        json!({"type":"assistant","message":{"model":"metadata-model","content":[
        {"type":"thinking","thinking":"hidden-thinking","text":"hidden-thinking"},
        {"type":"tool_use","input":{"text":"hidden-input"}},
        {"type":"text","text":"Assistant BODY line"}]}}),
    );
    data.push(json!({"type":"user","message":{"content":[
        {"type":"image","source":{"data":"hidden-image"},"text":"hidden-image"},
        {"type":"tool_result","content":"hidden-result","text":"hidden-result"},
        {"type":"text","text":"Actual block body"}]}}));
    for key in ["isMeta", "isSidechain", "isCompactSummary"] {
        let mut line = json!({"type":"user","message":{"content":format!("hidden-{key}")}});
        line[key] = json!(true);
        data.push(line);
    }
    data.push(json!({"type":"system","content":"hidden-system"}));
    let path = plant(root.path(), 1, &data);
    let before = std::fs::read(&path).unwrap();
    for query in ["BUILD", "中文", "user TEXT", "assistant body", "block body"] {
        assert_eq!(search(root.path(), query).sessions.len(), 1, "{query}");
    }
    for query in [
        "entrypoint",
        "metadata-id",
        "metadata-workspace",
        "metadata-model",
        "tool_result",
        "hidden-thinking",
        "hidden-input",
        "hidden-image",
        "hidden-result",
        "hidden-system",
        "hidden-isMeta",
        "hidden-isSidechain",
        "hidden-isCompactSummary",
    ] {
        assert!(search(root.path(), query).sessions.is_empty(), "{query}");
    }
    assert_eq!(std::fs::read(path).unwrap(), before);
}

#[test]
fn filtering_precedes_pagination_and_every_page_uses_the_same_query() {
    let root = tempfile::tempdir().unwrap();
    for n in 0..60 {
        plant(
            root.path(),
            n,
            &entries("plain", if n >= 50 { "body needle" } else { "plain" }),
        );
    }
    let first = run(
        root.path(),
        Cursor::parse(None, "NEEDLE").unwrap(),
        budget(3),
    )
    .unwrap();
    assert_eq!(
        first
            .sessions
            .iter()
            .map(|s| &s.identity.native_session_id)
            .collect::<Vec<_>>(),
        [&id(50), &id(51), &id(52)]
    );
    assert!(
        first.sessions[0]
            .snippet
            .as_deref()
            .unwrap()
            .contains("needle")
    );
    let mut cursor = first.next_cursor;
    let mut ids = first
        .sessions
        .into_iter()
        .map(|s| s.identity.native_session_id)
        .collect::<Vec<_>>();
    while let Some(next) = cursor {
        let page = run(
            root.path(),
            Cursor::parse(Some(&next), " needle ").unwrap(),
            budget(3),
        )
        .unwrap();
        ids.extend(
            page.sessions
                .into_iter()
                .map(|s| s.identity.native_session_id),
        );
        cursor = page.next_cursor;
    }
    assert_eq!(ids, (50..60).map(id).collect::<Vec<_>>());
}

#[test]
fn large_transcripts_search_complete_head_and_tail_lines_and_report_the_middle_cut() {
    let root = tempfile::tempdir().unwrap();
    let data = vec![
        json!({"type":"custom-title","customTitle":"plain"}),
        json!({"type":"user","entrypoint":"cli","message":{"content":format!("middle-only {}", "x".repeat(5000))}}),
        json!({"type":"assistant","message":{"content":"recent-tail 中文"}}),
    ];
    plant(root.path(), 1, &data);
    for (query, count) in [("recent-tail", 1), ("middle-only", 0)] {
        let mut b = budget(50);
        b.file_bytes = 512;
        let result = run(root.path(), Cursor::parse(None, query).unwrap(), b).unwrap();
        assert_eq!(result.sessions.len(), count);
        assert!(
            result
                .notes
                .iter()
                .any(|n| n.contains("per-conversation read limit") && n.contains("middle"))
        );
    }
    let tail = format!(
        "{}\n",
        json!({"type":"assistant","message":{"content":format!("exact-edge {}", "z".repeat(400))}})
    );
    let cap = (1..4096)
        .find(|cap| cap - cap / 8 == tail.len() + 1)
        .unwrap();
    let path = root.path().join("project").join(format!("{}.jsonl", id(1)));
    std::fs::write(&path, format!("{}\n{}\n{tail}", data[0], " ".repeat(5000))).unwrap();
    let mut b = budget(50);
    b.file_bytes = cap as u64;
    assert_eq!(
        run(root.path(), Cursor::parse(None, "exact-edge").unwrap(), b)
            .unwrap()
            .sessions
            .len(),
        1
    );
    assert!(lines(b"{\"text\":\"cut-only\"}", false).is_empty());
    assert_eq!(lines(b"{\"text\":\"whole\"}", true).len(), 1);
}

#[test]
fn byte_time_session_and_discovery_limits_are_visible_and_never_overread() {
    let root = tempfile::tempdir().unwrap();
    let path = plant(root.path(), 1, &entries("needle", "first"));
    plant(root.path(), 2, &entries("needle", "second"));
    let bytes = std::fs::metadata(path).unwrap().len();
    let mut b = budget(50);
    b.remaining = bytes;
    let result = run(root.path(), Cursor::parse(None, "needle").unwrap(), b).unwrap();
    assert_eq!(result.sessions.len(), 1);
    assert!(
        result
            .notes
            .iter()
            .any(|n| n.contains("byte limit") && n.contains(&id(1)))
    );
    let mut b = budget(50);
    b.remaining = 7;
    let mut file =
        std::fs::File::open(root.path().join("project").join(format!("{}.jsonl", id(1)))).unwrap();
    assert_eq!(read_bytes(&mut file, 100, &mut b).unwrap().len(), 7);
    assert_eq!(b.remaining, 0);
    let mut b = budget(50);
    b.deadline = Instant::now();
    let result = run(root.path(), Cursor::parse(None, "needle").unwrap(), b).unwrap();
    assert!(result.sessions.is_empty());
    assert!(result.notes.iter().any(|n| n.contains("time limit")));
    let mut b = budget(50);
    b.max_sessions = 1;
    let result = run(root.path(), Cursor::parse(None, "needle").unwrap(), b).unwrap();
    assert_eq!(result.sessions.len(), 1);
    assert!(result.notes.iter().any(|n| n.contains("session limit")));
    let mut b = budget(50);
    b.max_entries = 1;
    let result = run(root.path(), Cursor::parse(None, "needle").unwrap(), b).unwrap();
    assert!(result.sessions.is_empty());
    assert!(
        result
            .notes
            .iter()
            .any(|n| n.contains("directory entry limit"))
    );
}

#[test]
fn headless_subagents_invalid_ids_and_links_are_not_search_rows() {
    let root = tempfile::tempdir().unwrap();
    plant(root.path(), 1, &entries("needle", "parent"));
    let mut data = entries("needle", "headless");
    data[1]["entrypoint"] = json!("sdk-cli");
    plant(root.path(), 2, &data);
    let child = root.path().join("project").join(id(1)).join("subagents");
    std::fs::create_dir_all(&child).unwrap();
    std::fs::write(
        child.join(format!("{}.jsonl", id(3))),
        format!("{}\n", data[0]),
    )
    .unwrap();
    std::fs::write(
        root.path().join("project/not-an-id.jsonl"),
        format!("{}\n", data[0]),
    )
    .unwrap();
    #[cfg(unix)]
    {
        let other = tempfile::tempdir().unwrap();
        let hidden = plant(other.path(), 4, &entries("needle", "linked"));
        std::os::unix::fs::symlink(
            hidden,
            root.path().join("project").join(format!("{}.jsonl", id(4))),
        )
        .unwrap();
        std::os::unix::fs::symlink(
            other.path().join("project"),
            root.path().join("linked-project"),
        )
        .unwrap();
    }
    let result = search(root.path(), "needle");
    assert_eq!(result.sessions.len(), 1);
    assert_eq!(result.sessions[0].identity.native_session_id, id(1));
}
