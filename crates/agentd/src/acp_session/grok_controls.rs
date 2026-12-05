//! Grok Build's goal and its scheduled prompts (C9), measured on 1.0.41
//! through a loopback models endpoint on 2026-09-28
//! (a local measurement).
//!
//! Grok has no method for a goal: `/goal <objective>`, `/goal pause`, `/goal
//! resume` and `/goal clear` are prompts. Setting and resuming start work (a
//! model call); pausing and clearing answer without one. Cancelling a turn
//! pauses an active goal. Grok reports the goal as `goal_updated` in
//! `_x.ai/session_notification` -- again whenever its counters grow -- and
//! `cleared` when it ends.
//!
//! `/loop [interval] <prompt>` stays Grok's own prompt: its model schedules
//! the prompt with its `scheduler_create` tool. Grok announces a schedule in
//! `_x.ai/scheduled_task_created` (again for each one it restores when a
//! session loads), each run -- a subagent -- in `_x.ai/scheduled_task_fired`,
//! and its end in `_x.ai/scheduled_task_deleted`. `_x.ai/scheduler/delete
//! {sessionId, taskId}` ends one and answers `{result: {taskId, deleted}}`.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use synchord_protocol::{
    BackgroundTaskReference, GoalStatus, SessionEventKind, SessionGoal, SessionGoalAction,
    SessionTask, TurnId,
};
use tokio::time::{sleep, timeout};

use super::{AcpSession, grok_tasks};
use crate::tool_text::truncate_line;

/// A schedule's id in the task list, apart from the ids of Grok's commands.
pub(super) const SCHEDULE_PREFIX: &str = "loop:";
/// Grok keeps at most 50 schedules in a session.
const SCHEDULES_KEPT: usize = 50;
const SCHEDULE_ID_LIMIT: usize = 256;
/// A goal's counters alone reach the journal at most this often; a change of
/// state goes at once, and a turn's end writes what is left.
const GOAL_COUNTERS_EVERY: Duration = Duration::from_secs(5);
/// How long clearing a goal waits for the turn it stopped to end.
const STOPPED_TURN_WAIT: Duration = Duration::from_secs(15);
const CONTROL_CALL_WAIT: Duration = Duration::from_secs(30);
const WAIT_FOR_TURN: &str = "Wait for the current turn to end, or stop it, first.";

/// A prompt Grok runs on a schedule, as it announced it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Schedule {
    pub(super) prompt: String,
    /// Grok's own words for it, "every 1 minute".
    pub(super) every: String,
}

#[derive(Default)]
pub(super) struct Controls {
    schedules: BTreeMap<String, Schedule>,
    /// A goal whose counters alone changed, not yet journaled.
    goal_pending: Option<SessionGoal>,
    goal_written: Option<Instant>,
}

/// Grok's goal in Synchord's terms: `Some(None)` once it is cleared, `None`
/// for an update Synchord cannot read, which is recorded as it came.
pub(super) fn goal(update: &Value) -> Option<Option<SessionGoal>> {
    let status = match update.get("status")?.as_str()? {
        "cleared" => return Some(None),
        "active" => GoalStatus::Active,
        "user_paused" | "back_off_paused" | "no_progress_paused" | "infra_paused"
        | "doom_loop_paused" => GoalStatus::Paused,
        "blocked" => GoalStatus::Blocked,
        "budget_limited" => GoalStatus::BudgetLimited,
        "complete" => GoalStatus::Complete,
        _ => return None,
    };
    let objective = update
        .get("objective")?
        .as_str()
        .filter(|objective| !objective.trim().is_empty())?;
    let count = |key: &str| {
        update
            .get(key)
            .and_then(Value::as_i64)
            .and_then(|count| u64::try_from(count).ok())
    };
    // Why it stopped, in Grok's words; a running goal says nothing Synchord
    // can show as what it does now.
    let paused_because = (status != GoalStatus::Active)
        .then(|| update.get("pause_message").and_then(Value::as_str))
        .flatten()
        .filter(|message| !message.trim().is_empty())
        .map(|message| truncate_line(message.trim(), 2048));
    Some(Some(SessionGoal {
        objective: truncate_line(objective.trim(), 8 * 1024),
        status,
        tokens_used: count("tokens_used"),
        token_budget: count("token_budget").filter(|budget| *budget > 0),
        time_used_seconds: count("elapsed_ms").map(|elapsed| elapsed / 1000),
        percent_complete: None,
        current_work: paused_because,
        next_work: None,
    }))
}

