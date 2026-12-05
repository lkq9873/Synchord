//! Custom Plan + Execution model Orchestrator support for Antigravity
//! language server `2.34.0` and newer.
//!
//! Versions up to `2.33.0` offer three fixed `Orchestrator (Neon/Carbon/Argon)`
//! entries. From `2.34.0`, the desktop collapses those into one `Orchestrator`
//! model with per-turn `plannerConfig.planModel`,
//! `plannerConfig.planExecuteConfig.executionModel`, and
//! `customAgentSpec.builtinAgent.defaultAgent.planExecute: true` (omitting
//! `plannerConfig.conversational` because `conversational` and
//! `declarative_mixin_config` share `CascadePlannerConfig`'s oneof).
use std::collections::HashSet;

use serde_json::{Value, json};
use synchord_protocol::{
    AgentModel, AgentQuotaWindow, SessionConfigChangeBehavior, SessionConfigChoice,
    SessionConfigOption, SessionConfigValue, SessionSnapshot,
};

use super::connect::Client;
use super::session::resolve_model;
use super::{account, install, model_menu, quota_summary};

const MIN_VERSION: [u64; 3] = [2, 34, 0];

pub(super) const MODEL_ID: &str = "Orchestrator";
pub(super) const MODEL_DESCRIPTION: &str =
    "Plans with one model and carries out the plan with another";

pub(super) const PLAN_MODEL_OPTION: &str = "orchestrator_plan_model";
pub(super) const PLAN_EFFORT_OPTION: &str = "orchestrator_plan_effort";
pub(super) const EXEC_MODEL_OPTION: &str = "orchestrator_execution_model";
pub(super) const EXEC_EFFORT_OPTION: &str = "orchestrator_execution_effort";

pub(super) const PLAN_MODEL_NAME: &str = "Plan model";
pub(super) const PLAN_MODEL_DESCRIPTION: &str =
    "Choose the Antigravity model that plans and reviews each Orchestrator turn";
pub(super) const PLAN_EFFORT_NAME: &str = "Plan reasoning effort";
pub(super) const PLAN_EFFORT_DESCRIPTION: &str =
    "Choose the reasoning effort for the Orchestrator's plan model";
pub(super) const EXEC_MODEL_NAME: &str = "Execution model";
pub(super) const EXEC_MODEL_DESCRIPTION: &str =
    "Choose the Antigravity model that carries out each Orchestrator plan";
pub(super) const EXEC_EFFORT_NAME: &str = "Execution reasoning effort";
pub(super) const EXEC_EFFORT_DESCRIPTION: &str =
    "Choose the reasoning effort for the Orchestrator's execution model";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct State {
    pub(super) plan_model: String,
    pub(super) execution_model: String,
}

impl State {
    pub(super) fn from_snapshot(
        snapshot: Option<&SessionSnapshot>,
    ) -> (Option<String>, Option<String>) {
        let read = |id: &str| {
            snapshot?
                .config_options
                .iter()
                .find(|option| option.id == id)
                .and_then(|option| match &option.current_value {
                    SessionConfigValue::String(value) if !value.is_empty() => Some(value.clone()),
                    _ => None,
                })
        };
        (read(PLAN_MODEL_OPTION), read(EXEC_MODEL_OPTION))
    }

    pub(super) fn resolve_distinct_enums(
        &self,
        status: &Value,
    ) -> Result<(String, String), String> {
        let plan_enum = resolve_model(status, &self.plan_model)?;
        let execution_enum = resolve_model(status, &self.execution_model)?;
        if plan_enum == execution_enum {
            return Err(
                "The Orchestrator cannot plan and carry out with the same model at the same effort"
                    .into(),
            );
        }
        Ok((plan_enum, execution_enum))
    }

    pub(super) fn quota_windows(&self, status: &Value) -> Vec<AgentQuotaWindow> {
        let mut seen = HashSet::new();
        let mut windows = Vec::new();
        for window in account::model_quota(status, &self.plan_model)
            .into_iter()
            .chain(account::model_quota(status, &self.execution_model))
        {
            if seen.insert(window.label.clone()) {
                windows.push(window);
            }
        }
        windows
    }

