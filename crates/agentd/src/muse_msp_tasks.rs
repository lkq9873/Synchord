//! Muse Code's tool tasks in the Background view (tdd SS3.13–3.15, SS4.5.5).
//!
//! Every `toolCall` item is a task whose id is its `itemId`. Measured on Muse
//! Code 1.3.0 (`muse-spark-1.2` at `minimal`): `task/background`
//! on a running `bash` item flips it with `item/updated` (`background: true`,
//! `backgroundInitiator: "user"`) before the ack; the model moves on and the
//! turn ends while the command runs; its `item/completed` comes later under
//! the turn that started it, and Muse then begins a turn of its own about the
//! result. `task/stop` ends one as `cancelled` ("cancelled by runtime
//! client"), likewise followed by a turn Muse begins. Both acks are admission
//! only: `task/stop` of a finished task is accepted too.
//!
//! Shown: tasks in the background, and a command running in the foreground
//! while it runs, which is what lets the transcript offer to background it. A
//! command that ends where it ran is no background task and leaves the view.

use serde_json::Value;
use synchord_protocol::{
    BackgroundTaskReference, SessionTask, SessionTasks, ToolCallStatus, ToolKind, TurnId,
};

use crate::tool_text::truncate_line;

/// Finished background tasks kept for the view; running ones are never cut.
const HISTORY: usize = 32;

#[derive(Default)]
pub(crate) struct MspTasks {
    view: SessionTasks,
    /// Revision per task, so a stale item never overwrites a newer one.
    revisions: std::collections::HashMap<String, u64>,
    /// Tasks a previous host last reported running. Their state is unknown
    /// now: they keep that last report, and are not claimed live.
    orphaned: std::collections::HashSet<String>,
}

impl MspTasks {
    /// Start from what a conversation's record last showed: the history
    /// stays, and nothing is claimed to be running on a host that is gone.
    pub(crate) fn resume(recorded: Option<SessionTasks>) -> Self {
        let mut view = recorded.unwrap_or_default();
        view.live_background.clear();
        // A foreground command belonged to the process that ran it.
        view.items.retain(|task| task.backgrounded != Some(false));
        view.observing = true;
        view.observation_error = None;
        let orphaned = view
            .items
            .iter()
            .filter(|task| task.status.as_deref() == Some("running"))
            .map(|task| task.id.clone())
            .collect();
        Self {
            view,
            revisions: Default::default(),
            orphaned,
        }
    }

    pub(crate) fn view(&self) -> SessionTasks {
        self.view.clone()
    }

