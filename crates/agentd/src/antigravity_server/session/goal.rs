//! Antigravity's native `/goal` mode, bridged to Synchord's `SessionGoal`.
//!
//! Antigravity's language server exposes `/goal` as a system slash command with
//! no separate goal RPCs: starting `/goal <objective>` installs a stop hook that
//! continues execution automatically until the model emits
//! `<!-- GOAL_COMPLETE -->` or `<!-- GOAL_CANCELLED -->`. The server reports
//! live goal state in `StreamAgentStateUpdates` under
//! `update.accumulatedSectionsUpdate.accumulatedSections` (`active_goal` and
//! `all_goals`). Cancelling an invocation stops execution while keeping
//! `active_goal` attached to the conversation, which allows pausing and later
//! resuming; clearing an unfinished goal asks the model to stop it with
//! `<!-- GOAL_CANCELLED -->`.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde_json::Value;
use synchord_protocol::{GoalStatus, SessionEventKind, SessionGoal, SessionGoalAction, TurnId};
use tokio::time::sleep;

use super::{ServerSession, shared, standing};
use crate::attachments::NativeTurn;
use crate::tool_text::truncate_line;

const MAX_OBJECTIVE_BYTES: usize = 8 * 1024;
const STOPPED_TURN_WAIT: Duration = Duration::from_secs(15);
const WAIT_FOR_TURN: &str = "Wait for the current turn to end, or stop it, first.";
const RESUME_PROMPT: &str = "Continue working on the current goal until it is complete.";
const CANCEL_PROMPT: &str = "Cancel and stop the current goal immediately. Do not run any tools; acknowledge with <!-- GOAL_CANCELLED -->.";

#[derive(Default)]
pub(super) struct State {
    /// Native item id (e.g. `"goal-0"`) of the goal currently tracked.
    tracked_id: Option<String>,
    /// Native item id paused by Synchord while the server still keeps it active.
    paused_id: Option<String>,
    /// Restored snapshot was `Paused`, waiting for the first frame to name its id.
    restored_paused: bool,
    /// Restored snapshot showed a goal (active, paused or complete).
    restored_visible: bool,
    /// Native item id already dismissed or cancelled so later frames do not resurrect it.
    dismissed_id: Option<String>,
    /// A `/goal` turn was just started and no frame has announced the new id yet.
    pending_set: Option<PendingSet>,
}

struct PendingSet {
    previous_id: Option<String>,
}

#[derive(Debug, Eq, PartialEq)]
enum ObservedGoal {
    None,
    Active { id: String, objective: String },
    Completed { id: String, objective: String },
    Cancelled { id: String },
}

impl State {
    pub(super) fn from_snapshot(goal: Option<&SessionGoal>) -> Self {
        match goal {
            Some(goal) => Self {
                restored_paused: goal.status == GoalStatus::Paused,
                restored_visible: true,
                ..Self::default()
            },
            None => Self::default(),
        }
    }

    fn apply(
        &mut self,
        update: &Value,
        current: Option<&SessionGoal>,
    ) -> Option<Option<SessionGoal>> {
        let observed = parse_sections(update)?;
        let next = match observed {
            ObservedGoal::Active { id, objective } => {
                if self
                    .pending_set
                    .as_ref()
                    .is_some_and(|pending| pending.previous_id.as_deref() == Some(id.as_str()))
                {
                    return None;
                }
                self.pending_set = None;
                self.tracked_id = Some(id.clone());
                self.dismissed_id = None;
                self.restored_visible = false;
                if self.restored_paused {
                    self.paused_id = Some(id.clone());
                    self.restored_paused = false;
                }
                let status = if self.paused_id.as_deref() == Some(id.as_str()) {
                    GoalStatus::Paused
                } else {
                    GoalStatus::Active
                };
                Some(build_goal(objective, status))
            }
            ObservedGoal::Completed { id, objective } => {
                if self
                    .pending_set
                    .as_ref()
                    .is_some_and(|pending| pending.previous_id.as_deref() == Some(id.as_str()))
                {
                    return None;
                }
                if self.dismissed_id.as_deref() == Some(id.as_str()) {
                    return None;
                }
                let visible = self.pending_set.is_some()
                    || self.tracked_id.as_deref() == Some(id.as_str())
                    || self.restored_visible;
                if !visible {
                    self.dismissed_id = Some(id);
                    return None;
                }
                self.pending_set = None;
                self.paused_id = None;
                self.restored_paused = false;
                self.restored_visible = false;
                self.tracked_id = Some(id);
                Some(build_goal(objective, GoalStatus::Complete))
            }
            ObservedGoal::Cancelled { id } => {
                if self
                    .pending_set
                    .as_ref()
                    .is_some_and(|pending| pending.previous_id.as_deref() == Some(id.as_str()))
                {
                    return None;
                }
                self.pending_set = None;
                self.tracked_id = None;
                self.paused_id = None;
                self.restored_paused = false;
                self.restored_visible = false;
                self.dismissed_id = Some(id);
                None
            }
            ObservedGoal::None => {
                if self.pending_set.is_some() {
                    return None;
                }
                self.tracked_id = None;
                self.paused_id = None;
                self.restored_paused = false;
                self.restored_visible = false;
                None
            }
        };
        if current == next.as_ref() {
            None
        } else {
            Some(next)
        }
    }
}