/// Whether only a goal's counters moved: the same goal, in the same state.
fn counters_only(before: Option<&SessionGoal>, after: Option<&SessionGoal>) -> bool {
    match (before, after) {
        (Some(before), Some(after)) => {
            before.objective == after.objective
                && before.status == after.status
                && before.token_budget == after.token_budget
                && before.current_work == after.current_work
        }
        _ => false,
    }
}

/// The `/goal` prompt for `action`. Grok's own `--budget <tokens>` may end an
/// objective; `status` is not one, the goal shows above the composer.
pub(super) fn goal_prompt(action: &SessionGoalAction) -> Result<String, String> {
    Ok(match action {
        SessionGoalAction::Set { objective } => {
            let objective = objective.trim();
            if objective.is_empty() || objective.len() > 8 * 1024 || objective.contains('\0') {
                return Err("A goal needs an objective of at most 8 KiB.".to_owned());
            }
            if objective.eq_ignore_ascii_case("status") {
                return Err(
                    "The goal and its status show above the composer; /goal status sets no goal."
                        .to_owned(),
                );
            }
            format!("/goal {objective}")
        }
        SessionGoalAction::Pause => "/goal pause".to_owned(),
        SessionGoalAction::Resume => "/goal resume".to_owned(),
        SessionGoalAction::Clear => "/goal clear".to_owned(),
        SessionGoalAction::Edit { .. } => {
            return Err(
                "Grok Build cannot change a goal's objective: clear it and set a new one."
                    .to_owned(),
            );
        }
    })
}

/// A schedule Grok announced, or ended. `false`: the update names none.
pub(super) fn apply_schedule(schedules: &mut BTreeMap<String, Schedule>, update: &Value) -> bool {
    let Some(id) = update
        .get("task_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty() && id.len() <= SCHEDULE_ID_LIMIT)
    else {
        return false;
    };
    if update.get("sessionUpdate").and_then(Value::as_str) == Some("scheduled_task_deleted") {
        return schedules.remove(id).is_some();
    }
    let text = |key: &str, limit: usize| {
        update
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| truncate_line(text, limit))
    };
    let (Some(prompt), Some(every)) = (text("prompt", 8 * 1024), text("human_schedule", 256))
    else {
        return false;
    };
    if !schedules.contains_key(id) && schedules.len() >= SCHEDULES_KEPT {
        return false;
    }
    let schedule = Schedule { prompt, every };
    if schedules.get(id) == Some(&schedule) {
        return false;
    }
    schedules.insert(id.to_owned(), schedule);
    true
}

/// The task list: Grok's background commands, then its schedules. A schedule
/// is live until Grok ends it, and Stop ends it.
pub(super) fn tasks_view(
    commands: &[SessionTask],
    schedules: &BTreeMap<String, Schedule>,
) -> synchord_protocol::SessionTasks {
    let mut view = grok_tasks::view(commands);
    for (id, schedule) in schedules {
        let id = format!("{SCHEDULE_PREFIX}{id}");
        let description = truncate_line(&schedule.prompt, 512);
        view.items.push(SessionTask {
            model: None,
            reasoning_effort: None,
            id: id.clone(),
            description: description.clone(),
            kind: Some("loop".to_owned()),
            workflow_name: None,
            tool_call_id: None,
            origin_turn_id: None,
            status: Some("scheduled".to_owned()),
            backgrounded: Some(true),
            ambient: false,
            summary: Some(schedule.every.clone()),
            report: None,
            output_file: None,
            cwd: None,
            exit_code: None,
            duration_ms: None,
            usage: None,
            error: None,
            accepts_messages: false,
            retryable: false,
            resumable: false,
            pausable: false,
            closable: false,
        });
        view.live_background.push(BackgroundTaskReference {
            id,
            description,
            ambient: false,
        });
    }
    view
}

impl AcpSession {
    /// Grok's goal and schedule notifications. `false`: not one of them, or
    /// not one Synchord can read, which is recorded as it came.
    pub(super) async fn grok_control_update(&self, update: &Value) -> bool {
        match update.get("sessionUpdate").and_then(Value::as_str) {
            Some("goal_updated") => match goal(update) {
                Some(goal) => {
                    self.grok_goal_reported(goal).await;
                    true
                }
                None => false,
            },
            Some("scheduled_task_created" | "scheduled_task_fired" | "scheduled_task_deleted") => {
                if update.get("task_id").and_then(Value::as_str).is_none() {
                    return false;
                }
                // A run changes nothing the list shows; it is read all the same.
                let changed =
                    apply_schedule(&mut self.grok_controls.lock().await.schedules, update);
                if changed {
                    self.publish_grok_tasks().await;
                }
                true
            }
            _ => false,
        }
    }

