//! Synchord's desktop tools as session-scoped MCP servers (`mcp_bridge`),
//! one per tool the desktop hosts, for the Agents that take MCP servers.
//! This module does not execute browser or platform operations.
use crate::{
    desktop_tools::{self, DesktopGrants, DesktopTool, DesktopTools},
    event_journal::EventJournal,
    mcp_bridge::{CallFuture, CallSignals, McpBridge, McpTools, failure},
};
use serde_json::{Map, Value, json};
use std::sync::Arc;
use synchord_protocol::{
    AgentKind, ApprovalId, DesktopToolContext, RpcClient, SessionEventKind, SessionId,
    SessionSnapshot, TurnId,
};
use tokio::sync::{Mutex, Semaphore, watch};

type EventTarget = (Arc<Mutex<SessionSnapshot>>, Arc<Mutex<()>>);

/// A conversation's desktop tool servers: one for each tool offered.
#[derive(Clone)]
pub(crate) struct DesktopMcp(Arc<Vec<Server>>);
struct Server {
    bridge: McpBridge,
    state: Arc<State>,
}
struct State {
    tool: DesktopTool,
    /// Whose conversation: what full access is depends on the Agent.
    agent: AgentKind,
    /// What the user allowed for the conversation, shared by its servers.
    grants: DesktopGrants,
    desktop: RpcClient,
    session_id: SessionId,
    journal: EventJournal,
    events: Mutex<Option<EventTarget>>,
    turn: watch::Sender<Option<TurnId>>,
    calls: Semaphore,
    count: Mutex<usize>,
    /// Pictures this turn's calls captured, by the arguments that asked for
    /// them, for an Agent whose own tool result does not carry them (Grok
    /// Build, Muse Code).
    captures: Mutex<Vec<(Value, String)>>,
}

/// Captures a turn keeps for its tool rows at most, per tool.
const CAPTURES_KEPT: usize = 8;

impl DesktopMcp {
    /// The servers for the tools offered, or none when none is.
    pub(crate) async fn start(
        desktop: RpcClient,
        agent: AgentKind,
        session_id: SessionId,
        journal: EventJournal,
        tools: DesktopTools,
    ) -> Result<Option<Self>, Box<dyn std::error::Error + Send + Sync>> {
        let mut servers = Vec::new();
        let grants = DesktopGrants::default();
        for tool in tools.offered() {
            let (turn, _) = watch::channel(None);
            let state = Arc::new(State {
                tool,
                agent,
                grants: grants.clone(),
                desktop: desktop.clone(),
                session_id: session_id.clone(),
                journal: journal.clone(),
                events: Mutex::new(None),
                turn,
                calls: Semaphore::new(8),
                count: Mutex::new(0),
                captures: Mutex::new(Vec::new()),
            });
            let bridge = McpBridge::start(state.clone()).await?;
            servers.push(Server { bridge, state });
        }
        Ok((!servers.is_empty()).then(|| Self(Arc::new(servers))))
    }

    /// Whether this conversation was given the tool.
    pub(crate) fn serves(&self, tool: DesktopTool) -> bool {
        self.0.iter().any(|server| server.state.tool == tool)
    }

