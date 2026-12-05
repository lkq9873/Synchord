//! Passive session views. Reading these never acquires a conversation runtime.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{
    AgentKind, AgentPath, DurableProject, SectionId, SessionId, SessionRuntimeState,
    SessionSnapshot, SessionTasks, SessionTransport, SidebarSection, TurnId, WorkspaceRootId,
};

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, TS)]
#[serde(deny_unknown_fields)]
pub struct ListSessionsParams {}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InspectSessionParams {
    pub session_id: SessionId,
}

/// Explicit metadata projection: no settings, queued prompts or native identity.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionOverview {
    pub session_id: SessionId,
    pub workspace_root: WorkspaceRootId,
    pub workspace_path: AgentPath,
    pub agent: AgentKind,
    pub agent_version: String,
    pub transport: SessionTransport,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title_source: Option<crate::SessionTitleSource>,
    pub favorite: bool,
    pub archived: bool,
    /// Sidebar project membership, apart from `workspace_path`; see
    /// `DurableSession::project_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<WorkspaceRootId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub section_id: Option<SectionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub section_position: Option<u64>,
    /// Runs in a Synchord-owned folder and lists under no project; see
    /// `DurableSession::projectless`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub projectless: bool,
    #[ts(type = "number")]
    pub created_at_unix_ms: u64,
    #[ts(type = "number")]
    pub updated_at_unix_ms: u64,
    pub runtime: SessionRuntimeState,
    pub live: bool,
    #[ts(type = "number")]
    pub seq: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub active_turn_id: Option<TurnId>,
    pub accepts_turn_steering: bool,
    pub tasks: Option<SessionTasks>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unavailable_reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListSessionsResponse {
    pub projects: Vec<DurableProject>,
    pub sessions: Vec<SessionOverview>,
    /// Custom sidebar sections in sidebar order; omitted when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<SidebarSection>>", optional)]
    pub sections: Vec<SidebarSection>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct InspectSessionResponse {
    pub session: SessionOverview,
    pub snapshot: SessionSnapshot,
}
