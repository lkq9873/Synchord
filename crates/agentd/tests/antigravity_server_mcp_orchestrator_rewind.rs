//! Integration tests for Antigravity session MCP (desktop + team tools),
//! 2.34.0+ custom Orchestrator plan/execution models, and rewind with file
//! restoration (`a-rewind`).
#![cfg(unix)]

use std::{
    collections::VecDeque, os::unix::fs::PermissionsExt, path::PathBuf, process::Stdio,
    time::Duration,
};

use serde_json::{Value, json};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, RpcRequest, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const HANG: Duration = Duration::from_secs(30);
const PNG_1X1: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aEVEAAAAASUVORK5CYII=";

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    inbox: RpcInbox,
    events: Vec<Value>,
    requests: VecDeque<RpcRequest>,
}

impl Harness {
    async fn new(version_dir: &str, orchestrator_models: bool, browser_tools: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        if orchestrator_models {
            std::fs::write(root.path().join("fixture-orchestrator-models"), "").unwrap();
        }
        let server_dir = root.path().join(version_dir);
        std::fs::create_dir_all(&server_dir).unwrap();
        let fixture =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/antigravity-server.py");
        let wrapper = server_dir.join("language_server");
        std::fs::write(
            &wrapper,
            format!("#!/bin/sh\nexec python3 '{}' \"$@\"\n", fixture.display()),
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_ANTIGRAVITY_SERVER_PATH", &wrapper)
            .env("SYNCHORD_TEST_SESSION_LAUNCH_TIMEOUT_MS", "30000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let mut harness = Self {
            root,
            child,
            client,
            inbox,
            events: Vec::new(),
            requests: VecDeque::new(),
        };
        harness
            .call(
                "agentd.initialize",
                json!({"clientCapabilities": {"browserToolsV1": browser_tools}}),
            )
            .await;
        harness
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.try_call(method, params)
            .await
            .unwrap_or_else(|e| panic!("{method} failed: {e}"))
    }

    async fn try_call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        timeout(HANG, async {
            let client = self.client.clone();
            let pending = client.call(method, params);
            tokio::pin!(pending);
            loop {
                tokio::select! {
                    biased;
                    inbound = self.inbox.recv() => {
                        match inbound.expect("agentd inbox open") {
                            RpcInbound::Notification(note) => {
                                if note.method == "session.event" {
                                    self.events.push(note.params["event"].clone());
                                }
                            }
                            RpcInbound::Request(req) => self.requests.push_back(req),
                            RpcInbound::ProtocolError(_) => {}
                        }
                    }
                    res = &mut pending => {
                        return res.map_err(|e| e.to_string());
                    }
                }
            }
        })
        .await
        .expect("rpc call completed before timeout")
    }

    async fn next_request(&mut self) -> RpcRequest {
        if let Some(req) = self.requests.pop_front() {
            return req;
        }
        timeout(HANG, async {
            loop {
                match self.inbox.recv().await.expect("agentd inbox open") {
                    RpcInbound::Request(req) => return req,
                    RpcInbound::Notification(note) => {
                        if note.method == "session.event" {
                            self.events.push(note.params["event"].clone());
                        }
                    }
                    RpcInbound::ProtocolError(_) => {}
                }
            }
        })
        .await
        .expect("incoming request")
    }

    async fn until_turn_completed(&mut self, session_id: &Value, turn_id: &Value) {
        let mut cursor = self.events.len();
        timeout(HANG, async {
            loop {
                if self.events.iter().any(|ev| {
                    ev["sessionId"] == *session_id
                        && ev["turnId"] == *turn_id
                        && ev["event"]["type"] == "turn_completed"
                }) {
                    return;
                }
                match timeout(Duration::from_millis(40), self.inbox.recv()).await {
                    Ok(Some(RpcInbound::Notification(note))) => {
                        if note.method == "session.event" {
                            self.events.push(note.params["event"].clone());
                        }
                    }
                    Ok(Some(RpcInbound::Request(req))) => {
                        panic!("unexpected desktop request {} ({})", req.method, req.params)
                    }
                    Ok(Some(RpcInbound::ProtocolError(_))) => {}
                    Ok(None) => panic!("agentd closed while waiting for turn"),
                    Err(_) => {
                        let fetched = self
                            .call(
                                "session.events",
                                json!({"sessionId": session_id, "afterSeq": cursor}),
                            )
                            .await;
                        for ev in fetched["events"].as_array().unwrap() {
                            cursor = ev["seq"].as_u64().unwrap() as usize;
                            if !self
                                .events
                                .iter()
                                .any(|e| e["seq"] == ev["seq"] && e["sessionId"] == ev["sessionId"])
                            {
                                self.events.push(ev.clone());
                            }
                        }
                    }
                }
            }
        })
        .await
        .expect("turn completed");
    }

