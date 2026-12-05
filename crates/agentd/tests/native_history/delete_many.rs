use super::*;
const FIRST: &str = "550e8400-e29b-41d4-a716-446655440000";
const SECOND: &str = "550e8400-e29b-41d4-a716-446655440002";
const THIRD: &str = "550e8400-e29b-41d4-a716-446655440003";

fn id(agent: &str, transport: &str, native: &str) -> Value {
    json!({"agent":agent,"transport":transport,"nativeSessionId":native})
}
fn codex(native: &str) -> Value {
    id("codex", "native", native)
}
fn response(item: &Value, identity: &Value) {
    assert_eq!(item["identity"], *identity);
    assert_eq!(item["status"], "response", "{item}");
    assert_eq!(item["response"]["success"], true, "{item}");
}
fn refusal(item: &Value, identity: &Value, reason: &str) {
    assert_eq!(item["identity"], *identity);
    assert_eq!(item["status"], "refused", "{item}");
    assert!(item["reason"].as_str().unwrap().contains(reason), "{item}");
}

#[tokio::test]
async fn codex_batch_keeps_input_order_and_native_writer_refusals_on_one_connection() {
    let h = Harness::with_vendor("delete-batch", true);
    for native in [FIRST, SECOND, THIRD] {
        std::fs::write(h.root.path().join(format!("native-{native}")), native).unwrap();
    }
    let identities = [
        codex(FIRST),
        codex("../unsafe"),
        codex(SECOND),
        codex(THIRD),
    ];
    let deleted = h
        .call("nativeHistory.deleteMany", json!({"identities":identities}))
        .await;
    let results = deleted["results"].as_array().unwrap();
    assert_eq!(results.len(), identities.len());
    response(&results[0], &identities[0]);
    refusal(&results[1], &identities[1], "canonical conversation UUID");
    refusal(&results[2], &identities[2], "active writer");
    response(&results[3], &identities[3]);
    assert!(!h.root.path().join(format!("native-{FIRST}")).exists());
    assert!(h.root.path().join(format!("native-{SECOND}")).exists());
    assert!(!h.root.path().join(format!("native-{THIRD}")).exists());
    let calls = h.calls();
    let methods: Vec<_> = calls
        .iter()
        .map(|v| v["method"].as_str().unwrap())
        .collect();
    assert_eq!(
        methods,
        [
            "initialize",
            "initialized",
            "thread/delete",
            "thread/delete",
            "thread/delete"
        ]
    );
    assert_eq!(calls[2]["params"]["threadId"], FIRST);
    assert_eq!(calls[3]["params"]["threadId"], SECOND);
    assert_eq!(calls[4]["params"]["threadId"], THIRD);
}