    pub(super) fn config_options(&self, status: &Value) -> Vec<SessionConfigOption> {
        let plan_enum = resolve_model(status, &self.plan_model).ok();
        let exec_enum = resolve_model(status, &self.execution_model).ok();
        let mut options = vec![model_option(
            status,
            PLAN_MODEL_OPTION,
            PLAN_MODEL_NAME,
            PLAN_MODEL_DESCRIPTION,
            &self.plan_model,
            exec_enum.as_deref(),
        )];
        options.extend(model_menu::effort_option_with_id(
            status,
            &self.plan_model,
            PLAN_EFFORT_OPTION,
            PLAN_EFFORT_NAME,
            PLAN_EFFORT_DESCRIPTION,
        ));
        options.push(model_option(
            status,
            EXEC_MODEL_OPTION,
            EXEC_MODEL_NAME,
            EXEC_MODEL_DESCRIPTION,
            &self.execution_model,
            plan_enum.as_deref(),
        ));
        options.extend(model_menu::effort_option_with_id(
            status,
            &self.execution_model,
            EXEC_EFFORT_OPTION,
            EXEC_EFFORT_NAME,
            EXEC_EFFORT_DESCRIPTION,
        ));
        options
    }
}

fn model_option(
    status: &Value,
    id: &str,
    name: &str,
    description: &str,
    current: &str,
    avoid_enum: Option<&str>,
) -> SessionConfigOption {
    SessionConfigOption {
        id: id.into(),
        name: name.into(),
        description: Some(description.into()),
        category: Some("model".into()),
        current_value: SessionConfigValue::String(current.into()),
        choices: model_menu::non_orchestrator_models(status, Some(current), avoid_enum)
            .into_iter()
            .map(|model| SessionConfigChoice {
                value: model.id,
                name: model.name.unwrap_or_default(),
                description: model.description,
            })
            .collect(),
        change_behavior: SessionConfigChangeBehavior::Live,
    }
}

pub(super) fn supports_custom(version: Option<&str>) -> bool {
    version
        .and_then(install::parse_version)
        .is_some_and(|parsed| parsed >= MIN_VERSION)
}

pub(super) fn is_hardcoded_label(label: &str) -> bool {
    label.starts_with("Orchestrator (") && label.ends_with(')')
}

pub(super) fn is_hardcoded_config(row: &Value) -> bool {
    row["label"].as_str().is_some_and(is_hardcoded_label)
}

pub(super) fn is_custom_name(label: &str) -> bool {
    label == MODEL_ID
}

pub(super) fn is_any_orchestrator_name(label: &str) -> bool {
    is_custom_name(label) || is_hardcoded_label(label)
}

pub(super) fn non_orchestrator_variants(status: &Value) -> Vec<AgentModel> {
    account::model_variants(status)
        .into_iter()
        .filter(|model| !is_hardcoded_label(&model.id))
        .collect()
}

pub(super) fn offered_non_orchestrator_label(status: &Value, wanted: &str) -> Option<String> {
    account::configs(status)
        .filter(|row| row["disabled"].as_bool() != Some(true) && !is_hardcoded_config(row))
        .find(|row| {
            row["label"].as_str() == Some(wanted) || row["modelId"].as_str() == Some(wanted)
        })
        .and_then(|row| row["label"].as_str())
        .map(str::to_owned)
}

pub(super) fn available(status: &Value) -> bool {
    let mut distinct = HashSet::new();
    for model in non_orchestrator_variants(status) {
        if let Ok(native) = resolve_model(status, &model.id) {
            distinct.insert(native);
            if distinct.len() >= 2 {
                return true;
            }
        }
    }
    false
}

pub(super) fn legacy_plan_hint(status: &Value, legacy_label: &str) -> Option<String> {
    let inner = legacy_label
        .strip_prefix("Orchestrator (")
        .and_then(|rest| rest.strip_suffix(')'))?
        .trim();
    if inner.is_empty() {
        return None;
    }
    let needle = inner.to_ascii_lowercase();
    non_orchestrator_variants(status)
        .into_iter()
        .find(|model| model.id.to_ascii_lowercase().contains(&needle))
        .map(|model| model.id)
}

pub(super) fn default_plan_model(status: &Value) -> Option<String> {
    account::default_model(status)
        .filter(|label| !is_hardcoded_label(label))
        .or_else(|| {
            non_orchestrator_variants(status)
                .into_iter()
                .map(|m| m.id)
                .next()
        })
}

