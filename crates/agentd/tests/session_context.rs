//! Context reads do not start turns; native facts, nulls, pushes and restart. No accounts.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use synchord_protocol::{RpcClient, RpcInbound, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};
fn install(root: &Path, name: &str, source: &str) {
    let p = root.join(name);
    std::fs::write(&p, source).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}
struct Harness {
    child: Child,
    rpc: RpcClient,
    attention: Arc<Mutex<Vec<Value>>>,
}
impl Harness {
    async fn start(root: &Path) -> Self {
        let extra = include_str!("fixtures/context-replies.py");
        let inject = |source: &str| {
            source.replace("for raw in sys.stdin:", &format!("{extra}\nfor raw in sys.stdin:")).replace("for line in sys.stdin:", &format!("{extra}\nfor line in sys.stdin:")).replace("    if method == 'initialize':", "    if context_request(method, params, frame): continue\n    if method == 'initialize':")
        };
        let codex=inject(include_str!("fixtures/run-codex.py")).replace("    notify('turn/completed',", "    notify('thread/tokenUsage/updated', {'threadId':thread,'tokenUsage':{'last':{'totalTokens':80,'inputTokens':50,'cachedInputTokens':20,'cacheWriteInputTokens':3,'outputTokens':30,'reasoningOutputTokens':10},'total':{'totalTokens':400,'inputTokens':300,'outputTokens':100},'modelContextWindow':100}})\n    notify('turn/completed',");
        install(root, "codex", &codex);
        let claude=include_str!("fixtures/run-claude.py").replace("        elif subtype == 'interrupt':", "        elif subtype == 'get_context_usage':\n            control(request_id, {'totalTokens':40,'maxTokens':100,'autoCompactThreshold':90,'categories':[{'name':'System prompt','tokens':30,'kind':'used'},{'name':'Messages','tokens':10,'kind':'used'},{'name':'Free space','tokens':50,'kind':'free'},{'name':'Autocompact buffer','tokens':10,'kind':'buffer'}],'memoryFiles':[{'path':'AGENTS.md','tokens':5}]})\n        elif subtype == 'interrupt':");
        install(root, "claude", &claude);
        for agent in ["grok", "muse"] {
            install(
                root,
                agent,
                &inject(include_str!("fixtures/review-agents.py")),
            );
        }
        std::fs::write(root.join("fixture-auth"), "").unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("HOME", root)
            .env("PATH", "/usr/bin:/bin")
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("SYNCHORD_STATE_DIR", root.join("state"))
            .env("SYNCHORD_CODEX_PATH", root.join("codex"))
            .env("SYNCHORD_CLAUDE_PATH", root.join("claude"))
            .env("SYNCHORD_GROK_PATH", root.join("grok"))
            .env("SYNCHORD_MUSE_PATH", root.join("muse"))
            .env(
                "SYNCHORD_ANTIGRAVITY_SERVER_PATH",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/antigravity-server.py"),
            )
            .env("SYNCHORD_FIXTURE_REVIEW", "1")
            .env("SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS", "10000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let attention = Arc::new(Mutex::new(Vec::new()));
        let kept = attention.clone();
        let answers = rpc.clone();
        tokio::spawn(async move {
            while let Some(frame) = inbox.recv().await {
                match frame {
                    RpcInbound::Notification(n) if n.method == "session.contextChanged" => {
                        kept.lock().unwrap().push(n.params)
                    }
                    RpcInbound::Request(r) => {
                        let _ = answers
                            .respond_error(r.id, -32601, "No desktop tools in scheduler fixture")
                            .await;
                    }
                    _ => {}
                }
            }
        });
        Self {
            child,
            rpc,
            attention,
        }
    }
    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(30), self.rpc.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} timed out"))
            .map_err(|e| e.to_string())
    }
    async fn ok(&self, method: &str, params: Value) -> Value {
        self.call(method, params)
            .await
            .unwrap_or_else(|e| panic!("{method}: {e}"))
    }
    async fn stop(mut self) {
        self.ok("agentd.shutdown", json!({})).await;
        timeout(Duration::from_secs(10), self.child.wait())
            .await
            .unwrap()
            .unwrap();
    }
    async fn create(&self, root: &Path, agent: &str) -> Value {
        let workspace = root.join(format!("work-{agent}"));
        std::fs::create_dir_all(&workspace).unwrap();
        self.ok("session.create",json!({"workspacePath":workspace,"agent":agent,"transport":match agent{"grok"=>"acp","muse"=>"msp","antigravity"=>"antigravity_server",_=>"native"}})).await["snapshot"]["sessionId"].clone()
    }
}

