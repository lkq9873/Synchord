//! Claude Code's native setup import, bound to a preview of the write.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{AgentPath, SessionId};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ClaudeImportSource {
    Codex,
    Gemini,
    Cursor,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeImportParams {
    pub session_id: SessionId,
    pub source: ClaudeImportSource,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeImportPreview {
    pub text: String,
    /// Present when the preview includes settings that can be imported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub confirmation: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunClaudeImportParams {
    pub session_id: SessionId,
    pub source: ClaudeImportSource,
    pub confirmation: String,
    pub confirmed: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
pub struct ClaudeImportRun {
    pub text: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudePurgeParams {
    pub workspace_path: AgentPath,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudePurgePreview {
    pub workspace_path: AgentPath,
    pub text: String,
    pub confirmation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub warning: Option<String>,
    /// Synchord's Claude Code conversations whose native record the purge
    /// deletes. Afterwards each stays listed with its saved history,
    /// read-only: Claude Code has nothing left to continue it from. Part of
    /// the confirmation, so one that appears after the preview is shown
    /// before it is purged. An older service omits it.
    #[serde(default)]
    pub conversations: Vec<ClaudePurgeConversation>,
    /// How many Claude Code conversation records the purge deletes: the
    /// transcripts filed under this folder's project directory, each one
    /// conversation with its subagents, whether Synchord ran it or not.
    /// An older service omits it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub session_count: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudePurgeConversation {
    pub session_id: SessionId,
    pub title: String,
    /// The folder Synchord runs it in.
    pub workspace_path: AgentPath,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunClaudePurgeParams {
    pub workspace_path: AgentPath,
    pub confirmation: String,
    pub confirmed: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
pub struct ClaudePurgeRun {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub warning: Option<String>,
}

/// The last native HTML report written by Claude Code's `/insights`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeInsightsReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<AgentPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub modified_at_ms: Option<u64>,
}
