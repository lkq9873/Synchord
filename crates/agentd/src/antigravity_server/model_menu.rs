//! A model family is a presentation of existing complete server variants.
//! Values persisted and sent to the vendor remain the original full labels.
use std::collections::HashSet;

use serde_json::Value;
use synchord_protocol::{
    AgentModel, ModelReasoningEfforts, SessionConfigChangeBehavior, SessionConfigChoice,
    SessionConfigOption, SessionConfigValue,
};

use super::account;

/// The tiers a family's labels end in, lowest first. 2.32 added XHigh to
/// Gemini 4 Hydrogen: unknown here, it stood apart as a model of its own,
/// "Gemini 4 Hydrogen (XHigh)", where its CLI offers it as Hydrogen's
/// `--effort xhigh`.
const TIERS: [(&str, &str); 4] = [
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("xhigh", "XHigh"),
];

pub(super) fn tier_values() -> impl Iterator<Item = &'static str> {
    TIERS.into_iter().map(|(value, _)| value)
}

pub(super) fn variant(label: &str) -> Option<(&str, &'static str)> {
    TIERS.into_iter().find_map(|(value, name)| {
        label
            .strip_suffix(&format!(" ({name})"))
            .map(|base| (base, value))
    })
}

fn family<'a>(rows: &[AgentModel], label: &'a str) -> &'a str {
    let Some((base, _)) = variant(label) else {
        return label;
    };
    if rows
        .iter()
        .filter(|row| variant(&row.id).is_some_and(|(name, _)| name == base))
        .count()
        > 1
    {
        base
    } else {
        label
    }
}

pub(super) fn models(status: &Value, current: Option<&str>) -> Vec<AgentModel> {
    group_families(account::model_variants(status), status, current, None)
}

pub(super) fn models_for_version(
    status: &Value,
    current: Option<&str>,
    custom_orchestrator: bool,
) -> Vec<AgentModel> {
    let grouped = models(status, current);
    if !custom_orchestrator {
        return grouped;
    }
    let first_orch = grouped
        .iter()
        .position(|model| super::orchestrator::is_hardcoded_label(&model.id));
    let mut filtered: Vec<AgentModel> = grouped
        .into_iter()
        .filter(|model| !super::orchestrator::is_hardcoded_label(&model.id))
        .collect();
    if super::orchestrator::available(status) {
        let entry = AgentModel {
            id: super::orchestrator::MODEL_ID.to_owned(),
            aliases: None,
            name: Some(super::orchestrator::MODEL_ID.to_owned()),
            description: Some(super::orchestrator::MODEL_DESCRIPTION.to_owned()),
        };
        let insert_at = first_orch.unwrap_or(filtered.len()).min(filtered.len());
        filtered.insert(insert_at, entry);
    }
    filtered
}

pub(super) fn non_orchestrator_models(
    status: &Value,
    current: Option<&str>,
    avoid_native_enum: Option<&str>,
) -> Vec<AgentModel> {
    group_families(
        super::orchestrator::non_orchestrator_variants(status),
        status,
        current,
        avoid_native_enum,
    )
}

fn group_families(
    rows: Vec<AgentModel>,
    status: &Value,
    current: Option<&str>,
    avoid_native_enum: Option<&str>,
) -> Vec<AgentModel> {
    let default = account::default_model(status);
    let differs = |id: &str| match avoid_native_enum {
        Some(avoid) => super::session::resolve_model(status, id).ok().as_deref() != Some(avoid),
        None => true,
    };
    let mut seen = HashSet::new();
    rows.iter()
        .filter(|row| seen.insert(family(&rows, &row.id)))
        .map(|first| {
            let name = family(&rows, &first.id);
            let group = || rows.iter().filter(|row| family(&rows, &row.id) == name);
            let selected = group()
                .find(|row| current == Some(row.id.as_str()) && differs(&row.id))
                .or_else(|| {
                    group()
                        .find(|row| default.as_deref() == Some(row.id.as_str()) && differs(&row.id))
                })
                .or_else(|| group().find(|row| differs(&row.id)))
                .or_else(|| group().find(|row| current == Some(row.id.as_str())))
                .or_else(|| group().find(|row| default.as_deref() == Some(row.id.as_str())))
                .unwrap_or(first);
            let mut model = selected.clone();
            model.name = Some(name.to_owned());
            let aliases: Vec<_> = group()
                .filter(|row| row.id != selected.id)
                .map(|row| row.id.clone())
                .collect();
            model.aliases = (!aliases.is_empty()).then_some(aliases);
            model
        })
        .collect()
}

pub(super) fn efforts(status: &Value, model: &str) -> Vec<String> {
    let rows = account::model_variants(status);
    let name = family(&rows, model);
    if name == model {
        return Vec::new();
    }
    TIERS
        .into_iter()
        .filter(|(value, _)| {
            rows.iter()
                .any(|row| variant(&row.id) == Some((name, *value)))
        })
        .map(|(value, _)| value.to_owned())
        .collect()
}

pub(super) fn launch_efforts_for_version(
    status: &Value,
    custom_orchestrator: bool,
) -> Vec<ModelReasoningEfforts> {
    let mut entries = account::model_variants(status)
        .into_iter()
        .filter(|row| !custom_orchestrator || !super::orchestrator::is_hardcoded_label(&row.id))
        .map(|row| ModelReasoningEfforts {
            efforts: efforts(status, &row.id),
            model: row.id,
        })
        .collect::<Vec<_>>();
    if custom_orchestrator && super::orchestrator::available(status) {
        entries.push(ModelReasoningEfforts {
            model: super::orchestrator::MODEL_ID.to_owned(),
            efforts: Vec::new(),
        });
    }
    if let Some(default) = account::default_model(status) {
        entries.push(ModelReasoningEfforts {
            model: String::new(),
            efforts: efforts(status, &default),
        });
    }
    entries
}

