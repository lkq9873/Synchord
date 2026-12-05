//! Session-owned follow-up attachments and mentions. Payloads never enter the durable queue.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{AttachmentSummary, ContextMentionSummary, QueuedPromptId, SessionId, TurnAttachment};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QueuedAttachment {
    /// Opaque, owned by this conversation. Never a filesystem path.
    pub id: String,
    pub summary: AttachmentSummary,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QueuedMention {
    /// Opaque, owned by this conversation. Never a filesystem path.
    pub id: String,
    pub summary: ContextMentionSummary,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadQueuedAttachmentsParams {
    pub session_id: SessionId,
    pub queued_id: QueuedPromptId,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadQueuedAttachmentsResponse {
    pub attachments: Vec<TurnAttachment>,
}
