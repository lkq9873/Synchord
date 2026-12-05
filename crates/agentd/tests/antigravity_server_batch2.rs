//! Integration tests for Antigravity batch-two capabilities:
//! `a-accept-edits`, `x-add-dir`, `x-goal`, and `x-persona`.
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

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    inbox: RpcInbox,
    events: Vec<Value>,
    requests: VecDeque<RpcRequest>,
}

impl Harness {
    async fn new(version_dir: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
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
                json!({"clientCapabilities": {"browserToolsV1": false}}),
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
                            RpcInbound::Request(req) => {
                                self.requests.push_back(req);
                            }
                            RpcInbound::ProtocolError(err) => {
                                panic!("rpc protocol error: {err}");
                            }
                        }
                    }
                    result = &mut pending => {
                        return result.map_err(|e| e.to_string());
                    }
                }
            }
        })
        .await
        .expect("rpc call timed out")
    }

    async fn wait_event(&mut self, predicate: impl Fn(&Value) -> bool) -> Value {
        if let Some(pos) = self.events.iter().position(&predicate) {
            return self.events.remove(pos);
        }
        timeout(HANG, async {
            loop {
                match self.inbox.recv().await.expect("agentd inbox open") {
                    RpcInbound::Notification(note) => {
                        if note.method == "session.event" {
                            let ev = note.params["event"].clone();
                            if predicate(&ev) {
                                return ev;
                            }
                            self.events.push(ev);
                        }
                    }
                    RpcInbound::Request(req) => {
                        self.requests.push_back(req);
                    }
                    RpcInbound::ProtocolError(err) => {
                        panic!("rpc protocol error: {err}");
                    }
                }
            }
        })
        .await
        .expect("timed out waiting for event")
    }

    async fn wait_request(&mut self) -> RpcRequest {
        if let Some(req) = self.requests.pop_front() {
            return req;
        }
        timeout(HANG, async {
            loop {
                match self.inbox.recv().await.expect("agentd inbox open") {
                    RpcInbound::Notification(note) => {
                        if note.method == "session.event" {
                            self.events.push(note.params["event"].clone());
                        }
                    }
                    RpcInbound::Request(req) => return req,
                    RpcInbound::ProtocolError(err) => {
                        panic!("rpc protocol error: {err}");
                    }
                }
            }
        })
        .await
        .expect("timed out waiting for request")
    }

    async fn wait_turn_done(&mut self, turn_id: &str) -> Value {
        self.wait_event(|ev| {
            ev["turnId"].as_str() == Some(turn_id) && ev["event"]["type"] == "turn_completed"
        })
        .await
    }

    fn fixture_requests(&self) -> Vec<Value> {
        let path = self.root.path().join("fixture-requests");
        let text = std::fs::read_to_string(path).unwrap_or_default();
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    async fn create_session(
        &mut self,
        workspace: &std::path::Path,
        permission_mode: &str,
    ) -> Value {
        std::fs::create_dir_all(workspace).unwrap();
        std::fs::write(self.root.path().join("fixture-auth"), "").unwrap();
        self.call(
            "session.create",
            json!({
                "workspacePath": workspace.to_str().unwrap(),
                "agent": "antigravity",
                "transport": "antigravity_server",
                "permissionMode": permission_mode,
            }),
        )
        .await
    }

    async fn stop(mut self) {
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
    }
}

