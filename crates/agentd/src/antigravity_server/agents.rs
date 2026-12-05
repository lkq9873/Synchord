//! Antigravity custom agents (`GetAgentScripts` + `StartCascade.agentScriptItem`).
//!
//! Antigravity's language server discovers custom agent definitions from the
//! workspace (`.agents/agents/<name>/agent.md`, `.agent/agents/<name>/agent.md`),
//! user global config (`~/.gemini/config/agents/`) and installed plugins, and
//! returns them from `GetAgentScripts`. Choosing a custom agent fixes it for the
//! lifetime of the conversation at `StartCascade` via `agentScriptItem`.
//! Native `AgentScriptItem` objects stay private inside this adapter; only
//! Synchord's `SessionConfigOption` (`agent_variant`) leaves it.

use std::collections::HashSet;

use serde_json::{Value, json};
use synchord_protocol::{
    AgentPath, SessionConfigChangeBehavior, SessionConfigChoice, SessionConfigOption,
    SessionConfigValue, SessionSnapshot,
};

use super::{connect::Client, policy, shared};

pub(crate) const OPTION_ID: &str = "agent_variant";

const MAX_AGENTS: usize = 128;
const MAX_NAME_BYTES: usize = 256;
const MAX_DESCRIPTION_CHARS: usize = 512;
const MAX_ITEM_BYTES: usize = 256 * 1024;

pub(super) struct DiscoveredAgent {
    pub(super) choice: SessionConfigChoice,
    pub(super) item: Value,
}

pub(super) fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_NAME_BYTES
        && value.trim() == value
        && !value.starts_with('-')
        && !value.chars().any(char::is_control)
}

pub(super) async fn discover(
    client: &Client,
    workspace: &AgentPath,
    directories: &[String],
) -> Result<Vec<DiscoveredAgent>, String> {
    let workspace_uris = policy::workspace_uris(workspace, directories)?;
    let result = client
        .call(
            "GetAgentScripts",
            &json!({ "workspaceUris": workspace_uris }),
        )
        .await?;
    parse_response(&result)
}

