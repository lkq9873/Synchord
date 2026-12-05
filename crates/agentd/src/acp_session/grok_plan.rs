//! Grok Build's plan approval (`_x.ai/exit_plan_mode`).
//!
//! Measured on WSL `grok 1.0.77` (50ca579fa996), 2026-11-17, by answering the
//! live request. The request is `{sessionId, toolCallId, planContent}`.
//! `{outcome: "approved"}` leaves plan mode and the model carries the plan
//! out. `{outcome: "request_changes", feedback}` stays in plan mode and the
//! model is told "The user wants to revise the plan. The user said:" plus
//! those words; with no `feedback` it asks what to change and then presents
//! the plan again. `{outcome: "abandoned"}` leaves plan mode and the model is
//! told not to call this again unless the person asks to re-enter plan mode.
//! `{outcome: "cancelled"}` is not an answer: on 1.0.77 it was read as another
//! revise, and the model asked again.
//!
//! 2.x asks the same way, of a plan file that begins with its name, a line
//! about it and its tasks, as YAML between two `---` lines (2.0.6).

use serde_json::{Value, json};
use synchord_protocol::{
    ApprovalDetail, ApprovalDismissNotification, ApprovalId, ApprovalOption, ApprovalRequest,
    ApprovalResponse, RpcRequest, SessionEventKind,
};

use super::AcpSession;

pub(super) const METHOD: &str = "_x.ai/exit_plan_mode";

const APPROVE: &str = "plan_approve";
const KEEP_PLANNING: &str = "plan_keep_planning";
const ABANDON: &str = "plan_abandon";
/// Shown on the card. The desktop already translates this title and
/// "Keep planning".
const TITLE: &str = "Approve the plan";
const PLAN_LIMIT: usize = 100_000;
const FEEDBACK_LIMIT: usize = 8_192;

fn option(option_id: &str, label: &str) -> ApprovalOption {
    ApprovalOption {
        option_id: option_id.to_owned(),
        label: label.to_owned(),
    }
}

fn bounded(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_owned()
    } else {
        text.chars().take(limit).collect()
    }
}

/// A one-line YAML value as 2.x writes it: plain, or quoted where it has to be.
fn scalar(value: &str) -> Option<String> {
    let value = value.trim();
    match value.chars().next()? {
        '"' => serde_json::from_str(value).ok(),
        '\'' => Some(
            value
                .strip_prefix('\'')?
                .strip_suffix('\'')?
                .replace("''", "'"),
        ),
        // A block, a list, a map, an alias: not one line's text.
        '|' | '>' | '[' | '{' | '&' | '*' | '!' | '%' | '@' | '`' | '#' => None,
        _ => Some(value.to_owned()),
    }
}

/// A 2.x plan as a person reads it: what it starts with goes, and its tasks
/// come after the plan as a list, since approving the plan approves them too.
/// `None` where any line of that start is not one 2.x is known to write: the
/// plan is shown as it came, and nothing in it is left out.
fn without_front_matter(plan: &str) -> Option<String> {
    let (head, body) = plan.strip_prefix("---\n")?.split_once("\n---\n")?;
    let mut tasks = Vec::new();
    let mut in_tasks = false;
    for line in head.lines() {
        let text = line.trim_start();
        match (line.len() - text.len(), text) {
            (0, "todos:") => in_tasks = true,
            (0, "todos: []") => in_tasks = false,
            (2, "[]") if in_tasks => {}
            (2, text) if in_tasks => {
                scalar(text.strip_prefix("- id:")?)?;
            }
            (4, text) if in_tasks && text.starts_with("status:") => {}
            (4, text) if in_tasks => tasks.push(scalar(text.strip_prefix("content:")?)?),
            (0, text) => {
                let (name, value) = text.split_once(':')?;
                if !matches!(name, "name" | "overview" | "isProject") {
                    return None;
                }
                scalar(value)?;
                in_tasks = false;
            }
            _ => return None,
        }
    }
    let mut readable = body.trim_start_matches('\n').to_owned();
    if !tasks.is_empty() {
        readable.truncate(readable.trim_end().len());
        readable.push_str("\n\n---\n");
        for task in tasks {
            readable.push_str(&format!("\n- [ ] {}", task.replace('\n', " ")));
        }
    }
    Some(readable)
}

