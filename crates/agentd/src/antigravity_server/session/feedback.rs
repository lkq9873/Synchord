//! Antigravity's `/feedback` two-step flow: collect details first, then show
//! every byte of the outgoing `RecordAnalyticsEvent` payload (including any
//! optional diagnostics excerpt) and transmit only after explicit human
//! confirmation.
//!
//! Server RPCs in 2.34.0: `RecordInteractiveCascadeFeedback`, `RecordChatFeedback`
//! and `RecordEvent` are 128-byte no-op stubs; `RecordAnalyticsEvent` is the
//! real feedback reporting RPC used by both `agy /feedback` (`cli_feedback`)
//! and desktop response feedback (`agent_response_*_feedback_submitted`), while
//! `GetDebugDiagnostics` returns the in-memory server log ring buffer.
//!
//! Because Synchord keeps the long-running language server on
//! `--disable_telemetry` (which wires `DummyTelemetryClient` inside
//! `setUpClients`), a confirmed submission is sent through a dedicated one-shot
//! helper server (`Runtime::send_feedback_event`) without `--disable_telemetry`
//! and with an isolated `--app_data_dir`, so normal coding emits no ambient
//! telemetry and confirmed feedback is not silently dropped.

use std::{
    sync::atomic::Ordering,
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::{Map, Value, json};
use synchord_protocol::{
    ApprovalDetail, ApprovalId, ApprovalOption, ApprovalRequest, ApprovalResponse, InputChoice,
    InputField, InputFieldKind, SessionEventKind, ToolDetail, ToolText, TurnId, TurnStatus,
    UserInputAction,
};

use super::{ServerSession, shared};

pub(super) const INPUT_TITLE: &str = "Prepare feedback for Google";
pub(super) const APPROVAL_TITLE: &str = "Review and send feedback to Google?";
pub(super) const SEND: &str = "feedback_send";
pub(super) const DONT_SEND: &str = "feedback_cancel";

const MAX_FEEDBACK_CHARS: usize = 2_000;
const MAX_DIAGNOSTIC_LINES: usize = 20;
const MAX_DIAGNOSTIC_CHARS: usize = 2_000;
/// Cap on the full `/feedback` approval preview shown to the user before send
/// (well below `event_journal::MAX_EVENT_BYTES` and `tool_text::FILE_DIFF_LIMIT`,
/// and large enough for 2,000 CJK chars plus 2,000 diagnostic chars).
const MAX_PREVIEW_BYTES: usize = 32 * 1024;

fn checked_preview(preview: String) -> Result<ToolText, String> {
    if preview.len() > MAX_PREVIEW_BYTES {
        return Err(format!(
            "The outgoing feedback payload ({} bytes) is too large to display in full for review ({MAX_PREVIEW_BYTES} bytes max). Shorten the feedback or omit diagnostic logs and try again.",
            preview.len()
        ));
    }
    Ok(ToolText {
        text: preview,
        output_readable: false,
        omitted_bytes: None,
    })
}

struct Category {
    value: &'static str,
    label: &'static str,
    description: &'static str,
    event_name: &'static str,
    selected_category: Option<&'static str>,
}

/// Categories matching `agy`'s feedback dialog and desktop response feedback.
const CATEGORIES: [Category; 8] = [
    Category {
        value: "general",
        label: "General feedback",
        description: "Product feedback, suggestion, or note",
        event_name: "cli_feedback",
        selected_category: None,
    },
    Category {
        value: "positive",
        label: "Good response",
        description: "Helpful, accurate, or well-structured response",
        event_name: "agent_response_positive_feedback_submitted",
        selected_category: Some("Good response"),
    },
    Category {
        value: "code_broken",
        label: "Code doesn't work",
        description: "Code doesn't work (e.g., syntax errors, bad logic)",
        event_name: "agent_response_negative_feedback_submitted",
        selected_category: Some("Code doesn't work (e.g., syntax errors, bad logic)"),
    },
    Category {
        value: "repeated",
        label: "Repeated itself",
        description: "Repeated itself (e.g., stuck running the same tool over and over)",
        event_name: "agent_response_negative_feedback_submitted",
        selected_category: Some(
            "Repeated itself (e.g., stuck running the same tool over and over)",
        ),
    },
    Category {
        value: "too_many_steps",
        label: "Took too many steps",
        description: "Took too many steps (e.g., progress was much too slow)",
        event_name: "agent_response_negative_feedback_submitted",
        selected_category: Some("Took too many steps (e.g., progress was much too slow)"),
    },
    Category {
        value: "ignored_instructions",
        label: "Ignored instructions",
        description: "Ignored instructions (e.g., missed specific constraints)",
        event_name: "agent_response_negative_feedback_submitted",
        selected_category: Some("Ignored instructions (e.g., missed specific constraints)"),
    },
    Category {
        value: "got_stuck",
        label: "Got stuck",
        description: "Got stuck (e.g., unable to recover from an error)",
        event_name: "agent_response_negative_feedback_submitted",
        selected_category: Some("Got stuck (e.g., unable to recover from an error)"),
    },
    Category {
        value: "other",
        label: "Other issue",
        description: "Other problem with the response or tool",
        event_name: "agent_response_negative_feedback_submitted",
        selected_category: Some("Other"),
    },
];

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct ContextMetadata {
    pub(super) conversation_id: String,
    pub(super) trajectory_id: Option<String>,
    pub(super) execution_id: Option<String>,
    pub(super) step_index: Option<u64>,
    pub(super) model_name: Option<String>,
}

fn find_category(value: &str) -> Option<&'static Category> {
    CATEGORIES.iter().find(|item| item.value == value)
}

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

