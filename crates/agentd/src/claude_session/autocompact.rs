//! How full one Claude Code conversation's context gets before it is
//! summarized (2.1.329's `/autocompact [auto|<tokens>]` and the
//! `autoCompactWindow` setting, at least 100000 tokens). Claude Code's flag
//! layer takes it for this process alone, so no settings file is written; the
//! conversation keeps the choice among its options, and a reopen starts with
//! it. Left to Claude Code, a 1M-window model compacts at its 200K boundary
//! (its context reading's own words), so a larger window is offered only on
//! such a model, and a window the conversation's model cannot hold goes back
//! to Claude Code's own when the model changes.
use serde_json::Value;
use synchord_protocol::{
    SessionConfigChangeBehavior, SessionConfigChoice, SessionConfigOption, SessionConfigValue,
    SessionSnapshot,
};

pub(super) const OPTION_ID: &str = "auto_compact_window";
pub(super) const DEFAULT: &str = "default";
/// The flag-layer key Claude Code reads.
pub(super) const SETTING: &str = "autoCompactWindow";
const SIZES: [u64; 5] = [100_000, 200_000, 400_000, 600_000, 800_000];

/// Whether Claude Code offers the window here: `/autocompact` is listed.
pub(super) fn offered(initialized: &Value) -> bool {
    initialized["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|command| {
            command["name"]
                .as_str()
                .map(|name| name.trim_start_matches('/'))
                == Some("autocompact")
        })
}

/// The model's context, as Claude Code names a 1M model (`[1m]`).
fn holds(model: &str) -> u64 {
    if model.contains("[1m]") {
        1_000_000
    } else {
        200_000
    }
}

/// Whether the conversation's model can hold this window.
pub(super) fn fits(model: &str, window: u64) -> bool {
    window <= holds(model)
}

/// A choice's value as a window: none for Claude Code's own.
pub(super) fn parse(value: &str) -> Result<Option<u64>, String> {
    if value == DEFAULT {
        return Ok(None);
    }
    value
        .parse::<u64>()
        .ok()
        .filter(|window| SIZES.contains(window))
        .map(Some)
        .ok_or_else(|| {
            format!("Claude Code's auto-compact window is one of the offered sizes, not {value}.")
        })
}

/// The window a reopened conversation had chosen; none for Claude Code's own.
pub(super) fn saved(snapshot: Option<&SessionSnapshot>) -> Option<u64> {
    snapshot?
        .config_options
        .iter()
        .find(|option| option.id == OPTION_ID)
        .and_then(|option| match &option.current_value {
            SessionConfigValue::String(value) => parse(value).ok().flatten(),
            _ => None,
        })
}

/// The window Claude Code has in effect from its flag layer, as `get_settings` reads it back.
pub(super) fn effective(settings: &Value) -> Option<u64> {
    settings
        .pointer("/effective/autoCompactWindow")
        .and_then(Value::as_u64)
}

pub(super) fn size_name(window: u64) -> String {
    format!("{}k", window / 1000)
}

pub(super) fn option(model: &str, current: Option<u64>) -> SessionConfigOption {
    let mut choices = vec![SessionConfigChoice {
        value: DEFAULT.to_owned(),
        name: "Default".to_owned(),
        description: Some(
            "Claude Code's own: its settings, or the window it tunes for the model".to_owned(),
        ),
    }];
    choices.extend(
        SIZES
            .into_iter()
            .filter(|window| fits(model, *window))
            .map(|window| SessionConfigChoice {
                value: window.to_string(),
                name: size_name(window),
                description: None,
            }),
    );
    SessionConfigOption {
        id: OPTION_ID.to_owned(),
        name: "Auto-compact".to_owned(),
        description: Some(
            "How full this conversation's context gets before Claude Code summarizes it, in tokens.".to_owned(),
        ),
        category: Some("model".to_owned()),
        current_value: SessionConfigValue::String(current.map_or_else(|| DEFAULT.to_owned(), |window| window.to_string())),
        choices,
        change_behavior: SessionConfigChangeBehavior::Live,
    }
}

impl super::ClaudeSession {
    /// This conversation's window, kept only once Claude Code reads it back.
    pub(super) async fn set_compact_window(
        &self,
        value: String,
    ) -> Result<Vec<SessionConfigOption>, Box<dyn std::error::Error + Send + Sync>> {
        let window = parse(&value)?;
        let model = self.model.lock().await.clone();
        if let Some(window) = window
            && !fits(&model, window)
        {
            return Err(format!(
                "{model} holds less than {}; choose a smaller window.",
                size_name(window)
            )
            .into());
        }
        let previous = *self.compact_window.lock().await;
        match window {
            Some(window) => {
                self.apply_flag_patch(serde_json::json!({"autoCompactWindow": window}), &[])
                    .await
            }
            None => {
                self.apply_flag_patch(serde_json::json!({}), &[SETTING])
                    .await
            }
        }
        .map_err(|error| format!("Claude Code auto-compact change failed: {error}"))?;
        if let Some(window) = window {
            let read = self
                .call_control(serde_json::json!({"subtype":"get_settings"}))
                .await;
            if read.as_ref().ok().and_then(effective) != Some(window) {
                let _ = match previous {
                    Some(previous) => {
                        self.apply_flag_patch(
                            serde_json::json!({"autoCompactWindow": previous}),
                            &[],
                        )
                        .await
                    }
                    None => {
                        self.apply_flag_patch(serde_json::json!({}), &[SETTING])
                            .await
                    }
                };
                return Err(
                    "Claude Code did not take the auto-compact window; it stays as it was.".into(),
                );
            }
        }
        *self.compact_window.lock().await = window;
        Ok(self.publish_options().await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_larger_window_only_on_a_model_that_holds_it() {
        let values = |model: &str| -> Vec<String> {
            option(model, None)
                .choices
                .into_iter()
                .map(|choice| choice.value)
                .collect()
        };
        assert_eq!(values("opus"), ["default", "100000", "200000"]);
        assert_eq!(
            values("claude-fable-5-2[1m]"),
            ["default", "100000", "200000", "400000", "600000", "800000"]
        );
        assert!(fits("claude-fable-5-2[1m]", 800_000) && !fits("opus", 400_000));
    }

    #[test]
    fn only_the_offered_sizes_are_taken() {
        assert_eq!(parse("default").unwrap(), None);
        assert_eq!(parse("400000").unwrap(), Some(400_000));
        assert!(parse("50000").is_err() && parse("123456").is_err() && parse("auto").is_err());
        assert!(offered(&json!({"commands": [{"name": "autocompact"}]})));
        assert!(!offered(&json!({"commands": []})));
        assert_eq!(
            effective(&json!({"effective": {"autoCompactWindow": 500000}})),
            Some(500_000)
        );
    }
}
