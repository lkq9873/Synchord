//! Agent-led delegation: one conversation leads, heads on other Agents
//! work. Heads are ordinary conversations; these types carry the lead's
//! settings and its record of the heads it started.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{AgentKind, SessionId, TurnId};

/// Members one lead may have; all of them may work at once.
pub const MAX_MEMBERS: u8 = 4;
/// How long a head's brief may run when the user does not choose: near the
/// end it is told to wrap up, at the end it is stopped.
pub const DEFAULT_MINUTES_PER_HEAD: u16 = 30;
pub const MAX_MINUTES_PER_HEAD: u16 = 240;
/// Heads at once in older settings, when a team did not say.
const LEGACY_ACTIVE_HEADS: u8 = 2;

const fn default_minutes_per_head() -> u16 {
    DEFAULT_MINUTES_PER_HEAD
}

/// Whether a conversation leads a team, and with whom. Off by default.
/// The lead gives work only to these members, each on the Agent, model and
/// effort the user set for it and on one part at a time; all may work at
/// once.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", from = "SavedTeamSettings")]
pub struct TeamSettings {
    pub enabled: bool,
    /// In the order the user set them; a member is known by its Agent and
    /// its place among that Agent's members (`muse-1`, `muse-2`).
    pub members: Vec<TeamMember>,
    /// Each head's time budget, in minutes.
    pub minutes_per_head: u16,
    /// Each head works in its own Git worktree of the lead's checkout, and
    /// its changes are merged back when it finishes. Off, heads share
    /// the checkout.
    pub worktrees: bool,
}

/// One member of a team: its Agent, and the model, reasoning effort and
/// permission mode it starts on, as the user set them. Any may be absent:
/// the Agent's default for a new conversation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TeamMember {
    pub agent: AgentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reasoning_effort: Option<String>,
    /// One of its Agent's `permission_modes`: how its tool calls are
    /// approved. A member that asks waits for the user in its own
    /// conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub permission_mode: Option<String>,
}

impl Default for TeamSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            members: Vec::new(),
            minutes_per_head: DEFAULT_MINUTES_PER_HEAD,
            worktrees: false,
        }
    }
}

/// Team settings as a record or a desktop may carry them: the members, or,
/// in older ones, the Agents that could take work, how many heads at once
/// and one model and effort per Agent, which become members.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SavedTeamSettings {
    enabled: bool,
    #[serde(default)]
    members: Option<Vec<TeamMember>>,
    #[serde(default)]
    agents: Vec<AgentKind>,
    #[serde(default)]
    max_active: Option<u8>,
    #[serde(default = "default_minutes_per_head")]
    minutes_per_head: u16,
    #[serde(default)]
    worktrees: bool,
    #[serde(default)]
    models: Vec<TeamMember>,
}

impl From<SavedTeamSettings> for TeamSettings {
    fn from(saved: SavedTeamSettings) -> Self {
        let members = saved.members.unwrap_or_else(|| {
            legacy_members(
                &saved.agents,
                saved.max_active.unwrap_or(LEGACY_ACTIVE_HEADS),
                &saved.models,
            )
        });
        Self {
            enabled: saved.enabled,
            members,
            minutes_per_head: saved.minutes_per_head,
            worktrees: saved.worktrees,
        }
    }
}

/// In older settings a team named the Agents that could take work and how many
/// heads at once. Each Agent becomes a member, and more of them in turn until
/// as many can work at once as could before, each with its Agent's choice.
fn legacy_members(agents: &[AgentKind], max_active: u8, models: &[TeamMember]) -> Vec<TeamMember> {
    if agents.is_empty() {
        return Vec::new();
    }
    let count = agents
        .len()
        .max(usize::from(max_active))
        .min(usize::from(MAX_MEMBERS));
    (0..count)
        .map(|index| {
            let agent = agents[index % agents.len()];
            models
                .iter()
                .find(|chosen| chosen.agent == agent)
                .cloned()
                .unwrap_or(TeamMember {
                    agent,
                    model: None,
                    reasoning_effort: None,
                    permission_mode: None,
                })
        })
        .collect()
}

/// Each member's name: its Agent's id and its place among that Agent's
/// members, from 1.
#[must_use]
pub fn member_names(
    members: &[TeamMember],
    agent_id: impl Fn(AgentKind) -> &'static str,
) -> Vec<String> {
    let mut seen: Vec<AgentKind> = Vec::new();
    members
        .iter()
        .map(|member| {
            seen.push(member.agent);
            let place = seen.iter().filter(|agent| **agent == member.agent).count();
            format!("{}-{place}", agent_id(member.agent))
        })
        .collect()
}

