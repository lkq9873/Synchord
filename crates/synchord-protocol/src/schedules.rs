//! Wall-clock prompts owned by Synchord, independent of vendor schedulers.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{AgentKind, AgentPath, SessionId, SessionTransport, TurnId, UsageCounts, WorktreeId};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[ts(tag = "type", rename_all = "snake_case")]
pub enum ScheduledRecurrence {
    Once {
        #[ts(type = "number")]
        at_unix_ms: u64,
    },
    Interval {
        #[ts(type = "number")]
        anchor_unix_ms: u64,
        every_seconds: u32,
    },
    Daily {
        hour: u8,
        minute: u8,
    },
    /// ISO weekdays: Monday=1 through Sunday=7.
    Weekly {
        weekdays: Vec<u8>,
        hour: u8,
        minute: u8,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduledTiming {
    /// IANA time zone; never inferred from the service machine's locale.
    pub time_zone: String,
    pub recurrence: ScheduledRecurrence,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[ts(tag = "type", rename_all = "snake_case")]
pub enum ScheduledDestination {
    SameSession {
        session_id: SessionId,
    },
    NewSession {
        workspace_path: AgentPath,
        agent: AgentKind,
        transport: SessionTransport,
        /// A fresh managed worktree from HEAD for each run. Results are retained.
        #[serde(default)]
        worktree: bool,
    },
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduledSelection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub permission_mode: Option<String>,
    /// A catalog ID, resolved afresh in the actual run's conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub skill_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduledTaskDefinition {
    pub name: String,
    pub prompt: String,
    pub timing: ScheduledTiming,
    pub destination: ScheduledDestination,
    #[serde(default)]
    pub selection: ScheduledSelection,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTask {
    pub id: String,
    pub revision: u32,
    pub definition: ScheduledTaskDefinition,
    pub paused: bool,
    pub deleted: bool,
    #[ts(type = "number | null")]
    pub next_run_at_unix_ms: Option<u64>,
    #[ts(type = "number")]
    pub created_at_unix_ms: u64,
    #[ts(type = "number")]
    pub updated_at_unix_ms: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ScheduledRunStatus {
    Starting,
    Running,
    Restoring,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
    Missed,
    SkippedBusy,
}
impl ScheduledRunStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Restoring)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledRunUsage {
    #[ts(type = "number | null")]
    pub elapsed_ms: Option<u64>,
    pub observed_tool_calls: u32,
    /// Turn-attributable counts only. Context occupancy is never spend.
    pub tokens: Option<UsageCounts>,
    pub unavailable_reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledRun {
    pub id: String,
    pub task_id: String,
    #[ts(type = "number")]
    pub sequence: u64,
    pub definition_revision: u32,
    #[ts(type = "number")]
    pub scheduled_at_unix_ms: u64,
    #[ts(type = "number")]
    pub created_at_unix_ms: u64,
    #[ts(type = "number | null")]
    pub started_at_unix_ms: Option<u64>,
    #[ts(type = "number | null")]
    pub ended_at_unix_ms: Option<u64>,
    /// One missed record can cover the skipped offline interval, without replay.
    #[ts(type = "number | null")]
    pub missed_through_unix_ms: Option<u64>,
    pub manual: bool,
    pub status: ScheduledRunStatus,
    pub session_id: Option<SessionId>,
    pub turn_id: Option<TurnId>,
    /// The controls the actual run's conversation reported at admission.
    pub effective_selection: Option<ScheduledSelection>,
    pub worktree_id: Option<WorktreeId>,
    pub worktree_path: Option<AgentPath>,
    pub detail: Option<String>,
    pub reply_preview: String,
    pub output_changed: Option<bool>,
    pub usage: ScheduledRunUsage,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateScheduledTaskParams {
    /// UUID for idempotent creation. Keep it across a transport retry.
    pub request_id: String,
    pub definition: ScheduledTaskDefinition,
    #[serde(default)]
    pub paused: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateScheduledTaskParams {
    pub task_id: String,
    pub revision: u32,
    pub definition: ScheduledTaskDefinition,
}

/// Get one task, or edit its future delivery with pause/resume/delete.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduledTaskParams {
    pub task_id: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlScheduledTaskParams {
    pub task_id: String,
    pub revision: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunScheduledTaskParams {
    pub task_id: String,
    pub revision: u32,
    pub request_id: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StopScheduledTaskParams {
    pub task_id: String,
    pub revision: u32,
    pub run_id: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListScheduledTasksParams {
    #[serde(default)]
    pub session_id: Option<SessionId>,
    #[serde(default)]
    pub include_deleted: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListScheduledRunsParams {
    pub task_id: String,
    #[serde(default)]
    #[ts(type = "number | null")]
    pub before_sequence: Option<u64>,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskResponse {
    pub task: ScheduledTask,
    pub run: Option<ScheduledRun>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListScheduledTasksResponse {
    pub tasks: Vec<ScheduledTask>,
    /// Includes active runs older than the recent-history page.
    pub active_runs: Vec<ScheduledRun>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListScheduledRunsResponse {
    pub runs: Vec<ScheduledRun>,
    #[ts(type = "number | null")]
    pub next_before_sequence: Option<u64>,
}

/// `schedule.changed`, a compact invalidation without prompts/transcripts.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskChangedNotification {
    pub task_id: String,
    pub revision: u32,
}

/// `schedule.attention`: omitted for an unchanged successful monitoring reply.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskAttentionNotification {
    pub task_id: String,
    pub run_id: String,
    pub status: ScheduledRunStatus,
    pub session_id: Option<SessionId>,
}

/// `schedule.error`: a storage/recovery failure that could not become a run row.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskErrorNotification {
    pub task_id: Option<String>,
    pub message: String,
}
