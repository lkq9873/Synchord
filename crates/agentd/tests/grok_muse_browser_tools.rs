//! Synchord's browser tools given to Grok Build (ACP `mcpServers`) and Muse
//! Code (MSP `config.mcpServers`, with `sessionMcp` granted) as an MCP
//! server, used by stand-ins that start it as each Agent would. The same
//! stand-ins exercise the session-scoped team tool.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{collections::VecDeque, path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbound, RpcInbox, RpcRequest, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

#[path = "grok_muse_browser_tools/team.rs"]
mod team;

fn executable(path: &Path, source: &str) {
    let draft = path.with_extension("draft");
    std::fs::write(&draft, source).unwrap();
    let installed = std::process::Command::new("install")
        .args(["-m", "755"])
        .arg(&draft)
        .arg(path)
        .status()
        .unwrap();
    assert!(installed.success(), "install {}", path.display());
    std::fs::remove_file(&draft).unwrap();
}

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    inbox: RpcInbox,
    /// The titles of the tool calls the conversation showed, in order.
    titles: Vec<String>,
    /// Each tool call event as the conversation showed it.
    calls: Vec<Value>,
    /// The conversation's turn has been reported finished.
    turn_done: bool,
    /// Desktop requests that arrived while a call was still unanswered.
    waiting: VecDeque<RpcRequest>,
}

/// A stand-in that never answers has to end. Waiting for the request, the
/// call log, or the completed turn is what the test requires; this bound is
/// not a slack the machine has to have left.
const HANG: Duration = Duration::from_secs(180);

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Value {
    timeout(HANG, client.call(method, params))
        .await
        .unwrap()
        .unwrap()
}

/// Each Agent's mode that approves every call inside its own sandbox: short
/// of full access, so Synchord's tools still ask. A new conversation
/// of either starts in full access, where nothing is asked.
fn sandboxed(agent: &str) -> &'static str {
    match agent {
        "grok" => "always-approve-sandboxed",
        "muse" => "allowAll",
        other => panic!("{other} has no sandboxed mode here"),
    }
}

