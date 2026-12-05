//! Agent-reported options for a conversation that has not started yet.
use crate::{AgentKind, AgentPath, SessionConfigOption, SessionTransport};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionStartChoices {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_variant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_style: Option<String>,
    /// Claude Code's Ultracode: dynamic workflows at whatever effort is
    /// chosen (Claude Code 2.1.329's `ultracode` setting). Absent follows the
    /// conversation's saved choice, else off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ultracode: Option<bool>,
    /// Antigravity Orchestrator (`2.34.0+`) plan model variant label or id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub orchestrator_plan_model: Option<String>,
    /// Optional reasoning effort tier for Antigravity Orchestrator's plan model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub orchestrator_plan_effort: Option<String>,
    /// Antigravity Orchestrator (`2.34.0+`) execution model variant label or id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub orchestrator_execution_model: Option<String>,
    /// Optional reasoning effort tier for Antigravity Orchestrator's execution model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub orchestrator_execution_effort: Option<String>,
    /// Grok Build's agent profile (`_meta.agentProfile` when the session
    /// starts). Empty uses the configured agent. Absent restores a saved name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_profile: Option<String>,
    /// Muse Code's contributor switch for this conversation
    /// (`muse serve --contributor-mode on|off`): on runs each model as its
    /// Contributor variant. Chosen only when the conversation starts --
    /// a later switch would hand the earlier, unconsented history to the
    /// contributor side on resume (measured on 1.4.24). Absent follows
    /// the model named (a `-contributor` id from an older conversation)
    /// or Muse's own setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub contributor: Option<bool>,
}

impl SessionStartChoices {
    /// Whether any Claude Code start-only option was supplied.
    pub fn has_claude_fields(&self) -> bool {
        self.agent_variant.is_some() || self.output_style.is_some() || self.ultracode.is_some()
    }

    /// Whether any option exclusive to Claude Code (not shared with Antigravity)
    /// was supplied.
    pub fn has_claude_only_fields(&self) -> bool {
        self.output_style.is_some() || self.ultracode.is_some()
    }

    /// Whether any Antigravity Orchestrator plan/execution selection was supplied.
    pub fn has_orchestrator_fields(&self) -> bool {
        self.orchestrator_plan_model.is_some()
            || self.orchestrator_plan_effort.is_some()
            || self.orchestrator_execution_model.is_some()
            || self.orchestrator_execution_effort.is_some()
    }

    /// Whether a Grok Build agent profile was supplied.
    pub fn has_grok_fields(&self) -> bool {
        self.agent_profile.is_some()
    }

    /// Whether a Muse Code contributor choice was supplied.
    pub fn has_muse_fields(&self) -> bool {
        self.contributor.is_some()
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadSessionStartOptionsParams {
    pub workspace_path: AgentPath,
    pub agent: AgentKind,
    /// The route the conversation would start on. Absent where the Agent
    /// lists none to choose from (Grok Build): it starts on its one route,
    /// as `session.create` does without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub transport: Option<SessionTransport>,
}
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
pub struct ReadSessionStartOptionsResponse {
    pub options: Vec<SessionConfigOption>,
}
