//! Service-owned collaboration runs. Creation supplies every product choice;
//! these types do not choose models, permissions or interface defaults.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{AgentKind, AgentPath, ReviewFileStat, RunId, SessionId, TeamHeadMerge, TurnId};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunAgent {
    pub agent: AgentKind,
    pub model: String,
    pub reasoning_effort: Option<String>,
    pub permission_mode: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunCheckCommand {
    pub command: String,
    /// Explicit deadline, 1..=1800 seconds. Output is capped by the service.
    pub timeout_seconds: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Preparing,
    Running,
    Judging,
    Completed,
    Stopped,
    Interrupted,
    Failed,
    Discarded,
}

impl RunStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Preparing | Self::Running | Self::Judging)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum RunMemberStatus {
    Preparing,
    Ready,
    Running,
    Checking,
    Completed,
    Failed,
    Stopped,
    Interrupted,
}

impl RunMemberStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Preparing | Self::Running | Self::Checking)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum RunCheckStatus {
    Passed,
    Failed,
    TimedOut,
    Stopped,
    Interrupted,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunCheckResult {
    pub status: RunCheckStatus,
    pub exit_code: Option<i32>,
    pub stdout_tail: String,
    pub stderr_tail: String,
    #[ts(type = "number")]
    pub output_bytes: u64,
    pub output_truncated: bool,
    #[ts(type = "number")]
    pub elapsed_ms: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunChanges {
    pub files: Vec<ReviewFileStat>,
    pub files_omitted: u32,
    pub diff: String,
    #[ts(type = "number")]
    pub diff_bytes: u64,
    pub diff_truncated: bool,
    pub tree: Option<String>,
    pub problem: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunMember {
    pub member_id: String,
    pub selection: RunAgent,
    pub status: RunMemberStatus,
    pub session_id: Option<SessionId>,
    pub turn_id: Option<TurnId>,
    pub worktree_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub setup: Option<crate::WorktreeSetupResult>,
    pub check: Option<RunCheckResult>,
    pub changes: RunChanges,
    pub last_message: Option<String>,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunRanking {
    pub member_id: String,
    pub rank: u32,
    /// The judge's words, unchanged; empty for the check-only fallback.
    pub reason: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum RunRankingSource {
    Checks,
    Judge,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunVerdict {
    pub source: RunRankingSource,
    pub ranking: Vec<RunRanking>,
    pub raw_text: Option<String>,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunAdoption {
    pub member_id: String,
    pub merge: TeamHeadMerge,
    #[ts(type = "number")]
    pub adopted_at_unix_ms: u64,
}

/// One gatherer's proposed merge: which members it would bring together, in
/// its order, and its words for how. A proposal only; taking it up stays a
/// person's adoption of one member at a time.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunProposedMerge {
    pub member_ids: Vec<String>,
    /// The gatherer's words, unchanged.
    pub notes: String,
}

/// A gathering of a finished run's members by one chosen read-only Agent:
/// their reports and changes brought into one summary and one proposed
/// merge, kept with the gatherer's words as given.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunGathering {
    pub gatherer: RunAgent,
    pub gatherer_session_id: Option<SessionId>,
    pub gatherer_turn_id: Option<TurnId>,
    /// The gatherer's summary, unchanged; absent until one is kept.
    pub summary: Option<String>,
    pub proposed_merge: Option<RunProposedMerge>,
    pub raw_text: Option<String>,
    pub detail: Option<String>,
    pub gathered_at_unix_ms: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CollaborationRun {
    pub run_id: RunId,
    /// Conversation that started this run; absent on records written before this field existed.
    #[serde(default)]
    pub origin_session_id: Option<SessionId>,
    pub workspace_path: AgentPath,
    pub task: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub review_loop: Option<RunReviewLoop>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub discussion: Option<RunDiscussion>,
    pub status: RunStatus,
    pub members: Vec<RunMember>,
    pub check_command: Option<RunCheckCommand>,
    pub judge: Option<RunAgent>,
    pub judge_session_id: Option<SessionId>,
    pub judge_turn_id: Option<TurnId>,
    pub verdict: Option<RunVerdict>,
    pub adoption: Option<RunAdoption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub gathering: Option<RunGathering>,
    pub detail: Option<String>,
    /// Monotonic per-run version; consumers can ignore stale notifications.
    #[ts(type = "number")]
    pub version: u64,
    #[ts(type = "number")]
    pub created_at_unix_ms: u64,
    #[ts(type = "number")]
    pub updated_at_unix_ms: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateCompetitionParams {
    pub workspace_path: AgentPath,
    #[serde(default)]
    pub origin_session_id: Option<SessionId>,
    pub task: String,
    pub members: Vec<RunAgent>,
    pub check_command: Option<RunCheckCommand>,
    pub judge: Option<RunAgent>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunParams {
    pub run_id: RunId,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListRunsParams {
    pub workspace_path: Option<AgentPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub after_run_id: Option<RunId>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StopRunParams {
    pub run_id: RunId,
    pub member_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdoptRunParams {
    pub run_id: RunId,
    pub member_id: String,
}

/// `run.gather`: bring a finished competition's members together through one
/// chosen read-only Agent. The gatherer is a judge-grade evaluator; no model
/// or interface default is selected by this API.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GatherRunParams {
    pub run_id: RunId,
    pub gatherer: RunAgent,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunResponse {
    pub run: CollaborationRun,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListRunsResponse {
    pub runs: Vec<CollaborationRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_after_run_id: Option<RunId>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunChangedNotification {
    pub run: CollaborationRun,
}

/// `run.invalidated`: metadata only, emitted alongside the legacy full record.
/// Coalesce by run/version and reload through run.get or paged run.list;
/// reconnects must reload because notifications are not a durable event log.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunInvalidatedNotification {
    pub run_id: RunId,
    #[ts(type = "number")]
    pub version: u64,
}

/// `run.deleted`: emitted once `run.delete` has completely removed a
/// collaboration run and its owned resources. Compact enough for both desktop
/// and bounded phone transports.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunDeletedNotification {
    pub run_id: RunId,
    /// Monotonic version past the run's last known version, so consumers
    /// tracking per-run versions can ignore out-of-order `run.changed` events.
    #[ts(type = "number")]
    pub version: u64,
}

/// Kind of run-owned item that remained after an incomplete `run.delete`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum DeleteRunRemainingKind {
    Worktree,
    RunBase,
    Session,
    ReadOnlyMarker,
    EvaluatorDirectory,
    RunRecord,
}

/// One run-owned item that `run.delete` did not remove.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DeleteRunRemaining {
    pub kind: DeleteRunRemainingKind,
    /// Member id, Git ref name, session id, or run id.
    pub id: String,
    /// Filesystem path when applicable (for example a worktree, repository,
    /// marker, evaluator directory, or record file).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
    /// Failure message if removing this item failed, or why it was retained.
    pub reason: String,
}

/// Result of `run.delete`.
///
/// `deleted` is `true` only when every owned worktree, base ref, collaboration
/// conversation, read-only registration, evaluator directory and the run record
/// itself have been removed. On any failure, `deleted` is `false`, the run
/// record stays intact so deletion can be retried, and `remaining` lists every
/// run-owned item still present.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DeleteRunResponse {
    pub run_id: RunId,
    pub deleted: bool,
    /// Collaboration-owned Synchord conversations deleted during this call.
    pub deleted_session_ids: Vec<SessionId>,
    /// Run-owned items that were not removed. Empty iff `deleted` is `true`.
    pub remaining: Vec<DeleteRunRemaining>,
    /// Native history outside Synchord's saved records that was not removed.
    pub retained: Vec<String>,
    /// Best-effort native cleanup warnings for deleted Synchord conversations.
    pub warnings: Vec<String>,
    /// Current persisted run when `deleted` is `false`; omitted once deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run: Option<CollaborationRun>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunCapabilities {
    pub read_only_agents: Vec<AgentKind>,
    pub min_competition_members: u32,
    pub max_competition_members: u32,
    pub max_check_timeout_seconds: u32,
    #[serde(default)]
    pub max_review_rounds: u32,
    #[serde(default)]
    pub min_discussion_members: u32,
    #[serde(default)]
    pub max_discussion_members: u32,
    #[serde(default)]
    pub max_list_limit: u32,
    #[serde(default)]
    pub max_list_page_bytes: u32,
    /// The service also emits the compact `run.invalidated` notification.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub run_invalidation_events: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateDiscussionParams {
    pub workspace_path: AgentPath,
    #[serde(default)]
    pub origin_session_id: Option<SessionId>,
    pub task: String,
    pub members: Vec<RunAgent>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpeakDiscussionParams {
    pub run_id: RunId,
    pub member_id: String,
    /// Caller-generated identity for this press; retrying the same payload is idempotent.
    pub request_id: String,
    /// Optional new words from the person, retained with this contribution.
    pub message: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunDiscussion {
    pub active_request_id: Option<String>,
    pub turns: Vec<RunDiscussionTurn>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunDiscussionTurn {
    pub number: u32,
    pub request_id: String,
    pub member_id: String,
    pub session_id: Option<SessionId>,
    pub turn_id: Option<TurnId>,
    pub status: RunMemberStatus,
    /// The last contribution this member already knew, including its own reply.
    pub sent_after_turn: u32,
    /// The last earlier contribution included in this input (inclusive).
    pub sent_through_turn: u32,
    pub task_included: bool,
    /// True once the journal records this input; never implies turn completion.
    pub delivered: bool,
    pub message: Option<String>,
    pub reply: Option<String>,
    pub reply_truncated: bool,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunReviewFinding {
    pub file: String,
    pub line: Option<u32>,
    pub reason: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunReviewDecision {
    pub blocking_findings: Vec<RunReviewFinding>,
    pub summary: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum RunReviewRoundStatus {
    Implementing,
    Reviewing,
    Reviewed,
    Failed,
    Stopped,
    Interrupted,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum RunReviewLoopOutcome {
    NoBlockingFindings,
    RoundLimit,
    Failed,
    Unparsed,
    Stopped,
    Interrupted,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunReviewRound {
    pub round: u32,
    pub status: RunReviewRoundStatus,
    pub implementation_turn_id: Option<TurnId>,
    pub reviewer_session_id: Option<SessionId>,
    pub review_turn_id: Option<TurnId>,
    pub check: Option<RunCheckResult>,
    pub changes: RunChanges,
    pub decision: Option<RunReviewDecision>,
    pub raw_text: Option<String>,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunReviewLoop {
    pub reviewer: RunAgent,
    pub max_rounds: u32,
    pub rounds: Vec<RunReviewRound>,
    pub outcome: Option<RunReviewLoopOutcome>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateReviewLoopParams {
    pub workspace_path: AgentPath,
    #[serde(default)]
    pub origin_session_id: Option<SessionId>,
    pub task: String,
    pub implementer: RunAgent,
    pub reviewer: RunAgent,
    /// Explicit 1..=10; the interface supplies the proposed default of two.
    pub max_rounds: u32,
    pub check_command: Option<RunCheckCommand>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn old_capability_replies_do_not_claim_invalidation_events() {
        let caps: RunCapabilities = serde_json::from_value(json!({
            "readOnlyAgents":["codex"], "minCompetitionMembers":2,
            "maxCompetitionMembers":4, "maxCheckTimeoutSeconds":1800
        }))
        .unwrap();
        assert!(!caps.run_invalidation_events);
    }

    #[test]
    fn invalidation_envelope_stays_small_at_the_largest_version() {
        let notice = RunInvalidatedNotification {
            run_id: RunId::new(),
            version: u64::MAX,
        };
        let envelope = json!({"jsonrpc":"2.0", "method":"run.invalidated", "params":notice});
        assert!(serde_json::to_vec(&envelope).unwrap().len() < 256);
        let decoded: RunInvalidatedNotification =
            serde_json::from_value(envelope["params"].clone()).unwrap();
        assert_eq!(decoded, notice);
    }

    #[test]
    fn deleted_envelope_stays_small_at_the_largest_version() {
        let notice = RunDeletedNotification {
            run_id: RunId::new(),
            version: u64::MAX,
        };
        let envelope = json!({"jsonrpc":"2.0", "method":"run.deleted", "params":notice});
        assert!(serde_json::to_vec(&envelope).unwrap().len() < 256);
        let decoded: RunDeletedNotification =
            serde_json::from_value(envelope["params"].clone()).unwrap();
        assert_eq!(decoded, notice);
    }

    #[test]
    fn delete_run_response_round_trips_complete_and_partial_shapes() {
        let run_id = RunId::new();
        let complete = DeleteRunResponse {
            run_id: run_id.clone(),
            deleted: true,
            deleted_session_ids: vec![SessionId::new()],
            remaining: Vec::new(),
            retained: vec!["native".into()],
            warnings: Vec::new(),
            run: None,
        };
        let encoded = serde_json::to_value(&complete).unwrap();
        assert!(encoded.get("run").is_none());
        let decoded: DeleteRunResponse = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, complete);

        let partial = DeleteRunResponse {
            run_id,
            deleted: false,
            deleted_session_ids: Vec::new(),
            remaining: vec![DeleteRunRemaining {
                kind: DeleteRunRemainingKind::Worktree,
                id: "m1".into(),
                path: Some("/tmp/wt".into()),
                reason: "permission denied".into(),
            }],
            retained: Vec::new(),
            warnings: Vec::new(),
            run: None,
        };
        let encoded = serde_json::to_value(&partial).unwrap();
        assert_eq!(encoded["remaining"][0]["kind"], "worktree");
        let decoded: DeleteRunResponse = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, partial);
    }
}
