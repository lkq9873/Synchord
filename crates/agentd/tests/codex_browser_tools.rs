//! Native adapter + service callbacks against a local app-server fixture.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, RpcRequest, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a5x8AAAAASUVORK5CYII=";
/// Codex's Approve for me: it approves what it judges safe, inside its
/// workspace sandbox. Short of full access, so Synchord's tools still ask.
const ASKS: &str = "agent";
/// Codex's full access, and a new thread's default: nothing is asked.
const FULL_ACCESS: &str = "agent-full-access";
struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    inbox: RpcInbox,
    session: Value,
    turn: Value,
    notifications: Vec<Value>,
}
async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .unwrap()
}
/// The permission mode a created session shows.
fn permission_of(created: &Value) -> Value {
    created["snapshot"]["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == "permission_mode")
        .map(|option| option["currentValue"].clone())
        .unwrap()
}
impl Harness {
    async fn new(scenario: &str, enabled: bool) -> Self {
        Self::with(scenario, json!({"browserToolsV1":enabled})).await
    }

    async fn with(scenario: &str, capabilities: Value) -> Self {
        Self::in_mode(scenario, capabilities, ASKS).await
    }

    async fn in_mode(scenario: &str, capabilities: Value, permission: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("codex-fixture");
        std::fs::write(&fixture, include_str!("fixtures/codex-browser-tools.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CODEX_PATH", fixture)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        rpc(
            &client,
            "agentd.initialize",
            json!({"clientCapabilities":capabilities}),
        )
        .await;
        let created = rpc(
            &client,
            "session.create",
            json!({"workspacePath":root.path(),"agent":"codex","transport":"native","permissionMode":permission}),
        )
        .await;
        assert_eq!(permission_of(&created), permission);
        let session = created["snapshot"]["sessionId"].clone();
        let started = rpc(
            &client,
            "turn.start",
            json!({"sessionId":session,"prompt":scenario}),
        )
        .await;
        Self {
            root,
            child,
            client,
            inbox,
            session,
            turn: started["turnId"].clone(),
            notifications: Vec::new(),
        }
    }
    async fn next(&mut self) -> RpcInbound {
        timeout(Duration::from_secs(10), self.inbox.recv())
            .await
            .unwrap()
            .unwrap()
    }
    async fn request(&mut self, method: &str) -> RpcRequest {
        loop {
            match self.next().await {
                RpcInbound::Request(request) => {
                    assert_eq!(request.method, method);
                    return request;
                }
                RpcInbound::Notification(n) => self
                    .notifications
                    .push(json!({"method":n.method,"params":n.params})),
                other => panic!("unexpected {other:?}"),
            }
        }
    }
    async fn answer(&self, request: RpcRequest, value: Value) {
        self.client
            .respond_success(request.id, value)
            .await
            .unwrap();
    }
    async fn prepare(&mut self) -> Value {
        self.prepare_by("browser.prepare").await
    }
    async fn prepare_by(&mut self, method: &str) -> Value {
        let request = self.request(method).await;
        assert_eq!(request.params["context"]["sessionId"], self.session);
        assert_eq!(request.params["context"]["turnId"], self.turn);
        let operation = request.params["operation"].clone();
        self.answer(request, json!({"title":"Browser fixture action","detail":{"tool":{"type":"text","input":{"text":format!("Page: http://127.0.0.1:1425/\nAction: {operation}")}}}})).await;
        operation
    }
    async fn approve(&mut self, option: &str) {
        let request = self.request("approval.request").await;
        assert_eq!(request.params["sessionId"], self.session);
        assert!(
            request.params["detail"]["tool"]["input"]["text"]
                .as_str()
                .unwrap()
                .contains("127.0.0.1:1425")
        );
        self.answer(request, json!({"optionId":option})).await;
    }
    async fn finish(&mut self) {
        loop {
            match self.next().await {
                RpcInbound::Notification(n) => {
                    let finished = n
                        .params
                        .pointer("/event/event/type")
                        .and_then(Value::as_str)
                        == Some("turn_completed");
                    self.notifications
                        .push(json!({"method":n.method,"params":n.params}));
                    if finished {
                        return;
                    }
                }
                other => panic!("unexpected callback after completion was expected: {other:?}"),
            }
        }
    }
    fn file(&self, name: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.root.path().join(name)).unwrap()).unwrap()
    }
    async fn stop(mut self) {
        rpc(&self.client, "agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(3), self.child.wait()).await;
    }
}

#[tokio::test]
async fn native_tools_require_host_capability_and_reject_foreign_owners() {
    for (scenario, enabled) in [
        ("no-host", false),
        ("foreign", true),
        ("foreign-turn", true),
    ] {
        let mut h = Harness::new(scenario, enabled).await;
        h.finish().await;
        assert_eq!(
            h.file("browser-results.json")[0]["result"]["success"],
            false
        );
        let advertised = !h.file("browser-start.json")["params"]["dynamicTools"].is_null();
        assert_eq!(advertised, enabled);
        h.stop().await;
    }
}

#[tokio::test]
async fn browser_denial_never_executes_and_duplicate_calls_are_not_reapproved() {
    for scenario in ["deny", "duplicate", "child-deny"] {
        let mut h = Harness::new(scenario, true).await;
        h.prepare().await;
        h.approve("decline").await;
        h.finish().await;
        let answers = h.file("browser-results.json");
        assert_eq!(
            answers.as_array().unwrap().len(),
            if scenario == "duplicate" { 2 } else { 1 }
        );
        assert!(
            answers
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["result"]["success"] == false)
        );
        h.stop().await;
    }
}