    fn fixture_requests(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("fixture-requests"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn mcp_calls(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("fixture-mcp-calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    async fn stop(mut self) {
        assert_eq!(
            std::fs::read_to_string(self.root.path().join("fixture-errors")).unwrap_or_default(),
            ""
        );
        self.call("agentd.shutdown", json!({})).await;
        assert!(
            timeout(Duration::from_secs(10), self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
}

fn option<'a>(snapshot: &'a Value, id: &str) -> &'a Value {
    snapshot["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == id)
        .unwrap_or_else(|| panic!("missing config option {id} in {snapshot}"))
}

#[tokio::test]
async fn desktop_mcp_runs_without_double_approval_attaches_screenshot_and_foreign_still_asks() {
    let mut h = Harness::new("2.34.0", false, true).await;
    let ws = h.root.path().join("ws");
    std::fs::create_dir(&ws).unwrap();

    // Start in `auto` mode: Antigravity's native MCP permission wait must be
    // auto-answered for Synchord's own nonced desktop server so the desktop only
    // handles its own `browser.prepare` -> `approval.request` -> `browser.execute`.
    let created = h
        .call(
            "session.create",
            json!({
                "agent": "antigravity",
                "transport": "antigravity_server",
                "workspacePath": ws,
                "model": "Gemini 3.6 Flash (Low)",
                "permissionMode": "auto"
            }),
        )
        .await;
    let sid = created["snapshot"]["sessionId"].clone();

    let t1 = h
        .call(
            "turn.start",
            json!({"sessionId": sid, "prompt": r#"MCP_CALL synchord_browser {"action":"screenshot","fullPage":false}"#}),
        )
        .await["turnId"]
        .clone();

    let prep = h.next_request().await;
    assert_eq!(prep.method, "browser.prepare");
    h.client
        .respond_success(
            prep.id,
            json!({"title":"Capture screenshot","detail":{"tool":{"type":"text","input":{"text":"Viewport"}}}}),
        )
        .await
        .unwrap();

    let ask = h.next_request().await;
    assert_eq!(ask.method, "approval.request");
    assert_ne!(
        ask.params["title"], "Antigravity wants to call an MCP tool",
        "native Antigravity MCP approval must be suppressed for Synchord's own server"
    );
    h.client
        .respond_success(ask.id, json!({"optionId": "accept"}))
        .await
        .unwrap();

    let exec = h.next_request().await;
    assert_eq!(exec.method, "browser.execute");
    h.client
        .respond_success(
            exec.id,
            json!({
                "success": true,
                "text": "Captured viewport",
                "imageDataUrl": format!("data:image/png;base64,{PNG_1X1}")
            }),
        )
        .await
        .unwrap();

    h.until_turn_completed(&sid, &t1).await;

    let evs = h
        .call("session.events", json!({"sessionId": sid, "afterSeq": 0}))
        .await["events"]
        .as_array()
        .unwrap()
        .clone();
    assert!(evs.iter().any(|ev| {
        ev["event"]["type"] == "tool_call"
            && ev["event"]["status"] == "completed"
            && ev["event"]["detail"]["type"] == "mcp"
            && ev["event"]["detail"]["tool"] == "synchord_browser"
            && ev["event"]["detail"]["images"]
                .as_array()
                .is_some_and(|imgs| imgs.len() == 1)
    }));

    // Switch to `full-access`: neither Antigravity nor Desktop asks!
    h.call(
        "session.setConfigOption",
        json!({"sessionId": sid, "configId": "permission_mode", "value": "full-access"}),
    )
    .await;
    let t2 = h
        .call(
            "turn.start",
            json!({"sessionId": sid, "prompt": r#"MCP_CALL synchord_browser {"action":"screenshot","fullPage":false}"#}),
        )
        .await["turnId"]
        .clone();
    let prep2 = h.next_request().await;
    assert_eq!(prep2.method, "browser.prepare");
    h.client
        .respond_success(
            prep2.id,
            json!({"title":"Capture screenshot","detail":{"tool":{"type":"text","input":{"text":"Viewport"}}}}),
        )
        .await
        .unwrap();
    let exec2 = h.next_request().await;
    assert_eq!(exec2.method, "browser.execute");
    h.client
        .respond_success(
            exec2.id,
            json!({"success": true, "text": "No prompt in full access"}),
        )
        .await
        .unwrap();
    h.until_turn_completed(&sid, &t2).await;

    // Back to `auto`: a foreign MCP permission wait STILL asks the desktop!
    h.call(
        "session.setConfigOption",
        json!({"sessionId": sid, "configId": "permission_mode", "value": "auto"}),
    )
    .await;
    let t3 = h
        .call(
            "turn.start",
            json!({"sessionId": sid, "prompt": "FOREIGN_MCP"}),
        )
        .await["turnId"]
        .clone();
    let foreign_ask = h.next_request().await;
    assert_eq!(foreign_ask.method, "approval.request");
    assert_eq!(foreign_ask.params["title"], "Run foreign MCP tool");
    h.client
        .respond_success(foreign_ask.id, json!({"optionId": "allow_once"}))
        .await
        .unwrap();
    h.until_turn_completed(&sid, &t3).await;

    h.call("session.close", json!({"sessionId": sid})).await;
    h.stop().await;
}

#[tokio::test]
async fn team_mcp_uses_tool_route_serves_list_and_reloads_with_new_server_name() {
    let mut h = Harness::new("2.34.0", false, false).await;
    let ws = h.root.path().join("ws");
    std::fs::create_dir(&ws).unwrap();

    let team_on = json!({
        "enabled": true,
        "members": [{"agent": "codex", "model": "fixture"}],
        "worktrees": false,
        "minutesPerHead": 7
    });
    let created = h
        .call(
            "session.create",
            json!({
                "agent": "antigravity",
                "transport": "antigravity_server",
                "workspacePath": ws,
                "model": "Gemini 3.6 Flash (Low)",
                "permissionMode": "auto",
                "team": team_on
            }),
        )
        .await;
    let sid = created["snapshot"]["sessionId"].clone();

    let team = h.call("team.get", json!({"sessionId": sid})).await["team"].clone();
    assert_eq!(team["leadRoute"], "tool");
    assert!(team.get("leadUnavailable").is_none());

    let t1 = h
        .call(
            "turn.start",
            json!({"sessionId": sid, "prompt": r#"MCP_CALL synchord_team {"action":"list"}"#}),
        )
        .await["turnId"]
        .clone();
    h.until_turn_completed(&sid, &t1).await;

    let calls = h.mcp_calls();
    assert_eq!(calls.len(), 1);
    let server1 = calls[0]["serverName"].as_str().unwrap().to_owned();
    assert!(server1.starts_with("synchord_team-"), "{server1}");
    assert_eq!(calls[0]["result"]["result"]["isError"], false);
    let roster: Value = serde_json::from_str(
        calls[0]["result"]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(roster["enabled"], true);
    assert_eq!(roster["minutesPerHead"], 7);
    assert_eq!(roster["members"][0]["member"], "codex-1");

    // Toggling off removes team MCP; toggling back on reloads the session and
    // binds a fresh unique serverName so Antigravity connects to the new bridge.
    h.call(
        "team.configure",
        json!({"sessionId": sid, "settings": {"enabled": false, "members": [{"agent": "codex", "model": "fixture"}], "worktrees": false, "minutesPerHead": 7}}),
    )
    .await;
    let team_off = h.call("team.get", json!({"sessionId": sid})).await["team"].clone();
    assert_eq!(team_off["settings"]["enabled"], false);

    h.call(
        "team.configure",
        json!({"sessionId": sid, "settings": team_on}),
    )
    .await;
    let t2 = h
        .call(
            "turn.start",
            json!({"sessionId": sid, "prompt": r#"MCP_CALL synchord_team {"action":"list"}"#}),
        )
        .await["turnId"]
        .clone();
    h.until_turn_completed(&sid, &t2).await;

    let calls = h.mcp_calls();
    assert_eq!(calls.len(), 2);
    let server2 = calls[1]["serverName"].as_str().unwrap().to_owned();
    assert_ne!(server1, server2);

    h.stop().await;
}

#[tokio::test]
async fn orchestrator_stays_hardcoded_below_2_34_and_custom_plan_exec_works_on_2_34_plus() {
    // 1) < 2.34.0 keeps the 3 fixed Orchestrator entries and rejects startChoices.
    let mut old = Harness::new("2.33.0", true, false).await;
    let old_ws = old.root.path().join("ws");
    std::fs::create_dir(&old_ws).unwrap();
    let old_agents = old.call("agent.list", json!({})).await["agents"]
        .as_array()
        .unwrap()
        .clone();
    let old_ag = old_agents
        .iter()
        .find(|a| a["id"] == "antigravity")
        .unwrap();
    let old_models: Vec<&str> = old_ag["transports"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(old_models.contains(&"Orchestrator (Neon)"));
    assert!(!old_models.contains(&"Orchestrator"));
    let err = old
        .try_call(
            "session.create",
            json!({
                "agent": "antigravity",
                "transport": "antigravity_server",
                "workspacePath": old_ws,
                "model": "Orchestrator (Neon)",
                "startChoices": {"orchestratorPlanModel": "Gemini 4 Neon (High)"}
            }),
        )
        .await
        .unwrap_err();
    assert!(err.contains("2.34.0"), "{err}");
    old.stop().await;

    // 2) >= 2.34.0 collapses to one Orchestrator and exposes custom options.
    let mut h = Harness::new("2.34.0", true, false).await;
    let ws = h.root.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let agents = h.call("agent.list", json!({})).await["agents"]
        .as_array()
        .unwrap()
        .clone();
    let ag = agents.iter().find(|a| a["id"] == "antigravity").unwrap();
    let models: Vec<&str> = ag["transports"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(models.contains(&"Orchestrator"), "{models:?}");
    assert!(!models.contains(&"Orchestrator (Neon)"), "{models:?}");

    // Equal native models rejected at start; orchestrator startChoices rejected on non-Orchestrator.
    let eq_err = h
        .try_call(
            "session.create",
            json!({
                "agent": "antigravity",
                "transport": "antigravity_server",
                "workspacePath": ws,
                "model": "Orchestrator",
                "startChoices": {
                    "orchestratorPlanModel": "Gemini 4 Neon (High)",
                    "orchestratorExecutionModel": "Gemini 4 Neon (High)"
                }
            }),
        )
        .await
        .unwrap_err();
    assert!(
        eq_err.contains("the same model at the same effort"),
        "{eq_err}"
    );

    let mismatch_err = h
        .try_call(
            "session.create",
            json!({
                "agent": "antigravity",
                "transport": "antigravity_server",
                "workspacePath": ws,
                "model": "Gemini 3.8 Flash (Low)",
                "startChoices": {"orchestratorPlanModel": "Gemini 4 Neon (High)"}
            }),
        )
        .await
        .unwrap_err();
    assert!(
        mismatch_err.contains("only with the Orchestrator model"),
        "{mismatch_err}"
    );

    let created = h
        .call(
            "session.create",
            json!({
                "agent": "antigravity",
                "transport": "antigravity_server",
                "workspacePath": ws,
                "model": "Orchestrator",
                "permissionMode": "auto",
                "startChoices": {
                    "orchestratorPlanModel": "Gemini 4 Neon (High)",
                    "orchestratorExecutionModel": "Gemini 3.8 Flash (Low)"
                },
                "team": {
                    "enabled": true,
                    "members": [{"agent": "codex", "model": "fixture"}],
                    "worktrees": false,
                    "minutesPerHead": 5
                }
            }),
        )
        .await;
    let snap = &created["snapshot"];
    let sid = snap["sessionId"].clone();
    assert_eq!(option(snap, "model")["currentValue"], "Orchestrator");
    assert_eq!(
        option(snap, "orchestrator_plan_model")["currentValue"],
        "Gemini 4 Neon (High)"
    );
    assert_eq!(
        option(snap, "orchestrator_plan_effort")["currentValue"],
        "high"
    );
    assert_eq!(
        option(snap, "orchestrator_execution_model")["currentValue"],
        "Gemini 3.8 Flash (Low)"
    );
    assert_eq!(
        option(snap, "orchestrator_execution_effort")["currentValue"],
        "low"
    );
    assert!(
        !snap["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["id"] == "reasoning_effort")
    );

    // Send a turn that uses Team MCP while Orchestrator is active: verify both
    // `defaultAgent.planExecute` + `customizationDiscovery.mcp` coexist and
    // `plannerConfig.conversational` is omitted!
    let t1 = h
        .call(
            "turn.start",
            json!({"sessionId": sid, "prompt": r#"MCP_CALL synchord_team {"action":"list"}"#}),
        )
        .await["turnId"]
        .clone();
    h.until_turn_completed(&sid, &t1).await;

    let reqs = h.fixture_requests();
    let ann_on = reqs
        .iter()
        .rfind(|r| r["method"] == "UpdateConversationAnnotations")
        .unwrap();
    assert_eq!(ann_on["body"]["annotations"]["planExecute"], true);
    let send1 = reqs
        .iter()
        .rfind(|r| r["method"] == "SendUserCascadeMessage")
        .unwrap();
    let planner1 = &send1["body"]["cascadeConfig"]["plannerConfig"];
    assert_eq!(planner1["planModel"], "MODEL_PLACEHOLDER_NEON_HIGH");
    assert_eq!(
        planner1["planExecuteConfig"]["executionModel"],
        "MODEL_PLACEHOLDER_FLASH_LOW"
    );
    assert!(planner1.get("conversational").is_none(), "{planner1}");
    assert_eq!(planner1["toolConfig"]["mcp"]["nonBlockingTurnLoad"], false);
    assert_eq!(
        send1["body"]["customAgentSpec"]["builtinAgent"]["defaultAgent"],
        json!({"isInteractive": true, "surface": "AGENT_SURFACE_HUB", "planExecute": true})
    );
    assert_eq!(
        send1["body"]["customAgentSpec"]["builtinAgent"]["customizationDiscovery"]["mcp"]
            ["servers"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Live updates + equal-enum rejection.
    h.call(
        "session.setConfigOption",
        json!({"sessionId": sid, "configId": "orchestrator_plan_effort", "value": "low"}),
    )
    .await;
    let eq_live = h
        .try_call(
            "session.setConfigOption",
            json!({"sessionId": sid, "configId": "orchestrator_execution_model", "value": "Gemini 4 Neon (Low)"}),
        )
        .await
        .unwrap_err();
    assert!(
        eq_live.contains("the same model at the same effort"),
        "{eq_live}"
    );
    h.call(
        "session.setConfigOption",
        json!({"sessionId": sid, "configId": "orchestrator_execution_model", "value": "GPT-OSS 120B (Medium)"}),
    )
    .await;

    // Fork and reopen child preserves custom Orchestrator & annotations.
    let fork = h
        .call("session.fork", json!({"sessionId": sid, "turnId": t1}))
        .await["session"]
        .clone();
    let child_id = fork["sessionId"].clone();
    h.call("session.close", json!({"sessionId": child_id}))
        .await;
    let opened_child = h.call("session.open", json!({"sessionId": child_id})).await;
    assert_eq!(
        option(&opened_child["snapshot"], "orchestrator_plan_model")["currentValue"],
        "Gemini 4 Neon (Low)"
    );
    assert_eq!(
        option(&opened_child["snapshot"], "orchestrator_execution_model")["currentValue"],
        "GPT-OSS 120B (Medium)"
    );

    // Switch back to a normal single model: sets `planExecute: false`, clears
    // Orchestrator options, restores `conversational` on next turn.
    let switched = h
        .call(
            "session.setConfigOption",
            json!({"sessionId": sid, "configId": "model", "value": "Gemini 3.8 Flash (Low)"}),
        )
        .await["configOptions"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        switched
            .iter()
            .all(|o| !o["id"].as_str().unwrap().starts_with("orchestrator_"))
    );
    assert!(switched.iter().any(|o| o["id"] == "reasoning_effort"));

    let t2 = h
        .call("turn.start", json!({"sessionId": sid, "prompt": "hello"}))
        .await["turnId"]
        .clone();
    h.until_turn_completed(&sid, &t2).await;

    let reqs = h.fixture_requests();
    let last_ann = reqs
        .iter()
        .rfind(|r| r["method"] == "UpdateConversationAnnotations")
        .unwrap();
    assert_eq!(last_ann["body"]["annotations"]["planExecute"], false);
    let send2 = reqs
        .iter()
        .rfind(|r| r["method"] == "SendUserCascadeMessage")
        .unwrap();
    assert!(send2["body"]["cascadeConfig"]["plannerConfig"]["conversational"].is_object());
    assert!(
        send2["body"]["cascadeConfig"]["plannerConfig"]
            .get("planExecuteConfig")
            .is_none()
    );
    assert_eq!(
        send2["body"]["customAgentSpec"]["builtinAgent"]["defaultAgent"],
        json!({"isInteractive": true, "surface": "AGENT_SURFACE_HUB"})
    );
    assert!(
        send2["body"]["customAgentSpec"]["builtinAgent"]["defaultAgent"]
            .get("planExecute")
            .is_none()
    );

    h.stop().await;
}

#[tokio::test]
async fn rewind_preview_and_conversation_with_file_restore() {
    let mut h = Harness::new("2.34.0", false, false).await;
    let ws = h.root.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    std::fs::write(ws.join("notes.txt"), "v0\n").unwrap();

    let created = h
        .call(
            "session.create",
            json!({
                "agent": "antigravity",
                "transport": "antigravity_server",
                "workspacePath": ws,
                "model": "Gemini 3.6 Flash (Low)"
            }),
        )
        .await;
    let snap = &created["snapshot"];
    let sid = snap["sessionId"].clone();
    assert_eq!(snap["rewindsConversation"], true);
    assert_eq!(snap["rewindsFilesWithConversation"], true);

    let t1 = h
        .call(
            "turn.start",
            json!({"sessionId": sid, "prompt": "EDIT_FILE notes.txt :: v1\nEDIT_FILE created.txt :: c1"}),
        )
        .await["turnId"]
        .clone();
    h.until_turn_completed(&sid, &t1).await;

    let t2 = h
        .call(
            "turn.start",
            json!({"sessionId": sid, "prompt": "EDIT_FILE notes.txt :: v2"}),
        )
        .await["turnId"]
        .clone();
    h.until_turn_completed(&sid, &t2).await;

    assert_eq!(
        std::fs::read_to_string(ws.join("notes.txt")).unwrap(),
        "v2\n"
    );
    assert_eq!(
        std::fs::read_to_string(ws.join("created.txt")).unwrap(),
        "c1\n"
    );

    // Dry-run preview returns files & diff counts without touching disk.
    let preview = h
        .call(
            "session.rewindFiles",
            json!({"sessionId": sid, "turnId": t2, "dryRun": true}),
        )
        .await;
    assert_eq!(preview["canRewind"], true);
    assert_eq!(preview["withConversationOnly"], true);
    assert_eq!(preview["filesChanged"], json!(["notes.txt"]));
    assert_eq!(preview["insertions"], 1);
    assert_eq!(preview["deletions"], 1);
    assert_eq!(
        std::fs::read_to_string(ws.join("notes.txt")).unwrap(),
        "v2\n"
    );

    // Files-only apply is refused clearly.
    let apply_err = h
        .try_call(
            "session.rewindFiles",
            json!({"sessionId": sid, "turnId": t2, "dryRun": false}),
        )
        .await
        .unwrap_err();
    assert!(
        apply_err.contains("together with rewinding the conversation"),
        "{apply_err}"
    );

    // `restoreFiles: false` rewinds conversation and keeps edited files on disk.
    let conv_only = h
        .call(
            "session.rewindConversation",
            json!({"sessionId": sid, "turnId": t2, "restoreFiles": false}),
        )
        .await;
    assert!(conv_only.get("restoredFiles").is_none());
    assert_eq!(
        std::fs::read_to_string(ws.join("notes.txt")).unwrap(),
        "v2\n"
    );

    // `restoreFiles: true` rewinds conversation to before Turn 1 AND restores/deletes files.
    let preview_all = h
        .call(
            "session.rewindFiles",
            json!({"sessionId": sid, "turnId": t1, "dryRun": true}),
        )
        .await;
    assert_eq!(
        preview_all["filesChanged"],
        json!(["notes.txt", "created.txt"])
    );
    let with_files = h
        .call(
            "session.rewindConversation",
            json!({"sessionId": sid, "turnId": t1, "restoreFiles": true}),
        )
        .await;
    assert_eq!(
        with_files["restoredFiles"],
        json!(["notes.txt", "created.txt"])
    );
    assert_eq!(
        std::fs::read_to_string(ws.join("notes.txt")).unwrap(),
        "v0\n"
    );
    assert!(!ws.join("created.txt").exists());

    // Restoring files leaves the same `/rewind` record in the journal as Claude Code and Grok Build.
    let events = h
        .call("session.events", json!({"sessionId": sid, "afterSeq": 0}))
        .await["events"]
        .as_array()
        .unwrap()
        .clone();
    let rewound_pos = events
        .iter()
        .rposition(|ev| ev["event"]["type"] == "conversation_rewound")
        .unwrap();
    let after_rewound = &events[rewound_pos + 1..];
    let rewind_turn_id = after_rewound
        .iter()
        .find_map(|ev| {
            (ev["event"]["type"] == "turn_started" && ev["event"]["prompt"] == "/rewind")
                .then(|| ev["turnId"].clone())
        })
        .expect("file restore emits a /rewind record turn");
    let command_text = after_rewound
        .iter()
        .find_map(|ev| {
            (ev["turnId"] == rewind_turn_id && ev["event"]["type"] == "command_output")
                .then(|| ev["event"]["text"].as_str().unwrap().to_owned())
        })
        .expect("file restore emits command_output");
    assert_eq!(
        command_text,
        "Restored 2 files to how they were before the message of turn 1:\n- `notes.txt`\n- `created.txt`"
    );
    let rewind_stop = after_rewound
        .iter()
        .find_map(|ev| {
            (ev["turnId"] == rewind_turn_id && ev["event"]["type"] == "turn_completed")
                .then(|| ev["event"]["stop_reason"].as_str().unwrap().to_owned())
        })
        .expect("file restore emits turn_completed");
    assert_eq!(rewind_stop, "client_command");

    // Subsequent model turn + `!` shell command can still fork cleanly because `/rewind`
    // and `synchord_user_shell` turns are both skipped by `ForkTurn::answered_by_synchord`.
    let t3 = h
        .call(
            "turn.start",
            json!({"sessionId": sid, "prompt": "EDIT_FILE notes.txt :: v3"}),
        )
        .await["turnId"]
        .clone();
    h.until_turn_completed(&sid, &t3).await;
    // Default permission mode for Antigravity is `full-access`, so `! true` executes
    // immediately without an approval prompt and ends as `synchord_user_shell`.
    let shell = h
        .call("turn.start", json!({"sessionId": sid, "prompt": "! true"}))
        .await["turnId"]
        .clone();
    h.until_turn_completed(&sid, &shell).await;

    let forked = h.call("session.fork", json!({"sessionId": sid})).await;
    assert!(forked["session"]["sessionId"].as_str().is_some());

    h.stop().await;
}