fn build_goal(objective: String, status: GoalStatus) -> SessionGoal {
    SessionGoal {
        objective: truncate_line(objective.trim(), MAX_OBJECTIVE_BYTES),
        status,
        tokens_used: None,
        token_budget: None,
        time_used_seconds: None,
        percent_complete: None,
        current_work: None,
        next_work: None,
    }
}

fn parse_sections(update: &Value) -> Option<ObservedGoal> {
    let sections_update = update.get("accumulatedSectionsUpdate")?;
    let Some(sections) = sections_update
        .get("accumulatedSections")
        .and_then(Value::as_array)
    else {
        return Some(ObservedGoal::None);
    };

    if let Some(active_section) = sections
        .iter()
        .find(|section| section["key"].as_str() == Some("active_goal"))
        && let Some(items) = active_section["items"].as_array()
        && let Some(item) = latest_goal_item(items)
        && let Some(id) = goal_item_id(item)
        && let Some(objective) = goal_item_objective(item)
    {
        return Some(ObservedGoal::Active { id, objective });
    }

    if let Some(all_section) = sections
        .iter()
        .find(|section| section["key"].as_str() == Some("all_goals"))
        && let Some(items) = all_section["items"].as_array()
        && let Some(item) = latest_goal_item(items)
        && let Some(id) = goal_item_id(item)
    {
        let icon = item.pointer("/renderInfo/icon").and_then(Value::as_str);
        let markdown = item
            .pointer("/renderInfo/markdown")
            .and_then(Value::as_str)
            .unwrap_or("");
        if icon == Some("cancel") || markdown.starts_with("**[Cancelled]**") {
            return Some(ObservedGoal::Cancelled { id });
        }
        if let Some(objective) = goal_item_objective(item) {
            if icon == Some("check_circle") || markdown.starts_with("**[Completed]**") {
                return Some(ObservedGoal::Completed { id, objective });
            }
            if icon == Some("progress_activity") || markdown.starts_with("**[Active]**") {
                return Some(ObservedGoal::Active { id, objective });
            }
        }
    }

    Some(ObservedGoal::None)
}

fn latest_goal_item(items: &[Value]) -> Option<&Value> {
    items
        .iter()
        .enumerate()
        .max_by_key(|(pos, item)| {
            let num = goal_item_id(item).and_then(|id| goal_number(&id));
            (num, *pos)
        })
        .map(|(_, item)| item)
}

fn goal_number(id: &str) -> Option<u64> {
    id.strip_prefix("goal-")?.parse::<u64>().ok()
}

fn goal_item_id(item: &Value) -> Option<String> {
    item.get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty() && id.len() <= 256)
        .map(str::to_owned)
}

