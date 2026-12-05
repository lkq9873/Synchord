//! Public usage.today contract, incremental otherHomes and disposable state.
use chrono::{DateTime, FixedOffset};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

async fn call(rpc: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(10), rpc.call(method, params))
        .await
        .unwrap()
        .unwrap()
}

async fn start(root: &Path) -> (Child, RpcClient, synchord_protocol::RpcInbox) {
    let home = root.join("home");
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .current_dir(root)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("CODEX_HOME", home.join(".codex"))
        .env("CLAUDE_CONFIG_DIR", home.join(".claude"))
        .env("GROK_HOME", home.join(".grok"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("APPDATA", home.join("Roaming"))
        .env("LOCALAPPDATA", home.join("Local"))
        .env("SYNCHORD_STATE_DIR", root.join("state"))
        // If usage.today accidentally starts Codex, this real test process
        // records it. No account or model can be consulted.
        .env(
            "SYNCHORD_CODEX_PATH",
            env!("CARGO_BIN_EXE_agentd-native-fixture"),
        )
        .env("SYNCHORD_FIXTURE_MODE", "codex")
        .env("SYNCHORD_FIXTURE_PIDS", root.join("unexpected-pids.jsonl"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (rpc, inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let initialized = call(&rpc, "agentd.initialize", json!({})).await;
    assert_eq!(initialized["capabilities"]["usageStatsReset"], true);
    (child, rpc, inbox)
}

async fn stop(child: &mut Child, rpc: &RpcClient) {
    call(rpc, "agentd.shutdown", json!({})).await;
    assert!(
        timeout(Duration::from_secs(10), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
}

#[tokio::test]
async fn today_counts_incremental_copies_and_restarts_without_starting_an_agent() {
    let root = tempfile::tempdir().unwrap();
    let own = root.path().join("home/.codex/sessions/a.jsonl");
    let other = root.path().join("other home");
    let copy = other.join(".codex/sessions/a.jsonl");
    let at = DateTime::from_timestamp(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
        0,
    )
    .unwrap();
    let record = |id: &str, input: u64| {
        json!({"timestamp":at.to_rfc3339(),"type":"token_usage_record","payload":{"response_id":id,"usage":{"input_tokens":input,"cached_input_tokens":input/2,"output_tokens":input/10,"reasoning_output_tokens":0}}}).to_string()+"\n"
    };
    let context=json!({"timestamp":at.to_rfc3339(),"type":"turn_context","payload":{"model":"model","turn_id":"turn"}}).to_string()+"\n";
    for path in [&own, &copy] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, context.clone() + &record("response-1", 100)).unwrap();
    }
    let (mut child, rpc, _inbox) = start(root.path()).await;
    let params = json!({"utcOffsetMinutes":540,"otherHomes":[other],"agents":["codex","muse"]});
    let first = call(&rpc, "usage.today", params.clone()).await;
    assert_eq!(
        first["date"],
        at.with_timezone(&FixedOffset::east_opt(9 * 3600).unwrap())
            .format("%Y-%m-%d")
            .to_string()
    );
    assert_eq!(first["agents"][0]["source"], "records");
    assert_eq!(first["agents"][0]["counts"]["tokens"], 110);
    assert!(first["agents"][0].get("unavailable").is_none());
    assert_eq!(first["agents"][1]["unavailable"], "no_records");
    assert_eq!(call(&rpc, "usage.today", params.clone()).await, first);
    fs::OpenOptions::new()
        .append(true)
        .open(&copy)
        .unwrap()
        .write_all(record("response-2", 200).as_bytes())
        .unwrap();
    let grown = call(&rpc, "usage.today", params.clone()).await;
    assert_eq!(grown["agents"][0]["counts"]["tokens"], 330);
    assert_eq!(call(&rpc, "usage.today", params.clone()).await, grown);
    fs::remove_file(&copy).unwrap();
    assert_eq!(call(&rpc, "usage.today", params.clone()).await, first);
    stop(&mut child, &rpc).await;
    for entry in fs::read_dir(root.path().join("state/usage-cache")).unwrap() {
        fs::write(entry.unwrap().path(), b"damaged cache").unwrap();
    }
    let (mut child, rpc, _inbox) = start(root.path()).await;
    assert_eq!(call(&rpc, "usage.today", params).await, first);
    assert!(!root.path().join("unexpected-pids.jsonl").exists());
    stop(&mut child, &rpc).await;
}

fn claude_record(id: &str, at: i64, input: u64) -> String {
    json!({"type":"assistant", "timestamp":DateTime::from_timestamp_millis(at).unwrap().to_rfc3339(),
        "sessionId":"thread","requestId":id,"message":{"id":id,"model":"test-model",
        "usage":{"input_tokens":input,"cache_read_input_tokens":2,"cache_creation_input_tokens":1,"output_tokens":3}}}).to_string() + "\n"
}

fn grok_sum(path: &Path, at: i64, input: u64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, json!({"sessionId":"grok-thread","updatedAt":DateTime::from_timestamp_millis(at).unwrap().to_rfc3339(),
        "session":{"primaryModelId":"test-grok","inputTokens":input,"cachedReadTokens":10,"outputTokens":4}}).to_string()).unwrap();
}

async fn stats(rpc: &RpcClient, agent: &str) -> Value {
    call(rpc, "usage.stats", json!({"agents":[agent]})).await["agents"][0].clone()
}

#[tokio::test]
async fn ledger_rpc_scopes_resets_keeps_a_cutoff_and_counts_new_usage_in_the_same_file() {
    let root = tempfile::tempdir().unwrap();
    let original = root.path().join("home/.claude/projects/p/a.jsonl");
    let copy = original.with_file_name("b.jsonl");
    let grok = root.path().join("another home/.grok/sessions/g/usage.json");
    let other = root.path().join("another home");
    fs::create_dir_all(original.parent().unwrap()).unwrap();
    let before = 1_700_000_000_000_i64;
    fs::write(
        &original,
        claude_record("shared", before, 10) + &claude_record("only-original", before, 20),
    )
    .unwrap();
    fs::write(&copy, claude_record("shared", before, 10)).unwrap();
    grok_sum(&grok, before, 30);
    let grok_params = json!({"agents":["grok"],"otherHomes":[other]});
    let (mut child, rpc, _inbox) = start(root.path()).await;
    let first = stats(&rpc, "claude").await;
    assert!(first.get("ledger").is_none());
    assert_eq!(first["totals"]["tokens"], 42);
    let grok_before = call(&rpc, "usage.stats", grok_params.clone()).await;
    assert_eq!(grok_before["agents"][0]["totals"]["tokens"], 34);
    stop(&mut child, &rpc).await;

    // Native deletion can take place while the service is down. A cold read
    // retains only the original's unique call alongside the live copy.
    fs::remove_file(&original).unwrap();
    let (mut child, rpc, _inbox) = start(root.path()).await;
    let mut after = stats(&rpc, "claude").await;
    assert_eq!(
        after.as_object_mut().unwrap().remove("ledger").unwrap(),
        json!({"deletedConversations":1})
    );
    assert_eq!(after, first);
    let cleared = call(
        &rpc,
        "usageStats.reset",
        json!({"agent":"claude","mode":"clear_deleted"}),
    )
    .await;
    assert_eq!(cleared["agents"], json!(["claude"]));
    assert_eq!(stats(&rpc, "claude").await["totals"]["tokens"], 16);
    assert_eq!(
        call(&rpc, "usage.stats", grok_params.clone()).await,
        grok_before
    );

    // The global reset includes previously read homes without resupplying
    // them. Grok's legacy mutable sum needs a numerical baseline.
    let reset = call(&rpc, "usageStats.reset", json!({"mode":"from_now"})).await;
    assert_eq!(
        reset["agents"],
        json!(["claude", "grok", "muse", "antigravity"])
    );
    let since = reset["resetAtUnixMs"].as_i64().unwrap();
    assert_eq!(stats(&rpc, "claude").await["totals"]["tokens"], 0);
    assert_eq!(
        call(&rpc, "usage.stats", grok_params.clone()).await["agents"][0]["totals"]["tokens"],
        0
    );
    grok_sum(&grok, since + 1, 39);
    fs::OpenOptions::new()
        .append(true)
        .open(&copy)
        .unwrap()
        .write_all(
            (claude_record("late-old", since - 1, 1000) + &claude_record("new", since + 1, 5))
                .as_bytes(),
        )
        .unwrap();
    let later = stats(&rpc, "claude").await;
    assert_eq!(later["totals"]["tokens"], 11);
    assert_eq!(
        later["ledger"],
        json!({"deletedConversations":0,"countingFromUnixMs":since})
    );
    let grok_later = call(&rpc, "usage.stats", grok_params.clone()).await;
    assert_eq!(grok_later["agents"][0]["totals"]["tokens"], 9);
    assert_eq!(grok_later["agents"][0]["totals"]["cached"], 0);
    stop(&mut child, &rpc).await;

    // A reset issued immediately after deletion still sees it, even before
    // any usage read. Clear-deleted preserves the previous cutoff.
    fs::remove_file(&copy).unwrap();
    fs::remove_file(&grok).unwrap();
    let (mut child, rpc, _inbox) = start(root.path()).await;
    call(
        &rpc,
        "usageStats.reset",
        json!({"mode":"clear_deleted","agent":"claude"}),
    )
    .await;
    let empty = stats(&rpc, "claude").await;
    assert_eq!(empty["totals"]["tokens"], 0);
    assert_eq!(empty["ledger"]["countingFromUnixMs"], since);
    assert_eq!(
        call(&rpc, "usage.stats", grok_params.clone()).await["agents"][0]["totals"]["tokens"],
        9
    );
    call(&rpc, "usageStats.reset", json!({"mode":"clear_deleted"})).await;
    assert_eq!(
        call(&rpc, "usage.stats", grok_params).await["agents"][0]["totals"]["tokens"],
        0
    );
    let error = rpc
        .call(
            "usageStats.reset",
            json!({"mode":"from_now","agent":"codex"}),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, synchord_protocol::RpcTransportError::Remote {code:-32602, message, ..}
        if message == "Codex account usage cannot be reset.")
    );
    let error = rpc
        .call(
            "usageStats.reset",
            json!({"mode":"from_now","agents":["claude"]}),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        synchord_protocol::RpcTransportError::Remote { code: -32602, .. }
    ));
    assert!(!root.path().join("unexpected-pids.jsonl").exists());
    stop(&mut child, &rpc).await;
}

#[tokio::test]
async fn damaged_ledger_rebuilds_from_live_records_and_discloses_loss_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("home/.claude/projects/p/record.jsonl");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, claude_record("one", 1_700_000_000_000, 14)).unwrap();
    let (mut child, rpc, _inbox) = start(root.path()).await;
    assert_eq!(stats(&rpc, "claude").await["totals"]["tokens"], 20);
    stop(&mut child, &rpc).await;
    let db = root.path().join("state/usage-ledger.sqlite3");
    fs::write(&db, b"corrupted SQLite file").unwrap();
    for _ in 0..2 {
        let (mut child, rpc, _inbox) = start(root.path()).await;
        let full = stats(&rpc, "claude").await;
        let warning = "The token usage ledger was damaged and rebuilt. Retained usage and earlier reset times may be missing.";
        assert_eq!(full["totals"]["tokens"], 20);
        assert_eq!(full["ledger"]["warning"], warning);
        assert_eq!(full["notes"], json!([warning]));
        let today = call(&rpc, "usage.today", json!({"agents":["claude"]})).await;
        assert_eq!(today["agents"][0]["ledger"]["warning"], warning);
        assert_eq!(today["agents"][0]["unreadable"], 1);
        stop(&mut child, &rpc).await;
    }
}

