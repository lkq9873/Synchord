//! Nothing Codex starts outlives what it was started for. `codex` is an npm
//! launcher whose native app-server inherits its stdio; killing the launcher
//! alone left the app-server running until agentd exited -- two on the user's
//! machine after one connect, about 150 MB each. The stand-in launcher
//! (`fixtures/codex-launcher.py`) starts its "native" process the same way and
//! records its id. No credentials, network or model.
#![cfg(target_os = "linux")]
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

struct Harness {
    root: tempfile::TempDir,
    rpc: RpcClient,
    agentd: Child,
}

impl Harness {
    /// agentd with the stand-in launcher as Codex. The app-server it starts
    /// is the script `native` writes, given the directory holding
    /// `codex-subagents.py`, the simulator; or, without one, the launcher's
    /// own small app-server.
    async fn start(native: Option<fn(&Path) -> String>) -> Self {
        let root = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            let path = root.path().join(name);
            std::fs::write(&path, text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        write("codex", include_str!("fixtures/codex-launcher.py"));
        write(
            "codex-subagents.py",
            include_str!("fixtures/codex-subagents.py"),
        );
        if let Some(native) = native {
            write("codex-native", &native(root.path()));
        }
        std::fs::create_dir(root.path().join("workspace")).unwrap();
        let mut agentd = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CODEX_PATH", root.path().join("codex"))
            // Only Codex is found; the other Agents are not looked for.
            .env("SYNCHORD_GROK_PATH", "/nonexistent/grok")
            .env("SYNCHORD_MUSE_PATH", "/nonexistent/muse")
            .env("SYNCHORD_CLAUDE_PATH", "/nonexistent/claude")
            .env("SYNCHORD_ANTIGRAVITY_PATH", "/nonexistent/agy")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(agentd.stdout.take().unwrap(), agentd.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        Self { root, rpc, agentd }
    }

    async fn create(&self) -> Value {
        let created = self
            .call(
                "session.create",
                json!({
                    "agent": "codex",
                    "workspacePath": self.root.path().join("workspace"),
                    "transport": "native"
                }),
            )
            .await;
        created["snapshot"]["sessionId"].clone()
    }

    /// What the app-servers were asked, in order.
    fn requests(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .map(|line| line["request"].clone())
            .collect()
    }

    fn asked(&self, method: &str, thread: &str) -> bool {
        self.requests()
            .iter()
            .any(|request| request["method"] == method && request["params"]["threadId"] == thread)
    }

    /// The app-servers running now.
    fn running(&self) -> Vec<u32> {
        self.natives()
            .into_iter()
            .filter(|pid| running(*pid))
            .collect()
    }

    async fn runtime(&self, session: &Value) -> Value {
        self.call("session.snapshot", json!({"sessionId": session}))
            .await["runtime"]
            .clone()
    }

    async fn wait_ready(&self, session: &Value) {
        timeout(Duration::from_secs(5), async {
            while self.runtime(session).await != "ready" {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    async fn call(&self, method: &str, params: Value) -> Value {
        timeout(Duration::from_secs(30), self.rpc.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} timed out"))
            .unwrap_or_else(|error| panic!("{method}: {error}"))
    }

    /// The app-servers started so far.
    fn natives(&self) -> Vec<u32> {
        std::fs::read_to_string(self.root.path().join("native.pids"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.trim().parse().ok())
            .collect()
    }

    /// The app-servers still running after `within`, stopped after being
    /// counted so that a failure does not leave them behind.
    async fn left_running(&self, within: Duration) -> Vec<u32> {
        let deadline = Instant::now() + within;
        loop {
            let running: Vec<u32> = self
                .natives()
                .into_iter()
                .filter(|pid| running(*pid))
                .collect();
            if running.is_empty() || Instant::now() >= deadline {
                for pid in &running {
                    let _ = Command::new("kill")
                        .args(["-9", &pid.to_string()])
                        .status()
                        .await;
                }
                return running;
            }
            sleep(Duration::from_millis(50)).await;
        }
    }

    async fn stop(mut self) {
        let _ = timeout(
            Duration::from_secs(5),
            self.rpc.call("agentd.shutdown", json!({})),
        )
        .await;
        let _ = timeout(Duration::from_secs(5), self.agentd.wait()).await;
    }
}

/// Whether `pid` still runs; a zombie waits only to be reaped.
fn running(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .is_some_and(|state| !matches!(state, "Z" | "X"))
    })
}

/// The simulator as the app-server: it exits when its input ends.
fn simulator(root: &Path) -> String {
    format!(
        "#!/bin/sh\nexec /usr/bin/python3 '{}' \"$@\"\n",
        root.join("codex-subagents.py").display()
    )
}

/// The simulator, and then a wait, so the app-server outlives its input.
fn outliving_its_input(root: &Path) -> String {
    format!(
        "#!/bin/sh\n/usr/bin/python3 '{}' \"$@\"\nsleep 600\n",
        root.join("codex-subagents.py").display()
    )
}

/// The simulator as a new Codex process resumes a thread: with the configured
/// sandbox, not the one the thread's turns ran in.
fn forgetting_the_sandbox(root: &Path) -> String {
    format!(
        "#!/bin/sh\nRESUME_SANDBOX=workspaceWrite exec /usr/bin/python3 '{}' \"$@\"\n",
        root.join("codex-subagents.py").display()
    )
}

fn speed_catalog(root: &Path) -> String {
    format!(
        "#!/bin/sh\nSPEED_CATALOG=1 exec /usr/bin/python3 '{}' \"$@\"\n",
        root.join("codex-subagents.py").display()
    )
}

fn session_folders(root: &Path) -> String {
    format!(
        "#!/bin/sh\nSESSION_FOLDERS=1 exec /usr/bin/python3 '{}' \"$@\"\n",
        root.join("codex-subagents.py").display()
    )
}

/// An app-server whose account holds one rate-limit reset, as 0.160.0 reports
/// it, and which records what it is asked to consume.
fn holding_a_reset(_root: &Path) -> String {
    r#"#!/usr/bin/python3
import json, os, sys
if "--version" in sys.argv[1:]:
    print("codex-cli 0.160.0-fixture"); sys.exit(0)
if "login" in sys.argv[1:]:
    print("Logged in using ChatGPT"); sys.exit(0)
for line in sys.stdin:
    q = json.loads(line)
    if "id" not in q or "method" not in q:
        continue
    m = q["method"]
    if m == "account/rateLimits/read":
        r = {"rateLimits": {"planType": "plus", "primary": {"usedPercent": 100, "windowDurationMins": 300}},
             "rateLimitResetCredits": {"availableCount": 1, "credits": [
                 {"id": "RateLimitResetCredit_fixture", "resetType": "codexRateLimits", "status": "available",
                  "grantedAt": 1791411457, "expiresAt": 1794003457, "title": "Full reset (Weekly + 5 hr)", "description": None}]}}
    elif m == "account/rateLimitResetCredit/consume":
        with open(os.path.join(os.environ["HOME"], "resets.jsonl"), "a") as log:
            log.write(json.dumps(q.get("params")) + "\n")
        r = {"outcome": "reset"}
    elif m == "model/list":
        r = {"data": [{"model": "gpt-fixture", "displayName": "GPT Fixture", "isDefault": True,
                       "supportedReasoningEfforts": [{"reasoningEffort": "low"}], "defaultReasoningEffort": "low"}]}
    else:
        r = {"userAgent": "fixture"} if m == "initialize" else {}
    print(json.dumps({"jsonrpc": "2.0", "id": q["id"], "result": r}), flush=True)
"#
    .to_owned()
}

/// Open a Codex conversation, then close it: its app-server is gone once
/// `session.close` answers, not when agentd exits.
async fn open_and_close(harness: &Harness) {
    let created = harness
        .call(
            "session.create",
            json!({
                "agent": "codex",
                "workspacePath": harness.root.path().join("workspace"),
                "transport": "native"
            }),
        )
        .await;
    let session = created["snapshot"]["sessionId"].clone();
    // The version query goes through the launcher too.
    let started: Vec<u32> = harness
        .natives()
        .into_iter()
        .filter(|pid| running(*pid))
        .collect();
    assert_eq!(started.len(), 1, "the conversation's own app-server runs");
    let closed = harness
        .call("session.close", json!({"sessionId": session}))
        .await;
    assert_eq!(closed["closed"], true);
}

/// Its input ends and it exits on its own, before `session.close` answers.
#[tokio::test]
async fn a_closed_codex_conversation_leaves_no_app_server() {
    let harness = Harness::start(Some(simulator)).await;
    open_and_close(&harness).await;
    let left = harness.left_running(Duration::ZERO).await;
    assert!(left.is_empty(), "still running after close: {left:?}");
    harness.stop().await;
}

/// An app-server that does not exit when its input ends is killed with its
/// group, and so is what it started.
#[tokio::test]
async fn an_app_server_that_outlives_its_input_is_killed_on_close() {
    let harness = Harness::start(Some(outliving_its_input)).await;
    let began = Instant::now();
    open_and_close(&harness).await;
    let left = harness.left_running(Duration::from_secs(2)).await;
    assert!(left.is_empty(), "still running after close: {left:?}");
    assert!(
        began.elapsed() < Duration::from_secs(15),
        "closing waited {:?}",
        began.elapsed()
    );
    harness.stop().await;
}

/// Discovery's catalog, the allowance read and the CLI history listing each
/// start an app-server of their own; none is left once they answer.
#[tokio::test]
async fn reading_codex_leaves_no_app_server() {
    let harness = Harness::start(None).await;
    let listed = harness.call("agent.list", json!({})).await;
    let codex = listed["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["id"] == "codex")
        .cloned()
        .unwrap();
    assert_eq!(codex["available"], true, "{codex:#}");
    harness
        .call("agent.health", json!({"agents": ["codex"]}))
        .await;
    harness
        .call("nativeHistory.list", json!({"agent": "codex"}))
        .await;
    assert!(
        harness.natives().len() >= 3,
        "catalog, allowance and history each started one: {:?}",
        harness.natives()
    );
    let left = harness.left_running(Duration::from_secs(5)).await;
    assert!(left.is_empty(), "still running: {left:?}");
    harness.stop().await;
}

/// Codex conversations share one app-server, as Codex's desktop runs one: a second conversation starts none, is
/// a thread of its own there, keeps working when the first closes, and the
/// last one to close ends the app-server.
#[tokio::test]
async fn codex_conversations_share_one_app_server() {
    let harness = Harness::start(Some(simulator)).await;
    let first = harness.create().await;
    let second = harness.create().await;
    assert_eq!(harness.running().len(), 1, "one app-server for both");
    let started = harness
        .requests()
        .iter()
        .filter(|request| request["method"] == "thread/start")
        .count();
    assert_eq!(started, 2, "a thread each");
    harness
        .call("session.close", json!({"sessionId": first}))
        .await;
    assert_eq!(harness.running().len(), 1, "kept for the other");
    harness
        .call(
            "turn.start",
            json!({"sessionId": second, "prompt": "count"}),
        )
        .await;
    let deadline = Instant::now() + Duration::from_secs(10);
    while harness.runtime(&second).await != "ready" {
        assert!(Instant::now() < deadline, "the turn did not finish");
        sleep(Duration::from_millis(50)).await;
    }
    harness
        .call("session.close", json!({"sessionId": second}))
        .await;
    let left = harness.left_running(Duration::from_secs(5)).await;
    assert!(left.is_empty(), "the last one ended it: {left:?}");
    harness.stop().await;
}

/// Closing a conversation stops its own work on the shared app-server, as
/// ending its own process did -- its running turn, its background terminals
/// -- and lets go of its thread; the other's work is untouched.
#[tokio::test]
async fn closing_a_conversation_stops_only_its_own_work() {
    let harness = Harness::start(Some(simulator)).await;
    let first = harness.create().await;
    let second = harness.create().await;
    harness
        .call("turn.start", json!({"sessionId": first, "prompt": "hold"}))
        .await;
    let deadline = Instant::now() + Duration::from_secs(10);
    while harness.runtime(&first).await != "running" {
        assert!(Instant::now() < deadline, "the turn did not start");
        sleep(Duration::from_millis(50)).await;
    }
    harness
        .call("session.close", json!({"sessionId": first}))
        .await;
    for method in [
        "turn/interrupt",
        "thread/backgroundTerminals/clean",
        "thread/unsubscribe",
    ] {
        assert!(
            harness.asked(method, "parent-thread"),
            "{method} for the closed one"
        );
        assert!(
            !harness.asked(method, "parent-thread-2"),
            "{method} for the other"
        );
    }
    assert_eq!(harness.running().len(), 1);
    harness
        .call("session.close", json!({"sessionId": second}))
        .await;
    let left = harness.left_running(Duration::from_secs(5)).await;
    assert!(left.is_empty(), "still running: {left:?}");
    harness.stop().await;
}

/// When the shared app-server dies, every conversation on it hears that its
/// Agent exited; opening them again starts one new app-server, where each
/// resumes its own thread.
#[tokio::test]
async fn a_crash_ends_every_conversation_and_each_resumes_on_a_new_app_server() {
    let harness = Harness::start(Some(simulator)).await;
    let first = harness.create().await;
    let second = harness.create().await;
    let crashed = harness.running();
    assert_eq!(crashed.len(), 1);
    let _ = Command::new("kill")
        .args(["-9", &crashed[0].to_string()])
        .status()
        .await;
    let deadline = Instant::now() + Duration::from_secs(10);
    for session in [&first, &second] {
        while harness.runtime(session).await != "exited" {
            assert!(
                Instant::now() < deadline,
                "{session} did not hear it exited"
            );
            sleep(Duration::from_millis(50)).await;
        }
    }
    for session in [&first, &second] {
        harness
            .call("session.open", json!({"sessionId": session}))
            .await;
    }
    let running = harness.running();
    assert_eq!(running.len(), 1, "one new app-server");
    assert_ne!(running[0], crashed[0]);
    for thread in ["parent-thread", "parent-thread-2"] {
        assert!(harness.asked("thread/resume", thread), "{thread} resumed");
    }
    for session in [&first, &second] {
        harness
            .call("session.close", json!({"sessionId": session}))
            .await;
    }
    let left = harness.left_running(Duration::from_secs(5)).await;
    assert!(left.is_empty(), "still running: {left:?}");
    harness.stop().await;
}

/// What a conversation shows for one of its settings.
fn setting<'a>(snapshot: &'a Value, id: &str) -> &'a Value {
    snapshot["configOptions"]
        .as_array()
        .and_then(|options| options.iter().find(|option| option["id"] == id))
        .unwrap_or_else(|| panic!("no {id} in {snapshot}"))
}

/// A conversation in Full access, reopened on a new app-server, is still in
/// Full access. Codex restores a resumed thread's approval policy in a new
/// process but gives it the configured sandbox (measured on 0.160.0), and
/// Synchord took that report for the conversation's mode: the user's ran in a
/// sandbox that asked for nothing, as "Workspace access (CLI)".
#[tokio::test]
async fn a_reopened_conversation_keeps_its_own_permission() {
    let harness = Harness::start(Some(forgetting_the_sandbox)).await;
    let session = harness.create().await;
    let crashed = harness.running();
    let _ = Command::new("kill")
        .args(["-9", &crashed[0].to_string()])
        .status()
        .await;
    let deadline = Instant::now() + Duration::from_secs(10);
    while harness.runtime(&session).await != "exited" {
        assert!(Instant::now() < deadline, "did not hear it exited");
        sleep(Duration::from_millis(50)).await;
    }
    let opened = harness
        .call("session.open", json!({"sessionId": session}))
        .await;
    let permission = setting(&opened["snapshot"], "permission_mode");
    assert_eq!(permission["currentValue"], "agent-full-access");
    let offered: Vec<&str> = permission["choices"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|choice| choice["value"].as_str())
        .collect();
    assert_eq!(offered, ["agent-full-access", "agent", "read-only"]);
    // The resume says the posture, so what Codex does before the next turn
    // runs under it too; and the turn states it again.
    let resumed = harness
        .requests()
        .into_iter()
        .find(|request| request["method"] == "thread/resume")
        .expect("resumed");
    assert_eq!(resumed["params"]["approvalPolicy"], "never");
    assert_eq!(resumed["params"]["approvalsReviewer"], "user");
    assert_eq!(resumed["params"]["sandbox"], "danger-full-access");
    harness
        .call("turn.start", json!({"sessionId": session, "prompt": "go"}))
        .await;
    let turn = harness
        .requests()
        .into_iter()
        .rfind(|request| request["method"] == "turn/start")
        .expect("turn started");
    assert_eq!(turn["params"]["sandboxPolicy"]["type"], "dangerFullAccess");
    assert_eq!(turn["params"]["approvalPolicy"], "never");

    // A narrower choice is kept the same way, and never widened by a reopen.
    let deadline = Instant::now() + Duration::from_secs(10);
    while harness.runtime(&session).await == "running" {
        assert!(Instant::now() < deadline, "the turn did not end");
        sleep(Duration::from_millis(50)).await;
    }
    harness
        .call(
            "session.setConfigOption",
            json!({"sessionId": session, "configId": "permission_mode", "value": "read-only"}),
        )
        .await;
    let running = harness.running();
    let _ = Command::new("kill")
        .args(["-9", &running[0].to_string()])
        .status()
        .await;
    let deadline = Instant::now() + Duration::from_secs(10);
    while harness.runtime(&session).await != "exited" {
        assert!(Instant::now() < deadline, "did not hear it exited");
        sleep(Duration::from_millis(50)).await;
    }
    let opened = harness
        .call("session.open", json!({"sessionId": session}))
        .await;
    assert_eq!(
        setting(&opened["snapshot"], "permission_mode")["currentValue"],
        "read-only"
    );
    let resumed = harness
        .requests()
        .into_iter()
        .rfind(|request| request["method"] == "thread/resume")
        .expect("resumed again");
    assert_eq!(resumed["params"]["approvalPolicy"], "on-request");
    assert_eq!(resumed["params"]["sandbox"], "workspace-write");
    harness
        .call("session.close", json!({"sessionId": session}))
        .await;
    let left = harness.left_running(Duration::from_secs(5)).await;
    assert!(left.is_empty(), "still running: {left:?}");
    harness.stop().await;
}

/// Say when the account holds a reset of its allowance,
/// and let it be used. The reading names it; the use asks Codex for that one,
/// once, under a key of its own, and passes on what Codex answered. It spends
/// what cannot be given back, so nothing but this request makes the call.
#[tokio::test]
async fn an_allowance_reset_is_read_and_used_only_when_asked() {
    let harness = Harness::start(Some(holding_a_reset)).await;
    let health = harness
        .call("agent.health", json!({"agents": ["codex"]}))
        .await;
    let held = &health["agents"][0]["allowanceResets"];
    assert_eq!(held["available"], 1, "{health:#}");
    assert_eq!(held["resets"][0]["id"], "RateLimitResetCredit_fixture");
    assert_eq!(held["resets"][0]["title"], "Full reset (Weekly + 5 hr)");
    assert_eq!(held["resets"][0]["expiresAtUnixMs"], 1_794_003_457_000u64);
    let asked = || {
        std::fs::read_to_string(harness.root.path().join("resets.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .collect::<Vec<_>>()
    };
    // Reading spends nothing.
    assert!(asked().is_empty());

    let used = harness
        .call(
            "agent.useAllowanceReset",
            json!({"agent": "codex", "resetId": "RateLimitResetCredit_fixture"}),
        )
        .await;
    assert_eq!(used["outcome"], "reset");
    let next = harness
        .call("agent.useAllowanceReset", json!({"agent": "codex"}))
        .await;
    assert_eq!(next["outcome"], "reset");
    let calls = asked();
    assert_eq!(calls.len(), 2, "one call for each request: {calls:?}");
    assert_eq!(calls[0]["creditId"], "RateLimitResetCredit_fixture");
    assert!(calls[1]["creditId"].is_null(), "Codex takes its next");
    let keys: Vec<&str> = calls
        .iter()
        .map(|call| call["idempotencyKey"].as_str().expect("a key"))
        .collect();
    assert!(keys.iter().all(|key| key.len() == 36), "{keys:?}");
    assert_ne!(keys[0], keys[1], "each attempt is its own");

    // No other Agent has such a call, and none is made for it.
    let refused = timeout(
        Duration::from_secs(30),
        harness
            .rpc
            .call("agent.useAllowanceReset", json!({"agent": "grok"})),
    )
    .await
    .expect("answered");
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("cannot be reset from Synchord")
    );
    assert_eq!(asked().len(), 2);
    let left = harness.left_running(Duration::from_secs(5)).await;
    assert!(left.is_empty(), "still running: {left:?}");
    harness.stop().await;
}

#[tokio::test]
async fn project_roots_reach_start_resume_and_workspace_write_turns_without_expanding_old_sessions()
{
    let h = Harness::start(Some(forgetting_the_sandbox)).await;
    let primary = h.root.path().join("workspace");
    let extra = h.root.path().join("extra");
    std::fs::create_dir(&extra).unwrap();
    let project = h
        .call(
            "project.add",
            json!({"workspacePath":primary,"name":"Shared project","folders":[primary,extra]}),
        )
        .await;
    let session=h.call("session.create",json!({"agent":"codex","workspacePath":primary,"transport":"native","permissionMode":"agent"})).await["snapshot"]["sessionId"].clone();
    let start = h
        .requests()
        .into_iter()
        .find(|q| q["method"] == "thread/start")
        .unwrap();
    assert_eq!(
        start["params"]["runtimeWorkspaceRoots"],
        json!([primary, extra])
    );
    let turn = h
        .call("turn.start", json!({"sessionId":session,"prompt":"hold"}))
        .await;
    let asked = h
        .requests()
        .into_iter()
        .find(|q| q["method"] == "turn/start")
        .unwrap();
    assert_eq!(
        asked["params"]["sandboxPolicy"]["writableRoots"],
        json!([extra])
    );
    h.call(
        "turn.cancel",
        json!({"sessionId":session,"turnId":turn["turnId"]}),
    )
    .await;
    h.call("session.close", json!({"sessionId":session})).await;
    h.call(
        "project.update",
        json!({"workspaceRoot":project["project"]["workspaceRoot"],"folders":[primary]}),
    )
    .await;
    h.call("session.open", json!({"sessionId":session})).await;
    let resume = h
        .requests()
        .into_iter()
        .rev()
        .find(|q| q["method"] == "thread/resume")
        .unwrap();
    assert_eq!(
        resume["params"]["runtimeWorkspaceRoots"],
        json!([primary, extra])
    );
    assert_eq!(resume["params"]["excludeTurns"], true);
    h.call("session.close", json!({"sessionId":session})).await;
    h.stop().await;
}

#[tokio::test]
async fn codex_speed_follows_the_model_catalog_and_restores_a_saved_choice() {
    fn fast_mode(options: &Value) -> &Value {
        options
            .as_array()
            .unwrap()
            .iter()
            .find(|option| option["id"] == "fast_mode")
            .unwrap()
    }
    fn choice_values(option: &Value) -> Vec<&str> {
        option["choices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|choice| choice["value"].as_str().unwrap())
            .collect()
    }

    let h = Harness::start(Some(speed_catalog)).await;
    let session = h.create().await;
    let snapshot = h
        .call("session.snapshot", json!({"sessionId": session}))
        .await;
    let option = fast_mode(&snapshot["configOptions"]);
    assert_eq!(choice_values(option), ["off", "on", "ultrafast"]);
    assert_eq!(option["currentValue"], "off");
    // The Fast choice carries the catalog's own words for this model.
    assert_eq!(option["choices"][1]["description"], "Fast speed");
    assert_eq!(
        option["choices"][2]["description"],
        "The catalog describes this tier"
    );
    let set = |config, value| json!({"sessionId": session, "configId": config, "value": value});
    h.call("session.setConfigOption", set("fast_mode", "ultrafast"))
        .await;
    h.call("session.close", json!({"sessionId": session})).await;
    h.call("session.open", json!({"sessionId": session})).await;
    let reopened = h
        .call("session.snapshot", json!({"sessionId": session}))
        .await;
    assert_eq!(
        fast_mode(&reopened["configOptions"])["currentValue"],
        "ultrafast"
    );
    h.call(
        "turn.start",
        json!({"sessionId": session, "prompt": "count"}),
    )
    .await;
    h.wait_ready(&session).await;

    let changed = h
        .call("session.setConfigOption", set("model", "fast-only"))
        .await;
    let option = fast_mode(&changed["configOptions"]);
    assert_eq!(choice_values(option), ["off", "on"]);
    assert_eq!(option["currentValue"], "off");
    assert_eq!(option["choices"][1]["name"], "On");
    assert_eq!(option["choices"][1]["description"], "Fast speed");
    assert_eq!(option["description"], "Fast speed");
    let refused = timeout(
        Duration::from_secs(5),
        h.rpc
            .call("session.setConfigOption", set("fast_mode", "ultrafast")),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert!(refused.to_string().contains("does not offer Ultrafast"));
    h.call("session.setConfigOption", set("fast_mode", "on"))
        .await;
    h.call(
        "turn.start",
        json!({"sessionId": session, "prompt": "count"}),
    )
    .await;
    h.wait_ready(&session).await;

    let changed = h
        .call("session.setConfigOption", set("model", "ultrafast-only"))
        .await;
    let option = fast_mode(&changed["configOptions"]);
    assert_eq!(choice_values(option), ["off", "ultrafast"]);
    assert_eq!(option["currentValue"], "off");
    h.call(
        "turn.start",
        json!({"sessionId": session, "prompt": "count"}),
    )
    .await;
    h.wait_ready(&session).await;
    let turns: Vec<_> = h
        .requests()
        .into_iter()
        .filter(|request| request["method"] == "turn/start")
        .map(|request| request["params"]["serviceTierForTurn"].clone())
        .collect();
    assert_eq!(turns, ["ultrafast", "priority", "default"]);
    h.call("session.close", json!({"sessionId": session})).await;
    h.stop().await;
}

#[tokio::test]
async fn codex_folder_edits_are_live_scoped_and_restore_even_an_empty_list() {
    let h = Harness::start(Some(session_folders)).await;
    let workspace = h.root.path().join("workspace");
    let extra = h.root.path().join("extra");
    std::fs::create_dir(&extra).unwrap();
    std::fs::create_dir(h.root.path().join("ignored")).unwrap();
    let created = h
        .call(
            "session.create",
            json!({
                "workspacePath": workspace, "agent": "codex", "transport": "native",
                "permissionMode": "read-only"
            }),
        )
        .await;
    let session = &created["snapshot"]["sessionId"];
    assert!(
        created["snapshot"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|command| command["name"] == "add-dir"
                && command["action"]["type"] == "add_directory")
    );
    let peer = h.create().await;
    let own = json!({"sessionId": session});
    let added = h
        .call(
            "session.directories.change",
            json!({
                "sessionId": session, "directory": "../extra"
            }),
        )
        .await;
    assert_eq!(added["directories"], json!([extra]));
    assert_eq!(added["running"], true);
    assert_eq!(
        h.call("session.directories.read", json!({"sessionId": peer}))
            .await["directories"],
        json!([])
    );
    let refusal = timeout(
        Duration::from_secs(10),
        h.rpc.call(
            "session.directories.change",
            json!({
                "sessionId": session, "directory": "../ignored"
            }),
        ),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert!(
        refusal
            .to_string()
            .contains("did not confirm the conversation's folders")
    );
    assert_eq!(
        h.call("session.directories.read", own.clone()).await["directories"],
        json!([extra])
    );

    h.call("session.close", own.clone()).await;
    assert_eq!(
        h.call("session.directories.read", own.clone()).await["running"],
        false
    );
    h.call("session.open", own.clone()).await;
    h.call(
        "turn.start",
        json!({"sessionId": session, "prompt": "count"}),
    )
    .await;
    h.wait_ready(session).await;
    let removed = h
        .call(
            "session.directories.change",
            json!({
                "sessionId": session, "directory": extra, "remove": true
            }),
        )
        .await;
    assert_eq!(removed["directories"], json!([]));
    assert_eq!(removed["running"], true);
    h.call("session.close", own.clone()).await;
    h.call("session.open", own.clone()).await;
    h.call(
        "turn.start",
        json!({"sessionId": session, "prompt": "count"}),
    )
    .await;
    h.wait_ready(session).await;

    let calls = h.requests();
    let requests = |method: &str| {
        calls
            .iter()
            .filter(|request| request["method"] == method)
            .map(|request| &request["params"])
            .collect::<Vec<_>>()
    };
    let edits = requests("thread/settings/update");
    let edits: Vec<_> = edits
        .into_iter()
        .filter(|p| p["environments"].is_array())
        .collect();
    assert_eq!(edits.len(), 4, "addition, ignored edit, rollback, removal");
    assert_eq!(
        edits[0]["environments"],
        json!([{
            "environmentId": "local", "cwd": workspace, "runtimeWorkspaceRoots": [workspace, extra]
        }])
    );
    assert_eq!(
        edits[3]["environments"][0]["runtimeWorkspaceRoots"],
        json!([workspace])
    );
    let resumes = requests("thread/resume");
    let turns = requests("turn/start");
    for (i, roots) in [json!([workspace, extra]), json!([workspace])]
        .into_iter()
        .enumerate()
    {
        assert_eq!(resumes[i]["threadId"], "parent-thread");
        assert_eq!(resumes[i]["runtimeWorkspaceRoots"], roots);
        assert_eq!(turns[i]["runtimeWorkspaceRoots"], roots);
        assert_eq!(
            turns[i]["sandboxPolicy"]["writableRoots"],
            if i == 0 { json!([extra]) } else { json!([]) }
        );
    }
    h.call("session.close", own).await;
    h.call("session.close", json!({"sessionId": peer})).await;
    h.stop().await;
}
