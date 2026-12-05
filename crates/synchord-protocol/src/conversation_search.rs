//! Search the retained conversation rather than the interface's loaded tail.
use crate::{SessionEvent, SessionId, TurnId};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SearchConversationParams {
    pub session_id: SessionId,
    pub query: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub limit: Option<u32>,
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub case_sensitive: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ConversationSpeaker {
    You,
    Agent,
}

/// UTF-16 positions in one persisted text event, not bytes or native ids.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ConversationMatchRange {
    #[ts(type = "number")]
    pub seq: u64,
    pub offset: u32,
    pub length: u32,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ConversationOccurrence {
    /// Pass unchanged to session.readSearchWindow. Bound to session/revision.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub turn_id: Option<TurnId>,
    pub speaker: ConversationSpeaker,
    /// The event completing the match, including a match across chunks.
    #[ts(type = "number")]
    pub seq: u64,
    pub snippet: String,
    /// UTF-16 range inside the unmodified snippet (whitespace retained).
    pub offset: u32,
    pub length: u32,
    pub ranges: Vec<ConversationMatchRange>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SearchConversationResponse {
    pub occurrences: Vec<ConversationOccurrence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_cursor: Option<String>,
    pub revision: String,
    #[ts(type = "number")]
    pub searched_through_seq: u64,
    pub compacted_prefix_omitted: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadSearchWindowParams {
    pub session_id: SessionId,
    pub occurrence_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub before_events: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub after_events: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadSearchWindowResponse {
    pub events: Vec<SessionEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub turn_start: Option<SessionEvent>,
    #[ts(type = "number")]
    pub target_seq: u64,
    #[ts(type = "number")]
    pub window_after_seq: u64,
    #[ts(type = "number")]
    pub next_after_seq: u64,
    pub has_more_before: bool,
    pub has_more_after: bool,
    pub compacted_prefix_omitted: bool,
    pub revision: String,
    #[ts(type = "number")]
    pub searched_through_seq: u64,
}
