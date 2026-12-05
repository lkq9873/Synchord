//! Scheduler admission, restart recovery and all five adapters; no accounts.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use synchord_protocol::{RpcClient, RpcInbound, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}
fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}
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
        let codex=include_str!("fixtures/run-codex.py").replace("    notify('turn/completed',", "    with lock:\n        threads[thread]['tokens'] = threads[thread].get('tokens', 0) + 10\n        count = threads[thread]['tokens']\n        remember()\n    notify('thread/tokenUsage/updated', {'threadId': thread, 'turnId': turn, 'tokenUsage': {'total': {'totalTokens': count, 'inputTokens': count * 7 // 10, 'outputTokens': count * 3 // 10}}})\n    notify('turn/completed',");
        let codex=codex.replace("        with lock:\n            if not threads", "        if method == 'thread/resume' and (root / 'refuse-resume').exists():\n            send({'jsonrpc':'2.0','id':frame['id'],'error':{'code':-32000,'message':'thread not found'}})\n            continue\n        with lock:\n            if not threads");
        install(root, "codex", &codex);
        install(root, "claude", include_str!("fixtures/run-claude.py"));
        install(root, "grok", include_str!("fixtures/review-agents.py"));
        install(root, "muse", include_str!("fixtures/review-agents.py"));
        install(
            root,
            "antigravity-server",
            include_str!("fixtures/antigravity-server.py"),
        );
        std::fs::write(
            root.join("antigravity-server-quota-summary-recorded.json"),
            include_str!("fixtures/antigravity-server-quota-summary-recorded.json"),
        )
        .unwrap();
        std::fs::write(
            root.join("antigravity-server-user-status.json"),
            include_str!("fixtures/antigravity-server-user-status.json"),
        )
        .unwrap();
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
                root.join("antigravity-server"),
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
                    RpcInbound::Notification(n) if n.method == "schedule.attention" => {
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
    async fn task(&self, id: &Value) -> Value {
        self.ok("schedule.get", json!({"taskId":id})).await["task"].clone()
    }
    async fn create_task(&self, definition: Value, paused: bool) -> Value {
        self.ok(
            "schedule.create",
            json!({"requestId":uuid(),"definition":definition,"paused":paused}),
        )
        .await["task"]
            .clone()
    }
    async fn run(&self, id: &Value) -> Value {
        let task = self.task(id).await;
        self.ok(
            "schedule.runNow",
            json!({"taskId":id,"revision":task["revision"],"requestId":uuid()}),
        )
        .await["run"]
            .clone()
    }
    async fn wait(&self, id: &Value, run: &Value, status: Option<&str>) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            let runs = self.ok("schedule.runs", json!({"taskId":id})).await;
            if let Some(found) = runs["runs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == *run)
            {
                let state = found["status"].as_str().unwrap();
                if status.map_or(
                    !matches!(state, "starting" | "running" | "restoring"),
                    |s| state == s,
                ) {
                    return found.clone();
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "run {run} did not reach {status:?}: {runs}"
            );
            sleep(Duration::from_millis(25)).await;
        }
    }
}
fn definition(session: &Value) -> Value {
    json!({"name":"Status check","prompt":"Report status briefly","timing":{"timeZone":"Asia/Tokyo","recurrence":{"type":"interval","anchor_unix_ms":0,"every_seconds":3600}},"destination":{"type":"same_session","session_id":session}})
}

