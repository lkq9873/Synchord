//! What Codex says about a conversation besides its reply and its tools, as
//! notices. Codex 0.160.0's app-server sends warnings (`warning`,
//! `configWarning`, `deprecationNotice`), a model it switched a turn to
//! (`model/rerouted`), extra safety checks (`model/verification`,
//! `model/safetyBuffering/updated`), a provider's sign-in recovery
//! (`modelProvider/authRecovery*`), a compacted context (the
//! `contextCompaction` item) and hooks that blocked, failed or said something
//! (`hook/completed`). Each was journaled as an unknown event and shown nowhere.
//! Codex's terminal shows them as history lines; the words below are its own
//! where it has some.
//!
//! A warning that names no thread reaches every conversation the app-server
//! serves, often before any turn: it waits for the conversation's next turn
//! (`crate::notice_queue`).
use serde_json::Value;
use synchord_protocol::{NoticeLevel, SessionEventKind};

use super::{CodexSession, current_turn_id};

/// Codex's terminal's words for a conversation flagged for cybersecurity risk.
pub(super) const CYBER_VERIFICATION: &str = "Your conversations have multiple flags for possible cybersecurity risk. Responses may take longer because extra safety checks are on. To get authorized for security work, join the Trusted Access for Cyber program: https://chatgpt.com/cyber";

pub(super) const SAFETY_BUFFERING: &str =
    "Codex is giving this request a little extra thought; the answer may take longer.";

pub(super) const COMPACTED: &str = "Context compacted";

fn text<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

/// A notification as the notice it is, or none.
pub(super) fn notice(method: &str, params: &Value) -> Option<(NoticeLevel, String)> {
    match method {
        "warning" => Some((NoticeLevel::Warning, text(params, "message")?.to_owned())),
        "configWarning" | "deprecationNotice" => {
            let mut said = text(params, "summary")?.to_owned();
            if let Some(details) = text(params, "details") {
                said.push_str(": ");
                said.push_str(details);
            }
            if let Some(path) = text(params, "path") {
                said.push_str(&format!(" ({path})"));
            }
            Some((NoticeLevel::Warning, said))
        }
        "model/rerouted" => {
            let from = text(params, "fromModel")?;
            let to = text(params, "toModel")?;
            let because = match params.get("reason").and_then(Value::as_str) {
                Some("highRiskCyberActivity") => {
                    "it flagged possible high-risk cybersecurity activity".to_owned()
                }
                Some(other) => format!("of {other}"),
                None => "it chose to".to_owned(),
            };
            Some((
                NoticeLevel::Info,
                format!("Codex switched this turn from {from} to {to} because {because}."),
            ))
        }
        "model/verification" => params
            .get("verifications")
            .and_then(Value::as_array)?
            .iter()
            .any(|verification| verification.as_str() == Some("trustedAccessForCyber"))
            .then(|| (NoticeLevel::Warning, CYBER_VERIFICATION.to_owned())),
        "model/safetyBuffering/updated" => (params.get("showBufferingUi").and_then(Value::as_bool)
            == Some(true))
        .then(|| (NoticeLevel::Info, SAFETY_BUFFERING.to_owned())),
        "modelProvider/authRecoveryStarted" | "modelProvider/authRecoveryCompleted" => {
            Some((NoticeLevel::Info, text(params, "message")?.to_owned()))
        }
        "hook/completed" => hook(params.get("run")?),
        _ => None,
    }
}

/// A hook run worth a line, as Codex's terminal decides: one that blocked,
/// failed or was stopped, or that said something to the person. What a hook
/// gives the model as context is not shown.
fn hook(run: &Value) -> Option<(NoticeLevel, String)> {
    let entries: Vec<(&str, &str)> = run
        .get("entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some((
                entry.get("kind")?.as_str()?,
                entry.get("text")?.as_str()?.trim(),
            ))
        })
        .filter(|(kind, text)| *kind != "context" && !text.is_empty())
        .collect();
    let said = entries
        .iter()
        .map(|(_, text)| *text)
        .collect::<Vec<_>>()
        .join("\n");
    let (level, header) = match run.get("status").and_then(Value::as_str)? {
        "completed" if said.is_empty() => return None,
        "completed" => (NoticeLevel::Info, "Hook"),
        "blocked" => (NoticeLevel::Warning, "Blocked by hook"),
        "failed" => (NoticeLevel::Warning, "Hook failed"),
        "stopped" => (NoticeLevel::Warning, "Hook stopped"),
        _ => return None,
    };
    let said = if said.is_empty() {
        text(run, "statusMessage").unwrap_or_default().to_owned()
    } else {
        said
    };
    Some((
        level,
        if said.is_empty() {
            header.to_owned()
        } else {
            format!("{header}: {said}")
        },
    ))
}