pub(super) fn default_execution_model(status: &Value, plan_label: &str) -> Option<String> {
    let plan_enum = resolve_model(status, plan_label).ok();
    let plan_family = model_menu::variant(plan_label).map_or(plan_label, |(base, _)| base);
    let candidates: Vec<(String, String)> = non_orchestrator_variants(status)
        .into_iter()
        .filter_map(|model| {
            let native = resolve_model(status, &model.id).ok()?;
            (Some(native.as_str()) != plan_enum.as_deref()).then_some((model.id, native))
        })
        .collect();
    let different_family =
        |label: &str| model_menu::variant(label).map_or(label, |(base, _)| base) != plan_family;
    candidates
        .iter()
        .find(|(label, _)| different_family(label) && label.to_ascii_lowercase().contains("flash"))
        .or_else(|| candidates.iter().find(|(label, _)| different_family(label)))
        .or_else(|| candidates.first())
        .map(|(label, _)| label.clone())
}

pub(super) fn format_pair_label(plan_label: &str, execution_label: &str) -> String {
    format!("{MODEL_ID} ({plan_label} -> {execution_label})")
}

pub(super) fn cascade_config(plan_enum: &str, execution_enum: &str) -> Value {
    // `plannerConfig.conversational` shares `CascadePlannerConfig`'s
    // `planner_type_config` oneof with `declarative_mixin_config`, so keeping
    // `conversational` here would overwrite `defaultAgent.planExecute`.
    json!({
        "plannerConfig": {
            "planModel": plan_enum,
            "planExecuteConfig": {
                "executionModel": execution_enum,
            },
            "experiments": {
                "values": {
                    "enable-compact-slash-command": {
                        "boolValue": true
                    }
                }
            }
        },
        "checkpointConfig": {
            "enabled": true,
            "isSync": true
        }
    })
}

pub(super) fn apply_default_agent(custom_agent_spec: &mut Option<Value>) {
    let spec = custom_agent_spec.get_or_insert_with(|| json!({"builtinAgent": {}}));
    if !spec.get("builtinAgent").is_some_and(Value::is_object) {
        spec["builtinAgent"] = json!({});
    }
    spec["builtinAgent"]["defaultAgent"] = json!({
        "isInteractive": true,
        "surface": "AGENT_SURFACE_HUB",
        "planExecute": true,
    });
}

pub(super) async fn set_plan_execute_annotation(
    client: &Client,
    cascade_id: &str,
    enabled: bool,
) -> Result<(), String> {
    client
        .call(
            "UpdateConversationAnnotations",
            &json!({
                "cascadeId": cascade_id,
                "mergeAnnotations": true,
                "annotations": {
                    "planExecute": enabled,
                }
            }),
        )
        .await?;
    Ok(())
}

