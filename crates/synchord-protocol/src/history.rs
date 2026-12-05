//! Native CLI history is discovered without opening live Synchord sessions.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{AgentKind, AgentPath, DurableSession, SessionEvent, SessionId, SessionTransport};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeSessionIdentity {
    pub agent: AgentKind,
    pub transport: SessionTransport,
    /// The vendor's opaque identity, preserved on import and resume.
    pub native_session_id: String,
}

/// What CLI history offers for one Agent beyond listing its conversations.
/// The desktop shows what this says, so a reader gains preview or continue
/// by saying so here.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NativeHistoryOffer {
    pub agent: AgentKind,
    /// Separate stores with independently measured capabilities. Omitted for
    /// a single source; older clients can still use the Agent-level offer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<NativeHistorySourceOffer>>", optional)]
    pub sources: Vec<NativeHistorySourceOffer>,
    /// The service searches the whole catalog (`query` in
    /// `nativeHistory.list`); otherwise the desktop filters what it loaded.
    pub search: bool,
    /// A conversation's transcript can be read (`nativeHistory.read`).
    pub preview: bool,
    /// A conversation can be continued here (`nativeHistory.import`).
    pub resume: bool,
    /// Continue can register the native identity even when preview is partial
    /// or unavailable. The service still rechecks activity and workspace.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub resume_without_history: bool,
    /// A retired conversation can be saved locally with its original identity
    /// and read-only history (`nativeHistory.import`), without a live runtime.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub import_read_only: bool,
    /// Continue explicitly copies history to a new private conversation
    /// (`nativeHistory.continue`), leaving the original vendor identity intact.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub copy_to_continue: bool,
    /// The measured removal operation for the Agent's own history. Absent
    /// means that `nativeHistory.delete` is unavailable for this Agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub deletion: Option<NativeHistoryDeletionOffer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub deletion_unavailable_reason: Option<String>,
    /// Some conversations are left out of the list until asked for
    /// (`include_hidden` in `nativeHistory.list`), each saying why.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub hidden_rows: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NativeHistorySourceOffer {
    pub id: String,
    pub name: String,
    pub resume: bool,
    pub copy_to_continue: bool,
    pub import_read_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub deletion: Option<NativeHistoryDeletionOffer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub deletion_unavailable_reason: Option<String>,
    /// What deleting a hidden conversation of this store does, where the
    /// store's other conversations cannot be deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub hidden_deletion: Option<NativeHistoryDeletionOffer>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum NativeHistoryRemovalKind {
    Delete,
    Archive,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NativeHistoryDeletionOffer {
    pub operation: NativeHistoryRemovalKind,
    pub reversible: bool,
    /// Claude Code has no deletion owner lock; an open native client can
    /// recreate the transcript. This must be confirmed on an explicit delete.
    pub requires_native_clients_closed: bool,
    /// The Agent deletes only a conversation that no Synchord runtime holds
    /// (Codex, Claude Code): the interface closes one open here first, and
    /// says so. Grok Build deletes through the open conversation itself.
    #[serde(default)]
    pub requires_closed_here: bool,
    pub description: String,
}

