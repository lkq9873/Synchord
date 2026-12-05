//! Approving a plan. Claude Code's plan mode ends with `ExitPlanMode`, which
//! reaches the host as `can_use_tool` with `requires_user_interaction` and an
//! empty input: the plan is the session's plan file, which `get_plan` answers
//! as `{exists, content, path}` (2.1.289, measured 2026-10-04 through a
//! loopback model, a local measurement). Claude Code's
//! terminal offers to approve it and go on accepting edits on its own, asking
//! before each, or with every permission bypassed, or to keep planning with
//! words on what to change. An approval answers `allow` with a `setMode`
//! permission update for the session; Claude Code then reports its new mode
//! (`system` `status` with `permissionMode`).
use serde_json::{Value, json};
use synchord_protocol::{ApprovalDetail, ApprovalOption};

use super::{ClaudeSession, answer_permission, ask_desktop};

const ACCEPT_EDITS: &str = "plan_accept_edits";
const ASK_FIRST: &str = "plan_ask_before_edits";
const BYPASS: &str = "plan_bypass_permissions";
const KEEP_PLANNING: &str = "plan_keep_planning";

/// Claude Code's own words to the model for a tool use the person refused.
const REFUSED: &str = "The user doesn't want to proceed with this tool use. The tool use was rejected (eg. if it was a file edit, the new_string was NOT written to the file).";

impl ClaudeSession {
    /// The plan Claude Code asks to carry out: its plan file, or, from a
    /// version that still sent it, the tool's input.
    async fn plan_text(&self, input: &Value) -> Option<String> {
        if let Ok(answer) = self.call_control(json!({"subtype": "get_plan"})).await
            && answer.get("exists").and_then(Value::as_bool) == Some(true)
            && let Some(content) = answer.get("content").and_then(Value::as_str)
            && !content.trim().is_empty()
        {
            return Some(content.to_owned());
        }
        input
            .get("plan")
            .and_then(Value::as_str)
            .filter(|plan| !plan.trim().is_empty())
            .map(str::to_owned)
    }
}

fn option(option_id: &str, label: &str) -> ApprovalOption {
    ApprovalOption {
        option_id: option_id.to_owned(),
        label: label.to_owned(),
    }
}

/// The mode an approval leaves the session in, or none for keep planning.
fn chosen_mode(option_id: Option<&str>) -> Option<&'static str> {
    match option_id? {
        ACCEPT_EDITS => Some("acceptEdits"),
        ASK_FIRST => Some("default"),
        BYPASS => Some("bypassPermissions"),
        _ => None,
    }
}

/// What the model is told when the plan is not approved: Claude Code's own
/// words, with the person's when they gave some.
fn refusal(feedback: Option<&str>) -> String {
    match feedback.map(str::trim).filter(|words| !words.is_empty()) {
        Some(words) => format!("{REFUSED} To tell you how to proceed, the user said:\n{words}"),
        None => {
            format!(
                "{REFUSED} STOP what you are doing and wait for the user to tell you how to proceed."
            )
        }
    }
}

pub(super) async fn approve_plan(session: &ClaudeSession, request_id: String, request: &Value) {
    let tool_use_id = request
        .get("tool_use_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let input = request.get("input").cloned().unwrap_or_else(|| json!({}));
    let detail = ApprovalDetail {
        plan: session.plan_text(&input).await,
        feedback_option: Some(KEEP_PLANNING.to_owned()),
        ..ApprovalDetail::default()
    };
    let options = vec![
        option(ACCEPT_EDITS, "Approve and accept edits"),
        option(ASK_FIRST, "Approve and ask before edits"),
        option(BYPASS, "Approve and bypass permissions"),
        option(KEEP_PLANNING, "Keep planning"),
    ];
    let Some(response) = ask_desktop(
        session,
        &request_id,
        tool_use_id,
        "Approve the plan".to_owned(),
        options,
        Some(detail),
    )
    .await
    else {
        return;
    };
    let answer = match chosen_mode(response.option_id.as_deref()) {
        Some(mode) => json!({
            "behavior": "allow",
            "updatedInput": input,
            "updatedPermissions": [{"type": "setMode", "mode": mode, "destination": "session"}],
            "toolUseID": tool_use_id
        }),
        None => json!({
            "behavior": "deny",
            "message": refusal(response.feedback.as_deref()),
            "interrupt": false,
            "toolUseID": tool_use_id
        }),
    };
    answer_permission(session, request_id, answer).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_approval_names_the_mode_it_leaves_and_keep_planning_none() {
        assert_eq!(chosen_mode(Some(ACCEPT_EDITS)), Some("acceptEdits"));
        assert_eq!(chosen_mode(Some(ASK_FIRST)), Some("default"));
        assert_eq!(chosen_mode(Some(BYPASS)), Some("bypassPermissions"));
        assert_eq!(chosen_mode(Some(KEEP_PLANNING)), None);
        // Dismissed or unanswered: the plan is not approved.
        assert_eq!(chosen_mode(None), None);
        assert_eq!(chosen_mode(Some("allow_once")), None);
    }

    #[test]
    fn keep_planning_passes_the_persons_words_on() {
        assert!(
            refusal(Some("  Cover the empty list too.  "))
                .ends_with("To tell you how to proceed, the user said:\nCover the empty list too.")
        );
        assert!(refusal(Some("   ")).ends_with("wait for the user to tell you how to proceed."));
        assert!(refusal(None).starts_with(REFUSED));
    }
}
