//! Structured `@` context mentions (`session.mentions.list` and
//! `turn.start.mentions`): past conversations, terminals, rules, and MCP
//! tools/resources/prompts.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::SessionId;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum ContextMentionKind {
    Conversation,
    Terminal,
    Rule,
    McpTool,
    McpResource,
    McpPrompt,
}

/// One candidate shown in the `@` mention picker, grouped by `kind`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContextMentionCandidate {
    pub kind: ContextMentionKind,
    /// Canonical identifier for this item (cascade ID, terminal process ID,
    /// rule `file://` URI, `server/tool`, MCP resource URI, or `server/prompt`).
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub server_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub updated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub step_count: Option<u32>,
    /// Measured `transcript.jsonl` byte size for a past conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub size_bytes: Option<u64>,
    /// Estimated token cost (`size_bytes / 4`) if the Agent reads the full
    /// referenced conversation transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub estimated_tokens: Option<u64>,
    /// True when the conversation exceeds the maximum safe reference size and
    /// `turn.start` will refuse attaching it until compacted.
    #[serde(default)]
    pub oversized: bool,
    /// Human-readable size hint when a conversation is large or oversized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub size_warning: Option<String>,
}

/// Compact summary of one structured `@` context reference recorded on a turn
/// or queued prompt. Large payloads (such as terminal `selectionContent`) are
/// summarized by byte count rather than copied into durable records.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContextMentionSummary {
    pub kind: ContextMentionKind,
    /// Canonical identifier: cascade ID, terminal process ID, rule `file://`
    /// URI, `server/tool`, MCP resource URI, or `server/prompt`.
    pub id: String,
    /// Display label for the reference chip (conversation title, terminal name,
    /// rule name, tool/resource/prompt name).
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub server_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mime_type: Option<String>,
    /// Byte length of attached terminal `selectionContent`, when non-empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub selection_bytes: Option<u64>,
}

/// One structured `@` context reference sent on `turn.start`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[ts(tag = "kind", rename_all = "snake_case")]
pub enum ContextMention {
    #[serde(rename_all = "camelCase")]
    Conversation {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        title: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Terminal {
        process_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        last_command: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        selection_content: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Rule {
        rule_path: String,
        rule_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        description: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    McpResource {
        uri: String,
        name: String,
        server_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        mime_type: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    McpPrompt {
        server_name: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        description: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    McpTool {
        server_name: String,
        tool_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        description: Option<String>,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListContextMentionsParams {
    pub session_id: SessionId,
    /// Optional kind filter. Empty returns all supported kinds.
    #[serde(default)]
    pub kinds: Vec<ContextMentionKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListContextMentionsResponse {
    pub candidates: Vec<ContextMentionCandidate>,
    /// Transcript byte size above which a past conversation shows a size warning.
    #[ts(type = "number")]
    pub conversation_warn_bytes: u64,
    /// Hard transcript byte size cap above which attaching a past conversation
    /// is refused with a clear size prompt.
    #[ts(type = "number")]
    pub conversation_max_bytes: u64,
    /// Hard byte cap for attached terminal `selectionContent`.
    #[ts(type = "number")]
    pub terminal_max_bytes: u64,
}