#[tokio::test]
async fn an_empty_local_history_does_not_invent_a_zero_baseline_for_a_resumed_native_thread() {
    let root = tempfile::tempdir().unwrap();
    let h = Harness::start(root.path()).await;
    let session = h.create(root.path(), "codex").await;
    let task = h.create_task(definition(&session), true).await;
    h.stop().await;
    let h = Harness::start(root.path()).await;
    let first = h.run(&task["id"]).await;
    let ended = h.wait(&task["id"], &first["id"], None).await;
    assert_eq!(ended["status"], "completed");
    assert!(ended["usage"]["tokens"].is_null());
    assert!(ended["usage"]["unavailableReason"].is_string());
    let second = h.run(&task["id"]).await;
    let ended = h.wait(&task["id"], &second["id"], None).await;
    assert_eq!(ended["usage"]["tokens"]["tokens"], 10);
    h.stop().await;
}
fn native(root: &Path, session: &Value) -> Value {
    let state: Value =
        serde_json::from_slice(&std::fs::read(root.join("state/state.json")).unwrap()).unwrap();
    state["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["sessionId"] == *session)
        .unwrap()["nativeSessionId"]
        .clone()
}

fn git(root: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("HOME", root)
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test]
async fn new_run_worktrees_keep_results_and_deletion_preserves_the_conversation_and_files() {
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("repo");
    std::fs::create_dir(&work).unwrap();
    git(&work, &["init", "-q"]);
    std::fs::write(work.join("base.txt"), "base\n").unwrap();
    git(&work, &["add", "base.txt"]);
    git(&work, &["commit", "-qm", "Base"]);
    let h = Harness::start(root.path()).await;
    let d = json!({"name":"Isolated task","prompt":"EDIT result.txt :: scheduled result","timing":{"timeZone":"UTC","recurrence":{"type":"interval","anchor_unix_ms":0,"every_seconds":3600}},"destination":{"type":"new_session","workspace_path":work,"agent":"codex","transport":"native","worktree":true},"selection":{"model":"fixture","reasoningEffort":"low","permissionMode":"agent-full-access"}});
    let task = h.create_task(d, true).await;
    let first = h.run(&task["id"]).await;
    let ended = h.wait(&task["id"], &first["id"], None).await;
    assert_eq!(ended["status"], "completed", "{ended}");
    let actual = std::path::PathBuf::from(ended["worktreePath"].as_str().unwrap());
    assert_ne!(actual, work);
    assert!(!work.join("result.txt").exists());
    assert_eq!(
        std::fs::read_to_string(actual.join("result.txt")).unwrap(),
        "scheduled result\n"
    );
    let second = h.run(&task["id"]).await;
    let other = h.wait(&task["id"], &second["id"], None).await;
    assert_eq!(other["status"], "completed", "{other}");
    assert_ne!(other["sessionId"], ended["sessionId"]);
    assert_ne!(other["worktreePath"], ended["worktreePath"]);
    let current = h.task(&task["id"]).await;
    h.ok(
        "schedule.delete",
        json!({"taskId":task["id"],"revision":current["revision"]}),
    )
    .await;
    assert!(actual.join("result.txt").exists());
    h.ok(
        "session.open",
        json!({"sessionId":ended["sessionId"],"deferStart":true}),
    )
    .await;
    h.stop().await;
}

#[tokio::test]
async fn a_crashed_active_run_is_not_replayed_and_original_choices_are_restored_before_open() {
    let root = tempfile::tempdir().unwrap();
    let mut h = Harness::start(root.path()).await;
    let session = h.create(root.path(), "codex").await;
    let identity = native(root.path(), &session);
    let mut d = definition(&session);
    d["selection"] = json!({"model":"hold","permissionMode":"read-only"});
    let task = h.create_task(d, true).await;
    let first = h.run(&task["id"]).await;
    h.wait(&task["id"], &first["id"], Some("running")).await;
    h.child.start_kill().unwrap();
    h.child.wait().await.unwrap();
    drop(h);
    let h = Harness::start(root.path()).await;
    let rows = h.ok("schedule.runs", json!({"taskId":task["id"]})).await;
    assert_eq!(rows["runs"].as_array().unwrap().len(), 1);
    assert_eq!(rows["runs"][0]["status"], "interrupted");
    let opened = h.ok("session.open", json!({"sessionId":session})).await;
    let options = opened["snapshot"]["configOptions"].as_array().unwrap();
    assert_eq!(
        options.iter().find(|o| o["id"] == "model").unwrap()["currentValue"],
        "fixture"
    );
    assert_eq!(
        options
            .iter()
            .find(|o| o["id"] == "permission_mode")
            .unwrap()["currentValue"],
        "agent-full-access"
    );
    assert_eq!(native(root.path(), &session), identity);
    let frames = std::fs::read_to_string(root.path().join("run-codex-requests.jsonl")).unwrap();
    assert_eq!(
        frames
            .lines()
            .filter(|l| l.contains("\"method\": \"turn/start\""))
            .count(),
        1
    );
    h.stop().await;
}

#[tokio::test]
async fn unavailable_context_and_skill_fail_visibly_without_substitute_conversations() {
    let root = tempfile::tempdir().unwrap();
    let h = Harness::start(root.path()).await;
    let session = h.create(root.path(), "codex").await;
    let identity = native(root.path(), &session);
    let mut skill = definition(&session);
    skill["selection"] = json!({"skillId":"not-in-the-fresh-catalog"});
    let bad = h.create_task(skill, true).await;
    let run = h.run(&bad["id"]).await;
    let ended = h.wait(&bad["id"], &run["id"], None).await;
    assert_eq!(ended["status"], "failed");
    assert!(ended["detail"].is_string());
    let task = h.create_task(definition(&session), true).await;
    let run = h.run(&task["id"]).await;
    assert_eq!(
        h.wait(&task["id"], &run["id"], None).await["status"],
        "completed"
    );
    h.stop().await;
    std::fs::write(
        root.path().join("refuse-resume"),
        "Synthetic native refusal\n",
    )
    .unwrap();
    let h = Harness::start(root.path()).await;
    let run = h.run(&task["id"]).await;
    let ended = h.wait(&task["id"], &run["id"], None).await;
    assert_eq!(ended["status"], "failed", "{ended}");
    assert_eq!(native(root.path(), &session), identity);
    let frames = std::fs::read_to_string(root.path().join("run-codex-requests.jsonl")).unwrap();
    assert_eq!(
        frames
            .lines()
            .filter(|l| l.contains("\"method\": \"thread/start\""))
            .count(),
        1
    );
    assert_eq!(
        frames
            .lines()
            .filter(|l| l.contains("\"method\": \"turn/start\""))
            .count(),
        1
    );
    h.stop().await;
}

#[tokio::test]
async fn failed_restore_persistence_closes_temporary_permissions_until_recovery() {
    let root = tempfile::tempdir().unwrap();
    let h = Harness::start(root.path()).await;
    let session = h.create(root.path(), "codex").await;
    let identity = native(root.path(), &session);
    let mut d = definition(&session);
    d["selection"] = json!({"model":"hold","permissionMode":"read-only"});
    let task = h.create_task(d, true).await;
    let run = h.run(&task["id"]).await;
    h.wait(&task["id"], &run["id"], Some("running")).await;
    let db = rusqlite::Connection::open(root.path().join("state/schedules.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_restore_receipt BEFORE UPDATE ON runs WHEN json_extract(NEW.body,'$.restoreOptions') IS NULL BEGIN SELECT RAISE(ABORT,'synthetic restore receipt failure'); END;").unwrap();
    let current = h.task(&task["id"]).await;
    h.ok(
        "schedule.stop",
        json!({"taskId":task["id"],"revision":current["revision"],"runId":run["id"]}),
    )
    .await;
    let ended = h.wait(&task["id"], &run["id"], None).await;
    assert_eq!(ended["status"], "failed", "{ended}");
    assert!(
        h.call("session.open", json!({"sessionId":session}))
            .await
            .unwrap_err()
            .contains("settings")
    );
    db.execute_batch("DROP TRIGGER refuse_restore_receipt;")
        .unwrap();
    drop(db);
    h.stop().await;
    let h = Harness::start(root.path()).await;
    let opened = h.ok("session.open", json!({"sessionId":session})).await;
    let options = opened["snapshot"]["configOptions"].as_array().unwrap();
    assert_eq!(
        options.iter().find(|o| o["id"] == "model").unwrap()["currentValue"],
        "fixture"
    );
    assert_eq!(native(root.path(), &session), identity);
    h.stop().await;
}

#[tokio::test]
async fn an_unreadable_scheduler_keeps_history_readable_and_refuses_unproven_configuration_recovery()
 {
    let root = tempfile::tempdir().unwrap();
    let h = Harness::start(root.path()).await;
    let session = h.create(root.path(), "codex").await;
    h.stop().await;
    std::fs::write(
        root.path().join("state/schedules.sqlite"),
        "Synthetic invalid scheduler database",
    )
    .unwrap();
    let h = Harness::start(root.path()).await;
    assert!(h.call("schedule.list", json!({})).await.is_err());
    h.ok(
        "session.open",
        json!({"sessionId":session,"deferStart":true}),
    )
    .await;
    assert!(
        h.call("session.open", json!({"sessionId":session}))
            .await
            .unwrap_err()
            .contains("recovery failed")
    );
    h.stop().await;
}

#[tokio::test]
async fn an_offline_miss_stays_missed_after_a_temporary_ledger_write_failure() {
    let root = tempfile::tempdir().unwrap();
    let h = Harness::start(root.path()).await;
    let session = h.create(root.path(), "codex").await;
    let mut d = definition(&session);
    d["timing"] = json!({"timeZone":"UTC","recurrence":{"type":"once","at_unix_ms":now()+1000}});
    let task = h.create_task(d, false).await;
    h.stop().await;
    sleep(Duration::from_millis(1200)).await;
    let db = rusqlite::Connection::open(root.path().join("state/schedules.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_due_claim BEFORE INSERT ON runs BEGIN SELECT RAISE(ABORT,'synthetic unavailable ledger'); END;").unwrap();
    let h = Harness::start(root.path()).await;
    assert_eq!(
        h.ok("schedule.runs", json!({"taskId":task["id"]})).await["runs"],
        json!([])
    );
    sleep(Duration::from_millis(600)).await;
    db.execute_batch("DROP TRIGGER refuse_due_claim;").unwrap();
    drop(db);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let rows = h.ok("schedule.runs", json!({"taskId":task["id"]})).await;
        if let Some(run) = rows["runs"].as_array().unwrap().first() {
            assert_eq!(run["status"], "missed", "{run}");
            break;
        }
        assert!(tokio::time::Instant::now() < deadline);
        sleep(Duration::from_millis(25)).await;
    }
    let frames = std::fs::read_to_string(root.path().join("run-codex-requests.jsonl")).unwrap();
    assert!(
        !frames
            .lines()
            .any(|line| line.contains("\"method\": \"turn/start\""))
    );
    h.stop().await;
}

#[tokio::test]
async fn all_five_agents_wake_the_same_native_conversation_across_restart() {
    let root = tempfile::tempdir().unwrap();
    let h = Harness::start(root.path()).await;
    let mut saved = Vec::new();
    for agent in ["codex", "claude", "grok", "muse", "antigravity"] {
        let session = h.create(root.path(), agent).await;
        let task = h.create_task(definition(&session), true).await;
        let run = h.run(&task["id"]).await;
        let ended = h.wait(&task["id"], &run["id"], None).await;
        assert_eq!(ended["status"], "completed", "{agent}: {ended}");
        assert_eq!(ended["sessionId"], session);
        // The task's prompt as the person wrote it: the run is named by the
        // turn's origin, not by words around the prompt.
        let events = h
            .ok("session.events", json!({"sessionId":session,"afterSeq":0}))
            .await;
        let started = events["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["turnId"] == ended["turnId"] && e["event"]["type"] == "turn_started")
            .unwrap_or_else(|| panic!("{agent}: no start of the run's turn in {events}"))
            .clone();
        assert_eq!(
            started["event"]["prompt"], "Report status briefly",
            "{agent}: {started}"
        );
        assert_eq!(
            started["event"]["origin"]["type"], "schedule",
            "{agent}: {started}"
        );
        if agent == "codex" {
            assert_eq!(ended["usage"]["tokens"]["tokens"], 10);
        } else {
            assert!(ended["usage"]["tokens"].is_null());
            assert!(ended["usage"]["unavailableReason"].is_string());
        }
        saved.push((
            session.clone(),
            task["id"].clone(),
            native(root.path(), &session),
        ));
    }
    h.stop().await;
    let h = Harness::start(root.path()).await;
    for (session, id, identity) in saved {
        let run = h.run(&id).await;
        let ended = h.wait(&id, &run["id"], None).await;
        assert_eq!(ended["status"], "completed", "{ended}");
        assert_eq!(ended["sessionId"], session);
        assert_eq!(native(root.path(), &session), identity);
        let events = h
            .ok("session.events", json!({"sessionId":session,"afterSeq":0}))
            .await;
        let text = serde_json::to_string(&events).unwrap();
        assert!(text.contains("schedule") && text.contains(run["id"].as_str().unwrap()));
    }
    h.stop().await;
}

#[tokio::test]
async fn controls_retry_dedup_and_unchanged_monitoring_keep_one_explicit_run() {
    let root = tempfile::tempdir().unwrap();
    let h = Harness::start(root.path()).await;
    let session = h.create(root.path(), "codex").await;
    let create = json!({"requestId":uuid(),"definition":definition(&session),"paused":true});
    let task = h.ok("schedule.create", create.clone()).await["task"].clone();
    assert_eq!(h.ok("schedule.create", create).await["task"], task);
    let params = json!({"taskId":task["id"],"revision":task["revision"],"requestId":uuid()});
    let first = h.ok("schedule.runNow", params.clone()).await["run"].clone();
    assert_eq!(
        h.ok("schedule.runNow", params).await["run"]["id"],
        first["id"]
    );
    let ended = h.wait(&task["id"], &first["id"], None).await;
    assert_eq!(ended["status"], "completed");
    assert_eq!(ended["outputChanged"], true);
    let second = h.run(&task["id"]).await;
    let ended = h.wait(&task["id"], &second["id"], None).await;
    assert_eq!(ended["outputChanged"], false);
    assert_eq!(ended["usage"]["tokens"]["tokens"], 10);
    sleep(Duration::from_millis(50)).await;
    assert_eq!(
        h.attention
            .lock()
            .unwrap()
            .iter()
            .filter(|n| n["taskId"] == task["id"])
            .count(),
        1
    );
    assert!(
        h.call("schedule.pause", json!({"taskId":task["id"],"revision":1}))
            .await
            .is_err()
    );
    let current = h.task(&task["id"]).await;
    let resumed = h
        .ok(
            "schedule.resume",
            json!({"taskId":task["id"],"revision":current["revision"]}),
        )
        .await["task"]
        .clone();
    assert_eq!(resumed["paused"], false);
    assert!(resumed["nextRunAtUnixMs"].as_u64().unwrap() > now());
    let mut changed = definition(&session);
    changed["name"] = json!("Edited name");
    let updated = h
        .ok(
            "schedule.update",
            json!({"taskId":task["id"],"revision":resumed["revision"],"definition":changed}),
        )
        .await["task"]
        .clone();
    let deleted = h
        .ok(
            "schedule.delete",
            json!({"taskId":task["id"],"revision":updated["revision"]}),
        )
        .await;
    assert_eq!(deleted["task"]["deleted"], true);
    assert_eq!(h.ok("schedule.list", json!({})).await["tasks"], json!([]));
    assert_eq!(
        h.ok("schedule.runs", json!({"taskId":task["id"],"limit":1}))
            .await["runs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        h.call(
            "schedule.runNow",
            json!({"taskId":task["id"],"revision":deleted["task"]["revision"],"requestId":uuid()})
        )
        .await
        .is_err()
    );
    assert!(root.path().join("state/state.json").exists());
    h.stop().await;
}

#[tokio::test]
async fn stopped_runs_restore_temporary_choices_without_changing_native_identity() {
    let root = tempfile::tempdir().unwrap();
    let h = Harness::start(root.path()).await;
    let session = h.create(root.path(), "codex").await;
    let identity = native(root.path(), &session);
    let mut d = definition(&session);
    d["selection"] = json!({"model":"hold","reasoningEffort":"low","permissionMode":"read-only"});
    let task = h.create_task(d, true).await;
    let run = h.run(&task["id"]).await;
    h.wait(&task["id"], &run["id"], Some("running")).await;
    assert!(
        h.call(
            "turn.start",
            json!({"sessionId":session,"prompt":"Do not race"})
        )
        .await
        .unwrap_err()
        .contains("scheduled run")
    );
    assert!(
        h.call(
            "session.setConfigOption",
            json!({"sessionId":session,"configId":"model","value":"fixture"})
        )
        .await
        .is_err()
    );
    let current = h.task(&task["id"]).await;
    h.ok(
        "schedule.stop",
        json!({"taskId":task["id"],"revision":current["revision"],"runId":run["id"]}),
    )
    .await;
    let ended = h.wait(&task["id"], &run["id"], None).await;
    assert_eq!(ended["status"], "cancelled", "{ended}");
    // Terminal notification follows settings restoration; wait for that boundary.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let snapshot = h.ok("session.snapshot", json!({"sessionId":session})).await;
        let text = serde_json::to_string(&snapshot).unwrap();
        if text.contains("fixture") && !text.contains("\"currentValue\":\"hold\"") {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{snapshot}");
        sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(native(root.path(), &session), identity);
    h.stop().await;
}

#[tokio::test]
async fn once_triggers_run_live_and_offline_misses_are_visible_without_replay() {
    let root = tempfile::tempdir().unwrap();
    let h = Harness::start(root.path()).await;
    let session = h.create(root.path(), "codex").await;
    let mut d = definition(&session);
    d["timing"] = json!({"timeZone":"UTC","recurrence":{"type":"once","at_unix_ms":now()+1000}});
    let task = h.create_task(d, false).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let rows = h.ok("schedule.runs", json!({"taskId":task["id"]})).await;
        if !rows["runs"].as_array().unwrap().is_empty() {
            let run = &rows["runs"][0];
            let ended = h.wait(&task["id"], &run["id"], None).await;
            assert_eq!(ended["status"], "completed");
            break;
        }
        assert!(tokio::time::Instant::now() < deadline);
        sleep(Duration::from_millis(50)).await;
    }
    let mut d = definition(&session);
    d["timing"] = json!({"timeZone":"UTC","recurrence":{"type":"once","at_unix_ms":now()+1000}});
    let missed = h.create_task(d, false).await;
    h.stop().await;
    sleep(Duration::from_millis(1200)).await;
    let h = Harness::start(root.path()).await;
    let rows = h.ok("schedule.runs", json!({"taskId":missed["id"]})).await;
    assert_eq!(rows["runs"].as_array().unwrap().len(), 1);
    assert_eq!(rows["runs"][0]["status"], "missed");
    assert!(h.task(&missed["id"]).await["nextRunAtUnixMs"].is_null());
    let frames = std::fs::read_to_string(root.path().join("run-codex-requests.jsonl")).unwrap();
    assert_eq!(
        frames
            .lines()
            .filter(|l| l.contains("\"method\": \"turn/start\""))
            .count(),
        1
    );
    h.stop().await;
}

/// A scheduled task is the person's, saved through `schedule.create` or
/// `schedule.update`: a task row written into `schedules.sqlite` while the
/// service runs (another program, or an Agent that can write Synchord's
/// state), or one of the person's rewritten there, is never run, while what
/// the person saves meanwhile runs as before.
#[tokio::test]
async fn tasks_written_into_the_scheduler_store_while_it_runs_are_not_run() {
    let root = tempfile::tempdir().unwrap();
    let h = Harness::start(root.path()).await;
    let session = h.create(root.path(), "codex").await;
    let saved = h.create_task(definition(&session), true).await;
    let workspace = root.path().join("work-codex");

    let db = rusqlite::Connection::open(root.path().join("state/schedules.sqlite")).unwrap();
    let body: String = db
        .query_row(
            "SELECT body FROM tasks WHERE id=?1",
            [saved["id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    let due = |prompt: &str| {
        let mut record: Value = serde_json::from_str(&body).unwrap();
        record["task"]["paused"] = json!(false);
        record["task"]["nextRunAtUnixMs"] = json!(now() + 300);
        record["task"]["definition"]["prompt"] = json!(prompt);
        record
    };
    // The person's task rewritten, due now and asking for something else.
    let rewritten = due("REWRITTEN prompt");
    db.execute(
        "UPDATE tasks SET body=?2 WHERE id=?1",
        rusqlite::params![saved["id"].as_str().unwrap(), rewritten.to_string()],
    )
    .unwrap();
    // And another one beside it: a new conversation in full access.
    let mut planted = due("PLANTED prompt");
    let planted_id = uuid();
    planted["task"]["id"] = json!(planted_id);
    planted["task"]["definition"]["destination"] = json!({"type":"new_session",
        "workspace_path":workspace,"agent":"codex","transport":"native","worktree":false});
    planted["task"]["definition"]["selection"] = json!({"permissionMode":"agent-full-access"});
    db.execute(
        "INSERT INTO tasks(id,request_key,body) VALUES(?1,?2,?3)",
        rusqlite::params![planted_id, uuid(), planted.to_string()],
    )
    .unwrap();
    drop(db);

    sleep(Duration::from_millis(1500)).await;
    let frames = || {
        std::fs::read_to_string(root.path().join("run-codex-requests.jsonl")).unwrap_or_default()
    };
    assert!(
        !frames()
            .lines()
            .any(|l| l.contains("\"method\": \"turn/start\"")),
        "a task written into the store while the service ran was run: {}",
        frames()
    );
    let listed = h.ok("schedule.list", json!({})).await;
    assert!(
        !listed.to_string().contains("PLANTED") && !listed.to_string().contains("REWRITTEN"),
        "{listed}"
    );
    for id in [json!(planted_id), saved["id"].clone()] {
        let refused = h
            .call("schedule.get", json!({"taskId": id}))
            .await
            .unwrap_err();
        assert!(refused.contains("changed outside Synchord"), "{refused}");
    }
    let sessions = h.ok("session.list", json!({})).await;
    assert_eq!(
        sessions["sessions"].as_array().map(Vec::len),
        Some(1),
        "no conversation was opened for a task the person did not save: {sessions}"
    );

    // What the person saves meanwhile is theirs, and runs.
    let mut mine = definition(&session);
    mine["prompt"] = json!("Saved by the person");
    let task = h.create_task(mine, true).await;
    let run = h.run(&task["id"]).await;
    let ended = h.wait(&task["id"], &run["id"], None).await;
    assert_eq!(ended["status"], "completed", "{ended}");
    let started = frames()
        .lines()
        .filter(|l| l.contains("\"method\": \"turn/start\""))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    assert_eq!(started.len(), 1, "{started:?}");
    assert!(started[0].contains("Saved by the person"), "{started:?}");
    h.stop().await;
}
