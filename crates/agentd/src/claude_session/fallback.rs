//! The fallback model of one Claude Code conversation (2.1.329's
//! `--fallback-model` and `fallbackModel` setting: "Models to fall back to
//! when the main model is busy or unavailable"). Measured with the real CLI,
//! a loopback model and no account (an internal review): in `-p` stream-json the
//! flag layer's `fallbackModel` works as the argument does. After repeated
//! 529s (three requests) that turn goes to the fallback, says so in a
//! `system`/`model_fallback` frame ("Switched to Sonnet 5.5 due to high
//! demand for Opus 5.5"), and the next turn tries the main model again. A
//! fallback the same as the conversation's model is taken and does nothing.
//! Claude Code reads it once, at start: `apply_flag_settings` and a model
//! change leave the one it started with. So the conversation keeps the
//! choice among its options, the process starts with it, and a change made
//! in the conversation starts the process again on the same conversation
//! before the next message.
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use serde_json::Value;
use synchord_protocol::{
    NoticeLevel, SessionConfigChangeBehavior, SessionConfigChoice, SessionConfigOption,
    SessionConfigValue, SessionEventKind, SessionId, SessionSnapshot,
};

use crate::model_catalog::{ClaudeModel, claude_menu};

pub(super) const OPTION_ID: &str = "fallback_model";
pub(super) const DEFAULT: &str = "default";
/// The flag-layer key Claude Code reads at start.
pub(super) const SETTING: &str = "fallbackModel";

/// The fallback a reopened conversation had chosen; none for Claude Code's own.
pub(super) fn saved(snapshot: Option<&SessionSnapshot>) -> Option<String> {
    snapshot?
        .config_options
        .iter()
        .find(|option| option.id == OPTION_ID)
        .and_then(|option| match &option.current_value {
            SessionConfigValue::String(value) if value != DEFAULT && valid(value) => {
                Some(value.clone())
            }
            _ => None,
        })
}

/// Conversations starting again before their first message, by native id.
/// Claude Code writes a transcript only with the first message, so there is
/// nothing to `--resume` yet: the restart starts it under the same id. Held
/// from the decision to the relaunch, in this service alone.
static UNWRITTEN: LazyLock<Mutex<HashMap<SessionId, String>>> = LazyLock::new(Mutex::default);

/// Whether this launch is the restart of a conversation Claude Code has not
/// written yet; asked once.
pub(super) fn restarts_unwritten(id: &SessionId, native_id: &str) -> bool {
    let noted = UNWRITTEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(id);
    noted.as_deref() == Some(native_id)
        && crate::native_history::claude::transcript_path(native_id).is_none()
}

/// A model name Claude Code's flag layer can carry: no separator, no flag.
fn valid(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.starts_with(|c: char| c.is_ascii_alphanumeric())
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '[' | ']'))
}

/// The flag layer's value for a fallback.
pub(super) fn setting(model: &str) -> Value {
    serde_json::json!([model])
}

/// The model an id names, as Claude Code resolves it.
fn resolved<'a>(models: &'a [ClaudeModel], id: &'a str) -> &'a str {
    models
        .iter()
        .find(|model| model.id == id || model.aliases.iter().any(|alias| alias == id))
        .map_or(id, ClaudeModel::resolved)
}

/// The fallback Claude Code acts on beside this model: none when they are the same.
pub(super) fn in_effect<'a>(
    models: &[ClaudeModel],
    model: &str,
    fallback: Option<&'a str>,
) -> Option<&'a str> {
    fallback.filter(|fallback| resolved(models, fallback) != resolved(models, model))
}

/// The fallbacks offered beside this model: the model menu's other models.
/// A model the menu names only as Claude Code's default is offered by the id
/// it resolves to, as `default` is this option's own.
fn offered(models: &[ClaudeModel], model: &str) -> Vec<ClaudeModel> {
    let current = resolved(models, model).to_owned();
    claude_menu(models, None)
        .into_iter()
        .filter(|row| row.resolved() != current)
        .map(|mut row| {
            if row.id == DEFAULT {
                row.id = row.resolved().to_owned();
            }
            row
        })
        .collect()
}

