//! Advisor for one Claude Code conversation (2.1.329's `/advisor`: "Let
//! Claude consult a stronger model at key moments"). Claude Code's flag
//! layer takes `advisorModel` for this process alone, so no settings file is
//! written; the conversation keeps the choice among its options, and a
//! reopen starts with it. Claude Code applies an advisor only when it is at
//! least as strong as the conversation's model (measured with no model call: `applied.advisor` stayed empty for Sonnet beside Opus), so a
//! choice it does not apply is refused with that reason and the last one
//! kept, and one a model change leaves without effect is switched off.
use serde_json::Value;
use synchord_protocol::{
    SessionConfigChangeBehavior, SessionConfigChoice, SessionConfigOption, SessionConfigValue,
    SessionSnapshot,
};

use crate::model_catalog::ClaudeModel;

pub(super) const OPTION_ID: &str = "advisor";
pub(super) const OFF: &str = "off";
/// The flag-layer key Claude Code reads.
pub(super) const SETTING: &str = "advisorModel";

/// The advisors Claude Code offers here: `/advisor`'s argument hint
/// (`[fable|opus|sonnet|off]`), which follows the account. None when the
/// command is not listed (an older CLI, or no advisor for this account).
pub(super) fn offered(initialized: &Value) -> Vec<String> {
    initialized["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|command| {
            command["name"]
                .as_str()
                .map(|name| name.trim_start_matches('/'))
                == Some("advisor")
        })
        .and_then(|command| {
            command["argumentHint"]
                .as_str()
                .or_else(|| command["argument_hint"].as_str())
        })
        .map(|hint| {
            hint.trim_matches(|c| c == '[' || c == ']')
                .split('|')
                .map(str::trim)
                .filter(|alias| {
                    *alias != OFF
                        && alias.starts_with(|c: char| c.is_ascii_alphanumeric())
                        && alias
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
                })
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The advisor a reopened conversation had chosen; none for off.
pub(super) fn saved(snapshot: Option<&SessionSnapshot>) -> Option<String> {
    snapshot?
        .config_options
        .iter()
        .find(|option| option.id == OPTION_ID)
        .and_then(|option| match &option.current_value {
            SessionConfigValue::String(value) if value != OFF && !value.is_empty() => {
                Some(value.clone())
            }
            _ => None,
        })
}

/// Whether Claude Code applied an advisor: `get_settings`'s `applied.advisor`.
pub(super) fn applied(settings: &Value) -> bool {
    settings
        .pointer("/applied/advisor")
        .and_then(Value::as_str)
        .is_some_and(|model| !model.is_empty())
}

/// The model an alias names in Claude Code's catalog, for its name and what it is.
fn model_for<'a>(models: &'a [ClaudeModel], alias: &str) -> Option<&'a ClaudeModel> {
    models
        .iter()
        .find(|model| model.id == alias || model.aliases.iter().any(|known| known == alias))
        .or_else(|| models.iter().find(|model| model.id.contains(alias)))
}

/// A choice's name, as the model menu names the model.
pub(super) fn name(models: &[ClaudeModel], alias: &str) -> String {
    model_for(models, alias).map_or_else(|| alias.to_owned(), |model| model.name.clone())
}

pub(super) fn option(
    offered: &[String],
    models: &[ClaudeModel],
    current: Option<&str>,
) -> SessionConfigOption {
    let mut choices = vec![SessionConfigChoice {
        value: OFF.to_owned(),
        name: "Off".to_owned(),
        description: None,
    }];
    choices.extend(offered.iter().map(|alias| {
        let model = model_for(models, alias);
        SessionConfigChoice {
            value: alias.clone(),
            name: model.map_or_else(|| alias.clone(), |model| model.name.clone()),
            description: model.and_then(|model| model.description.clone()),
        }
    }));
    SessionConfigOption {
        id: OPTION_ID.to_owned(),
        name: "Advisor".to_owned(),
        description: Some(
            "Lets Claude consult a stronger model at key moments, in this conversation. Claude Code applies an advisor at least as strong as the conversation's model."
                .to_owned(),
        ),
        category: Some("model".to_owned()),
        current_value: SessionConfigValue::String(current.unwrap_or(OFF).to_owned()),
        choices,
        change_behavior: SessionConfigChangeBehavior::Live,
    }
}

