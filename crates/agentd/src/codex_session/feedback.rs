//! Codex's `/feedback` ("send logs to maintainers"). `feedback/upload
//! {classification, reason, includeLogs, threadId}` sends a category and the
//! person's words to OpenAI and, with logs, this session's logs and
//! diagnostics; it answers `{threadId, promptHash}` (0.160.0 schema). Codex's
//! terminal first asks the category -- bug, bad result, good result, safety
//! check, other -- and whether to upload the logs; Synchord asks the same in
//! a form, and sends nothing unless the person sends it. Not sent for real:
//! that would report this conversation.

use serde_json::{Value, json};
use synchord_protocol::{
    InputChoice, InputField, InputFieldKind, SessionEventKind, TurnId, TurnStatus, UserInputAction,
};

use super::CodexSession;

pub(super) const TITLE: &str = "Send feedback to OpenAI?";

/// Codex's categories and its words for them.
const CATEGORIES: [(&str, &str, &str); 5] = [
    (
        "bug",
        "Bug",
        "Crash, error message, hang, or broken UI/behavior",
    ),
    (
        "bad_result",
        "Bad result",
        "Output was off-target, incorrect, incomplete, or unhelpful",
    ),
    (
        "good_result",
        "Good result",
        "Helpful, correct, high-quality, or delightful result worth celebrating",
    ),
    (
        "safety_check",
        "Safety check",
        "Benign usage blocked due to safety checks or refusals",
    ),
    (
        "other",
        "Other",
        "Slowness, feature suggestion, UX feedback, or anything else",
    ),
];

fn field(id: &str, label: &str, description: &str, kind: InputFieldKind) -> InputField {
    InputField {
        id: id.to_owned(),
        label: label.to_owned(),
        description: description.to_owned(),
        kind,
        required: false,
        choices: Vec::new(),
        minimum: None,
        maximum: None,
        min_length: None,
        max_length: None,
        alternative_to: None,
        min_items: None,
        max_items: None,
    }
}

pub(super) fn fields() -> Vec<InputField> {
    let mut category = field("category", "Category", "", InputFieldKind::SingleSelect);
    category.required = true;
    category.choices = CATEGORIES
        .iter()
        .map(|(value, label, description)| InputChoice {
            value: (*value).to_owned(),
            label: (*label).to_owned(),
            description: (*description).to_owned(),
            preview: None,
        })
        .collect();
    let logs = field(
        "logs",
        "Upload logs",
        "This session's logs and diagnostics, as Codex lists them: codex-logs.log, client-logs.txt, the doctor report and connectivity diagnostics.",
        InputFieldKind::Boolean,
    );
    vec![category, logs]
}

/// What became of the feedback.
fn sent(reply: &Value) -> String {
    match reply.get("threadId").and_then(Value::as_str) {
        Some(thread) => format!("Sent to OpenAI. Thread ID: `{thread}`"),
        None => "Sent to OpenAI.".to_owned(),
    }
}

impl CodexSession {
    /// `/feedback [words]`: asked first, then sent through Codex.
    pub(super) async fn start_feedback_turn(
        &self,
        prompt: String,
        words: String,
    ) -> Result<TurnId, String> {
        let turn_id = self.begin_turn(prompt, Vec::new(), None, None).await?;
        let session = self.clone();
        let returned = turn_id.clone();
        tokio::spawn(async move {
            let id = session.snapshot.lock().await.session_id.clone();
            let answer = match session
                .inputs
                .prepare(
                    "feedback".to_owned(),
                    id,
                    turn_id.clone(),
                    TITLE.to_owned(),
                    fields(),
                )
                .await
            {
                Some(pending) => Some(session.inputs.ask(&session.desktop, pending).await),
                None => None,
            };
            let chosen = answer
                .filter(|answer| answer.action == UserInputAction::Accept)
                .and_then(|answer| {
                    let category = answer.values.get("category")?.as_str()?.to_owned();
                    let logs = answer
                        .values
                        .get("logs")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    Some((category, logs))
                })
                .filter(|(category, _)| CATEGORIES.iter().any(|(value, ..)| value == category));
            let Some((classification, logs)) = chosen else {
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
            };
            let words = words.trim();
            let reply = session
                .rpc
                .call(
                    "feedback/upload",
                    json!({
                        "classification": classification,
                        "reason": (!words.is_empty()).then_some(words),
                        "includeLogs": logs,
                        "threadId": session.native_thread_id.as_ref(),
                    }),
                )
                .await;
            match reply {
                Ok(reply) => {
                    session
                        .emit(
                            Some(turn_id.clone()),
                            SessionEventKind::CommandOutput { text: sent(&reply) },
                        )
                        .await;
                    session
                        .finish_turn(&turn_id, TurnStatus::Completed, "client_command".to_owned())
                        .await;
                }
                Err(error) => {
                    session
                        .finish_turn(
                            &turn_id,
                            TurnStatus::Failed,
                            format!("Codex could not send the feedback: {error}"),
                        )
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
    fn the_form_asks_codexs_categories_and_logs() {
        let fields = fields();
        assert_eq!(fields[0].kind, InputFieldKind::SingleSelect);
        assert!(fields[0].required);
        let values: Vec<&str> = fields[0]
            .choices
            .iter()
            .map(|choice| choice.value.as_str())
            .collect();
        assert_eq!(
            values,
            ["bug", "bad_result", "good_result", "safety_check", "other"]
        );
        assert_eq!(
            (fields[1].id.as_str(), &fields[1].kind),
            ("logs", &InputFieldKind::Boolean)
        );
        assert_eq!(
            sent(&json!({"threadId": "t-1"})),
            "Sent to OpenAI. Thread ID: `t-1`"
        );
    }
}