#[tokio::test]
async fn from_now_for_one_agent_leaves_other_agents_history_and_reset_time_intact() {
    let root = tempfile::tempdir().unwrap();
    let claude = root.path().join("home/.claude/projects/a.jsonl");
    let grok = root.path().join("home/.grok/sessions/b/usage.json");
    fs::create_dir_all(claude.parent().unwrap()).unwrap();
    fs::write(&claude, claude_record("old", 1_700_000_000_000, 50)).unwrap();
    grok_sum(&grok, 1_700_000_000_000, 100);
    let (mut child, rpc, _inbox) = start(root.path()).await;
    let before = stats(&rpc, "claude").await;
    assert_eq!(stats(&rpc, "grok").await["totals"]["tokens"], 104);
    fs::remove_file(&grok).unwrap();
    let response = call(
        &rpc,
        "usageStats.reset",
        json!({"agent":"grok","mode":"from_now"}),
    )
    .await;
    assert_eq!(response["agents"], json!(["grok"]));
    assert_eq!(stats(&rpc, "claude").await, before);
    let since = response["resetAtUnixMs"].as_i64().unwrap();
    let reset = stats(&rpc, "grok").await;
    assert_eq!(
        reset["ledger"],
        json!({"deletedConversations":0,"countingFromUnixMs":since})
    );
    assert_eq!(reset["totals"]["tokens"], 0);
    // A restored Grok summary includes the old conversation's tokens.
    grok_sum(&grok, since + 10, 112);
    assert_eq!(stats(&rpc, "grok").await["totals"]["tokens"], 12);
    stop(&mut child, &rpc).await;
}

