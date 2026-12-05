//! A completed proposed plan waiting for the person's decision, separate from a todo list.
use crate::{SessionId, SessionSnapshot, TurnId};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PendingSessionPlan {
    /// Synchord-owned identity. A stale decision must not act on a newer plan.
    pub plan_id: String,
    pub turn_id: TurnId,
    pub markdown: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SessionPlanDecision {
    Implement,
    ImplementFresh,
    KeepPlanning,
}

/// `session.plan.decide`. ImplementFresh explicitly creates a new conversation;
/// the original identity/history are kept. No arbitrary prompt or path is accepted.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DecideSessionPlanParams {
    pub session_id: SessionId,
    pub plan_id: String,
    pub decision: SessionPlanDecision,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DecideSessionPlanResponse {
    /// The selected conversation; a fresh implementation has a distinct sessionId.
    pub snapshot: SessionSnapshot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub turn_id: Option<TurnId>,
}

/// Optional RPC error data when a fresh conversation must be inspected after
/// an unconfirmed/failed start or an unconfirmed cleanup. Never replay blindly.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionPlanDecisionErrorData {
    pub prepared_session_id: SessionId,
}