fn goal_item_objective(item: &Value) -> Option<String> {
    let raw = item
        .pointer("/renderInfo/label")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            item.pointer("/renderInfo/markdown")
                .and_then(Value::as_str)
                .map(|md| {
                    let trimmed = md.trim();
                    for prefix in ["**[Active]**", "**[Completed]**", "**[Cancelled]**"] {
                        if let Some(rest) = trimmed.strip_prefix(prefix) {
                            return rest.trim();
                        }
                    }
                    trimmed
                })
                .filter(|s| !s.is_empty())
        })?;
    Some(truncate_line(raw, MAX_OBJECTIVE_BYTES))
}

fn plain_turn(display_prompt: String, prompt: String) -> NativeTurn {
    NativeTurn {
        display_prompt,
        skill: None,
        prompt,
        attachments: Vec::new(),
        origin: None,
        allow_commands: true,
        images: Vec::new(),
        files: Vec::new(),
        team_context: None,
        model_for_turn: None,
    }
}

fn validate_objective(objective: &str) -> Result<String, String> {
    let trimmed = objective.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_OBJECTIVE_BYTES || trimmed.contains('\0') {
        return Err("A goal needs an objective of at most 8 KiB.".to_owned());
    }
    Ok(trimmed.to_owned())
}

impl ServerSession {
    /// Reflect `accumulatedSectionsUpdate` from Antigravity's state stream.
    pub(super) async fn observe_goal(&self, update: &Value) {
        if self.side_parent.is_some() {
            return;
        }
        let mut state = self.goal.lock().await;
        let current = self.snapshot.lock().await.goal.clone();
        if let Some(goal) = state.apply(update, current.as_ref()) {
            self.emit(None, SessionEventKind::GoalChanged { goal })
                .await;
        }
    }

    /// Clear any local pause state when the user sends a regular model turn,
    /// because Antigravity's native goal stop hook runs on the next turn.
    pub(super) async fn unpause_goal_for_turn(&self) {
        if self.side_parent.is_some() {
            return;
        }
        let mut goal = self.goal.lock().await;
        if goal.paused_id.is_none() && !goal.restored_paused {
            return;
        }
        goal.paused_id = None;
        goal.restored_paused = false;
        let next = self
            .snapshot
            .lock()
            .await
            .goal
            .clone()
            .filter(|g| g.status == GoalStatus::Paused)
            .map(|mut g| {
                g.status = GoalStatus::Active;
                g
            });
        if let Some(active) = next {
            self.emit(None, SessionEventKind::GoalChanged { goal: Some(active) })
                .await;
        }
    }

    /// Drop an unconfirmed optimistic `/goal` pending marker when a turn ends
    /// without the server ever announcing an active or completed goal.
    pub(super) async fn finish_pending_goal(&self) {
        let mut goal = self.goal.lock().await;
        let had_pending = goal.pending_set.take().is_some() && goal.tracked_id.is_none();
        if had_pending && self.snapshot.lock().await.goal.is_some() {
            self.emit(None, SessionEventKind::GoalChanged { goal: None })
                .await;
        }
    }

