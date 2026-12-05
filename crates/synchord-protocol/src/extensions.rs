//! Inventories and scoped management reported by the Agents. Never carry server launch
//! configuration, environment variables, headers or authentication material back:
//! `AddMcpServerParams` hands a new server to the Agent's own CLI and is never
//! echoed, stored or reported.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{AgentKind, AgentPath, SessionId};

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadAgentExtensionsParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    #[serde(default)]
    #[ts(optional)]
    pub session_id: Option<SessionId>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionKind {
    Commands,
    CommandsAndSkills,
    Skills,
    Plugins,
    McpServers,
    /// Commands the Agent runs on its own events.
    Hooks,
    /// Apps (connectors) the Agent's account connects, which a plugin may
    /// bring (Codex).
    Apps,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionReadStatus {
    Ready,
    Unavailable,
    Error,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionEntry {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub management: Option<ExtensionManagement>,
    /// The tools an MCP server gives the Agent, as the Agent reports them
    /// once connected; empty when it does not say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<ExtensionTool>>", optional)]
    pub tools: Vec<ExtensionTool>,
    /// Why a server that failed did, where its Agent names a cause the
    /// person can fix. Read from the Agent's code for it alone, never from
    /// its error text, which can hold the credential that was refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub failure: Option<ExtensionFailure>,
}

/// A failed MCP server's cause the person can fix, as Claude Code names it
/// (`mcp_status`'s `error_code`, 2.1.306; new causes are Claude Code's to add).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionFailure {
    /// A claude.ai connector refused the Agent's claude.ai sign-in
    /// (`CLAUDEAI_BEARER_REJECTED`): sign in again.
    ClaudeAiSignInRejected,
    /// An Anthropic server refused its credential
    /// (`FIRST_PARTY_AUTH_REJECTED`): the claude.ai sign-in, or for the
    /// Claude Design server its own `/design-login`.
    AnthropicSignInRejected,
    /// A server of the project's own configuration waiting for the person's
    /// approval (`APPROVAL_REQUIRED`).
    ApprovalRequired,
}

/// A tool an MCP server gives the Agent.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionTool {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionAction {
    Enable,
    Disable,
    Reconnect,
    /// Take it out of the Agent's configuration in that scope.
    Remove,
    /// Bring an installed plugin to its marketplace's latest version.
    Update,
    /// Start an MCP server's sign-in: the Agent answers a URL the user opens
    /// in their browser, waits for the browser to come back, and
    /// `agent.extension.signIn` reports how it ended.
    SignIn,
    /// Remove an MCP server's stored sign-in.
    SignOut,
    /// Let the Agent run a hook as it is now (Codex runs only trusted hooks).
    Trust,
    /// A Muse Code skill's middle state: installed, listed
    /// `user-invocable-only`, between on and off.
    UserInvocableOnly,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionChangeEffect {
    Configuration,
    Conversation,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionManagement {
    /// Opaque, context-bound identity; revalidated against a fresh native list.
    pub reference: String,
    pub actions: Vec<ExtensionAction>,
    /// The scope being changed, which may differ from the extension's source.
    pub scope: String,
    pub effect: ExtensionChangeEffect,
    /// The configuration scope `Remove` takes it out of, when that is not
    /// `scope`: a live conversation's server is switched in the conversation
    /// but removed from the configuration it came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub removes_from: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApplyExtensionActionParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    #[serde(default)]
    #[ts(optional)]
    pub session_id: Option<SessionId>,
    pub kind: ExtensionKind,
    pub reference: String,
    pub action: ExtensionAction,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionActionStatus {
    /// The subsequent native reading confirms the requested state.
    Confirmed,
    /// The native operation succeeded, but its listing does not report state.
    Accepted,
    /// The operation returned, but the subsequent reading failed or disagreed.
    Unconfirmed,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApplyExtensionActionResponse {
    pub status: ExtensionActionStatus,
    pub scope: String,
    pub effect: ExtensionChangeEffect,
    pub inventory: AgentExtensions,
    /// Apps an installed plugin connects that its user still has to sign in
    /// to (Codex).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<AppSignIn>>", optional)]
    pub sign_in_needed: Vec<AppSignIn>,
    /// Where the user signs in, for `sign_in`; the Agent is waiting for the
    /// browser to come back to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub authorization_url: Option<String>,
    /// For an install: nothing was installed, because the plugin installs by
    /// running this command, which a person accepts first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub command_to_accept: Option<crate::PluginInstallCommand>,
    /// For an install: nothing was installed yet because the plugin comes from
    /// a third-party or partner source and requires explicit trust confirmation
    /// (`acceptTrust: true`) after showing this verbatim vendor notice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub trust_notice: Option<String>,
    /// For an install: the settings the installed plugin declares, to fill
    /// in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<crate::PluginOption>>", optional)]
    pub options: Vec<crate::PluginOption>,
}

/// An app a plugin connects that its user has yet to sign in to.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AppSignIn {
    pub name: String,
    /// Where the user connects it, in their browser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
}

/// `agent.extension.signIn`: how a sign-in started with `sign_in` ended, once
/// the Agent reports it or stops waiting for the browser.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionSignInNotification {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub session_id: Option<SessionId>,
    /// The server, by the name the Agent lists it under.
    pub name: String,
    pub success: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionSection {
    pub kind: ExtensionKind,
    pub status: ExtensionReadStatus,
    /// The listing interface, or the live session whose reading this is.
    pub source: String,
    pub entries: Vec<ExtensionEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<String>,
    pub truncated: bool,
    pub issue_count: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentExtensions {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub session_id: Option<SessionId>,
    pub sections: Vec<ExtensionSection>,
    /// Synchord provides this tool in this Agent's native conversations on
    /// this host. This does not claim that a configured MCP server connected.
    pub browser_bridge: bool,
    /// Likewise the Windows tool: other apps' windows, on a Windows desktop.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub windows_bridge: bool,
    /// How this Agent's CLI can add an MCP server; absent when it cannot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mcp_add: Option<McpAddSupport>,
    /// Whether its plugin catalog can be browsed and installed from here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub plugin_catalog: bool,
    /// Whether its CLI installs a plugin from a folder
    /// (`agent.plugin.installFolder`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub plugin_folder: bool,
    /// Sources this Agent can import plugins from (`agent.plugin.import`,
    /// e.g. `["claude", "gemini"]` for Antigravity via `agy plugin import`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub plugin_import_sources: Vec<String>,
}

/// Where an Agent keeps an MCP server or a plugin it is given.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionScope {
    /// Every project of the user.
    User,
    /// The workspace, shared with everyone working in it.
    Project,
    /// The workspace, for this user alone (Claude Code's `local`).
    Local,
}

/// What an Agent's `mcp add` takes.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct McpAddSupport {
    /// The scopes it can write, the default first.
    pub scopes: Vec<ExtensionScope>,
    /// Whether a URL server can be given headers.
    pub headers: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct McpNamedValue {
    pub name: String,
    pub value: String,
}

/// A server to launch as a command, or to reach at a URL.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(tag = "type", rename_all = "snake_case")]
pub enum McpServerSpec {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: Vec<McpNamedValue>,
    },
    Http {
        url: String,
        #[serde(default)]
        headers: Vec<McpNamedValue>,
    },
}

/// `agent.mcp.add`: write an MCP server into the Agent's configuration with
/// its own CLI. Nothing is started here; the Agent starts it when it loads its
/// configuration. Answered as `ApplyExtensionActionResponse`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AddMcpServerParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    #[serde(default)]
    #[ts(optional)]
    pub session_id: Option<SessionId>,
    pub name: String,
    pub server: McpServerSpec,
    pub scope: ExtensionScope,
}