    /// Journals a goal Grok reported: a change of state at once, counters at
    /// most every few seconds.
    async fn grok_goal_reported(&self, goal: Option<SessionGoal>) {
        let mut controls = self.grok_controls.lock().await;
        let written = self.snapshot.lock().await.goal.clone();
        if written == goal {
            controls.goal_pending = None;
            return;
        }
        if counters_only(written.as_ref(), goal.as_ref())
            && controls
                .goal_written
                .is_some_and(|at| at.elapsed() < GOAL_COUNTERS_EVERY)
        {
            controls.goal_pending = goal;
            return;
        }
        controls.goal_pending = None;
        controls.goal_written = Some(Instant::now());
        drop(controls);
        self.emit(None, SessionEventKind::GoalChanged { goal })
            .await;
    }

    /// Writes the counters a goal reported since it was last journaled.
    pub(super) async fn flush_grok_goal(&self) {
        let pending = {
            let mut controls = self.grok_controls.lock().await;
            let pending = controls.goal_pending.take();
            if pending.is_some() {
                controls.goal_written = Some(Instant::now());
            }
            pending
        };
        if let Some(goal) = pending
            && self.snapshot.lock().await.goal.as_ref() != Some(&goal)
        {
            self.emit(None, SessionEventKind::GoalChanged { goal: Some(goal) })
                .await;
        }
    }

    /// The task list as it stands, once at a time so a later list is never
    /// overtaken by an earlier one.
    pub(super) async fn publish_grok_tasks(&self) {
        let controls = self.grok_controls.lock().await;
        let commands = self.grok_tasks.lock().await.clone();
        let mut view = tasks_view(&commands, &controls.schedules);
        let (runs, live) = self.grok_runs.lock().await.view();
        view.items.extend(runs);
        view.live_background.extend(live);
        if let Ok(children) = self.grok_subagents.lock().await.as_ref() {
            let agents = super::grok_subagents::running_tasks(children);
            view.live_background
                .extend(agents.iter().map(|task| BackgroundTaskReference {
                    id: task.id.clone(),
                    description: task.description.clone(),
                    ambient: false,
                }));
            view.items.extend(agents);
        }
        self.emit(None, SessionEventKind::TasksChanged { tasks: view })
            .await;
        drop(controls);
    }

    /// Whether `task_id` names a schedule of this conversation.
    pub(super) async fn grok_schedule(&self, task_id: &str) -> Option<String> {
        let id = task_id.strip_prefix(SCHEDULE_PREFIX)?;
        self.grok_controls
            .lock()
            .await
            .schedules
            .contains_key(id)
            .then(|| id.to_owned())
    }

    /// Ends one of the conversation's schedules. Grok announces the end too.
    pub(super) async fn stop_grok_schedule(&self, id: &str) -> Result<bool, String> {
        let reply = timeout(
            CONTROL_CALL_WAIT,
            self.acp.call(
                "_x.ai/scheduler/delete",
                json!({"sessionId": self.acp_session_id.as_ref(), "taskId": id}),
            ),
        )
        .await
        .map_err(|_| "Grok Build did not answer whether it ended the schedule.".to_owned())?
        .map_err(|error| format!("Grok Build could not end the schedule: {error}"))?;
        let deleted = reply
            .pointer("/result/deleted")
            .or_else(|| reply.get("deleted"))
            .and_then(Value::as_bool)
            .ok_or("Grok Build did not say whether it ended the schedule.")?;
        // Gone either way: ended now, or already.
        if self
            .grok_controls
            .lock()
            .await
            .schedules
            .remove(id)
            .is_some()
        {
            self.publish_grok_tasks().await;
        }
        Ok(deleted)
    }

