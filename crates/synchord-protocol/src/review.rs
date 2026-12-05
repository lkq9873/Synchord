//! Cross-Agent review (stage 5): one conversation's work, at the revision its
//! workspace held, reviewed in a conversation on another Agent. The user asks
//! for each round; Synchord records the relationship, the revision and the
//! evidence it sent, and follows the reviewer's turn.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{AgentKind, ReviewId, SessionId, TurnId};

/// The longest brief a review request takes, in characters.
pub const MAX_REVIEW_BRIEF_CHARS: usize = 16_000;
/// The longest note the user may add to returned findings, in characters.
pub const MAX_REVIEW_NOTE_CHARS: usize = 4_000;

/// Where a round of a review stands.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    /// The request is on its way to the reviewer.
    Requested,
    /// The reviewer is working on it.
    Reviewing,
    /// The reviewer finished; its final reply is the findings.
    FindingsReady,
    /// The user gave the findings back to the implementer's conversation.
    Returned,
    /// The reviewer's turn failed, or the request could not be sent.
    Failed,
    /// Stopped before the reviewer finished.
    Stopped,
    /// The service stopped while the reviewer worked.
    Interrupted,
}

impl ReviewStatus {
    #[must_use]
    pub fn is_active(self) -> bool {
        matches!(self, Self::Requested | Self::Reviewing)
    }
}

/// The implementer's workspace as it was when a round was requested.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReviewRevision {
    /// Whether the workspace is in a Git repository. Without one Synchord
    /// records no revision and cannot tell whether a review went stale.
    pub repository: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub branch: Option<String>,
    /// The commit checked out, in full; absent before the first commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub head: Option<String>,
    /// The repository's working tree as a Git tree, uncommitted and untracked
    /// files included and ignored ones not, written through a copy of its
    /// index: what the diff is taken to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tree: Option<String>,
    /// The workspace's own part of `tree`: the same files, the same id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_tree: Option<String>,
}

/// One file of the diff a round was sent with.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReviewFileStat {
    /// Relative to the repository.
    pub path: String,
    /// Git's letter for the change: `A`, `M`, `D`, `R`, `C`, `T`.
    pub status: String,
    /// Where a renamed or copied file came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub old_path: Option<String>,
    /// Lines added and removed; absent for a binary file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub added: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub removed: Option<u32>,
}

/// How a check ended, as its Agent reported it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ReviewCheckOutcome {
    /// Exit code 0.
    Passed,
    /// A non-zero exit code, or the Agent reported the command failed.
    Failed,
    /// Finished without a reported failure and without an exit code: Claude
    /// Code reports a code only when a command fails.
    Completed,
    /// Stopped before it finished.
    Stopped,
    /// Still running when the conversation's record ends, or never reported.
    Unknown,
}

/// A check the implementer ran, as its conversation recorded it: the latest
/// run of each command that builds, tests, lints or formats.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReviewCheck {
    pub command: String,
    pub outcome: ReviewCheckOutcome,
    /// Absent when the Agent reported none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub exit_code: Option<i32>,
}

/// What a round was sent with, besides the brief: the revision, the diff's
/// files, the checks and how much of the implementer's conversation went.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReviewEvidence {
    pub revision: ReviewRevision,
    /// The commit the diff is taken against: the one checked out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub base: Option<String>,
    pub files: Vec<ReviewFileStat>,
    /// Files of the diff past those listed.
    #[serde(default)]
    pub files_omitted: u32,
    /// The whole diff's size, and what the request left out of it.
    #[serde(default)]
    #[ts(type = "number")]
    pub diff_bytes: u64,
    #[serde(default)]
    #[ts(type = "number")]
    pub diff_omitted_bytes: u64,
    pub checks: Vec<ReviewCheck>,
    /// Turns of the implementer's conversation the request summarized.
    #[serde(default)]
    pub turns: u32,
    /// A later round: its files, diff, checks and turns run from the
    /// revision this earlier round reviewed. Absent for a first round, and
    /// when Git no longer had that revision: then they run from the commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub since_round: Option<u32>,
    /// Why part of the evidence could not be taken, such as Git failing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub problem: Option<String>,
}

/// One request to the reviewer and its outcome.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReviewRound {
    /// From 1.
    pub round: u32,
    pub status: ReviewStatus,
    /// The user's brief, as sent.
    pub brief: String,
    pub evidence: ReviewEvidence,
    #[ts(type = "number")]
    pub requested_at_unix_ms: u64,
    /// The reviewer's turn that carried the request, once it started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub request_turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub finished_at_unix_ms: Option<u64>,
    /// Why it failed or stopped, when Synchord knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<String>,
    /// The implementer's turn that received the findings, once returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub returned_turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub returned_at_unix_ms: Option<u64>,
    /// The work had changed since the round's revision when its findings
    /// were returned, and the user returned them anyway, marked so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub returned_stale: bool,
}