    /// Fold one item. `Some` is the task's end -- a background task that
    /// finished, failed or was stopped -- in words for the turn Muse begins
    /// about it; `changed` says whether the view moved.
    pub(crate) fn apply(&mut self, item: &Value) -> Applied {
        let mut applied = Applied::default();
        if let Some(workflow) = crate::muse_msp_workflows::Workflow::read(item) {
            return self.apply_workflow(item, &workflow);
        }
        if item.get("kind").and_then(Value::as_str) == Some("subagent") {
            return self.apply_subagent(item);
        }
        if item.get("kind").and_then(Value::as_str) != Some("toolCall") {
            return applied;
        }
        let Some(id) = item
            .get("itemId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 512)
        else {
            return applied;
        };
        let revision = item.get("revision").and_then(Value::as_u64).unwrap_or(0);
        if self.revisions.get(id).is_some_and(|seen| revision <= *seen) {
            return applied;
        }
        let status = item
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("inProgress");
        let running = status == "inProgress";
        let background = item.get("background").and_then(Value::as_bool) == Some(true);
        let tool = item.get("tool").and_then(Value::as_str).unwrap_or("tool");
        let index = self.view.items.iter().position(|task| task.id == id);
        let foreground_command =
            crate::muse_msp_tools::tool_kind(tool) == ToolKind::Execute && running;
        match index {
            None if !background && !foreground_command => return applied,
            // A command that ended where it ran was never background work.
            Some(index)
                if !background
                    && !running
                    && self.view.items[index].backgrounded == Some(false) =>
            {
                self.view.items.remove(index);
                self.revisions.remove(id);
                self.refresh();
                applied.changed = true;
                return applied;
            }
            _ => {}
        }
        self.revisions.insert(id.to_owned(), revision);
        self.orphaned.remove(id);
        let index = index.unwrap_or_else(|| {
            self.view.items.push(SessionTask {
                model: None,
                reasoning_effort: None,
                id: id.to_owned(),
                description: String::new(),
                kind: None,
                workflow_name: None,
                tool_call_id: crate::muse_msp_tools::tool_call_id(id),
                origin_turn_id: None,
                status: None,
                backgrounded: None,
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
            });
            self.view.items.len() - 1
        });
        let task = &mut self.view.items[index];
        let was_running = task.status.as_deref() == Some("running");
        let args = item
            .get("args")
            .and_then(Value::as_str)
            .and_then(|args| serde_json::from_str::<Value>(args).ok())
            .unwrap_or(Value::Null);
        task.description = describe(tool, &args);
        task.kind = Some(tool.chars().take(64).collect());
        if task.origin_turn_id.is_none() {
            task.origin_turn_id = item
                .get("turnId")
                .and_then(Value::as_str)
                .and_then(|turn| TurnId::parse(turn).ok());
        }
        // Muse's own word for an ending, verbatim: `cancelled`, `rejected` and
        // `timedOut` are not success, and a new one must not become it.
        task.status = Some(if running {
            "running".to_owned()
        } else {
            status.chars().take(64).collect()
        });
        task.backgrounded = Some(background || task.backgrounded == Some(true));
        task.error = item
            .get("failureReason")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|reason| !reason.is_empty() && status != "completed")
            .map(|reason| truncate_line(reason, 512));
        if task.backgrounded == Some(true) && was_running && !running {
            applied.ended = Some(ended(&task.description, status));
        }
        self.refresh();
        applied.changed = true;
        applied
    }

    /// A task for work the model started that answers to a control id
    /// rather than an item id: a workflow's run (`workflow/cancel`), a
    /// subagent's id (`subagent/stop`). `None`: this revision is stale.
    fn agent_task(&mut self, id: &str, kind: &str, item: &Value) -> Option<(usize, bool)> {
        let revision = item.get("revision").and_then(Value::as_u64).unwrap_or(0);
        if self.revisions.get(id).is_some_and(|seen| revision <= *seen) {
            return None;
        }
        self.revisions.insert(id.to_owned(), revision);
        self.orphaned.remove(id);
        let index = self
            .view
            .items
            .iter()
            .position(|task| task.id == id)
            .unwrap_or_else(|| {
                self.view.items.push(SessionTask {
                    model: None,
                    reasoning_effort: None,
                    id: id.to_owned(),
                    description: String::new(),
                    kind: Some(kind.to_owned()),
                    workflow_name: None,
                    tool_call_id: item
                        .get("itemId")
                        .and_then(Value::as_str)
                        .and_then(crate::muse_msp_tools::tool_call_id),
                    origin_turn_id: item
                        .get("turnId")
                        .and_then(Value::as_str)
                        .and_then(|turn| TurnId::parse(turn).ok()),
                    status: None,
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
                });
                self.view.items.len() - 1
            });
        let was_running = self.view.items[index].status.as_deref() == Some("running");
        Some((index, was_running))
    }