    /// `/goal` through the goal strip: Grok's prompts for it, each a turn of
    /// its own. Pausing a goal at work stops its turn, which is how Grok
    /// pauses one; clearing it then waits for that turn to end.
    pub(crate) async fn set_grok_goal(
        &self,
        action: SessionGoalAction,
    ) -> Result<Option<SessionGoal>, String> {
        let prompt = goal_prompt(&action)?;
        let goal = self.snapshot.lock().await.goal.clone();
        let running = self.current_turn.lock().await.clone();
        match &action {
            SessionGoalAction::Set { .. } => {
                if goal
                    .as_ref()
                    .is_some_and(|goal| goal.status != GoalStatus::Complete)
                {
                    return Err(
                        "Grok Build already has a goal in progress. Clear it first with /goal clear."
                            .to_owned(),
                    );
                }
                if running.is_some() {
                    return Err(WAIT_FOR_TURN.to_owned());
                }
            }
            SessionGoalAction::Pause => {
                if goal.as_ref().map(|goal| goal.status) != Some(GoalStatus::Active) {
                    return Err("Grok Build has no active goal to pause.".to_owned());
                }
                if let Some(turn) = running {
                    self.cancel_turn(&turn)
                        .await
                        .map_err(|error| format!("Grok Build could not stop the goal: {error}"))?;
                    return Ok(goal);
                }
            }
            SessionGoalAction::Resume => {
                if goal.is_none() {
                    return Err("Grok Build has no goal to resume.".to_owned());
                }
                if running.is_some() {
                    return Err(WAIT_FOR_TURN.to_owned());
                }
            }
            SessionGoalAction::Clear => {
                if goal.is_none() {
                    return Ok(None);
                }
                if let Some(turn) = running {
                    self.cancel_turn(&turn)
                        .await
                        .map_err(|error| format!("Grok Build could not stop the goal: {error}"))?;
                    self.turn_ended(&turn).await?;
                }
            }
            // `goal_prompt` has refused it already.
            SessionGoalAction::Edit { .. } => {}
        }
        let turn = crate::attachments::PreparedTurn::with_skill(prompt, Vec::new(), None)?
            .with_source(crate::TurnSource::UserAction);
        self.start_turn(turn).await.map_err(|error| {
            if error.contains("already running") {
                WAIT_FOR_TURN.to_owned()
            } else {
                error.to_owned()
            }
        })?;
        Ok(self.snapshot.lock().await.goal.clone())
    }

