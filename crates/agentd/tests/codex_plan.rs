//! Production plan decision dispatch against a recording native stand-in.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    _inbox: RpcInbox,
    id: Value,
}
async fn rpc(c: &RpcClient, m: &str, p: Value) -> Value {
    timeout(Duration::from_secs(15), c.call(m, p))
        .await
        .unwrap()
        .unwrap()
}
async fn refused(c: &RpcClient, m: &str, p: Value) -> String {
    timeout(Duration::from_secs(15), c.call(m, p))
        .await
        .unwrap()
        .unwrap_err()
        .to_string()
}
fn launch(root: &std::path::Path, case: &str) -> (Child, RpcClient, RpcInbox) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root)
        .env("SYNCHORD_STATE_DIR", root.join("state"))
        .env("SYNCHORD_CODEX_PATH", root.join("codex"))
        .env("PLAN_CASE", case)
        .env("SYNCHORD_IDLE_RELEASE_MS", "86400000")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (c, i) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    (child, c, i)
}
impl Harness {
    async fn new(case: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let settings = root.path().join("state/conversation-titles");
        std::fs::create_dir_all(&settings).unwrap();
        std::fs::write(
            settings.join("settings.json"),
            r#"{"generateSessionTitles":false,"generateMuseTitles":false}"#,
        )
        .unwrap();
        let f = root.path().join("codex");
        std::fs::write(&f, include_str!("fixtures/codex-plan.py")).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (child, client, inbox) = launch(root.path(), case);
        let id = rpc(
            &client,
            "session.create",
            json!({"workspacePath":root.path(),"agent":"codex","transport":"native"}),
        )
        .await["snapshot"]["sessionId"]
            .clone();
        rpc(
            &client,
            "session.setConfigOption",
            json!({"sessionId":id,"configId":"mode","value":"plan"}),
        )
        .await;
        Self {
            root,
            child,
            client,
            _inbox: inbox,
            id,
        }
    }
    async fn snapshot(&self) -> Value {
        rpc(
            &self.client,
            "session.snapshot",
            json!({"sessionId":self.id}),
        )
        .await
    }
    async fn start(&self, prompt: &str) -> Value {
        rpc(
            &self.client,
            "turn.start",
            json!({"sessionId":self.id,"prompt":prompt}),
        )
        .await
    }
    async fn settled(&self) -> Value {
        timeout(Duration::from_secs(5), async {
            loop {
                let s = self.snapshot().await;
                if s["runtime"] == "ready" {
                    return s;
                }
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap()
    }
    async fn propose(&self) -> Value {
        self.start("propose").await;
        timeout(Duration::from_secs(5), async {
            loop {
                let s = self.snapshot().await;
                if s["pendingPlan"].is_object() {
                    return s["pendingPlan"].clone();
                }
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap()
    }
    async fn decide(&self, plan: &Value, decision: &str) -> Value {
        rpc(
            &self.client,
            "session.plan.decide",
            json!({"sessionId":self.id,"planId":plan["planId"],"decision":decision}),
        )
        .await
    }
    fn calls(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
    fn decision_calls(&self) -> Vec<Value> {
        // Native title and background terminal reads can arrive after the turn settles.
        self.calls()
            .into_iter()
            .filter(|call| {
                !matches!(
                    call["method"].as_str(),
                    Some("thread/read" | "thread/backgroundTerminals/list")
                )
            })
            .collect()
    }
    async fn stop(mut self) {
        rpc(&self.client, "agentd.shutdown", json!({})).await;
        timeout(Duration::from_secs(10), self.child.wait())
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn only_a_completed_native_plan_offers_a_decision_and_stay_does_not_start_work() {
    let h = Harness::new("").await;
    for prompt in ["prose", "cancelled", "empty-final"] {
        h.start(prompt).await;
        assert!(h.settled().await.get("pendingPlan").is_none());
    }
    let turn = h.start("hold").await;
    assert!(h.snapshot().await.get("pendingPlan").is_none());
    rpc(
        &h.client,
        "turn.steer",
        json!({"sessionId":h.id,"turnId":turn["turnId"],"prompt":"more planning"}),
    )
    .await;
    rpc(
        &h.client,
        "turn.cancel",
        json!({"sessionId":h.id,"turnId":turn["turnId"]}),
    )
    .await;
    h.settled().await;
    assert!(h.snapshot().await.get("pendingPlan").is_none());
    let plan = h.propose().await;
    assert_eq!(plan["markdown"], "# Approved plan\n1. Do the owned work.");
    let before = h.decision_calls();
    let response = h.decide(&plan, "keep_planning").await;
    assert!(response["snapshot"].get("pendingPlan").is_none());
    assert!(response.get("turnId").is_none());
    assert_eq!(h.decision_calls(), before);
    assert!(
        refused(
            &h.client,
            "session.plan.decide",
            json!({"sessionId":h.id,"planId":plan["planId"],"decision":"implement"})
        )
        .await
        .contains("no longer")
    );
    assert_eq!(h.decision_calls(), before);
    h.stop().await;
}

#[tokio::test]
async fn implementing_in_place_confirms_default_before_the_exact_native_prompt_and_consumes_once() {
    let h = Harness::new("").await;
    let plan = h.propose().await;
    let response = h.decide(&plan, "implement").await;
    assert_eq!(response["snapshot"]["sessionId"], h.id);
    assert!(response["turnId"].is_string());
    h.settled().await;
    assert!(h.snapshot().await.get("pendingPlan").is_none());
    let calls = h.decision_calls();
    let starts: Vec<_> = calls
        .iter()
        .enumerate()
        .filter(|(_, c)| c["method"] == "turn/start")
        .collect();
    assert_eq!(starts.len(), 2);
    let (index, call) = starts[1];
    assert_eq!(call["params"]["threadId"], "thread-0");
    assert_eq!(call["params"]["input"][0]["text"], "Implement the plan.");
    assert_eq!(call["params"]["collaborationMode"]["mode"], "default");
    assert!(
        calls[..index]
            .iter()
            .any(|c| c["method"] == "thread/settings/update"
                && c["params"]["collaborationMode"]["mode"] == "default")
    );
    assert!(
        !calls
            .iter()
            .any(|c| c["method"] == "thread/prepareApprovedPlan")
    );
    let error = refused(
        &h.client,
        "session.plan.decide",
        json!({"sessionId":h.id,"planId":plan["planId"],"decision":"implement"}),
    )
    .await;
    assert!(error.contains("no longer awaiting a decision"));
    assert_eq!(h.decision_calls(), calls);
    h.stop().await;
}

#[tokio::test]
async fn refused_or_malformed_mode_acknowledgements_never_start_an_implementation() {
    for case in ["mode-refused", "mode-malformed"] {
        let h = Harness::new(case).await;
        let plan = h.propose().await;
        let e = refused(
            &h.client,
            "session.plan.decide",
            json!({"sessionId":h.id,"planId":plan["planId"],"decision":"implement"}),
        )
        .await;
        assert!(e.contains("Codex"));
        let snapshot = h.snapshot().await;
        assert_eq!(snapshot["pendingPlan"], plan);
        assert_eq!(
            snapshot["configOptions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|o| o["id"] == "mode")
                .unwrap()["currentValue"],
            "plan"
        );
        assert_eq!(
            h.calls()
                .iter()
                .filter(|c| c["method"] == "turn/start")
                .count(),
            1
        );
        h.stop().await;
    }
}

#[tokio::test]
async fn fresh_execution_prepares_the_plan_natively_under_a_new_identity_and_keeps_the_original() {
    let h = Harness::new("").await;
    let plan = h.propose().await;
    let response = h.decide(&plan, "implement_fresh").await;
    assert_ne!(response["snapshot"]["sessionId"], h.id);
    assert_eq!(h.snapshot().await["turns"].as_array().unwrap().len(), 1);
    assert!(h.snapshot().await.get("pendingPlan").is_none());
    let calls = h.calls();
    let prepare = calls
        .iter()
        .position(|c| c["method"] == "thread/prepareApprovedPlan")
        .unwrap();
    let target_native = calls[prepare]["params"]["threadId"].clone();
    assert_ne!(target_native, "thread-0");
    assert_eq!(calls[prepare]["params"]["markdown"], plan["markdown"]);
    let start = calls
        .iter()
        .rposition(|c| c["method"] == "turn/start")
        .unwrap();
    assert!(prepare < start);
    assert_eq!(calls[start]["params"]["threadId"], target_native);
    assert_eq!(
        calls[start]["params"]["input"][0]["text"],
        "Prepared native prompt."
    );
    assert!(
        calls[..prepare]
            .iter()
            .any(|c| c["method"] == "thread/settings/update"
                && c["params"]["threadId"] == target_native
                && c["params"]["collaborationMode"]["mode"] == "default")
    );
    let state: Value = serde_json::from_str(
        &std::fs::read_to_string(h.root.path().join("state/state.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(state["sessions"].as_array().unwrap().len(), 2);
    h.stop().await;
}

#[tokio::test]
async fn native_preparation_refusal_preserves_the_plan_and_rolls_back_only_the_unused_fresh_thread()
{
    let h = Harness::new("prepare-refused").await;
    let plan = h.propose().await;
    refused(
        &h.client,
        "session.plan.decide",
        json!({"sessionId":h.id,"planId":plan["planId"],"decision":"implement_fresh"}),
    )
    .await;
    assert_eq!(h.snapshot().await["pendingPlan"], plan);
    let calls = h.calls();
    assert_eq!(
        calls.iter().filter(|c| c["method"] == "turn/start").count(),
        1
    );
    let deletes: Vec<_> = calls
        .iter()
        .filter(|c| c["method"] == "thread/delete")
        .map(|c| c["params"].clone())
        .collect();
    let prepared = calls
        .iter()
        .find(|c| c["method"] == "thread/prepareApprovedPlan")
        .unwrap()["params"]["threadId"]
        .clone();
    assert_ne!(prepared, "thread-0");
    assert_eq!(deletes, vec![json!({"threadId":prepared})]);
    let state: Value = serde_json::from_str(
        &std::fs::read_to_string(h.root.path().join("state/state.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(state["sessions"].as_array().unwrap().len(), 1);
    h.stop().await;
}

#[tokio::test]
async fn decisions_survive_restart_but_reject_foreign_stale_and_prompt_injection_inputs() {
    let mut h = Harness::new("").await;
    let plan = h.propose().await;
    for p in [
        json!({"sessionId":h.id,"planId":plan["planId"],"decision":"implement","prompt":"arbitrary"}),
        json!({"sessionId":h.id,"planId":"foreign","decision":"implement"}),
        json!({"sessionId":"missing","planId":plan["planId"],"decision":"implement"}),
    ] {
        refused(&h.client, "session.plan.decide", p).await;
    }
    rpc(&h.client, "agentd.shutdown", json!({})).await;
    timeout(Duration::from_secs(10), h.child.wait())
        .await
        .unwrap()
        .unwrap();
    let (child, client, inbox) = launch(h.root.path(), "");
    h.child = child;
    h.client = client;
    h._inbox = inbox;
    rpc(&h.client, "session.open", json!({"sessionId":h.id})).await;
    assert_eq!(h.snapshot().await["pendingPlan"], plan);
    rpc(
        &h.client,
        "session.setConfigOption",
        json!({"sessionId":h.id,"configId":"mode","value":"default"}),
    )
    .await;
    assert!(h.snapshot().await.get("pendingPlan").is_none());
    refused(
        &h.client,
        "session.plan.decide",
        json!({"sessionId":h.id,"planId":plan["planId"],"decision":"implement"}),
    )
    .await;
    h.stop().await;
}

#[tokio::test]
async fn a_replacement_plan_can_precede_the_steer_receipt_and_refused_steering_keeps_the_completed_plan()
 {
    for case in ["", "steer-refused"] {
        let h = Harness::new(case).await;
        let turn = h.start("hold").await;
        let params = json!({"sessionId":h.id,"turnId":turn["turnId"],"prompt":"replace plan"});
        if case.is_empty() {
            rpc(&h.client, "turn.steer", params).await;
        } else {
            refused(&h.client, "turn.steer", params).await;
        }
        let plan = timeout(Duration::from_secs(5), async {
            loop {
                let snapshot = h.snapshot().await;
                if let Some(plan) = snapshot.get("pendingPlan") {
                    break plan.clone();
                }
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            plan["markdown"],
            if case.is_empty() {
                "# Revised plan after steering"
            } else {
                "# Approved plan\n1. Do the owned work."
            }
        );
        h.stop().await;
    }
}

#[tokio::test]
async fn a_failed_fresh_start_names_its_retained_conversation_in_structured_error_data() {
    let h = Harness::new("start-refused").await;
    let plan = h.propose().await;
    let error = timeout(
        Duration::from_secs(15),
        h.client.call(
            "session.plan.decide",
            json!({
                "sessionId": h.id, "planId": plan["planId"], "decision": "implement_fresh"
            }),
        ),
    )
    .await
    .unwrap()
    .unwrap_err();
    let synchord_protocol::RpcTransportError::Remote {
        data: Some(data), ..
    } = error
    else {
        panic!("missing prepared conversation identity: {error}");
    };
    let target = data["preparedSessionId"].clone();
    assert!(target.is_string());
    assert_ne!(target, h.id);
    let view = rpc(&h.client, "session.snapshot", json!({"sessionId":target})).await;
    assert_eq!(view["turns"][0]["status"], "failed");
    assert!(h.snapshot().await.get("pendingPlan").is_none());
    assert!(!h.calls().iter().any(|c| c["method"] == "thread/delete"));
    h.stop().await;
}

#[tokio::test]
async fn an_external_native_change_or_failed_history_read_never_executes_a_stale_plan() {
    for case in ["history-changed", "history-refused", "history-malformed"] {
        let h = Harness::new(case).await;
        let plan = h.propose().await;
        refused(
            &h.client,
            "session.plan.decide",
            json!({"sessionId":h.id,"planId":plan["planId"],"decision":"implement"}),
        )
        .await;
        let snapshot = h.snapshot().await;
        assert_eq!(snapshot["pendingPlan"], plan);
        assert_eq!(
            h.calls()
                .iter()
                .filter(|call| call["method"] == "turn/start")
                .count(),
            1
        );
        assert!(
            !h.calls()
                .iter()
                .any(|call| call["method"] == "thread/settings/update"
                    && call["params"]["collaborationMode"]["mode"] == "default")
        );
        h.stop().await;
    }
}
