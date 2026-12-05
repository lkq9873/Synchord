//! Person-authored annotations, owned by a conversation and sent explicitly.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{AgentPath, ConversationMatchRange, GitDiffLayer, RelPath, SessionId, TurnId};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackDiffSide {
    Old,
    New,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[ts(tag = "type", rename_all = "snake_case")]
pub enum FeedbackTarget {
    /// UTF-16 offsets into retained authoritative answer events, in order.
    Answer {
        turn_id: TurnId,
        ranges: Vec<ConversationMatchRange>,
    },
    /// The workspace used by git.readDiff, including a linked worktree's identity.
    Diff {
        repository: AgentPath,
        path: RelPath,
        revision: String,
        layer: GitDiffLayer,
        side: FeedbackDiffSide,
        start_line: u32,
        end_line: u32,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackDraft {
    pub id: String,
    pub target: FeedbackTarget,
    pub selected_text: String,
    pub comment: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackSendStatus {
    Sending,
    Sent,
    /// A crash left no retained turn proving acceptance. Never automatically retry.
    Uncertain,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackSend {
    pub id: String,
    pub draft_revision: u32,
    pub status: FeedbackSendStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub turn_id: Option<TurnId>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackResponse {
    pub revision: u32,
    pub drafts: Vec<FeedbackDraft>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_send: Option<FeedbackSend>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListFeedbackParams {
    pub session_id: SessionId,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AddFeedbackParams {
    pub session_id: SessionId,
    pub revision: u32,
    pub target: FeedbackTarget,
    pub selected_text: String,
    pub comment: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EditFeedbackParams {
    pub session_id: SessionId,
    pub revision: u32,
    pub id: String,
    /// Only the comment is editable. Replace a draft to change its target.
    pub comment: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoveFeedbackParams {
    pub session_id: SessionId,
    pub revision: u32,
    pub id: String,
}

/// `session.feedback.preview` and `session.feedback.send`; all current drafts.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SendFeedbackParams {
    pub session_id: SessionId,
    pub revision: u32,
    #[serde(default)]
    pub prompt: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PreviewFeedbackResponse {
    pub revision: u32,
    pub prompt: String,
}
