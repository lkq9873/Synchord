use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum CodexWebSearchMode {
    Disabled,
    Cached,
    Live,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum MuseSandboxNetwork {
    Restricted,
    ProxyOnly,
    Enabled,
}

/// Only fields supported by the chosen Agent are accepted. An omitted field
/// leaves that Agent's existing startup choice alone.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionToolRestrictions {
    /// Claude Code's built-in tool names. An empty list disables all built-ins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub allow_tools: Option<Vec<String>>,
    /// Claude Code's denied tool names or globs such as `mcp__*`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub disallow_tools: Option<Vec<String>>,
    /// Grok Build and Muse Code's built-in web search and fetch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub disable_web_tools: Option<bool>,
    /// Grok Build's native subagent spawning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub disable_subagents: Option<bool>,
    /// Muse Code and Antigravity's non-shell write tools. Read from earlier
    /// conversations only (until 2026-11-29): a new one with it is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub disable_write: Option<bool>,
    /// Muse Code and Antigravity's model-facing shell tools. Read from earlier
    /// conversations only, as `disable_write` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub disable_shell: Option<bool>,
    /// Muse Code's question tool in the main conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub disable_request_user_input: Option<bool>,
    /// Muse Code's host sandbox network mode. Requires a sandboxed host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sandbox_network: Option<MuseSandboxNetwork>,
    /// Codex's built-in web search mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub web_search_mode: Option<CodexWebSearchMode>,
}

/// The options saved at creation, read by `session.launchOptions`.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionLaunchOptions {
    /// Empty when no tool restrictions were chosen.
    pub tool_restrictions: SessionToolRestrictions,
    /// The person's instructions as supplied at creation, if present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub append_system_prompt: Option<String>,
}
