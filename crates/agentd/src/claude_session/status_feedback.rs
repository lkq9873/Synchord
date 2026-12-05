//! Claude Code's `/status` and `/feedback` (`/bug`), which print mode does not
//! list: its terminal's dialogs, answered by control requests (2.1.289,
//! measured 2026-10-05 with a loopback model, a local measurement).
//!
//! `get_status` answers `{sections: [{title, rows: [{label, value}]}]}` --
//! version, session, working directory, how it signs in, model, settings --
//! with no model call. `submit_feedback {description, surface}` sends the
//! person's words to Anthropic *with the conversation's messages*, and answers
//! `{feedback_id, ccshare_url}`, or `{feedback_id: null, unavailable_reason}`
//! (as when nonessential traffic is off), or `{feedback_id: null, is_zdr_org,
//! failure_reason, status_code}`. Since it sends the transcript, the person
//! confirms first, in the approval dialog. It was not sent for real: that
//! would publish a conversation.
use serde_json::{Value, json};
use synchord_protocol::{
    ApprovalDetail, ApprovalId, ApprovalOption, ApprovalRequest, ApprovalResponse,
    SessionEventKind, ToolDetail, TurnId, TurnStatus,
};

use super::ClaudeSession;

pub(super) const SEND: &str = "feedback_send";
const DONT_SEND: &str = "feedback_cancel";
pub(super) const FEEDBACK_TITLE: &str = "Send your feedback and this conversation to Anthropic?";
const USAGE: &str = "Say what happened after /feedback: Claude Code sends your words, with this conversation, to Anthropic.";

/// `get_status`'s sections as Markdown tables.
pub(super) fn format_status(value: &Value) -> String {
    let sections: Vec<String> = value
        .get("sections")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|section| {
            let rows: Vec<String> = section
                .get("rows")
                .and_then(Value::as_array)?
                .iter()
                .filter_map(|row| {
                    let cell = |key: &str| {
                        row.get(key)
                            .and_then(Value::as_str)
                            .map(|text| text.replace('|', "\\|").replace('\n', " "))
                    };
                    Some(format!(
                        "| {} | {} |",
                        cell("label")?,
                        cell("value").unwrap_or_default()
                    ))
                })
                .collect();
            let title = section
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Status");
            (!rows.is_empty())
                .then(|| format!("**{title}**\n\n| | |\n|---|---|\n{}", rows.join("\n")))
        })
        .collect();
    if sections.is_empty() {
        "Claude Code reported no status.".to_owned()
    } else {
        sections.join("\n\n")
    }
}

/// What became of the feedback, from Claude Code's answer.
pub(super) fn format_feedback(value: &Value) -> String {
    if let Some(id) = value.get("feedback_id").and_then(Value::as_str) {
        let mut text = format!("Sent to Anthropic. Feedback ID: `{id}`");
        if let Some(url) = value.get("ccshare_url").and_then(Value::as_str) {
            text.push_str(&format!("\n\nShared conversation: {url}"));
        }
        return text;
    }
    if let Some(reason) = value.get("unavailable_reason").and_then(Value::as_str) {
        return format!("Claude Code did not send it: {reason}");
    }
    if value.get("is_zdr_org").and_then(Value::as_bool) == Some(true) {
        return "Not sent: your organization keeps zero data retention, and Claude Code sends no feedback with a conversation then.".to_owned();
    }
    let reason = value
        .get("failure_reason")
        .and_then(Value::as_str)
        .unwrap_or("no reason given");
    match value.get("status_code").and_then(Value::as_u64) {
        Some(code) => format!("Claude Code could not send it: {reason} (HTTP {code})"),
        None => format!("Claude Code could not send it: {reason}"),
    }
}