/// Workspace discovery for `agent.startOptions`: starts no conversation and
/// runs no model call.
pub(crate) async fn start_options(
    workspace: &AgentPath,
) -> Result<Vec<SessionConfigOption>, String> {
    let client = shared()
        .client()
        .await
        .map_err(|error| format!("Cannot inspect Antigravity start options: {error}"))?;
    let discovered = match discover(&client, workspace, &[]).await {
        Ok(list) => list,
        Err(error) if error.contains("unimplemented") => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let choices: Vec<SessionConfigChoice> = discovered.into_iter().map(|a| a.choice).collect();
    Ok(option(None, &choices).into_iter().collect())
}

pub(super) fn option(
    current: Option<&str>,
    available: &[SessionConfigChoice],
) -> Option<SessionConfigOption> {
    let current = current.filter(|s| !s.is_empty());
    if available.is_empty() && current.is_none() {
        return None;
    }
    let mut choices = Vec::with_capacity(available.len() + 2);
    choices.push(SessionConfigChoice {
        value: String::new(),
        name: "Default".into(),
        description: Some("Use Antigravity's default agent.".into()),
    });
    choices.extend(available.iter().cloned());
    if let Some(selected) = current
        && !choices.iter().any(|choice| choice.value == selected)
    {
        choices.push(SessionConfigChoice {
            value: selected.into(),
            name: selected.into(),
            description: None,
        });
    }
    Some(SessionConfigOption {
        id: OPTION_ID.into(),
        name: "Agent".into(),
        description: Some("Choose the agent for a new conversation.".into()),
        category: Some("behavior".into()),
        current_value: SessionConfigValue::String(current.unwrap_or("").into()),
        choices,
        change_behavior: SessionConfigChangeBehavior::NewSession,
    })
}

pub(super) fn resolve_requested(
    explicit: Option<&str>,
    snapshot: Option<&SessionSnapshot>,
) -> Result<Option<String>, String> {
    if let Some(raw) = explicit {
        if raw.is_empty() {
            return Ok(None);
        }
        if !valid_name(raw) {
            return Err("Antigravity start choice has an invalid agent name".into());
        }
        return Ok(Some(raw.to_owned()));
    }
    let saved = snapshot
        .and_then(|s| s.config_options.iter().find(|o| o.id == OPTION_ID))
        .and_then(|o| match &o.current_value {
            SessionConfigValue::String(value) if !value.is_empty() => Some(value.as_str()),
            _ => None,
        });
    Ok(saved.filter(|s| valid_name(s)).map(str::to_owned))
}

pub(super) fn trajectory_agent_name(trajectory: &Value) -> Option<String> {
    trajectory
        .pointer("/trajectory/metadata/agentScript/name")
        .and_then(Value::as_str)
        .filter(|name| valid_name(name))
        .map(str::to_owned)
}

pub(super) fn trajectory_agent_item(trajectory: &Value) -> Option<Value> {
    let item = trajectory
        .pointer("/trajectory/metadata/agentScript")
        .filter(|value| value.is_object())?;
    item.get("name")
        .and_then(Value::as_str)
        .filter(|name| valid_name(name))?;
    Some(item.clone())
}

fn parse_response(value: &Value) -> Result<Vec<DiscoveredAgent>, String> {
    let empty = Vec::new();
    let customizations = match value.get("agentCustomizations") {
        Some(v) => v
            .as_array()
            .ok_or("Invalid Antigravity agent customizations catalog")?,
        None => &empty,
    };
    let scripts = match value.get("agentScripts") {
        Some(v) => v
            .as_array()
            .ok_or("Invalid Antigravity agent scripts catalog")?,
        None => &empty,
    };
    let raw_items = customizations
        .iter()
        .filter_map(|row| row.get("agent"))
        .chain(scripts.iter());

    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for item in raw_items {
        if found.len() >= MAX_AGENTS {
            break;
        }
        if !item.is_object() {
            continue;
        }
        if item["disabled"].as_bool() == Some(true)
            || item["hidden"].as_bool() == Some(true)
            || item["mainAgent"].as_bool() == Some(false)
        {
            continue;
        }
        let Some(name) = item["name"].as_str().filter(|name| valid_name(name)) else {
            continue;
        };
        if !seen.insert(name.to_owned()) {
            continue;
        }
        if serde_json::to_vec(item)
            .map(|bytes| bytes.len())
            .unwrap_or(usize::MAX)
            > MAX_ITEM_BYTES
        {
            continue;
        }
        let description = item["description"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(MAX_DESCRIPTION_CHARS).collect());
        found.push(DiscoveredAgent {
            choice: SessionConfigChoice {
                value: name.to_owned(),
                name: name.to_owned(),
                description,
            },
            item: item.clone(),
        });
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_customizations_filters_disabled_hidden_subagent_only_and_dedupes() {
        let raw = json!({
            "agentCustomizations": [
                {
                    "path": "file:///ws/.agents/agents/reviewer/agent.md",
                    "agent": {
                        "name": "reviewer",
                        "description": "  Reviews PRs carefully  ",
                        "configPath": { "agentPath": "file:///ws/.agents/agents/reviewer/agent.md" }
                    }
                },
                {
                    "path": "file:///ws/.agents/agents/off/agent.md",
                    "agent": { "name": "off", "disabled": true, "description": "Disabled" }
                },
                {
                    "path": "file:///ws/.agents/agents/secret/agent.md",
                    "agent": { "name": "secret", "hidden": true, "description": "Hidden" }
                },
                {
                    "path": "file:///ws/.agents/agents/helper/agent.md",
                    "agent": { "name": "helper", "mainAgent": false, "subagent": true }
                },
                {
                    "path": "file:///ws/.agents/agents/bad/agent.md",
                    "agent": { "name": "-flag-name" }
                }
            ],
            "agentScripts": [
                { "name": "reviewer", "description": "Duplicate ignored" },
                { "name": "architect", "description": "Designs systems" }
            ]
        });

        let agents = parse_response(&raw).unwrap();
        let names: Vec<&str> = agents.iter().map(|a| a.choice.value.as_str()).collect();
        assert_eq!(names, vec!["reviewer", "architect"]);
        assert_eq!(
            agents[0].choice.description.as_deref(),
            Some("Reviews PRs carefully")
        );
        // Option exposes only public SessionConfigChoice fields, never configPath.
        let opt = option(
            Some("reviewer"),
            &agents.iter().map(|a| a.choice.clone()).collect::<Vec<_>>(),
        )
        .unwrap();
        assert_eq!(opt.id, "agent_variant");
        assert_eq!(opt.change_behavior, SessionConfigChangeBehavior::NewSession);
        assert_eq!(
            opt.current_value,
            SessionConfigValue::String("reviewer".into())
        );
        assert_eq!(opt.choices[0].value, "");
        assert_eq!(opt.choices[0].name, "Default");
        assert!(!serde_json::to_string(&opt).unwrap().contains("configPath"));
    }

    #[test]
    fn option_preserves_deleted_agent_on_reopen_and_omits_when_none_exist() {
        assert!(option(None, &[]).is_none());
        let restored = option(Some("removed-agent"), &[]).unwrap();
        assert_eq!(
            restored.current_value,
            SessionConfigValue::String("removed-agent".into())
        );
        assert_eq!(restored.choices.len(), 2);
        assert_eq!(restored.choices[1].value, "removed-agent");
    }

    #[test]
    fn resolves_explicit_empty_default_and_rejects_invalid_names() {
        assert_eq!(resolve_requested(Some(""), None).unwrap(), None);
        assert_eq!(
            resolve_requested(Some("code-reviewer"), None)
                .unwrap()
                .as_deref(),
            Some("code-reviewer")
        );
        assert!(resolve_requested(Some("-bad"), None).is_err());
        assert!(resolve_requested(Some("has\nnewline"), None).is_err());
        assert!(resolve_requested(Some(" leading"), None).is_err());
    }
}