#[tokio::test]
async fn accept_edits_approves_workspace_writes_asks_for_commands_and_switches_live() {
    let mut h = Harness::new("2.34.0").await;
    let workspace = h.root.path().join("ws-accept-edits");
    let created = h.create_session(&workspace, "accept-edits").await;
    let sid = created["snapshot"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();

    // Verify permission_mode offers accept-edits with clear description and starts selected.
    let perm_opt = created["snapshot"]["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "permission_mode")
        .unwrap();
    assert_eq!(perm_opt["currentValue"], "accept-edits");
    let accept_choice = perm_opt["choices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["value"] == "accept-edits")
        .unwrap();
    assert_eq!(accept_choice["name"], "Accept edits");
    assert!(
        accept_choice["description"]
            .as_str()
            .unwrap()
            .contains("terminal commands")
    );

    // Start annotation sets REQUEST_REVIEW + CLI_AGENT_MODE_ACCEPT_EDITS.
    let first_ann = h
        .fixture_requests()
        .into_iter()
        .find(|r| r["method"] == "UpdateConversationAnnotations")
        .unwrap();
    assert_eq!(
        first_ann["body"]["annotations"]["permissionPreset"],
        "AGENT_PERMISSION_PRESET_REQUEST_REVIEW"
    );
    assert_eq!(
        first_ann["body"]["annotations"]["cliSettings"]["agentMode"],
        "CLI_AGENT_MODE_ACCEPT_EDITS"
    );

    // Workspace write interaction is auto-approved without prompting desktop;
    // turn cascadeConfig asks only for Antigravity's customization paths, never write_file(*).
    let t1 = h
        .call(
            "turn.start",
            json!({"sessionId": sid, "prompt": "approval write_workspace"}),
        )
        .await;
    let tid1 = t1["turnId"].as_str().unwrap().to_owned();
    let done1 = h.wait_turn_done(&tid1).await;
    assert_eq!(done1["event"]["status"], "completed");
    assert!(
        h.requests.is_empty(),
        "workspace write in accept-edits must not prompt desktop"
    );
    let send1 = h
        .fixture_requests()
        .into_iter()
        .rev()
        .find(|r| r["method"] == "SendUserCascadeMessage")
        .unwrap();
    let accept_ask = send1["body"]
        .pointer("/cascadeConfig/plannerConfig/toolConfig/permissionConfig/effectiveGrants/ask")
        .and_then(Value::as_array)
        .expect("accept-edits customization ask grants");
    assert!(
        accept_ask.iter().any(|rule| rule == "write_file(.agents)"),
        "{send1}"
    );
    assert!(
        !accept_ask.iter().any(|rule| rule == "write_file(*)"),
        "{send1}"
    );

    // Command interaction still prompts desktop in accept-edits.
    let t2 = h
        .call(
            "turn.start",
            json!({"sessionId": sid, "prompt": "approval permission"}),
        )
        .await;
    let tid2 = t2["turnId"].as_str().unwrap().to_owned();
    let req2 = h.wait_request().await;
    assert_eq!(req2.method, "approval.request");
    h.client
        .respond_success(
            req2.id,
            json!({"approvalId": req2.params["approvalId"], "optionId": "allow_once"}),
        )
        .await
        .unwrap();
    let done2 = h.wait_turn_done(&tid2).await;
    assert_eq!(done2["event"]["status"], "completed");

    // Outside-workspace write interaction still prompts desktop in accept-edits.
    let t3 = h
        .call(
            "turn.start",
            json!({"sessionId": sid, "prompt": "approval write_outside"}),
        )
        .await;
    let tid3 = t3["turnId"].as_str().unwrap().to_owned();
    let req3 = h.wait_request().await;
    assert_eq!(req3.method, "approval.request");
    h.client
        .respond_success(
            req3.id,
            json!({"approvalId": req3.params["approvalId"], "optionId": "deny"}),
        )
        .await
        .unwrap();
    let done3 = h.wait_turn_done(&tid3).await;
    assert_eq!(done3["event"]["status"], "completed");

    // Live switch accept-edits -> ask resets cliSettings.agentMode to DEFAULT,
    // sends effectiveGrants.ask=["write_file(*)"], and prompts for workspace write.
    let switched = h
        .call(
            "session.setConfigOption",
            json!({"sessionId": sid, "configId": "permission_mode", "value": "ask"}),
        )
        .await;
    assert!(
        switched["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["id"] == "permission_mode" && o["currentValue"] == "ask")
    );
    let ask_ann = h
        .fixture_requests()
        .into_iter()
        .rev()
        .find(|r| r["method"] == "UpdateConversationAnnotations")
        .unwrap();
    assert_eq!(
        ask_ann["body"]["annotations"]["permissionPreset"],
        "AGENT_PERMISSION_PRESET_REQUEST_REVIEW"
    );
    assert_eq!(
        ask_ann["body"]["annotations"]["cliSettings"]["agentMode"],
        "CLI_AGENT_MODE_DEFAULT"
    );

    let t4 = h
        .call(
            "turn.start",
            json!({"sessionId": sid, "prompt": "approval write_workspace"}),
        )
        .await;
    let tid4 = t4["turnId"].as_str().unwrap().to_owned();
    let req4 = h.wait_request().await;
    assert_eq!(req4.method, "approval.request");
    h.client
        .respond_success(
            req4.id,
            json!({"approvalId": req4.params["approvalId"], "optionId": "allow_once"}),
        )
        .await
        .unwrap();
    let done4 = h.wait_turn_done(&tid4).await;
    assert_eq!(done4["event"]["status"], "completed");
    let send4 = h
        .fixture_requests()
        .into_iter()
        .rev()
        .find(|r| r["method"] == "SendUserCascadeMessage")
        .unwrap();
    assert_eq!(
        send4["body"]["cascadeConfig"]["plannerConfig"]["toolConfig"]["permissionConfig"]["effectiveGrants"]
            ["ask"],
        json!(["write_file(*)"])
    );

    // Live switch ask -> accept-edits, then close & reopen preserves accept-edits.
    h.call(
        "session.setConfigOption",
        json!({"sessionId": sid, "configId": "permission_mode", "value": "accept-edits"}),
    )
    .await;
    h.call("session.close", json!({"sessionId": sid})).await;
    let reopened = h.call("session.open", json!({"sessionId": sid})).await;
    let reopened_perm = reopened["snapshot"]["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "permission_mode")
        .unwrap();
    assert_eq!(reopened_perm["currentValue"], "accept-edits");

    h.stop().await;
}

#[tokio::test]
async fn antigravity_session_directories_add_remove_reopen_fork_and_rollback() {
    let mut h = Harness::new("2.34.0").await;
    let workspace = h.root.path().join("ws-add-dir");
    let extra_a = h.root.path().join("extra-a");
    let extra_b = h.root.path().join("extra-b");
    std::fs::create_dir_all(extra_a.join(".agents/skills/extra-skill")).unwrap();
    std::fs::write(
        extra_a.join(".agents/skills/extra-skill/SKILL.md"),
        "---\nname: extra-skill\ndescription: Extra folder skill\n---\nBody\n",
    )
    .unwrap();
    std::fs::create_dir_all(&extra_b).unwrap();

    let created = h.create_session(&workspace, "accept-edits").await;
    let sid = created["snapshot"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();

    // `/add-dir` is listed with action `add_directory` and rejected as a plain prompt.
    let commands = created["snapshot"]["commands"].as_array().unwrap();
    let add_dir_cmd = commands.iter().find(|c| c["name"] == "add-dir").unwrap();
    assert_eq!(add_dir_cmd["action"]["type"], "add_directory");
    assert_eq!(
        add_dir_cmd["description"],
        "Let Antigravity reach a folder besides the workspace"
    );
    let refused = h
        .try_call(
            "turn.start",
            json!({"sessionId": sid, "prompt": "/add-dir ../extra-a"}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("session.directories.change"), "{refused}");

    // Initial read shows no extra directories and running=true.
    let read0 = h
        .call("session.directories.read", json!({"sessionId": sid}))
        .await;
    assert_eq!(read0["directories"], json!([]));
    assert_eq!(read0["running"], true);

    // Add extra_a mid-conversation (using relative path `../extra-a`):
    // updates private project resources, emits refreshed commands with `extra-skill`,
    // sends `dynamicWorkspaceUris` on next turn, and auto-approves write in extra_a under accept-edits.
    let added = h
        .call(
            "session.directories.change",
            json!({"sessionId": sid, "directory": "../extra-a", "remove": false}),
        )
        .await;
    assert_eq!(added["directories"], json!([extra_a.to_str().unwrap()]));
    assert_eq!(added["running"], true);

    let extra_uri = format!("file://{}", extra_a.display());
    let ws_uri = format!("file://{}", workspace.display());
    let updated_proj = h
        .fixture_requests()
        .into_iter()
        .rev()
        .find(|r| r["method"] == "UpdateProject")
        .unwrap();
    assert_eq!(
        updated_proj["body"]["project"]["projectResources"]["resources"],
        json!([{"folderUri": ws_uri}, {"folderUri": extra_uri}])
    );

    let snap_after_add = h.call("session.snapshot", json!({"sessionId": sid})).await;
    assert!(
        snap_after_add["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "extra-skill"),
        "adding folder should refresh GetSlashCommands with extra folder skill"
    );

    let extra_file = extra_a.join("inside.txt");
    let t1 = h
        .call(
            "turn.start",
            json!({"sessionId": sid, "prompt": format!("approval write_path {}", extra_file.display())}),
        )
        .await;
    let tid1 = t1["turnId"].as_str().unwrap().to_owned();
    let done1 = h.wait_turn_done(&tid1).await;
    assert_eq!(done1["event"]["status"], "completed");
    assert!(
        h.requests.is_empty(),
        "write in added folder under accept-edits must auto-approve"
    );
    let send1 = h
        .fixture_requests()
        .into_iter()
        .rev()
        .find(|r| r["method"] == "SendUserCascadeMessage")
        .unwrap();
    assert_eq!(
        send1["body"]["cascadeConfig"]["dynamicWorkspaceUris"],
        json!([extra_uri])
    );

    // Failed UpdateProject rolls back the saved directory record cleanly.
    std::fs::write(h.root.path().join("fixture-project-update-fails"), "").unwrap();
    let failed_add = h
        .try_call(
            "session.directories.change",
            json!({"sessionId": sid, "directory": extra_b.to_str().unwrap(), "remove": false}),
        )
        .await;
    assert!(
        failed_add.is_err(),
        "expected failure when UpdateProject fails"
    );
    std::fs::remove_file(h.root.path().join("fixture-project-update-fails")).unwrap();
    let read_after_rollback = h
        .call("session.directories.read", json!({"sessionId": sid}))
        .await;
    assert_eq!(
        read_after_rollback["directories"],
        json!([extra_a.to_str().unwrap()])
    );

    // Fork inherits extra_a (both in private project and in session.directories.read).
    let forked = h.call("session.fork", json!({"sessionId": sid})).await;
    let fork_id = forked["session"]["sessionId"].as_str().unwrap().to_owned();
    let fork_dirs = h
        .call("session.directories.read", json!({"sessionId": fork_id}))
        .await;
    assert_eq!(fork_dirs["directories"], json!([extra_a.to_str().unwrap()]));

    // Side conversation refuses session.directories.change and does not list /add-dir.
    let side = h.call("session.side.open", json!({"sessionId": sid})).await;
    let side_id = side["side"]["snapshot"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        !side["side"]["snapshot"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "add-dir")
    );
    let side_err = h
        .try_call(
            "session.directories.change",
            json!({"sessionId": side_id, "directory": extra_b.to_str().unwrap(), "remove": false}),
        )
        .await
        .unwrap_err();
    assert!(
        side_err.contains("side conversations inherit folders"),
        "{side_err}"
    );

    // Remove extra_a mid-conversation: dynamicWorkspaceUris disappears and write_path prompts again.
    let removed = h
        .call(
            "session.directories.change",
            json!({"sessionId": sid, "directory": extra_a.to_str().unwrap(), "remove": true}),
        )
        .await;
    assert_eq!(removed["directories"], json!([]));

    let t2 = h
        .call(
            "turn.start",
            json!({"sessionId": sid, "prompt": format!("approval write_path {}", extra_file.display())}),
        )
        .await;
    let tid2 = t2["turnId"].as_str().unwrap().to_owned();
    let req2 = h.wait_request().await;
    assert_eq!(req2.method, "approval.request");
    h.client
        .respond_success(
            req2.id,
            json!({"approvalId": req2.params["approvalId"], "optionId": "deny"}),
        )
        .await
        .unwrap();
    let done2 = h.wait_turn_done(&tid2).await;
    assert_eq!(done2["event"]["status"], "completed");
    let send2 = h
        .fixture_requests()
        .into_iter()
        .rev()
        .find(|r| r["method"] == "SendUserCascadeMessage")
        .unwrap();
    assert!(
        send2["body"]["cascadeConfig"]
            .get("dynamicWorkspaceUris")
            .is_none(),
        "{send2}"
    );

    // Close conversation, add extra_b while closed, reopen: private project syncs and persists.
    h.call("session.close", json!({"sessionId": sid})).await;
    let closed_add = h
        .call(
            "session.directories.change",
            json!({"sessionId": sid, "directory": extra_b.to_str().unwrap(), "remove": false}),
        )
        .await;
    assert_eq!(closed_add["running"], false);
    assert_eq!(
        closed_add["directories"],
        json!([extra_b.to_str().unwrap()])
    );

    h.call("session.open", json!({"sessionId": sid})).await;
    let reopened_dirs = h
        .call("session.directories.read", json!({"sessionId": sid}))
        .await;
    assert_eq!(reopened_dirs["running"], true);
    assert_eq!(
        reopened_dirs["directories"],
        json!([extra_b.to_str().unwrap()])
    );
    let extra_b_uri = format!("file://{}", extra_b.display());
    let synced_proj = h
        .fixture_requests()
        .into_iter()
        .rev()
        .find(|r| r["method"] == "UpdateProject")
        .unwrap();
    assert_eq!(
        synced_proj["body"]["project"]["projectResources"]["resources"],
        json!([{"folderUri": ws_uri}, {"folderUri": extra_b_uri}])
    );

    h.stop().await;
}

#[tokio::test]
async fn antigravity_goal_set_pause_reopen_resume_complete_and_clear() {
    let mut h = Harness::new("2.34.0").await;
    let workspace = h.root.path().join("ws-goal");
    let created = h.create_session(&workspace, "ask").await;
    let sid = created["snapshot"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();

    // `/goal` is advertised with `manage_goal` and rejected as a plain prompt.
    let commands = created["snapshot"]["commands"].as_array().unwrap();
    let goal_cmd = commands.iter().find(|c| c["name"] == "goal").unwrap();
    assert_eq!(goal_cmd["action"]["type"], "manage_goal");
    assert_eq!(
        goal_cmd["description"],
        "Give Antigravity a goal to keep working toward on its own, or pause, resume or clear it"
    );
    assert_eq!(
        goal_cmd["inputHint"],
        "<objective> | pause | resume | clear"
    );
    let refused = h
        .try_call(
            "turn.start",
            json!({"sessionId": sid, "prompt": "/goal test"}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("not a prompt"), "{refused}");

    // Start a holding goal so we can observe active state and pause mid-run.
    let set_resp = h
        .call(
            "session.setGoal",
            json!({"sessionId": sid, "action": {"type": "set", "objective": "HOLD finish parser"}}),
        )
        .await;
    assert_eq!(set_resp["goal"]["objective"], "HOLD finish parser");
    assert_eq!(set_resp["goal"]["status"], "active");
    assert!(set_resp["goal"].get("tokensUsed").is_none());
    assert!(set_resp["goal"].get("tokenBudget").is_none());
    assert!(set_resp["goal"].get("timeUsedSeconds").is_none());
    assert!(set_resp["goal"].get("percentComplete").is_none());
    assert!(set_resp["goal"].get("currentWork").is_none());
    assert!(set_resp["goal"].get("nextWork").is_none());

    // Wait until the fixture begins working on the goal.
    h.wait_event(|ev| {
        ev["event"]["type"] == "agent_message_chunk"
            && ev["event"]["text"]
                .as_str()
                .is_some_and(|t| t.contains("Working on goal"))
    })
    .await;

    // Verify native slashCommand item was sent for /goal.
    let send_goal = h
        .fixture_requests()
        .into_iter()
        .rev()
        .find(|r| r["method"] == "SendUserCascadeMessage")
        .unwrap();
    assert_eq!(
        send_goal["body"]["items"][0]["item"]["slashCommand"]["info"]["name"],
        "goal"
    );
    assert_eq!(send_goal["body"]["items"][1]["text"], "HOLD finish parser");

    // Replacing or editing an active goal is refused cleanly.
    let dup_err = h
        .try_call(
            "session.setGoal",
            json!({"sessionId": sid, "action": {"type": "set", "objective": "Other"}}),
        )
        .await
        .unwrap_err();
    assert!(dup_err.contains("already has a goal"), "{dup_err}");
    let edit_err = h
        .try_call(
            "session.setGoal",
            json!({"sessionId": sid, "action": {"type": "edit", "objective": "Other"}}),
        )
        .await
        .unwrap_err();
    assert!(
        edit_err.contains("cannot change a goal's objective"),
        "{edit_err}"
    );

    // Pause cancels the running turn and reports `paused`.
    let paused = h
        .call(
            "session.setGoal",
            json!({"sessionId": sid, "action": {"type": "pause"}}),
        )
        .await;
    assert_eq!(paused["goal"]["status"], "paused");
    h.wait_event(|ev| {
        ev["event"]["type"] == "turn_completed" && ev["event"]["status"] == "cancelled"
    })
    .await;
    assert!(
        h.fixture_requests()
            .iter()
            .any(|r| r["method"] == "CancelCascadeInvocation")
    );

    // Close and reopen: paused status persists even though server still replays `active_goal`.
    h.call("session.close", json!({"sessionId": sid})).await;
    let reopened = h.call("session.open", json!({"sessionId": sid})).await;
    assert_eq!(reopened["snapshot"]["goal"]["status"], "paused");
    assert_eq!(
        reopened["snapshot"]["goal"]["objective"],
        "HOLD finish parser"
    );
    tokio::time::sleep(Duration::from_millis(150)).await;
    let snap_paused = h.call("session.snapshot", json!({"sessionId": sid})).await;
    assert_eq!(snap_paused["goal"]["status"], "paused");

    // Resume continues and completes the goal.
    let resumed = h
        .call(
            "session.setGoal",
            json!({"sessionId": sid, "action": {"type": "resume"}}),
        )
        .await;
    assert!(
        matches!(
            resumed["goal"]["status"].as_str(),
            Some("active" | "complete")
        ),
        "{resumed}"
    );
    h.wait_event(|ev| {
        ev["event"]["type"] == "goal_changed" && ev["event"]["goal"]["status"] == "complete"
    })
    .await;
    h.wait_event(|ev| {
        ev["event"]["type"] == "turn_completed" && ev["event"]["status"] == "completed"
    })
    .await;

    // Clearing a completed goal makes no model call and does not resurrect on reopen.
    let sends_before = h
        .fixture_requests()
        .iter()
        .filter(|r| r["method"] == "SendUserCascadeMessage")
        .count();
    let cleared_done = h
        .call(
            "session.setGoal",
            json!({"sessionId": sid, "action": {"type": "clear"}}),
        )
        .await;
    assert!(cleared_done.get("goal").is_none() || cleared_done["goal"].is_null());
    let sends_after = h
        .fixture_requests()
        .iter()
        .filter(|r| r["method"] == "SendUserCascadeMessage")
        .count();
    assert_eq!(sends_before, sends_after);

    h.call("session.close", json!({"sessionId": sid})).await;
    h.call("session.open", json!({"sessionId": sid})).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let snap_cleared = h.call("session.snapshot", json!({"sessionId": sid})).await;
    assert!(snap_cleared.get("goal").is_none() || snap_cleared["goal"].is_null());

    // Second goal cleared while actively running cancels the turn and sends GOAL_CANCELLED.
    h.events.clear();
    h.call(
        "session.setGoal",
        json!({"sessionId": sid, "action": {"type": "set", "objective": "HOLD cancel me"}}),
    )
    .await;
    h.wait_event(|ev| {
        ev["event"]["type"] == "agent_message_chunk"
            && ev["event"]["text"]
                .as_str()
                .is_some_and(|t| t.contains("Working on goal"))
    })
    .await;
    h.call(
        "session.setGoal",
        json!({"sessionId": sid, "action": {"type": "clear"}}),
    )
    .await;
    h.wait_event(|ev| {
        ev["event"]["type"] == "goal_changed"
            && (ev["event"].get("goal").is_none() || ev["event"]["goal"].is_null())
    })
    .await;
    h.wait_event(|ev| {
        ev["event"]["type"] == "turn_completed" && ev["event"]["status"] == "completed"
    })
    .await;
    let snap_cancelled = h.call("session.snapshot", json!({"sessionId": sid})).await;
    assert!(snap_cancelled.get("goal").is_none() || snap_cancelled["goal"].is_null());

    // Side conversation does not offer /goal and refuses session.setGoal.
    let side = h.call("session.side.open", json!({"sessionId": sid})).await;
    let side_id = side["side"]["snapshot"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        !side["side"]["snapshot"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "goal")
    );
    let side_err = h
        .try_call(
            "session.setGoal",
            json!({"sessionId": side_id, "action": {"type": "set", "objective": "nope"}}),
        )
        .await
        .unwrap_err();
    assert!(
        side_err.contains("side conversations do not support goals"),
        "{side_err}"
    );

    h.stop().await;
}

#[tokio::test]
async fn antigravity_custom_agent_start_options_launch_reopen_fork_and_guards() {
    let mut h = Harness::new("2.34.0").await;
    std::fs::write(h.root.path().join("fixture-auth"), "").unwrap();

    // Workspace without custom agents returns an empty startOptions list and creates no sessions.
    let empty_ws = h.root.path().join("ws-no-agents");
    std::fs::create_dir_all(&empty_ws).unwrap();
    let empty_opts = h
        .call(
            "agent.startOptions",
            json!({
                "agent": "antigravity",
                "transport": "antigravity_server",
                "workspacePath": empty_ws.to_str().unwrap(),
            }),
        )
        .await;
    assert_eq!(empty_opts["options"], json!([]));

    // Workspace with one valid agent + disabled and subagent-only definitions.
    let ws = h.root.path().join("ws-custom-agent");
    let reviewer_dir = ws.join(".agents/agents/code-reviewer");
    std::fs::create_dir_all(&reviewer_dir).unwrap();
    std::fs::write(
        reviewer_dir.join("agent.md"),
        "---\nname: code-reviewer\ndescription: Reviews code carefully\n---\nAlways review.\n",
    )
    .unwrap();
    let disabled_dir = ws.join(".agents/agents/disabled-one");
    std::fs::create_dir_all(&disabled_dir).unwrap();
    std::fs::write(
        disabled_dir.join("agent.md"),
        "---\nname: disabled-one\ndisabled: true\ndescription: Off\n---\nBody\n",
    )
    .unwrap();
    let sub_dir = ws.join(".agents/agents/sub-only");
    std::fs::create_dir_all(&sub_dir).unwrap();
    std::fs::write(
        sub_dir.join("agent.md"),
        "---\nname: sub-only\nmainAgent: false\ndescription: Helper\n---\nBody\n",
    )
    .unwrap();

    let opts = h
        .call(
            "agent.startOptions",
            json!({
                "agent": "antigravity",
                "transport": "antigravity_server",
                "workspacePath": ws.to_str().unwrap(),
            }),
        )
        .await;
    let agent_opt = opts["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "agent_variant")
        .unwrap();
    assert_eq!(agent_opt["name"], "Agent");
    assert_eq!(agent_opt["changeBehavior"], "new_session");
    assert_eq!(agent_opt["category"], "behavior");
    assert_eq!(agent_opt["currentValue"], "");
    let choices = agent_opt["choices"].as_array().unwrap();
    assert_eq!(choices.len(), 2);
    assert_eq!(choices[0]["value"], "");
    assert_eq!(choices[0]["name"], "Default");
    assert_eq!(
        choices[0]["description"],
        "Use Antigravity's default agent."
    );
    assert_eq!(choices[1]["value"], "code-reviewer");
    assert_eq!(choices[1]["description"], "Reviews code carefully");
    assert!(
        !serde_json::to_string(agent_opt)
            .unwrap()
            .contains("configPath")
    );
    let stored = h.call("state.snapshot", json!({})).await;
    assert!(stored["sessions"].as_array().unwrap().is_empty());

    // Unknown custom agent is refused.
    let unknown_err = h
        .try_call(
            "session.create",
            json!({
                "workspacePath": ws.to_str().unwrap(),
                "agent": "antigravity",
                "transport": "antigravity_server",
                "startChoices": {"agentVariant": "no-such-agent"},
            }),
        )
        .await
        .unwrap_err();
    assert!(unknown_err.contains("does not list agent"), "{unknown_err}");

    // Combining custom agent with Orchestrator is refused at create.
    let orch_err = h
        .try_call(
            "session.create",
            json!({
                "workspacePath": ws.to_str().unwrap(),
                "agent": "antigravity",
                "transport": "antigravity_server",
                "model": "Orchestrator",
                "startChoices": {"agentVariant": "code-reviewer"},
            }),
        )
        .await
        .unwrap_err();
    assert!(orch_err.contains("Orchestrator"), "{orch_err}");

    // Claude-only start choices are still refused on Antigravity.
    let style_err = h
        .try_call(
            "session.create",
            json!({
                "workspacePath": ws.to_str().unwrap(),
                "agent": "antigravity",
                "transport": "antigravity_server",
                "startChoices": {"outputStyle": "Concise"},
            }),
        )
        .await
        .unwrap_err();
    assert!(style_err.contains("Claude Code"), "{style_err}");

    // Create conversation with `code-reviewer`.
    let created = h
        .call(
            "session.create",
            json!({
                "workspacePath": ws.to_str().unwrap(),
                "agent": "antigravity",
                "transport": "antigravity_server",
                "permissionMode": "ask",
                "startChoices": {"agentVariant": "code-reviewer"},
            }),
        )
        .await;
    let sid = created["snapshot"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let snap_agent_opt = created["snapshot"]["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "agent_variant")
        .unwrap();
    assert_eq!(snap_agent_opt["currentValue"], "code-reviewer");
    assert_eq!(snap_agent_opt["changeBehavior"], "new_session");

    // StartCascade received `agentScriptItem`.
    let start_req = h
        .fixture_requests()
        .into_iter()
        .rev()
        .find(|r| r["method"] == "StartCascade")
        .unwrap();
    assert_eq!(
        start_req["body"]["agentScriptItem"]["name"],
        "code-reviewer"
    );

    // Live change of `agent_variant` is refused; switching to Orchestrator is refused.
    let switch_err = h
        .try_call(
            "session.setConfigOption",
            json!({"sessionId": sid, "configId": "agent_variant", "value": ""}),
        )
        .await
        .unwrap_err();
    assert!(
        switch_err.contains("start a new conversation"),
        "{switch_err}"
    );
    let live_orch_err = h
        .try_call(
            "session.setConfigOption",
            json!({"sessionId": sid, "configId": "model", "value": "Orchestrator"}),
        )
        .await
        .unwrap_err();
    assert!(live_orch_err.contains("Orchestrator"), "{live_orch_err}");

    // Changing another live option keeps `agent_variant` intact.
    let mode_changed = h
        .call(
            "session.setConfigOption",
            json!({"sessionId": sid, "configId": "permission_mode", "value": "accept-edits"}),
        )
        .await;
    let kept_agent = mode_changed["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "agent_variant")
        .unwrap();
    assert_eq!(kept_agent["currentValue"], "code-reviewer");

    // Turn omits `plannerConfig.conversational` and `customAgentSpec`.
    let t1 = h
        .call("turn.start", json!({"sessionId": sid, "prompt": "Hello"}))
        .await;
    let tid1 = t1["turnId"].as_str().unwrap().to_owned();
    let done1 = h.wait_turn_done(&tid1).await;
    assert_eq!(done1["event"]["status"], "completed");
    let send1 = h
        .fixture_requests()
        .into_iter()
        .rev()
        .find(|r| r["method"] == "SendUserCascadeMessage")
        .unwrap();
    assert!(
        send1["body"]["cascadeConfig"]["plannerConfig"]
            .get("conversational")
            .is_none(),
        "{send1}"
    );
    assert!(send1["body"].get("customAgentSpec").is_none(), "{send1}");

    // Fork preserves the custom agent on the cloned cascade.
    let forked = h.call("session.fork", json!({"sessionId": sid})).await;
    let fork_id = forked["session"]["sessionId"].as_str().unwrap().to_owned();
    let fork_start = h
        .fixture_requests()
        .into_iter()
        .rev()
        .find(|r| r["method"] == "StartCascade")
        .unwrap();
    assert_eq!(
        fork_start["body"]["agentScriptItem"]["name"],
        "code-reviewer"
    );

    // Delete agent.md from disk, then close & reopen both original and fork: both restore `code-reviewer`.
    std::fs::remove_dir_all(&reviewer_dir).unwrap();
    h.call("session.close", json!({"sessionId": sid})).await;
    let reopened = h.call("session.open", json!({"sessionId": sid})).await;
    let reopened_agent = reopened["snapshot"]["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "agent_variant")
        .unwrap();
    assert_eq!(reopened_agent["currentValue"], "code-reviewer");
    assert!(
        reopened_agent["choices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["value"] == "code-reviewer")
    );

    let fork_opened = h.call("session.open", json!({"sessionId": fork_id})).await;
    let fork_agent = fork_opened["snapshot"]["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "agent_variant")
        .unwrap();
    assert_eq!(fork_agent["currentValue"], "code-reviewer");

    // Reopened custom-agent turn still omits `plannerConfig.conversational`.
    let t2 = h
        .call(
            "turn.start",
            json!({"sessionId": sid, "prompt": "After reopen"}),
        )
        .await;
    let tid2 = t2["turnId"].as_str().unwrap().to_owned();
    let done2 = h.wait_turn_done(&tid2).await;
    assert_eq!(done2["event"]["status"], "completed");
    let send2 = h
        .fixture_requests()
        .into_iter()
        .rev()
        .find(|r| r["method"] == "SendUserCascadeMessage")
        .unwrap();
    assert!(
        send2["body"]["cascadeConfig"]["plannerConfig"]
            .get("conversational")
            .is_none(),
        "{send2}"
    );

    h.stop().await;
}