/// Why a conversation is left out of its Agent's list until asked for.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum NativeSessionHiddenReason {
    /// Started by a program, and not a conversation saved in Synchord.
    OtherProgram,
    /// Its desktop app no longer lists it: deleted there, its record left behind.
    GoneFromDesktop,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NativeSessionSummary {
    pub identity: NativeSessionIdentity,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_path: Option<AgentPath>,
    /// Native timestamps are display evidence, not a Synchord activity clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub updated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    /// A reported active turn or pending request prevents taking ownership.
    pub busy: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub imported_session_id: Option<SessionId>,
    /// Where a search found it, in the Agent's words (Codex's
    /// `thread/search`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub snippet: Option<String>,
    /// Human-readable surface when an Agent keeps several separate stores.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_id: Option<String>,
    /// Cwd as recorded by a foreign desktop Agent. Display/host mapping only;
    /// never execute it without converting to the running Agent's namespace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_workspace_path: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub archived: bool,
    /// A source may copy only rows that still have native continuation data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub copy_to_continue_unavailable_reason: Option<String>,
    /// Listed only because `include_hidden` asked for it, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub hidden_reason: Option<NativeSessionHiddenReason>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListNativeSessionsParams {
    pub agent: AgentKind,
    /// Reuse the same source and query with a cursor. Omission retains the
    /// Agent's legacy default (Codex CLI only; Antigravity's available stores).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cursor: Option<String>,
    /// Case-insensitive literal search across the catalog, before pagination.
    /// Available on sources advertising search. Codex CLI searches messages
    /// natively. Reuse the same query with its cursor; omit the cursor to refresh.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub query: Option<String>,
    /// Also list the conversations the plain list leaves out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub include_hidden: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListNativeSessionsResponse {
    pub sessions: Vec<NativeSessionSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadNativeSessionParams {
    pub identity: NativeSessionIdentity,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteNativeSessionParams {
    pub identity: NativeSessionIdentity,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub native_clients_closed: bool,
}

pub const MAX_NATIVE_HISTORY_DELETE_MANY: usize = 100;

/// `nativeHistory.deleteMany`: 1..100 identities from one Agent and source.
/// Invalid batch shape is refused before mutation; item refusals do not stop
/// the remaining items. This does not delete Synchord's saved conversations.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteNativeSessionsParams {
    pub identities: Vec<NativeSessionIdentity>,
    /// Claude Code's explicit confirmation applies to this entire batch.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub native_clients_closed: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DeleteNativeSessionsResponse {
    /// Exactly one outcome per input, in input order, including duplicates.
    pub results: Vec<DeleteNativeSessionOutcome>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum DeleteNativeSessionOutcome {
    /// The single-delete response, including its success flag and warnings:
    /// a filesystem cleanup can be partial even when the call returned.
    Response {
        identity: NativeSessionIdentity,
        response: DeleteNativeSessionResponse,
    },
    Refused {
        identity: NativeSessionIdentity,
        /// The same refusal text as `nativeHistory.delete`.
        reason: String,
    },
}

/// Grok's existing `{success:true}` response remains valid. Other adapters
/// include measured scope and irreversible/partial-failure information.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DeleteNativeSessionResponse {
    pub success: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub operation: Option<NativeHistoryRemovalKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reversible: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub removed: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub retained: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadNativeSessionResponse {
    pub session: NativeSessionSummary,
    /// A read-only transcript. These IDs are not live Synchord handles.
    pub events: Vec<SessionEvent>,
    pub history_complete: bool,
    pub notes: Vec<String>,
    /// A verified newest excerpt. Earlier history remains in the native store;
    /// this distinguishes display truncation from unreadable/unknown history.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub truncated: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImportNativeSessionParams {
    pub identity: NativeSessionIdentity,
    /// Host-mapped workspace when saving read-only Antigravity desktop history
    /// from another host. The original cwd remains in sourceWorkspacePath.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_path: Option<AgentPath>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ImportNativeSessionResponse {
    pub session: DurableSession,
    pub already_imported: bool,
    /// A private copy was necessary instead of adopting the original identity.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub copied_to_continue: bool,
    /// The copy returned was made before the original's latest change: the
    /// person opens it as it is, or copies the original again (`copyAgain`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub source_newer: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContinueNativeSessionParams {
    pub identity: NativeSessionIdentity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reasoning_effort: Option<String>,
    /// A copied Antigravity conversation defaults to Ask, independently of
    /// the old CLI/desktop project's permissions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub permission_mode: Option<String>,
    /// Destination in the running Agent's namespace. Required when copying
    /// desktop history from another host; the desktop converts its native cwd.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_path: Option<AgentPath>,
    /// Copy the original again although an earlier copy of it exists: the
    /// person chose its newest state over the copy made before it grew.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub copy_again: bool,
}

/// Host-discovered native stores. agentd never discovers Windows users or
/// translates paths; it reads only the source's allowlisted history files.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeHistoryLocation {
    pub agent: AgentKind,
    pub source_id: String,
    /// Store root in agentd's filesystem namespace (Codex: `.codex`;
    /// Antigravity: `.gemini/antigravity`; Claude Code: `.claude`).
    /// Supplied desktop stores are read-only.
    pub directory: AgentPath,
    /// Native conversation IDs already saved by another Synchord service that
    /// shares this store. Counted as claimed when listing this store so they
    /// are not hidden as another program's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub claimed_native_session_ids: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn existing_grok_delete_contract_remains_valid() {
        let request: DeleteNativeSessionParams = serde_json::from_value(json!({
            "identity":{"agent":"grok","transport":"acp","nativeSessionId":"original"}
        }))
        .unwrap();
        assert!(!request.native_clients_closed);
        let reply: DeleteNativeSessionResponse =
            serde_json::from_value(json!({"success":true})).unwrap();
        assert!(reply.success);
        assert!(reply.operation.is_none());
        assert_eq!(
            serde_json::to_value(reply).unwrap(),
            json!({"success":true})
        );
    }

    #[test]
    fn deletion_does_not_accept_a_client_supplied_history_path() {
        assert!(serde_json::from_value::<DeleteNativeSessionParams>(json!({
            "identity":{"agent":"claude","transport":"native","nativeSessionId":"550e8400-e29b-41d4-a716-446655440000"},
            "nativeClientsClosed":true,"path":"/some/other/history.jsonl"
        })).is_err());
    }
}