    pub(crate) async fn set_goal(
        &self,
        action: SessionGoalAction,
    ) -> Result<Option<SessionGoal>, String> {
        if self.closing.load(Ordering::Acquire) {
            return Err("Antigravity conversation is closed".into());
        }
        if self.side_parent.is_some() {
            return Err("Antigravity side conversations do not support goals.".into());
        }
        let current = self.snapshot.lock().await.goal.clone();
        let running = self.active.lock().await.as_ref().map(|a| a.id.clone());
        let local_running = self.local_turn.lock().await.is_some();

        match action {
            SessionGoalAction::Set { objective } => {
                let objective = validate_objective(&objective)?;
                if current
                    .as_ref()
                    .is_some_and(|goal| goal.status != GoalStatus::Complete)
                {
                    return Err(
                        "Antigravity already has a goal in progress. Clear it first with /goal clear."
                            .to_owned(),
                    );
                }
                if running.is_some() || local_running {
                    return Err(WAIT_FOR_TURN.to_owned());
                }
                let has_goal = self
                    .catalog()
                    .await?
                    .iter()
                    .any(|entry| entry.skill.entry.invocation.name == "goal");
                if !has_goal {
                    return Err("This Antigravity version does not offer /goal.".to_owned());
                }
                {
                    let mut state = self.goal.lock().await;
                    let previous_id = state
                        .tracked_id
                        .clone()
                        .or_else(|| state.dismissed_id.clone());
                    state.pending_set = Some(PendingSet { previous_id });
                    state.paused_id = None;
                    state.restored_paused = false;
                }
                let prompt = format!("/goal {objective}");
                let turn = plain_turn(prompt.clone(), prompt);
                if let Err(error) = self.start_turn_inner(turn, false).await {
                    self.goal.lock().await.pending_set = None;
                    return Err(if error.contains("already running") {
                        WAIT_FOR_TURN.to_owned()
                    } else {
                        error
                    });
                }
                // Hold the goal lock across the check and emit so a concurrent
                // stream frame cannot be overwritten by an optimistic Active.
                {
                    let state = self.goal.lock().await;
                    if state.pending_set.is_some() {
                        let active = build_goal(objective, GoalStatus::Active);
                        self.emit(None, SessionEventKind::GoalChanged { goal: Some(active) })
                            .await;
                    }
                }
                Ok(self.snapshot.lock().await.goal.clone())
            }
            SessionGoalAction::Pause => {
                let Some(mut goal) = current.filter(|goal| goal.status == GoalStatus::Active)
                else {
                    return Err("Antigravity has no active goal to pause.".to_owned());
                };
                if let Some(turn_id) = running {
                    self.cancel_turn(&turn_id)
                        .await
                        .map_err(|error| format!("Antigravity could not stop the goal: {error}"))?;
                }
                {
                    let mut state = self.goal.lock().await;
                    state.pending_set = None;
                    if let Some(id) = state.tracked_id.clone() {
                        state.paused_id = Some(id);
                    } else {
                        state.restored_paused = true;
                    }
                    goal.status = GoalStatus::Paused;
                    self.emit(
                        None,
                        SessionEventKind::GoalChanged {
                            goal: Some(goal.clone()),
                        },
                    )
                    .await;
                }
                Ok(Some(goal))
            }
            SessionGoalAction::Resume => {
                let Some(goal) = current.filter(|goal| goal.status != GoalStatus::Complete) else {
                    return Err("Antigravity has no goal to resume.".to_owned());
                };
                if running.is_some() || local_running {
                    return Err(WAIT_FOR_TURN.to_owned());
                }
                let prev_paused = {
                    let mut state = self.goal.lock().await;
                    let prev = (state.paused_id.take(), state.restored_paused);
                    state.restored_paused = false;
                    if goal.status != GoalStatus::Active {
                        let mut active = goal.clone();
                        active.status = GoalStatus::Active;
                        self.emit(None, SessionEventKind::GoalChanged { goal: Some(active) })
                            .await;
                    }
                    prev
                };
                let turn = plain_turn("/goal resume".to_owned(), RESUME_PROMPT.to_owned());
                if let Err(error) = self.start_turn_inner(turn, false).await {
                    let mut state = self.goal.lock().await;
                    state.paused_id = prev_paused.0;
                    state.restored_paused = prev_paused.1;
                    if goal.status != GoalStatus::Active {
                        self.emit(None, SessionEventKind::GoalChanged { goal: Some(goal) })
                            .await;
                    }
                    return Err(if error.contains("already running") {
                        WAIT_FOR_TURN.to_owned()
                    } else {
                        error
                    });
                }
                Ok(self.snapshot.lock().await.goal.clone())
            }
            SessionGoalAction::Clear => {
                let Some(goal) = current else {
                    return Ok(None);
                };
                if goal.status == GoalStatus::Complete {
                    {
                        let mut state = self.goal.lock().await;
                        state.dismissed_id = state.tracked_id.take();
                        state.paused_id = None;
                        state.restored_paused = false;
                        state.restored_visible = false;
                        state.pending_set = None;
                        self.emit(None, SessionEventKind::GoalChanged { goal: None })
                            .await;
                    }
                    return Ok(None);
                }
                if local_running {
                    return Err(WAIT_FOR_TURN.to_owned());
                }
                if let Some(turn_id) = running {
                    self.cancel_turn(&turn_id)
                        .await
                        .map_err(|error| format!("Antigravity could not stop the goal: {error}"))?;
                    self.wait_goal_turn_ended(&turn_id).await?;
                }
                let turn = plain_turn("/goal clear".to_owned(), CANCEL_PROMPT.to_owned());
                self.start_turn_inner(turn, false).await.map_err(|error| {
                    if error.contains("already running") {
                        WAIT_FOR_TURN.to_owned()
                    } else {
                        error
                    }
                })?;
                Ok(self.snapshot.lock().await.goal.clone())
            }
            SessionGoalAction::Edit { .. } => Err(
                "Antigravity cannot change a goal's objective: clear it and set a new one."
                    .to_owned(),
            ),
        }
    }

