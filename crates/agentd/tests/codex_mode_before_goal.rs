//! It states what
//! should hold and fails on `origin/main` 51d7c74b; it goes with the fix.
//!
//! The production service over stdio against the goal stand-in of
//! `codex_goals.rs` (`fixtures/codex-goal.py`), which logs every request the
//! app-server is sent. No model, no account.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

struct Harness {
    root: tempfile::TempDir,
    _child: Child,
    rpc: RpcClient,
    session: Value,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let stand_in = root.path().join("codex");
        std::fs::write(&stand_in, include_str!("fixtures/codex-goal.py")).unwrap();
        std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CODEX_PATH", &stand_in)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (rpc, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        let mut h = Self {
            root,
            _child: child,
            rpc,
            session: Value::Null,
        };
        // No mode named: Full access, every Agent's default.
        let created = h
            .call(
                "session.create",
                json!({"agent":"codex","workspacePath":h.root.path(),"transport":"native"}),
            )
            .await
            .unwrap();
        assert_eq!(
            permission(&created["snapshot"]["configOptions"]),
            "agent-full-access"
        );
        h.session = created["snapshot"]["sessionId"].clone();
        h
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(20), self.rpc.call(method, params))
            .await
            .unwrap()
            .map_err(|error| error.to_string())
    }

    async fn snapshot(&self) -> Value {
        self.call("session.snapshot", json!({"sessionId":self.session}))
            .await
            .unwrap()
    }

    /// Wait until `ready` holds for the live conversation.
    async fn until(&self, what: &str, ready: impl Fn(&Value) -> bool) -> Value {
        let found = timeout(Duration::from_secs(10), async {
            loop {
                let snapshot = self.snapshot().await;
                if ready(&snapshot) {
                    return snapshot;
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        match found {
            Ok(snapshot) => snapshot,
            Err(_) => panic!("{what}: {:#?}", self.snapshot().await),
        }
    }

    /// Every request the app-server has been sent, in order.
    fn requests(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter_map(|entry| entry.get("request").cloned())
            .collect()
    }
}

fn permission(options: &Value) -> Value {
    options
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == "permission_mode")
        .map(|option| option["currentValue"].clone())
        .unwrap()
}

#[tokio::test]
async fn launch_options_report_the_same_tool_restriction_on_start_and_resume() {
    let h = Harness::new().await;
    h.call("session.close", json!({"sessionId":h.session}))
        .await
        .unwrap();
    let read_options = |id: &Value| h.call("session.launchOptions", json!({"sessionId":id}));
    assert_eq!(
        read_options(&h.session).await.unwrap(),
        json!({"toolRestrictions": {}})
    );
    assert!(
        read_options(&json!("unknown-session"))
            .await
            .unwrap_err()
            .contains("session not found")
    );
    let prompt = "Use cached sources.\nCheck their dates.";
    let created = h.call("session.create", json!({
                "agent":"codex", "transport":"native", "workspacePath":h.root.path(), "permissionMode":"read-only",
                "toolRestrictions":{"webSearchMode":"cached"}, "appendSystemPrompt":prompt,
    })).await.unwrap();
    let id = &created["snapshot"]["sessionId"];
    let expected =
        json!({"toolRestrictions":{"webSearchMode":"cached"}, "appendSystemPrompt":prompt});
    assert_eq!(read_options(id).await.unwrap(), expected);
    assert!(
        h.call(
            "session.setConfigOption",
            json!({
                "sessionId":id,"configId":"permission_mode","value":"agent-full-access",
            })
        )
        .await
        .unwrap_err()
        .contains("cached web search")
    );
    h.call("session.close", json!({"sessionId":id}))
        .await
        .unwrap();
    assert_eq!(read_options(id).await.unwrap(), expected);
    assert!(
        h.requests()
            .iter()
            .all(|request| request["method"] != "thread/resume"),
        "reading the options never wakes the closed conversation"
    );
    h.call("session.open", json!({"sessionId":id}))
        .await
        .unwrap();
    assert_eq!(read_options(id).await.unwrap(), expected);
    let settings = h
        .requests()
        .into_iter()
        .filter_map(|request| match request["method"].as_str() {
            Some(method @ ("thread/start" | "thread/resume")) => {
                Some(json!([method, request["params"]["config"]["web_search"]]))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        settings,
        [
            json!(["thread/start", null]),
            json!(["thread/start", "cached"]),
            json!(["thread/resume", "cached"])
        ]
    );
    h.call("agentd.shutdown", json!({})).await.unwrap();
}

fn ended(snapshot: &Value, turn: &str) -> bool {
    snapshot["turns"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["turnId"] == turn && entry["status"] != "running")
}

/// F4. A conversation that ran in Full access is switched to "Ask for
/// approval", and is then given a goal. Codex begins the goal's steps itself,
/// under whatever posture its thread stands in: `turn/start` is the only
/// request that ever says one, so that is still `never` with no sandbox.
/// Before Codex is asked to work on its own, it has to have been told the
/// posture the conversation shows.
#[tokio::test]
async fn a_changed_permission_mode_reaches_codex_before_it_begins_a_goal_step() {
    let h = Harness::new().await;
    let started = h
        .call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"hello"}),
        )
        .await
        .unwrap();
    let first = started["turnId"].as_str().unwrap().to_owned();
    h.until("the first turn ends", |snapshot| ended(snapshot, &first))
        .await;
    let said: Vec<Value> = h
        .requests()
        .into_iter()
        .filter(|request| request["method"] == "turn/start")
        .collect();
    assert_eq!(said.len(), 1);
    assert_eq!(said[0]["params"]["approvalPolicy"], "never");
    assert_eq!(
        said[0]["params"]["sandboxPolicy"]["type"],
        "dangerFullAccess"
    );

    // The person switches the conversation to asking.
    let changed = h
        .call(
            "session.setConfigOption",
            json!({"sessionId":h.session,"configId":"permission_mode","value":"read-only"}),
        )
        .await
        .unwrap();
    assert_eq!(permission(&changed["configOptions"]), "read-only");
    let before = h.requests().len();

    // And gives it a goal: Codex works toward it in turns of its own.
    h.call(
        "session.setGoal",
        json!({"sessionId":h.session,"action":{"type":"set","objective":"Ship the release notes"}}),
    )
    .await
    .unwrap();
    let snapshot = h
        .until("Codex's own steps end", |snapshot| {
            ended(snapshot, "goal-step-1") && ended(snapshot, "goal-step-2")
        })
        .await;
    assert_eq!(
        permission(&snapshot["configOptions"]),
        "read-only",
        "the conversation shows the asking mode throughout"
    );

    let since: Vec<Value> = h.requests().split_off(before);
    let told = since.iter().any(|request| {
        let params = &request["params"];
        params["approvalPolicy"] == "on-request" && params["approvalsReviewer"] == "user"
    });
    assert!(
        told,
        "Codex ran the goal's steps in the posture of the last turn (approvalPolicy `never`, no sandbox) while the conversation showed `read-only`; all it was sent after the change: {:?}",
        since
            .iter()
            .map(|request| request["method"].as_str().unwrap_or_default().to_owned())
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn a_permission_change_updates_the_thread_immediately_and_review_reasserts_it() {
    let h = Harness::new().await;
    let before = h.requests().len();
    h.call(
        "session.setConfigOption",
        json!({"sessionId":h.session,"configId":"permission_mode","value":"read-only"}),
    )
    .await
    .unwrap();
    let updated = h.requests().split_off(before);
    let posture = updated
        .iter()
        .find(|r| r["method"] == "thread/settings/update")
        .expect("the change was acknowledged by Codex before it was shown");
    assert_eq!(posture["params"]["sandboxPolicy"]["type"], "workspaceWrite");
    assert_eq!(posture["params"]["approvalPolicy"], "on-request");
    assert_eq!(posture["params"]["approvalsReviewer"], "user");
    let before = h.requests().len();
    let turn = h
        .call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"/review"}),
        )
        .await
        .unwrap()["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    h.until("review finishes", |s| ended(s, &turn)).await;
    let reviewed = h.requests().split_off(before);
    let update = reviewed
        .iter()
        .position(|r| r["method"] == "thread/settings/update")
        .unwrap();
    let review = reviewed
        .iter()
        .position(|r| r["method"] == "review/start")
        .unwrap();
    assert!(update < review);
}

#[tokio::test]
async fn refused_permission_updates_keep_the_old_value_and_refuse_new_autonomous_work() {
    let h = Harness::new().await;
    std::fs::write(h.root.path().join("fail-settings"), "").unwrap();
    let error = h
        .call(
            "session.setConfigOption",
            json!({"sessionId":h.session,"configId":"permission_mode","value":"read-only"}),
        )
        .await
        .unwrap_err();
    assert!(error.contains("settings update refused"), "{error}");
    assert_eq!(
        permission(&h.snapshot().await["configOptions"]),
        "agent-full-access"
    );
    let before = h.requests().len();
    assert!(
        h.call(
            "session.setGoal",
            json!({"sessionId":h.session,"action":{"type":"set","objective":"do not start"}})
        )
        .await
        .is_err()
    );
    assert!(
        h.call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"/review"})
        )
        .await
        .is_err()
    );
    let refused = h.requests().split_off(before);
    assert!(!refused.iter().any(|r| {
        ["thread/goal/set", "review/start"].contains(&r["method"].as_str().unwrap_or_default())
    }));
}