pub(super) fn option(
    models: &[ClaudeModel],
    model: &str,
    current: Option<&str>,
) -> Option<SessionConfigOption> {
    let rows = offered(models, model);
    if rows.is_empty() {
        return None;
    }
    let mut choices = vec![SessionConfigChoice {
        value: DEFAULT.to_owned(),
        name: "Default".to_owned(),
        description: Some(
            "Claude Code's own: the fallback model of its settings, if any".to_owned(),
        ),
    }];
    choices.extend(rows.into_iter().map(|row| SessionConfigChoice {
        value: row.id,
        name: row.name,
        description: row.description,
    }));
    Some(SessionConfigOption {
        id: OPTION_ID.to_owned(),
        name: "Fallback model".to_owned(),
        description: Some(
            "When this conversation's model is overloaded or unavailable, Claude Code answers that turn with this one and tries the conversation's model again with the next message. A change restarts Claude Code before the next message.".to_owned(),
        ),
        category: Some("model".to_owned()),
        current_value: SessionConfigValue::String(current.unwrap_or(DEFAULT).to_owned()),
        choices,
        change_behavior: SessionConfigChangeBehavior::Live,
    })
}

/// Claude Code's word that this turn went to the fallback, for the record.
pub(super) fn switched(frame: &Value) -> Option<SessionEventKind> {
    if frame.get("subtype").and_then(Value::as_str) != Some("model_fallback") {
        return None;
    }
    let text = frame
        .get("content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            let from = frame.get("original_model").and_then(Value::as_str)?;
            let to = frame.get("fallback_model").and_then(Value::as_str)?;
            Some(format!("Switched to {to} from {from}"))
        })?;
    Some(SessionEventKind::Notice {
        level: NoticeLevel::Warning,
        text,
    })
}

impl super::ClaudeSession {
    /// This conversation's fallback: kept now, in effect once Claude Code
    /// starts again, which it does before the next message.
    pub(super) async fn set_fallback(
        &self,
        value: String,
    ) -> Result<Vec<SessionConfigOption>, Box<dyn std::error::Error + Send + Sync>> {
        let chosen = if value == DEFAULT {
            None
        } else {
            let models = self.models.lock().await.clone();
            let model = self.model.lock().await.clone();
            if !offered(&models, &model).iter().any(|row| row.id == value) {
                return Err(if resolved(&models, &value) == resolved(&models, &model) {
                    "Claude Code does not fall back to the conversation's own model; choose another one.".to_owned()
                } else {
                    format!("Claude Code does not offer {value} as a fallback model here.")
                }
                .into());
            }
            Some(value)
        };
        // The flag layer keeps it beside the other choices; Claude Code reads it at start.
        let patch = chosen.as_deref().map_or_else(
            || serde_json::json!({}),
            |model| serde_json::json!({SETTING: setting(model)}),
        );
        let remove: &[&str] = if chosen.is_none() { &[SETTING] } else { &[] };
        self.apply_flag_patch(patch, remove)
            .await
            .map_err(|error| format!("Claude Code fallback model change failed: {error}"))?;
        *self.fallback.lock().await = chosen;
        Ok(self.publish_options().await?)
    }

    /// After a start or a model change: a fallback that is the conversation's
    /// model, or one Claude Code does not list, goes back to Claude Code's own.
    pub(super) async fn confirm_fallback(&self) {
        let models = self.models.lock().await.clone();
        let model = self.model.lock().await.clone();
        let mut fallback = self.fallback.lock().await;
        if fallback
            .as_deref()
            .is_some_and(|chosen| !offered(&models, &model).iter().any(|row| row.id == chosen))
        {
            *fallback = None;
            drop(fallback);
            let _ = self
                .apply_flag_patch(serde_json::json!({}), &[SETTING])
                .await;
        }
    }

