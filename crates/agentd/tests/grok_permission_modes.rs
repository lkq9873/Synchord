//! Grok asking mode against a local ACP fixture.
//!
//! The fixture pretends the user's always-approve default is in effect (`yolo`
//! stays true). No credentials, model, or live Grok process are used.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, RpcRequest, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    inbox: RpcInbox,
}

impl Harness {
    async fn new(scenario: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("grok-fixture");
        std::fs::write(&fixture, include_str!("fixtures/grok-permission-modes.py")).unwrap();
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_GROK_PATH", &fixture)
            .env("GROK_FIXTURE_SCENARIO", scenario)
            .env(
                "SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS",
                if scenario == "hang-off" {
                    "1500"
                } else {
                    "20000"
                },
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        Self {
            root,
            child,
            client,
            inbox,
        }
    }

    fn permission<'a>(&self, snapshot: &'a Value) -> &'a Value {
        snapshot["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|option| option["id"] == "permission_mode")
            .unwrap()
    }

    fn approval_option<'a>(&self, snapshot: &'a Value) -> &'a Value {
        snapshot["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|option| option["id"] == "approval")
            .expect("approval")
    }

    async fn set_approval(&self, session_id: &Value, value: &str) -> Result<Value, String> {
        try_rpc(
            &self.client,
            "session.setConfigOption",
            json!({"sessionId": session_id, "configId": "approval", "value": value}),
        )
        .await
    }

    async fn create(&self, mode: Option<&str>) -> Result<Value, String> {
        let mut params = json!({
            "workspacePath": self.root.path(),
            "agent": "grok",
        });
        if let Some(mode) = mode {
            params["permissionMode"] = json!(mode);
        }
        try_rpc(&self.client, "session.create", params).await
    }

    async fn create_web(&self, web_search: Option<bool>) -> Result<Value, String> {
        let mut params = json!({
            "workspacePath": self.root.path(),
            "agent": "grok",
        });
        if let Some(enabled) = web_search {
            params["webSearch"] = json!(enabled);
        }
        try_rpc(&self.client, "session.create", params).await
    }

    fn web_search_option<'a>(&self, snapshot: &'a Value) -> &'a Value {
        snapshot["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|option| option["id"] == "web_search")
            .expect("web_search")
    }

    async fn open(&self, session_id: &Value) -> Value {
        rpc(
            &self.client,
            "session.open",
            json!({"sessionId": session_id}),
        )
        .await
    }

    async fn close_session(&self, session_id: &Value) {
        rpc(
            &self.client,
            "session.close",
            json!({"sessionId": session_id}),
        )
        .await;
    }

    async fn start_turn(&self, session_id: &Value, prompt: &str) -> Value {
        rpc(
            &self.client,
            "turn.start",
            json!({"sessionId": session_id, "prompt": prompt}),
        )
        .await
    }

    async fn next(&mut self) -> RpcInbound {
        timeout(Duration::from_secs(10), self.inbox.recv())
            .await
            .expect("inbox deadline")
            .expect("daemon ended")
    }

    async fn approval(&mut self) -> RpcRequest {
        loop {
            match self.next().await {
                RpcInbound::Request(request) if request.method == "approval.request" => {
                    return request;
                }
                RpcInbound::Notification(_) => {}
                other => panic!("unexpected inbound while waiting for approval: {other:?}"),
            }
        }
    }

    async fn answer(&self, request: RpcRequest, option: &str) {
        self.client
            .respond_success(request.id, json!({"optionId": option}))
            .await
            .unwrap();
    }

    async fn turn_completed(&mut self) -> Value {
        loop {
            match self.next().await {
                RpcInbound::Notification(notification)
                    if notification.method == "session.event" =>
                {
                    if notification
                        .params
                        .pointer("/event/event/type")
                        .and_then(Value::as_str)
                        == Some("turn_completed")
                    {
                        return notification.params["event"]["event"].clone();
                    }
                }
                RpcInbound::Request(request) => {
                    panic!("unexpected callback while waiting for turn completion: {request:?}")
                }
                RpcInbound::Notification(_) | RpcInbound::ProtocolError(_) => {}
            }
        }
    }

    fn jsonl(&self, name: &str) -> Vec<Value> {
        let path = self.root.path().join(name);
        if !path.exists() {
            return Vec::new();
        }
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn prompts(&self) -> Vec<String> {
        self.jsonl("grok-prompts.jsonl")
            .into_iter()
            .filter_map(|row| row["text"].as_str().map(str::to_owned))
            .collect()
    }

    fn latest_argv(&self) -> Vec<String> {
        self.jsonl("grok-argv.jsonl")
            .last()
            .and_then(|row| row["argv"].as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect()
    }

    /// The `GROK_SANDBOX` each Grok process was started with, in order.
    fn sandboxes(&self) -> Vec<Value> {
        self.jsonl("grok-argv.jsonl")
            .into_iter()
            .map(|row| row["sandbox"].clone())
            .collect()
    }

    fn grok_alive(&self) -> bool {
        let Ok(pid) = std::fs::read_to_string(self.root.path().join("grok-pid")) else {
            return false;
        };
        let pid = pid.trim();
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return false;
        };
        let Some((_, rest)) = stat.rsplit_once(')') else {
            return false;
        };
        rest.split_whitespace().next() != Some("Z")
    }

    async fn assert_grok_stopped(&self) {
        timeout(Duration::from_secs(3), async {
            loop {
                if !self.grok_alive() {
                    return;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("owned Grok process must be cleaned up");
    }

    async fn events_after(&self, session_id: &Value, after: u64) -> Value {
        rpc(
            &self.client,
            "session.events",
            json!({"sessionId": session_id, "afterSeq": after}),
        )
        .await
    }

    async fn snapshot(&self, session_id: &Value) -> Value {
        rpc(
            &self.client,
            "session.snapshot",
            json!({"sessionId": session_id}),
        )
        .await
    }

    async fn stop(mut self) {
        let _ = timeout(
            Duration::from_secs(3),
            rpc(&self.client, "agentd.shutdown", json!({})),
        )
        .await;
        let _ = timeout(Duration::from_secs(3), self.child.wait()).await;
    }
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    try_rpc(client, method, params)
        .await
        .unwrap_or_else(|error| panic!("{method} failed: {error}"))
}

async fn try_rpc(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(25), client.call(method, params))
        .await
        .map_err(|_| format!("{method} client wait timed out"))?
        .map_err(|error| error.to_string())
}

fn option_value(option: &Value) -> &str {
    option["currentValue"]
        .as_str()
        .unwrap_or_else(|| option["currentValue"]["value"].as_str().unwrap_or(""))
}

#[tokio::test]
async fn omitted_mode_stays_auto_approve_and_does_not_send_off() {
    let h = Harness::new("normal").await;
    let created = h.create(None).await.expect("create omitted mode");
    let snapshot = &created["snapshot"];
    assert_eq!(option_value(h.permission(snapshot)), "always-approve");
    assert!(
        h.latest_argv().iter().any(|arg| arg == "--always-approve"),
        "omitted mode must have an explicit auto-approve basis, got {:?}",
        h.latest_argv()
    );
    assert!(
        h.prompts().is_empty(),
        "omitted mode must not send /always-approve off: {:?}",
        h.prompts()
    );
    // Full access switches off any sandbox the user configured.
    assert_eq!(h.sandboxes(), [json!("off")]);
    assert!(snapshot["turns"].as_array().unwrap().is_empty());
    h.stop().await;
}

#[tokio::test]
async fn explicit_always_approve_does_not_send_off() {
    let h = Harness::new("normal").await;
    let created = h
        .create(Some("always-approve"))
        .await
        .expect("create always-approve");
    assert_eq!(
        option_value(h.permission(&created["snapshot"])),
        "always-approve"
    );
    assert!(h.latest_argv().iter().any(|arg| arg == "--always-approve"));
    assert!(h.prompts().is_empty());
    assert_eq!(h.sandboxes(), [json!("off")]);
    h.stop().await;
}

/// Automatic approval in Grok's workspace sandbox, kept across a reopen before
/// the first turn: the settings are journaled when the session opens, so the
/// fallback of full access never widens it.
#[tokio::test]
async fn sandboxed_always_approve_runs_in_the_workspace_profile_and_keeps_it() {
    let h = Harness::new("normal").await;
    let created = h
        .create(Some("always-approve-sandboxed"))
        .await
        .expect("create sandboxed");
    let session_id = created["snapshot"]["sessionId"].clone();
    assert_eq!(
        option_value(h.permission(&created["snapshot"])),
        "always-approve-sandboxed"
    );
    assert!(h.latest_argv().iter().any(|arg| arg == "--always-approve"));
    assert!(h.prompts().is_empty());
    h.close_session(&session_id).await;
    let opened = h.open(&session_id).await;
    assert_eq!(
        option_value(h.permission(&opened["snapshot"])),
        "always-approve-sandboxed"
    );
    assert_eq!(h.sandboxes(), [json!("workspace"), json!("workspace")]);
    h.stop().await;
}

/// Grok Build's sandbox takes the folder its process started in for the
/// workspace, so a process that may be confined starts in its conversation's.
/// Full access shares one process, wherever the service is. A conversation
/// whose folder is gone says so, and opens once the folder is back.
#[tokio::test]
async fn a_process_that_may_be_confined_starts_in_its_conversations_folder() {
    let h = Harness::new("normal").await;
    let root = h.root.path().canonicalize().unwrap();
    let (project, away) = (root.join("project"), root.join("away"));
    std::fs::create_dir(&project).unwrap();
    for (mode, confined) in [
        ("always-approve", false),
        ("always-approve-sandboxed", true),
        ("default", true),
    ] {
        let created = try_rpc(
            &h.client,
            "session.create",
            json!({"workspacePath": project, "agent": "grok", "permissionMode": mode}),
        )
        .await
        .unwrap();
        let started = h.jsonl("grok-argv.jsonl").pop().unwrap()["cwd"].clone();
        assert_eq!(started == json!(project), confined, "{mode}: {started}");
        let session_id = &created["snapshot"]["sessionId"];
        h.close_session(session_id).await;
        if confined {
            std::fs::rename(&project, &away).unwrap();
            let refused = try_rpc(&h.client, "session.open", json!({"sessionId": session_id}))
                .await
                .unwrap_err();
            let said = format!(
                "The conversation's folder is not there: {}",
                project.display()
            );
            assert!(refused.contains(&said), "{mode}: {refused}");
            std::fs::rename(&away, &project).unwrap();
        }
        let opened = h.open(session_id).await;
        assert_eq!(option_value(h.permission(&opened["snapshot"])), mode);
        h.close_session(session_id).await;
    }
    h.stop().await;
}

#[tokio::test]
async fn default_sends_off_before_any_user_prompt_and_does_not_create_a_turn() {
    let h = Harness::new("normal").await;
    let created = h.create(Some("default")).await.expect("create asking");
    // Asking keeps whatever sandbox the user configured, as it always has.
    assert_eq!(h.sandboxes(), [Value::Null]);
    let session_id = &created["snapshot"]["sessionId"];
    assert_eq!(option_value(h.permission(&created["snapshot"])), "default");
    assert!(
        !h.latest_argv().iter().any(|arg| arg == "--always-approve"),
        "asking must not start with --always-approve: {:?}",
        h.latest_argv()
    );
    assert_eq!(h.prompts(), ["/always-approve off"]);
    assert!(
        created["snapshot"]["turns"].as_array().unwrap().is_empty(),
        "setup must not create a user turn: {}",
        created["snapshot"]["turns"]
    );
    let events = h.events_after(session_id, 0).await;
    let kinds: Vec<_> = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|event| event["event"]["type"].as_str())
        .collect();
    assert!(
        !kinds.contains(&"turn_started"),
        "setup must not emit turn_started: {kinds:?}"
    );
    assert!(
        !events.to_string().contains("/always-approve off"),
        "setup prompt must stay out of user-turn history: {events}"
    );
    h.stop().await;
}

#[tokio::test]
async fn asking_survives_restore_and_off_precedes_the_next_user_prompt() {
    let mut h = Harness::new("normal").await;
    let created = h.create(Some("default")).await.expect("create asking");
    let session_id = created["snapshot"]["sessionId"].clone();
    h.close_session(&session_id).await;
    let opened = h.open(&session_id).await;
    assert_eq!(option_value(h.permission(&opened["snapshot"])), "default");
    assert_eq!(h.prompts(), ["/always-approve off", "/always-approve off"]);
    assert!(
        !opened["snapshot"]
            .to_string()
            .contains("REPLAYED_SETUP_MUST_NOT_SURFACE"),
        "load replay must not become session history: {}",
        opened["snapshot"]
    );
    h.start_turn(&session_id, "just chatting").await;
    h.turn_completed().await;
    assert_eq!(
        h.prompts(),
        [
            "/always-approve off".to_owned(),
            "/always-approve off".to_owned(),
            "just chatting".to_owned()
        ]
    );
    h.stop().await;
}

#[tokio::test]
async fn off_error_refuses_setup_and_kills_the_process() {
    let h = Harness::new("fail-off").await;
    let error = h
        .create(Some("default"))
        .await
        .expect_err("failed off command must refuse setup");
    assert!(
        error.contains("permission setup") || error.contains("/always-approve off"),
        "unexpected create failure: {error}"
    );
    h.assert_grok_stopped().await;
    h.stop().await;
}

#[tokio::test]
async fn off_timeout_refuses_setup_and_kills_the_process() {
    let h = Harness::new("hang-off").await;
    let error = h
        .create(Some("default"))
        .await
        .expect_err("hanging off command must refuse setup");
    assert!(
        error.contains("timed out") || error.contains("timeout"),
        "unexpected create failure: {error}"
    );
    h.assert_grok_stopped().await;
    h.stop().await;
}

#[tokio::test]
async fn yolo_true_cannot_override_asking_and_edits_allow_and_deny() {
    let mut h = Harness::new("normal").await;
    let created = h.create(Some("default")).await.expect("create asking");
    let session_id = created["snapshot"]["sessionId"].clone();
    assert_eq!(option_value(h.permission(&created["snapshot"])), "default");

    h.start_turn(&session_id, "write note.txt").await;
    let allow = h.approval().await;
    assert_eq!(
        option_value(h.permission(&h.snapshot(&session_id).await)),
        "default"
    );
    assert_eq!(
        allow.params["title"],
        format!("Write `{}/note.txt`", h.root.path().display())
    );
    assert_eq!(allow.params["detail"]["tool"]["type"], "file_changes");
    h.answer(allow, "allow-once").await;
    h.turn_completed().await;
    assert_eq!(
        std::fs::read_to_string(h.root.path().join("note.txt")).unwrap(),
        "hi\n"
    );
    assert_eq!(
        option_value(h.permission(&h.snapshot(&session_id).await)),
        "default"
    );

    std::fs::remove_file(h.root.path().join("note.txt")).unwrap();
    h.start_turn(&session_id, "write note.txt again").await;
    let deny = h.approval().await;
    h.answer(deny, "reject-once").await;
    h.turn_completed().await;
    assert!(
        !h.root.path().join("note.txt").exists(),
        "denied edit must not write the file"
    );

    h.start_turn(&session_id, "run ls").await;
    h.turn_completed().await;
    let edits = h.jsonl("grok-edits.jsonl");
    assert!(
        edits
            .iter()
            .any(|row| row["kind"] == "ls" && row["applied"] == true),
        "command execution still must not ask: {edits:?}"
    );
    assert_eq!(
        h.prompts()[0],
        "/always-approve off",
        "off must precede user prompts: {:?}",
        h.prompts()
    );
    h.stop().await;
}

#[tokio::test]
async fn ambiguous_setup_results_and_callbacks_never_claim_asking() {
    for scenario in [
        "tokens-off",
        "missing-usage-off",
        "cancelled-off",
        "callback-off",
        "malformed-off",
        "unified-model-off",
        "unified-usage-off",
        "unified-bare-off",
    ] {
        let h = Harness::new(scenario).await;
        let error = h.create(Some("default")).await.expect_err(scenario);
        assert!(error.contains("permission setup"), "{scenario}: {error}");
        h.assert_grok_stopped().await;
        assert!(!h.root.path().join("note.txt").exists());
        h.stop().await;
    }
}

/// 2.0.6 answers `/always-approve` with the prompt's id alone. Asking starts
/// with it, and a live change takes it both ways.
#[tokio::test]
async fn a_2x_answer_to_the_command_starts_and_changes_asking() {
    let mut h = Harness::new("unified").await;
    let created = h.create(Some("default")).await.expect("create asking");
    let session = created["snapshot"]["sessionId"].clone();
    assert_eq!(option_value(h.approval_option(&created["snapshot"])), "ask");
    assert_eq!(h.prompts(), ["/always-approve off"]);
    h.start_turn(&session, "write note.txt").await;
    let allow = h.approval().await;
    h.answer(allow, "allow-once").await;
    h.turn_completed().await;
    let changed = h.set_approval(&session, "auto").await.expect("auto");
    assert_eq!(option_value(h.approval_option(&changed)), "auto");
    let changed = h.set_approval(&session, "ask").await.expect("ask");
    assert_eq!(option_value(h.approval_option(&changed)), "ask");
    assert_eq!(
        h.prompts(),
        [
            "/always-approve off",
            "write note.txt",
            "/always-approve on",
            "/always-approve off",
        ]
    );
    h.stop().await;
}

/// 1.0.52: `_x.ai/hooks/run` answered with an error lets the tool run.
/// A deny holds, and the failed update's sentence stays on the tool row
/// even when `rawInput` arrived without `rawOutput`.
#[tokio::test]
async fn a_client_hook_deny_holds_and_the_tool_row_keeps_the_line() {
    let mut h = Harness::new("normal").await;
    let created = h.create(None).await.expect("create");
    let session = created["snapshot"]["sessionId"].clone();
    h.start_turn(&session, "run the hooked command").await;
    h.turn_completed().await;
    let answers = h.jsonl("grok-hooks.jsonl");
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert_eq!(answers[0]["decision"], "deny");
    assert!(answers[0]["error"].is_null(), "{answers:?}");
    assert!(
        !h.root.path().join("hook-marker.txt").exists(),
        "a deny must not fail open"
    );
    let events = h.events_after(&session, 0).await;
    let line = events["events"].as_array().unwrap().iter().find(|event| {
        event["event"]["detail"]["output"]["text"]
            .as_str()
            .is_some_and(|text| text.contains("Hook denied: probe denies shell"))
    });
    assert!(line.is_some(), "the deny line is missing: {events}");
    h.stop().await;
}

/// 1.0.52: `/always-approve on|off` is per session and does not move the
/// process. Full access switched to ask still reopens with `GROK_SANDBOX=off`.
#[tokio::test]
async fn ask_and_auto_switch_without_a_new_process_and_survive_reopen() {
    let mut h = Harness::new("normal").await;
    let created = h.create(Some("always-approve")).await.expect("create");
    let session = created["snapshot"]["sessionId"].clone();
    assert_eq!(
        option_value(h.approval_option(&created["snapshot"])),
        "auto"
    );
    assert_eq!(
        h.approval_option(&created["snapshot"])["changeBehavior"],
        "live"
    );
    assert_eq!(
        h.permission(&created["snapshot"])["changeBehavior"],
        "new_session"
    );

    let changed = h.set_approval(&session, "ask").await.expect("ask");
    assert_eq!(option_value(h.approval_option(&changed)), "ask");
    assert_eq!(option_value(h.permission(&changed)), "always-approve");
    assert_eq!(h.prompts(), ["/always-approve off"]);
    assert_eq!(h.sandboxes(), [json!("off")]);

    h.start_turn(&session, "write note.txt").await;
    let allow = h.approval().await;
    h.answer(allow, "allow-once").await;
    h.turn_completed().await;
    assert_eq!(
        std::fs::read_to_string(h.root.path().join("note.txt")).unwrap(),
        "hi\n"
    );

    let changed = h.set_approval(&session, "auto").await.expect("auto");
    assert_eq!(option_value(h.approval_option(&changed)), "auto");
    assert_eq!(
        h.prompts(),
        [
            "/always-approve off".to_owned(),
            "write note.txt".to_owned(),
            "/always-approve on".to_owned()
        ]
    );
    assert_eq!(h.sandboxes(), [json!("off")]);
    std::fs::remove_file(h.root.path().join("note.txt")).unwrap();
    h.start_turn(&session, "write note.txt again").await;
    h.turn_completed().await;
    assert!(
        !h.root.path().join("note.txt").exists(),
        "auto-approve does not take the write path that asks"
    );

    h.close_session(&session).await;
    let opened = h.open(&session).await;
    assert_eq!(
        option_value(h.permission(&opened["snapshot"])),
        "always-approve"
    );
    assert_eq!(option_value(h.approval_option(&opened["snapshot"])), "auto");
    assert_eq!(h.sandboxes(), [json!("off"), json!("off")]);
    assert_eq!(
        h.prompts(),
        [
            "/always-approve off".to_owned(),
            "write note.txt".to_owned(),
            "/always-approve on".to_owned(),
            "write note.txt again".to_owned()
        ],
        "reopening an auto conversation must not send off: {:?}",
        h.prompts()
    );
    h.stop().await;
}

/// Asking's process does not set `GROK_SANDBOX`. Turning auto on must not
/// reopen as full access, which would force the sandbox off.
#[tokio::test]
async fn asking_launch_can_turn_auto_on_without_forcing_the_sandbox_off() {
    let h = Harness::new("normal").await;
    let created = h.create(Some("default")).await.expect("create asking");
    let session = created["snapshot"]["sessionId"].clone();
    assert_eq!(option_value(h.approval_option(&created["snapshot"])), "ask");
    assert_eq!(h.sandboxes(), [Value::Null]);
    let changed = h.set_approval(&session, "auto").await.expect("auto");
    assert_eq!(option_value(h.approval_option(&changed)), "auto");
    assert_eq!(option_value(h.permission(&changed)), "default");
    assert_eq!(
        h.prompts(),
        [
            "/always-approve off".to_owned(),
            "/always-approve on".to_owned()
        ]
    );
    assert_eq!(h.sandboxes(), [Value::Null]);
    h.close_session(&session).await;
    let opened = h.open(&session).await;
    assert_eq!(option_value(h.permission(&opened["snapshot"])), "default");
    assert_eq!(option_value(h.approval_option(&opened["snapshot"])), "auto");
    assert_eq!(h.sandboxes(), [Value::Null, Value::Null]);
    assert_eq!(
        h.prompts().last().map(String::as_str),
        Some("/always-approve on"),
        "reopen applies auto without a new sandbox: {:?}",
        h.prompts()
    );
    assert!(
        !h.latest_argv().iter().any(|arg| arg == "--always-approve"),
        "reopen must not take the full-access flag: {:?}",
        h.latest_argv()
    );
    h.stop().await;
}

/// A live switch that is not the zero-token command leaves the session up
/// and the recorded approval where it was. Startup still refuses the session.
#[tokio::test]
async fn a_failed_live_switch_keeps_the_session() {
    let h = Harness::new("fail-off").await;
    let created = h
        .create(Some("always-approve"))
        .await
        .expect("auto launch sends no off");
    let session = created["snapshot"]["sessionId"].clone();
    let error = h
        .set_approval(&session, "ask")
        .await
        .expect_err("off fails");
    assert!(
        error.contains("permission change"),
        "unexpected failure: {error}"
    );
    assert_eq!(
        option_value(h.approval_option(&h.snapshot(&session).await)),
        "auto"
    );
    assert!(h.grok_alive(), "a failed live switch must not stop Grok");
    h.stop().await;
}

/// The sandbox is still a new session. The live control is only ask/auto.
#[tokio::test]
async fn the_sandbox_mode_still_requires_a_new_session() {
    let h = Harness::new("normal").await;
    let created = h.create(Some("always-approve")).await.expect("create");
    let session = created["snapshot"]["sessionId"].clone();
    let error = try_rpc(
        &h.client,
        "session.setConfigOption",
        json!({"sessionId": session, "configId": "permission_mode", "value": "always-approve-sandboxed"}),
    )
    .await
    .expect_err("sandbox is not live");
    assert!(error.contains("new session"), "unexpected failure: {error}");
    assert_eq!(h.sandboxes(), [json!("off")]);
    h.stop().await;
}

/// An announcement that arrives while the session is opening is a notice.
/// It opens no turn, a repeated id is one row, and the call-to-action is not
/// copied.
#[tokio::test]
async fn an_opening_announcement_is_a_notice_and_opens_no_turn() {
    let h = Harness::new("normal").await;
    let created = h.create(Some("always-approve")).await.expect("create");
    let session = &created["snapshot"]["sessionId"];
    assert!(created["snapshot"]["turns"].as_array().unwrap().is_empty());
    let events = h.events_after(session, 0).await;
    let notes: Vec<&Value> = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["event"]["type"] == "announcement")
        .collect();
    assert_eq!(notes.len(), 2, "{events}");
    assert!(
        notes.iter().all(|event| event.get("turnId").is_none()),
        "an announcement opens no turn: {notes:?}"
    );
    let dismissible = notes
        .iter()
        .find(|event| event["event"]["id"] == "grok-fixture-note")
        .expect("dismissible note");
    assert_eq!(dismissible["event"]["title"], "Fixture note");
    assert_eq!(dismissible["event"]["message"], "Shown once");
    assert_eq!(dismissible["event"]["severity"], "info");
    assert_eq!(dismissible["event"]["dismissible"], true);
    let plain = notes
        .iter()
        .find(|event| event["event"]["id"] == "grok-fixture-plain")
        .expect("plain note");
    assert!(plain["event"].get("dismissible").is_none());
    assert!(
        !events.to_string().contains("example.invalid"),
        "the call to action stays out of the transcript: {events}"
    );
    let kinds: Vec<_> = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|event| event["event"]["type"].as_str())
        .collect();
    assert!(!kinds.contains(&"turn_started"), "{kinds:?}");
    h.stop().await;
}