#[tokio::test]
async fn browser_cancel_settles_prepare_approval_and_execution_without_late_success() {
    for (scenario, stage) in [
        ("cancel", "prepare"),
        ("cancel", "approval"),
        ("cancel", "execution"),
        ("child-cancel", "prepare"),
        ("child-cancel", "approval"),
        ("child-cancel", "execution"),
    ] {
        let mut h = Harness::new(scenario, true).await;
        let pending = if stage == "prepare" {
            h.request("browser.prepare").await
        } else {
            h.prepare().await;
            if stage == "approval" {
                h.request("approval.request").await
            } else {
                h.approve("accept").await;
                h.request("browser.execute").await
            }
        };
        rpc(
            &h.client,
            "turn.cancel",
            json!({"sessionId":h.session,"turnId":h.turn}),
        )
        .await;
        // A host that finishes late cannot turn cancellation back into success.
        h.answer(
            pending,
            json!({"success":true,"text":"late","optionId":"accept"}),
        )
        .await;
        h.finish().await;
        assert_eq!(
            h.file("browser-results.json")[0]["result"]["success"],
            false
        );
        assert!(
            h.notifications
                .iter()
                .any(|event| event["method"] == "browser.cancel"
                    && event["params"]["sessionId"] == h.session)
        );
        h.stop().await;
    }
}

#[tokio::test]
async fn child_browser_calls_keep_parent_context_and_verified_child_approval_label() {
    for scenario in ["child-approved", "child-reused"] {
        let mut h = Harness::new(scenario, true).await;
        for index in 0..if scenario == "child-reused" { 2 } else { 1 } {
            h.prepare().await;
            let approval = h.request("approval.request").await;
            assert_eq!(approval.params["sessionId"], h.session);
            assert_eq!(approval.params["turnId"], h.turn);
            assert_eq!(
                approval.params["detail"]["subagent"],
                if index == 0 {
                    json!("/root/browser")
                } else {
                    Value::Null
                }
            );
            let approval_id = approval.params["approvalId"].clone();
            if index == 1 {
                // Ending the child cannot withdraw this independent parent call.
                rpc(
                    &h.client,
                    "turn.steer",
                    json!({"sessionId":h.session,"turnId":h.turn,"prompt":"complete-child"}),
                )
                .await;
            }
            h.answer(approval, json!({"optionId":"accept"})).await;
            let execute = h.request("browser.execute").await;
            assert_eq!(execute.params["requestId"], approval_id);
            assert_eq!(execute.params["sessionId"], h.session);
            assert_eq!(execute.params["turnId"], h.turn);
            h.answer(
                execute,
                json!({"success":true,"text":"owned browser result"}),
            )
            .await;
        }
        h.finish().await;
        assert!(
            h.file("browser-results.json")
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["result"]["success"] == true)
        );
        let events = rpc(
            &h.client,
            "session.events",
            json!({"sessionId":h.session,"afterSeq":0}),
        )
        .await;
        assert!(
            events["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["turnId"] == h.turn
                    && e["event"]["detail"]["subagent"] == "/root/browser")
        );
        h.stop().await;
    }
}

#[tokio::test]
async fn child_browser_rejects_unproven_spawn_wrong_turn_and_old_parent_turn() {
    for (scenario, enabled) in [
        ("child-fork", true),
        ("child-foreign-turn", true),
        ("child-old-root", true),
        ("child-no-root", true),
        ("child-no-host", false),
    ] {
        let mut h = Harness::new(scenario, enabled).await;
        h.finish().await;
        assert_eq!(
            h.file("browser-results.json")[0]["result"]["success"],
            false
        );
        h.stop().await;
    }
}