    async fn turn_ended(&self, turn: &TurnId) -> Result<(), String> {
        let deadline = Instant::now() + STOPPED_TURN_WAIT;
        while self.current_turn.lock().await.as_ref() == Some(turn) {
            if Instant::now() >= deadline {
                return Err(
                    "The goal's turn has not stopped yet; clear the goal once it has.".to_owned(),
                );
            }
            sleep(Duration::from_millis(50)).await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `goal_updated` Grok 1.0.41 sent, trimmed of the fields not read.
    fn update(status: &str) -> Value {
        json!({"sessionUpdate": "goal_updated", "goal_id": "d37a", "objective": "Say READY",
            "status": status, "phase": "executing", "token_budget": 100, "tokens_used": 12,
            "elapsed_ms": 1_500, "total_deliverables": 0, "last_event": "goal_created"})
    }

    #[test]
    fn grok_goals_read_as_synchord_goals() {
        let active = goal(&update("active")).unwrap().unwrap();
        assert_eq!(active.objective, "Say READY");
        assert_eq!(active.status, GoalStatus::Active);
        assert_eq!(active.tokens_used, Some(12));
        assert_eq!(active.token_budget, Some(100));
        assert_eq!(active.time_used_seconds, Some(1));
        assert_eq!(active.current_work, None);
        // Every one of Grok's pauses is a pause, with its reason.
        for paused in [
            "user_paused",
            "back_off_paused",
            "no_progress_paused",
            "infra_paused",
            "doom_loop_paused",
        ] {
            let mut value = update(paused);
            value["pause_message"] = json!("Goal evaluation failed after a bounded retry.");
            let read = goal(&value).unwrap().unwrap();
            assert_eq!(read.status, GoalStatus::Paused, "{paused}");
            assert_eq!(
                read.current_work.as_deref(),
                Some("Goal evaluation failed after a bounded retry.")
            );
        }
        assert_eq!(
            goal(&update("budget_limited")).unwrap().unwrap().status,
            GoalStatus::BudgetLimited
        );
        assert_eq!(
            goal(&update("complete")).unwrap().unwrap().status,
            GoalStatus::Complete
        );
        // Cleared, as Grok sends it: an empty objective.
        let mut cleared = update("cleared");
        cleared["objective"] = json!("");
        assert_eq!(goal(&cleared), Some(None));
        // Nothing read is not a cleared goal.
        assert_eq!(goal(&update("evaporated")), None);
        let mut nameless = update("active");
        nameless["objective"] = json!(" ");
        assert_eq!(goal(&nameless), None);
        assert_eq!(goal(&json!({"sessionUpdate": "goal_updated"})), None);
        // No budget is not a budget of zero.
        let mut unbounded = update("active");
        unbounded["token_budget"] = Value::Null;
        assert_eq!(goal(&unbounded).unwrap().unwrap().token_budget, None);
    }

    #[test]
    fn only_counters_moving_is_not_a_change_of_state() {
        let before = goal(&update("active")).unwrap();
        let mut later = update("active");
        later["tokens_used"] = json!(40);
        later["elapsed_ms"] = json!(9_000);
        assert!(counters_only(
            before.as_ref(),
            goal(&later).unwrap().as_ref()
        ));
        assert!(!counters_only(
            before.as_ref(),
            goal(&update("user_paused")).unwrap().as_ref()
        ));
        assert!(!counters_only(before.as_ref(), None));
        assert!(!counters_only(None, before.as_ref()));
    }

    #[test]
    fn goal_actions_become_grok_goal_prompts() {
        let set = |objective: &str| {
            goal_prompt(&SessionGoalAction::Set {
                objective: objective.to_owned(),
            })
        };
        assert_eq!(set("  fix the tests ").unwrap(), "/goal fix the tests");
        // Grok's own budget flag passes through.
        assert_eq!(
            set("fix the tests --budget 5000").unwrap(),
            "/goal fix the tests --budget 5000"
        );
        assert!(set("STATUS").is_err());
        assert!(set(" ").is_err());
        assert!(set(&"x".repeat(8 * 1024 + 1)).is_err());
        assert_eq!(
            goal_prompt(&SessionGoalAction::Pause).unwrap(),
            "/goal pause"
        );
        assert_eq!(
            goal_prompt(&SessionGoalAction::Resume).unwrap(),
            "/goal resume"
        );
        assert_eq!(
            goal_prompt(&SessionGoalAction::Clear).unwrap(),
            "/goal clear"
        );
    }

    /// Grok 1.0.41's schedule notifications from `/loop 60s C9-TICK`.
    #[test]
    fn schedules_follow_what_grok_announces() {
        let created = json!({"sessionUpdate": "scheduled_task_created",
            "task_id": "01a0e539", "prompt": "C9-TICK", "human_schedule": "every 1 minute",
            "next_fire_at": "2026-09-27T23:35:55.186996538+00:00"});
        let mut schedules = BTreeMap::new();
        assert!(apply_schedule(&mut schedules, &created));
        assert!(!apply_schedule(&mut schedules, &created), "announced again");
        let mut fired = created.clone();
        fired["sessionUpdate"] = json!("scheduled_task_fired");
        fired["next_fire_at"] = json!("2026-09-27T23:36:55.187964192+00:00");
        fired["subagent_id"] = json!("01a0e539-a433");
        assert!(
            !apply_schedule(&mut schedules, &fired),
            "a run changes nothing shown"
        );

        let view = tasks_view(&[], &schedules);
        assert_eq!(view.items.len(), 1);
        let item = &view.items[0];
        assert_eq!(item.id, "loop:01a0e539");
        assert_eq!(item.description, "C9-TICK");
        assert_eq!(item.summary.as_deref(), Some("every 1 minute"));
        assert_eq!(item.kind.as_deref(), Some("loop"));
        assert_eq!(item.status.as_deref(), Some("scheduled"));
        assert_eq!(view.live_background.len(), 1);
        assert_eq!(view.live_background[0].id, "loop:01a0e539");
        assert!(view.observing);

        let deleted = json!({"sessionUpdate": "scheduled_task_deleted",
            "task_id": "01a0e539", "reason": "deleted"});
        assert!(apply_schedule(&mut schedules, &deleted));
        assert!(!apply_schedule(&mut schedules, &deleted), "already gone");
        assert!(tasks_view(&[], &schedules).live_background.is_empty());

        // What names no schedule is not one.
        for broken in [
            json!({"sessionUpdate": "scheduled_task_created", "prompt": "x", "human_schedule": "y"}),
            json!({"sessionUpdate": "scheduled_task_created", "task_id": "a", "human_schedule": "y"}),
            json!({"sessionUpdate": "scheduled_task_created", "task_id": "a", "prompt": "x"}),
            json!({"sessionUpdate": "scheduled_task_created", "task_id": "a".repeat(300), "prompt": "x", "human_schedule": "y"}),
        ] {
            assert!(!apply_schedule(&mut schedules, &broken), "{broken}");
        }
        // Grok's limit, and never a known one dropped for a new one.
        for index in 0..SCHEDULES_KEPT {
            let mut next = created.clone();
            next["task_id"] = json!(format!("t{index}"));
            assert!(apply_schedule(&mut schedules, &next));
        }
        let mut over = created.clone();
        over["task_id"] = json!("one-too-many");
        assert!(!apply_schedule(&mut schedules, &over));
        let mut renamed = created.clone();
        renamed["task_id"] = json!("t0");
        renamed["prompt"] = json!("patched");
        assert!(apply_schedule(&mut schedules, &renamed));
        assert_eq!(schedules["t0"].prompt, "patched");
    }
}