#[tokio::test]
async fn unavailable_ledger_refuses_reset_and_reports_an_unavailable_reading() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("state/usage-ledger.sqlite3")).unwrap();
    let (mut child, rpc, _inbox) = start(root.path()).await;
    let unavailable = stats(&rpc, "claude").await;
    assert_eq!(unavailable["unavailable"], "unreadable");
    assert_eq!(
        unavailable["ledger"]["warning"],
        "The token usage ledger is unavailable. Usage and reset times could not be verified."
    );
    let error = rpc
        .call("usageStats.reset", json!({"mode":"clear_deleted"}))
        .await
        .unwrap_err();
    assert!(
        matches!(error,synchord_protocol::RpcTransportError::Remote{code:-32603,message,..}
        if message=="Could not reset the token usage ledger.")
    );
    stop(&mut child, &rpc).await;
}

#[tokio::test]
async fn an_interrupted_all_agent_reset_rolls_back_every_agents_history_and_cutoff() {
    let root = tempfile::tempdir().unwrap();
    let claude = root.path().join("home/.claude/projects/a.jsonl");
    let grok = root.path().join("home/.grok/sessions/b/usage.json");
    fs::create_dir_all(claude.parent().unwrap()).unwrap();
    fs::write(&claude, claude_record("old", 1_700_000_000_000, 50)).unwrap();
    grok_sum(&grok, 1_700_000_000_000, 100);
    let (mut child, rpc, _inbox) = start(root.path()).await;
    stats(&rpc, "claude").await;
    stats(&rpc, "grok").await;
    fs::remove_file(claude).unwrap();
    fs::remove_file(grok).unwrap();
    let claude_before = stats(&rpc, "claude").await;
    let grok_before = stats(&rpc, "grok").await;
    let db = rusqlite::Connection::open(root.path().join("state/usage-ledger.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER interrupt_batch BEFORE UPDATE OF policy ON policies
        WHEN OLD.agent=2 BEGIN SELECT RAISE(ABORT,'injected write failure'); END;",
    )
    .unwrap();
    let error = rpc
        .call("usageStats.reset", json!({"mode":"from_now"}))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        synchord_protocol::RpcTransportError::Remote { code: -32603, .. }
    ));
    assert_eq!(stats(&rpc, "claude").await, claude_before);
    assert_eq!(stats(&rpc, "grok").await, grok_before);
    stop(&mut child, &rpc).await;
}