/// Where a head stands. `Interrupted`: the service stopped while it ran.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TeamHeadStatus {
    Starting,
    Running,
    Completed,
    Failed,
    Stopped,
    Interrupted,
}

impl TeamHeadStatus {
    #[must_use]
    pub fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Running)
    }
}

/// One head a lead started: its own conversation, and how its brief went.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TeamHead {
    /// The lead's short name for it (`h1`, `h2`, ...), unique within the team.
    pub handle: String,
    pub session_id: SessionId,
    pub agent: AgentKind,
    pub title: String,
    pub status: TeamHeadStatus,
    /// The turn that carried the brief, once it started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub brief_turn_id: Option<TurnId>,
    #[ts(type = "number")]
    pub started_at_unix_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub finished_at_unix_ms: Option<u64>,
    /// Why it failed or stopped, when Synchord knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<String>,
    /// Whether its Agent process is running now.
    #[serde(default)]
    pub live: bool,
    /// Its own worktree, while it exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub worktree: Option<String>,
    /// Result of the project's worktree setup command for this head's worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub setup: Option<crate::WorktreeSetupResult>,
    /// What came back from its worktree into the lead's checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub merged: Option<TeamHeadMerge>,
    /// The member it is, such as `muse-2`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub member: Option<String>,
    /// The model and effort it started on, as its Agent reported them: its
    /// member's, else the Agent's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reasoning_effort: Option<String>,
    /// The permission mode it started in, as its Agent reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub permission_mode: Option<String>,
    /// The lead's turn whose reply asked for it in a hydra block,
    /// which it started from as the reply streamed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub lead_turn_id: Option<TurnId>,
}

/// What a head's worktree brought back into its lead's checkout.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TeamHeadMerge {
    /// Files written into, or deleted from, the lead's checkout, relative to
    /// the repository.
    pub changed: Vec<String>,
    /// Those both sides had changed: merged with conflict markers, a binary
    /// file whose head version sits beside it as `<name>~<handle>`, or a
    /// deletion that met a change.
    pub conflicts: Vec<String>,
    /// Paths whose member version was written nowhere in the checkout (such
    /// as an embedded Git repository, a conflicting symbolic link, or a file
    /// where a folder stands), so they remain only in the member's worktree.
    #[serde(default)]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub unmerged: Vec<String>,
    /// Git ref under `refs/synchord/before-merge/` pinning the checkout's
    /// working tree immediately before this merge wrote or deleted files on
    /// disk, when it touched any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub before_merge_ref: Option<String>,
}

impl TeamHeadMerge {
    /// Whether any member paths could not be written into the checkout, so
    /// removing the member's worktree would drop the only copy.
    #[must_use]
    pub fn keeps_worktree(&self) -> bool {
        !self.unmerged.is_empty()
    }
}

/// How a lead delegates: through Synchord's `synchord_team` tool, or
/// in a fenced `hydra` block in its reply, whose reports come back as a turn
/// Synchord begins. An older service had only the tool.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TeamLeadRoute {
    #[default]
    Tool,
    Block,
}

/// A conversation's team: its settings and the heads it started, newest last.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionTeam {
    pub lead_session_id: SessionId,
    pub settings: TeamSettings,
    #[serde(default)]
    pub lead_route: TeamLeadRoute,
    /// Why this conversation cannot delegate although delegation is on.
    /// Absent when delegation is available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub lead_unavailable: Option<String>,
    pub heads: Vec<TeamHead>,
}

/// A head's link to its lead, on the head's durable conversation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TeamLink {
    pub lead_session_id: SessionId,
    pub handle: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadTeamParams {
    pub session_id: SessionId,
}

/// Change a conversation's team settings. Switching delegation on may restart
/// an idle Claude Code conversation's process on the same native conversation,
/// so that it loads Synchord's team tool.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ConfigureTeamParams {
    pub session_id: SessionId,
    pub settings: TeamSettings,
}

/// Stop one head of a lead, or every running head when `head_session_id` is
/// absent.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StopTeamHeadsParams {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub head_session_id: Option<SessionId>,
}