/// Plan mode is a live choice beside the launch-time permission mode: set with
/// `session/set_mode`, and followed when the model leaves Plan on its own.
#[tokio::test]
async fn plan_mode_is_set_live_and_follows_the_model_leaving_it() {
    let mut h = Harness::new("normal").await;
    let created = h.create(None).await.unwrap();
    let session = created["snapshot"]["sessionId"].clone();
    let mode = |snapshot: &Value| -> Value {
        snapshot["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|option| option["id"] == "mode")
            .cloned()
            .expect("Grok offers a mode")
    };
    let offered = mode(&created["snapshot"]);
    assert_eq!(option_value(&offered), "default");
    assert_eq!(offered["changeBehavior"], "live");
    let choices: Vec<&str> = offered["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|choice| choice["value"].as_str().unwrap())
        .collect();
    assert_eq!(choices, ["default", "plan"]);

    let changed = rpc(
        &h.client,
        "session.setConfigOption",
        json!({"sessionId": session, "configId": "mode", "value": "plan"}),
    )
    .await;
    let planned = changed["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == "mode")
        .unwrap()
        .clone();
    assert_eq!(option_value(&planned), "plan");
    assert_eq!(h.jsonl("grok-modes.jsonl"), [json!({"modeId": "plan"})]);
    // The permission mode chosen at launch is untouched.
    let snapshot = rpc(&h.client, "session.snapshot", json!({"sessionId": session})).await;
    assert_eq!(option_value(h.permission(&snapshot)), "always-approve");
    assert_eq!(option_value(&mode(&snapshot)), "plan");

    h.start_turn(&session, "leave plan and build").await;
    h.turn_completed().await;
    let snapshot = rpc(&h.client, "session.snapshot", json!({"sessionId": session})).await;
    assert_eq!(option_value(&mode(&snapshot)), "default");
}

/// The conversation's events once `turns` turns have ended.
async fn events_after_turns(h: &mut Harness, session: &Value, turns: usize) -> Vec<Value> {
    timeout(Duration::from_secs(10), async {
        loop {
            // Read from the journal; the pushed copies only need draining.
            while let Some(inbound) = h.inbox.try_recv() {
                if let RpcInbound::Request(request) = inbound {
                    panic!("unexpected callback: {request:?}");
                }
            }
            let events = h.events_after(session, 0).await["events"]
                .as_array()
                .unwrap()
                .clone();
            if events
                .iter()
                .filter(|event| event["event"]["type"] == "turn_completed")
                .count()
                >= turns
            {
                return events;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the turns end")
}

fn of_type<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|event| event["event"]["type"] == kind)
        .collect()
}

fn text_of(events: &[Value], turn: &Value) -> String {
    of_type(events, "agent_message_chunk")
        .iter()
        .filter(|event| &event["turnId"] == turn)
        .map(|event| event["event"]["text"].as_str().unwrap())
        .collect()
}

fn last_tool<'a>(events: &'a [Value], tool_call_id: &str) -> &'a Value {
    of_type(events, "tool_call")
        .into_iter()
        .rev()
        .find(|event| event["event"]["tool_call_id"] == tool_call_id)
        .unwrap()
}

/// A command Grok moves to the background keeps reporting into its own turn,
/// and the reply Grok begins when it finishes is a turn the Agent began,
/// labelled with what finished.
#[tokio::test]
async fn a_background_task_reply_from_grok_is_its_own_turn() {
    let mut h = Harness::new("normal").await;
    let created = h.create(None).await.unwrap();
    let session = created["snapshot"]["sessionId"].clone();
    let turn = h.start_turn(&session, "run the long job").await["turnId"].clone();
    h.turn_completed().await;
    let events = events_after_turns(&mut h, &session, 2).await;
    let started = of_type(&events, "turn_started");
    assert_eq!(started.len(), 2);
    let own = started[1];
    assert_ne!(own["turnId"], turn);
    assert_eq!(
        own["event"]["origin"],
        json!({"type": "background_task", "summary": "Background task \"call_long\" completed (exit code: 0)."})
    );
    assert_eq!(text_of(&events, &own["turnId"]), "The slow job finished.");
    // The backgrounded command finished in the turn that started it.
    let finished = last_tool(&events, "call_long");
    assert_eq!(finished["turnId"], turn);
    assert_eq!(finished["event"]["status"], "completed");
    let detail = &finished["event"]["detail"];
    assert_eq!(detail["command"], "sleep 18 && echo LONG-DONE");
    assert_eq!(detail["exit_code"], 0);
    assert_eq!(detail["output"]["text"], "LONG-DONE\n");
    assert_eq!(detail["duration_ms"], 18_007);
    let snapshot = h.snapshot(&session).await;
    assert_eq!(snapshot["runtime"], "ready");
}

/// A command that finishes during a later turn: Grok queues its reminder
/// behind that turn's prompt and begins it after finishing the prompt but
/// before answering it. The later turn ends there, with its own words only,
/// and Grok's reply is the next turn.
#[tokio::test]
async fn a_task_finishing_during_a_turn_is_answered_in_the_next_one() {
    let mut h = Harness::new("normal").await;
    let created = h.create(None).await.unwrap();
    let session = created["snapshot"]["sessionId"].clone();
    let first = h.start_turn(&session, "start the held job").await["turnId"].clone();
    h.turn_completed().await;
    let second = h.start_turn(&session, "wait for the held job").await["turnId"].clone();
    // The fixture ends the prompt, pauses, then sends the held job's answer.
    // Three completed turns can be visible before that answer is.
    let events = timeout(Duration::from_secs(10), async {
        loop {
            let events = events_after_turns(&mut h, &session, 3).await;
            let started = of_type(&events, "turn_started");
            if started.len() >= 3
                && text_of(&events, &started[2]["turnId"]) == "The held job finished."
            {
                return events;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the held job's answer arrives in its own turn");
    let started = of_type(&events, "turn_started");
    let completed = of_type(&events, "turn_completed");
    assert_eq!(started.len(), 3, "{started:#?}");
    assert_eq!(completed.len(), 3, "each turn ends once: {completed:#?}");
    let own = started[2];
    assert_eq!(
        own["event"]["origin"],
        json!({"type": "background_task", "summary": "Background task \"call_held\" completed (exit code: 0)."})
    );
    // The second turn ended before Grok's own began.
    let position = |wanted: &Value| events.iter().position(|event| event == wanted).unwrap();
    assert_eq!(completed[1]["turnId"], second);
    assert_eq!(completed[1]["event"]["status"], "completed");
    assert!(position(completed[1]) < position(own));
    assert_eq!(text_of(&events, &second), "Still waiting.");
    assert_eq!(text_of(&events, &own["turnId"]), "The held job finished.");
    assert_eq!(completed[2]["turnId"], own["turnId"]);
    // The command's end reached the turn that started it, under the name
    // Grok gave it when it moved to the background.
    let finished = last_tool(&events, "call_held");
    assert_eq!(finished["turnId"], first);
    assert_eq!(finished["event"]["status"], "completed");
    assert_eq!(
        finished["event"]["title"],
        "[bg] sleep 18 && echo HELD-DONE (call_held)"
    );
    assert_eq!(finished["event"]["detail"]["output"]["text"], "HELD-DONE\n");
    let snapshot = h.snapshot(&session).await;
    assert_eq!(snapshot["runtime"], "ready");
    let statuses: Vec<&Value> = snapshot["turns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|turn| &turn["status"])
        .collect();
    assert_eq!(statuses, ["completed", "completed", "completed"]);
    // A message sent now is an ordinary turn.
    let next = h.start_turn(&session, "thanks").await["turnId"].clone();
    let events = events_after_turns(&mut h, &session, 4).await;
    assert_eq!(of_type(&events, "turn_completed")[3]["turnId"], next);
}

/// A command Grok moved to the background is in the task strip, and stopping
/// it there kills it (`_x.ai/task/kill`): the strip shows it stopped, its row
/// is cancelled in the turn that started it, and Grok's reply to the stop is a
/// turn of its own.
#[tokio::test]
async fn a_background_command_can_be_stopped_from_the_task_strip() {
    let mut h = Harness::new("normal").await;
    let created = h.create(None).await.unwrap();
    let session = created["snapshot"]["sessionId"].clone();
    let first = h.start_turn(&session, "start the held job").await["turnId"].clone();
    h.turn_completed().await;
    let snapshot = h.snapshot(&session).await;
    let tasks = &snapshot["tasks"];
    assert_eq!(tasks["items"][0]["id"], "call_held", "{tasks}");
    assert_eq!(tasks["items"][0]["status"], "running");
    assert_eq!(tasks["items"][0]["originTurnId"], first);
    assert_eq!(tasks["items"][0]["summary"], "sleep 18 && echo HELD-DONE");
    assert_eq!(tasks["liveBackground"][0]["id"], "call_held");
    assert_eq!(tasks["observing"], true);

    let stopped = rpc(
        &h.client,
        "task.stop",
        json!({"sessionId": session, "taskId": "call_held"}),
    )
    .await;
    assert_eq!(stopped["accepted"], true);
    assert_eq!(h.jsonl("grok-kills.jsonl")[0]["taskId"], "call_held");
    let events = events_after_turns(&mut h, &session, 2).await;
    let snapshot = h.snapshot(&session).await;
    let tasks = &snapshot["tasks"];
    assert_eq!(tasks["items"][0]["status"], "killed", "{tasks}");
    assert!(tasks["liveBackground"].as_array().unwrap().is_empty());
    let row = last_tool(&events, "call_held");
    assert_eq!(row["turnId"], first);
    assert_eq!(row["event"]["status"], "cancelled");
    let own = of_type(&events, "turn_started")[1];
    assert_eq!(
        own["event"]["origin"],
        json!({"type": "background_task", "summary": "Background task \"call_held\" completed (terminated by signal killed)."})
    );
    assert_eq!(
        text_of(&events, &own["turnId"]),
        "The held job was stopped."
    );
    // Only a running command of this live conversation can be stopped.
    let again = try_rpc(
        &h.client,
        "task.stop",
        json!({"sessionId": session, "taskId": "call_held"}),
    )
    .await;
    assert!(again.unwrap_err().contains("not running"));
}

/// The Grok processes started, by pid, and the `GROK_SANDBOX` each ran with.
fn started(h: &Harness) -> Vec<(u64, Value)> {
    h.jsonl("grok-argv.jsonl")
        .into_iter()
        .filter(|row| {
            row["argv"]
                .as_array()
                .is_some_and(|argv| argv.last().and_then(Value::as_str) == Some("stdio"))
        })
        .map(|row| (row["pid"].as_u64().unwrap(), row["sandbox"].clone()))
        .collect()
}

/// Grok Build conversations of one permission mode share a process:
/// a second one starts none and is a session of its own there; closing one
/// closes only its session and the other goes on; the last one to close ends
/// the process. Another mode, fixed per process, runs its own.
#[tokio::test]
async fn conversations_of_one_mode_share_a_grok_process() {
    let h = Harness::new("normal").await;
    let first = h.create(Some("always-approve")).await.expect("first");
    let second = h.create(Some("always-approve")).await.expect("second");
    let processes = started(&h);
    assert_eq!(processes.len(), 1, "one process for both: {processes:?}");
    let sessions: Vec<Value> = h
        .jsonl("grok-sessions.jsonl")
        .into_iter()
        .map(|row| row["sessionId"].clone())
        .collect();
    assert_eq!(
        sessions,
        [
            json!("grok-fixture-session"),
            json!("grok-fixture-session-2")
        ]
    );

    let sandboxed = h
        .create(Some("always-approve-sandboxed"))
        .await
        .expect("sandboxed");
    let processes = started(&h);
    assert_eq!(processes.len(), 2, "the sandbox is fixed per process");
    assert_eq!(processes[1].1, json!("workspace"));

    let first_id = first["snapshot"]["sessionId"].clone();
    let second_id = second["snapshot"]["sessionId"].clone();
    h.close_session(&first_id).await;
    assert_eq!(
        h.jsonl("grok-closed.jsonl"),
        [json!({"sessionId": "grok-fixture-session"})]
    );
    h.start_turn(&second_id, "ls").await;
    timeout(Duration::from_secs(5), async {
        while !h.prompts().contains(&"ls".to_owned()) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the other conversation's prompt reaches the shared process");
    h.close_session(&second_id).await;
    h.close_session(&sandboxed["snapshot"]["sessionId"]).await;
    for (pid, _) in started(&h) {
        timeout(Duration::from_secs(5), async {
            while std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
                stat.rsplit_once(')')
                    .and_then(|(_, rest)| rest.split_whitespace().next())
                    != Some("Z")
            }) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("process {pid} outlived its last conversation"));
    }
    h.stop().await;
}

/// The process is shared, so its launch cannot carry one conversation's
/// model and effort: each session is set to what its conversation asked for.
#[tokio::test]
async fn a_shared_process_sets_each_sessions_model_in_the_session() {
    let h = Harness::new("normal").await;
    let created = try_rpc(
        &h.client,
        "session.create",
        json!({"workspacePath": h.root.path(), "agent": "grok",
               "model": "grok-4.5", "reasoningEffort": "low"}),
    )
    .await
    .expect("create");
    assert!(
        !h.latest_argv()
            .iter()
            .any(|arg| arg == "--model" || arg == "--reasoning-effort"),
        "{:?}",
        h.latest_argv()
    );
    assert_eq!(
        h.jsonl("grok-models.jsonl"),
        [json!({"sessionId": "grok-fixture-session", "modelId": "grok-4.5", "effort": "low"})]
    );
    h.close_session(&created["snapshot"]["sessionId"]).await;
    h.stop().await;
}

/// 1.0.52: `--disable-web-search` before `agent` is its own process. Omitted
/// and true stay on and share. Reopen of an off conversation sends the flag
/// again. A live change is refused. Another Agent cannot be told search is off.
#[tokio::test]
async fn web_search_off_is_its_own_process_and_reopens_off() {
    let h = Harness::new("normal").await;
    let off = h.create_web(Some(false)).await.expect("off");
    let off_argv = h.latest_argv();
    let agent = off_argv
        .iter()
        .position(|arg| arg == "agent")
        .expect("agent");
    assert!(agent > 0, "{off_argv:?}");
    assert_eq!(off_argv[agent - 1], "--disable-web-search");
    assert_eq!(off_argv.last().map(String::as_str), Some("stdio"));
    let off_option = h.web_search_option(&off["snapshot"]);
    assert_eq!(off_option["currentValue"], false);
    assert_eq!(off_option["changeBehavior"], "new_session");
    assert!(off_option["category"].is_null());
    let off_pid = started(&h)[0].0;

    let on = h.create(None).await.expect("omitted stays on");
    assert_eq!(
        started(&h).len(),
        2,
        "search on does not share the off process"
    );
    assert!(
        !h.latest_argv()
            .iter()
            .any(|arg| arg == "--disable-web-search"),
        "{:?}",
        h.latest_argv()
    );
    assert_eq!(h.web_search_option(&on["snapshot"])["currentValue"], true);

    let explicit = h.create_web(Some(true)).await.expect("explicit on");
    assert_eq!(started(&h).len(), 2, "true shares the search-on process");
    assert_eq!(
        h.web_search_option(&explicit["snapshot"])["currentValue"],
        true
    );

    let second_off = h.create_web(Some(false)).await.expect("second off");
    assert_eq!(started(&h).len(), 2, "search off shares its own process");
    assert_eq!(
        h.web_search_option(&second_off["snapshot"])["currentValue"],
        false
    );

    let session = off["snapshot"]["sessionId"].clone();
    let denied = try_rpc(
        &h.client,
        "session.setConfigOption",
        json!({"sessionId": session, "configId": "web_search", "value": true}),
    )
    .await
    .expect_err("web search is fixed per process");
    assert!(denied.contains("requires a new session"), "{denied}");
    let unchanged = h.snapshot(&session).await;
    assert_eq!(h.web_search_option(&unchanged)["currentValue"], false);

    h.close_session(&session).await;
    h.close_session(&second_off["snapshot"]["sessionId"]).await;
    timeout(Duration::from_secs(5), async {
        while std::fs::read_to_string(format!("/proc/{off_pid}/stat")).is_ok_and(|stat| {
            stat.rsplit_once(')')
                .and_then(|(_, rest)| rest.split_whitespace().next())
                != Some("Z")
        }) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the search-off process ends when its conversations close");

    let reopened = h.open(&session).await;
    assert_eq!(started(&h).len(), 3, "reopen starts a process of its own");
    let again = h.latest_argv();
    let agent = again.iter().position(|arg| arg == "agent").expect("agent");
    assert_eq!(again[agent - 1], "--disable-web-search", "{again:?}");
    assert_eq!(
        h.web_search_option(&reopened["snapshot"])["currentValue"],
        false
    );

    let refused = try_rpc(
        &h.client,
        "session.create",
        json!({
            "workspacePath": h.root.path(),
            "agent": "codex",
            "webSearch": false
        }),
    )
    .await
    .expect_err("codex has no web-search flag");
    assert!(
        refused.contains("this Agent has no web search switch"),
        "{refused}"
    );
    h.stop().await;
}

/// 1.0.89: `_meta.autoMode` is per session. It shares the asking process,
/// sends no `--always-approve` and no `/always-approve`, and cannot be
/// switched live. `session/load` sends `autoMode` again.
#[tokio::test]
async fn auto_review_shares_the_asking_process_and_is_not_a_live_switch() {
    let h = Harness::new("normal").await;
    let asking = h.create(Some("default")).await.expect("asking");
    let review = h.create(Some("auto-review")).await.expect("auto-review");
    assert_eq!(
        started(&h).len(),
        1,
        "auto-review shares the asking process"
    );
    assert!(
        !h.latest_argv()
            .iter()
            .any(|arg| arg == "--always-approve" || arg == "--sandbox"),
        "{:?}",
        h.latest_argv()
    );
    assert_eq!(h.sandboxes(), [Value::Null]);
    let sessions = h.jsonl("grok-sessions.jsonl");
    assert_eq!(sessions[0]["autoMode"], false);
    assert_eq!(sessions[1]["autoMode"], true);
    assert_eq!(
        option_value(h.permission(&review["snapshot"])),
        "auto-review"
    );
    assert_eq!(
        option_value(h.approval_option(&review["snapshot"])),
        "auto-review"
    );
    assert_eq!(h.prompts(), ["/always-approve off".to_owned()]);
    let review_id = review["snapshot"]["sessionId"].clone();
    let refused = h
        .set_approval(&review_id, "ask")
        .await
        .expect_err("auto-review is fixed");
    assert!(refused.contains("auto-review"), "{refused}");
    let asking_id = asking["snapshot"]["sessionId"].clone();
    h.set_approval(&asking_id, "auto")
        .await
        .expect("asking can switch");
    h.close_session(&review_id).await;
    let opened = h.open(&review_id).await;
    assert_eq!(
        option_value(h.approval_option(&opened["snapshot"])),
        "auto-review"
    );
    let loads = h.jsonl("grok-loads.jsonl");
    assert_eq!(loads.last().unwrap()["autoMode"], true, "{loads:?}");
    assert_eq!(started(&h).len(), 1, "reopen stays on the asking process");
    h.stop().await;
}

/// Read-only, strict and minimal are process profiles. They start in ask,
/// without `--always-approve`, and a live auto stays on that profile.
#[tokio::test]
async fn sandbox_profiles_start_in_ask_without_always_approve() {
    for mode in ["read-only", "strict", "minimal"] {
        let h = Harness::new("normal").await;
        let created = h.create(Some(mode)).await.expect(mode);
        let argv = h.latest_argv();
        let agent = argv.iter().position(|arg| arg == "agent").expect("agent");
        assert!(agent >= 2, "{argv:?}");
        assert_eq!(argv[agent - 2], "--sandbox");
        assert_eq!(argv[agent - 1], mode);
        assert!(
            !argv.iter().any(|arg| arg == "--always-approve"),
            "{argv:?}"
        );
        assert_eq!(h.sandboxes(), [json!(mode)]);
        assert_eq!(option_value(h.permission(&created["snapshot"])), mode);
        assert_eq!(option_value(h.approval_option(&created["snapshot"])), "ask");
        assert_eq!(h.prompts(), ["/always-approve off".to_owned()]);
        let session = created["snapshot"]["sessionId"].clone();
        h.set_approval(&session, "auto").await.expect("live auto");
        assert_eq!(
            h.prompts(),
            [
                "/always-approve off".to_owned(),
                "/always-approve on".to_owned()
            ]
        );
        assert_eq!(h.sandboxes(), [json!(mode)]);
        assert_eq!(started(&h).len(), 1);
        let choice = h.permission(&created["snapshot"])["choices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|choice| choice["value"] == mode)
            .unwrap();
        let sentence = choice["description"].as_str().unwrap();
        assert!(sentence.starts_with("Blocks "), "{mode}: {sentence}");
        h.stop().await;
    }
}