    /// The tools' names as Claude Code's `--allowedTools` takes them.
    pub(crate) fn claude_names(&self) -> Vec<&'static str> {
        self.0
            .iter()
            .map(|server| server.state.tool.claude_name())
            .collect()
    }

    /// The servers as Claude Code's `--mcp-config` takes them.
    pub(crate) fn native_config(&self) -> Value {
        let servers: Map<String, Value> = self
            .0
            .iter()
            .map(|server| {
                (
                    server.state.tool.name().to_owned(),
                    server.bridge.config().clone(),
                )
            })
            .collect();
        Value::Object(servers)
    }

    /// The servers as an ACP `session/new` or `session/load` takes them
    /// (Grok Build): each one's environment as named pairs.
    pub(crate) fn acp_servers(&self) -> Vec<Value> {
        self.0
            .iter()
            .map(|server| server.bridge.acp_config(server.state.tool.name()))
            .collect()
    }

    /// The servers as Muse Code's `session/start` and `session/resume` take
    /// them in `config.mcpServers`: optional, so that one failing to start
    /// cannot keep the conversation from opening.
    pub(crate) fn msp_servers(&self) -> Map<String, Value> {
        self.0
            .iter()
            .map(|server| {
                (
                    server.state.tool.name().to_owned(),
                    server.bridge.msp_config(),
                )
            })
            .collect()
    }

    /// The servers as Antigravity's `customizationDiscovery.mcp.servers` takes
    /// them, paired with each bridge's unique `serverName`.
    pub(crate) fn antigravity_servers(&self) -> Vec<(String, Value)> {
        self.0
            .iter()
            .map(|server| server.bridge.antigravity_config(server.state.tool.name()))
            .collect()
    }

    pub(crate) async fn attach(
        &self,
        snapshot: Arc<Mutex<SessionSnapshot>>,
        delivery: Arc<Mutex<()>>,
    ) {
        for server in self.0.iter() {
            *server.state.events.lock().await = Some((snapshot.clone(), delivery.clone()));
        }
    }

    pub(crate) async fn begin(&self, turn: TurnId) {
        for server in self.0.iter() {
            *server.state.count.lock().await = 0;
            server.state.captures.lock().await.clear();
            server.state.turn.send_replace(Some(turn.clone()));
        }
    }

    /// Puts the picture a finished call captured into its row, for an Agent
    /// that reports the call without it: the row's title names the call
    /// (`DesktopTool::call_title`), which finds its capture.
    pub(crate) async fn attach_capture(
        &self,
        event: &mut SessionEventKind,
        store: &crate::tool_images::ToolImageStore,
    ) {
        use synchord_protocol::{ToolCallStatus, ToolDetail};
        let SessionEventKind::ToolCall {
            title,
            status: ToolCallStatus::Completed,
            detail,
            ..
        } = event
        else {
            return;
        };
        let mut found = None;
        for server in self.0.iter() {
            let tool = server.state.tool;
            let mut captures = server.state.captures.lock().await;
            if let Some(index) = captures
                .iter()
                .position(|(arguments, _)| tool.call_title(arguments) == *title)
            {
                found = Some((tool, captures.remove(index)));
                break;
            }
        }
        let Some((tool, (arguments, data))) = found else {
            return;
        };
        let image = store.save("image/png", &data).unwrap_or_else(|reason| {
            synchord_protocol::ToolImage::Unavailable { reason, count: 1 }
        });
        // What the Agent said the call returned, without its placeholder for
        // the picture.
        let said = match detail.take() {
            Some(ToolDetail::Mcp { result, .. }) => result,
            Some(ToolDetail::Text { output, .. }) => output,
            _ => None,
        }
        .map(|text| {
            let kept: Vec<&str> = text
                .text
                .lines()
                .filter(|line| !line.starts_with("[MCP image content"))
                .collect();
            crate::tool_text::head_and_tail(&kept.join("\n"), 32 * 1024)
        })
        .filter(|text| !text.text.trim().is_empty());
        *detail = Some(ToolDetail::Mcp {
            server: tool.name().into(),
            tool: tool.name().into(),
            arguments: crate::tool_text::json_described(&arguments, 16 * 1024),
            result: said,
            error: None,
            images: Some(vec![image]),
        });
    }

    pub(crate) fn cancel(&self) {
        for server in self.0.iter() {
            server.state.turn.send_replace(None);
        }
    }

    pub(crate) fn close(&self) {
        self.cancel();
        for server in self.0.iter() {
            server.bridge.close();
        }
    }
}

impl McpTools for State {
    fn server_name(&self) -> &'static str {
        self.tool.server_name()
    }

    fn tools(&self) -> Value {
        json!([self.tool.definition()])
    }

    fn call(self: Arc<Self>, params: Value, signals: CallSignals) -> CallFuture {
        Box::pin(async move { self.run(params, signals).await })
    }
}

impl State {
    async fn emit(&self, context: &DesktopToolContext, kind: SessionEventKind) {
        let Some((snapshot, delivery)) = self.events.lock().await.clone() else {
            return;
        };
        let _delivery = delivery.lock().await;
        if self.turn.borrow().as_ref() == Some(&context.turn_id) {
            self.journal
                .emit(
                    &snapshot,
                    &self.desktop,
                    Some(context.turn_id.clone()),
                    kind,
                )
                .await;
        }
    }

    async fn run(&self, params: Value, signals: CallSignals) -> Value {
        let tool = self.tool;
        let noun = tool.noun();
        let mut turn = self.turn.subscribe();
        let Some(turn_id) = turn.borrow_and_update().clone() else {
            return failure(&format!(
                "No active conversation turn owns this {noun} call."
            ));
        };
        let Ok(_permit) = self.calls.try_acquire() else {
            return failure(&format!("Too many pending {noun} calls."));
        };
        if params["name"] != tool.name() {
            return failure(&format!("Unknown {noun} tool."));
        }
        let operation = match tool.operation(params["arguments"].clone()) {
            Ok(operation) => operation,
            Err(error) => return failure(&error),
        };
        {
            let mut count = self.count.lock().await;
            if *count >= tool.turn_limit() {
                return failure(&format!("The turn's {noun} call limit was reached."));
            }
            *count += 1;
        }
        let context = DesktopToolContext {
            request_id: ApprovalId::new(),
            session_id: self.session_id.clone(),
            turn_id,
        };
        // Read at the call: a mode changed mid-conversation counts from then.
        let snapshot = self
            .events
            .lock()
            .await
            .as_ref()
            .map(|(snapshot, _)| snapshot.clone());
        let full_access = match snapshot {
            Some(snapshot) => crate::full_access::in_full_access(
                self.agent,
                &snapshot.lock().await.config_options,
            ),
            None => false,
        };
        let ended = signals.ended();
        let CallSignals {
            mut disconnected,
            mut stopped,
            mut cancelled,
        } = signals;
        let result = if ended {
            Err(format!("The {noun} operation was cancelled."))
        } else {
            tokio::select! { biased;
                _ = disconnected.changed() => Err(format!("The {noun} client disconnected.")),
                _ = stopped.changed() => Err(format!("The {noun} session closed.")),
                _ = cancelled.changed() => Err(format!("The {noun} operation was cancelled.")),
                _ = turn.changed() => Err(format!("The {noun} turn ended or was cancelled.")),
                result = desktop_tools::execute(&self.desktop, tool, &context, operation, &self.grants, full_access, |kind| self.emit(&context, kind)) => result,
            }
        };
        desktop_tools::cleanup(&self.desktop, tool, &context).await;
        match result {
            Ok(result) => {
                let mut content = vec![json!({"type":"text","text":result.text})];
                if let Some(image) = result.image_data_url {
                    let data = image
                        .trim_start_matches("data:image/png;base64,")
                        .to_owned();
                    let mut captures = self.captures.lock().await;
                    if captures.len() >= CAPTURES_KEPT {
                        captures.remove(0);
                    }
                    captures.push((params["arguments"].clone(), data.clone()));
                    content.push(json!({"type":"image","mimeType":"image/png","data":data}));
                }
                json!({"content":content,"isError":!result.success})
            }
            Err(error) => failure(&error),
        }
    }
}

