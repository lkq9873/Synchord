//! Shared menu policy for native catalogs. Selection identities stay native;
//! hiding an alias in a menu never removes it from an existing conversation.
use std::cmp::Ordering;
use std::collections::HashSet;

use serde_json::Value;

pub(crate) fn codex_rows(value: &Value) -> Vec<&Value> {
    let mut seen = HashSet::new();
    value["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["hidden"].as_bool() != Some(true))
        .filter(|row| {
            row["model"]
                .as_str()
                .filter(|id| !id.is_empty())
                .is_some_and(|id| seen.insert(id))
        })
        .collect()
}

pub(crate) fn codex_default(value: &Value) -> Option<&str> {
    let rows = codex_rows(value);
    rows.iter()
        .find(|row| row["isDefault"].as_bool() == Some(true))
        .or_else(|| rows.first())
        .and_then(|row| row["model"].as_str())
}

#[derive(Clone, Debug)]
pub(crate) struct ClaudeModel {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub efforts: Vec<String>,
    pub aliases: Vec<String>,
    resolved: String,
    disabled: bool,
}

impl ClaudeModel {
    /// The model Claude Code resolves this row to (`resolvedModel`).
    pub(crate) fn resolved(&self) -> &str {
        &self.resolved
    }
}

pub(crate) fn claude_models(value: &Value) -> Vec<ClaudeModel> {
    let mut seen = HashSet::new();
    value["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = row.get("value").or_else(|| row.get("model"))?.as_str()?;
            if id.is_empty() || !seen.insert(id) {
                return None;
            }
            Some(ClaudeModel {
                id: id.to_owned(),
                aliases: Vec::new(),
                name: row["displayName"].as_str().unwrap_or(id).to_owned(),
                description: row["description"]
                    .as_str()
                    .filter(|text| !text.trim().is_empty())
                    .map(str::to_owned),
                efforts: crate::claude_session::with_ultracode(
                    row.get("supportedEffortLevels")
                        .or_else(|| row.get("supported_effort_levels"))
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect(),
                ),
                resolved: row["resolvedModel"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .unwrap_or(id)
                    .to_owned(),
                disabled: row["disabled"].as_bool() == Some(true),
            })
        })
        .collect()
}

/// Resolve a native applied id without assuming the menu's `default` alias
/// follows a custom agent. Preserve an explicit alias when it still matches.
pub(crate) fn claude_alias_for_reported(
    models: &[ClaudeModel],
    preferred: &str,
    actual: &str,
) -> Option<String> {
    models
        .iter()
        .filter(|row| !row.disabled && (row.resolved == actual || row.id == actual))
        .min_by_key(|row| (row.id != preferred, row.id == "default"))
        .map(|row| row.id.clone())
}

/// One row per resolved model, in vendor order. An already-selected alias
/// keeps its value, including `default`, without a persistent-id migration.
pub(crate) fn claude_menu(models: &[ClaudeModel], current: Option<&str>) -> Vec<ClaudeModel> {
    let mut seen = HashSet::new();
    models
        .iter()
        .filter(|model| !model.disabled || current == Some(model.id.as_str()))
        .filter(|model| seen.insert(model.resolved.as_str()))
        .map(|first| {
            let group = || {
                models
                    .iter()
                    .filter(|model| model.resolved == first.resolved)
            };
            let named = group()
                .find(|model| !model.disabled && model.id != "default")
                .unwrap_or(first);
            let selected = group()
                .find(|model| current == Some(model.id.as_str()))
                .unwrap_or(named);
            let mut row = selected.clone();
            row.aliases = group()
                .filter(|model| !model.disabled && model.id != row.id)
                .map(|model| model.id.clone())
                .collect();
            if row.id == "default" && named.id != "default" {
                row.name = named.name.clone();
            }
            row
        })
        .collect()
}

/// A deterministic fallback when a catalog has no vendor sort: compare
/// numeric generations, then effort and name. Never infer capabilities.
pub(crate) fn newest_first(left: &str, right: &str) -> Ordering {
    let numbers = |text: &str| {
        text.split(|c: char| !c.is_ascii_digit())
            .filter_map(|word| word.parse::<u64>().ok())
            .collect::<Vec<_>>()
    };
    let strength = |text: &str| {
        let text = text.to_ascii_lowercase();
        if text.contains("(high)") {
            3
        } else if text.contains("(medium)") {
            2
        } else if text.contains("(low)") {
            1
        } else {
            0
        }
    };
    numbers(right)
        .cmp(&numbers(left))
        .then_with(|| strength(right).cmp(&strength(left)))
        .then_with(|| left.cmp(right))
}

pub(crate) fn muse_name(id: &str, reported: Option<&str>) -> Option<String> {
    if let Some(name) = reported.filter(|name| !name.trim().is_empty() && *name != id) {
        return Some(name.to_owned());
    }
    // `muse-<family>-<version>[-contributor]`: Spark, and Wonder from
    // 2026-10-12, are labelled with their own ids.
    if let Some((family, version)) = id
        .strip_prefix("muse-")
        .and_then(|rest| rest.split_once('-'))
    {
        let (version, contributor) = version
            .strip_suffix("-contributor")
            .map_or((version, false), |version| (version, true));
        let mut letters = family.chars();
        if let Some(first) = letters.next()
            && family.chars().all(|c| c.is_ascii_lowercase())
            && !version.is_empty()
            && version.chars().all(|c| c.is_ascii_digit() || c == '.')
        {
            return Some(format!(
                "Muse {}{} {version}{}",
                first.to_ascii_uppercase(),
                letters.as_str(),
                if contributor { " (Contributor)" } else { "" }
            ));
        }
    }
    reported.map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn muse_models_are_named_by_family_and_version() {
        assert_eq!(
            muse_name("muse-wonder-1.0", Some("muse-wonder-1.0")).as_deref(),
            Some("Muse Wonder 1.0")
        );
        assert_eq!(
            muse_name("muse-spark-1.3-contributor", None).as_deref(),
            Some("Muse Spark 1.3 (Contributor)")
        );
        // Muse's own label wins when it is more than the id.
        assert_eq!(
            muse_name("muse-wonder-1.0", Some("Wonder")).as_deref(),
            Some("Wonder")
        );
        // Anything else keeps the label it came with, or none.
        assert_eq!(muse_name("muse-wonder-next", None), None);
        assert_eq!(muse_name("gpt-6", Some("GPT-6")).as_deref(), Some("GPT-6"));
    }

    #[test]
    fn codex_order_does_not_choose_the_default() {
        let value = json!({"data":[
            {"model":"gpt-6-astra"},
            {"model":"gpt-6-sol", "isDefault":true},
            {"model":"hidden", "hidden":true, "isDefault":true},
            {"model":"gpt-6-astra"}
        ]});
        assert_eq!(
            codex_rows(&value)
                .iter()
                .map(|row| row["model"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["gpt-6-astra", "gpt-6-sol"]
        );
        assert_eq!(codex_default(&value), Some("gpt-6-sol"));
    }

    #[test]
    fn claude_aliases_share_a_row_but_keep_the_selected_identity() {
        let models = claude_models(&json!({"models":[
            {"value":"default", "resolvedModel":"opus-v", "displayName":"Default"},
            {"value":"opus", "resolvedModel":"opus-v", "displayName":"Opus 5.5"},
            {"value":"old-opus", "resolvedModel":"opus-old", "description":"same description"},
            {"value":"new-haiku", "disabled":true, "description":"Update Claude Code"}
        ]}));
        let menu = claude_menu(&models, None);
        assert_eq!(
            menu.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            ["opus", "old-opus"]
        );
        let menu = claude_menu(&models, Some("default"));
        assert_eq!(menu[0].id, "default");
        assert_eq!(menu[0].name, "Opus 5.5");
        assert!(models.iter().any(|row| row.id == "new-haiku"));
    }
}