/// The card the desktop already renders for a plan: the plan text, and the
/// option that carries the person's words.
pub(super) fn card(params: &Value) -> (String, Vec<ApprovalOption>, ApprovalDetail) {
    let plan = params
        .get("planContent")
        .and_then(Value::as_str)
        .unwrap_or("");
    let readable = without_front_matter(plan);
    let plan = readable.as_deref().unwrap_or(plan);
    let detail = ApprovalDetail {
        plan: Some(bounded(plan, PLAN_LIMIT)),
        feedback_option: Some(KEEP_PLANNING.to_owned()),
        ..ApprovalDetail::default()
    };
    let options = vec![
        option(APPROVE, "Approve"),
        option(KEEP_PLANNING, "Keep planning"),
        option(ABANDON, "Abandon"),
    ];
    (TITLE.to_owned(), options, detail)
}

/// What Grok deserializes. A missing choice stays in plan mode. It is never
/// `cancelled`.
pub(super) fn reply(response: &ApprovalResponse) -> Value {
    match response.option_id.as_deref() {
        Some(APPROVE) => json!({"outcome": "approved"}),
        Some(ABANDON) => json!({"outcome": "abandoned"}),
        // Keep planning, or Esc with no choice. An option this card did not
        // offer does not carry the words: only Keep planning does.
        Some(KEEP_PLANNING) | None => changes(response.feedback.as_deref()),
        Some(_) => json!({"outcome": "request_changes"}),
    }
}

fn changes(feedback: Option<&str>) -> Value {
    match feedback
        .map(str::trim)
        .filter(|words| !words.is_empty())
        .map(|words| bounded(words, FEEDBACK_LIMIT))
    {
        Some(feedback) => json!({"outcome": "request_changes", "feedback": feedback}),
        None => json!({"outcome": "request_changes"}),
    }
}