impl ClaudeSession {
    /// `/feedback <words>`: asked first, then sent through Claude Code.
    pub(super) async fn start_feedback_turn(
        &self,
        prompt: String,
        words: String,
    ) -> Result<TurnId, String> {
        if words.trim().is_empty() {
            return Err(USAGE.to_owned());
        }
        let turn_id = self.begin_turn(prompt, Vec::new(), None, None).await?;
        let session = self.clone();
        let returned = turn_id.clone();
        tokio::spawn(async move {
            let approval_id = ApprovalId::new();
            let options = vec![
                ApprovalOption {
                    option_id: SEND.to_owned(),
                    label: "Send to Anthropic".to_owned(),
                },
                ApprovalOption {
                    option_id: DONT_SEND.to_owned(),
                    label: "Don't send".to_owned(),
                },
            ];
            let detail = ApprovalDetail {
                tool: Some(ToolDetail::Text {
                    input: Some(crate::tool_text::head(&words, crate::tool_text::TEXT_LIMIT)),
                    output: None,
                    images: None,
                }),
                ..ApprovalDetail::default()
            };
            session
                .emit(
                    Some(turn_id.clone()),
                    SessionEventKind::ApprovalRequested {
                        approval_id: approval_id.clone(),
                        title: FEEDBACK_TITLE.to_owned(),
                        options: options.clone(),
                        detail: Some(detail.clone()),
                    },
                )
                .await;
            let answer = session
                .desktop
                .call(
                    "approval.request",
                    serde_json::to_value(ApprovalRequest {
                        session_id: session.id().await,
                        turn_id: turn_id.clone(),
                        approval_id,
                        title: FEEDBACK_TITLE.to_owned(),
                        options,
                        detail: Some(detail),
                    })
                    .expect("feedback approval serializes"),
                )
                .await
                .ok()
                .and_then(|value| serde_json::from_value::<ApprovalResponse>(value).ok());
            if answer.and_then(|answer| answer.option_id).as_deref() != Some(SEND) {
                session
                    .emit(
                        Some(turn_id.clone()),
                        SessionEventKind::CommandOutput {
                            text: "Not sent.".to_owned(),
                        },
                    )
                    .await;
                session
                    .finish_turn(&turn_id, TurnStatus::Cancelled, "client_command".to_owned())
                    .await;
                return;
            }
            match session
                .call_control(
                    json!({"subtype": "submit_feedback", "description": words, "surface": "sdk"}),
                )
                .await
            {
                Ok(value) => {
                    let sent = value.get("feedback_id").and_then(Value::as_str).is_some();
                    session
                        .emit(
                            Some(turn_id.clone()),
                            SessionEventKind::CommandOutput {
                                text: format_feedback(&value),
                            },
                        )
                        .await;
                    let status = if sent {
                        TurnStatus::Completed
                    } else {
                        TurnStatus::Failed
                    };
                    session
                        .finish_turn(&turn_id, status, "client_command".to_owned())
                        .await;
                }
                Err(error) => {
                    session
                        .finish_turn(&turn_id, TurnStatus::Failed, error)
                        .await
                }
            }
        });
        Ok(returned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_sections_read_as_tables() {
        let status = format_status(&json!({"sections": [
            {"title": "Session", "rows": [{"label": "Version", "value": "2.1.289"}, {"label": "cwd", "value": "/w|x"}]},
            {"title": "Empty", "rows": []}
        ]}));
        assert_eq!(
            status,
            "**Session**\n\n| | |\n|---|---|\n| Version | 2.1.289 |\n| cwd | /w\\|x |"
        );
        assert_eq!(format_status(&json!({})), "Claude Code reported no status.");
    }

    #[test]
    fn each_feedback_answer_says_what_became_of_it() {
        assert_eq!(
            format_feedback(&json!({"feedback_id": "fb-1"})),
            "Sent to Anthropic. Feedback ID: `fb-1`"
        );
        assert!(
            format_feedback(&json!({"feedback_id": null, "unavailable_reason": "disabled"}))
                .ends_with("did not send it: disabled")
        );
        assert!(
            format_feedback(&json!({"feedback_id": null, "is_zdr_org": true}))
                .contains("zero data retention")
        );
        assert_eq!(
            format_feedback(
                &json!({"feedback_id": null, "failure_reason": "rate limited", "status_code": 429})
            ),
            "Claude Code could not send it: rate limited (HTTP 429)"
        );
    }
}
