//! Neutral sidebar organization: custom sections, manual order inside a
//! section, and bounded batch organization of conversations.
//!
//! A section is Synchord-owned organization metadata. It is not a vendor
//! section: no Agent's native section identity is stored here, and moving a
//! conversation between sections never calls an Agent. A conversation's
//! sidebar project (`DurableSession::project_id`) is likewise separate from
//! where it runs (`workspace_root`/`workspace_path`); organizing a
//! conversation changes neither its execution folder nor its native identity.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{DurableSession, SectionId, SessionId, WorkspaceRootId};

/// One custom sidebar section, in sidebar order.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SidebarSection {
    pub id: SectionId,
    pub name: String,
    /// Place in the sidebar's section order, from 0. Sections are also
    /// returned in this order; the number lets a client sort without relying
    /// on array order alone.
    #[ts(type = "number")]
    pub position: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateSidebarSectionParams {
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CreateSidebarSectionResponse {
    pub section: SidebarSection,
    /// Every section, in sidebar order, after the creation.
    pub sections: Vec<SidebarSection>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RenameSidebarSectionParams {
    pub section_id: SectionId,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteSidebarSectionParams {
    pub section_id: SectionId,
}

/// The whole new section order. It must name every section exactly once:
/// a partial list would leave the unlisted sections' places to guesswork,
/// so the service refuses it and changes nothing.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReorderSidebarSectionsParams {
    pub section_ids: Vec<SectionId>,
}

/// Every section, in sidebar order, after a rename, deletion or reorder.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SidebarSectionsResponse {
    pub sections: Vec<SidebarSection>,
}

/// The whole new order of one section's conversations. It must name every
/// conversation currently in the section exactly once, for the same reason
/// as `ReorderSidebarSectionsParams`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReorderSidebarSectionSessionsParams {
    pub section_id: SectionId,
    pub session_ids: Vec<SessionId>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReorderSidebarSectionSessionsResponse {
    /// The section's conversations in their new order.
    pub sessions: Vec<DurableSession>,
}

/// Apply the same organization to several conversations at once.
///
/// At least one change must be present. `section_id` and `clear_section`
/// are alternatives: give one, not both. The service bounds the batch (50
/// conversations); a larger or empty batch is refused whole, before any
/// item is attempted. Inside a bounded batch each conversation succeeds or
/// fails on its own and is reported on its own: one missing conversation
/// never blocks the rest.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BatchUpdateSessionsParams {
    pub session_ids: Vec<SessionId>,
    /// New sidebar project membership. Execution folders do not move.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<WorkspaceRootId>,
    /// Move into this section, appended after its current members.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub section_id: Option<SectionId>,
    /// Take the conversations out of their section instead.
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear_section: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub archived: Option<bool>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// One conversation's own outcome in a batch.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BatchSessionOutcome {
    pub session_id: SessionId,
    pub succeeded: bool,
    /// Why this conversation did not change. Absent when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
    /// The conversation after the change. Absent when it did not change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub session: Option<DurableSession>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BatchUpdateSessionsResponse {
    /// One outcome per requested conversation, in request order.
    pub results: Vec<BatchSessionOutcome>,
}