#[tokio::test]
async fn child_completion_withdraws_its_wait_but_stale_completion_does_not() {
    for stale in [false, true] {
        let mut h = Harness::new("child-completion", true).await;
        h.prepare().await;
        let approval = h.request("approval.request").await;
        rpc(&h.client, "turn.steer", json!({"sessionId":h.session,"turnId":h.turn,"prompt":if stale {"stale-child-completion"} else {"complete-child"}})).await;
        h.answer(approval, json!({"optionId":"accept"})).await;
        if stale {
            let execute = h.request("browser.execute").await;
            h.answer(execute, json!({"success":true,"text":"still owned"}))
                .await;
        }
        h.finish().await;
        assert_eq!(
            h.file("browser-results.json")[0]["result"]["success"],
            stale
        );
        h.stop().await;
    }
}

#[tokio::test]
async fn approved_browser_results_return_to_codex_and_images_enter_the_journal() {
    let mut h = Harness::new("workflow", true).await;
    for expected in ["open", "inspect", "click", "type", "screenshot"] {
        let operation = h.prepare().await;
        assert_eq!(operation["action"], expected);
        h.approve("accept").await;
        let request = h.request("browser.execute").await;
        assert_eq!(request.params["sessionId"], h.session);
        let mut result = json!({"success":true,"text":"{\"message\":\"local page changed\"}"});
        if expected == "screenshot" {
            result["imageDataUrl"] = json!(format!("data:image/png;base64,{PNG}"));
        }
        h.answer(request, result).await;
    }
    h.finish().await;
    let answers = h.file("browser-results.json");
    assert!(
        answers
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["result"]["success"] == true)
    );
    assert_eq!(
        answers[4]["result"]["contentItems"][1]["type"],
        "inputImage"
    );
    let replay = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session,"afterSeq":0}),
    )
    .await;
    assert!(replay["events"].as_array().unwrap().iter().any(|row| {
        row.pointer("/event/detail/images/0/type")
            .and_then(Value::as_str)
            == Some("stored")
    }));
    h.stop().await;
}

/// In full access nothing is asked: each call is prepared, then run, and
/// recorded as any other. The mode is read at each call, so a thread taken out
/// of full access between turns is asked again from its next call.
#[tokio::test]
async fn in_full_access_calls_run_unasked_until_the_mode_changes() {
    let mut h = Harness::in_mode("workflow", json!({"browserToolsV1":true}), FULL_ACCESS).await;
    for expected in ["open", "inspect", "click", "type", "screenshot"] {
        let operation = h.prepare().await;
        assert_eq!(operation["action"], expected);
        // Straight to the run: `request` fails on a question in between.
        let request = h.request("browser.execute").await;
        let mut result = json!({"success":true,"text":"{\"message\":\"local page changed\"}"});
        if expected == "screenshot" {
            result["imageDataUrl"] = json!(format!("data:image/png;base64,{PNG}"));
        }
        h.answer(request, result).await;
    }
    h.finish().await;
    let answers = h.file("browser-results.json");
    assert!(
        answers
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["result"]["success"] == true),
        "{answers}"
    );
    let replay = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session,"afterSeq":0}),
    )
    .await;
    let rows = replay["events"].as_array().unwrap();
    let titles: Vec<&str> = rows
        .iter()
        .filter_map(|row| row.pointer("/event/title").and_then(Value::as_str))
        .collect();
    assert!(
        titles.contains(&"synchord_browser: click 5:0"),
        "{titles:?}"
    );
    assert!(
        !rows
            .iter()
            .any(|row| row["event"]["type"] == "approval_requested"),
        "{rows:?}"
    );

    rpc(
        &h.client,
        "session.setConfigOption",
        json!({"sessionId":h.session,"configId":"permission_mode","value":ASKS}),
    )
    .await;
    let started = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":h.session,"prompt":"deny"}),
    )
    .await;
    h.turn = started["turnId"].clone();
    h.prepare().await;
    h.approve("decline").await;
    h.finish().await;
    let answers = h.file("browser-results.json");
    let answers = answers.as_array().unwrap();
    assert_eq!(answers.len(), 6, "{answers:?}");
    assert_eq!(answers[5]["result"]["success"], false);
    h.stop().await;
}