/// An `error` Codex goes on from (`willRetry`): it reconnects to its model
/// on its own ("Reconnecting... 2/5") and the turn runs on, so it is a
/// warning, not the turn's failure (a turn that then worked two
/// hours and completed read "Agent 运行失败"). An error it does not retry is
/// none of these: it ends the turn.
pub(super) fn retrying(params: &Value) -> Option<String> {
    if params.get("willRetry").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let error = params.get("error").unwrap_or(params);
    let message = text(error, "message").unwrap_or("Codex is retrying");
    Some(match text(error, "additionalDetails") {
        Some(details) if details != message => {
            format!(
                "{message} ({})",
                details.chars().take(300).collect::<String>()
            )
        }
        _ => message.to_owned(),
    })
}

impl CodexSession {
    /// Something Codex says about the conversation: in the running turn, or
    /// in the next one.
    pub(super) async fn notice(&self, level: NoticeLevel, text: String) {
        let Some(turn_id) = current_turn_id(self).await else {
            self.notices.lock().await.wait(level, text);
            return;
        };
        if !self.notices.lock().await.first_in(&turn_id, &text) {
            return;
        }
        self.emit(Some(turn_id), SessionEventKind::Notice { level, text })
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn warnings_reroutes_and_checks_read_as_notices() {
        assert_eq!(
            notice("warning", &json!({"message": "Skill budget exceeded."})),
            Some((NoticeLevel::Warning, "Skill budget exceeded.".to_owned()))
        );
        assert_eq!(
            notice(
                "configWarning",
                &json!({"summary": "Unknown key `foo`", "details": "Ignored.", "path": "/h/.codex/config.toml"})
            ),
            Some((
                NoticeLevel::Warning,
                "Unknown key `foo`: Ignored. (/h/.codex/config.toml)".to_owned()
            ))
        );
        assert_eq!(
            notice("model/rerouted", &json!({"fromModel": "gpt-5.6", "toModel": "gpt-5.6-mini", "reason": "highRiskCyberActivity"})),
            Some((
                NoticeLevel::Info,
                "Codex switched this turn from gpt-5.6 to gpt-5.6-mini because it flagged possible high-risk cybersecurity activity.".to_owned()
            ))
        );
        assert_eq!(
            notice(
                "model/verification",
                &json!({"verifications": ["trustedAccessForCyber"]})
            ),
            Some((NoticeLevel::Warning, CYBER_VERIFICATION.to_owned()))
        );
        assert_eq!(
            notice(
                "model/safetyBuffering/updated",
                &json!({"showBufferingUi": false})
            ),
            None
        );
        assert_eq!(notice("warning", &json!({"message": "  "})), None);
    }

    #[test]
    fn an_error_codex_retries_is_a_warning_and_one_it_does_not_is_not() {
        assert_eq!(
            retrying(
                &json!({"error": {"message": "Reconnecting... 2/5", "codexErrorInfo": null},
                "willRetry": true, "threadId": "t", "turnId": "u"})
            ),
            Some("Reconnecting... 2/5".to_owned())
        );
        assert_eq!(
            retrying(&json!({"error": {"message": "Reconnecting... 3/5",
                "additionalDetails": "stream disconnected before completion"}, "willRetry": true})),
            Some("Reconnecting... 3/5 (stream disconnected before completion)".to_owned())
        );
        // Not retried: the turn's end, read as before.
        assert_eq!(
            retrying(
                &json!({"error": {"message": "You've hit your usage limit."}, "willRetry": false})
            ),
            None
        );
        assert_eq!(retrying(&json!({"error": {"message": "boom"}})), None);
    }

    #[test]
    fn a_hook_is_shown_when_it_stopped_something_or_spoke() {
        let run = |status: &str, entries: Value| {
            notice(
                "hook/completed",
                &json!({"run": {"status": status, "entries": entries, "eventName": "preToolUse"}}),
            )
        };
        assert_eq!(
            run(
                "completed",
                json!([{"kind": "context", "text": "for the model"}])
            ),
            None
        );
        assert_eq!(
            run(
                "completed",
                json!([{"kind": "warning", "text": "Formatting ran."}])
            ),
            Some((NoticeLevel::Info, "Hook: Formatting ran.".to_owned()))
        );
        assert_eq!(
            run(
                "blocked",
                json!([{"kind": "stop", "text": "No pushes on Fridays."}])
            ),
            Some((
                NoticeLevel::Warning,
                "Blocked by hook: No pushes on Fridays.".to_owned()
            ))
        );
        assert_eq!(
            run("failed", json!([])),
            Some((NoticeLevel::Warning, "Hook failed".to_owned()))
        );
    }
}
