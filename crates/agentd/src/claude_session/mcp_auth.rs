//! Signing in to an MCP server from a running Claude Code conversation.
//! Claude Code 2.1.283's `mcp_authenticate` control request answers the URL
//! to open (`authUrl`) and waits on a local callback for the browser; the
//! server's `mcp_status` turns `connected` once the browser has come back
//! (measured with a stand-in OAuth server,
//! a local measurement).

use serde_json::{Value, json};

use super::ClaudeSession;

impl ClaudeSession {
    /// Starts the server's sign-in and answers Claude Code's reply.
    pub(crate) async fn mcp_authenticate(&self, name: &str) -> Result<Value, String> {
        self.call_control(json!({"subtype": "mcp_authenticate", "serverName": name}))
            .await
            .map_err(|_| "Claude Code could not start the server's sign-in.".to_owned())
    }

    /// The conversation's MCP servers and how each is connected.
    pub(crate) async fn mcp_status(&self) -> Result<Value, String> {
        self.call_control(json!({"subtype": "mcp_status"}))
            .await
            .map_err(|_| "Claude Code could not report its MCP servers.".to_owned())
    }
}
