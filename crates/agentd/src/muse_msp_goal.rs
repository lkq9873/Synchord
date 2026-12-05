//! Muse Code's session goal over MSP (tdd SS3.18, SS4.6.2), in Synchord's
//! terms.
//!
//! Measured on Muse Code 1.3.0 (`muse-spark-1.2` at `minimal`):
//! `goal/set` on an idle session begins a step at once -- `turn/started`
//! arrives before the ack, which repeats its id -- and whenever a step ends
//! with the goal unfinished, Muse begins the next itself. The model finishes
//! the goal with its `update_goal` tool. Stopping a step pauses the goal;
//! `goal/resume` continues a paused goal, and also an active one a lost
//! process left idle. `goal/set` replaces a goal it finds. A verb with no
//! goal to act on is refused `missing_goal`, one the goal's state forbids
//! (pausing a finished goal) `invalid_goal_state`, both as `commandRejected`.

use serde_json::Value;
use synchord_protocol::{GoalStatus, RpcTransportError, SessionGoal, SessionGoalAction};

/// The goal block as Muse reports it -- `session/goalChanged`'s `goal`, a
/// resume snapshot's `state.goal` -- or `None` for no goal.
///
/// Muse carries the status verbatim and lets values outside its contract
/// through. One it reports as ended is no goal; one this build does not know
/// is still shown, as needing attention, rather than hidden.
pub(crate) fn muse_goal(value: &Value) -> Option<SessionGoal> {
    let objective = value.get("objective")?.as_str()?;
    let status = match value.get("status")?.as_str()? {
        "active" => GoalStatus::Active,
        "paused" => GoalStatus::Paused,
        "complete" => GoalStatus::Complete,
        "blocked" => GoalStatus::Blocked,
        "budget_limited" | "budgetLimited" => GoalStatus::BudgetLimited,
        "usage_limited" | "usageLimited" => GoalStatus::UsageLimited,
        "cleared" | "cancelled" | "superseded" | "abandoned" => return None,
        _ => GoalStatus::Blocked,
    };
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    Some(SessionGoal {
        objective: objective.to_owned(),
        status,
        // Muse's goal block reports progress, not usage.
        tokens_used: None,
        token_budget: None,
        time_used_seconds: None,
        percent_complete: value
            .get("percentComplete")
            .and_then(Value::as_u64)
            .and_then(|percent| u32::try_from(percent).ok()),
        current_work: text("currentWork"),
        next_work: text("nextWork"),
    })
}

/// A goal still in progress, which a new objective must not replace
/// silently (`SessionGoalAction::Set`).
pub(crate) fn unfinished(goal: Option<&SessionGoal>) -> bool {
    goal.is_some_and(|goal| goal.status != GoalStatus::Complete)
}

/// The MSP verb for a `/goal` action, with the objective it carries.
pub(crate) fn goal_command(
    action: SessionGoalAction,
) -> Result<(&'static str, Option<String>), String> {
    Ok(match action {
        SessionGoalAction::Set { objective } => {
            // Muse trims too and refuses what is left empty; refused here
            // first, with the command's own spelling.
            let objective = objective.trim();
            if objective.is_empty() {
                return Err("Say what the goal is: /goal <objective>".to_owned());
            }
            ("goal/set", Some(objective.to_owned()))
        }
        SessionGoalAction::Pause => ("goal/pause", None),
        SessionGoalAction::Resume => ("goal/resume", None),
        SessionGoalAction::Clear => ("goal/clear", None),
        // Muse Code 1.4: the same payload as `goal/set`, refused
        // `missing_goal` when there is none to change.
        SessionGoalAction::Edit { objective } => {
            let objective = objective.trim();
            if objective.is_empty() {
                return Err("Say what the goal is now: /goal edit <objective>".to_owned());
            }
            ("goal/edit", Some(objective.to_owned()))
        }
    })
}

/// Why Muse rejected a command, from the error's `data.reason`.
pub(crate) fn rejection(error: &RpcTransportError) -> Option<&str> {
    match error {
        RpcTransportError::Remote {
            data: Some(data), ..
        } => data.get("reason").and_then(Value::as_str),
        _ => None,
    }
}

