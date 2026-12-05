//! Same-conversation relocation and recoverable worktree archives.
use crate::{AgentPath, RelPath, SessionId, WorkspaceRootId, WorktreeId};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChangeConversationDirectoryParams {
    pub session_id: SessionId,
    /// An existing directory in the Agent's namespace. Relative paths start
    /// in the conversation's current workspace.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub add_project: Option<bool>,
}

/// Also sent in the `state.changed` notification after the new binding is ready.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChangeConversationDirectoryResponse {
    pub session_id: SessionId,
    pub workspace_path: AgentPath,
    pub workspace_root: WorkspaceRootId,
    pub project_id: WorkspaceRootId,
    pub project_added: bool,
    /// The conversation runs in a service-owned projectless folder.
    /// If it has no listing project, `projectId` carries `workspaceRoot` for
    /// compatibility. Otherwise it names the actual listing project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub projectless: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PreviewSessionMoveParams {
    pub session_id: SessionId,
    pub target_path: AgentPath,
    /// Deliberate subset of the source's .worktreeinclude matches.
    #[serde(default)]
    pub include_ignored_paths: Vec<RelPath>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionMovePreview {
    pub session_id: SessionId,
    pub source_path: AgentPath,
    pub target_path: AgentPath,
    pub revision: String,
    pub source_head: String,
    pub target_head: String,
    pub target_branch: Option<String>,
    pub detaches_target: bool,
    pub changed_paths: Vec<RelPath>,
    pub included_ignored_paths: Vec<RelPath>,
    pub requires_interrupt: bool,
    pub blocked_reasons: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MoveSessionParams {
    #[serde(flatten)]
    pub preview: PreviewSessionMoveParams,
    pub expected_revision: String,
    #[serde(default)]
    pub interrupt: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionMoveOperation {
    pub operation_id: String,
    pub session_id: SessionId,
    pub source_path: AgentPath,
    pub target_path: AgentPath,
    /// prepared, applying, binding, committed, completed; errors retain this phase.
    pub phase: String,
    pub source_snapshot_id: String,
    pub target_snapshot_id: String,
    pub interrupted: bool,
    pub approvals_invalidated: bool,
    pub terminals_closed: bool,
    pub requires_recovery: bool,
    pub error: Option<String>,
    /// The person ended the move where it stood (`session.move.release`): no
    /// file was changed by the release and the conversation was not reopened;
    /// `phase` says how far the move had come.
    #[serde(default)]
    pub released: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RecoverSessionMoveParams {
    pub operation_id: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseSessionMoveParams {
    pub operation_id: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PreviewWorktreeArchiveParams {
    pub id: WorktreeId,
    #[serde(default)]
    pub include_ignored_paths: Vec<RelPath>,
    /// Ignored files or folders the preview listed that go with the folder:
    /// not saved in the snapshot, so a restore does not bring them back.
    #[serde(default)]
    pub discard_ignored_paths: Vec<RelPath>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeArchivePreview {
    pub id: WorktreeId,
    pub workspace_path: AgentPath,
    pub revision: String,
    pub head: String,
    pub paths: Vec<RelPath>,
    pub included_ignored_paths: Vec<RelPath>,
    pub blocked_reasons: Vec<String>,
    /// Ignored files and folders in the worktree that the snapshot does not
    /// hold (a folder ignored whole is one entry), each to be discarded before
    /// the folder can go.
    #[serde(default)]
    pub ignored_paths: Vec<RelPath>,
    #[serde(default)]
    pub ignored_paths_truncated: bool,
    #[serde(default)]
    pub discarded_ignored_paths: Vec<RelPath>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveWorktreeParams {
    #[serde(flatten)]
    pub preview: PreviewWorktreeArchiveParams,
    pub expected_revision: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeArchiveInfo {
    pub snapshot_id: String,
    /// saved (removal pending), archived, restoring.
    pub phase: String,
    pub revision: String,
    /// Ignored files the person chose to lose with the folder.
    #[serde(default)]
    pub discarded_ignored_paths: Vec<RelPath>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RestoreWorktreeParams {
    pub id: WorktreeId,
    pub expected_revision: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeArchiveResult {
    pub id: WorktreeId,
    pub snapshot_id: String,
    pub workspace_path: AgentPath,
    pub archived: bool,
    /// Restore keeps the registry ID and checks out the saved commit detached.
    pub detached: bool,
}