/// With a Windows desktop, the thread's catalog has the Windows tool too, and
/// its calls take the browser's approved path to the desktop's `windows.*`
/// methods: prepared, approved, executed once, the capture journaled.
#[tokio::test]
async fn windows_calls_take_the_approved_path_to_their_own_desktop_methods() {
    let mut h = Harness::with(
        "windows-workflow",
        json!({"browserToolsV1":true,"windowsToolsV1":true}),
    )
    .await;
    let catalog: Vec<Value> = h.file("browser-start.json")["params"]["dynamicTools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].clone())
        .collect();
    assert_eq!(
        catalog,
        [json!("synchord_browser"), json!("synchord_windows")]
    );
    for expected in ["list", "inspect", "click", "type", "screenshot"] {
        let operation = h.prepare_by("windows.prepare").await;
        assert_eq!(operation["action"], expected);
        // Only what the action takes reaches the desktop.
        if expected == "click" {
            assert_eq!(operation, json!({"action":"click","reference":"1:3"}));
        }
        h.approve("accept").await;
        let request = h.request("windows.execute").await;
        assert_eq!(request.params["sessionId"], h.session);
        let mut result = json!({"success":true,"text":"{\"done\":\"invoked\"}"});
        if expected == "screenshot" {
            result["imageDataUrl"] = json!(format!("data:image/png;base64,{PNG}"));
        }
        h.answer(request, result).await;
    }
    h.finish().await;
    let answers = h.file("browser-results.json");
    assert!(
        answers
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["result"]["success"] == true),
        "{answers}"
    );
    assert_eq!(
        answers[4]["result"]["contentItems"][1]["type"],
        "inputImage"
    );
    assert!(
        h.notifications
            .iter()
            .any(|event| event["method"] == "windows.cancel")
    );
    let replay = rpc(
        &h.client,
        "session.events",
        json!({"sessionId":h.session,"afterSeq":0}),
    )
    .await;
    let titles: Vec<&str> = replay["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row.pointer("/event/title").and_then(Value::as_str))
        .collect();
    assert!(
        titles.contains(&"synchord_windows: click 1:3"),
        "{titles:?}"
    );
    assert!(
        titles.contains(&"synchord_windows: inspect 4654932"),
        "{titles:?}"
    );
    h.stop().await;
}

/// A desktop that is not Windows offers no Windows tool, and a call for it
/// never reaches the desktop.
#[tokio::test]
async fn without_a_windows_desktop_the_windows_tool_is_neither_offered_nor_run() {
    let mut h = Harness::with("windows-list", json!({"browserToolsV1":true})).await;
    h.finish().await;
    let catalog = h.file("browser-start.json")["params"]["dynamicTools"].clone();
    assert!(
        !catalog.to_string().contains("synchord_windows"),
        "{catalog}"
    );
    assert_eq!(
        h.file("browser-results.json")[0]["result"]["success"],
        false
    );
    assert!(!h.notifications.iter().any(|event| {
        event["method"]
            .as_str()
            .is_some_and(|m| m.starts_with("windows."))
    }));
    h.stop().await;
}

/// The permission given at creation is the one the session starts with.
///
/// Native Codex used to drop it: `session.create` accepted `permissionMode`, the
/// ACP route honoured it, and the native route -- the default for new sessions
/// -- silently started at "agent", which auto-reviews approvals the user asked
/// to review themselves. Driven through the real service binary so the whole
/// path from the RPC to the native launch is covered, not just the resolver.
#[tokio::test]
async fn a_native_session_starts_with_the_permission_it_was_created_with() {
    let root = tempfile::tempdir().unwrap();
    let fixture = root.path().join("codex-fixture");
    std::fs::write(&fixture, include_str!("fixtures/codex-browser-tools.py")).unwrap();
    std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("SYNCHORD_STATE_DIR", root.path().join("state"))
        .env("SYNCHORD_CODEX_PATH", fixture)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (client, _inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    rpc(
        &client,
        "agentd.initialize",
        json!({"clientCapabilities":{}}),
    )
    .await;
    let permission = permission_of;
    let create = |mode: Option<&str>| {
        let mut params = json!({"workspacePath":root.path(),"agent":"codex","transport":"native"});
        if let Some(mode) = mode {
            params["permissionMode"] = json!(mode);
        }
        params
    };
    let asked = rpc(&client, "session.create", create(Some("read-only"))).await;
    assert_eq!(permission(&asked), "read-only");
    // Automatic approval is every Agent's default since 2026-09-23.
    let default = rpc(&client, "session.create", create(None)).await;
    assert_eq!(permission(&default), FULL_ACCESS);
    let refused = client
        .call("session.create", create(Some("bypass")))
        .await
        .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("unknown Codex permission mode"),
        "{refused}"
    );
    let _ = child.kill().await;
}