/// Muse's refusal of a goal verb, in words that say what to do instead.
pub(crate) fn goal_refusal(method: &str, error: &RpcTransportError) -> String {
    match (rejection(error), method) {
        (Some("missing_goal"), _) => {
            "Muse Code has no goal in this conversation. Set one with /goal <objective>.".to_owned()
        }
        (Some("invalid_goal_state"), "goal/pause") => {
            "Muse Code can pause only a goal in progress.".to_owned()
        }
        (Some("invalid_goal_state"), "goal/resume") => {
            "Muse Code cannot resume this goal. Set a new one with /goal <objective>.".to_owned()
        }
        _ => format!("Muse Code refused the goal change: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The blocks Muse Code 1.3.0 sent on 2026-09-26: set, paused by a
    /// stop, finished by the model.
    #[test]
    fn a_goal_block_keeps_its_status_and_progress() {
        let goal = muse_goal(&json!({
            "objective": "Reply PONG", "percentComplete": 100, "status": "complete"
        }))
        .unwrap();
        assert_eq!(goal.objective, "Reply PONG");
        assert_eq!(goal.status, GoalStatus::Complete);
        assert_eq!(goal.percent_complete, Some(100));
        assert_eq!(goal.current_work, None);
        let paused = muse_goal(&json!({
            "objective": "Reply PONG", "percentComplete": 0, "status": "paused",
            "currentWork": " Reading the parser ", "nextWork": ""
        }))
        .unwrap();
        assert_eq!(paused.status, GoalStatus::Paused);
        assert_eq!(paused.percent_complete, Some(0));
        assert_eq!(paused.current_work.as_deref(), Some("Reading the parser"));
        assert_eq!(paused.next_work, None, "an empty description is none");
    }

    #[test]
    fn statuses_outside_the_contract_are_shown_or_ended_never_dropped_silently() {
        let status = |status: &str| {
            muse_goal(&json!({"objective": "x", "percentComplete": 250, "status": status}))
                .map(|goal| (goal.status, goal.percent_complete))
        };
        assert_eq!(
            status("budget_limited"),
            Some((GoalStatus::BudgetLimited, Some(250)))
        );
        assert_eq!(
            status("usage_limited").map(|(status, _)| status),
            Some(GoalStatus::UsageLimited)
        );
        assert_eq!(
            status("blocked").map(|(status, _)| status),
            Some(GoalStatus::Blocked)
        );
        for ended in ["cleared", "cancelled", "superseded", "abandoned"] {
            assert_eq!(status(ended), None, "{ended}");
        }
        assert_eq!(
            status("waiting_for_review").map(|(status, _)| status),
            Some(GoalStatus::Blocked),
            "an unknown status still shows, as needing attention"
        );
        assert_eq!(muse_goal(&Value::Null), None);
        assert_eq!(
            muse_goal(&json!({"objective": "x", "percentComplete": -1, "status": "active"}))
                .unwrap()
                .percent_complete,
            None
        );
    }

    #[test]
    fn each_action_is_its_own_verb_and_an_empty_objective_is_refused() {
        assert_eq!(
            goal_command(SessionGoalAction::Set {
                objective: "  Ship it \n".to_owned()
            }),
            Ok(("goal/set", Some("Ship it".to_owned())))
        );
        assert!(
            goal_command(SessionGoalAction::Set {
                objective: " \t".to_owned()
            })
            .unwrap_err()
            .contains("/goal <objective>")
        );
        assert_eq!(
            goal_command(SessionGoalAction::Pause),
            Ok(("goal/pause", None))
        );
        assert_eq!(
            goal_command(SessionGoalAction::Resume),
            Ok(("goal/resume", None))
        );
        assert_eq!(
            goal_command(SessionGoalAction::Clear),
            Ok(("goal/clear", None))
        );
    }

    /// The refusals Muse Code 1.3.0 answered on 2026-09-26.
    #[test]
    fn refusals_say_what_to_do_instead() {
        let refused = |reason: &str| RpcTransportError::Remote {
            code: -32030,
            message: format!("goal/pause command 01a0 rejected: {reason}"),
            data: Some(json!({"commandId": "01a0", "kind": "commandRejected",
                "reason": reason, "retryable": false})),
        };
        assert!(goal_refusal("goal/pause", &refused("missing_goal")).contains("no goal"));
        assert!(
            goal_refusal("goal/pause", &refused("invalid_goal_state"))
                .contains("only a goal in progress")
        );
        assert!(
            goal_refusal("goal/resume", &refused("invalid_goal_state"))
                .contains("/goal <objective>")
        );
        assert!(goal_refusal("goal/set", &refused("overloaded")).contains("overloaded"));
        assert_eq!(
            rejection(&RpcTransportError::ResponseDropped),
            None,
            "a lost connection is not a refusal"
        );
        assert!(unfinished(
            muse_goal(&json!({"objective": "x", "status": "paused", "percentComplete": 0}))
                .as_ref()
        ));
        assert!(!unfinished(
            muse_goal(&json!({"objective": "x", "status": "complete", "percentComplete": 100}))
                .as_ref()
        ));
        assert!(!unfinished(None));
    }
}