pub(super) fn input_fields(initial_words: &str) -> Vec<InputField> {
    let mut category = field(
        "category",
        "Category",
        "Select the feedback type. Nothing is sent on this step; you will review the full payload next.",
        InputFieldKind::SingleSelect,
    );
    category.required = true;
    category.choices = CATEGORIES
        .iter()
        .map(|item| InputChoice {
            value: item.value.to_owned(),
            label: item.label.to_owned(),
            description: item.description.to_owned(),
            preview: None,
        })
        .collect();

    let initial = initial_words.trim();
    let mut comment = if initial.is_empty() {
        let mut f = field(
            "comment",
            "Feedback text",
            "Describe what happened. Reviewed verbatim on the next confirmation step.",
            InputFieldKind::Text,
        );
        f.required = true;
        f.min_length = Some(1);
        f
    } else {
        field(
            "comment",
            "Additional details (optional)",
            &format!(
                "Initial text from /feedback: \"{}\". Leave blank to use it as-is, or add more details.",
                truncate_chars(initial, 120)
            ),
            InputFieldKind::Text,
        )
    };
    comment.max_length = Some(MAX_FEEDBACK_CHARS);

    let include_context = field(
        "include_context",
        "Include conversation metadata",
        "Attach native conversationId, trajectoryId, executionId, stepIndex, and modelName (no code or prompt text).",
        InputFieldKind::Boolean,
    );
    let include_logs = field(
        "include_logs",
        "Include recent server diagnostics",
        "Attach the last sanitized lines from GetDebugDiagnostics. The exact excerpt will be shown in full on the next step before anything is sent.",
        InputFieldKind::Boolean,
    );

    vec![category, comment, include_context, include_logs]
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    text.chars().take(max_chars).collect()
}

fn combine_feedback_text(initial_words: &str, form_comment: &str) -> String {
    let first = initial_words.trim();
    let second = form_comment.trim();
    let combined = match (first.is_empty(), second.is_empty()) {
        (true, true) => String::new(),
        (false, true) => first.to_owned(),
        (true, false) => second.to_owned(),
        (false, false) => format!("{first}\n\n{second}"),
    };
    truncate_chars(&combined, MAX_FEEDBACK_CHARS)
}