#[tokio::test]
async fn the_whole_batch_prevents_a_conversation_opening_between_deletes() {
    let h = Harness::with_vendor("delete-batch-lock", true);
    let imported = h
        .call("nativeHistory.import", json!({"identity":codex(THIRD)}))
        .await;
    let rpc = h.rpc.clone();
    let deleting = tokio::spawn(async move {
        rpc.call(
            "nativeHistory.deleteMany",
            json!({"identities":[codex(FIRST),codex(THIRD)]}),
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !h.root.path().join("delete-started").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let rpc = h.rpc.clone();
    let opening = tokio::spawn(async move {
        rpc.call(
            "session.open",
            json!({"sessionId":imported["session"]["sessionId"]}),
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!opening.is_finished());
    assert!(!h.calls().iter().any(|v| v["method"] == "thread/resume"));
    std::fs::write(h.root.path().join("allow-delete"), "continue").unwrap();
    let deleted = tokio::time::timeout(Duration::from_secs(10), deleting)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    response(&deleted["results"][0], &codex(FIRST));
    response(&deleted["results"][1], &codex(THIRD));
    let _ = tokio::time::timeout(Duration::from_secs(10), opening)
        .await
        .unwrap()
        .unwrap();
    let calls = h.calls();
    let last_delete = calls
        .iter()
        .rposition(|v| v["method"] == "thread/delete")
        .unwrap();
    assert!(
        calls
            .iter()
            .position(|v| v["method"] == "thread/resume")
            .is_none_or(|open| open > last_delete)
    );
}

#[tokio::test]
async fn invalid_batch_shapes_and_read_only_sources_mutate_nothing() {
    let h = Harness::with_vendor("delete-batch", true);
    for identities in [
        vec![],
        vec![codex(FIRST); 101],
        vec![codex(FIRST), id("claude", "native", SECOND)],
        vec![codex(FIRST), codex(&format!("desktop:{SECOND}"))],
        vec![
            id("antigravity", "native", FIRST),
            id("antigravity", "native", &format!("desktop:{SECOND}")),
        ],
        vec![
            id("antigravity", "native", FIRST),
            id("antigravity", "antigravity_server", SECOND),
        ],
        vec![
            id("antigravity", "native", &format!("ide:{FIRST}")),
            id("antigravity", "native", &format!("desktop:{SECOND}")),
        ],
    ] {
        assert!(
            h.rpc
                .call("nativeHistory.deleteMany", json!({"identities":identities}))
                .await
                .is_err()
        );
    }
    assert!(
        h.rpc
            .call(
                "nativeHistory.deleteMany",
                json!({"identities":[codex(FIRST)],"path":"/outside"})
            )
            .await
            .is_err()
    );
    for identities in [
        vec![
            codex(&format!("desktop:{FIRST}")),
            codex(&format!("desktop:{SECOND}")),
        ],
        vec![
            id("antigravity", "native", FIRST),
            id("antigravity", "native", SECOND),
        ],
        vec![id("antigravity", "native", &format!("ide:{FIRST}"))],
    ] {
        let deleted = h
            .call("nativeHistory.deleteMany", json!({"identities":identities}))
            .await;
        for (result, identity) in deleted["results"]
            .as_array()
            .unwrap()
            .iter()
            .zip(&identities)
        {
            let single = h
                .rpc
                .call("nativeHistory.delete", json!({"identity":identity}))
                .await
                .unwrap_err();
            refusal(
                result,
                identity,
                if identity["agent"] == "codex" {
                    "read-only"
                } else {
                    "no verified store-wide exclusive lock"
                },
            );
            assert!(
                single
                    .to_string()
                    .contains(result["reason"].as_str().unwrap())
            );
        }
    }
    assert!(h.calls().is_empty());
    assert!(h.root.path().join("native").exists());
    // The inclusive maximum is accepted, with exactly one refusal per UUID.
    let identities = vec![codex("invalid"); 100];
    let bounded = h
        .call("nativeHistory.deleteMany", json!({"identities":identities}))
        .await;
    assert_eq!(bounded["results"].as_array().unwrap().len(), 100);
}

#[tokio::test]
async fn claude_batch_confirms_once_and_keeps_refused_transcripts() {
    let root = tempfile::tempdir().unwrap();
    claude_store(root.path());
    let project = root.path().join(".claude/projects/-work");
    let identity = id("claude", "native", CLAUDE_ID);
    let missing = id("claude", "native", THIRD);
    let (_process, rpc, _inbox) = Harness::start(root.path(), "inline");
    let identities = [identity.clone(), missing.clone()];
    let refused = rpc
        .call("nativeHistory.deleteMany", json!({"identities":identities}))
        .await
        .unwrap();
    for (result, identity) in refused["results"]
        .as_array()
        .unwrap()
        .iter()
        .zip(&identities)
    {
        refusal(result, identity, "nativeClientsClosed");
    }
    assert!(project.join(format!("{CLAUDE_ID}.jsonl")).exists());
    let removed = rpc
        .call(
            "nativeHistory.deleteMany",
            json!({"identities":[missing,identity,identity],"nativeClientsClosed":true}),
        )
        .await
        .unwrap();
    refusal(&removed["results"][0], &missing, "was not found");
    response(&removed["results"][1], &identity);
    refusal(&removed["results"][2], &identity, "was not found");
    assert!(!project.join(format!("{CLAUDE_ID}.jsonl")).exists());
    assert!(
        project
            .join("9d1e2f3a-4b5c-4d6e-8f70-8192a3b4c5d6.jsonl")
            .exists()
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn claude_batch_refuses_another_clients_holder_and_deletes_its_idle_neighbor() {
    let root = tempfile::tempdir().unwrap();
    claude_store(root.path());
    let config = root.path().join(".claude");
    let held = id("claude", "native", CLAUDE_ID);
    let idle = id("claude", "native", "9d1e2f3a-4b5c-4d6e-8f70-8192a3b4c5d6");
    // This test process is a live native holder outside the spawned service.
    let pid = std::process::id();
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let start = stat[stat.rfind(')').unwrap() + 1..]
        .split_whitespace()
        .nth(19)
        .unwrap();
    std::fs::create_dir_all(config.join("sessions")).unwrap();
    std::fs::write(
        config.join(format!("sessions/{pid}.json")),
        json!({"pid":pid,"sessionId":CLAUDE_ID,"procStart":start,"entrypoint":"cli"}).to_string(),
    )
    .unwrap();
    let (_process, rpc, _inbox) = Harness::start(root.path(), "inline");
    let removed = rpc
        .call(
            "nativeHistory.deleteMany",
            json!({"identities":[held,idle],"nativeClientsClosed":true}),
        )
        .await
        .unwrap();
    refusal(&removed["results"][0], &held, "open in a terminal");
    response(&removed["results"][1], &idle);
    let single = rpc
        .call(
            "nativeHistory.delete",
            json!({"identity":held,"nativeClientsClosed":true}),
        )
        .await
        .unwrap_err();
    assert!(
        single
            .to_string()
            .contains(removed["results"][0]["reason"].as_str().unwrap())
    );
    assert!(
        config
            .join(format!("projects/-work/{CLAUDE_ID}.jsonl"))
            .exists()
    );
}

#[tokio::test]
async fn muse_batch_preserves_another_clients_lock_and_deletes_the_idle_neighbor() {
    use fs2::FileExt;
    let root = tempfile::tempdir().unwrap();
    seed_muse_store(root.path());
    let sessions = root.path().join(".local/share/muse/sessions");
    let lock = sessions
        .join("2026/10/11")
        .join(MUSE_ID)
        .join(".session.lock");
    std::fs::write(&lock, "").unwrap();
    let held_lock = std::fs::File::open(lock).unwrap();
    held_lock.lock_exclusive().unwrap();
    let held = id("muse", "msp", MUSE_ID);
    let idle = id("muse", "msp", MUSE_NEIGHBOR);
    let (_process, rpc, _inbox) = Harness::start(root.path(), "inline");
    let removed = rpc
        .call(
            "nativeHistory.deleteMany",
            json!({"identities":[held,idle]}),
        )
        .await
        .unwrap();
    refusal(&removed["results"][0], &held, "open in another client");
    response(&removed["results"][1], &idle);
    assert!(sessions.join("2026/10/11").join(MUSE_ID).exists());
    assert!(sessions.join(".msp-view-g6").join(MUSE_ID).exists());
    assert!(!sessions.join("2026/10/11").join(MUSE_NEIGHBOR).exists());
}

#[tokio::test]
async fn grok_batch_uses_one_reader_removes_a_subagent_and_keeps_native_refusals() {
    let h = Harness::new("inline");
    let fixture = h.root.path().join("grok-fixture");
    std::fs::write(&fixture, include_str!("../fixtures/grok-native-history.py")).unwrap();
    std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o700)).unwrap();
    // Restart the isolated harness with the Grok stand-in configured.
    let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
    command
        .arg("--stdio")
        .env_clear()
        .env("HOME", h.root.path())
        .env("PATH", "/usr/bin:/bin")
        .env("SYNCHORD_STATE_DIR", h.root.path().join("grok-state"))
        .env("SYNCHORD_GROK_PATH", &fixture)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    let mut child = command.spawn().unwrap();
    let (rpc, _inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let subagent = "01a12600-0000-7000-8000-0000000000aa";
    let children = h
        .root
        .path()
        .join(".grok/sessions/cwd/parent-session/subagents")
        .join(subagent);
    std::fs::create_dir_all(&children).unwrap();
    let identities = [
        id("grok", "acp", "grok-native-2"),
        id("grok", "acp", subagent),
        id("grok", "acp", "refuse-delete"),
        id("grok", "acp", "unknown"),
    ];
    let removed = rpc
        .call("nativeHistory.deleteMany", json!({"identities":identities}))
        .await
        .unwrap();
    response(&removed["results"][0], &identities[0]);
    response(&removed["results"][1], &identities[1]);
    refusal(&removed["results"][2], &identities[2], "did not delete");
    response(&removed["results"][3], &identities[3]);
    assert_eq!(removed["results"][0]["response"], json!({"success":true}));
    assert_eq!(removed["results"][1]["response"], json!({"success":true}));
    assert!(
        !children.exists(),
        "the subagent directory is removed without a vendor delete"
    );
    let calls = h.calls();
    assert_eq!(
        calls.iter().filter(|v| v["method"] == "initialize").count(),
        1
    );
    assert_eq!(
        calls
            .iter()
            .filter(|v| v["method"] == "_x.ai/session/delete")
            .count(),
        3
    );
    assert!(calls.iter().all(|v| v["method"] != "session/load"));
    std::fs::create_dir_all(h.root.path().join("grok-work")).unwrap();
    let held = id("grok", "acp", "grok-native-1");
    let imported = rpc
        .call("nativeHistory.import", json!({"identity":held}))
        .await
        .unwrap();
    rpc.call(
        "session.open",
        json!({"sessionId":imported["session"]["sessionId"]}),
    )
    .await
    .unwrap();
    std::fs::create_dir_all(&children).unwrap();
    let before = std::fs::read_to_string(h.root.path().join("reader-pids")).unwrap();
    let removed = rpc
        .call(
            "nativeHistory.deleteMany",
            json!({"identities":[held,identities[1]]}),
        )
        .await
        .unwrap();
    response(&removed["results"][0], &held);
    response(&removed["results"][1], &identities[1]);
    assert!(
        !children.exists(),
        "deleteMany removes a replanted subagent without another reader"
    );
    assert_eq!(
        std::fs::read_to_string(h.root.path().join("reader-pids")).unwrap(),
        before,
        "the open holder needs no second native connection"
    );
}
