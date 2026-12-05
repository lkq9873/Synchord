//! Side conversations: saved records and explicit temporary fallbacks.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{SessionEvent, SessionId, SessionSnapshot, TurnId};

/// `session.side.open`: `/side` and `/btw` are aliases. The parent may be running.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpenSideConversationParams {
    pub session_id: SessionId,
    /// Omit to open without making a model call. Text excludes the slash command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub prompt: Option<String>,
    /// False explicitly requests a temporary side. Omitted prefers saving when
    /// the Agent and this source support it; retention reports the actual result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub save: Option<bool>,
}

/// `session.side.current`: look up an already open side without waking the parent.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CurrentSideConversationParams {
    pub session_id: SessionId,
}

/// No side is returned for a known parent that has no eligible live side.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CurrentSideConversationResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub side: Option<SideConversation>,
}

/// Mutations name both identities, so a stale panel cannot act on a new side.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloseSideConversationParams {
    pub session_id: SessionId,
    pub side_session_id: SessionId,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadSideConversationParams {
    pub session_id: SessionId,
    pub side_session_id: SessionId,
    #[serde(default)]
    #[ts(type = "number")]
    pub after_seq: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartSideTurnParams {
    pub session_id: SessionId,
    pub side_session_id: SessionId,
    pub prompt: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelSideTurnParams {
    pub session_id: SessionId,
    pub side_session_id: SessionId,
    pub turn_id: TurnId,
}

/// A bounded replay page, containing only turns submitted on the side.
/// The fork's inherited context is never presented as new side messages.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SideConversation {
    pub parent_session_id: SessionId,
    pub snapshot: SessionSnapshot,
    pub events: Vec<SessionEvent>,
    /// Events after the requested sequence were omitted by replay or memory limits.
    /// Journal-backed sides additionally support `session.events` paging.
    /// Transcript-backed Agents provide only their retained bounded replay.
    pub events_omitted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub retention: Option<SideConversationRetention>,
}

/// `session.side.open` and `session.side.read`. Events can arrive before this reply.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SideConversationResponse {
    pub side: SideConversation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub turn_id: Option<TurnId>,
}

/// `session.sideEvent`, separate from durable `session.event` delivery.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SideConversationEventNotification {
    pub parent_session_id: SessionId,
    pub event: SessionEvent,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_without_a_side_omits_the_field() {
        let response = CurrentSideConversationResponse { side: None };
        assert_eq!(
            serde_json::to_value(response).unwrap(),
            serde_json::json!({})
        );
        let response: CurrentSideConversationResponse =
            serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(response.side.is_none());
    }
}

/// Saved means the transcript/identity is kept; it does not claim every Agent
/// captures the same parent context or supports the same native controls.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SideConversationRetention {
    Saved,
    Temporary { reason: String },
}

/// `session.side.list`: stored children only, including after close/restart.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListSavedSideConversationsParams {
    pub session_id: SessionId,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListSavedSideConversationsResponse {
    pub sides: Vec<crate::DurableSession>,
    pub warnings: Vec<String>,
}