/// `team.head`: one member's brief and report, read when the user looks at
/// them rather than kept with every snapshot.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadTeamHeadParams {
    /// The leader.
    pub session_id: SessionId,
    pub head_session_id: SessionId,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TeamHeadDetail {
    /// The task the leader wrote, without Synchord's footer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub brief: Option<String>,
    /// Its final reply to the brief, once it finished; head and tail of a
    /// long one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub report: Option<String>,
}

/// `team.merge`: bring a finished member's kept worktree back into its
/// leader's checkout, as a completed brief's is, and remove the worktree. A
/// member stopped, failed or interrupted keeps its worktree unmerged
/// until the user asks for this or deletes its conversation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MergeTeamHeadParams {
    /// The leader.
    pub session_id: SessionId,
    pub head_session_id: SessionId,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MergeTeamHeadResponse {
    /// What came back into the leader's checkout.
    pub merged: TeamHeadMerge,
    pub team: SessionTeam,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TeamResponse {
    pub team: SessionTeam,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StopTeamHeadsResponse {
    /// Heads whose running turn was asked to stop.
    pub stopped: u32,
    pub team: SessionTeam,
}

/// A lead's team changed: settings, or a head started, finished or stopped.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TeamChangedNotification {
    pub team: SessionTeam,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(agent: AgentKind, model: Option<&str>) -> TeamMember {
        TeamMember {
            agent,
            model: model.map(str::to_owned),
            reasoning_effort: None,
            permission_mode: None,
        }
    }

    #[test]
    fn settings_default_to_off_without_members() {
        let settings: TeamSettings = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        assert!(settings.enabled);
        assert!(settings.members.is_empty());
        // A record written before budgets reads with the default one.
        assert_eq!(settings.minutes_per_head, DEFAULT_MINUTES_PER_HEAD);
        assert!(!TeamSettings::default().enabled);
    }

    /// Older settings become members: each Agent, then more in
    /// turn until as many can work at once as could before, each on its
    /// Agent's choice. Written again, they carry only members.
    #[test]
    fn settings_from_before_members_become_members() {
        let one_agent: TeamSettings = serde_json::from_value(serde_json::json!({
            "enabled": true, "agents": ["muse"], "maxActive": 2, "minutesPerHead": 20,
            "models": [{"agent": "muse", "model": "spark"}]
        }))
        .unwrap();
        assert_eq!(
            one_agent.members,
            [
                member(AgentKind::Muse, Some("spark")),
                member(AgentKind::Muse, Some("spark"))
            ]
        );
        assert_eq!(one_agent.minutes_per_head, 20);
        let two: TeamSettings = serde_json::from_value(serde_json::json!({
            "enabled": true, "agents": ["codex", "grok"], "maxActive": 3
        }))
        .unwrap();
        assert_eq!(
            two.members,
            [
                member(AgentKind::Codex, None),
                member(AgentKind::Grok, None),
                member(AgentKind::Codex, None)
            ]
        );
        let written = serde_json::to_value(&two).unwrap();
        assert!(written.get("agents").is_none() && written.get("maxActive").is_none());
        let read_back: TeamSettings = serde_json::from_value(written).unwrap();
        assert_eq!(read_back, two);
        // Members, when present, are taken as they are.
        let current: TeamSettings = serde_json::from_value(serde_json::json!({
            "enabled": true, "members": [{"agent": "muse", "model": "deep"}], "minutesPerHead": 30, "worktrees": false
        }))
        .unwrap();
        assert_eq!(current.members, [member(AgentKind::Muse, Some("deep"))]);
    }

    #[test]
    fn members_are_named_by_agent_and_place() {
        let names = member_names(
            &[
                member(AgentKind::Muse, None),
                member(AgentKind::Codex, None),
                member(AgentKind::Muse, None),
            ],
            |agent| match agent {
                AgentKind::Muse => "muse",
                _ => "codex",
            },
        );
        assert_eq!(names, ["muse-1", "codex-1", "muse-2"]);
    }

    #[test]
    fn only_starting_and_running_heads_are_active() {
        assert!(TeamHeadStatus::Starting.is_active());
        assert!(TeamHeadStatus::Running.is_active());
        for finished in [
            TeamHeadStatus::Completed,
            TeamHeadStatus::Failed,
            TeamHeadStatus::Stopped,
            TeamHeadStatus::Interrupted,
        ] {
            assert!(!finished.is_active());
        }
    }
}