    /// A workflow is a task of its own, under its run id -- the name
    /// `workflow/cancel` takes -- from launch to end.
    fn apply_workflow(
        &mut self,
        item: &Value,
        workflow: &crate::muse_msp_workflows::Workflow,
    ) -> Applied {
        let mut applied = Applied::default();
        if crate::muse_msp_workflows::is_reconciler(item) {
            // Routing, not work: the run continues in the continuation
            // item that follows. Ending the task here would flip it
            // completed and back to running within the same resume.
            return applied;
        }
        let id = workflow.run_id.as_str();
        if id.len() > 512 {
            return applied;
        }
        if crate::muse_msp_workflows::is_resume_item(item, id) {
            // The run continues in a new item whose revisions restart at
            // 1: forget the held item's, or the handoff folds as stale.
            self.revisions.remove(id);
        }
        let Some((index, was_running)) = self.agent_task(id, "workflow", item) else {
            return applied;
        };
        let status = item
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("inProgress");
        let running = status == "inProgress";
        let task = &mut self.view.items[index];
        // The badge says it is a workflow; its name is the description.
        task.description = workflow.name.clone();
        // A paused run stays `inProgress`: it is held, not live, and no
        // turn follows the pause, so it is shown without an end notice.
        task.status = Some(if running && workflow.paused {
            "paused".to_owned()
        } else if running {
            "running".to_owned()
        } else {
            status.chars().take(64).collect()
        });
        // Retryable is what `task.retry` resolves: running, unheld, one
        // live child. The thirty-second cooldown after an accepted retry
        // clears it at emit, where the session's retry clock lives.
        task.retryable = running
            && !workflow.paused
            && crate::muse_msp_workflows::retry_target(&workflow.children).is_some();
        // Resumable is what `task.resume` resolves: a held run. The host
        // version and the cooldown after an accepted resume clear it at
        // emit, where the session owns both.
        task.resumable = running && workflow.paused;
        // Pausable is what `task.pause` resolves: a running, unheld run.
        // The host version clears it at emit, where the session owns it:
        // a pause is offered only where a resume can bring the run back.
        task.pausable = running && !workflow.paused;
        let agents = workflow.children.len();
        task.summary = workflow.summary.clone().or_else(|| {
            (agents > 0).then(|| {
                let ended = workflow
                    .children
                    .iter()
                    .filter(|child| {
                        matches!(child.state.as_str(), "completed" | "failed" | "cancelled")
                    })
                    .count();
                format!("{ended} of {agents} agents done")
            })
        });
        task.usage = workflow
            .tokens()
            .map(|tokens| synchord_protocol::SessionTaskUsage {
                tokens,
                tool_calls: 0,
                duration_ms: workflow
                    .children
                    .iter()
                    .filter_map(|child| child.duration_ms)
                    .sum(),
            });
        task.error = workflow.failure.clone().filter(|_| status != "completed");
        if was_running && !running {
            applied.ended = Some(ended(&workflow.name, status));
        }
        self.refresh();
        applied.changed = true;
        applied
    }

