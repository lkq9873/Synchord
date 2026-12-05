//! Subagents: the conversations a conversation starts with `invoke_subagent`.
//!
//! Measured on 2.19.1, 2026-10-07. A
//! subagent is a cascade of its own in its parent's project, so the
//! conversation's permission mode is its own too. The parent's run ends once
//! it has delegated; the subagent works on, and its report begins a run of
//! the parent's later. Whatever a subagent and its own subagents do reaches
//! the parent's stream as `subtrajectoryUpdates`: who they are, whether they
//! run, their steps, and the steps that wait for the person. So a subagent is
//! followed without a subscription of its own: shown as a task of the
//! conversation, asked about where it waits, and stopped by itself.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use synchord_protocol::{
    AgentPath, BackgroundTaskReference, SessionEventKind, SessionTask, SessionTasks, ToolCallId,
    ToolCallStatus, ToolDetail, ToolKind, ToolText, TurnId,
};

use super::{
    super::{anchors::Anchors, artifacts, policy, projection},
    ServerSession, shared,
};
mod models;
mod reports;

/// How many subagents or background commands one conversation is followed for.
const MAX_CHILDREN: usize = 64;
/// How much of a subagent's name, task and words a row carries.
const NAME: usize = 120;
const WORDS: usize = 600;
/// How many of a subagent's last steps its output shows, and in how much text.
const OUTPUT_STEPS: u32 = 200;
const OUTPUT_LIMIT: usize = 64 * 1024;
const COMMAND_OUTPUT: usize = 2_000;
/// A stop is the person's: it gets the time any local call gets.
const STOP_DEADLINE: Duration = Duration::from_secs(15);
/// How much the person can say to a subagent at once.
const MESSAGE_LIMIT: usize = 100_000;

#[derive(Default)]
pub(super) struct State {
    children: BTreeMap<String, Child>,
    /// As they were first seen.
    order: Vec<String>,
    /// Background commands this conversation started, by their task id.
    commands: BTreeMap<String, Command>,
    command_order: Vec<String>,
    /// The rows of the delegations that started them, by tool call.
    rows: BTreeMap<String, Row>,
    /// The tasks an earlier run of this conversation recorded.
    earlier: Vec<SessionTask>,
    told: Option<SessionTasks>,
    /// The stream was taken up again: a subagent or command its next frame
    /// does not name is no longer running, whatever was last heard of it.
    recount: bool,
    /// A delegation's row was learned of since the tasks were last told.
    linked: bool,
    /// Children without `subtrajectoryUpdates` currently being polled for completion.
    probing: BTreeSet<String>,
    /// Inherited parent steps before this index belong to the parent, not a side conversation.
    min_step: u32,
}

struct Child {
    parent: Option<String>,
    trajectory_id: Option<String>,
    name: Option<String>,
    kind: Option<String>,
    model: Option<String>,
    reasoning_effort: Option<String>,
    model_index: Option<u32>,
    task: Option<String>,
    running: bool,
    fully_idle: bool,
    /// Seen at work. A subagent is first reported idle, before it starts.
    worked: bool,
    /// What its latest tool is, in the server's words.
    activity: Option<String>,
    /// Its latest words.
    said: Option<String>,
    report: reports::Report,
    /// The steps that wait for the person.
    waiting: BTreeMap<u32, Value>,
    /// Stopped from here.
    stopped: bool,
    /// Not named by a stream taken up again.
    lost: bool,
    /// Ever received live `subtrajectoryUpdates` frames from the server.
    saw_subtrajectory_update: bool,
    seen: Instant,
    took: Option<Duration>,
}

struct Command {
    step_index: u32,
    tool_call_id: Option<ToolCallId>,
    origin_turn_id: Option<TurnId>,
    title: Option<String>,
    command_line: Option<String>,
    cwd: Option<AgentPath>,
    log_uri: Option<String>,
    output_file: Option<AgentPath>,
    output: Option<String>,
    step_status: String,
    exit_code: Option<i32>,
    error: Option<String>,
    started_at: Option<String>,
    completed_at: Option<String>,
    stopped: bool,
    lost: bool,
    seen: Instant,
    took: Option<Duration>,
}

struct Row {
    turn: TurnId,
    title: String,
    kind: Option<ToolKind>,
    input: Option<ToolText>,
    children: Vec<String>,
    told: ToolCallStatus,
}

/// A subagent's step that waits for the person.
pub(super) struct Waits {
    pub(super) child: String,
    pub(super) name: Option<String>,
    pub(super) trajectory_id: Option<String>,
    pub(super) steps: BTreeMap<u32, Value>,
}

impl Child {
    fn new(parent: Option<String>) -> Self {
        Self {
            parent,
            trajectory_id: None,
            name: None,
            kind: None,
            model: None,
            reasoning_effort: None,
            model_index: None,
            task: None,
            running: false,
            fully_idle: false,
            worked: false,
            activity: None,
            said: None,
            report: reports::Report::default(),
            waiting: BTreeMap::new(),
            stopped: false,
            lost: false,
            saw_subtrajectory_update: false,
            seen: Instant::now(),
            took: None,
        }
    }

    /// Nothing of it runs any more: itself, its own subagents, its commands.
    fn over(&self) -> bool {
        self.lost || (self.fully_idle && self.worked)
    }

    fn status(&self) -> &'static str {
        if !self.over() {
            if self.waiting.is_empty() {
                "running"
            } else {
                "waitingApproval"
            }
        } else if self.stopped || self.lost {
            "stopped"
        } else {
            "completed"
        }
    }

    /// The name its Agent gave it: its role, or its kind.
    fn label(&self) -> Option<String> {
        self.name.clone().or_else(|| self.kind.clone())
    }
}

impl Command {
    fn new(native: &str, step_index: u32, origin_turn_id: Option<TurnId>) -> Self {
        Self {
            step_index,
            tool_call_id: ToolCallId::parse(format!("antigravity-{native}-step-{step_index}")).ok(),
            origin_turn_id,
            title: None,
            command_line: None,
            cwd: None,
            log_uri: None,
            output_file: None,
            output: None,
            step_status: "CORTEX_STEP_STATUS_RUNNING".into(),
            exit_code: None,
            error: None,
            started_at: None,
            completed_at: None,
            stopped: false,
            lost: false,
            seen: Instant::now(),
            took: None,
        }
    }

    fn over(&self) -> bool {
        self.lost || projection::terminal(&self.step_status)
    }