async fn turns(h: &Harness, id: &Value) -> usize {
    h.ok("session.snapshot", json!({"sessionId":id})).await["turns"]
        .as_array()
        .map_or(0, |v| v.len())
}
#[tokio::test]
async fn four_readers_preserve_transcript_deduplicate_and_restore_cached_facts() {
    let root = tempfile::tempdir().unwrap();
    let h = Harness::start(root.path()).await;
    let mut ids = Vec::new();
    for agent in ["claude", "grok", "muse", "codex", "antigravity"] {
        let id = h.create(root.path(), agent).await;
        let before = turns(&h, &id).await;
        let r = h.ok("session.context", json!({"sessionId":id})).await;
        if agent == "codex" {
            assert_eq!(r["usedTokens"], Value::Null);
            assert_eq!(r["creditsMicros"], 900);
            assert_eq!(r["usageGroups"][0]["tokens"]["input"], 100);
        } else {
            assert_eq!(r["usedTokens"], 40, "{agent}: {r}");
        }
        if agent == "antigravity" {
            assert_eq!(r["compactSupported"], false);
            assert_eq!(r["compactRefusal"], "Nothing to compact yet.");
            assert_eq!(r["autoCompactTokens"], Value::Null);
            assert_eq!(r["autoCompactPercent"], Value::Null);
        }
        if agent == "muse" {
            assert_eq!(r["windowTokens"], Value::Null);
            assert_eq!(r["pressure"], "warning");
            assert_eq!(r["cost"]["partial"], true);
            assert_eq!(r["totalUsage"]["cacheRead"], Value::Null);
            assert_eq!(r["categories"][0]["estimated"], true);
        }
        if agent == "claude" {
            assert_eq!(r["categories"][2]["kind"], "free");
            assert_eq!(r["details"][0]["name"], "AGENTS.md");
        }
        let count = h
            .attention
            .lock()
            .unwrap()
            .iter()
            .filter(|n| n["sessionId"] == id)
            .count();
        let again = h.ok("session.context", json!({"sessionId":id})).await;
        assert_eq!(r, again, "{agent}");
        assert_eq!(
            count,
            h.attention
                .lock()
                .unwrap()
                .iter()
                .filter(|n| n["sessionId"] == id)
                .count()
        );
        assert_eq!(before, turns(&h, &id).await);
        ids.push((agent, id, r));
    }
    std::fs::write(root.path().join("context-changed"), "").unwrap();
    let grok = &ids[1].1;
    let changed = h.ok("session.context", json!({"sessionId":grok})).await;
    assert_eq!(changed["usedTokens"], 80);
    std::fs::write(root.path().join("context-refuse"), "").unwrap();
    let stale = h.ok("session.context", json!({"sessionId":grok})).await;
    assert_eq!(stale["stale"], true);
    assert_eq!(stale["usedTokens"], 80);
    assert!(
        stale["unavailableReason"]
            .as_str()
            .unwrap()
            .contains("temporarily unavailable")
    );
    h.stop().await;
    let h = Harness::start(root.path()).await;
    let restored = h.ok("session.context", json!({"sessionId":grok})).await;
    assert_eq!(restored["stale"], true);
    assert_eq!(restored["usedTokens"], 80);
    let context_dir = root.path().join("state/context");
    let before = std::fs::read_dir(&context_dir).unwrap().count();
    h.ok("session.delete", json!({"sessionId":grok})).await;
    assert_eq!(std::fs::read_dir(context_dir).unwrap().count(), before - 1);
    assert!(
        h.call("session.context", json!({"sessionId":grok}))
            .await
            .unwrap_err()
            .contains("session not found")
    );
    h.stop().await;
}
#[tokio::test]
async fn compaction_admission_is_not_completion_and_native_refusals_propagate() {
    let root = tempfile::tempdir().unwrap();
    let h = Harness::start(root.path()).await;
    for agent in ["muse", "codex"] {
        let id = h.create(root.path(), agent).await;
        let before = turns(&h, &id).await;
        let r = h.ok("session.compact", json!({"sessionId":id})).await;
        assert_eq!(r["state"], "accepted");
        timeout(Duration::from_secs(10), async {
            loop {
                if h.attention
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|n| n["sessionId"] == id && n["compaction"]["state"] == "completed")
                {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        if agent == "codex" {
            let events = timeout(Duration::from_secs(10), async {
                loop {
                    let result = h
                        .ok("session.events", json!({"sessionId":id,"afterSeq":0}))
                        .await;
                    if result["events"].as_array().unwrap().iter().any(|e| {
                        e["turnId"] == r["turnId"] && e["event"]["type"] == "turn_completed"
                    }) {
                        break result["events"].as_array().unwrap().clone();
                    }
                    sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            let notice = events
                .iter()
                .find(|e| {
                    e["event"]["type"] == "notice" && e["event"]["text"] == "Context compacted"
                })
                .expect("manual compaction records its notice before another turn starts");
            assert_eq!(notice["turnId"], r["turnId"]);
            let end = events
                .iter()
                .find(|e| e["turnId"] == r["turnId"] && e["event"]["type"] == "turn_completed")
                .unwrap();
            assert!(notice["seq"].as_u64().unwrap() < end["seq"].as_u64().unwrap());
        }
        if agent == "muse" {
            assert_eq!(turns(&h, &id).await, before);
        }
        std::fs::write(root.path().join("compact-refuse"), "").unwrap();
        let err = h
            .call("session.compact", json!({"sessionId":id}))
            .await
            .unwrap_err();
        assert!(
            err.contains("no_compactable_history") || err.contains("compaction unsupported"),
            "{err}"
        );
        std::fs::remove_file(root.path().join("compact-refuse")).unwrap();
    }
    let ag = h.create(root.path(), "antigravity").await;
    let empty_err = h
        .call("session.compact", json!({"sessionId":ag}))
        .await
        .unwrap_err();
    assert!(empty_err.contains("Nothing to compact yet."), "{empty_err}");
    h.ok(
        "turn.start",
        json!({"sessionId":ag,"prompt":"Reply briefly"}),
    )
    .await;
    timeout(Duration::from_secs(10), async {
        loop {
            let snap = h.ok("session.snapshot", json!({"sessionId":ag})).await;
            if snap["turns"].as_array().is_some_and(|t| {
                t.first()
                    .is_some_and(|first| first["status"] == "completed")
            }) {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let ag_ctx = h.ok("session.context", json!({"sessionId":ag})).await;
    assert_eq!(ag_ctx["usedTokens"], 20254);
    assert_eq!(ag_ctx["windowTokens"], 256_000);
    assert_eq!(ag_ctx["compactSupported"], true);
    assert_eq!(ag_ctx["compactRefusal"], Value::Null);
    assert_eq!(ag_ctx["lastUsage"]["input"], 14144);
    assert_eq!(ag_ctx["lastUsage"]["cacheRead"], 12000);
    assert_eq!(ag_ctx["totalUsage"]["total"], 14156);
    assert!(
        ag_ctx["categories"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["estimated"] == false)
    );
    let ag_compact = h.ok("session.compact", json!({"sessionId":ag})).await;
    assert_eq!(ag_compact["state"], "accepted");
    assert!(ag_compact["turnId"].is_string());
    timeout(Duration::from_secs(10), async {
        loop {
            if h.attention.lock().unwrap().iter().any(|n| {
                n["sessionId"] == ag
                    && n["compaction"]["state"] == "completed"
                    && n["compaction"]["beforeTokens"] == 14721
                    && n["compaction"]["afterTokens"] == 20302
            }) {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    std::fs::write(root.path().join("fixture-compact-noop"), "").unwrap();
    let ag_noop = h.ok("session.compact", json!({"sessionId":ag})).await;
    assert_eq!(ag_noop["state"], "accepted");
    timeout(Duration::from_secs(10), async {
        loop {
            if h.attention.lock().unwrap().iter().any(|n| {
                n["sessionId"] == ag
                    && n["compaction"]["id"] == ag_noop["turnId"]
                    && n["compaction"]["state"] == "noop"
            }) {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    std::fs::remove_file(root.path().join("fixture-compact-noop")).unwrap();
    std::fs::write(root.path().join("compact-refuse"), "").unwrap();
    let ag_refuse = h
        .call("session.compact", json!({"sessionId":ag}))
        .await
        .unwrap_err();
    assert!(ag_refuse.contains("failed_precondition"), "{ag_refuse}");
    std::fs::remove_file(root.path().join("compact-refuse")).unwrap();
    let grok = h.create(root.path(), "grok").await;
    let err = h
        .call("session.compact", json!({"sessionId":grok}))
        .await
        .unwrap_err();
    assert!(
        err.contains("does not offer native context compaction"),
        "{err}"
    );
    // A prompt transport ending successfully is not evidence of a native boundary.
    let claude = h.create(root.path(), "claude").await;
    h.ok("session.compact", json!({"sessionId":claude})).await;
    timeout(Duration::from_secs(10), async {
        loop {
            if h.attention
                .lock()
                .unwrap()
                .iter()
                .any(|n| n["sessionId"] == claude && n["compaction"]["state"] == "unknown")
            {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    h.stop().await;
}
#[tokio::test]
async fn muse_compaction_left_running_by_a_dead_host_settles_on_read() {
    let root = tempfile::tempdir().unwrap();
    let h = Harness::start(root.path()).await;
    let id = h.create(root.path(), "muse").await;
    // The native record of a compaction whose host died mid-way: no outcome,
    // only the host's `crash_inferred` reason. It can never finish, so the
    // reading must not keep calling it running once the conversation is read
    // again (the reopen path).
    std::fs::write(root.path().join("context-crashed-compact"), "").unwrap();
    let r = h.ok("session.context", json!({"sessionId":id})).await;
    assert_eq!(r["compaction"]["state"], "cancelled", "{r}");
    assert_eq!(r["compaction"]["reason"], "crash_inferred", "{r}");
    assert_eq!(r["compaction"]["beforeTokens"], 40, "{r}");
    let again = h.ok("session.context", json!({"sessionId":id})).await;
    assert_eq!(again["compaction"]["state"], "cancelled", "{again}");
    h.stop().await;
}
#[tokio::test]
async fn native_usage_push_distinguishes_occupancy_from_cumulative_usage() {
    let root = tempfile::tempdir().unwrap();
    let h = Harness::start(root.path()).await;
    let id = h.create(root.path(), "codex").await;
    h.ok(
        "turn.start",
        json!({"sessionId":id,"prompt":"Reply briefly"}),
    )
    .await;
    timeout(Duration::from_secs(10), async {
        loop {
            if h.attention
                .lock()
                .unwrap()
                .iter()
                .any(|n| n["sessionId"] == id && n["usedTokens"] == 70)
            {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let r = h.ok("session.context", json!({"sessionId":id})).await;
    assert_eq!(r["usedTokens"], 70);
    assert_eq!(r["totalUsage"]["total"], 400);
    assert_eq!(r["lastUsage"]["cacheWrite"], 3);
    assert_eq!(
        r["categories"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["tokens"].as_u64())
            .sum::<u64>(),
        70
    );
    h.stop().await;
}