/// `None` preserves an explicit old label. A chosen tier selects an actual
/// offered sibling, never a guessed native enum. Empty means family default.
pub(super) fn with_effort(
    status: &Value,
    model: &str,
    effort: Option<&str>,
) -> Result<String, String> {
    let Some(effort) = effort else {
        return Ok(model.to_owned());
    };
    let rows = account::model_variants(status);
    let name = family(&rows, model);
    if effort.is_empty() || effort == "default" {
        return models(status, None)
            .into_iter()
            .find(|row| row.id == model || row.aliases.iter().flatten().any(|alias| alias == model))
            .map(|row| row.id)
            .ok_or_else(|| format!("Antigravity does not currently offer model {model}"));
    }
    if name != model
        && let Some(row) = rows
            .iter()
            .find(|row| variant(&row.id) == Some((name, effort)))
    {
        return Ok(row.id.clone());
    }
    Err(format!(
        "Antigravity does not offer reasoning effort {effort} for {name}"
    ))
}

pub(super) fn effort_option(status: &Value, model: &str) -> Option<SessionConfigOption> {
    effort_option_with_id(
        status,
        model,
        "reasoning_effort",
        "Reasoning effort",
        "Select the corresponding offered Antigravity model variant for subsequent turns",
    )
}

pub(super) fn effort_option_with_id(
    status: &Value,
    model: &str,
    id: &str,
    name: &str,
    description: &str,
) -> Option<SessionConfigOption> {
    let supported = efforts(status, model);
    if supported.is_empty() {
        return None;
    }
    let (_, current) = variant(model)?;
    Some(SessionConfigOption {
        id: id.into(),
        name: name.into(),
        description: Some(description.into()),
        category: Some("model".into()),
        current_value: SessionConfigValue::String(current.into()),
        choices: supported
            .into_iter()
            .map(|value| SessionConfigChoice {
                name: TIERS
                    .iter()
                    .find(|(tier, _)| *tier == value)
                    .unwrap()
                    .1
                    .into(),
                value,
                description: None,
            })
            .collect(),
        change_behavior: SessionConfigChangeBehavior::Live,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn status() -> Value {
        serde_json::from_str(include_str!(
            "../../tests/fixtures/antigravity-server-model-menu-recorded.json"
        ))
        .unwrap()
    }

    #[test]
    fn families_offer_only_real_siblings_and_keep_legacy_labels() {
        let status = status();
        let choices = models(&status, Some("Gemini 3.6 Flash (Low)"));
        assert_eq!(choices.len(), 7);
        let selected = choices
            .iter()
            .find(|row| row.id == "Gemini 3.6 Flash (Low)")
            .unwrap();
        assert_eq!(selected.name.as_deref(), Some("Gemini 3.6 Flash"));
        assert!(
            selected
                .aliases
                .as_ref()
                .unwrap()
                .contains(&"Gemini 3.6 Flash (High)".into())
        );
        assert_eq!(
            with_effort(&status, &selected.id, None).unwrap(),
            selected.id
        );
        assert_eq!(
            with_effort(&status, &selected.id, Some("high")).unwrap(),
            "Gemini 3.6 Flash (High)"
        );
        assert_eq!(efforts(&status, "Gemini 3.1 Pro (High)"), ["low", "high"]);
        assert!(with_effort(&status, "Gemini 3.1 Pro (High)", Some("medium")).is_err());
        assert!(efforts(&status, "GPT-OSS 120B (Medium)").is_empty());
        assert_eq!(
            launch_efforts_for_version(&status, false)
                .last()
                .unwrap()
                .model,
            ""
        );
        assert_eq!(
            launch_efforts_for_version(&status, false)
                .last()
                .unwrap()
                .efforts,
            ["low", "medium", "high"]
        );
    }

    /// The labels 2.32.1 offered on 2026-11-15, in its order.
    fn hydrogen() -> Value {
        let labels = [
            "Gemini 4 Hydrogen (High)",
            "Gemini 4 Hydrogen (XHigh)",
            "Gemini 4 Hydrogen (Medium)",
            "Gemini 4 Hydrogen (Low)",
            "Orchestrator (Argon)",
        ];
        let configs: Vec<Value> = labels
            .iter()
            .enumerate()
            .map(|(index, label)| serde_json::json!({"label": label, "modelOrAlias": {"model": format!("MODEL_PLACEHOLDER_M{index}")}}))
            .collect();
        serde_json::json!({"userStatus": {"cascadeModelConfigData": {
            "clientModelSorts": [{"name": "Recommended", "groups": [{"modelLabels": labels}]}],
            "clientModelConfigs": configs}}})
    }

    #[test]
    fn xhigh_is_a_tier_of_its_family_not_a_model_of_its_own() {
        let status = hydrogen();
        let choices = models(&status, None);
        let names: Vec<_> = choices
            .iter()
            .filter_map(|row| row.name.as_deref())
            .collect();
        assert_eq!(names, ["Gemini 4 Hydrogen", "Orchestrator (Argon)"]);
        assert_eq!(
            efforts(&status, "Gemini 4 Hydrogen (High)"),
            ["low", "medium", "high", "xhigh"]
        );
        assert_eq!(
            with_effort(&status, "Gemini 4 Hydrogen (High)", Some("xhigh")).unwrap(),
            "Gemini 4 Hydrogen (XHigh)"
        );
        let option = effort_option(&status, "Gemini 4 Hydrogen (XHigh)").unwrap();
        assert_eq!(
            option.current_value,
            SessionConfigValue::String("xhigh".into())
        );
        assert!(efforts(&status, "Orchestrator (Argon)").is_empty());
    }
}