    fn status(&self) -> &'static str {
        if !self.over() {
            "running"
        } else if self.stopped
            || self.lost
            || matches!(
                self.step_status.as_str(),
                "CORTEX_STEP_STATUS_CANCELED"
                    | "CORTEX_STEP_STATUS_INTERRUPTED"
                    | "CORTEX_STEP_STATUS_CLEARED"
            )
        {
            "stopped"
        } else if matches!(
            self.step_status.as_str(),
            "CORTEX_STEP_STATUS_ERROR" | "CORTEX_STEP_STATUS_INVALID"
        ) || self.error.is_some()
            || self.exit_code.is_some_and(|code| code != 0)
        {
            "failed"
        } else {
            "completed"
        }
    }

    fn duration_ms(&self) -> Option<u64> {
        if !self.over() {
            return None;
        }
        if let (Some(start), Some(end)) = (&self.started_at, &self.completed_at)
            && let (Ok(start), Ok(end)) = (
                chrono::DateTime::parse_from_rfc3339(start),
                chrono::DateTime::parse_from_rfc3339(end),
            )
        {
            let ms = (end - start).num_milliseconds();
            if ms >= 0 {
                return Some(ms as u64);
            }
        }
        self.took
            .map(|took| took.as_millis().min(u128::from(u64::MAX)) as u64)
    }

    fn observe(&mut self, step: Option<&Value>, snapshot: Option<&Value>, folder: &Path) {
        if let Some(snap) = snapshot {
            if self.title.is_none() {
                self.title = snap["toolSummary"].as_str().and_then(|s| words(s, NAME));
            }
            if self.command_line.is_none() {
                self.command_line = snap["description"].as_str().and_then(|s| words(s, WORDS));
            }
            if self.started_at.is_none() {
                self.started_at = snap["startTime"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
            }
            if self.log_uri.is_none() {
                self.log_uri = snap["logUri"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
            }
        }
        if let Some(step) = step {
            if let Some(status) = step["status"].as_str().filter(|s| !s.is_empty())
                && (!projection::terminal(&self.step_status) || projection::terminal(status))
            {
                self.step_status = status.to_owned();
                if !projection::terminal(status) && !self.stopped {
                    self.lost = false;
                }
            }
            if let Some(title) = step
                .pointer("/taskDetails/title")
                .and_then(Value::as_str)
                .or_else(|| projection::summary(step))
                .and_then(|s| words(s, NAME))
            {
                self.title = Some(title);
            }
            if let Some(line) = step
                .pointer("/runCommand/commandLine")
                .or_else(|| step.pointer("/runCommand/command"))
                .or_else(|| step.pointer("/runCommand/proposedCommandLine"))
                .or_else(|| step.pointer("/taskDetails/description"))
                .and_then(Value::as_str)
                .and_then(|s| words(s, WORDS))
            {
                self.command_line = Some(line);
            }
            if let Some(cwd) = step
                .pointer("/runCommand/cwd")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .and_then(|s| AgentPath::new(s).ok())
            {
                self.cwd = Some(cwd);
            }
            if let Some(uri) = step
                .pointer("/taskDetails/logUri")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                self.log_uri = Some(uri.to_owned());
            }
            if let Some(out) = step
                .pointer("/runCommand/combinedOutput/full")
                .or_else(|| step.pointer("/runCommand/combinedOutputSnapshot/full"))
                .or_else(|| step.pointer("/runCommand/stdout"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                self.output = Some(out.to_owned());
            }
            if let Some(code) = step
                .pointer("/runCommand/exitCode")
                .and_then(Value::as_i64)
                .and_then(|n| i32::try_from(n).ok())
            {
                self.exit_code = Some(code);
            }
            if let Some(err) = projection::step_error(step) {
                self.error = Some(err.chars().take(4096).collect());
            }
            if let Some(started) = step
                .pointer("/metadata/startedAt")
                .or_else(|| step.pointer("/metadata/createdAt"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                self.started_at = Some(started.to_owned());
            }
            if let Some(completed) = step
                .pointer("/metadata/completedAt")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                self.completed_at = Some(completed.to_owned());
            }
        }
        if self.output_file.is_none()
            && let Some(uri) = &self.log_uri
            && let Some(path) = policy::uri_path(uri)
            && let Some(resolved) = artifacts::resolve(Path::new(&path), folder)
        {
            self.output_file = AgentPath::new(resolved.to_string_lossy().into_owned()).ok();
        }
        if self.over() {
            self.took.get_or_insert_with(|| self.seen.elapsed());
        }
    }
}

fn words(value: &str, limit: usize) -> Option<String> {
    let text = crate::tool_text::truncate_line(value.trim(), limit);
    (!text.is_empty()).then_some(text)
}

fn conversation(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok()
}

fn step_has_task_details(step: &Value) -> bool {
    step.get("taskDetails")
        .and_then(Value::as_object)
        .is_some_and(|details| !details.is_empty())
}

impl State {
    /// A conversation opened again keeps the tasks its record holds.
    #[cfg(test)]
    pub(super) fn recorded(tasks: Option<&SessionTasks>) -> Self {
        Self::recorded_from(tasks, 0)
    }

    pub(super) fn recorded_from(tasks: Option<&SessionTasks>, min_step: u32) -> Self {
        let earlier = tasks
            .map(|tasks| {
                tasks
                    .items
                    .iter()
                    .cloned()
                    .map(|mut task| {
                        if matches!(task.status.as_deref(), Some("running" | "waitingApproval")) {
                            task.status = Some("stopped".into());
                        }
                        task
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self {
            earlier,
            min_step,
            ..Self::default()
        }
    }

    /// What a conversation publishes as soon as it opens: observed, even when
    /// it has started no subagent or background command yet.
    pub(super) fn initial_tasks(&mut self) -> SessionTasks {
        let tasks = self.tasks();
        self.told = Some(tasks.clone());
        tasks
    }

    #[allow(dead_code)]
    pub(super) fn child_ids(&self) -> Vec<String> {
        self.order.clone()
    }

    /// Background commands already present in the trajectory when opened.
    pub(super) fn seed_trajectory(
        &mut self,
        native: &str,
        trajectory: &Value,
        anchors: &Anchors,
        folder: &Path,
    ) {
        let Some(steps) = trajectory
            .pointer("/trajectory/steps")
            .and_then(Value::as_array)
        else {
            return;
        };
        for (at, step) in steps.iter().enumerate() {
            let Ok(step_index) = u32::try_from(at) else {
                continue;
            };
            if step_index < self.min_step || !step_has_task_details(step) {
                continue;
            }
            let id = step
                .pointer("/taskDetails/id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{native}/task-{step_index}"));
            let turn = anchors.turn_for_step(step_index);
            if let Some(cmd) = self.command(&id, native, step_index, turn) {
                cmd.observe(Some(step), None, folder);
                // A cold trajectory step left non-terminal from an earlier run
                // is not claimed live unless the stream reports it running now.
                if !cmd.over() {
                    cmd.lost = true;
                    cmd.took.get_or_insert_with(|| cmd.seen.elapsed());
                }
            }
        }
    }

    pub(super) fn recount(&mut self) {
        self.recount = true;
    }

    pub(super) fn knows(&self, id: &str) -> bool {
        self.children.contains_key(id)
    }

    /// Whether anything a subagent or background command of this conversation
    /// started still runs.
    pub(super) fn any_live(&self) -> bool {
        self.children.values().any(|child| !child.over())
            || self.commands.values().any(|cmd| !cmd.over())
    }

    fn command(
        &mut self,
        id: &str,
        native: &str,
        step_index: u32,
        origin_turn_id: Option<TurnId>,
    ) -> Option<&mut Command> {
        if !self.commands.contains_key(id) {
            if self.commands.len() >= MAX_CHILDREN || id.is_empty() || id.len() > 256 {
                return None;
            }
            self.commands.insert(
                id.to_owned(),
                Command::new(native, step_index, origin_turn_id.clone()),
            );
            self.command_order.push(id.to_owned());
        }
        let cmd = self.commands.get_mut(id)?;
        if cmd.origin_turn_id.is_none() {
            cmd.origin_turn_id = origin_turn_id;
        }
        Some(cmd)
    }

    fn command_id_for_step(&self, step_index: u32) -> Option<String> {
        self.commands
            .iter()
            .find(|(_, cmd)| cmd.step_index == step_index)
            .map(|(id, _)| id.clone())
    }

    fn child(&mut self, id: &str, parent: Option<&str>) -> Option<&mut Child> {
        if !self.children.contains_key(id) {
            if self.children.len() >= MAX_CHILDREN || !conversation(id) {
                return None;
            }
            let mut child = Child::new(parent.map(str::to_owned));
            // 2.22.0's cold subscription can report an already-recorded
            // child's fullyIdle=true with metadata only, no replayed steps.
            // Its recorded task is evidence it was started; a brand-new idle
            // child still must be observed working before completion.
            child.worked = self.earlier.iter().any(|task| task.id == id);
            if let Some(task) = self.earlier.iter().find(|task| task.id == id) {
                child.model.clone_from(&task.model);
                child.reasoning_effort.clone_from(&task.reasoning_effort);
            }
            self.children.insert(id.to_owned(), child);
            self.order.push(id.to_owned());
        }
        self.children.get_mut(id)
    }

    /// The delegation a turn's step made, with the subagents it started.
    /// Returns what its row is to say when that is not what the step says:
    /// at work while they are, and afterwards the end it was told.
    fn delegated(
        &mut self,
        turn: &TurnId,
        step: &Value,
        event: &SessionEventKind,
    ) -> Option<ToolCallStatus> {
        let SessionEventKind::ToolCall {
            tool_call_id,
            title,
            kind,
            detail,
            ..
        } = event
        else {
            return None;
        };
        let started: Vec<(String, Option<&Value>)> = step
            .pointer("/invokeSubagent/results")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(at, result)| {
                Some((
                    result["conversationId"].as_str()?.to_owned(),
                    step.pointer(&format!("/invokeSubagent/subagents/{at}")),
                ))
            })
            .collect();
        if started.is_empty() {
            return None;
        }
        let mut children = Vec::new();
        for (id, spec) in started {
            let Some(child) = self.child(&id, None) else {
                continue;
            };
            if let Some(spec) = spec {
                child.describe(spec);
            }
            children.push(id);
        }
        if children.is_empty() {
            return None;
        }
        let live = children.iter().any(|id| !self.children[id].over());
        let key = tool_call_id.as_str().to_owned();
        self.linked = true;
        // A row that has ended keeps the end it was told.
        let ended = self
            .rows
            .get(&key)
            .map(|row| row.told.clone())
            .filter(|told| !live && *told != ToolCallStatus::InProgress);
        self.rows.insert(
            key,
            Row {
                turn: turn.clone(),
                title: title.clone(),
                kind: *kind,
                input: match detail {
                    Some(ToolDetail::Text { input, .. }) => input.clone(),
                    _ => None,
                },
                children,
                told: ended.clone().unwrap_or(ToolCallStatus::InProgress),
            },
        );
        if live {
            Some(ToolCallStatus::InProgress)
        } else {
            ended
        }
    }

    /// What one frame says of this conversation's background commands.
    pub(super) fn observe_commands(
        &mut self,
        native: &str,
        update: &Value,
        folder: &Path,
        mut turn_for_step: impl FnMut(u32) -> Option<TurnId>,
    ) {
        let mut seen_running = BTreeSet::new();
        if let Some(steps) = update.pointer("/mainTrajectoryUpdate/stepsUpdate")
            && let (Some(indices), Some(steps)) =
                (steps["indices"].as_array(), steps["steps"].as_array())
            && indices.len() == steps.len()
        {
            for (index, step) in indices.iter().zip(steps) {
                let Some(step_index) = index.as_u64().and_then(|n| u32::try_from(n).ok()) else {
                    continue;
                };
                if step_index < self.min_step {
                    continue;
                }
                let id = step
                    .pointer("/taskDetails/id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .or_else(|| self.command_id_for_step(step_index));
                let Some(id) = id.or_else(|| {
                    step_has_task_details(step).then(|| format!("{native}/task-{step_index}"))
                }) else {
                    continue;
                };
                let turn = turn_for_step(step_index);
                if let Some(cmd) = self.command(&id, native, step_index, turn) {
                    cmd.observe(Some(step), None, folder);
                    if !cmd.over() {
                        seen_running.insert(id);
                    }
                }
            }
        }
        if let Some(bg) = update.get("backgroundTasksUpdate") {
            let tasks = bg["backgroundTasks"].as_array();
            for entry in tasks.into_iter().flatten() {
                let snap = entry.get("taskSnapshot");
                let step = entry.get("step");
                let id = snap
                    .and_then(|s| s["taskId"].as_str())
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        step.and_then(|s| s.pointer("/taskDetails/id"))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                    });
                let Some(id) = id else {
                    continue;
                };
                let step_index = snap
                    .and_then(|s| s["stepIndex"].as_u64())
                    .and_then(|n| u32::try_from(n).ok())
                    .or_else(|| {
                        step.and_then(|s| s.pointer("/metadata/sourceTrajectoryStepInfo/stepIndex"))
                            .and_then(Value::as_u64)
                            .and_then(|n| u32::try_from(n).ok())
                    })
                    .or_else(|| {
                        id.rsplit_once("/task-")
                            .and_then(|(_, n)| n.parse::<u32>().ok())
                    })
                    .unwrap_or(0);
                let turn = if step_index >= self.min_step {
                    turn_for_step(step_index)
                } else {
                    continue;
                };
                if let Some(cmd) = self.command(id, native, step_index, turn) {
                    cmd.observe(step, snap, folder);
                    if !cmd.over() {
                        seen_running.insert(id.to_owned());
                    }
                }
            }
            let empty_slice = bg.get("totalLength").and_then(Value::as_u64).unwrap_or(0) == 0
                && tasks.is_none_or(Vec::is_empty);
            if empty_slice {
                for (id, cmd) in &mut self.commands {
                    if !seen_running.contains(id) && !cmd.over() {
                        cmd.lost = true;
                        cmd.took.get_or_insert_with(|| cmd.seen.elapsed());
                    }
                }
            }
        }
        if self.recount {
            for (id, cmd) in &mut self.commands {
                if !seen_running.contains(id) && !cmd.over() {
                    cmd.lost = true;
                    cmd.took.get_or_insert_with(|| cmd.seen.elapsed());
                }
            }
        }
    }

    fn has_command_updates(&self, update: &Value) -> bool {
        if update.get("backgroundTasksUpdate").is_some() {
            return true;
        }
        main_steps(update).any(|(idx, step)| {
            idx >= self.min_step
                && (step_has_task_details(step) || self.command_id_for_step(idx).is_some())
        })
    }

    fn has_subagent_step_updates(&self, update: &Value) -> bool {
        !self.children.is_empty()
            && main_steps(update).any(|(_, step)| self.classify_subagent_step(step).is_some())
    }

    fn classify_subagent_step<'a>(&'a self, step: &'a Value) -> Option<SubagentStepNotice<'a>> {
        if step["type"].as_str() != Some("CORTEX_STEP_TYPE_SYSTEM_MESSAGE")
            || step["status"].as_str() != Some("CORTEX_STEP_STATUS_DONE")
        {
            return None;
        }
        let sys = step.get("systemMessage")?;
        let text = system_message_text(sys);
        if let Some((id, reply)) = text.and_then(parse_subagent_idle_message)
            && self.children.contains_key(id)
        {
            return Some(SubagentStepNotice::Idle { id, reply });
        }
        if let Some(sender) = system_message_sender(sys)
            && self.children.contains_key(sender)
        {
            return Some(SubagentStepNotice::AgentMessage {
                id: sender,
                content: text,
            });
        }
        if let Some(text) = text {
            if let Some(id) = parse_subagent_mention_id(text)
                && self.children.contains_key(id)
            {
                return Some(SubagentStepNotice::ProbeOne(id));
            }
            if text.contains("All your subagents and background tasks have been stopped")
                && self
                    .children
                    .values()
                    .any(|child| !child.over() && !child.saw_subtrajectory_update)
            {
                return Some(SubagentStepNotice::ProbeActive);
            }
        }
        None
    }

    /// Interprets parent `SYSTEM_MESSAGE` steps emitted when 2.32.1+ omits
    /// `subtrajectoryUpdates`, and returns child IDs needing trajectory confirmation.
    fn observe_subagent_steps(
        &mut self,
        update: &Value,
        updates: &serde_json::Map<String, Value>,
    ) -> Vec<String> {
        let mut probe = BTreeSet::new();
        let notices: Vec<(usize, OwnedSubagentStepNotice)> = main_steps(update)
            .enumerate()
            .filter_map(|(pos, (_, step))| {
                self.classify_subagent_step(step)
                    .map(|notice| (pos, notice.into_owned()))
            })
            .collect();
        for (_, notice) in notices {
            match notice {
                OwnedSubagentStepNotice::Idle { id, reply } => {
                    if let Some(child) = self.children.get_mut(&id) {
                        child.worked = true;
                        child.running = false;
                        child.fully_idle = true;
                        child.waiting.clear();
                        child.took.get_or_insert_with(|| child.seen.elapsed());
                        if let Some(reply) =
                            reply.as_deref().map(str::trim).filter(|s| !s.is_empty())
                        {
                            if let Some(said) = words(reply, WORDS) {
                                child.said = Some(said);
                            }
                            child.report.observe_fallback(reply);
                        }
                    }
                }
                OwnedSubagentStepNotice::AgentMessage { id, content } => {
                    if let Some(child) = self.children.get_mut(&id) {
                        child.worked = true;
                        if let Some(text) =
                            content.as_deref().map(str::trim).filter(|s| !s.is_empty())
                        {
                            if let Some(said) = words(text, WORDS) {
                                child.said = Some(said);
                            }
                            child.report.observe_fallback(text);
                        }
                        if !child.over()
                            && !child.saw_subtrajectory_update
                            && !updates.contains_key(&id)
                        {
                            probe.insert(id);
                        }
                    }
                }
                OwnedSubagentStepNotice::ProbeOne(id) => {
                    if let Some(child) = self.children.get(&id)
                        && !child.over()
                        && !child.saw_subtrajectory_update
                        && !updates.contains_key(&id)
                    {
                        probe.insert(id);
                    }
                }
                OwnedSubagentStepNotice::ProbeActive => {
                    for (id, child) in &self.children {
                        if !child.over()
                            && !child.saw_subtrajectory_update
                            && !updates.contains_key(id)
                        {
                            probe.insert(id.clone());
                        }
                    }
                }
            }
        }
        probe.into_iter().collect()
    }

    /// What one frame says of the subagents. Returns those that wait.
    fn follow(&mut self, native: &str, updates: &serde_json::Map<String, Value>) -> Vec<Waits> {
        let recount = std::mem::take(&mut self.recount);
        if recount {
            for (id, child) in &mut self.children {
                if !updates.contains_key(id)
                    && !child.over()
                    && (!updates.is_empty() || child.saw_subtrajectory_update)
                {
                    child.lost = true;
                    child.waiting.clear();
                    child.took.get_or_insert_with(|| child.seen.elapsed());
                }
            }
        }
        let mut waits = Vec::new();
        for (id, body) in updates {
            let meta = body.get("metadata");
            // A conversation of another tree is not this one's to follow.
            if meta
                .and_then(|meta| meta["rootConversationId"].as_str())
                .is_some_and(|root| root != native)
            {
                continue;
            }
            let parent = meta
                .and_then(|meta| meta["parentConversationId"].as_str())
                .filter(|parent| *parent != native);
            let Some(child) = self.child(id, parent) else {
                continue;
            };
            if let Some(meta) = meta {
                if child.parent.is_none() {
                    child.parent = parent.map(str::to_owned);
                }
                if let Some(spec) = meta.get("subagentSpec") {
                    child.describe(spec);
                }
            }
            let before = child.waiting.clone();
            child.update(id, body);
            if child.waiting != before || (recount && !child.waiting.is_empty()) {
                waits.push(Waits {
                    child: id.clone(),
                    name: child.label(),
                    trajectory_id: child.trajectory_id.clone(),
                    steps: child.waiting.clone(),
                });
            }
        }
        waits
    }

    /// The delegation that began `id`: its own, or its nearest ancestor's.
    fn row_of(&self, id: &str) -> Option<(&String, &Row)> {
        let mut at = id;
        for _ in 0..8 {
            if let Some(found) = self
                .rows
                .iter()
                .find(|(_, row)| row.children.iter().any(|child| child == at))
            {
                return Some(found);
            }
            at = self.children.get(at)?.parent.as_deref()?;
        }
        None
    }

    fn tasks(&self) -> SessionTasks {
        let mut items: Vec<SessionTask> = self
            .earlier
            .iter()
            .filter(|task| {
                !self.children.contains_key(&task.id) && !self.commands.contains_key(&task.id)
            })
            .cloned()
            .collect();
        let mut live = Vec::new();
        for id in &self.command_order {
            let cmd = &self.commands[id];
            let description = cmd
                .title
                .clone()
                .or_else(|| cmd.command_line.clone())
                .unwrap_or_else(|| "Background command".into());
            let over = cmd.over();
            if !over {
                live.push(BackgroundTaskReference {
                    id: id.clone(),
                    description: description.clone(),
                    ambient: false,
                });
            }
            items.push(SessionTask {
                model: None,
                reasoning_effort: None,
                id: id.clone(),
                description,
                kind: Some("command".into()),
                workflow_name: None,
                tool_call_id: cmd.tool_call_id.clone(),
                origin_turn_id: cmd.origin_turn_id.clone(),
                status: Some(cmd.status().into()),
                backgrounded: Some(true),
                ambient: false,
                summary: cmd.command_line.clone(),
                report: None,
                output_file: cmd.output_file.clone(),
                cwd: cmd.cwd.clone(),
                exit_code: cmd.exit_code,
                duration_ms: cmd.duration_ms(),
                usage: None,
                error: cmd.error.clone(),
                accepts_messages: false,
                retryable: false,
                resumable: false,
                pausable: false,
                closable: false,
            });
        }
        for id in &self.order {
            let child = &self.children[id];
            let name = child.label().unwrap_or_else(|| "Subagent".into());
            let row = self.row_of(id);
            let over = child.over();
            if !over {
                live.push(BackgroundTaskReference {
                    id: id.clone(),
                    description: name.clone(),
                    ambient: false,
                });
            }
            let waiting =
                child.waiting.values().next().and_then(|step| {
                    match projection::tool_event(id, 0, step) {
                        Some(SessionEventKind::ToolCall { title, .. }) => words(&title, WORDS),
                        _ => None,
                    }
                });
            items.push(SessionTask {
                model: child.model.clone(),
                reasoning_effort: child.reasoning_effort.clone(),
                id: id.clone(),
                description: name,
                kind: Some("subagent".into()),
                workflow_name: None,
                tool_call_id: row.and_then(|(tool, _)| ToolCallId::parse(tool.clone()).ok()),
                origin_turn_id: row.map(|(_, row)| row.turn.clone()),
                status: Some(child.status().into()),
                backgrounded: Some(true),
                ambient: false,
                // At work: what it does now. Over: what it said last.
                summary: if over {
                    child.said.clone().or_else(|| child.task.clone())
                } else {
                    waiting
                        .or_else(|| child.activity.clone())
                        .or_else(|| child.task.clone())
                },
                report: (child.status() == "completed")
                    .then(|| child.report.text())
                    .flatten(),
                output_file: None,
                cwd: None,
                exit_code: None,
                duration_ms: child
                    .took
                    .filter(|_| over)
                    .map(|took| took.as_millis().min(u128::from(u64::MAX)) as u64),
                usage: None,
                error: None,
                accepts_messages: true,
                retryable: false,
                resumable: false,
                pausable: false,
                closable: false,
            });
        }
        // The newest are kept: a conversation opened again and again does
        // not carry every subagent or background command it ever had.
        let extra = items.len().saturating_sub(MAX_CHILDREN);
        items.drain(..extra);
        reports::bound(&mut items);
        SessionTasks {
            items,
            live_background: live,
            observing: true,
            last_message: None,
            observation_error: None,
        }
    }

    /// What is to be told after a frame: the tasks when they changed, and
    /// each delegation's row when its subagents ended.
    fn changes(&mut self) -> Vec<(Option<TurnId>, SessionEventKind)> {
        let mut events = Vec::new();
        if self.children.is_empty() && self.commands.is_empty() {
            return events;
        }
        // A subagent that had ended and was told to go on is at work again,
        // and so is the row of the delegation that started it.
        let again: Vec<String> = self
            .rows
            .iter()
            .filter(|(_, row)| row.told != ToolCallStatus::InProgress)
            .filter(|(_, row)| {
                row.children
                    .iter()
                    .filter_map(|id| self.children.get(id))
                    .any(|child| !child.over())
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in again {
            let Some(row) = self.rows.get_mut(&key) else {
                continue;
            };
            row.told = ToolCallStatus::InProgress;
            let Ok(tool_call_id) = ToolCallId::parse(key) else {
                continue;
            };
            events.push((
                Some(row.turn.clone()),
                SessionEventKind::ToolCall {
                    tool_call_id,
                    title: row.title.clone(),
                    status: ToolCallStatus::InProgress,
                    kind: row.kind,
                    detail: Some(ToolDetail::Text {
                        input: row.input.clone(),
                        output: None,
                        images: None,
                    }),
                },
            ));
        }
        let ended: Vec<(String, ToolCallStatus, Option<ToolText>)> = self
            .rows
            .iter()
            .filter(|(_, row)| row.told == ToolCallStatus::InProgress)
            .filter_map(|(key, row)| {
                let children: Vec<&Child> = row
                    .children
                    .iter()
                    .filter_map(|id| self.children.get(id))
                    .collect();
                if children.is_empty() || children.iter().any(|child| !child.over()) {
                    return None;
                }
                let status = if children.iter().all(|child| child.stopped || child.lost) {
                    ToolCallStatus::Cancelled
                } else {
                    ToolCallStatus::Completed
                };
                let said: Vec<String> = children
                    .iter()
                    .filter_map(|child| {
                        let said = child.said.as_deref()?;
                        Some(match child.label() {
                            Some(name) if children.len() > 1 => format!("{name}\n{said}"),
                            _ => said.to_owned(),
                        })
                    })
                    .collect();
                let output = (!said.is_empty())
                    .then(|| crate::tool_text::head_and_tail(&said.join("\n\n"), 8 * 1024));
                Some((key.clone(), status, output))
            })
            .collect();
        for (key, status, output) in ended {
            let Some(row) = self.rows.get_mut(&key) else {
                continue;
            };
            row.told = status.clone();
            let Ok(tool_call_id) = ToolCallId::parse(key) else {
                continue;
            };
            events.push((
                Some(row.turn.clone()),
                SessionEventKind::ToolCall {
                    tool_call_id,
                    title: row.title.clone(),
                    status,
                    kind: row.kind,
                    detail: Some(ToolDetail::Text {
                        input: row.input.clone(),
                        output,
                        images: None,
                    }),
                },
            ));
        }
        let tasks = self.tasks();
        if self.told.as_ref() != Some(&tasks) {
            self.told = Some(tasks.clone());
            events.insert(0, (None, SessionEventKind::TasksChanged { tasks }));
        }
        events
    }

    /// Marks all live subagents and background commands stopped when the
    /// conversation closes, and emits `observing: false`.
    pub(super) fn close(&mut self) -> Vec<(Option<TurnId>, SessionEventKind)> {
        for child in self.children.values_mut() {
            if !child.over() {
                child.stopped = true;
                child.lost = true;
                child.waiting.clear();
                child.took.get_or_insert_with(|| child.seen.elapsed());
            }
        }
        for cmd in self.commands.values_mut() {
            if !cmd.over() {
                cmd.stopped = true;
                cmd.lost = true;
                cmd.took.get_or_insert_with(|| cmd.seen.elapsed());
            }
        }
        let mut events: Vec<(Option<TurnId>, SessionEventKind)> = self
            .changes()
            .into_iter()
            .filter(|(_, event)| !matches!(event, SessionEventKind::TasksChanged { .. }))
            .collect();
        let mut tasks = self.tasks();
        tasks.observing = false;
        tasks.live_background.clear();
        if self.told.as_ref() != Some(&tasks) {
            self.told = Some(tasks.clone());
            events.insert(0, (None, SessionEventKind::TasksChanged { tasks }));
        }
        events
    }

    /// `id` and every subagent under it.
    fn tree(&self, id: &str) -> BTreeSet<String> {
        let mut tree = BTreeSet::from([id.to_owned()]);
        loop {
            let more: Vec<String> = self
                .children
                .iter()
                .filter(|(child, known)| {
                    !tree.contains(*child)
                        && known
                            .parent
                            .as_ref()
                            .is_some_and(|parent| tree.contains(parent))
                })
                .map(|(child, _)| child.clone())
                .collect();
            if more.is_empty() {
                return tree;
            }
            tree.extend(more);
        }
    }
}

impl Child {
    fn describe(&mut self, spec: &Value) {
        let text = |key: &str, limit| spec[key].as_str().and_then(|value| words(value, limit));
        if self.name.is_none() {
            self.name = text("role", NAME);
        }
        if self.kind.is_none() {
            self.kind = text("typeName", NAME);
        }
        if self.task.is_none() {
            self.task = text("initialPrompt", WORDS);
        }
    }

    fn apply_step(&mut self, id: &str, index: u32, step: &Value) {
        self.worked = true;
        self.report.observe(index, step);
        if waits(step) {
            self.waiting.insert(index, step.clone());
        } else {
            self.waiting.remove(&index);
        }
        if let Some(SessionEventKind::ToolCall { title, .. }) =
            projection::tool_event(id, index, step)
        {
            self.activity = words(&title, WORDS);
        } else if let Some(said) = step
            .get("plannerResponse")
            .and_then(|planner| {
                planner["modifiedResponse"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .or_else(|| planner["response"].as_str())
            })
            .and_then(|text| words(text, WORDS))
        {
            self.said = Some(said);
        }
    }

    fn finish_update(&mut self) {
        if self.running || !self.fully_idle {
            self.worked = true;
        }
        if self.fully_idle || !self.running {
            // A run that has ended waits for nothing.
            self.waiting.clear();
        }
        if self.over() {
            self.took.get_or_insert_with(|| self.seen.elapsed());
        } else if self.took.take().is_some() {
            // It had ended, and its parent told it to go on: at work again.
            self.stopped = false;
        }
    }

    fn update(&mut self, id: &str, body: &Value) {
        self.saw_subtrajectory_update = true;
        if let Some(tid) = body["trajectoryId"].as_str().filter(|s| !s.is_empty()) {
            self.trajectory_id = Some(tid.to_owned());
        }
        models::observe(self, body);
        if let Some(status) = body["status"].as_str() {
            self.running = matches!(
                status,
                "CASCADE_RUN_STATUS_RUNNING"
                    | "CASCADE_RUN_STATUS_BUSY"
                    | "CASCADE_RUN_STATUS_CANCELING"
            );
        }
        if let Some(idle) = body["fullyIdle"].as_bool() {
            self.fully_idle = idle;
        }
        let steps = body.get("stepsUpdate");
        let listed = steps
            .and_then(|steps| Some((steps["indices"].as_array()?, steps["steps"].as_array()?)))
            .filter(|(indices, steps)| indices.len() == steps.len());
        for (index, step) in listed
            .into_iter()
            .flat_map(|(indices, steps)| indices.iter().zip(steps))
        {
            let Some(index) = index.as_u64().and_then(|index| u32::try_from(index).ok()) else {
                continue;
            };
            self.apply_step(id, index, step);
        }
        for row in body["waitingSteps"].as_array().into_iter().flatten() {
            if let (Some(index), Some(step)) = (
                row["stepIndex"]
                    .as_u64()
                    .and_then(|index| u32::try_from(index).ok()),
                row.get("step").filter(|step| waits(step)),
            ) {
                self.waiting.insert(index, step.clone());
            }
        }
        self.finish_update();
    }

    /// Populates child state from a direct `GetCascadeTrajectory` response when
    /// `StreamAgentStateUpdates` omits `subtrajectoryUpdates` (2.32.1+).
    fn observe_trajectory(&mut self, id: &str, whole: &Value) {
        if let Some(tid) = whole
            .pointer("/trajectory/trajectoryId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            self.trajectory_id = Some(tid.to_owned());
        }
        if let Some(status) = whole["status"].as_str() {
            self.running = matches!(
                status,
                "CASCADE_RUN_STATUS_RUNNING"
                    | "CASCADE_RUN_STATUS_BUSY"
                    | "CASCADE_RUN_STATUS_CANCELING"
            );
            if status == "CASCADE_RUN_STATUS_IDLE" {
                self.fully_idle = true;
            } else if !self.running {
                self.fully_idle = true;
                if matches!(
                    status,
                    "CASCADE_RUN_STATUS_CANCELED" | "CASCADE_RUN_STATUS_CANCELLED"
                ) {
                    self.stopped = true;
                }
            }
        }
        for (index, step) in whole
            .pointer("/trajectory/steps")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let Ok(index) = u32::try_from(index) else {
                break;
            };
            self.apply_step(id, index, step);
        }
        self.finish_update();
    }
}

enum SubagentStepNotice<'a> {
    Idle {
        id: &'a str,
        reply: Option<&'a str>,
    },
    AgentMessage {
        id: &'a str,
        content: Option<&'a str>,
    },
    ProbeOne(&'a str),
    ProbeActive,
}

enum OwnedSubagentStepNotice {
    Idle { id: String, reply: Option<String> },
    AgentMessage { id: String, content: Option<String> },
    ProbeOne(String),
    ProbeActive,
}

impl SubagentStepNotice<'_> {
    fn into_owned(self) -> OwnedSubagentStepNotice {
        match self {
            Self::Idle { id, reply } => OwnedSubagentStepNotice::Idle {
                id: id.to_owned(),
                reply: reply.map(str::to_owned),
            },
            Self::AgentMessage { id, content } => OwnedSubagentStepNotice::AgentMessage {
                id: id.to_owned(),
                content: content.map(str::to_owned),
            },
            Self::ProbeOne(id) => OwnedSubagentStepNotice::ProbeOne(id.to_owned()),
            Self::ProbeActive => OwnedSubagentStepNotice::ProbeActive,
        }
    }
}

fn main_steps(update: &Value) -> impl Iterator<Item = (u32, &Value)> {
    let steps = update.pointer("/mainTrajectoryUpdate/stepsUpdate");
    let pairs = steps
        .and_then(|steps| Some((steps["indices"].as_array()?, steps["steps"].as_array()?)))
        .filter(|(indices, steps)| indices.len() == steps.len());
    pairs
        .into_iter()
        .flat_map(|(indices, steps)| indices.iter().zip(steps))
        .filter_map(|(index, step)| u32::try_from(index.as_u64()?).ok().map(|idx| (idx, step)))
}

fn system_message_sender(sys: &Value) -> Option<&str> {
    sys.pointer("/agentMessage/sender")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .or_else(|| {
            sys["message"]
                .as_str()?
                .split_whitespace()
                .find_map(|token| token.strip_prefix("sender="))
                .map(|id| id.trim_end_matches([',', ';', '.']))
                .filter(|id| !id.is_empty())
        })
}

fn system_message_text(sys: &Value) -> Option<&str> {
    sys.pointer("/agentMessage/content")
        .and_then(Value::as_str)
        .or_else(|| {
            sys["message"]
                .as_str()
                .and_then(|msg| msg.split_once(" content=").map(|(_, rest)| rest))
        })
        .or_else(|| {
            sys.pointer("/renderInfo/contentBlocks/0/markdown")
                .and_then(Value::as_str)
        })
        .or_else(|| sys["message"].as_str())
}

fn parse_subagent_mention_id(text: &str) -> Option<&str> {
    let after_prefix = text.trim_start().strip_prefix("Subagent ")?;
    let (id, _) = after_prefix.split_once(char::is_whitespace)?;
    let trimmed = id.trim_end_matches('.');
    conversation(trimmed).then_some(trimmed)
}

fn parse_subagent_idle_message(text: &str) -> Option<(&str, Option<&str>)> {
    let after_prefix = text.trim_start().strip_prefix("Subagent ")?;
    let (id, rest) = after_prefix.split_once(char::is_whitespace)?;
    if !conversation(id) || !rest.trim_start().starts_with("has gone idle") {
        return None;
    }
    let reply = rest
        .split_once("most recent response:")
        .map(|(_, body)| body.trim())
        .filter(|body| !body.is_empty());
    Some((id, reply))
}

fn waits(step: &Value) -> bool {
    step["status"].as_str() == Some("CORTEX_STEP_STATUS_WAITING")
        && step
            .get("requestedInteraction")
            .and_then(Value::as_object)
            .is_some_and(|request| !request.is_empty())
}

enum StopTarget {
    Subagent(BTreeSet<String>),
    Command(u32),
}

impl ServerSession {
    /// A turn's steps, as its projection made rows of them: a delegation's
    /// row stays at work while the subagents it started do. The server calls
    /// the step done once they are started.
    pub(super) async fn delegations(
        &self,
        turn: &TurnId,
        start: u32,
        indices: &[Value],
        steps: &[Value],
        events: &mut [SessionEventKind],
    ) {
        if !steps
            .iter()
            .any(|step| step.get("invokeSubagent").is_some())
        {
            return;
        }
        let mut state = self.subagents.lock().await;
        for (index, step) in indices.iter().zip(steps) {
            let Some(index) = index.as_u64().and_then(|index| u32::try_from(index).ok()) else {
                continue;
            };
            if index < start
                || step["status"].as_str() != Some("CORTEX_STEP_STATUS_DONE")
                || step.get("invokeSubagent").is_none()
            {
                continue;
            }
            let Some(SessionEventKind::ToolCall { tool_call_id, .. }) =
                projection::tool_event(&self.native_id, index, step)
            else {
                continue;
            };
            for event in events.iter_mut() {
                if matches!(event, SessionEventKind::ToolCall { tool_call_id: id, .. } if *id == tool_call_id)
                    && let Some(shown) = state.delegated(turn, step, event)
                    && let SessionEventKind::ToolCall { status, .. } = event
                {
                    *status = shown;
                }
            }
        }
    }

    /// What a frame says of this conversation's subagents and background commands.
    pub(super) async fn follow_subagents(&self, update: &Value) -> Result<(), String> {
        let empty = serde_json::Map::new();
        let updates = match update.get("subtrajectoryUpdates") {
            Some(updates) => updates
                .as_object()
                .ok_or("Invalid Antigravity subagent update")?,
            None => &empty,
        };
        let anchors = self.anchors.lock().await.clone();
        let active = self
            .active
            .lock()
            .await
            .as_ref()
            .map(|active| (active.start, active.id.clone()));
        let folder = shared().conversation_folder(&self.native_id);
        let (events, waits, withdrawn, probe_ids) = {
            let mut state = self.subagents.lock().await;
            let command_updates = state.has_command_updates(update);
            let step_updates = state.has_subagent_step_updates(update);
            let was_linked = std::mem::take(&mut state.linked);
            if updates.is_empty()
                && !command_updates
                && !step_updates
                && !state.recount
                && !was_linked
            {
                return Ok(());
            }
            let was_recount = state.recount;
            let before: BTreeSet<String> = state
                .children
                .iter()
                .filter(|(_, child)| !child.waiting.is_empty())
                .map(|(id, _)| id.clone())
                .collect();
            let mut probe_ids = if step_updates {
                state.observe_subagent_steps(update, updates)
            } else {
                Vec::new()
            };
            if command_updates || state.recount {
                state.observe_commands(&self.native_id, update, &folder, |step_index| {
                    anchors.turn_for_step(step_index).or_else(|| {
                        active
                            .as_ref()
                            .filter(|(start, _)| step_index >= *start)
                            .map(|(_, id)| id.clone())
                    })
                });
            }
            let waits = state.follow(&self.native_id, updates);
            if was_recount || was_linked {
                for (id, child) in &state.children {
                    if !child.over() && !child.saw_subtrajectory_update && !updates.contains_key(id)
                    {
                        probe_ids.push(id.clone());
                    }
                }
            }
            let mut spawn_ids = Vec::new();
            for id in probe_ids {
                if state.probing.insert(id.clone()) {
                    spawn_ids.push(id);
                }
            }
            // A subagent the stream no longer names waits for nothing here.
            let withdrawn: Vec<String> = before
                .into_iter()
                .filter(|id| state.children[id].waiting.is_empty())
                .filter(|id| !waits.iter().any(|wait| &wait.child == id))
                .collect();
            (state.changes(), waits, withdrawn, spawn_ids)
        };
        for id in probe_ids {
            self.spawn_completion_probe(id);
        }
        for (turn, event) in events {
            self.emit(turn, event).await;
        }
        for child in withdrawn {
            self.child_interactions(&child, None, None, &BTreeMap::new())
                .await;
        }
        for wait in waits {
            self.child_interactions(
                &wait.child,
                wait.name,
                wait.trajectory_id.as_deref(),
                &wait.steps,
            )
            .await;
        }
        Ok(())
    }

    fn spawn_completion_probe(&self, id: String) {
        let session = self.clone();
        tokio::spawn(async move {
            session.probe_silent_subagent(id).await;
        });
    }

    async fn probe_silent_subagent(self, id: String) {
        const DELAYS_MS: &[u64] = &[1500, 1500, 2500, 5000];
        let mut step = 0usize;
        loop {
            if self.closing.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            let delay = DELAYS_MS[step.min(DELAYS_MS.len() - 1)];
            step += 1;
            tokio::time::sleep(Duration::from_millis(delay)).await;
            if self.closing.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            {
                let state = self.subagents.lock().await;
                let Some(child) = state.children.get(&id) else {
                    break;
                };
                if child.over() || child.saw_subtrajectory_update {
                    break;
                }
            }
            let Ok(client) = shared().client().await else {
                break;
            };
            let Ok(whole) = super::trajectory(&client, &id).await else {
                break;
            };
            let (events, wait_update, has_waiting) = {
                let mut state = self.subagents.lock().await;
                let Some(child) = state.children.get_mut(&id) else {
                    break;
                };
                if child.over() || child.saw_subtrajectory_update {
                    break;
                }
                let before_wait = child.waiting.clone();
                child.observe_trajectory(&id, &whole);
                let wait_update = (child.waiting != before_wait).then(|| {
                    (
                        child.label(),
                        child.trajectory_id.clone(),
                        child.waiting.clone(),
                    )
                });
                let has_waiting = !child.waiting.is_empty();
                (state.changes(), wait_update, has_waiting)
            };
            for (turn, event) in events {
                self.emit(turn, event).await;
            }
            if let Some((name, trajectory_id, waits)) = wait_update {
                self.child_interactions(&id, name, trajectory_id.as_deref(), &waits)
                    .await;
            }
            if !has_waiting && step >= 120 {
                break;
            }
        }
        self.subagents.lock().await.probing.remove(&id);
    }

    /// Stops one subagent (and whatever it started) or one background command;
    /// the others, and the conversation, go on.
    pub(crate) async fn stop_task(&self, id: &str) -> Result<bool, String> {
        let target = {
            let mut state = self.subagents.lock().await;
            if let Some(cmd) = state.commands.get_mut(id) {
                if cmd.over() {
                    return Ok(false);
                }
                cmd.stopped = true;
                StopTarget::Command(cmd.step_index)
            } else {
                match state.children.get(id) {
                    None => return Err("That task does not belong to this conversation.".into()),
                    // Nothing of it runs: there is nothing to stop.
                    Some(child) if child.over() => return Ok(false),
                    Some(_) => {}
                }
                let tree = state.tree(id);
                for child in &tree {
                    if let Some(child) = state.children.get_mut(child)
                        && !child.over()
                    {
                        child.stopped = true;
                    }
                }
                StopTarget::Subagent(tree)
            }
        };
        match target {
            StopTarget::Command(step_index) => {
                let stopped = async {
                    let client = shared().client().await?;
                    client
                        .call_with_timeout(
                            "CancelCascadeSteps",
                            &json!({"cascadeId": &*self.native_id, "stepIndices": [step_index]}),
                            STOP_DEADLINE,
                        )
                        .await
                }
                .await;
                if let Err(error) = stopped {
                    let mut state = self.subagents.lock().await;
                    if let Some(cmd) = state.commands.get_mut(id)
                        && !cmd.over()
                    {
                        cmd.stopped = false;
                    }
                    return Err(error);
                }
                let events = {
                    let mut state = self.subagents.lock().await;
                    if let Some(cmd) = state.commands.get_mut(id) {
                        cmd.lost = true;
                        cmd.took.get_or_insert_with(|| cmd.seen.elapsed());
                    }
                    state.changes()
                };
                for (turn, event) in events {
                    self.emit(turn, event).await;
                }
                Ok(true)
            }
            StopTarget::Subagent(tree) => {
                let stopped = async {
                    let client = shared().client().await?;
                    let told = client
                        .call_with_timeout(
                            "CancelCascadeInvocation",
                            &json!({"cascadeId": id, "killBackgroundTasks": true, "notifyParent": true}),
                            STOP_DEADLINE,
                        )
                        .await
                        .is_ok();
                    // The server names the whole tree, running or not: its answer is
                    // that the stop was taken, not what it found running.
                    match client
                        .call_with_timeout(
                            "ForceStopCascadeTree",
                            &json!({"conversationId": id}),
                            STOP_DEADLINE,
                        )
                        .await
                    {
                        Err(error) if !told => Err(error),
                        _ => Ok(()),
                    }
                }
                .await;
                if let Err(error) = stopped {
                    let mut state = self.subagents.lock().await;
                    for child in &tree {
                        if let Some(child) = state.children.get_mut(child)
                            && !child.over()
                        {
                            child.stopped = false;
                        }
                    }
                    return Err(error);
                }
                // Nothing of it is asked about any more.
                for child in tree {
                    self.child_interactions(&child, None, None, &BTreeMap::new())
                        .await;
                }
                Ok(true)
            }
        }
    }

    /// The person's own words for one subagent, in its own conversation.
    /// Measured on 2.19.1: one that is at work takes them at its next
    /// invocation; one that has ended, or was stopped, runs again on them.
    /// Either way it reports to its parent, which answers in a turn it
    /// begins.
    pub(crate) async fn message_task(&self, id: &str, prompt: &str) -> Result<bool, String> {
        if self.closing.load(std::sync::atomic::Ordering::Acquire) {
            return Err("Antigravity conversation is closed".into());
        }
        if !self.subagents.lock().await.knows(id) {
            return Err("That task does not belong to this conversation.".into());
        }
        let prompt = prompt.trim();
        if prompt.is_empty() {
            return Err("A message to a subagent needs words".into());
        }
        if prompt.len() > MESSAGE_LIMIT {
            return Err("That is too much to send a subagent at once".into());
        }
        let client = shared().client().await?;
        let status = client.call("GetUserStatus", &json!({})).await?;
        // Whether it runs is the server's to say now, not what the stream
        // last told.
        let (_, idle) = super::standing(&client, id).await?;
        // Reuse the conversation's full turn configuration (permission grants,
        // appended prompt sections, added folders, and customization discovery)
        // while omitting `customAgentSpec` so specialized subagents keep their
        // own agent type.
        let (cascade_config, _custom_spec) = self.build_turn_request_configs(&status).await?;
        let mut request = json!({"cascadeId": id, "items": [{"text": prompt}],
            "cascadeConfig": cascade_config});
        if !idle {
            request["deliveryStrategy"] = json!("MESSAGE_DELIVERY_STRATEGY_NEXT_INVOCATION");
            request["continueAfterInjection"] = json!(false);
        }
        client
            .call_with_timeout("SendUserCascadeMessage", &request, STOP_DEADLINE)
            .await?;
        let spawn_probe = {
            let mut state = self.subagents.lock().await;
            if let Some(child) = state.children.get_mut(id)
                && !child.saw_subtrajectory_update
            {
                child.fully_idle = false;
                child.running = true;
                child.stopped = false;
                child.took = None;
                state.probing.insert(id.to_owned())
            } else {
                false
            }
        };
        if spawn_probe {
            self.spawn_completion_probe(id.to_owned());
        }
        Ok(true)
    }

    /// What a subagent or background command has done so far, as text: `None`
    /// when `id` is no subagent (or when a background command's output file or
    /// journal tool call should be read directly by `task_output::read`).
    pub(crate) async fn task_output(&self, id: &str) -> Option<Result<ToolText, String>> {
        {
            let state = self.subagents.lock().await;
            if let Some(cmd) = state.commands.get(id) {
                return if cmd.output_file.is_none() {
                    cmd.output
                        .as_deref()
                        .map(|out| Ok(crate::tool_text::head_and_tail(out, OUTPUT_LIMIT)))
                } else {
                    None
                };
            }
            if !state.knows(id) {
                return None;
            }
        }
        Some(
            async {
                let client = shared().client().await?;
                let count = client
                    .call("GetAllCascadeTrajectories", &json!({}))
                    .await
                    .ok()
                    .and_then(|listing| {
                        listing
                            .pointer(&format!("/trajectorySummaries/{id}/stepCount"))
                            .and_then(Value::as_u64)
                    })
                    .and_then(|count| u32::try_from(count).ok())
                    .unwrap_or(0);
                let first = count.saturating_sub(OUTPUT_STEPS);
                let read = client
                    .call(
                        "GetCascadeTrajectorySteps",
                        &json!({"cascadeId": id, "stepOffset": first,
                            "trajectoryVerbosity": "CLIENT_TRAJECTORY_VERBOSITY_PROD_UI"}),
                    )
                    .await?;
                let steps = read["steps"].as_array().cloned().unwrap_or_default();
                let mut text = transcript(id, first, &steps);
                if first > 0 {
                    text = format!("… {first} earlier steps\n\n{text}");
                }
                Ok(crate::tool_text::head_and_tail(&text, OUTPUT_LIMIT))
            }
            .await,
        )
    }

    /// The conversation is closing: nothing it started may go on unseen.
    pub(super) async fn stop_subagents(&self) {
        let (live, events) = {
            let mut state = self.subagents.lock().await;
            let live = state.any_live();
            let events = state.close();
            (live, events)
        };
        self.forget_child_interactions().await;
        if live && let Ok(client) = shared().client().await {
            let _ = client
                .call_with_timeout(
                    "ForceStopCascadeTree",
                    &json!({"conversationId": &*self.native_id}),
                    Duration::from_secs(3),
                )
                .await;
        }
        for (turn, event) in events {
            self.emit(turn, event).await;
        }
    }
}

/// A subagent's steps as lines of text: what it was told, what it said, what
/// it ran and how that ended. Never its reasoning.
fn transcript(id: &str, first: u32, steps: &[Value]) -> String {
    let mut lines = Vec::new();
    for (at, step) in steps.iter().enumerate() {
        let index = first.saturating_add(at as u32);
        if let Some(input) = step.get("userInput") {
            // What the person told it themselves (`task.message`).
            if let Some(text) = input["userResponse"]
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                lines.push(
                    text.lines()
                        .map(|line| format!("› {line}"))
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            }
        } else if let Some(message) = step.get("systemMessage") {
            // A message with a title is one the server shows, unless it
            // says the message is hidden; its reminders to the model have
            // no title.
            if message.pointer("/renderInfo/hidden") == Some(&Value::Bool(true)) {
                continue;
            }
            let Some(title) = message
                .pointer("/renderInfo/title")
                .and_then(Value::as_str)
                .filter(|title| !title.trim().is_empty())
            else {
                continue;
            };
            // What one agent told another is read whole. The server's word
            // that a background command ended is its title: the rest names
            // the task and where its log is kept.
            let text: Vec<&str> = message
                .pointer("/renderInfo/contentBlocks")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|_| message["eventType"].as_str() != Some("task_notification"))
                .filter_map(|block| block["markdown"].as_str())
                .collect();
            lines.push(format!("── {title}\n{}", text.join("\n")).trim().to_owned());
        } else if let Some(planner) = step.get("plannerResponse") {
            if let Some(text) = planner["modifiedResponse"]
                .as_str()
                .filter(|text| !text.is_empty())
                .or_else(|| planner["response"].as_str())
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                lines.push(text.to_owned());
            }
        } else if let Some(SessionEventKind::ToolCall {
            title,
            status,
            detail,
            ..
        }) = projection::tool_event(id, index, step)
        {
            let mark = if waits(step) {
                "⏸"
            } else {
                match status {
                    ToolCallStatus::Completed => "✓",
                    ToolCallStatus::Failed => "✗",
                    ToolCallStatus::Cancelled => "■",
                    ToolCallStatus::Pending | ToolCallStatus::InProgress => "▶",
                }
            };
            let command = matches!(detail, Some(ToolDetail::Command { .. }));
            let mut line = format!("{mark} {}{}", if command { "$ " } else { "" }, title.trim());
            let output = match detail {
                Some(ToolDetail::Command { output, .. } | ToolDetail::Text { output, .. })
                    if command || status == ToolCallStatus::Failed =>
                {
                    output
                }
                _ => None,
            };
            if let Some(output) = output.filter(|output| !output.text.trim().is_empty()) {
                let shown = crate::tool_text::head_and_tail(output.text.trim_end(), COMMAND_OUTPUT);
                for row in shown.text.lines() {
                    line.push_str("\n    ");
                    line.push_str(row);
                }
            }
            lines.push(line);
        }
    }
    lines.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const NATIVE: &str = "50a781f0-ce26-4389-8a93-43c7ff4ec595";
    const CHILD: &str = "6ad87995-8b13-4709-9942-6cb3a914cc76";
    const DEEP: &str = "c71496cf-0952-4a8c-a721-363988f87696";

    fn frame(body: Value) -> serde_json::Map<String, Value> {
        body.as_object().unwrap().clone()
    }

    fn command(status: &str, wait: bool) -> Value {
        let mut step = json!({
            "type": "CORTEX_STEP_TYPE_GENERIC", "status": format!("CORTEX_STEP_STATUS_{status}"),
            "metadata": {"toolCall": {"id": "call_1", "name": "run_command"},
                "sourceTrajectoryStepInfo": {"trajectoryId": "t-child", "stepIndex": 2, "cascadeId": CHILD}},
            "generic": {"args": {"CommandLine": "echo hi > sub.txt", "Cwd": "/work",
                "toolAction": "Running shell command", "toolSummary": "Executing echo command"}}
        });
        if wait {
            step["requestedInteraction"] = json!({"permission": {"resource": {"action": "command", "target": "echo hi > sub.txt"}}});
        }
        step
    }

    fn delegation(turn: &TurnId, state: &mut State) -> SessionEventKind {
        let step = json!({"type": "CORTEX_STEP_TYPE_INVOKE_SUBAGENT", "status": "CORTEX_STEP_STATUS_DONE",
            "invokeSubagent": {
                "subagents": [{"typeName": "self", "role": "Shell Command Runner", "initialPrompt": "Run it."}],
                "results": [{"conversationId": CHILD}]}});
        let event = projection::tool_event(NATIVE, 2, &step).unwrap();
        assert_eq!(
            state.delegated(turn, &step, &event),
            Some(ToolCallStatus::InProgress),
            "at work, though the server calls the step done"
        );
        event
    }

    /// As recorded from 2.19.1 under the ask mode: named, at work, waiting
    /// for its command, allowed, done.
    #[test]
    fn a_subagent_is_a_task_from_its_start_to_its_end_and_its_row_ends_with_it() {
        let mut state = State::default();
        let turn = TurnId::new();
        delegation(&turn, &mut state);
        // First said idle, before it has begun.
        assert!(state
            .follow(NATIVE, &frame(json!({CHILD: {
                "metadata": {"parentConversationId": NATIVE, "rootConversationId": NATIVE,
                    "subagentSpec": {"typeName": "self", "role": "Shell Command Runner", "initialPrompt": "Run it."}},
                "status": "CASCADE_RUN_STATUS_IDLE", "fullyIdle": true}})))
            .is_empty());
        let events = state.changes();
        let [(None, SessionEventKind::TasksChanged { tasks })] = &events[..] else {
            panic!("{}", events.len());
        };
        assert_eq!(tasks.live_background.len(), 1, "not over before it began");
        let task = &tasks.items[0];
        assert_eq!(
            (
                task.id.as_str(),
                task.description.as_str(),
                task.kind.as_deref(),
                task.status.as_deref()
            ),
            (
                CHILD,
                "Shell Command Runner",
                Some("subagent"),
                Some("running")
            )
        );
        assert_eq!(task.origin_turn_id.as_ref(), Some(&turn));
        assert_eq!(
            task.tool_call_id.as_ref().map(ToolCallId::as_str),
            Some(format!("antigravity-{NATIVE}-step-2").as_str())
        );

        // It waits for the person: said so, and handed on to be asked.
        let waits = state.follow(
            NATIVE,
            &frame(json!({CHILD: {
            "status": "CASCADE_RUN_STATUS_RUNNING", "fullyIdle": false,
            "stepsUpdate": {"indices": [2], "steps": [command("WAITING", true)], "totalLength": 3},
            "waitingSteps": [{"stepIndex": 2, "step": command("WAITING", true)}]}})),
        );
        assert_eq!(waits.len(), 1);
        assert_eq!(
            (
                waits[0].child.as_str(),
                waits[0].name.as_deref(),
                waits[0].steps.keys().copied().collect::<Vec<_>>()
            ),
            (CHILD, Some("Shell Command Runner"), vec![2])
        );
        let events = state.changes();
        let [(None, SessionEventKind::TasksChanged { tasks })] = &events[..] else {
            panic!()
        };
        assert_eq!(tasks.items[0].status.as_deref(), Some("waitingApproval"));
        assert_eq!(tasks.items[0].summary.as_deref(), Some("echo hi > sub.txt"));
        // The same frame again tells nothing.
        assert!(
            state
                .follow(
                    NATIVE,
                    &frame(
                        json!({CHILD: {"status": "CASCADE_RUN_STATUS_RUNNING", "fullyIdle": false}})
                    )
                )
                .is_empty()
        );
        assert!(state.changes().is_empty());

        // Allowed: it no longer waits.
        let waits = state.follow(NATIVE, &frame(json!({CHILD: {
            "status": "CASCADE_RUN_STATUS_RUNNING", "fullyIdle": false,
            "stepsUpdate": {"indices": [2], "steps": [command("RUNNING", false)], "totalLength": 3}}})));
        assert!(waits.len() == 1 && waits[0].steps.is_empty());
        assert_eq!(
            match &state.changes()[..] {
                [(None, SessionEventKind::TasksChanged { tasks })] => tasks.items[0].status.clone(),
                _ => None,
            },
            Some("running".into())
        );

        // Its last words, then everything of it idle: the task and its row end.
        state.follow(NATIVE, &frame(json!({CHILD: {
            "status": "CASCADE_RUN_STATUS_IDLE", "fullyIdle": true,
            "stepsUpdate": {"indices": [5], "steps": [{"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE",
                "status": "CORTEX_STEP_STATUS_DONE", "plannerResponse": {"response": "I ran it and told the parent."}}], "totalLength": 6}}})));
        let events = state.changes();
        let [
            (None, SessionEventKind::TasksChanged { tasks }),
            (
                Some(row_turn),
                SessionEventKind::ToolCall {
                    status,
                    detail,
                    title,
                    ..
                },
            ),
        ] = &events[..]
        else {
            panic!("{}", events.len());
        };
        assert!(tasks.live_background.is_empty());
        assert_eq!(tasks.items[0].status.as_deref(), Some("completed"));
        assert_eq!(
            tasks.items[0].summary.as_deref(),
            Some("I ran it and told the parent.")
        );
        assert!(tasks.items[0].duration_ms.is_some());
        assert_eq!((row_turn, status), (&turn, &ToolCallStatus::Completed));
        assert!(!title.is_empty());
        let Some(ToolDetail::Text { input, output, .. }) = detail else {
            panic!()
        };
        assert!(
            input
                .as_ref()
                .unwrap()
                .text
                .contains("Shell Command Runner")
        );
        assert_eq!(
            output.as_ref().unwrap().text,
            "I ran it and told the parent."
        );
        assert!(state.changes().is_empty());
    }

    #[test]
    fn only_a_completed_task_publishes_its_whole_report() {
        let body = "Verified 中文 🦀.\n".repeat(120);
        for end in ["completed", "stopped", "lost"] {
            let mut state = State::default();
            delegation(&TurnId::new(), &mut state);
            state.follow(
                NATIVE,
                &frame(json!({CHILD: {
                    "status": "CASCADE_RUN_STATUS_RUNNING", "fullyIdle": false,
                    "stepsUpdate": {"indices": [1], "steps": [{
                        "status": "CORTEX_STEP_STATUS_DONE",
                        "plannerResponse": {"response": body, "rawThinking": "private"}
                    }]}
                }})),
            );
            assert!(state.tasks().items[0].report.is_none(), "still working");
            if end == "lost" {
                state.recount();
                state.follow(NATIVE, &serde_json::Map::new());
            } else {
                state.children.get_mut(CHILD).unwrap().stopped = end == "stopped";
                state.follow(
                    NATIVE,
                    &frame(json!({CHILD: {
                        "status": "CASCADE_RUN_STATUS_IDLE", "fullyIdle": true
                    }})),
                );
            }
            let tasks = state.tasks();
            let report = tasks.items[0].report.as_ref();
            if end == "completed" {
                // The whole message, less the blank space around it.
                assert_eq!(report.unwrap().text, body.trim());
                assert!(tasks.items[0].summary.as_ref().unwrap().len() < body.len());
            } else {
                assert!(
                    report.is_none(),
                    "stopped or lost is not a completion report"
                );
            }
        }
    }

    #[test]
    fn a_stopped_subagent_and_one_the_stream_no_longer_names_are_said_stopped() {
        let mut state = State::default();
        let turn = TurnId::new();
        delegation(&turn, &mut state);
        let running = json!({CHILD: {"status": "CASCADE_RUN_STATUS_RUNNING", "fullyIdle": false}});
        state.follow(NATIVE, &frame(running.clone()));
        state.changes();
        // Its own subagent is under it, and stops with it.
        state.follow(
            NATIVE,
            &frame(json!({DEEP: {
            "metadata": {"parentConversationId": CHILD, "rootConversationId": NATIVE,
                "subagentSpec": {"typeName": "subagent_b", "role": "Subagent B"}},
            "status": "CASCADE_RUN_STATUS_RUNNING", "fullyIdle": false}})),
        );
        assert_eq!(
            state.tree(CHILD),
            BTreeSet::from([CHILD.to_owned(), DEEP.to_owned()])
        );
        let tasks = state.tasks();
        assert_eq!(tasks.live_background.len(), 2);
        assert_eq!(
            tasks.items[1].tool_call_id, tasks.items[0].tool_call_id,
            "a subagent's subagent belongs to the same delegation"
        );
        for id in [CHILD, DEEP] {
            state.children.get_mut(id).unwrap().stopped = true;
        }
        state.follow(
            NATIVE,
            &frame(json!({
            CHILD: {"status": "CASCADE_RUN_STATUS_IDLE", "fullyIdle": true},
            DEEP: {"status": "CASCADE_RUN_STATUS_IDLE", "fullyIdle": true}})),
        );
        let events = state.changes();
        assert!(
            matches!(&events[0], (None, SessionEventKind::TasksChanged { tasks })
            if tasks.live_background.is_empty() && tasks.items.iter().all(|task| task.status.as_deref() == Some("stopped")))
        );
        assert!(matches!(
            &events[1],
            (
                Some(_),
                SessionEventKind::ToolCall {
                    status: ToolCallStatus::Cancelled,
                    ..
                }
            )
        ));

        // Told to go on, it is at work again and no longer stopped, and so is
        // the row of its delegation.
        state.follow(NATIVE, &frame(running));
        assert_eq!(state.tasks().items[0].status.as_deref(), Some("running"));
        let events = state.changes();
        assert!(
            events
                .iter()
                .any(|(row_turn, event)| row_turn.as_ref() == Some(&turn)
                    && matches!(
                        event,
                        SessionEventKind::ToolCall {
                            status: ToolCallStatus::InProgress,
                            ..
                        }
                    )),
            "the row is at work again"
        );
        assert!(state.changes().is_empty());

        // The stream taken up again without it: it is not running any more.
        state.recount();
        assert!(state.follow(NATIVE, &serde_json::Map::new()).is_empty());
        let tasks = state.tasks();
        assert!(tasks.live_background.is_empty());
        assert_eq!(tasks.items[0].status.as_deref(), Some("stopped"));
    }

    #[test]
    fn what_is_not_this_conversations_is_not_followed_and_earlier_tasks_are_kept() {
        let earlier = SessionTasks {
            items: vec![SessionTask {
                model: None,
                reasoning_effort: None,
                id: "old".into(),
                description: "Earlier".into(),
                kind: Some("subagent".into()),
                workflow_name: None,
                tool_call_id: None,
                origin_turn_id: None,
                status: Some("completed".into()),
                backgrounded: Some(true),
                ambient: false,
                summary: None,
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
            }],
            ..SessionTasks::default()
        };
        let mut state = State::recorded(Some(&earlier));
        // Nothing to tell until a subagent is seen.
        assert!(state.changes().is_empty());
        state.follow(NATIVE, &frame(json!({
            "not-an-id": {"status": "CASCADE_RUN_STATUS_RUNNING"},
            DEEP: {"metadata": {"rootConversationId": "another-root"}, "status": "CASCADE_RUN_STATUS_RUNNING"},
            CHILD: {"metadata": {"parentConversationId": NATIVE, "rootConversationId": NATIVE,
                "subagentSpec": {"typeName": "self"}}, "status": "CASCADE_RUN_STATUS_RUNNING", "fullyIdle": false}})));
        let tasks = state.tasks();
        assert_eq!(
            tasks
                .items
                .iter()
                .map(|task| task.id.as_str())
                .collect::<Vec<_>>(),
            ["old", CHILD]
        );
        // Named by its kind when it was given no role.
        assert_eq!(tasks.items[1].description, "self");
        assert!(!state.knows(DEEP) && !state.knows("not-an-id") && state.knows(CHILD));
    }

    #[test]
    fn cold_metadata_only_idle_ends_a_recorded_child_but_not_a_new_one() {
        let turn = TurnId::parse("recorded-turn").unwrap();
        let mut live = State::default();
        delegation(&turn, &mut live);
        let recorded = live.tasks();
        let mut reopened = State::recorded(Some(&recorded));
        let idle = frame(
            json!({CHILD:{"metadata":{"subagentSpec":{"typeName":"self"}},
            "status":"CASCADE_RUN_STATUS_IDLE","fullyIdle":true}}),
        );
        reopened.follow(NATIVE, &idle);
        assert_eq!(
            reopened.tasks().items[0].status.as_deref(),
            Some("completed")
        );
        assert!(reopened.tasks().live_background.is_empty());
        let mut fresh = State::default();
        fresh.follow(NATIVE, &idle);
        assert_eq!(fresh.tasks().items[0].status.as_deref(), Some("running"));
    }

    #[test]
    fn output_is_what_it_was_told_said_and_ran_without_its_reasoning() {
        let steps = [
            json!({"type": "CORTEX_STEP_TYPE_SYSTEM_MESSAGE", "systemMessage": {"message": "raw", "renderInfo": {
                "title": "Message from Parent Agent", "contentBlocks": [{"markdown": "Run `echo hi`."}]}}}),
            json!({"type": "CORTEX_STEP_TYPE_SYSTEM_MESSAGE", "systemMessage": {"message": "This is a periodic system reminder."}}),
            json!({"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE", "plannerResponse": {"response": "", "thinking": "PRIVATE"}}),
            json!({"type": "CORTEX_STEP_TYPE_RUN_COMMAND", "status": "CORTEX_STEP_STATUS_DONE",
                "runCommand": {"commandLine": "echo hi", "combinedOutput": {"full": "hi\n"}}}),
            command("WAITING", true),
            json!({"type": "CORTEX_STEP_TYPE_USER_INPUT", "userInput": {"userResponse": "Stop that.\nRun `ls`."}}),
            json!({"type": "CORTEX_STEP_TYPE_SYSTEM_MESSAGE", "systemMessage": {"message": "raw", "renderInfo": {
                "title": "Run sleep command was canceled", "hidden": true, "contentBlocks": [{"markdown": "PRIVATE"}]}}}),
            json!({"type": "CORTEX_STEP_TYPE_SYSTEM_MESSAGE", "systemMessage": {"message": "raw", "eventType": "task_notification", "renderInfo": {
                "title": "Run sleep command finished", "contentBlocks": [{"markdown": "Task id x finished. Log: file:///PRIVATE/task-2.log"}]}}}),
            json!({"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE", "plannerResponse": {"response": "Done.", "thinking": "PRIVATE"}}),
        ];
        assert_eq!(
            transcript(CHILD, 0, &steps),
            "── Message from Parent Agent\nRun `echo hi`.\n\n✓ $ echo hi\n    hi\n\n⏸ $ echo hi > sub.txt\n\n› Stop that.\n› Run `ls`.\n\n── Run sleep command finished\n\nDone."
        );
    }

    #[test]
    fn opening_an_empty_conversation_publishes_observed_empty_tasks_and_closing_stops_observing() {
        let mut state = State::recorded(None);
        let initial = state.initial_tasks();
        assert!(initial.observing);
        assert!(initial.items.is_empty());
        assert!(initial.live_background.is_empty());

        let events = state.close();
        let [(None, SessionEventKind::TasksChanged { tasks })] = &events[..] else {
            panic!("expected TasksChanged on close, got {}", events.len());
        };
        assert!(!tasks.observing);
        assert!(tasks.items.is_empty());
        assert!(tasks.live_background.is_empty());
    }

    #[test]
    fn background_commands_are_tracked_from_start_to_completion_failure_and_stop() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = AgentPath::new(dir.path().to_string_lossy().into_owned()).unwrap();
        let folder = dir.path().join(NATIVE);
        let log_dir = folder.join(".system_generated/tasks");
        std::fs::create_dir_all(&log_dir).unwrap();
        let log_file = log_dir.join("task-2.log");
        std::fs::write(&log_file, "BG_OK").unwrap();
        let log_uri = policy::file_uri(&log_file.to_string_lossy()).unwrap();
        let expected_output = AgentPath::new(log_file.to_string_lossy().into_owned()).unwrap();
        let task_id = format!("{NATIVE}/task-2");
        let turn = TurnId::parse("turn-bg").unwrap();

        let mut state = State::recorded(None);
        let _ = state.initial_tasks();

        // Foreground command before waitMsBeforeAsync expires: no taskDetails, not a background task.
        let fg_update = json!({
            "mainTrajectoryUpdate": {
                "stepsUpdate": {
                    "indices": [2],
                    "steps": [{
                        "type": "CORTEX_STEP_TYPE_RUN_COMMAND",
                        "status": "CORTEX_STEP_STATUS_RUNNING",
                        "runCommand": {
                            "commandLine": "sh -c 'sleep 3; printf BG_OK'",
                            "cwd": cwd.as_str(),
                            "blocking": true,
                            "waitMsBeforeAsync": "500"
                        }
                    }]
                }
            }
        });
        assert!(!state.has_command_updates(&fg_update));

        // Outlasts waitMsBeforeAsync: step gets taskDetails and backgroundTasksUpdate arrives.
        let bg_start = json!({
            "mainTrajectoryUpdate": {
                "stepsUpdate": {
                    "indices": [2],
                    "steps": [{
                        "type": "CORTEX_STEP_TYPE_RUN_COMMAND",
                        "status": "CORTEX_STEP_STATUS_RUNNING",
                        "metadata": {
                            "createdAt": "2026-10-17T06:31:46.067601707Z",
                            "startedAt": "2026-10-17T06:31:46.203432847Z"
                        },
                        "runCommand": {
                            "commandLine": "sh -c 'sleep 3; printf BG_OK'",
                            "proposedCommandLine": "sh -c 'sleep 3; printf BG_OK'",
                            "cwd": cwd.as_str(),
                            "waitMsBeforeAsync": "500"
                        },
                        "taskDetails": {
                            "id": task_id,
                            "logUri": log_uri,
                            "description": "sh -c 'sleep 3; printf BG_OK'",
                            "title": "Shell execution"
                        }
                    }]
                }
            },
            "backgroundTasksUpdate": {
                "indices": [0],
                "backgroundTasks": [{
                    "taskSnapshot": {
                        "taskId": task_id,
                        "toolName": "run_command",
                        "toolSummary": "Shell execution",
                        "description": "sh -c 'sleep 3; printf BG_OK'",
                        "startTime": "2026-10-17T06:31:46.067601707Z",
                        "stepIndex": 2,
                        "logUri": log_uri
                    }
                }],
                "totalLength": 1
            }
        });
        assert!(state.has_command_updates(&bg_start));
        state.observe_commands(NATIVE, &bg_start, &folder, |idx| {
            (idx == 2).then(|| turn.clone())
        });
        let events = state.changes();
        let [(None, SessionEventKind::TasksChanged { tasks })] = &events[..] else {
            panic!("expected TasksChanged");
        };
        assert_eq!(tasks.live_background.len(), 1);
        assert_eq!(tasks.live_background[0].id, task_id);
        assert_eq!(tasks.live_background[0].description, "Shell execution");
        let item = &tasks.items[0];
        assert_eq!(item.id, task_id);
        assert_eq!(item.kind.as_deref(), Some("command"));
        assert_eq!(item.description, "Shell execution");
        assert_eq!(
            item.summary.as_deref(),
            Some("sh -c 'sleep 3; printf BG_OK'")
        );
        assert_eq!(item.status.as_deref(), Some("running"));
        assert_eq!(item.origin_turn_id.as_ref(), Some(&turn));
        assert_eq!(
            item.tool_call_id.as_ref().map(ToolCallId::as_str),
            Some(format!("antigravity-{NATIVE}-step-2").as_str())
        );
        assert_eq!(item.cwd.as_ref(), Some(&cwd));
        assert_eq!(item.output_file.as_ref(), Some(&expected_output));

        // Completion frame (Frame 41 followed by Frame 45 empty backgroundTasksUpdate).
        let bg_done = json!({
            "mainTrajectoryUpdate": {
                "stepsUpdate": {
                    "indices": [2],
                    "steps": [{
                        "type": "CORTEX_STEP_TYPE_RUN_COMMAND",
                        "status": "CORTEX_STEP_STATUS_DONE",
                        "metadata": {
                            "startedAt": "2026-10-17T06:31:46.203432847Z",
                            "completedAt": "2026-10-17T06:31:49.237674950Z"
                        },
                        "runCommand": {
                            "commandLine": "sh -c 'sleep 3; printf BG_OK'",
                            "cwd": cwd.as_str(),
                            "exitCode": 0,
                            "combinedOutput": {"full": "BG_OK"}
                        },
                        "taskDetails": {
                            "id": task_id,
                            "logUri": log_uri,
                            "description": "sh -c 'sleep 3; printf BG_OK'",
                            "title": "Shell execution"
                        }
                    }]
                }
            },
            "backgroundTasksUpdate": {}
        });
        state.observe_commands(NATIVE, &bg_done, &folder, |_| Some(turn.clone()));
        let events = state.changes();
        let [(None, SessionEventKind::TasksChanged { tasks })] = &events[..] else {
            panic!("expected TasksChanged on completion");
        };
        assert!(tasks.live_background.is_empty());
        let item = &tasks.items[0];
        assert_eq!(item.status.as_deref(), Some("completed"));
        assert_eq!(item.exit_code, Some(0));
        assert_eq!(item.duration_ms, Some(3034));

        // Seeding from trajectory on reopen preserves turn and completed status.
        let mut anchors = Anchors::new(NATIVE);
        anchors.turns.push(super::super::super::anchors::Anchor {
            turn_id: turn.clone(),
            step_index: 0,
        });
        let traj = json!({
            "trajectory": {
                "steps": [
                    {},
                    {},
                    bg_done["mainTrajectoryUpdate"]["stepsUpdate"]["steps"][0]
                ]
            }
        });
        let mut reopened = State::recorded(None);
        reopened.seed_trajectory(NATIVE, &traj, &anchors, &folder);
        let seeded = reopened.initial_tasks();
        assert!(seeded.observing);
        assert!(seeded.live_background.is_empty());
        assert_eq!(seeded.items.len(), 1);
        assert_eq!(seeded.items[0].id, task_id);
        assert_eq!(seeded.items[0].status.as_deref(), Some("completed"));
        assert_eq!(seeded.items[0].origin_turn_id.as_ref(), Some(&turn));
        assert_eq!(seeded.items[0].duration_ms, Some(3034));
    }

    #[test]
    fn parent_system_message_completes_delegated_subagent_without_subtrajectory_updates() {
        let turn = TurnId::parse("turn-1").unwrap();
        let mut state = State::recorded(None);
        let _ = state.initial_tasks();
        let _ = delegation(&turn, &mut state);
        assert!(!state.changes().is_empty());

        // Stream reconnect without subtrajectoryUpdates keeps silent 2.32.1 children alive.
        let empty = serde_json::Map::new();
        state.recount();
        assert!(state.follow(NATIVE, &empty).is_empty());
        assert!(!state.children[CHILD].over());

        let idle_frame = json!({
            "mainTrajectoryUpdate": {
                "stepsUpdate": {
                    "indices": [5],
                    "steps": [{
                        "type": "CORTEX_STEP_TYPE_SYSTEM_MESSAGE",
                        "status": "CORTEX_STEP_STATUS_DONE",
                        "systemMessage": {
                            "message": format!("[Message] timestamp=2026-11-15T02:58:54Z sender=system priority=MESSAGE_PRIORITY_HIGH content=Subagent {CHILD} has gone idle. This was the subagent's most recent response: WIN_SUB_OK"),
                            "renderInfo": {
                                "title": "System Message",
                                "contentBlocks": [{"markdown": format!("Subagent {CHILD} has gone idle. This was the subagent's most recent response: WIN_SUB_OK")}]
                            }
                        }
                    }]
                }
            }
        });
        assert!(state.has_subagent_step_updates(&idle_frame));
        assert!(state.observe_subagent_steps(&idle_frame, &empty).is_empty());

        let events = state.changes();
        assert_eq!(events.len(), 2);
        let (None, SessionEventKind::TasksChanged { tasks }) = &events[0] else {
            panic!("expected TasksChanged: {events:?}");
        };
        assert_eq!(tasks.items[0].status.as_deref(), Some("completed"));
        assert_eq!(
            tasks.items[0].report.as_ref().map(|r| r.text.as_str()),
            Some("WIN_SUB_OK")
        );
        let (Some(tid), SessionEventKind::ToolCall { status, detail, .. }) = &events[1] else {
            panic!("expected ToolCall: {events:?}");
        };
        assert_eq!(tid, &turn);
        assert_eq!(status, &ToolCallStatus::Completed);
        let Some(ToolDetail::Text {
            output: Some(output),
            ..
        }) = detail
        else {
            panic!("expected output detail: {detail:?}");
        };
        assert_eq!(output.text, "WIN_SUB_OK");
    }

    #[test]
    fn agent_message_records_fallback_and_trajectory_snapshot_completes_child() {
        let turn = TurnId::parse("turn-br").unwrap();
        let mut state = State::recorded(None);
        let _ = state.initial_tasks();
        let _ = delegation(&turn, &mut state);
        let _ = state.changes();

        let empty = serde_json::Map::new();
        let msg_frame = json!({
            "mainTrajectoryUpdate": {
                "stepsUpdate": {
                    "indices": [12],
                    "steps": [{
                        "type": "CORTEX_STEP_TYPE_SYSTEM_MESSAGE",
                        "status": "CORTEX_STEP_STATUS_DONE",
                        "systemMessage": {
                            "eventType": "agent_message",
                            "message": format!("[Message] timestamp=2026-11-15T02:59:36Z sender={CHILD} priority=MESSAGE_PRIORITY_HIGH content=Heading is WIN_BR_OK"),
                            "renderInfo": {
                                "title": "Message from Browser Inspector (browser)",
                                "contentBlocks": [{"markdown": "Heading is WIN_BR_OK"}]
                            }
                        }
                    }]
                }
            }
        });
        assert!(state.has_subagent_step_updates(&msg_frame));
        assert_eq!(
            state.observe_subagent_steps(&msg_frame, &empty),
            vec![CHILD.to_owned()]
        );
        assert!(!state.children[CHILD].over());

        state.children.get_mut(CHILD).unwrap().observe_trajectory(
            CHILD,
            &json!({
                "status": "CASCADE_RUN_STATUS_IDLE",
                "trajectory": {
                    "steps": [{
                        "type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE",
                        "status": "CORTEX_STEP_STATUS_DONE",
                        "plannerResponse": { "response": "WIN_BR_OK" }
                    }]
                }
            }),
        );
        let events = state.changes();
        let (None, SessionEventKind::TasksChanged { tasks }) = &events[0] else {
            panic!("expected TasksChanged: {events:?}");
        };
        assert_eq!(tasks.items[0].status.as_deref(), Some("completed"));
        assert_eq!(
            tasks.items[0].report.as_ref().map(|r| r.text.as_str()),
            Some("WIN_BR_OK")
        );
        assert!(matches!(
            &events[1],
            (
                Some(_),
                SessionEventKind::ToolCall {
                    status: ToolCallStatus::Completed,
                    ..
                }
            )
        ));
    }

    #[test]
    fn observe_trajectory_tracks_trajectory_id_and_waiting_steps_when_silent() {
        let turn = TurnId::parse("turn-wait").unwrap();
        let mut state = State::recorded(None);
        let _ = state.initial_tasks();
        let _ = delegation(&turn, &mut state);
        assert!(state.linked);

        let child = state.children.get_mut(CHILD).unwrap();
        child.observe_trajectory(
            CHILD,
            &json!({
                "status": "CASCADE_RUN_STATUS_RUNNING",
                "trajectory": {
                    "trajectoryId": "traj-child-1",
                    "steps": [{
                        "type": "CORTEX_STEP_TYPE_GENERIC",
                        "status": "CORTEX_STEP_STATUS_WAITING",
                        "requestedInteraction": {
                            "runCommand": { "commandLine": "rm -f /outside" }
                        }
                    }]
                }
            }),
        );
        assert_eq!(child.trajectory_id.as_deref(), Some("traj-child-1"));
        assert_eq!(child.waiting.len(), 1);
        assert_eq!(child.status(), "waitingApproval");
    }
}
