//! Explicit user selections. A recorded invocation is a request, not evidence
//! that the Agent successfully expanded or completed the skill.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::SessionId;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SkillReference {
    pub session_id: SessionId,
    /// Opaque catalog identity, resolved again by the owning live adapter.
    pub id: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SkillKind {
    Skill,
    CommandOrSkill,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SkillInvocation {
    pub reference: SkillReference,
    pub name: String,
    pub kind: SkillKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionSkill {
    pub invocation: SkillInvocation,
    pub description: String,
    pub input_hint: Option<String>,
    /// Whether the Agent reported the entry as shipped with the Agent itself.
    /// Only Claude Code reports this, and it does not make an entry a skill or
    /// a command: bundled skills are built in too. The desktop groups by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub builtin: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionSkills {
    pub session_id: SessionId,
    pub entries: Vec<SessionSkill>,
    pub supports_steering: bool,
}