    /// Whether Claude Code acts on another fallback than the one chosen,
    /// which only a new process changes. Before the first message the
    /// restart is noted as one with nothing to resume.
    pub(crate) async fn restarts_for_fallback(&self) -> bool {
        let models = self.models.lock().await.clone();
        let model = self.model.lock().await.clone();
        let chosen = self.fallback.lock().await.clone();
        let restarts = in_effect(&models, &model, self.fallback_started.as_deref())
            != in_effect(&models, &model, chosen.as_deref());
        if restarts
            && self.snapshot.lock().await.turns.is_empty()
            && crate::native_history::claude::transcript_path(&self.native_session_id).is_none()
        {
            let id = self.id().await;
            UNWRITTEN
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(id, self.native_session_id.to_string());
        }
        restarts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn models() -> Vec<ClaudeModel> {
        crate::model_catalog::claude_models(&json!({"models": [
            {"value": "default", "resolvedModel": "claude-opus-5-5", "displayName": "Default (recommended)"},
            {"value": "opus", "resolvedModel": "claude-opus-5-5", "displayName": "Opus"},
            {"value": "sonnet", "resolvedModel": "claude-sonnet-5-5", "displayName": "Sonnet"},
            {"value": "haiku", "resolvedModel": "claude-haiku-5-5", "displayName": "Haiku"},
        ]}))
    }

    #[test]
    fn the_fallbacks_are_the_menus_other_models() {
        let option = option(&models(), "default", Some("sonnet")).unwrap();
        let values: Vec<_> = option.choices.iter().map(|c| c.value.as_str()).collect();
        assert_eq!(values, ["default", "sonnet", "haiku"]);
        assert_eq!(
            option.current_value,
            SessionConfigValue::String("sonnet".into())
        );
        let values: Vec<_> = option_values(&models(), "claude-sonnet-5-5");
        assert_eq!(values, ["default", "opus", "haiku"]);
    }

    fn option_values(models: &[ClaudeModel], model: &str) -> Vec<String> {
        option(models, model, None)
            .unwrap()
            .choices
            .into_iter()
            .map(|c| c.value)
            .collect()
    }

    #[test]
    fn the_same_model_is_no_fallback() {
        let models = models();
        assert_eq!(in_effect(&models, "default", Some("opus")), None);
        assert_eq!(in_effect(&models, "opus", Some("sonnet")), Some("sonnet"));
        assert_eq!(in_effect(&models, "opus", None), None);
    }

    #[test]
    fn a_saved_fallback_is_a_model_name() {
        let saved_with = |value: &str| {
            let mut snapshot: SessionSnapshot = serde_json::from_value(json!({
                "sessionId": "fallback-session", "workspaceRoot": "fallback-root",
                // An absolute path on either platform: `/fallback` is not one on Windows.
                "workspacePath": (if cfg!(windows) { "C:\\fallback" } else { "/fallback" }),
                "transport": "native",
                "seq": 0, "runtime": "ready", "configOptions": [], "commands": [], "turns": [],
            }))
            .expect("a minimal snapshot");
            snapshot.config_options = vec![option(&models(), "opus", Some(value)).unwrap()];
            saved(Some(&snapshot))
        };
        assert_eq!(saved_with("sonnet").as_deref(), Some("sonnet"));
        assert_eq!(saved_with("default"), None);
        assert_eq!(saved_with("--x"), None);
        assert_eq!(saved_with("a,b"), None);
    }

    #[test]
    fn claude_codes_switch_is_recorded_in_its_words() {
        let frame = json!({"type": "system", "subtype": "model_fallback", "trigger": "overloaded",
            "original_model": "claude-opus-5-5", "fallback_model": "claude-sonnet-5-5",
            "content": "Switched to Sonnet 5.5 due to high demand for Opus 5.5"});
        assert_eq!(
            switched(&frame),
            Some(SessionEventKind::Notice {
                level: NoticeLevel::Warning,
                text: "Switched to Sonnet 5.5 due to high demand for Opus 5.5".into(),
            })
        );
        assert!(switched(&json!({"subtype": "api_retry"})).is_none());
    }
}
