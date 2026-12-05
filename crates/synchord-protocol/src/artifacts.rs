//! Conversation artifact review (`session.artifacts.*`): list user-facing
//! plans, walkthroughs, diffs and other artifacts produced in a conversation,
//! read one artifact with line count for line-by-line annotation, and submit
//! structured line comments together with an approve / request-changes decision.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{SessionId, TurnId};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum SessionArtifactKind {
    ImplementationPlan,
    Walkthrough,
    Task,
    Diff,
    Other,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum ArtifactReviewDecision {
    Approve,
    RequestChanges,
    CommentOnly,
}

/// One user-facing artifact produced inside a conversation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionArtifact {
    /// Canonical `file://` URI owned by this conversation's artifact folder.
    pub uri: String,
    pub name: String,
    pub kind: SessionArtifactKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub summary: Option<String>,
    #[serde(default)]
    pub request_feedback: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub updated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub step_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub line_count: Option<u32>,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListSessionArtifactsParams {
    pub session_id: SessionId,
    #[serde(default)]
    pub include_content: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListSessionArtifactsResponse {
    pub artifacts: Vec<SessionArtifact>,
    /// Effective artifact review policy (`asks-for-review`, `agent-decides`,
    /// or `always-proceed`) when the Agent exposes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub review_policy: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadSessionArtifactParams {
    pub session_id: SessionId,
    pub uri: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadSessionArtifactResponse {
    pub artifact: SessionArtifact,
}

/// One line-range or whole-artifact comment sent back to the Agent.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactLineComment {
    pub artifact_uri: String,
    /// 1-based inclusive start line. Omit for a document-level comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub start_line: Option<u32>,
    /// 1-based inclusive end line. Defaults to `start_line` when `start_line` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub end_line: Option<u32>,
    /// Optional quoted text; when omitted with `start_line`, `agentd` extracts
    /// the exact lines from the artifact file along with surrounding context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub selected_text: Option<String>,
    #[serde(default)]
    pub comment: String,
    /// Optional per-comment decision overriding the batch `decision`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub decision: Option<ArtifactReviewDecision>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubmitArtifactReviewParams {
    pub session_id: SessionId,
    pub decision: ArtifactReviewDecision,
    /// Artifacts being approved or rejected at the document level even when no
    /// line comment references them.
    #[serde(default)]
    pub artifact_uris: Vec<String>,
    #[serde(default)]
    pub comments: Vec<ArtifactLineComment>,
    /// Optional accompanying note sent alongside the structured artifact comments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub prompt: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SubmitArtifactReviewResponse {
    pub turn_id: TurnId,
    pub comment_count: u32,
}
