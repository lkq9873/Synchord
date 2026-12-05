//! Desktop-owned tools: the conversation's browser, and other apps' windows
//! on Windows. Vendor tool schemas stay in their adapters.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ApprovalDetail, ApprovalId, SessionId, TurnId};

#[derive(Clone, Debug, Default, Deserialize, Serialize, TS)]
#[serde(default, rename_all = "camelCase")]
pub struct DesktopClientCapabilities {
    pub browser_tools_v1: bool,
    /// The desktop can read and operate other apps' windows (Windows only).
    pub windows_tools_v1: bool,
    /// The desktop can start a browser of its own for an Agent that drives
    /// one itself -- Antigravity's browser subagent -- on `agentBrowser.ensure`.
    pub agent_browser_v1: bool,
}

/// The desktop's browser for an Agent: its DevTools port on the loopback
/// and the browser's own WebSocket path, as Chrome writes both to
/// `DevToolsActivePort`. The answer to `agentBrowser.ensure`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentBrowserEndpoint {
    pub port: u16,
    pub path: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, TS)]
#[serde(default, rename_all = "camelCase")]
pub struct AgentdInitializeParams {
    pub client_capabilities: DesktopClientCapabilities,
    /// Opt in before sending any work. The reply identifies the scope to put
    /// on every subsequent request, response and notification on this pipe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub require_service_scope: Option<bool>,
    /// Reconnect only to the originally chosen durable service namespace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub expected_service_id: Option<crate::ServiceId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<crate::NativeHistoryLocation>>", optional)]
    pub native_history_locations: Vec<crate::NativeHistoryLocation>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
#[ts(tag = "action", rename_all = "snake_case")]
pub enum BrowserOperation {
    Open { url: String },
    Inspect,
    Click { reference: String },
    Type { reference: String, text: String },
    Screenshot,
}

/// One operation on another app's window, through UI Automation rather than
/// the mouse or keyboard. `window` is an id `list` gave; `reference` names a
/// control the latest `inspect` gave.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
#[ts(tag = "action", rename_all = "snake_case")]
pub enum WindowsOperation {
    List,
    Inspect {
        window: String,
    },
    Click {
        reference: String,
    },
    Type {
        reference: String,
        text: String,
    },
    /// Keys sent to a control, or to what has the focus in a window, as
    /// window messages: characters as they are, `{Enter}` or `{Ctrl+S}` for
    /// keys. Exactly one of `reference` and `window`.
    Press {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        reference: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        window: Option<String>,
        keys: String,
    },
    Screenshot {
        window: String,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DesktopToolContext {
    pub request_id: ApprovalId,
    pub session_id: SessionId,
    pub turn_id: TurnId,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserToolRequest {
    pub context: DesktopToolContext,
    pub operation: BrowserOperation,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WindowsToolRequest {
    pub context: DesktopToolContext,
    pub operation: WindowsOperation,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DesktopToolPrepared {
    pub title: String,
    pub detail: ApprovalDetail,
    /// What allowing this operation may cover for the rest of the
    /// conversation, if the user says so: reading, or acting in one window
    /// or on one site. Absent, it is allowed once or not at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub grant: Option<DesktopToolGrant>,
    /// The operation is on a site the user always allows the Agent on (the
    /// desktop's list): nothing is asked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub allowed: bool,
}

/// A kind of operation a user can allow for the rest of a conversation.
#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DesktopToolGrant {
    pub kind: DesktopToolGrantKind,
    /// What an `act` grant is bound to -- a window's id, a page's origin;
    /// empty for `read`.
    #[serde(default)]
    pub scope: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum DesktopToolGrantKind {
    /// Reading: listing, inspecting, capturing.
    Read,
    /// Acting: opening, clicking, typing, pressing keys.
    Act,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DesktopToolResult {
    pub success: bool,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub image_data_url: Option<String>,
}