    /// A subagent is a task under its `subagentId` -- the name
    /// `subagent/stop` takes -- while it works. Its result ready, it is done,
    /// though Muse keeps its item open for a follow-up or a close.
    fn apply_subagent(&mut self, item: &Value) -> Applied {
        let mut applied = Applied::default();
        let Some(id) = item
            .get("subagentId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty() && id.len() <= 512)
        else {
            return applied;
        };
        let Some((index, was_running)) = self.agent_task(id, "subagent", item) else {
            return applied;
        };
        let word = match crate::muse_msp_tools::tool_status(item) {
            ToolCallStatus::InProgress | ToolCallStatus::Pending => "running",
            ToolCallStatus::Completed => "completed",
            ToolCallStatus::Cancelled => "cancelled",
            ToolCallStatus::Failed => "failed",
        };
        let (title, _) = crate::muse_msp_workflows::subagent_view(item);
        let task = &mut self.view.items[index];
        task.description = title;
        task.status = Some(word.to_owned());
        // Measured on 1.4.4: a running child takes
        // `subagent/sendMessage`, a completed one `subagent/followupTask`,
        // and a stopped one takes neither (`subagent_state_ineligible`).
        task.accepts_messages = matches!(word, "running" | "completed");
        let result = item.get("result");
        let summary = result
            .and_then(|result| result.get("summary"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|summary| !summary.is_empty())
            .map(|summary| truncate_line(summary, 512));
        // A stopped or failed child's result is its reason, not its answer.
        let failed = result.and_then(|result| result.get("errorKind")).is_some();
        task.summary = summary.clone().filter(|_| !failed);
        // The person's own holds on a child (1.4.8): interrupt a running
        // one (`task.pause`), resume an interrupted one (`task.resume`),
        // reopen a stopped one (`task.retry`), close any whose result is
        // ready (`task.close`). Which ending a cancelled child had is
        // Muse's own summary of it.
        task.pausable = word == "running";
        let cancelled = word == "cancelled";
        let interrupted = cancelled
            && summary
                .as_deref()
                .is_some_and(|text| text.contains("attempt interrupted"));
        task.resumable = interrupted;
        task.retryable = cancelled && !interrupted;
        task.closable = matches!(word, "completed" | "cancelled" | "failed");
        let usage = item.get("usage");
        task.usage = usage
            .and_then(|usage| usage.get("inputTokens")?.as_u64())
            .map(|input| synchord_protocol::SessionTaskUsage {
                tokens: input
                    + usage
                        .and_then(|usage| usage.get("outputTokens")?.as_u64())
                        .unwrap_or(0),
                tool_calls: 0,
                duration_ms: item.get("durationMs").and_then(Value::as_u64).unwrap_or(0),
            });
        task.duration_ms = item.get("durationMs").and_then(Value::as_u64);
        task.error = item
            .get("failureReason")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|reason| !reason.is_empty() && word != "completed")
            .map(|reason| truncate_line(reason, 512))
            .or_else(|| summary.filter(|_| failed));
        if was_running && word != "running" {
            let description = task.description.clone();
            applied.ended = Some(ended(&description, word));
        }
        self.refresh();
        applied.changed = true;
        applied
    }

    /// The kind of task `id` names, which says how Muse stops it.
    pub(crate) fn kind<'a>(tasks: Option<&'a SessionTasks>, id: &str) -> Option<&'a str> {
        tasks?
            .items
            .iter()
            .find(|task| task.id == id)?
            .kind
            .as_deref()
    }

    /// The live set, and history bounded without cutting a running task.
    fn refresh(&mut self) {
        let finished = self
            .view
            .items
            .iter()
            .filter(|task| task.status.as_deref() != Some("running"))
            .count();
        let mut excess = finished.saturating_sub(HISTORY);
        let revisions = &mut self.revisions;
        self.view.items.retain(|task| {
            if excess > 0 && task.status.as_deref() != Some("running") {
                excess -= 1;
                revisions.remove(&task.id);
                return false;
            }
            true
        });
        let orphaned = &self.orphaned;
        self.view.live_background = self
            .view
            .items
            .iter()
            .filter(|task| {
                task.backgrounded == Some(true)
                    && task.status.as_deref() == Some("running")
                    && !orphaned.contains(&task.id)
            })
            .map(|task| BackgroundTaskReference {
                id: task.id.clone(),
                description: task.description.clone(),
                ambient: false,
            })
            .collect();
        self.view.observing = true;
    }

    /// Whether `id` is a command running in the foreground, which Muse can
    /// send to the background.
    pub(crate) fn backgroundable(tasks: Option<&SessionTasks>, id: &str) -> bool {
        tasks.is_some_and(|tasks| {
            tasks.items.iter().any(|task| {
                task.id == id
                    && task.backgrounded == Some(false)
                    && task.status.as_deref() == Some("running")
            })
        })
    }

    /// Whether `id` runs in the background, where Muse can stop it.
    pub(crate) fn stoppable(tasks: Option<&SessionTasks>, id: &str) -> bool {
        tasks.is_some_and(|tasks| tasks.live_background.iter().any(|task| task.id == id))
    }
}

/// A task's end, in words for the turn Muse begins about it.
fn ended(description: &str, status: &str) -> String {
    format!(
        "{description} {}",
        match status {
            "completed" => "finished in the background",
            "cancelled" => "was stopped in the background",
            _ => "failed in the background",
        }
    )
}

#[derive(Debug, Default)]
pub(crate) struct Applied {
    pub changed: bool,
    pub ended: Option<String>,
}