#[tokio::test]
async fn a_refused_collaboration_mode_change_keeps_the_confirmed_mode() {
    let h = Harness::new().await;
    h.call(
        "session.setConfigOption",
        json!({"sessionId":h.session,"configId":"mode","value":"plan"}),
    )
    .await
    .unwrap();
    std::fs::write(h.root.path().join("fail-settings"), "").unwrap();
    let error = h
        .call(
            "session.setConfigOption",
            json!({"sessionId":h.session,"configId":"mode","value":"default"}),
        )
        .await
        .unwrap_err();
    assert!(error.contains("settings update refused"), "{error}");
    let snapshot = h.snapshot().await;
    let mode = snapshot["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == "mode")
        .unwrap();
    assert_eq!(mode["currentValue"], "plan");
}

#[tokio::test]
async fn an_older_codex_applies_a_builtin_posture_by_resume_before_the_goal() {
    let h = Harness::new().await;
    std::fs::write(h.root.path().join("old-settings"), "").unwrap();
    let before = h.requests().len();
    h.call(
        "session.setConfigOption",
        json!({"sessionId":h.session,"configId":"permission_mode","value":"read-only"}),
    )
    .await
    .unwrap();
    let resumed = h.requests().split_off(before);
    let posture = resumed
        .iter()
        .find(|r| r["method"] == "thread/resume")
        .unwrap();
    assert_eq!(posture["params"]["sandbox"], "workspace-write");
    assert_eq!(posture["params"]["approvalPolicy"], "on-request");
    assert_eq!(
        posture["params"]["config"]["sandbox_workspace_write.network_access"],
        false
    );
}

#[tokio::test]
async fn forking_reads_history_without_taking_the_parents_journal_ownership() {
    let h = Harness::new().await;
    let first = h
        .call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"before the fork"}),
        )
        .await
        .unwrap()["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    h.until("the first turn ends", |s| ended(s, &first)).await;
    h.call("session.fork", json!({"sessionId":h.session}))
        .await
        .unwrap();
    let next = h
        .call(
            "turn.start",
            json!({"sessionId":h.session,"prompt":"the parent continues"}),
        )
        .await
        .unwrap()["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    h.until("the parent still records its turns", |s| ended(s, &next))
        .await;
    let page = h
        .call(
            "session.events",
            json!({"sessionId":h.session,"afterSeq":0}),
        )
        .await
        .unwrap();
    assert!(
        page["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["turnId"] == next && e["event"]["type"] == "turn_completed")
    );
}