/// Resolves whether a user's `quota` reading should describe multiple models
/// when Orchestrator runs separate plan and execution pools.
pub(super) fn merge_quota_summary(
    summary: &Value,
    status: &Value,
    state: &State,
) -> Vec<AgentQuotaWindow> {
    let mut seen = HashSet::new();
    let mut windows = Vec::new();
    for window in quota_summary::model_windows(summary, &state.plan_model, Some(status))
        .into_iter()
        .chain(quota_summary::model_windows(
            summary,
            &state.execution_model,
            Some(status),
        ))
    {
        if seen.insert(window.label.clone()) {
            windows.push(window);
        }
    }
    windows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status_with_orchestrators() -> Value {
        json!({
            "userStatus": {
                "cascadeModelConfigData": {
                    "defaultOverrideModelConfig": {
                        "modelOrAlias": { "model": "MODEL_NEON_HIGH" }
                    },
                    "clientModelSorts": [{
                        "name": "Recommended",
                        "groups": [{
                            "modelLabels": [
                                "Gemini 4 Neon (High)",
                                "Gemini 4 Neon (Low)",
                                "Gemini 3.8 Flash (High)",
                                "Gemini 3.8 Flash (Low)",
                                "Orchestrator (Neon)",
                                "Orchestrator (Carbon)",
                                "Orchestrator (Argon)",
                                "GPT-OSS 120B (Medium)"
                            ]
                        }]
                    }],
                    "clientModelConfigs": [
                        { "label": "Gemini 4 Neon (High)", "modelOrAlias": { "model": "MODEL_NEON_HIGH" } },
                        { "label": "Gemini 4 Neon (Low)", "modelOrAlias": { "model": "MODEL_NEON_LOW" } },
                        { "label": "Gemini 3.8 Flash (High)", "modelOrAlias": { "model": "MODEL_FLASH_HIGH" } },
                        { "label": "Gemini 3.8 Flash (Low)", "modelOrAlias": { "model": "MODEL_FLASH_LOW" } },
                        { "label": "Orchestrator (Neon)", "modelOrAlias": { "model": "MODEL_ORCH_NEON" } },
                        { "label": "Orchestrator (Carbon)", "modelOrAlias": { "model": "MODEL_ORCH_CARBON" } },
                        { "label": "Orchestrator (Argon)", "modelOrAlias": { "model": "MODEL_ORCH_ARGON" } },
                        { "label": "GPT-OSS 120B (Medium)", "modelOrAlias": { "model": "MODEL_GPT_OSS" } }
                    ]
                }
            }
        })
    }

    #[test]
    fn version_gate_requires_2_34_0_or_newer() {
        assert!(!supports_custom(None));
        assert!(!supports_custom(Some("2.32.1")));
        assert!(!supports_custom(Some("2.33.0")));
        assert!(supports_custom(Some("2.34.0")));
        assert!(supports_custom(Some("2.35.1")));
    }

    #[test]
    fn defaults_pick_distinct_native_models_and_legacy_hints_map_cleanly() {
        let status = status_with_orchestrators();
        assert!(available(&status));
        assert_eq!(
            default_plan_model(&status).as_deref(),
            Some("Gemini 4 Neon (High)")
        );
        assert_eq!(
            default_execution_model(&status, "Gemini 4 Neon (High)").as_deref(),
            Some("Gemini 3.8 Flash (High)")
        );
        assert_eq!(
            default_execution_model(&status, "Gemini 3.8 Flash (High)").as_deref(),
            Some("Gemini 4 Neon (High)")
        );
        assert_eq!(
            legacy_plan_hint(&status, "Orchestrator (Neon)").as_deref(),
            Some("Gemini 4 Neon (High)")
        );
        assert_eq!(legacy_plan_hint(&status, "Orchestrator (Carbon)"), None);
    }

    #[test]
    fn same_native_enum_is_refused_and_different_tier_of_same_family_is_accepted() {
        let status = status_with_orchestrators();
        let equal = State {
            plan_model: "Gemini 3.8 Flash (High)".into(),
            execution_model: "Gemini 3.8 Flash (High)".into(),
        };
        assert!(equal.resolve_distinct_enums(&status).is_err());

        let distinct_tiers = State {
            plan_model: "Gemini 3.8 Flash (High)".into(),
            execution_model: "Gemini 3.8 Flash (Low)".into(),
        };
        assert_eq!(
            distinct_tiers.resolve_distinct_enums(&status).unwrap(),
            ("MODEL_FLASH_HIGH".into(), "MODEL_FLASH_LOW".into())
        );

        let options = distinct_tiers.config_options(&status);
        let exec_opt = options.iter().find(|o| o.id == EXEC_MODEL_OPTION).unwrap();
        let flash_choice = exec_opt
            .choices
            .iter()
            .find(|c| c.name == "Gemini 3.8 Flash")
            .unwrap();
        assert_eq!(flash_choice.value, "Gemini 3.8 Flash (Low)");
    }

    #[test]
    fn turn_config_omits_conversational_and_merges_with_mcp() {
        let config = cascade_config("MODEL_NEON_HIGH", "MODEL_FLASH_LOW");
        assert!(config.pointer("/plannerConfig/conversational").is_none());
        assert_eq!(config["plannerConfig"]["planModel"], "MODEL_NEON_HIGH");
        assert_eq!(
            config["plannerConfig"]["planExecuteConfig"]["executionModel"],
            "MODEL_FLASH_LOW"
        );

        let mut custom_spec = None;
        apply_default_agent(&mut custom_spec);
        let spec = custom_spec.as_mut().unwrap();
        spec["builtinAgent"]["customizationDiscovery"]["mcp"] = json!({
            "inheritUser": true,
            "servers": [{"serverName": "synchord_team-123"}]
        });
        assert_eq!(spec["builtinAgent"]["defaultAgent"]["planExecute"], true);
        assert_eq!(
            spec["builtinAgent"]["customizationDiscovery"]["mcp"]["servers"][0]["serverName"],
            "synchord_team-123"
        );
    }
}