/// Only results of our exact MCP tools enter here, after adapter ownership
/// checks. Image bytes never enter the event journal or its text copy.
pub(crate) fn attach_result(
    event: &mut SessionEventKind,
    tool: DesktopTool,
    input: &Value,
    content: &Value,
    store: &crate::tool_images::ToolImageStore,
) {
    use synchord_protocol::{ToolDetail, ToolImage, ToolImageUnavailableReason};
    let SessionEventKind::ToolCall { detail, .. } = event else {
        return;
    };
    let mut images = Vec::new();
    let mut text = Vec::new();
    if let Some(value) = content.as_str() {
        text.push(value.to_owned());
    }
    for block in content.as_array().into_iter().flatten() {
        if block["type"] == "text" {
            if let Some(value) = block["text"].as_str() {
                text.push(value.to_owned());
            }
        } else if block["type"] == "image" {
            if images.len() >= 4 {
                continue;
            }
            let mime = block["mimeType"]
                .as_str()
                .or_else(|| block.pointer("/source/media_type").and_then(Value::as_str));
            let data = block["data"]
                .as_str()
                .or_else(|| block.pointer("/source/data").and_then(Value::as_str));
            let image = match (mime, data) {
                (Some(mime), Some(data)) => store.save(mime, data),
                _ => Err(ToolImageUnavailableReason::InvalidData),
            };
            images.push(image.unwrap_or_else(|reason| ToolImage::Unavailable { reason, count: 1 }));
        }
    }
    *detail = Some(ToolDetail::Mcp {
        server: tool.name().into(),
        tool: tool.name().into(),
        arguments: crate::tool_text::json_described(input, 16 * 1024),
        result: Some(crate::tool_text::head_and_tail(&text.join("\n"), 32 * 1024)),
        error: None,
        images: (!images.is_empty()).then_some(images),
    });
}

