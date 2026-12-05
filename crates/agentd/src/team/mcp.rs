//! A conversation's MCP server for the team tool. Calls go to its lead port.
use std::sync::Arc;

use serde_json::{Value, json};
use synchord_protocol::{SessionEventKind, TurnId};
use tokio::sync::watch;

use super::{LeadLaunch, LeadPort, TOOL, definition};
use crate::mcp_bridge::{CallFuture, CallSignals, McpBridge, McpTools, failure};

#[derive(Clone)]
pub(crate) struct TeamMcp(Arc<Lifetime>);

struct Lifetime {
    bridge: McpBridge,
    state: Arc<State>,
}

struct State {
    port: LeadPort,
    /// The lead's turn in progress: a call belongs to it, and a wait ends
    /// with it.
    turn: watch::Sender<Option<TurnId>>,
}

impl TeamMcp {
    pub(crate) async fn for_lead(
        launch: Option<LeadLaunch>,
    ) -> Result<Option<Self>, Box<dyn std::error::Error + Send + Sync>> {
        match launch.filter(|launch| launch.enabled) {
            Some(launch) => Self::start(launch.port).await.map(Some),
            None => Ok(None),
        }
    }

    async fn start(port: LeadPort) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let state = Arc::new(State {
            port,
            turn: watch::channel(None).0,
        });
        let bridge = McpBridge::start(state.clone()).await?;
        Ok(Self(Arc::new(Lifetime { bridge, state })))
    }

    pub(crate) fn native_config(&self) -> Value {
        json!({TOOL: self.0.bridge.config()})
    }

    pub(crate) fn acp_config(&self) -> Value {
        self.0.bridge.acp_config(TOOL)
    }

    pub(crate) fn msp_config(&self) -> Value {
        self.0.bridge.msp_config()
    }

    pub(crate) fn antigravity_config(&self) -> (String, Value) {
        self.0.bridge.antigravity_config(TOOL)
    }

    pub(crate) fn is_open(&self) -> bool {
        self.0.bridge.is_open()
    }

    pub(crate) fn observe_turn(&self, turn: Option<&TurnId>, event: &SessionEventKind) {
        match (event, turn) {
            (SessionEventKind::TurnStarted { .. }, Some(turn)) => self.begin(turn.clone()),
            (SessionEventKind::TurnCompleted { .. }, Some(turn)) => self.cancel_turn(turn),
            (SessionEventKind::AgentExited { .. }, _) => self.close(),
            _ => {}
        }
    }

    fn begin(&self, turn: TurnId) {
        self.0.state.turn.send_replace(Some(turn));
    }

    pub(crate) fn cancel_turn(&self, turn: &TurnId) {
        self.0.state.turn.send_if_modified(|current| {
            let active = current.as_ref() == Some(turn);
            if active {
                *current = None;
            }
            active
        });
    }

    pub(crate) fn cancel(&self) {
        self.0.state.turn.send_replace(None);
    }

    pub(crate) fn close(&self) {
        self.cancel();
        self.0.bridge.close();
    }

    #[cfg(test)]
    fn bridge(&self) -> &McpBridge {
        &self.0.bridge
    }
}

impl McpTools for State {
    fn server_name(&self) -> &'static str {
        "Synchord team"
    }

    fn tools(&self) -> Value {
        json!([definition()])
    }

    fn call(self: Arc<Self>, params: Value, signals: CallSignals) -> CallFuture {
        Box::pin(async move {
            if params["name"] != TOOL {
                return failure("Unknown team tool.");
            }
            let mut turn = self.turn.subscribe();
            if turn.borrow_and_update().is_none() {
                return failure("No active turn of this conversation owns this call.");
            }
            if signals.ended() {
                return failure("The call was cancelled.");
            }
            let CallSignals {
                mut disconnected,
                mut stopped,
                mut cancelled,
            } = signals;
            let ended = async move {
                tokio::select! {
                    _ = disconnected.changed() => {}
                    _ = stopped.changed() => {}
                    _ = cancelled.changed() => {}
                    _ = turn.changed() => {}
                }
            };
            let answer = self.port.call(params["arguments"].clone(), ended).await;
            json!({"content":[{"type":"text","text":answer.text}],"isError":answer.is_error})
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_bridge::testing;
    use std::sync::Weak;
    use synchord_protocol::{SessionId, connect_rpc};

    /// A port whose service is gone: every call that reaches it is refused by
    /// the port itself, which is enough to tell the server's own checks apart.
    fn orphan_port() -> LeadPort {
        let (service, _desktop) = tokio::io::duplex(1024);
        let (read, write) = tokio::io::split(service);
        let (client, _inbox) = connect_rpc(read, write);
        LeadPort {
            state: Weak::new(),
            client,
            lead: SessionId::new(),
        }
    }

    fn call() -> Value {
        json!({"name":TOOL,"arguments":{"action":"list"}})
    }

    fn text(result: &Value) -> String {
        result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    #[tokio::test]
    async fn the_server_lists_the_one_team_tool() {
        let server = TeamMcp::start(orphan_port()).await.unwrap();
        let (client, _inbox) = testing::initialized(server.bridge()).await;
        let listed = client.call("tools/list", json!({})).await.unwrap();
        assert_eq!(listed["tools"], json!([definition()]));
        assert_eq!(
            server.native_config()[TOOL]["args"],
            json!(["--browser-mcp"])
        );
    }

    #[tokio::test]
    async fn a_call_outside_the_leads_turn_is_refused_before_the_service() {
        let server = TeamMcp::start(orphan_port()).await.unwrap();
        let (client, _inbox) = testing::initialized(server.bridge()).await;
        let result = client.call("tools/call", call()).await.unwrap();
        assert_eq!(result["isError"], true);
        assert!(text(&result).contains("No active turn"), "{result}");

        server.begin(TurnId::new());
        let result = client.call("tools/call", call()).await.unwrap();
        // Past the server's checks, the port answers.
        assert!(text(&result).contains("service is stopping"), "{result}");

        server.cancel();
        let result = client.call("tools/call", call()).await.unwrap();
        assert!(text(&result).contains("No active turn"), "{result}");
    }

    #[tokio::test]
    async fn only_the_team_tool_is_served() {
        let server = TeamMcp::start(orphan_port()).await.unwrap();
        server.begin(TurnId::new());
        let (client, _inbox) = testing::initialized(server.bridge()).await;
        let result = client
            .call(
                "tools/call",
                json!({"name":"synchord_browser","arguments":{}}),
            )
            .await
            .unwrap();
        assert_eq!(result["isError"], true);
        assert!(text(&result).contains("Unknown team tool"), "{result}");
    }
}