/// The permission mode a created session shows.
fn permission_of(created: &Value) -> Value {
    created["snapshot"]["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == "permission_mode")
        .map(|option| option["currentValue"].clone())
        .unwrap_or_default()
}

impl Harness {
    async fn new(agent: &str, fixture: &str, enabled: bool) -> Self {
        Self::with(agent, fixture, json!({"browserToolsV1":enabled})).await
    }

    async fn with(agent: &str, fixture: &str, capabilities: Value) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(agent);
        executable(&path, fixture);
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_TEST_SESSION_LAUNCH_TIMEOUT_MS", "180000")
            .env("SYNCHORD_BOUNDED_RPC_TIMEOUT_MS", "120000")
            .env(format!("SYNCHORD_{}_PATH", agent.to_uppercase()), &path)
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
        Self {
            root,
            child,
            client,
            inbox,
            titles: Vec::new(),
            calls: Vec::new(),
            turn_done: false,
            waiting: VecDeque::new(),
        }
    }

    /// The service's answer, while the inbox is drained. A burst of events
    /// during the call would otherwise fill the bounded inbox and stall the
    /// response, or refuse the desktop request this test has to answer.
    async fn call_draining(&mut self, method: &str, params: Value) -> Value {
        timeout(HANG, async {
            let client = self.client.clone();
            let pending = client.call(method, params);
            tokio::pin!(pending);
            loop {
                tokio::select! {
                    biased;
                    inbound = self.inbox.recv() => {
                        self.observe(inbound.expect("the service's inbox stayed open"));
                    }
                    result = &mut pending => {
                        return result.expect("the call succeeded");
                    }
                }
            }
        })
        .await
        .expect("the service answered")
    }

    fn observe(&mut self, inbound: RpcInbound) {
        match inbound {
            RpcInbound::Notification(note) => self.remember(&note.params),
            RpcInbound::Request(request) => self.waiting.push_back(request),
            RpcInbound::ProtocolError(_) => {}
        }
    }

    async fn request(&mut self, method: &str) -> RpcRequest {
        loop {
            // A call that drained the inbox parked the desktop's request there.
            if self
                .waiting
                .front()
                .is_some_and(|request| request.method == method)
            {
                return self.waiting.pop_front().expect("the parked request");
            }
            if let Some(request) = self.waiting.pop_front() {
                panic!("unexpected {}", request.method);
            }
            match timeout(HANG, self.inbox.recv()).await.unwrap().unwrap() {
                RpcInbound::Request(request) if request.method == method => return request,
                RpcInbound::Request(request) => panic!("unexpected {}", request.method),
                RpcInbound::Notification(note) => self.remember(&note.params),
                _ => {}
            }
        }
    }

    fn remember(&mut self, params: &Value) {
        let event = &params["event"]["event"];
        if event["type"] == "turn_completed" {
            self.turn_done = true;
        }
        if event["type"] == "tool_call"
            && let Some(title) = event["title"].as_str()
        {
            self.titles.push(title.to_owned());
            self.calls.push(event.clone());
        }
    }

    /// Reads what the conversation shows until its turn has ended.
    async fn until_turn_completed(&mut self) {
        self.until_shown(|_, turn_done| turn_done, |_| true).await;
    }

    /// The turn's end and a tool's completed row are separate reports. A
    /// busy machine can show the row after the turn has ended, so the wait
    /// is for those facts. `HANG` only stops a report that never comes.
    async fn until_shown(
        &mut self,
        turn_enough: impl Fn(&Self, bool) -> bool,
        logged: impl Fn(&Self) -> bool,
    ) {
        timeout(HANG, async {
            loop {
                let enough = turn_enough(self, self.turn_done);
                if enough && logged(self) {
                    return;
                }
                let next = if enough {
                    match timeout(Duration::from_millis(20), self.inbox.recv()).await {
                        Ok(inbound) => inbound,
                        Err(_) => continue,
                    }
                } else {
                    self.inbox.recv().await
                };
                match next {
                    Some(RpcInbound::Notification(note)) => self.remember(&note.params),
                    // A request is the desktop's to answer, not a reason to
                    // stop looking. Park it and look again: the row may
                    // already be the thing this wait is for.
                    Some(RpcInbound::Request(request)) => self.waiting.push_back(request),
                    Some(RpcInbound::ProtocolError(_)) => {}
                    None => panic!("the conversation ended before the row was shown"),
                }
            }
        })
        .await
        .expect("the row was shown");
    }

    fn rows(&self, name: &str) -> Vec<Value> {
        let text = std::fs::read_to_string(self.root.path().join(name)).unwrap_or_default();
        let mut lines = text.lines().peekable();
        let mut rows = Vec::new();
        while let Some(line) = lines.next() {
            // The writer ends a row with a newline. A read that lands in
            // the middle of the line being written does not have that row yet.
            if lines.peek().is_none() && !text.ends_with('\n') {
                break;
            }
            rows.push(serde_json::from_str(line).unwrap());
        }
        rows
    }

    /// The browser call the stand-in logged, once its result line is complete.
    fn logged_browser_result(&self) -> Option<Value> {
        self.rows("grok-browser-calls.jsonl").into_iter().next()
    }

    /// One step of the desktop's side of the browser call, in order.
    async fn answer_browser(
        &mut self,
        session: &Value,
        turn: &Value,
        step: &mut u8,
        request: RpcRequest,
    ) {
        match (*step, request.method.as_str()) {
            (0, "browser.prepare") => {
                assert_eq!(request.params["context"]["sessionId"], *session);
                assert_eq!(request.params["context"]["turnId"], *turn);
                self.client
                    .respond_success(request.id, json!({"title":"Look at the page","detail":{"tool":{"type":"text","input":{"text":"Page: http://127.0.0.1:1425/"}}}}))
                    .await
                    .unwrap();
                *step = 1;
            }
            (1, "approval.request") => {
                self.client
                    .respond_success(request.id, json!({"optionId":"accept"}))
                    .await
                    .unwrap();
                *step = 2;
            }
            (2, "browser.execute") => {
                self.client
                    .respond_success(
                        request.id,
                        json!({"success":true,"text":"Heading: Fixture page"}),
                    )
                    .await
                    .unwrap();
                *step = 3;
            }
            _ => panic!(
                "unexpected {} while answering the browser call",
                request.method
            ),
        }
    }

    async fn stop(mut self) {
        rpc(&self.client, "agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(3), self.child.wait()).await;
    }
}

#[tokio::test]
async fn grok_build_is_given_the_browser_and_its_calls_reach_the_desktop() {
    let mut h = Harness::new("grok", include_str!("fixtures/grok-browser-tools.py"), true).await;
    let created = h
        .call_draining(
            "session.create",
            json!({"workspacePath":h.root.path(),"agent":"grok","transport":"acp","permissionMode":sandboxed("grok")}),
        )
        .await;
    assert_eq!(permission_of(&created), sandboxed("grok"));
    let session = created["snapshot"]["sessionId"].clone();
    // Given as ACP names an MCP server: its environment as named pairs.
    let opened = h.rows("grok-browser-sessions.jsonl");
    assert_eq!(opened[0]["servers"][0]["name"], "synchord_browser");
    assert_eq!(opened[0]["servers"][0]["args"], json!(["--browser-mcp"]));
    assert_eq!(opened[0]["servers"][0]["env"].as_array().unwrap().len(), 2);
    let started = h
        .call_draining(
            "turn.start",
            json!({"sessionId":session,"prompt":"Look at the page."}),
        )
        .await;
    let turn = started["turnId"].clone();
    // The call reaches the desktop under this conversation's turn, and is
    // asked about before anything runs. The logged result, the two rows and
    // the turn's end are separate reports; a busy machine delivers them in
    // any order. The wait ends when all three are present.
    let mut step = 0u8;
    timeout(HANG, async {
        loop {
            let rpc_done = step == 3 && h.turn_done && h.titles.len() >= 2;
            if rpc_done
                && h.logged_browser_result().is_some_and(|call| {
                    call["result"]["isError"] == false
                        && call["result"]["content"][0]["text"]
                            .as_str()
                            .is_some_and(|text| text.contains("Fixture page"))
                })
            {
                return;
            }
            let request = if step < 3 {
                h.waiting.pop_front()
            } else {
                None
            };
            let Some(request) = request else {
                let next = if rpc_done {
                    match timeout(Duration::from_millis(20), h.inbox.recv()).await {
                        Ok(inbound) => inbound,
                        Err(_) => continue,
                    }
                } else {
                    h.inbox.recv().await
                };
                match next {
                    Some(RpcInbound::Request(request)) if step < 3 => {
                        h.answer_browser(&session, &turn, &mut step, request).await;
                    }
                    Some(inbound) => h.observe(inbound),
                    None => panic!("the conversation ended before the browser call was shown"),
                }
                continue;
            };
            h.answer_browser(&session, &turn, &mut step, request).await;
        }
    })
    .await
    .expect("the browser call reaches the desktop and is shown");
    let calls = h.rows("grok-browser-calls.jsonl");
    assert!(
        !calls.is_empty(),
        "the browser call is logged once the turn has ended"
    );
    let call = &calls[0];
    assert_eq!(call["tools"], json!(["synchord_browser"]));
    // Shown as every Agent's browser call is, to its end.
    assert_eq!(
        h.titles,
        ["synchord_browser: inspect", "synchord_browser: inspect"]
    );
    assert_eq!(call["result"]["isError"], false);
    assert!(
        call["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Fixture page")
    );
    h.stop().await;
}

#[tokio::test]
async fn without_the_desktop_browser_grok_build_is_given_no_server() {
    let h = Harness::new(
        "grok",
        include_str!("fixtures/grok-browser-tools.py"),
        false,
    )
    .await;
    rpc(
        &h.client,
        "session.create",
        json!({"workspacePath":h.root.path(),"agent":"grok","transport":"acp"}),
    )
    .await;
    assert_eq!(
        h.rows("grok-browser-sessions.jsonl")[0]["servers"],
        json!([])
    );
    h.stop().await;
}

/// A one-pixel PNG, as the desktop's capture answers.
const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a5x8AAAAASUVORK5CYII=";

/// Answers the desktop's side of one browser call: shown, approved when
/// `asked`, run. Unasked, `request` fails on a question in between.
async fn serve_one_call(h: &mut Harness, session: &Value, turn: &Value, asked: bool) {
    let prepare = h.request("browser.prepare").await;
    assert_eq!(prepare.params["context"]["sessionId"], *session);
    assert_eq!(prepare.params["context"]["turnId"], *turn);
    h.client
        .respond_success(prepare.id, json!({"title":"Look at the page","detail":{"tool":{"type":"text","input":{"text":"Page: http://127.0.0.1:1425/"}}}}))
        .await
        .unwrap();
    if asked {
        let approval = h.request("approval.request").await;
        h.client
            .respond_success(approval.id, json!({"optionId":"accept"}))
            .await
            .unwrap();
    }
    let execute = h.request("browser.execute").await;
    h.client
        .respond_success(
            execute.id,
            json!({"success":true,"text":"Heading: Fixture page"}),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn muse_code_is_given_the_browser_once_it_grants_session_servers() {
    let mut h = Harness::new("muse", include_str!("fixtures/muse-browser-tools.py"), true).await;
    let created = rpc(
        &h.client,
        "session.create",
        json!({"workspacePath":h.root.path(),"agent":"muse","transport":"msp","permissionMode":sandboxed("muse")}),
    )
    .await;
    assert_eq!(permission_of(&created), sandboxed("muse"));
    let session = created["snapshot"]["sessionId"].clone();
    assert_eq!(
        h.rows("muse-browser-hello.jsonl")[0]["asked"],
        json!(["userShell", "feedback", "sessionMcp"])
    );
    // Optional, so that it failing to start cannot keep the session closed.
    let opened = h.rows("muse-browser-sessions.jsonl");
    let server = &opened[0]["servers"]["synchord_browser"];
    assert_eq!(
        (&server["transport"], &server["args"], &server["mode"]),
        (
            &json!("stdio"),
            &json!(["--browser-mcp"]),
            &json!("optional")
        )
    );
    assert_eq!(server["env"].as_array().unwrap().len(), 2);
    let started = rpc(
        &h.client,
        "turn.start",
        json!({"sessionId":session,"prompt":"Look at the page."}),
    )
    .await;
    serve_one_call(&mut h, &session, &started["turnId"], true).await;
    timeout(Duration::from_secs(20), async {
        while h.rows("muse-browser-calls.jsonl").is_empty() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let call = &h.rows("muse-browser-calls.jsonl")[0];
    assert_eq!(call["tools"], json!(["synchord_browser"]));
    assert_eq!(call["result"]["isError"], false);
    h.stop().await;

    // Without the desktop's browser, no session servers are asked for or
    // given (`userShell`, for `!command`, and `feedback` are asked for
    // either way).
    let h = Harness::new(
        "muse",
        include_str!("fixtures/muse-browser-tools.py"),
        false,
    )
    .await;
    rpc(
        &h.client,
        "session.create",
        json!({"workspacePath":h.root.path(),"agent":"muse","transport":"msp"}),
    )
    .await;
    assert_eq!(
        h.rows("muse-browser-hello.jsonl")[0]["asked"],
        json!(["userShell", "feedback"])
    );
    assert_eq!(
        h.rows("muse-browser-sessions.jsonl")[0]["servers"],
        json!({})
    );
    h.stop().await;
}

/// A new conversation of either starts in full access, its Agent's own most
/// open mode, where a call is not asked about: prepared, then run.
#[tokio::test]
async fn in_full_access_grok_build_and_muse_code_are_not_asked() {
    for (agent, transport, fixture, full_access, calls) in [
        (
            "grok",
            "acp",
            include_str!("fixtures/grok-browser-tools.py"),
            "always-approve",
            "grok-browser-calls.jsonl",
        ),
        (
            "muse",
            "msp",
            include_str!("fixtures/muse-browser-tools.py"),
            "full-access",
            "muse-browser-calls.jsonl",
        ),
    ] {
        let mut h = Harness::new(agent, fixture, true).await;
        let created = h
            .call_draining(
                "session.create",
                json!({"workspacePath":h.root.path(),"agent":agent,"transport":transport}),
            )
            .await;
        assert_eq!(permission_of(&created), full_access, "{agent}");
        let session = created["snapshot"]["sessionId"].clone();
        let started = h
            .call_draining(
                "turn.start",
                json!({"sessionId":session,"prompt":"Look at the page."}),
            )
            .await;
        serve_one_call(&mut h, &session, &started["turnId"], false).await;
        h.until_shown(|_, turn_done| turn_done, |h| !h.rows(calls).is_empty())
            .await;
        let call = &h.rows(calls)[0];
        assert_eq!(call["tools"], json!(["synchord_browser"]), "{agent}");
        assert_eq!(call["result"]["isError"], false, "{agent}: {call}");
        h.stop().await;
    }
}

/// Answers one screenshot: shown, approved, captured.
async fn serve_one_capture(h: &mut Harness) {
    let prepare = h.request("browser.prepare").await;
    h.client
        .respond_success(prepare.id, json!({"title":"Capture the page","detail":{"tool":{"type":"text","input":{"text":"Page: http://127.0.0.1:1425/"}}}}))
        .await
        .unwrap();
    let approval = h.request("approval.request").await;
    h.client
        .respond_success(approval.id, json!({"optionId":"accept"}))
        .await
        .unwrap();
    let execute = h.request("browser.execute").await;
    h.client
        .respond_success(execute.id, json!({"success":true,"text":"Captured the visible page.","imageDataUrl":format!("data:image/png;base64,{PNG}")}))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_screenshot_reaches_the_conversation_for_grok_build_and_muse_code() {
    for (agent, transport, fixture) in [
        (
            "grok",
            "acp",
            include_str!("fixtures/grok-browser-tools.py"),
        ),
        (
            "muse",
            "msp",
            include_str!("fixtures/muse-browser-tools.py"),
        ),
    ] {
        let mut h = Harness::new(agent, fixture, true).await;
        let created = h
            .call_draining(
                "session.create",
                json!({"workspacePath":h.root.path(),"agent":agent,"transport":transport,"permissionMode":sandboxed(agent)}),
            )
            .await;
        let session = created["snapshot"]["sessionId"].clone();
        h.call_draining(
            "turn.start",
            json!({"sessionId":session,"prompt":"Take a screenshot of the page."}),
        )
        .await;
        serve_one_capture(&mut h).await;
        // The captured row can follow the turn's end when the machine is busy.
        h.until_shown(
            |h, turn_done| {
                turn_done
                    && h.calls.iter().any(|call| {
                        call["status"] == "completed"
                            && call["title"] == "synchord_browser: screenshot"
                    })
            },
            |_| true,
        )
        .await;
        // The Agent's own result carries no picture; the row shows the one
        // the call captured, stored beside the conversation.
        let done = h
            .calls
            .iter()
            .rev()
            .find(|call| call["status"] == "completed")
            .unwrap_or_else(|| panic!("{agent}: {:?}", h.calls))
            .clone();
        assert_eq!(done["title"], "synchord_browser: screenshot", "{agent}");
        let image = &done["detail"]["images"][0];
        assert_eq!(image["type"], "stored", "{agent}: {done}");
        assert_eq!(image["mimeType"], "image/png", "{agent}");
        assert!(
            !done.to_string().contains(PNG),
            "{agent}: no picture bytes in the event"
        );
        if agent == "muse" {
            assert_eq!(
                done["detail"]["result"]["text"],
                "Captured the visible page."
            );
        }
        h.stop().await;
    }
}

/// On a Windows desktop, the Windows tool is a server of its own beside the
/// browser's, for both Agents, and its calls reach the desktop's `windows.*`
/// methods the same approved way, shown as every Agent's Windows call is.
#[tokio::test]
async fn grok_build_and_muse_code_are_given_the_windows_tool_on_a_windows_desktop() {
    for (agent, transport, fixture, sessions, calls) in [
        (
            "grok",
            "acp",
            include_str!("fixtures/grok-browser-tools.py"),
            "grok-browser-sessions.jsonl",
            "grok-browser-calls.jsonl",
        ),
        (
            "muse",
            "msp",
            include_str!("fixtures/muse-browser-tools.py"),
            "muse-browser-sessions.jsonl",
            "muse-browser-calls.jsonl",
        ),
    ] {
        let mut h = Harness::with(
            agent,
            fixture,
            json!({"browserToolsV1":true,"windowsToolsV1":true}),
        )
        .await;
        let created = rpc(
            &h.client,
            "session.create",
            json!({"workspacePath":h.root.path(),"agent":agent,"transport":transport,"permissionMode":sandboxed(agent)}),
        )
        .await;
        let session = created["snapshot"]["sessionId"].clone();
        let opened = h.rows(sessions);
        let names: Vec<String> = match &opened[0]["servers"] {
            Value::Array(servers) => servers
                .iter()
                .map(|server| server["name"].as_str().unwrap().to_owned())
                .collect(),
            Value::Object(servers) => servers.keys().cloned().collect(),
            other => panic!("{agent}: {other}"),
        };
        assert_eq!(names, ["synchord_browser", "synchord_windows"], "{agent}");
        let started = rpc(
            &h.client,
            "turn.start",
            json!({"sessionId":session,"prompt":"Which windows are open?"}),
        )
        .await;
        let prepare = h.request("windows.prepare").await;
        assert_eq!(prepare.params["context"]["sessionId"], session, "{agent}");
        assert_eq!(
            prepare.params["context"]["turnId"], started["turnId"],
            "{agent}"
        );
        assert_eq!(
            prepare.params["operation"],
            json!({"action":"list"}),
            "{agent}"
        );
        h.client
            .respond_success(prepare.id, json!({"title":"List open windows","detail":{"tool":{"type":"text","input":{"text":"Action: read the titles of the windows open on this computer (Synchord's own left out)"}}}}))
            .await
            .unwrap();
        let approval = h.request("approval.request").await;
        assert_eq!(approval.params["title"], "List open windows", "{agent}");
        h.client
            .respond_success(approval.id, json!({"optionId":"accept"}))
            .await
            .unwrap();
        let execute = h.request("windows.execute").await;
        h.client
            .respond_success(
                execute.id,
                json!({"success":true,"text":"{\"windows\":[{\"window\":\"4654932\",\"title\":\"Notes\"}]}"}),
            )
            .await
            .unwrap();
        h.until_turn_completed().await;
        let call = &h.rows(calls)[0];
        assert_eq!(call["tools"], json!(["synchord_windows"]), "{agent}");
        assert_eq!(call["result"]["isError"], false, "{agent}");
        assert!(
            h.titles
                .iter()
                .all(|title| title == "synchord_windows: list"),
            "{agent}: {:?}",
            h.titles
        );
        h.stop().await;
    }
}