fn line_looks_sensitive(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    [
        "csrf_token",
        "x-codeium-csrf-token",
        "x-goog-api-key",
        "authorization:",
        "bearer ",
        "api_key",
        "apikey",
        "password",
        "secret",
        "token=",
        "cookie:",
        "refresh_token",
        "access_token",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Extract a bounded, sanitized excerpt from `GetDebugDiagnostics.languageServerDiagnostics.logs`.
/// Returns `(excerpt, redacted_line_count)`.
pub(super) fn sanitize_diagnostics(response: &Value) -> (Option<String>, usize) {
    let Some(lines) = response
        .pointer("/languageServerDiagnostics/logs")
        .and_then(Value::as_array)
    else {
        return (None, 0);
    };
    let tail_start = lines.len().saturating_sub(MAX_DIAGNOSTIC_LINES);
    let mut kept = Vec::new();
    let mut redacted = 0usize;
    for item in &lines[tail_start..] {
        let Some(raw) = item.as_str() else {
            continue;
        };
        let cleaned = raw.trim_end_matches(['\r', '\n']);
        if cleaned.is_empty() {
            continue;
        }
        if line_looks_sensitive(cleaned) {
            redacted += 1;
            kept.push("[redacted sensitive line]".to_owned());
        } else {
            kept.push(cleaned.to_owned());
        }
    }
    if kept.is_empty() {
        return (None, redacted);
    }
    let joined = kept.join("\n");
    // Keep the tail when bounded so the most recent log lines stay visible.
    let total = joined.chars().count();
    let bounded = if total > MAX_DIAGNOSTIC_CHARS {
        let skip = total - MAX_DIAGNOSTIC_CHARS;
        joined.chars().skip(skip).collect()
    } else {
        joined
    };
    (Some(bounded), redacted)
}

fn latest_step_context(
    trajectory: &Value,
) -> (Option<String>, Option<String>, Option<u64>, Option<String>) {
    let trajectory_id = trajectory
        .pointer("/trajectory/trajectoryId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let Some(steps) = trajectory
        .pointer("/trajectory/steps")
        .and_then(Value::as_array)
    else {
        return (trajectory_id, None, None, None);
    };
    if steps.is_empty() {
        return (trajectory_id, None, None, None);
    }
    let step_index = Some((steps.len() - 1) as u64);
    let mut execution_id = None;
    let mut model_name = None;
    for step in steps.iter().rev() {
        if execution_id.is_none() {
            execution_id = step
                .pointer("/metadata/executionId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
        }
        if model_name.is_none() {
            model_name = step
                .pointer("/metadata/generatorModel")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
        }
        if execution_id.is_some() && model_name.is_some() {
            break;
        }
    }
    (trajectory_id, execution_id, step_index, model_name)
}

fn build_request_payload(
    category: &Category,
    feedback_text: &str,
    ide_version: Option<&str>,
    context: Option<&ContextMetadata>,
    diagnostics: Option<&str>,
    timestamp_ms: u128,
) -> Value {
    let mut extra = Map::new();
    extra.insert(
        "feedbackText".to_owned(),
        Value::String(feedback_text.to_owned()),
    );
    extra.insert("trigger".to_owned(), Value::String("manual".to_owned()));
    if let Some(selected) = category.selected_category {
        extra.insert(
            "selectedCategories".to_owned(),
            Value::String(selected.to_owned()),
        );
    }
    if let Some(ctx) = context {
        if !ctx.conversation_id.is_empty() {
            extra.insert(
                "conversationId".to_owned(),
                Value::String(ctx.conversation_id.clone()),
            );
        }
        if let Some(trajectory_id) = ctx.trajectory_id.as_deref() {
            extra.insert(
                "trajectoryId".to_owned(),
                Value::String(trajectory_id.to_owned()),
            );
        }
        if let Some(execution_id) = ctx.execution_id.as_deref() {
            extra.insert(
                "executionId".to_owned(),
                Value::String(execution_id.to_owned()),
            );
        }
        if let Some(step_index) = ctx.step_index {
            extra.insert(
                "stepIndex".to_owned(),
                Value::String(step_index.to_string()),
            );
        }
        if let Some(model_name) = ctx.model_name.as_deref() {
            extra.insert("modelName".to_owned(), Value::String(model_name.to_owned()));
        }
    }
    if let Some(excerpt) = diagnostics {
        extra.insert(
            "diagnosticsExcerpt".to_owned(),
            Value::String(excerpt.to_owned()),
        );
    }

    let mut metadata = Map::new();
    metadata.insert(
        "ideName".to_owned(),
        Value::String("antigravity".to_owned()),
    );
    if let Some(version) = ide_version.filter(|v| !v.is_empty()) {
        metadata.insert("ideVersion".to_owned(), Value::String(version.to_owned()));
    }

    json!({
        "metadata": Value::Object(metadata),
        "events": [{
            "eventName": category.event_name,
            "extra": Value::Object(extra),
            "clientTimestampMs": timestamp_ms.to_string(),
        }]
    })
}

pub(super) fn format_preview(payload: &Value, include_logs: bool, redacted_lines: usize) -> String {
    let pretty = serde_json::to_string_pretty(payload).unwrap_or_else(|_| payload.to_string());
    let mut notes = vec![
        "RPC: exa.language_server_pb.LanguageServerService/RecordAnalyticsEvent".to_owned(),
        "Transport: one-shot Antigravity language server started without --disable_telemetry (normal Synchord turns stay telemetry-disabled).".to_owned(),
        "Server-added fields: Antigravity language_server merges its standard metadata (ideName, ideVersion, OS/locale) and client_event_time_ms before forwarding to Google Clearcut.".to_owned(),
    ];
    if include_logs {
        if redacted_lines > 0 {
            notes.push(format!(
                "Diagnostics: last up to {MAX_DIAGNOSTIC_LINES} lines from GetDebugDiagnostics ({redacted_lines} sensitive line(s) redacted)."
            ));
        } else {
            notes.push(format!(
                "Diagnostics: last up to {MAX_DIAGNOSTIC_LINES} lines from GetDebugDiagnostics."
            ));
        }
    } else {
        notes.push("Diagnostics: not included.".to_owned());
    }
    format!(
        "{}\n\nExact outgoing request payload:\n```json\n{pretty}\n```",
        notes.join("\n")
    )
}

impl ServerSession {
    pub(super) async fn run_feedback_turn(self, id: TurnId, initial_words: String) {
        let session_id = self.snapshot.lock().await.session_id.clone();

        // Step 1: gather feedback category, text, and optional attachments.
        let answer = match self
            .inputs
            .prepare(
                "feedback".to_owned(),
                session_id.clone(),
                id.clone(),
                INPUT_TITLE.to_owned(),
                input_fields(&initial_words),
            )
            .await
        {
            Some(pending) => Some(self.inputs.ask(&self.desktop, pending).await),
            None => None,
        };
        if !self.owns_local_turn(&id).await {
            return;
        }
        let Some(answer) = answer.filter(|a| a.action == UserInputAction::Accept) else {
            self.finish_feedback_turn(&id, Ok("Not sent.".to_owned()), TurnStatus::Cancelled)
                .await;
            return;
        };
        let Some(category) = answer
            .values
            .get("category")
            .and_then(Value::as_str)
            .and_then(find_category)
        else {
            self.finish_feedback_turn(&id, Ok("Not sent.".to_owned()), TurnStatus::Cancelled)
                .await;
            return;
        };
        let form_comment = answer
            .values
            .get("comment")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let feedback_text = combine_feedback_text(&initial_words, form_comment);
        if feedback_text.is_empty() {
            self.finish_feedback_turn(
                &id,
                Err("Feedback text is empty; nothing was sent.".to_owned()),
                TurnStatus::Failed,
            )
            .await;
            return;
        }
        let include_context = answer
            .values
            .get("include_context")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let include_logs = answer
            .values
            .get("include_logs")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        // Gather optional metadata / diagnostics strictly read-only before preview.
        let runtime = shared();
        let ide_version = runtime.effective_version().await;
        let client = runtime.client().await.ok();

        let context = if include_context {
            let stored_traj = self.trajectory_id.lock().await.clone();
            let mut ctx = ContextMetadata {
                conversation_id: self.native_id.to_string(),
                trajectory_id: (!stored_traj.is_empty()).then_some(stored_traj),
                execution_id: None,
                step_index: None,
                model_name: Some(self.model.lock().await.clone()),
            };
            if let Some(client) = client.as_ref()
                && let Ok(traj) = client
                    .call(
                        "GetCascadeTrajectory",
                        &json!({"cascadeId": self.native_id}),
                    )
                    .await
            {
                let (traj_id, exec_id, step_idx, gen_model) = latest_step_context(&traj);
                if traj_id.is_some() {
                    ctx.trajectory_id = traj_id;
                }
                ctx.execution_id = exec_id;
                ctx.step_index = step_idx;
                if gen_model.is_some() {
                    ctx.model_name = gen_model;
                }
            }
            Some(ctx)
        } else {
            None
        };

        let (diagnostics, redacted_lines) =
            if include_logs {
                match client.as_ref() {
                    Some(client) => match client.call("GetDebugDiagnostics", &json!({})).await {
                        Ok(resp) => sanitize_diagnostics(&resp),
                        Err(error) => {
                            self.finish_feedback_turn(
                                &id,
                                Err(format!(
                                    "Could not read Antigravity diagnostics for preview: {error}"
                                )),
                                TurnStatus::Failed,
                            )
                            .await;
                            return;
                        }
                    },
                    None => {
                        self.finish_feedback_turn(
                        &id,
                        Err("Antigravity server is unavailable to read diagnostics for preview."
                            .to_owned()),
                        TurnStatus::Failed,
                    )
                    .await;
                        return;
                    }
                }
            } else {
                (None, 0)
            };

        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let payload = build_request_payload(
            category,
            &feedback_text,
            ide_version.as_deref(),
            context.as_ref(),
            diagnostics.as_deref(),
            timestamp_ms,
        );
        let preview = format_preview(&payload, include_logs, redacted_lines);
        let preview_text = match checked_preview(preview) {
            Ok(text) => text,
            Err(message) => {
                self.finish_feedback_turn(&id, Err(message), TurnStatus::Failed)
                    .await;
                return;
            }
        };

        // Step 2: show the complete outgoing payload and wait for explicit approval.
        let approval_id = ApprovalId::new();
        let options = vec![
            ApprovalOption {
                option_id: SEND.to_owned(),
                label: "Send to Google".to_owned(),
            },
            ApprovalOption {
                option_id: DONT_SEND.to_owned(),
                label: "Don't send".to_owned(),
            },
        ];
        let detail = ApprovalDetail {
            tool: Some(ToolDetail::Text {
                input: Some(preview_text),
                output: None,
                images: None,
            }),
            ..ApprovalDetail::default()
        };
        if !self.owns_local_turn(&id).await {
            return;
        }
        self.emit(
            Some(id.clone()),
            SessionEventKind::ApprovalRequested {
                approval_id: approval_id.clone(),
                title: APPROVAL_TITLE.to_owned(),
                options: options.clone(),
                detail: Some(detail.clone()),
            },
        )
        .await;
        let decision = self
            .desktop
            .call(
                "approval.request",
                serde_json::to_value(ApprovalRequest {
                    session_id,
                    turn_id: id.clone(),
                    approval_id,
                    title: APPROVAL_TITLE.to_owned(),
                    options,
                    detail: Some(detail),
                })
                .expect("feedback approval serializes"),
            )
            .await
            .ok()
            .and_then(|value| serde_json::from_value::<ApprovalResponse>(value).ok());

        if !self.owns_local_turn(&id).await {
            return;
        }
        if decision.and_then(|resp| resp.option_id).as_deref() != Some(SEND) {
            self.finish_feedback_turn(&id, Ok("Not sent.".to_owned()), TurnStatus::Cancelled)
                .await;
            return;
        }

        match runtime.send_feedback_event(&payload).await {
            Ok(()) => {
                self.finish_feedback_turn(
                    &id,
                    Ok(format!(
                        "Sent feedback to Google via Antigravity (`{}`).",
                        category.event_name
                    )),
                    TurnStatus::Completed,
                )
                .await;
            }
            Err(error) => {
                self.finish_feedback_turn(
                    &id,
                    Err(format!("Antigravity could not send feedback: {error}")),
                    TurnStatus::Failed,
                )
                .await;
            }
        }
    }

    async fn owns_local_turn(&self, id: &TurnId) -> bool {
        !self.closing.load(Ordering::Acquire) && self.local_turn.lock().await.as_ref() == Some(id)
    }

    async fn finish_feedback_turn(
        &self,
        id: &TurnId,
        outcome: Result<String, String>,
        status: TurnStatus,
    ) {
        let mut local = self.local_turn.lock().await;
        if local.as_ref() != Some(id) || self.closing.load(Ordering::Acquire) {
            return;
        }
        match outcome {
            Ok(text) => {
                self.emit(Some(id.clone()), SessionEventKind::CommandOutput { text })
                    .await;
            }
            Err(message) => {
                self.emit(
                    Some(id.clone()),
                    SessionEventKind::ProtocolError { message },
                )
                .await;
            }
        }
        let stop_reason = match status {
            TurnStatus::Completed | TurnStatus::Cancelled => "client_command",
            _ => "client_command_failed",
        };
        self.emit(
            Some(id.clone()),
            SessionEventKind::TurnCompleted {
                status,
                stop_reason: stop_reason.into(),
            },
        )
        .await;
        *local = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_fields_match_antigravity_categories_and_optional_initial_words() {
        let without_words = input_fields("");
        assert_eq!(without_words.len(), 4);
        assert_eq!(without_words[0].id, "category");
        assert!(without_words[0].required);
        assert_eq!(without_words[0].choices.len(), 8);
        assert_eq!(without_words[1].id, "comment");
        assert!(without_words[1].required);

        let with_words = input_fields("stuck in a loop");
        assert!(!with_words[1].required);
        assert!(with_words[1].description.contains("stuck in a loop"));
    }

    #[test]
    fn sanitize_diagnostics_redacts_secrets_and_bounds_output() {
        let resp = json!({
            "languageServerDiagnostics": {
                "logs": [
                    "I1123 01:00:00 server.go:1] Started OK\n",
                    "I1123 01:00:01 server.go:2] header x-codeium-csrf-token=deadbeef\n",
                    "I1123 01:00:02 server.go:3] Authorization: Bearer secret123\n",
                    "I1123 01:00:03 server.go:4] Ready\n"
                ]
            }
        });
        let (excerpt, redacted) = sanitize_diagnostics(&resp);
        assert_eq!(redacted, 2);
        let text = excerpt.unwrap();
        assert!(text.contains("Started OK"));
        assert!(text.contains("Ready"));
        assert!(!text.contains("deadbeef"));
        assert!(!text.contains("secret123"));
        assert_eq!(text.matches("[redacted sensitive line]").count(), 2);
    }

    #[test]
    fn payload_and_preview_match_record_analytics_event_shape_without_truncation() {
        let cat = find_category("code_broken").unwrap();
        let ctx = ContextMetadata {
            conversation_id: "cascade-1".to_owned(),
            trajectory_id: Some("traj-1".to_owned()),
            execution_id: Some("exec-9".to_owned()),
            step_index: Some(4),
            model_name: Some("MODEL_PLACEHOLDER_M320".to_owned()),
        };
        let payload = build_request_payload(
            cat,
            "Produced a syntax error",
            Some("2.34.0"),
            Some(&ctx),
            Some("I1123 server ok"),
            1_763_820_000_000,
        );
        assert_eq!(payload["metadata"]["ideName"], "antigravity");
        assert_eq!(payload["metadata"]["ideVersion"], "2.34.0");
        let event = &payload["events"][0];
        assert_eq!(
            event["eventName"],
            "agent_response_negative_feedback_submitted"
        );
        assert_eq!(event["clientTimestampMs"], "1763820000000");
        assert_eq!(event["extra"]["feedbackText"], "Produced a syntax error");
        assert_eq!(event["extra"]["conversationId"], "cascade-1");
        assert_eq!(event["extra"]["trajectoryId"], "traj-1");
        assert_eq!(event["extra"]["executionId"], "exec-9");
        assert_eq!(event["extra"]["stepIndex"], "4");
        assert_eq!(event["extra"]["modelName"], "MODEL_PLACEHOLDER_M320");
        assert_eq!(event["extra"]["diagnosticsExcerpt"], "I1123 server ok");

        let preview = format_preview(&payload, true, 0);
        assert!(preview.contains("RecordAnalyticsEvent"));
        assert!(preview.contains("Produced a syntax error"));
        assert!(preview.contains("I1123 server ok"));
        assert!(preview.len() < crate::tool_text::TEXT_LIMIT);
    }

    #[test]
    fn checked_preview_keeps_full_cjk_plus_diagnostics_and_rejects_oversized() {
        let cat = find_category("code_broken").unwrap();
        let comment = "中".repeat(MAX_FEEDBACK_CHARS);
        let diagnostics = format!(
            "{}LAST-LINE",
            "x".repeat(MAX_DIAGNOSTIC_CHARS - "LAST-LINE".len())
        );
        let payload = build_request_payload(
            cat,
            &comment,
            Some("2.34.0"),
            None,
            Some(&diagnostics),
            1_763_820_000_000,
        );
        let preview = format_preview(&payload, true, 0);
        assert!(preview.len() > crate::tool_text::TEXT_LIMIT);
        let shown = checked_preview(preview).expect("fits within MAX_PREVIEW_BYTES");
        assert_eq!(shown.omitted_bytes, None);
        assert!(shown.text.contains("LAST-LINE"));

        let oversized = "a".repeat(MAX_PREVIEW_BYTES + 1);
        let err = checked_preview(oversized).unwrap_err();
        assert!(err.contains("too large to display in full"));
    }
}