    async fn wait_goal_turn_ended(&self, turn_id: &TurnId) -> Result<(), String> {
        let deadline = Instant::now() + STOPPED_TURN_WAIT;
        loop {
            let still_active = self
                .active
                .lock()
                .await
                .as_ref()
                .is_some_and(|a| &a.id == turn_id);
            if !still_active {
                let server_idle = match shared().client().await {
                    Ok(client) => standing(&client, &self.native_id)
                        .await
                        .is_ok_and(|(_, idle)| idle),
                    Err(_) => false,
                };
                if server_idle {
                    return Ok(());
                }
            }
            if Instant::now() >= deadline {
                return Err(
                    "The goal's turn has not stopped yet; clear the goal once it has.".to_owned(),
                );
            }
            sleep(Duration::from_millis(50)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn active_frame(id: &str, objective: &str) -> Value {
        json!({
            "accumulatedSectionsUpdate": {
                "accumulatedSections": [
                    {
                        "key": "active_goal",
                        "title": "Active Goal",
                        "locations": ["RENDER_LOCATION_ABOVE_INPUT"],
                        "items": [{
                            "id": id,
                            "renderInfo": { "label": objective, "markdown": objective }
                        }]
                    },
                    {
                        "key": "all_goals",
                        "title": "Goal",
                        "locations": ["RENDER_LOCATION_SIDE_PANEL"],
                        "items": [{
                            "id": id,
                            "renderInfo": {
                                "label": objective,
                                "markdown": format!("**[Active]** {objective}"),
                                "icon": "progress_activity"
                            }
                        }]
                    }
                ]
            }
        })
    }

    fn terminal_frame(items: Value) -> Value {
        json!({
            "accumulatedSectionsUpdate": {
                "accumulatedSections": [
                    {
                        "key": "all_goals",
                        "title": "Goal",
                        "locations": ["RENDER_LOCATION_SIDE_PANEL"],
                        "items": items
                    }
                ]
            }
        })
    }

    #[test]
    fn goal_lifecycle_active_complete_dismiss_and_cancel() {
        let mut state = State::default();

        // Unrelated frames without accumulatedSectionsUpdate do nothing.
        assert_eq!(
            state.apply(&json!({"status": "CASCADE_RUN_STATUS_IDLE"}), None),
            None
        );

        // Active goal arrives with no fabricated counters.
        let active = state
            .apply(&active_frame("goal-0", "Ship feature"), None)
            .unwrap()
            .unwrap();
        assert_eq!(active.objective, "Ship feature");
        assert_eq!(active.status, GoalStatus::Active);
        assert_eq!(active.tokens_used, None);
        assert_eq!(active.token_budget, None);
        assert_eq!(active.time_used_seconds, None);
        assert_eq!(active.percent_complete, None);
        assert_eq!(active.current_work, None);
        assert_eq!(active.next_work, None);

        // Identical frame produces no duplicate event.
        assert_eq!(
            state.apply(&active_frame("goal-0", "Ship feature"), Some(&active)),
            None
        );

        // Goal completes.
        let completed_frame = terminal_frame(json!([{
            "id": "goal-0",
            "renderInfo": {
                "label": "Ship feature",
                "markdown": "**[Completed]** Ship feature",
                "icon": "check_circle"
            }
        }]));
        let done = state
            .apply(&completed_frame, Some(&active))
            .unwrap()
            .unwrap();
        assert_eq!(done.status, GoalStatus::Complete);
        assert_eq!(done.objective, "Ship feature");

        // Reopening after the user cleared a completed goal does not resurrect it.
        let mut reopened_after_clear = State::from_snapshot(None);
        assert_eq!(reopened_after_clear.apply(&completed_frame, None), None);

        // Reopening with a paused goal preserves Paused when active_goal replays.
        let paused_snap = build_goal("Keep running".into(), GoalStatus::Paused);
        let mut reopened_paused = State::from_snapshot(Some(&paused_snap));
        assert_eq!(
            reopened_paused.apply(&active_frame("goal-1", "Keep running"), Some(&paused_snap)),
            None
        );
        assert_eq!(reopened_paused.paused_id.as_deref(), Some("goal-1"));

        // Cancelled frame clears the goal.
        let cancelled = terminal_frame(json!([
            {
                "id": "goal-0",
                "renderInfo": {
                    "label": "Ship feature",
                    "markdown": "**[Completed]** Ship feature",
                    "icon": "check_circle"
                }
            },
            {
                "id": "goal-1",
                "renderInfo": {
                    "label": "Keep running",
                    "markdown": "**[Cancelled]** Keep running",
                    "icon": "cancel"
                }
            }
        ]));
        assert_eq!(
            reopened_paused.apply(&cancelled, Some(&paused_snap)),
            Some(None)
        );
    }

    #[test]
    fn stale_previous_goal_frames_do_not_drop_pending_set() {
        let mut state = State {
            dismissed_id: Some("goal-0".into()),
            pending_set: Some(PendingSet {
                previous_id: Some("goal-0".into()),
            }),
            ..State::default()
        };
        let optimistic = build_goal("Second goal".into(), GoalStatus::Active);

        // Stale frame from goal-0 cancellation is ignored while goal-1 is starting.
        let stale = terminal_frame(json!([{
            "id": "goal-0",
            "renderInfo": {
                "label": "Old goal",
                "markdown": "**[Cancelled]** Old goal",
                "icon": "cancel"
            }
        }]));
        assert_eq!(state.apply(&stale, Some(&optimistic)), None);

        // Empty sections while pending is also ignored.
        assert_eq!(
            state.apply(
                &json!({"accumulatedSectionsUpdate": {"accumulatedSections": []}}),
                Some(&optimistic)
            ),
            None
        );

        // New goal-1 completing immediately transitions Active -> Complete.
        let fast_done = terminal_frame(json!([
            {
                "id": "goal-0",
                "renderInfo": {
                    "label": "Old goal",
                    "markdown": "**[Cancelled]** Old goal",
                    "icon": "cancel"
                }
            },
            {
                "id": "goal-1",
                "renderInfo": {
                    "label": "Second goal",
                    "markdown": "**[Completed]** Second goal",
                    "icon": "check_circle"
                }
            }
        ]));
        let done = state.apply(&fast_done, Some(&optimistic)).unwrap().unwrap();
        assert_eq!(done.status, GoalStatus::Complete);
        assert_eq!(done.objective, "Second goal");
    }

    #[test]
    fn empty_sections_clears_goal_after_rewind() {
        let mut state = State::default();
        let active = state
            .apply(&active_frame("goal-0", "Rewind target"), None)
            .unwrap()
            .unwrap();
        let empty = json!({"accumulatedSectionsUpdate": {"accumulatedSections": []}});
        assert_eq!(state.apply(&empty, Some(&active)), Some(None));
    }

    #[test]
    fn markdown_prefix_fallback_and_validation() {
        let frame = terminal_frame(json!([{
            "id": "goal-2",
            "renderInfo": {
                "markdown": "**[Completed]** Built without label",
                "icon": "check_circle"
            }
        }]));
        assert_eq!(
            parse_sections(&frame),
            Some(ObservedGoal::Completed {
                id: "goal-2".into(),
                objective: "Built without label".into(),
            })
        );
        assert!(validate_objective("").is_err());
        assert!(validate_objective("   ").is_err());
        assert!(validate_objective("a\0b").is_err());
        assert!(validate_objective(&"x".repeat(MAX_OBJECTIVE_BYTES + 1)).is_err());
        assert_eq!(validate_objective("  Do it  ").unwrap(), "Do it");
    }
}