/// What the task is, as the model described its call: `bash` carries a
/// `description` beside its `command`.
fn describe(tool: &str, args: &Value) -> String {
    ["description", "command", "cmd"]
        .iter()
        .find_map(|key| {
            args.get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
        })
        .and_then(|text| text.lines().next())
        .map_or_else(|| tool.replace('_', " "), |text| truncate_line(text, 240))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn bash(revision: u64, status: &str, extra: Value) -> Value {
        let mut item = json!({"itemId": "01a0db46-51d8", "kind": "toolCall", "tool": "bash",
            "revision": revision, "status": status, "turnId": "01a0db46-4199",
            "args": "{\"command\":\"sleep 25; echo finished-one\",\"description\":\"Run requested sleep command\",\"yield_time_ms\":1000}"});
        for (key, value) in extra.as_object().unwrap() {
            item[key] = value.clone();
        }
        item
    }

    /// The frames Muse Code 1.3.0 sent on 2026-09-26 for a command sent to
    /// the background, which then finished.
    #[test]
    fn a_command_sent_to_the_background_is_a_task_until_it_ends() {
        let mut tasks = MspTasks::default();
        assert!(tasks.apply(&bash(1, "inProgress", json!({}))).changed);
        let view = tasks.view();
        assert_eq!(view.items.len(), 1);
        let task = &view.items[0];
        assert_eq!(task.description, "Run requested sleep command");
        assert_eq!(task.kind.as_deref(), Some("bash"));
        assert!(!task.accepts_messages, "a command takes no message");
        assert_eq!(task.status.as_deref(), Some("running"));
        assert_eq!(task.backgrounded, Some(false));
        assert_eq!(
            task.tool_call_id.as_ref().map(|id| id.as_str()),
            Some("muse-01a0db46-51d8")
        );
        assert_eq!(
            task.origin_turn_id.as_ref().map(TurnId::as_str),
            Some("01a0db46-4199")
        );
        assert!(view.live_background.is_empty());
        assert!(MspTasks::backgroundable(Some(&view), "01a0db46-51d8"));

        let flipped = tasks.apply(&bash(
            2,
            "inProgress",
            json!({"background": true, "backgroundInitiator": "user"}),
        ));
        assert!(flipped.changed && flipped.ended.is_none());
        let view = tasks.view();
        assert_eq!(view.items[0].backgrounded, Some(true));
        assert_eq!(view.live_background.len(), 1);
        assert!(!MspTasks::backgroundable(Some(&view), "01a0db46-51d8"));
        assert!(MspTasks::stoppable(Some(&view), "01a0db46-51d8"));

        // A stale revision is not folded over a newer one.
        assert!(!tasks.apply(&bash(1, "inProgress", json!({}))).changed);

        let ended = tasks.apply(&bash(
            3,
            "completed",
            json!({"background": true, "visibleOutput": "finished-one\n"}),
        ));
        assert_eq!(
            ended.ended.as_deref(),
            Some("Run requested sleep command finished in the background")
        );
        let view = tasks.view();
        assert_eq!(view.items[0].status.as_deref(), Some("completed"));
        assert_eq!(view.items[0].error, None);
        assert!(view.live_background.is_empty());
        assert!(!MspTasks::stoppable(Some(&view), "01a0db46-51d8"));
    }

    #[test]
    fn a_stopped_task_keeps_muses_word_and_reason() {
        let mut tasks = MspTasks::default();
        tasks.apply(&bash(2, "inProgress", json!({"background": true})));
        let ended = tasks.apply(&bash(
            3,
            "cancelled",
            json!({"background": true, "failureReason": "cancelled by runtime client"}),
        ));
        assert_eq!(
            ended.ended.as_deref(),
            Some("Run requested sleep command was stopped in the background")
        );
        let task = &tasks.view().items[0];
        assert_eq!(task.status.as_deref(), Some("cancelled"));
        assert_eq!(task.error.as_deref(), Some("cancelled by runtime client"));
    }

    #[test]
    fn a_command_that_ends_where_it_ran_leaves_and_other_tools_never_come() {
        let mut tasks = MspTasks::default();
        tasks.apply(&bash(1, "inProgress", json!({})));
        let ended = tasks.apply(&bash(2, "completed", json!({})));
        assert!(ended.changed && ended.ended.is_none());
        assert!(tasks.view().items.is_empty());
        let read = json!({"itemId": "r1", "kind": "toolCall", "tool": "read_file",
            "revision": 1, "status": "inProgress", "turnId": "t", "args": "{\"path\":\"a\"}"});
        assert!(!tasks.apply(&read).changed);
        let message = json!({"itemId": "m1", "kind": "agentMessage", "revision": 1,
            "status": "inProgress", "turnId": "t"});
        assert!(!tasks.apply(&message).changed);
        // Any tool Muse moved to the background is one, whatever it is.
        let mut background = read.clone();
        background["background"] = json!(true);
        background["revision"] = json!(2);
        assert!(tasks.apply(&background).changed);
        assert_eq!(tasks.view().items[0].description, "read file");
    }

    /// The `subagent` item Muse Code 1.3.0 sent on 2026-09-26: running, then
    /// its result ready while the item stays `inProgress`.
    fn subagent(revision: u64, control: &str, extra: Value) -> Value {
        let mut item = json!({"agentPath": "main/responder/1", "controlStatus": control,
            "depth": 1, "itemId": "01a0db70-176b", "kind": "subagent",
            "objective": "Reply with the single word PONG and nothing else.",
            "revision": revision, "role": "responder", "status": "inProgress",
            "subagentId": "subagent-1", "turnId": "01a0db70-0d2e"});
        for (key, value) in extra.as_object().unwrap() {
            item[key] = value.clone();
        }
        item
    }

    #[test]
    fn a_subagent_is_a_task_until_its_result_is_ready() {
        let mut tasks = MspTasks::default();
        assert!(tasks.apply(&subagent(2, "running", json!({}))).changed);
        let view = tasks.view();
        let task = &view.items[0];
        assert_eq!(task.id, "subagent-1");
        assert_eq!(task.kind.as_deref(), Some("subagent"));
        assert_eq!(
            task.description,
            "responder: Reply with the single word PONG and nothing else."
        );
        assert_eq!(task.status.as_deref(), Some("running"));
        assert_eq!(
            task.tool_call_id.as_ref().map(|id| id.as_str()),
            Some("muse-01a0db70-176b")
        );
        assert!(MspTasks::stoppable(Some(&view), "subagent-1"));
        assert_eq!(MspTasks::kind(Some(&view), "subagent-1"), Some("subagent"));
        assert!(task.accepts_messages, "a running child takes a note");

        let ready = tasks.apply(&subagent(
            5,
            "resultReady",
            json!({"durationMs": 2397, "usage": {"inputTokens": 14251, "outputTokens": 19},
                "result": {"artifactRefs": [], "evidenceRefs": [], "summary": "PONG", "text": "PONG"}}),
        ));
        assert_eq!(
            ready.ended.as_deref(),
            Some(
                "responder: Reply with the single word PONG and nothing else. finished in the background"
            )
        );
        let view = tasks.view();
        let task = &view.items[0];
        assert_eq!(task.status.as_deref(), Some("completed"));
        assert_eq!(task.summary.as_deref(), Some("PONG"));
        assert!(task.accepts_messages, "a finished child takes a follow-up");
        assert_eq!(task.usage.as_ref().map(|usage| usage.tokens), Some(14270));
        assert_eq!(task.duration_ms, Some(2397));
        assert!(view.live_background.is_empty());
        // Stopped: Muse readies a result that says so.
        let mut stopped = MspTasks::default();
        stopped.apply(&subagent(3, "running", json!({})));
        let ended = stopped.apply(&subagent(
            4,
            "resultReady",
            json!({"result": {"artifactRefs": [], "evidenceRefs": [], "errorKind": "cancelled",
                "summary": "Child task cancelled: subagent attempt stopped: Stopped from Synchord"}}),
        ));
        assert!(
            ended
                .ended
                .unwrap()
                .ends_with("was stopped in the background")
        );
        let task = &stopped.view().items[0];
        assert_eq!(task.status.as_deref(), Some("cancelled"));
        assert!(!task.accepts_messages, "a stopped child takes neither");
        assert_eq!(task.summary, None);
        assert_eq!(
            task.error.as_deref(),
            Some("Child task cancelled: subagent attempt stopped: Stopped from Synchord")
        );
        // No id to stop it by: no task.
        let mut anonymous = subagent(1, "running", json!({}));
        anonymous["subagentId"] = Value::Null;
        assert!(!MspTasks::default().apply(&anonymous).changed);
    }

    /// The fold Muse Code 1.4.4 sends for `workflow/pause`:
    /// the item stays `inProgress` with `paused`, its child cancelled.
    #[test]
    fn a_paused_workflow_is_held_not_live_and_ends_no_notice() {
        let mut tasks = MspTasks::default();
        let running = json!({"itemId": "w1", "kind": "workflow", "revision": 2,
            "status": "inProgress", "turnId": "t", "workflowRunId": "run-1",
            "fallbackText": "Workflow: sleep-pear",
            "children": [{"attempt": 1, "childId": "c1", "status": "started"}]});
        assert!(tasks.apply(&running).changed);
        assert_eq!(tasks.view().items[0].status.as_deref(), Some("running"));
        assert!(MspTasks::stoppable(Some(&tasks.view()), "run-1"));
        let mut held = running.clone();
        held["revision"] = json!(3);
        held["paused"] = json!(true);
        held["children"] = json!([{"attempt": 1, "childId": "c1", "status": "terminal",
            "terminal": "cancelled"}]);
        let folded = tasks.apply(&held);
        assert!(folded.changed);
        assert_eq!(folded.ended, None, "no turn follows a pause");
        let view = tasks.view();
        assert_eq!(view.items[0].status.as_deref(), Some("paused"));
        assert!(view.live_background.is_empty());
        assert!(!MspTasks::stoppable(Some(&view), "run-1"));
    }

    /// A running, unheld workflow offers pause; a held one offers
    /// resume instead. The host version gates the offer at emit.
    #[test]
    fn a_running_workflow_is_pausable_until_it_holds() {
        let mut tasks = MspTasks::default();
        let running = json!({"itemId": "w1", "kind": "workflow", "revision": 2,
            "status": "inProgress", "turnId": "t", "workflowRunId": "run-1",
            "fallbackText": "Workflow: sleep-pear",
            "children": [{"attempt": 1, "childId": "c1", "status": "started"}]});
        tasks.apply(&running);
        assert!(tasks.view().items[0].pausable, "a live run offers pause");
        let mut held = running.clone();
        held["revision"] = json!(3);
        held["paused"] = json!(true);
        tasks.apply(&held);
        let task = &tasks.view().items[0];
        assert!(!task.pausable, "a held run offers no pause");
        assert!(task.resumable, "a held run offers resume instead");
    }

    /// The fold Muse Code 1.4.6 sends for `workflow/resume`: the held item unpauses without settling, a
    /// reconciler completes at once under the same run, and a
    /// continuation relaunches the child as attempt 2. The reconciler
    /// ends nothing; the task hands off to the continuation.
    #[test]
    fn a_resumed_workflow_skips_its_reconciler_and_hands_off() {
        let mut tasks = MspTasks::default();
        let running = json!({"itemId": "w1", "kind": "workflow", "revision": 2,
            "status": "inProgress", "turnId": "t", "workflowRunId": "run-1",
            "fallbackText": "Workflow: sleep-pear",
            "children": [{"attempt": 1, "childId": "c1", "status": "started"}]});
        tasks.apply(&running);
        let mut held = running.clone();
        held["revision"] = json!(3);
        held["paused"] = json!(true);
        held["children"] = json!([{"attempt": 1, "childId": "c1", "status": "terminal",
            "terminal": "cancelled"}]);
        tasks.apply(&held);
        assert!(tasks.view().items[0].resumable, "a held run offers resume");
        // The held item unpauses without settling: running again, with
        // its cancelled child, until the continuation arrives.
        let mut stub = held.clone();
        stub["revision"] = json!(4);
        stub.as_object_mut().unwrap().remove("paused");
        tasks.apply(&stub);
        assert_eq!(tasks.view().items[0].status.as_deref(), Some("running"));
        assert!(!tasks.view().items[0].resumable);
        // The reconciler: same run, completed, no children. Skipped:
        // no status flip, no end, no error from its routing record.
        let reconciler = json!({"itemId": "w2", "kind": "workflow", "revision": 2,
            "status": "completed", "turnId": "t", "workflowRunId": "run-1",
            "resumeFromRunId": "run-1", "fallbackText": "Workflow: sleep-pear",
            "children": [], "message": "<workflow-launch-reconciled>{\"final_summary\": null,
                \"latest_failure\": {\"error\": \"workflow_child_recovered_route_already_settled\"}}</workflow-launch-reconciled>"});
        assert!(crate::muse_msp_workflows::Workflow::read(&reconciler).is_some());
        let folded = tasks.apply(&reconciler);
        assert!(!folded.changed, "routing folds nothing");
        assert_eq!(folded.ended, None);
        let task = &tasks.view().items[0];
        assert_eq!(task.status.as_deref(), Some("running"));
        assert_eq!(task.error, None);
        // The continuation: attempt 2 runs, then completes the run.
        let mut continued = reconciler.clone();
        continued["itemId"] = json!("w3");
        continued["revision"] = json!(1);
        continued["status"] = json!("inProgress");
        continued.as_object_mut().unwrap().remove("message");
        tasks.apply(&continued);
        continued["revision"] = json!(2);
        continued["children"] = json!([{"attempt": 2, "childId": "c2", "status": "started"}]);
        tasks.apply(&continued);
        assert!(tasks.view().items[0].retryable, "attempt 2 retries");
        continued["revision"] = json!(3);
        continued["status"] = json!("completed");
        continued["children"] = json!([{"attempt": 2, "childId": "c2",
            "status": "terminal", "terminal": "completed"}]);
        let ended = tasks.apply(&continued);
        assert!(ended.ended.is_some());
        assert_eq!(tasks.view().items[0].status.as_deref(), Some("completed"));
    }

    #[test]
    fn history_is_bounded_without_cutting_a_running_task_and_a_reopen_claims_none() {
        let mut tasks = MspTasks::default();
        let mut running = bash(1, "inProgress", json!({"background": true}));
        running["itemId"] = json!("still-running");
        tasks.apply(&running);
        for n in 0..(HISTORY + 5) {
            let mut item = bash(1, "inProgress", json!({"background": true}));
            item["itemId"] = json!(format!("task-{n}"));
            tasks.apply(&item);
            item["revision"] = json!(2);
            item["status"] = json!("completed");
            tasks.apply(&item);
        }
        let view = tasks.view();
        assert_eq!(view.items.len(), HISTORY + 1);
        assert!(view.items.iter().any(|task| task.id == "still-running"));
        assert!(!view.items.iter().any(|task| task.id == "task-0"));

        let mut recorded = view.clone();
        let mut foreground = recorded.items[0].clone();
        foreground.id = "foreground".to_owned();
        foreground.backgrounded = Some(false);
        recorded.items.push(foreground);
        let mut reopened = MspTasks::resume(Some(recorded));
        let view = reopened.view();
        assert!(view.live_background.is_empty());
        assert!(view.items.iter().all(|task| task.id != "foreground"));
        assert!(view.observing);
        // A task the old host ran keeps its last report, and is not live.
        let mut next = bash(1, "inProgress", json!({"background": true}));
        next["itemId"] = json!("new-host");
        reopened.apply(&next);
        let view = reopened.view();
        let live: Vec<&str> = view
            .live_background
            .iter()
            .map(|task| task.id.as_str())
            .collect();
        assert_eq!(live, ["new-host"]);
        assert_eq!(
            view.items
                .iter()
                .find(|task| task.id == "still-running")
                .and_then(|task| task.status.as_deref()),
            Some("running")
        );
    }
}