impl AcpSession {
    /// Ask with the plan card, off the inbox loop, and answer Grok.
    pub(super) async fn grok_exit_plan_mode(&self, request: RpcRequest) {
        let ours = request.params.get("sessionId").and_then(Value::as_str)
            == Some(self.acp_session_id.as_ref());
        if !ours {
            let _ = self
                .acp
                .respond_error(
                    request.id,
                    -32602,
                    "This plan is for a different Grok Build session".to_owned(),
                )
                .await;
            return;
        }
        let Some(turn_id) = self.current_turn.lock().await.clone() else {
            // Nothing to show it on. Staying in plan mode does not approve it.
            let _ = self
                .acp
                .respond_success(request.id, json!({"outcome": "request_changes"}))
                .await;
            return;
        };
        let (title, options, detail) = card(&request.params);
        let approval_id = ApprovalId::new();
        self.emit(
            Some(turn_id.clone()),
            SessionEventKind::ApprovalRequested {
                approval_id: approval_id.clone(),
                title: title.clone(),
                options: options.clone(),
                detail: Some(detail.clone()),
            },
        )
        .await;
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
        self.pending_permissions
            .lock()
            .await
            .insert(approval_id.clone(), cancel_tx);
        let session = self.clone();
        let request_id = request.id.clone();
        tokio::spawn(async move {
            let ask = session.desktop.call(
                "approval.request",
                serde_json::to_value(ApprovalRequest {
                    session_id: session.id().await,
                    turn_id,
                    approval_id: approval_id.clone(),
                    title,
                    options,
                    detail: Some(detail),
                })
                .expect("plan approval serializes"),
            );
            let cancelled = tokio::select! {
                biased;
                _ = cancel_rx => true,
                response = ask => {
                    let response = response
                        .ok()
                        .and_then(|value| serde_json::from_value::<ApprovalResponse>(value).ok())
                        .unwrap_or(ApprovalResponse {
                            option_id: None,
                            feedback: None,
                        });
                    let _ = session
                        .acp
                        .respond_success(request_id.clone(), reply(&response))
                        .await;
                    false
                }
            };
            session
                .pending_permissions
                .lock()
                .await
                .remove(&approval_id);
            if cancelled {
                // The turn is already being cancelled. `outcome: cancelled`
                // would send Grok back into revising the plan.
                if let Err(error) = session
                    .desktop
                    .notify(
                        "approval.dismiss",
                        serde_json::to_value(ApprovalDismissNotification { approval_id })
                            .expect("approval dismiss notifications serialize"),
                    )
                    .await
                {
                    eprintln!("failed to dismiss a Grok plan approval: {error}");
                }
                let _ = session
                    .acp
                    .respond_error(request_id, -32800, "The turn was cancelled".to_owned())
                    .await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(option_id: Option<&str>, feedback: Option<&str>) -> ApprovalResponse {
        ApprovalResponse {
            option_id: option_id.map(str::to_owned),
            feedback: feedback.map(str::to_owned),
        }
    }

    fn plan() -> Value {
        json!({
            "sessionId": "sess",
            "toolCallId": "call-1",
            "planContent": "Create hi.txt containing hi.\n"
        })
    }

    #[test]
    fn the_card_is_the_plans_own_with_keep_planning_carrying_the_words() {
        let (title, options, detail) = card(&plan());
        assert_eq!(title, "Approve the plan");
        assert_eq!(
            options
                .iter()
                .map(|option| option.label.as_str())
                .collect::<Vec<_>>(),
            vec!["Approve", "Keep planning", "Abandon"]
        );
        assert_eq!(
            detail.plan.as_deref(),
            Some("Create hi.txt containing hi.\n")
        );
        assert_eq!(detail.feedback_option.as_deref(), Some(KEEP_PLANNING));
        assert_eq!(options[1].option_id, KEEP_PLANNING);
    }

    fn shown(plan: &str) -> String {
        card(&json!({"planContent": plan})).2.plan.unwrap()
    }

    /// The plans 2.0.6 sent: one with two tasks and a rule of its own, and one
    /// with none.
    #[test]
    fn a_2x_plan_is_shown_with_its_tasks_and_without_its_heading() {
        let with_tasks = "---\nname: Probe plan\noverview: \"Adds a line: a probe.\"\ntodos:\n  - id: add-line\n    content: \"Add the line: \\\"two\\\"\"\n    status: pending\n  - id: check\n    content: Check it\n    status: pending\nisProject: false\n---\n\n# Probe plan\n\nAdd one line to `README.md`.\n\n---\n\n## Later\n\nNothing.\n";
        assert_eq!(
            shown(with_tasks),
            "# Probe plan\n\nAdd one line to `README.md`.\n\n---\n\n## Later\n\nNothing.\n\n---\n\n- [ ] Add the line: \"two\"\n- [ ] Check it"
        );
        let without = "---\nname: Probe plan\noverview: A probe.\ntodos:\n  []\nisProject: false\n---\n\n# Probe plan\n\nAdd one line to README.md.";
        assert_eq!(shown(without), "# Probe plan\n\nAdd one line to README.md.");
    }

    /// Approving a plan approves all of it, so what cannot be read for sure is
    /// shown as it came: 1.x's plans, and a start 2.x is not known to write.
    #[test]
    fn a_plan_not_written_that_way_is_shown_as_it_came() {
        let head = |middle: &str| format!("---\nname: A plan\n{middle}---\n\n# A plan\n");
        for plan in [
            "Create hi.txt containing hi.\n".to_owned(),
            "# A plan\n\n---\n\nMore.\n\n---\n".to_owned(),
            "---\n\nA rule first, then the plan.\n\n---\n\nAnd its end.\n".to_owned(),
            head("danger: run this too\n"),
            head("overview: >-\n  A line\n  and another.\n"),
            head("todos:\n  - id: a\n    content: |\n      Two\n      lines\n"),
            head("todos:\n  - id: a\n    content: Do it\n    command: rm -r build\n"),
            head("todos:\n  - content: Do it\n"),
            head("todos: [a, b]\n"),
        ] {
            assert_eq!(shown(&plan), plan);
        }
        // Quoted the other way, and with an apostrophe, it is still one line.
        assert_eq!(
            shown(&head("todos:\n  - id: 'a'\n    content: 'It''s done'\n")),
            "# A plan\n\n---\n\n- [ ] It's done"
        );
    }

    #[test]
    fn an_empty_plan_is_still_shown() {
        let (_, _, detail) = card(&json!({"sessionId": "sess", "toolCallId": "call-1"}));
        assert_eq!(detail.plan.as_deref(), Some(""));
    }

    #[test]
    fn approve_keep_planning_and_abandon_use_the_measured_answers() {
        assert_eq!(
            reply(&response(Some(APPROVE), Some("ignored"))),
            json!({"outcome": "approved"})
        );
        assert_eq!(
            reply(&response(
                Some(KEEP_PLANNING),
                Some("  Use hello, not hi.  ")
            )),
            json!({"outcome": "request_changes", "feedback": "Use hello, not hi."})
        );
        assert_eq!(
            reply(&response(Some(KEEP_PLANNING), Some("   "))),
            json!({"outcome": "request_changes"})
        );
        assert_eq!(
            reply(&response(Some(KEEP_PLANNING), None)),
            json!({"outcome": "request_changes"})
        );
        assert_eq!(
            reply(&response(Some(ABANDON), None)),
            json!({"outcome": "abandoned"})
        );
    }

    #[test]
    fn dismissing_the_card_is_not_cancelled() {
        for response in [
            response(None, None),
            response(None, Some("   ")),
            response(Some("allow_once"), Some("no")),
        ] {
            let answer = reply(&response);
            assert_eq!(answer, json!({"outcome": "request_changes"}));
            assert_ne!(
                answer.get("outcome").and_then(Value::as_str),
                Some("cancelled")
            );
        }
    }
}