#[cfg(test)]
mod tests {
    //! The MCP half of the desktop tools, without an Agent.
    //!
    //! Codex's route is covered end to end by `tests/codex_browser_tools.rs`.
    //! Claude reaches the same `desktop_tools::execute` through this module
    //! instead -- a loopback MCP server that Claude's own tool runner connects
    //! to -- and that server was offered to every Claude session the moment the
    //! desktop negotiated `browserToolsV1`, with nothing exercising it. These
    //! tests drive it the way `agentd --browser-mcp` does: authenticate on the
    //! loopback socket, then speak MCP, against a stand-in desktop that records
    //! every call it receives.
    //!
    //! The property that matters most is the negative one. Claude is launched
    //! with `--allowedTools` for this tool, which only skips *Claude's* prompt;
    //! Synchord's own per-operation approval has to hold in every mode but full
    //! access (`full_access.rs`), so a denied or ownerless call must never reach
    //! `browser.execute`.
    use super::*;
    use std::time::Duration;
    use synchord_protocol::{
        RpcInbound, RpcInbox, SessionEventKind, ToolCallStatus, ToolDetail, ToolImage, connect_rpc,
    };
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpStream,
        sync::Notify,
        time::timeout,
    };

    const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

    #[derive(Clone, Copy)]
    enum Decision {
        Accept,
        /// Allow the kind of operation for the rest of the conversation.
        ForTheConversation,
        /// Allow acting on the site in every conversation.
        Always,
        /// Nothing to decide: the desktop always allows the site.
        SiteAllowed,
        Decline,
        /// Never answer the approval, as a user who has not decided yet.
        Pending,
    }

    struct Desktop {
        client: RpcClient,
        /// Every method the desktop received, requests and notifications alike.
        log: Arc<Mutex<Vec<String>>>,
        _inbox: RpcInbox,
    }

    impl Desktop {
        async fn methods(&self) -> Vec<String> {
            self.log.lock().await.clone()
        }
    }

    /// A stand-in for the Electron host at the far end of the service.
    async fn desktop(decision: Decision) -> Desktop {
        let (service_side, desktop_side) = tokio::io::duplex(1 << 20);
        let (service_read, service_write) = tokio::io::split(service_side);
        let (desktop_read, desktop_write) = tokio::io::split(desktop_side);
        let (client, inbox) = connect_rpc(service_read, service_write);
        let (answer, mut requests) = connect_rpc(desktop_read, desktop_write);
        let log = Arc::new(Mutex::new(Vec::new()));
        let recorded = log.clone();
        let never = Arc::new(Notify::new());
        tokio::spawn(async move {
            while let Some(inbound) = requests.recv().await {
                match inbound {
                    RpcInbound::Request(request) => {
                        recorded.lock().await.push(request.method.clone());
                        let result = match request.method.as_str() {
                            "browser.prepare" => {
                                let allowed = matches!(decision, Decision::SiteAllowed);
                                json!({"title":"Click page element: http://127.0.0.1:1/","detail":{},"grant":{"kind":"act","scope":"http://127.0.0.1:1"},"allowed":allowed})
                            }
                            "windows.prepare" => {
                                json!({"title":"Read window: Probe (probe.exe)","detail":{},"grant":{"kind":"read","scope":""}})
                            }
                            "approval.request" => match decision {
                                Decision::Accept => json!({"optionId":"accept"}),
                                Decision::ForTheConversation => {
                                    json!({"optionId":"accept_conversation"})
                                }
                                Decision::Always => json!({"optionId":"accept_always"}),
                                Decision::Decline | Decision::SiteAllowed => {
                                    json!({"optionId":"decline"})
                                }
                                Decision::Pending => {
                                    let (never, answer) = (never.clone(), answer.clone());
                                    tokio::spawn(async move {
                                        never.notified().await;
                                        let _ = answer.respond_success(request.id, json!({})).await;
                                    });
                                    continue;
                                }
                            },
                            "browser.execute" => {
                                json!({"success":true,"text":"clicked Apply change"})
                            }
                            "windows.execute" => {
                                json!({"success":true,"text":"{\"done\":\"invoked\"}"})
                            }
                            _ => Value::Null,
                        };
                        let _ = answer.respond_success(request.id, result).await;
                    }
                    RpcInbound::Notification(notification) => {
                        recorded.lock().await.push(notification.method);
                    }
                    RpcInbound::ProtocolError(_) => {}
                }
            }
        });
        Desktop {
            client,
            log,
            _inbox: inbox,
        }
    }

    struct Fixture {
        bridge: DesktopMcp,
        desktop: Desktop,
        _root: tempfile::TempDir,
    }

    async fn bridge(decision: Decision) -> Fixture {
        serving(
            decision,
            DesktopTools {
                browser: true,
                windows: false,
            },
        )
        .await
    }

    async fn serving(decision: Decision, tools: DesktopTools) -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let desktop = desktop(decision).await;
        let bridge = DesktopMcp::start(
            desktop.client.clone(),
            AgentKind::Claude,
            session_id,
            journal,
            tools,
        )
        .await
        .unwrap()
        .unwrap();
        Fixture {
            bridge,
            desktop,
            _root: root,
        }
    }

    fn endpoint(bridge: &DesktopMcp) -> (std::net::SocketAddr, String) {
        crate::mcp_bridge::testing::endpoint(&bridge.0[0].bridge)
    }

    async fn mcp(bridge: &DesktopMcp) -> (RpcClient, RpcInbox) {
        crate::mcp_bridge::testing::connect(&bridge.0[0].bridge).await
    }

    async fn initialized(bridge: &DesktopMcp) -> (RpcClient, RpcInbox) {
        initialized_server(bridge, 0).await
    }

    async fn initialized_server(bridge: &DesktopMcp, index: usize) -> (RpcClient, RpcInbox) {
        crate::mcp_bridge::testing::initialized(&bridge.0[index].bridge).await
    }

    fn click() -> Value {
        json!({"name":crate::browser_tools::NAME,"arguments":{"action":"click","reference":"1:0"}})
    }

    fn text(result: &Value) -> String {
        result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    #[tokio::test]
    async fn a_connection_without_the_session_token_gets_nothing() {
        let fixture = bridge(Decision::Accept).await;
        let (address, _) = endpoint(&fixture.bridge);
        let stream = TcpStream::connect(address).await.unwrap();
        let (read, mut write) = stream.into_split();
        write
            .write_all(format!("{}\n", json!({"token":"0".repeat(64)})).as_bytes())
            .await
            .unwrap();
        let mut greeting = String::new();
        let read = BufReader::new(read).read_line(&mut greeting).await;
        // The server drops the connection instead of greeting it: nothing to
        // speak MCP to, so nothing can reach the desktop.
        assert!(matches!(read, Ok(0) | Err(_)), "{greeting:?}");
        assert!(fixture.desktop.methods().await.is_empty());
    }

    #[tokio::test]
    async fn tools_are_unavailable_until_the_client_initializes() {
        let fixture = bridge(Decision::Accept).await;
        let (client, _inbox) = mcp(&fixture.bridge).await;
        let refused = client.call("tools/call", click()).await.unwrap_err();
        assert!(refused.to_string().contains("-32601"), "{refused}");
        let refused = client.call("tools/list", json!({})).await.unwrap_err();
        assert!(refused.to_string().contains("-32601"), "{refused}");
        assert!(fixture.desktop.methods().await.is_empty());
    }

    #[tokio::test]
    async fn the_tool_list_is_the_one_shared_definition() {
        let fixture = bridge(Decision::Accept).await;
        let (client, _inbox) = initialized(&fixture.bridge).await;
        let listed = client.call("tools/list", json!({})).await.unwrap();
        assert_eq!(listed["tools"], json!([crate::browser_tools::definition()]));
    }

    /// With the Windows tool too, each tool is its own server under its own
    /// name, and a Windows call takes the same approved path to its own
    /// desktop methods.
    #[tokio::test]
    async fn the_windows_tool_is_a_server_of_its_own_on_the_same_approved_path() {
        let fixture = serving(
            Decision::Accept,
            DesktopTools {
                browser: true,
                windows: true,
            },
        )
        .await;
        let config = fixture.bridge.native_config();
        assert!(config["synchord_browser"].is_object(), "{config}");
        assert!(config["synchord_windows"].is_object(), "{config}");
        assert_eq!(
            fixture.bridge.claude_names(),
            [
                "mcp__synchord_browser__synchord_browser",
                "mcp__synchord_windows__synchord_windows"
            ]
        );
        let servers = fixture.bridge.acp_servers();
        assert_eq!(servers[1]["name"], "synchord_windows");
        assert!(servers[1]["env"][0]["name"].as_str().is_some());
        assert_eq!(
            fixture.bridge.msp_servers()["synchord_windows"]["mode"],
            "optional"
        );
        fixture.bridge.begin(TurnId::new()).await;
        let (client, _inbox) = initialized_server(&fixture.bridge, 1).await;
        let listed = client.call("tools/list", json!({})).await.unwrap();
        assert_eq!(listed["tools"], json!([crate::windows_tools::definition()]));
        // The browser's tool is not this server's.
        let refused = client.call("tools/call", click()).await.unwrap();
        assert!(text(&refused).contains("Unknown Windows tool"), "{refused}");
        let result = client
            .call(
                "tools/call",
                json!({"name":"synchord_windows","arguments":{"action":"click","reference":"4:2"}}),
            )
            .await
            .unwrap();
        assert_eq!(result["isError"], false, "{result}");
        assert_eq!(text(&result), "{\"done\":\"invoked\"}");
        let methods = fixture.desktop.methods().await;
        let order: Vec<_> = methods
            .iter()
            .filter(|method| !method.starts_with("browser."))
            .collect();
        assert_eq!(
            order,
            [
                "windows.prepare",
                "approval.request",
                "windows.execute",
                "windows.cancel",
                "approval.dismiss"
            ]
        );
    }

    /// Allowed for the rest of the conversation, an
    /// operation of that kind is not asked about again: prepared, executed.
    #[tokio::test]
    async fn an_operation_allowed_for_the_conversation_is_not_asked_about_again() {
        let fixture = serving(
            Decision::ForTheConversation,
            DesktopTools {
                browser: false,
                windows: true,
            },
        )
        .await;
        fixture.bridge.begin(TurnId::new()).await;
        let (client, _inbox) = initialized(&fixture.bridge).await;
        let inspect =
            json!({"name":"synchord_windows","arguments":{"action":"inspect","window":"42"}});
        for _ in 0..2 {
            let result = client.call("tools/call", inspect.clone()).await.unwrap();
            assert_eq!(result["isError"], false, "{result}");
        }
        let methods = fixture.desktop.methods().await;
        let asked = methods
            .iter()
            .filter(|method| *method == "approval.request")
            .count();
        let ran = methods
            .iter()
            .filter(|method| *method == "windows.execute")
            .count();
        assert_eq!((asked, ran), (1, 2), "{methods:?}");
    }

    /// Allowed on its site always, the site is the
    /// desktop's to keep, and the conversation asks nothing more there.
    #[tokio::test]
    async fn a_site_allowed_always_is_kept_by_the_desktop() {
        let fixture = bridge(Decision::Always).await;
        fixture.bridge.begin(TurnId::new()).await;
        let (client, _inbox) = initialized(&fixture.bridge).await;
        for _ in 0..2 {
            let result = client.call("tools/call", click()).await.unwrap();
            assert_eq!(result["isError"], false, "{result}");
        }
        let methods = fixture.desktop.methods().await;
        let count = |name: &str| methods.iter().filter(|method| *method == name).count();
        assert_eq!(
            (
                count("approval.request"),
                count("browser.allow"),
                count("browser.execute")
            ),
            (1, 1, 2),
            "{methods:?}"
        );
    }

    /// A site the desktop always allows is not asked about, in any conversation.
    #[tokio::test]
    async fn a_site_the_desktop_always_allows_is_not_asked_about() {
        let fixture = bridge(Decision::SiteAllowed).await;
        fixture.bridge.begin(TurnId::new()).await;
        let (client, _inbox) = initialized(&fixture.bridge).await;
        let result = client.call("tools/call", click()).await.unwrap();
        assert_eq!(result["isError"], false, "{result}");
        let methods = fixture.desktop.methods().await;
        assert!(
            !methods.contains(&"approval.request".to_owned()),
            "{methods:?}"
        );
        assert!(
            methods.contains(&"browser.execute".to_owned()),
            "{methods:?}"
        );
    }

    /// A call that no turn owns has nobody to answer an approval and nothing to
    /// attribute the result to, so it must stop before the desktop hears of it.
    #[tokio::test]
    async fn a_call_outside_a_turn_never_reaches_the_desktop() {
        let fixture = bridge(Decision::Accept).await;
        let (client, _inbox) = initialized(&fixture.bridge).await;
        let result = client.call("tools/call", click()).await.unwrap();
        assert_eq!(result["isError"], true);
        assert!(
            text(&result).contains("No active conversation turn"),
            "{result}"
        );
        assert!(fixture.desktop.methods().await.is_empty());
    }

    #[tokio::test]
    async fn only_the_synchord_browser_tool_is_served() {
        let fixture = bridge(Decision::Accept).await;
        fixture.bridge.begin(TurnId::new()).await;
        let (client, _inbox) = initialized(&fixture.bridge).await;
        let result = client
            .call(
                "tools/call",
                json!({"name":"shell","arguments":{"command":"id"}}),
            )
            .await
            .unwrap();
        assert_eq!(result["isError"], true);
        assert!(text(&result).contains("Unknown browser tool"), "{result}");
        assert!(fixture.desktop.methods().await.is_empty());
    }

    #[tokio::test]
    async fn an_approved_operation_is_prepared_approved_and_executed_once() {
        let fixture = bridge(Decision::Accept).await;
        fixture.bridge.begin(TurnId::new()).await;
        let (client, _inbox) = initialized(&fixture.bridge).await;
        let result = client.call("tools/call", click()).await.unwrap();
        assert_eq!(result["isError"], false, "{result}");
        assert_eq!(text(&result), "clicked Apply change");
        let methods = fixture.desktop.methods().await;
        assert_eq!(
            methods.iter().filter(|m| *m == "browser.execute").count(),
            1,
            "{methods:?}"
        );
        let order: Vec<_> = methods
            .iter()
            .filter(|m| {
                m.starts_with("browser.prepare")
                    || *m == "approval.request"
                    || *m == "browser.execute"
            })
            .collect();
        assert_eq!(
            order,
            ["browser.prepare", "approval.request", "browser.execute"]
        );
    }

    /// In full access nothing is asked: prepared,
    /// then executed, with no approval between.
    #[tokio::test]
    async fn a_conversation_in_full_access_is_not_asked() {
        let fixture = bridge(Decision::Decline).await;
        let snapshot = Arc::new(Mutex::new(crate::session::snapshot_saved_in(
            "bypassPermissions",
        )));
        fixture
            .bridge
            .attach(snapshot, Arc::new(Mutex::new(())))
            .await;
        fixture.bridge.begin(TurnId::new()).await;
        let (client, _inbox) = initialized(&fixture.bridge).await;
        let result = client.call("tools/call", click()).await.unwrap();
        assert_eq!(result["isError"], false, "{result}");
        let methods = fixture.desktop.methods().await;
        let order: Vec<_> = methods
            .iter()
            .filter(|m| m.starts_with("browser.") || *m == "approval.request")
            .filter(|m| *m != "browser.cancel")
            .collect();
        assert_eq!(order, ["browser.prepare", "browser.execute"], "{methods:?}");
    }

    /// A mode that approves everything but is not full access still asks:
    /// Claude's own accepting of edits does not reach Synchord's tools.
    #[tokio::test]
    async fn a_conversation_short_of_full_access_is_still_asked() {
        let fixture = bridge(Decision::Decline).await;
        let snapshot = Arc::new(Mutex::new(crate::session::snapshot_saved_in("acceptEdits")));
        fixture
            .bridge
            .attach(snapshot, Arc::new(Mutex::new(())))
            .await;
        fixture.bridge.begin(TurnId::new()).await;
        let (client, _inbox) = initialized(&fixture.bridge).await;
        let result = client.call("tools/call", click()).await.unwrap();
        assert_eq!(result["isError"], true, "{result}");
        let methods = fixture.desktop.methods().await;
        assert!(
            methods.contains(&"approval.request".to_owned()),
            "{methods:?}"
        );
        assert!(
            !methods.contains(&"browser.execute".to_owned()),
            "{methods:?}"
        );
    }

    /// Grok Build has a second, live control beside the mode it launched in:
    /// `approval`, its `/always-approve off` (`set_grok_approval`). It leaves
    /// `permission_mode` at `always-approve`, as
    /// `tests/grok_permission_modes.rs` pins, and from then Grok asks the
    /// person before a file edit. A conversation the person switched to Ask
    /// is not one whose Agent "approves every call" (`full_access.rs`), so
    /// Synchord's own tools ask there too.
    #[tokio::test]
    async fn a_grok_conversation_switched_to_ask_is_asked() {
        use crate::acp_session::{
            GROK_APPROVAL_ASK, GROK_APPROVAL_AUTO, grok_approval_option, grok_permission_option,
        };
        async fn grok(approval: &str) -> (DesktopMcp, Desktop, tempfile::TempDir) {
            let root = tempfile::tempdir().unwrap();
            let session_id = SessionId::new();
            let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
            let desktop = desktop(Decision::Decline).await;
            let bridge = DesktopMcp::start(
                desktop.client.clone(),
                AgentKind::Grok,
                session_id,
                journal,
                DesktopTools {
                    browser: true,
                    windows: false,
                },
            )
            .await
            .unwrap()
            .unwrap();
            let mut snapshot = crate::session::snapshot_saved_in("always-approve");
            snapshot.config_options = vec![
                grok_permission_option("always-approve"),
                grok_approval_option(approval),
            ];
            bridge
                .attach(Arc::new(Mutex::new(snapshot)), Arc::new(Mutex::new(())))
                .await;
            bridge.begin(TurnId::new()).await;
            (bridge, desktop, root)
        }

        // As launched, approving every call outside the sandbox: not asked.
        let (bridge, desktop, _root) = grok(GROK_APPROVAL_AUTO).await;
        let (client, _inbox) = initialized(&bridge).await;
        let result = client.call("tools/call", click()).await.unwrap();
        assert_eq!(result["isError"], false, "{result}");
        let methods = desktop.methods().await;
        assert!(
            !methods.contains(&"approval.request".to_owned()),
            "{methods:?}"
        );

        // Switched to Ask by the person: asked, and here declined.
        let (bridge, desktop, _root) = grok(GROK_APPROVAL_ASK).await;
        let (client, _inbox) = initialized(&bridge).await;
        let result = client.call("tools/call", click()).await.unwrap();
        let methods = desktop.methods().await;
        assert!(
            methods.contains(&"approval.request".to_owned()),
            "a Grok conversation switched to Ask ran a browser operation unasked: {methods:?}"
        );
        assert!(
            !methods.contains(&"browser.execute".to_owned()),
            "{methods:?}"
        );
        assert_eq!(result["isError"], true, "{result}");
    }

    /// Muse Code in full access with a tightened permission profile beside
    /// it (`:read-only` commits approval `onRequest` and a sandboxed
    /// filesystem while the approval mode still reports `allowAll`, measured
    /// on 1.4.24): Synchord's tools ask there too, as Muse itself does. No
    /// profile, or `:unrestricted`, keeps full access unasked.
    #[tokio::test]
    async fn a_muse_conversation_with_a_tightened_profile_is_asked() {
        async fn muse(profile: Option<&str>) -> (DesktopMcp, Desktop, tempfile::TempDir) {
            let root = tempfile::tempdir().unwrap();
            let session_id = SessionId::new();
            let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
            let desktop = desktop(Decision::Decline).await;
            let bridge = DesktopMcp::start(
                desktop.client.clone(),
                AgentKind::Muse,
                session_id,
                journal,
                DesktopTools {
                    browser: true,
                    windows: false,
                },
            )
            .await
            .unwrap()
            .unwrap();
            let mut snapshot = crate::session::snapshot_saved_in("full-access");
            if let Some(profile) = profile {
                snapshot
                    .config_options
                    .push(synchord_protocol::SessionConfigOption {
                        id: "permission_profile".to_owned(),
                        name: "Permission profile".to_owned(),
                        description: None,
                        category: Some("mode".to_owned()),
                        current_value: synchord_protocol::SessionConfigValue::String(
                            profile.to_owned(),
                        ),
                        choices: Vec::new(),
                        change_behavior: synchord_protocol::SessionConfigChangeBehavior::Live,
                    });
            }
            bridge
                .attach(Arc::new(Mutex::new(snapshot)), Arc::new(Mutex::new(())))
                .await;
            bridge.begin(TurnId::new()).await;
            (bridge, desktop, root)
        }

        for profile in [None, Some(""), Some(":unrestricted")] {
            let (bridge, desktop, _root) = muse(profile).await;
            let (client, _inbox) = initialized(&bridge).await;
            let result = client.call("tools/call", click()).await.unwrap();
            assert_eq!(result["isError"], false, "{profile:?}: {result}");
            let methods = desktop.methods().await;
            assert!(
                !methods.contains(&"approval.request".to_owned()),
                "{profile:?}: {methods:?}"
            );
        }
        let (bridge, desktop, _root) = muse(Some(":read-only")).await;
        let (client, _inbox) = initialized(&bridge).await;
        let result = client.call("tools/call", click()).await.unwrap();
        let methods = desktop.methods().await;
        assert!(
            methods.contains(&"approval.request".to_owned()),
            "a Muse conversation tightened to :read-only ran a browser operation unasked: {methods:?}"
        );
        assert!(
            !methods.contains(&"browser.execute".to_owned()),
            "{methods:?}"
        );
        assert_eq!(result["isError"], true, "{result}");
    }

    #[tokio::test]
    async fn switching_grok_approval_to_ask_live_asks_for_windows_tool_too() {
        use crate::acp_session::{
            GROK_APPROVAL_ASK, GROK_APPROVAL_AUTO, grok_approval_option, grok_permission_option,
        };
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let desktop = desktop(Decision::Decline).await;
        let bridge = DesktopMcp::start(
            desktop.client.clone(),
            AgentKind::Grok,
            session_id,
            journal,
            DesktopTools {
                browser: false,
                windows: true,
            },
        )
        .await
        .unwrap()
        .unwrap();
        let mut initial = crate::session::snapshot_saved_in("always-approve");
        initial.config_options = vec![
            grok_permission_option("always-approve"),
            grok_approval_option(GROK_APPROVAL_AUTO),
        ];
        let snapshot = Arc::new(Mutex::new(initial));
        bridge
            .attach(snapshot.clone(), Arc::new(Mutex::new(())))
            .await;
        bridge.begin(TurnId::new()).await;
        let (client, _inbox) = initialized(&bridge).await;
        let win_click =
            json!({"name":"synchord_windows","arguments":{"action":"click","reference":"4:2"}});

        // Auto-approve outside sandbox: runs unasked.
        let ok = client.call("tools/call", win_click.clone()).await.unwrap();
        assert_eq!(ok["isError"], false, "{ok}");
        assert!(
            !desktop
                .methods()
                .await
                .contains(&"approval.request".to_owned())
        );

        // Live switch to Ask: next Windows tool call asks and is declined.
        snapshot.lock().await.config_options = vec![
            grok_permission_option("always-approve"),
            grok_approval_option(GROK_APPROVAL_ASK),
        ];
        let refused = client.call("tools/call", win_click.clone()).await.unwrap();
        assert_eq!(refused["isError"], true, "{refused}");
        let methods = desktop.methods().await;
        assert!(
            methods.contains(&"approval.request".to_owned()),
            "{methods:?}"
        );
        assert_eq!(
            methods.iter().filter(|m| *m == "windows.execute").count(),
            1,
            "{methods:?}"
        );
    }

    /// The negative property `--allowedTools` must not erode: Claude skipping
    /// its own prompt does not skip Synchord's.
    #[tokio::test]
    async fn a_denied_operation_never_executes_and_is_cleaned_up() {
        let fixture = bridge(Decision::Decline).await;
        fixture.bridge.begin(TurnId::new()).await;
        let (client, _inbox) = initialized(&fixture.bridge).await;
        let result = client.call("tools/call", click()).await.unwrap();
        assert_eq!(result["isError"], true);
        assert!(text(&result).contains("denied"), "{result}");
        let methods = fixture.desktop.methods().await;
        assert!(
            !methods.contains(&"browser.execute".to_owned()),
            "{methods:?}"
        );
        assert!(
            methods.contains(&"approval.request".to_owned()),
            "{methods:?}"
        );
        // The prepared operation and the approval are both released.
        assert!(
            methods.contains(&"browser.cancel".to_owned()),
            "{methods:?}"
        );
        assert!(
            methods.contains(&"approval.dismiss".to_owned()),
            "{methods:?}"
        );
    }

    /// Ending the turn while the user has not decided yet must end the call,
    /// withdraw the dialog and leave nothing to execute later.
    #[tokio::test]
    async fn ending_the_turn_withdraws_an_undecided_approval() {
        let fixture = bridge(Decision::Pending).await;
        fixture.bridge.begin(TurnId::new()).await;
        let (client, _inbox) = initialized(&fixture.bridge).await;
        let call = tokio::spawn(async move { client.call("tools/call", click()).await });
        for _ in 0..100 {
            if fixture
                .desktop
                .methods()
                .await
                .contains(&"approval.request".to_owned())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        fixture.bridge.cancel();
        let result = timeout(Duration::from_secs(5), call)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(result["isError"], true);
        assert!(
            text(&result).contains("turn ended or was cancelled"),
            "{result}"
        );
        let methods = fixture.desktop.methods().await;
        assert!(
            !methods.contains(&"browser.execute".to_owned()),
            "{methods:?}"
        );
        assert!(
            methods.contains(&"approval.dismiss".to_owned()),
            "{methods:?}"
        );
    }

    #[tokio::test]
    async fn a_repeated_request_id_is_refused() {
        let fixture = bridge(Decision::Accept).await;
        let (address, token) = endpoint(&fixture.bridge);
        let stream = TcpStream::connect(address).await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut reader = BufReader::new(read);
        write
            .write_all(format!("{}\n", json!({"token":token})).as_bytes())
            .await
            .unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        for _ in 0..2 {
            write
                .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ping\",\"params\":{}}\n")
                .await
                .unwrap();
        }
        let mut first = String::new();
        let mut second = String::new();
        reader.read_line(&mut first).await.unwrap();
        reader.read_line(&mut second).await.unwrap();
        let first: Value = serde_json::from_str(&first).unwrap();
        let second: Value = serde_json::from_str(&second).unwrap();
        assert_eq!(first["result"], json!({}));
        assert_eq!(second["error"]["code"], -32600, "{second}");
    }

    /// What reaches the timeline and the image journal from a completed call.
    #[test]
    fn a_result_becomes_one_mcp_detail_with_stored_bounded_images() {
        let root = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(root.path(), SessionId::new()).unwrap();
        let store = journal.tool_images();
        let mut event = SessionEventKind::tool_call(
            synchord_protocol::ToolCallId::parse("call-1".to_owned()).unwrap(),
            "synchord_browser".into(),
            ToolCallStatus::Completed,
        );
        let image = json!({"type":"image","mimeType":"image/png","data":PNG_1X1});
        let content = json!([
            {"type":"text","text":"captured"},
            image, image, image, image, image,
            {"type":"image","mimeType":"image/png","data":"not base64 !"},
        ]);
        attach_result(
            &mut event,
            DesktopTool::Browser,
            &json!({"action":"screenshot"}),
            &content,
            &store,
        );
        let SessionEventKind::ToolCall {
            detail:
                Some(ToolDetail::Mcp {
                    server,
                    result,
                    images,
                    ..
                }),
            ..
        } = event
        else {
            panic!("expected an MCP detail");
        };
        assert_eq!(server, crate::browser_tools::NAME);
        assert!(result.unwrap().text.contains("captured"));
        let images = images.unwrap();
        // Bounded at four, and the fifth valid image and the invalid one are
        // not silently promoted into the list.
        assert_eq!(images.len(), 4);
        assert!(
            images
                .iter()
                .all(|image| matches!(image, ToolImage::Stored { .. }))
        );
    }
}