/// Why Claude Code left a chosen advisor without effect.
pub(super) fn not_applied(name: &str) -> String {
    format!(
        "Claude Code applies an advisor only when it is at least as strong as this conversation's model, so {name} is not in effect. The advisor stays as it was."
    )
}

impl super::ClaudeSession {
    /// This conversation's advisor, kept only once Claude Code applies it.
    pub(super) async fn set_advisor(
        &self,
        value: String,
    ) -> Result<Vec<SessionConfigOption>, Box<dyn std::error::Error + Send + Sync>> {
        if value == OFF {
            self.apply_flag_patch(serde_json::json!({}), &[SETTING])
                .await
                .map_err(|error| format!("Claude Code advisor change failed: {error}"))?;
            *self.advisor.lock().await = None;
            return Ok(self.publish_options().await?);
        }
        if !self.advisors.lock().await.contains(&value) {
            return Err(format!("Claude Code does not offer the advisor {value} here.").into());
        }
        let previous = self.advisor.lock().await.clone();
        self.apply_flag_patch(serde_json::json!({"advisorModel": value}), &[])
            .await
            .map_err(|error| format!("Claude Code advisor change failed: {error}"))?;
        let read = self
            .call_control(serde_json::json!({"subtype":"get_settings"}))
            .await;
        if !read.as_ref().is_ok_and(applied) {
            let _ = match &previous {
                Some(previous) => {
                    self.apply_flag_patch(serde_json::json!({"advisorModel": previous}), &[])
                        .await
                }
                None => {
                    self.apply_flag_patch(serde_json::json!({}), &[SETTING])
                        .await
                }
            };
            let models = self.models.lock().await.clone();
            return Err(not_applied(&name(&models, &value)).into());
        }
        *self.advisor.lock().await = Some(value);
        Ok(self.publish_options().await?)
    }

    /// After a start or a model change: an advisor Claude Code no longer
    /// applies, or a window the model cannot hold, goes back to Claude Code's own.
    pub(super) async fn confirm_advisor_and_window(&self) {
        let model = self.model.lock().await.clone();
        let mut remove = Vec::new();
        let window = *self.compact_window.lock().await;
        if window.is_some_and(|window| !super::autocompact::fits(&model, window)) {
            *self.compact_window.lock().await = None;
            remove.push(super::autocompact::SETTING);
        }
        if self.advisor.lock().await.is_some() {
            let read = self
                .call_control(serde_json::json!({"subtype":"get_settings"}))
                .await;
            if !read.as_ref().is_ok_and(applied) {
                *self.advisor.lock().await = None;
                remove.push(SETTING);
            }
        }
        if !remove.is_empty() {
            let _ = self.apply_flag_patch(serde_json::json!({}), &remove).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_advisors_are_the_ones_claude_code_lists_for_this_account() {
        let initialized = json!({"commands": [
            {"name": "model", "argumentHint": "<model>"},
            {"name": "advisor", "argumentHint": "[fable|opus|sonnet|off]"},
        ]});
        assert_eq!(offered(&initialized), ["fable", "opus", "sonnet"]);
        assert!(offered(&json!({"commands": [{"name": "model"}]})).is_empty());
        assert!(
            offered(&json!({"commands": [{"name": "advisor", "argumentHint": "[--x|$(rm)|off]"}]}))
                .is_empty()
        );
    }

    #[test]
    fn claude_code_says_whether_it_applied_one() {
        assert!(applied(&json!({"applied": {"advisor": "claude-opus-5-5"}})));
        assert!(!applied(&json!({"applied": {"advisor": null}})));
        assert!(!applied(&json!({"applied": {}})));
    }
}
