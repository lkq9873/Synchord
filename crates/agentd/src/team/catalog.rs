//! What a member starts on: the model and effort the user set for it,
//! fitted to what its Agent offers as the last discovery read it for the
//! route members start on, and how a lead is told its members.
use std::path::Path;

use synchord_protocol::{
    AgentDescriptor, AgentKind, ModelReasoningEfforts, TeamMember, member_names,
};

use super::{agent_id, agent_name};

/// One Agent's catalog: its models, and the efforts each takes.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Catalog {
    pub(super) models: Vec<String>,
    pub(super) efforts: Vec<String>,
    pub(super) per_model: Vec<ModelReasoningEfforts>,
}

impl Catalog {
    /// The efforts `model` takes: its own list where the Agent gives one per
    /// model, else every effort the Agent lists.
    fn efforts_for(&self, model: Option<&str>) -> &[String] {
        model
            .and_then(|model| self.per_model.iter().find(|entry| entry.model == model))
            .map_or(self.efforts.as_slice(), |entry| entry.efforts.as_slice())
    }
}

/// Every Agent's catalog from the discovery the service saved last. Empty
/// without one: choices then go to the Agent unchecked.
pub(super) fn read(root: &Path) -> Vec<(AgentKind, Catalog)> {
    crate::agent_registry::saved_discovery(root)
        .map(|(agents, _)| agents.iter().map(|agent| (agent.id, of(agent))).collect())
        .unwrap_or_default()
}

pub(super) fn find(catalogs: &[(AgentKind, Catalog)], agent: AgentKind) -> Option<&Catalog> {
    catalogs
        .iter()
        .find(|(id, catalog)| *id == agent && !catalog.models.is_empty())
        .map(|(_, catalog)| catalog)
}

fn of(agent: &AgentDescriptor) -> Catalog {
    let route = crate::session::primary_transport(agent.id);
    match agent
        .transports
        .iter()
        .find(|transport| transport.id == route && !transport.models.is_empty())
    {
        Some(transport) => Catalog {
            models: transport.models.clone(),
            efforts: transport.reasoning_efforts.clone(),
            per_model: transport.model_reasoning_efforts.clone(),
        },
        None => Catalog {
            models: agent.models.clone(),
            efforts: agent.reasoning_efforts.clone(),
            per_model: agent.model_reasoning_efforts.clone(),
        },
    }
}

/// The model and effort a member starts on: as the user set them, except an
/// effort its model does not take, which is left to the model. Without a
/// catalog the Agent itself judges them.
pub(super) fn fit(
    catalog: Option<&Catalog>,
    member: &TeamMember,
) -> (Option<String>, Option<String>) {
    let model = member.model.clone();
    let effort = match catalog {
        Some(catalog) => member
            .reasoning_effort
            .clone()
            .filter(|effort| catalog.efforts_for(model.as_deref()).contains(effort)),
        None => member.reasoning_effort.clone(),
    };
    (model, effort)
}

/// A permission mode as its Agent names it, for a lead to read.
pub(super) fn permission_name(agent: AgentKind, mode: &str) -> String {
    crate::agent_registry::permission_choices(agent)
        .into_iter()
        .find(|choice| choice.value == mode)
        .map_or_else(|| mode.to_owned(), |choice| choice.name)
}

/// The members as a lead is told them: each by name, with its Agent and the
/// model, effort and permission mode the user set.
pub(super) fn members_described(members: &[TeamMember]) -> String {
    members
        .iter()
        .zip(member_names(members, agent_id))
        .map(|(member, name)| {
            let chosen = [
                member.model.as_ref().map(|model| format!("model {model}")),
                member
                    .reasoning_effort
                    .as_ref()
                    .map(|effort| format!("effort {effort}")),
                member
                    .permission_mode
                    .as_ref()
                    .map(|mode| format!("permissions \"{}\"", permission_name(member.agent, mode))),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
            if chosen.is_empty() {
                format!("{name} ({})", agent_name(member.agent))
            } else {
                format!(
                    "{name} ({}; {})",
                    agent_name(member.agent),
                    chosen.join(", ")
                )
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(agent: AgentKind, model: Option<&str>, effort: Option<&str>) -> TeamMember {
        TeamMember {
            agent,
            model: model.map(str::to_owned),
            reasoning_effort: effort.map(str::to_owned),
            permission_mode: None,
        }
    }

    fn codex() -> Catalog {
        Catalog {
            models: vec!["fast".into(), "deep".into()],
            efforts: vec!["low".into(), "medium".into(), "high".into()],
            per_model: vec![
                ModelReasoningEfforts {
                    model: "fast".into(),
                    efforts: vec!["low".into()],
                },
                ModelReasoningEfforts {
                    model: "deep".into(),
                    efforts: vec!["medium".into(), "high".into()],
                },
            ],
        }
    }

    /// Two members of one Agent start on what the user set for each; an
    /// effort the model does not take is left to the model.
    #[test]
    fn a_member_starts_on_its_own_model_and_effort() {
        let catalog = codex();
        let quick = member(AgentKind::Codex, Some("fast"), Some("low"));
        let careful = member(AgentKind::Codex, Some("deep"), Some("high"));
        assert_eq!(
            fit(Some(&catalog), &quick),
            (Some("fast".into()), Some("low".into()))
        );
        assert_eq!(
            fit(Some(&catalog), &careful),
            (Some("deep".into()), Some("high".into()))
        );
        let mismatched = member(AgentKind::Codex, Some("fast"), Some("high"));
        assert_eq!(
            fit(Some(&catalog), &mismatched),
            (Some("fast".into()), None)
        );
        assert_eq!(
            fit(None, &mismatched),
            (Some("fast".into()), Some("high".into()))
        );
    }

    #[test]
    fn a_lead_is_told_each_member_by_name() {
        let members = [
            member(AgentKind::Muse, Some("spark"), Some("high")),
            member(AgentKind::Muse, None, None),
            member(AgentKind::Codex, None, Some("low")),
        ];
        assert_eq!(
            members_described(&members),
            "muse-1 (Muse Code; model spark, effort high), muse-2 (Muse Code), codex-1 (Codex; effort low)"
        );
        // A permission mode is told by the name its Agent gives it.
        let careful = TeamMember {
            permission_mode: Some("read-only".to_owned()),
            ..member(AgentKind::Codex, None, None)
        };
        assert_eq!(
            members_described(&[careful]),
            "codex-1 (Codex; permissions \"Ask for approval\")"
        );
    }
}