/// A review: the implementer's conversation, the reviewer's, and each round,
/// newest last.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    pub review_id: ReviewId,
    pub implementer_session_id: SessionId,
    pub implementer_agent: AgentKind,
    pub reviewer_session_id: SessionId,
    pub reviewer_agent: AgentKind,
    /// The implementer's workspace, where the reviewer works too unless the
    /// user chose a conversation elsewhere.
    pub workspace_path: String,
    #[ts(type = "number")]
    pub created_at_unix_ms: u64,
    pub rounds: Vec<ReviewRound>,
}

/// Who reviews: a new conversation on an Agent, in the implementer's
/// workspace, or a conversation that exists.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(tag = "type", rename_all = "snake_case")]
pub enum ReviewerChoice {
    New {
        agent: AgentKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        model: Option<String>,
        #[serde(
            default,
            rename = "reasoningEffort",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional, rename = "reasoningEffort")]
        reasoning_effort: Option<String>,
    },
    Existing {
        #[serde(rename = "sessionId")]
        #[ts(rename = "sessionId")]
        session_id: SessionId,
    },
}

/// `review.list`: every review, or those a conversation takes part in.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListReviewsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub session_id: Option<SessionId>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListReviewsResponse {
    pub reviews: Vec<Review>,
}

/// `review.prepare`: the evidence a request from this conversation would be
/// sent with now, taken without sending anything: a new review's, or with
/// `review_id` that review's next round's.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PrepareReviewParams {
    /// The implementer.
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub review_id: Option<ReviewId>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PrepareReviewResponse {
    pub evidence: ReviewEvidence,
    /// The text Synchord would add after the brief.
    pub evidence_text: String,
}

/// `review.request`: ask for a review of this conversation's work.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RequestReviewParams {
    /// The implementer.
    pub session_id: SessionId,
    pub reviewer: ReviewerChoice,
    pub brief: String,
    /// The workspace tree the user saw prepared: a workspace that changed
    /// since is refused, so what is sent is what was shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub expected_workspace_tree: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReviewResponse {
    pub review: Review,
}

/// `review.next`: ask the same reviewer for another round, once the
/// implementer revised: the evidence runs from the revision the last round
/// reviewed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NextReviewRoundParams {
    pub review_id: ReviewId,
    pub brief: String,
    /// As for a first request: the workspace tree the user saw prepared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub expected_workspace_tree: Option<String>,
}

/// Whether the implementer's work is still the revision a round reviewed.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ReviewFreshness {
    /// The workspace holds the same files.
    Current,
    /// The workspace changed since: the findings may not apply.
    Stale,
    /// Synchord cannot tell: no Git revision was or could be taken.
    Unknown,
}

/// `review.freshness`: the latest round's revision against the workspace now.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadReviewFreshnessParams {
    pub review_id: ReviewId,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReviewStaleness {
    pub round: u32,
    pub freshness: ReviewFreshness,
    /// The workspace's revision now.
    pub current: ReviewRevision,
    /// Files that differ from the round's revision, when Git still has it.
    pub changed: Vec<ReviewFileStat>,
    #[serde(default)]
    pub changed_omitted: u32,
    /// Why freshness is unknown, or why the files cannot be listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub note: Option<String>,
}

/// `review.stop`: stop the reviewer's round while it works.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StopReviewParams {
    pub review_id: ReviewId,
}

/// `review.return`: give a round's findings back to the implementer's
/// conversation, as a turn Synchord begins there.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReturnReviewParams {
    pub review_id: ReviewId,
    /// The latest round when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub round: Option<u32>,
    /// What the user adds for the implementer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub note: Option<String>,
    /// Return findings whose revision the work has left, marked so. Without
    /// it, a stale round is refused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub acknowledge_stale: bool,
}

/// `review.findings`: a round's brief and the reviewer's final reply, read
/// when the user looks at them rather than kept with every listing.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadReviewFindingsParams {
    pub review_id: ReviewId,
    /// The latest round when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub round: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReviewFindings {
    pub round: u32,
    /// The reviewer's final reply to the round, once it finished; head and
    /// tail of a long one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub findings: Option<String>,
}

/// A review changed: requested, a round's status, or a round added.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReviewChangedNotification {
    pub review: Review,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reviewer_is_a_new_conversation_or_an_existing_one() {
        let new: ReviewerChoice = serde_json::from_value(serde_json::json!({
            "type": "new", "agent": "claude", "model": "sonnet", "reasoningEffort": "low"
        }))
        .unwrap();
        assert_eq!(
            new,
            ReviewerChoice::New {
                agent: AgentKind::Claude,
                model: Some("sonnet".into()),
                reasoning_effort: Some("low".into()),
            }
        );
        let existing: ReviewerChoice = serde_json::from_value(serde_json::json!({
            "type": "existing", "sessionId": "abc"
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(&existing).unwrap(),
            serde_json::json!({"type": "existing", "sessionId": "abc"})
        );
    }

    #[test]
    fn only_requested_and_reviewing_rounds_are_active() {
        assert!(ReviewStatus::Requested.is_active());
        assert!(ReviewStatus::Reviewing.is_active());
        for finished in [
            ReviewStatus::FindingsReady,
            ReviewStatus::Returned,
            ReviewStatus::Failed,
            ReviewStatus::Stopped,
            ReviewStatus::Interrupted,
        ] {
            assert!(!finished.is_active());
        }
    }
}
