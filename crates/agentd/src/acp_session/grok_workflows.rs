//! Grok Build's workflows -- `/deep-research <query>` and `/workflow <name>`
//! -- over ACP (1.0.46, measured 2026-10-05 with a loopback model,
//! a local measurement).
//!
//! The prompt that launches one ends at once ("Deep research 'deep-research'
//! started in the background..."), and the run reports itself in
//! `_x.ai/session_notification` `workflow_updated {run_id, revision, name,
//! objective, status, phases [{title, state}], current_phase, agents_used,
//! agents [{label, phase, state, tokens_used, duration_ms}], elapsed_ms,
//! last_event, last_event_detail}`, whole each time. Its agents are subagents
//! with sessions of their own on the same process; what they say is theirs,
//! not the conversation's (`handle_inbound`). When the run stops, Grok begins
//! a prompt of its own, `workflow-completed-<run>-<revision>`, to report the
//! result: a turn Grok began, after the run. Grok has no method to stop a
//! run; its terminal sends `/workflow stop <run>` as a prompt, and so does the
//! task's Stop.
//!
//! Grok offers both commands only where its workflow tool is on
//! (`BuiltinGate::WorkflowLaunches`), so they appear in a conversation's
//! commands as Grok lists them.

use std::collections::BTreeMap;

use serde_json::Value;
use synchord_protocol::{BackgroundTaskReference, SessionTask, TurnId, TurnOrigin};

use super::AcpSession;
use crate::tool_text::truncate_line;

/// The prompt Grok begins when a run stops.
pub(super) const COMPLETED_PREFIX: &str = "workflow-completed-";
/// Runs kept in the task list, the latest.
const RUNS_KEPT: usize = 16;
const RUN_ID_LIMIT: usize = 256;

/// A run's status in the task list's words.
fn status(grok: &str) -> &'static str {
    match grok {
        "active" => "running",
        "complete" => "completed",
        "failed" => "failed",
        "cancelled" => "cancelled",
        "interrupted" => "stopped",
        // Paused by the person, by Grok, or at its agent budget: it can go on.
        _ => "paused",
    }
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

/// The task a `workflow_updated` describes; `origin` is the turn it was
/// launched in, when known.
pub(super) fn task(update: &Value, origin: Option<TurnId>) -> Option<SessionTask> {
    let id = text(update, "run_id").filter(|id| id.len() <= RUN_ID_LIMIT)?;
    let name = text(update, "name").unwrap_or("workflow");
    let grok_status = text(update, "status").unwrap_or("active");
    let phases = update
        .get("phases")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let done = phases
        .iter()
        .filter(|phase| text(phase, "state") == Some("done"))
        .count();
    let tokens: u64 = update
        .get("agents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|agent| agent.get("tokens_used").and_then(Value::as_u64))
        .sum();
    let mut summary = Vec::new();
    if let Some(phase) = text(update, "current_phase") {
        summary.push(truncate_line(phase, 120));
    }
    if !phases.is_empty() {
        summary.push(format!("{done} of {} phases done", phases.len()));
    }
    if let Some(agents) = update.get("agents_used").and_then(Value::as_u64) {
        summary.push(if agents == 1 {
            "1 agent".to_owned()
        } else {
            format!("{agents} agents")
        });
    }
    if tokens > 0 {
        summary.push(format!("{tokens} tokens"));
    }
    let status = status(grok_status);
    // Why it is not running or done, in Grok's words.
    let error = matches!(status, "failed" | "stopped" | "paused").then(|| {
        let why = grok_status.replace('_', " ");
        match text(update, "last_event_detail").or_else(|| text(update, "last_event")) {
            Some(said) => truncate_line(&format!("{why}: {said}"), 512),
            None => why,
        }
    });
    Some(SessionTask {
        model: None,
        reasoning_effort: None,
        id: id.to_owned(),
        description: truncate_line(text(update, "objective").unwrap_or(name), 512),
        kind: Some("workflow".to_owned()),
        workflow_name: Some(truncate_line(name, 120)),
        tool_call_id: None,
        origin_turn_id: origin,
        status: Some(status.to_owned()),
        backgrounded: Some(true),
        ambient: false,
        summary: (!summary.is_empty()).then(|| summary.join(" · ")),
        report: None,
        output_file: None,
        cwd: None,
        exit_code: None,
        duration_ms: update.get("elapsed_ms").and_then(Value::as_u64),
        usage: None,
        error,
        accepts_messages: false,
        retryable: false,
        resumable: false,
        pausable: false,
        closable: false,
    })
}

/// The runs of a conversation, by run id, the latest kept.
#[derive(Default)]
pub(super) struct Runs {
    runs: BTreeMap<String, (u64, SessionTask)>,
    order: Vec<String>,
}

impl Runs {
    /// Takes a report, unless an earlier one arrives late; `true` if the
    /// list changed.
    pub(super) fn report(&mut self, update: &Value, current: Option<TurnId>) -> bool {
        let revision = update.get("revision").and_then(Value::as_u64).unwrap_or(0);
        let Some(id) = text(update, "run_id") else {
            return false;
        };
        let known = self.runs.get(id);
        if known.is_some_and(|(seen, _)| *seen > revision) {
            return false;
        }
        let origin = match known {
            Some((_, task)) => task.origin_turn_id.clone(),
            None => current,
        };
        let Some(task) = task(update, origin) else {
            return false;
        };
        if known.is_some_and(|(_, before)| *before == task) {
            return false;
        }
        if known.is_none() {
            self.order.push(task.id.clone());
            if self.order.len() > RUNS_KEPT {
                let oldest = self.order.remove(0);
                self.runs.remove(&oldest);
            }
        }
        self.runs.insert(task.id.clone(), (revision, task));
        true
    }

    pub(super) fn get(&self, id: &str) -> Option<&SessionTask> {
        self.runs.get(id).map(|(_, task)| task)
    }

    /// The runs for the task list, oldest first, and the ones running.
    pub(super) fn view(&self) -> (Vec<SessionTask>, Vec<BackgroundTaskReference>) {
        let items: Vec<SessionTask> = self
            .order
            .iter()
            .filter_map(|id| self.get(id).cloned())
            .collect();
        let live = items
            .iter()
            .filter(|task| task.status.as_deref() == Some("running"))
            .map(|task| BackgroundTaskReference {
                id: task.id.clone(),
                description: task.description.clone(),
                ambient: false,
            })
            .collect();
        (items, live)
    }
}

impl AcpSession {
    pub(super) async fn grok_workflow_updated(&self, update: &Value) -> bool {
        let current = self.current_turn.lock().await.clone();
        let changed = self.grok_runs.lock().await.report(update, current);
        if changed {
            self.publish_grok_tasks().await;
        }
        true
    }

    /// The prompt that stops a running workflow of this conversation, as
    /// Grok's terminal sends it.
    pub async fn workflow_stop_prompt(&self, task_id: &str) -> Option<String> {
        self.grok_runs
            .lock()
            .await
            .get(task_id)
            .filter(|task| task.status.as_deref() == Some("running"))
            .map(|task| format!("/workflow stop {}", task.id))
    }

    /// The turn Grok begins when a run stops: what the run was.
    pub(super) async fn grok_workflow_origin(&self, prompt_id: &str) -> Option<TurnOrigin> {
        let run = prompt_id
            .strip_prefix(COMPLETED_PREFIX)?
            .rsplit_once('-')
            .map_or(prompt_id, |(run, _)| run);
        let runs = self.grok_runs.lock().await;
        let summary = runs.get(run).map(|task| {
            let name = task.workflow_name.as_deref().unwrap_or("workflow");
            truncate_line(&format!("{name}: {}", task.description), 240)
        });
        Some(TurnOrigin::BackgroundTask { summary })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Reports as Grok 1.0.46 sent them for `/deep-research`.
    fn report(revision: u64, status: &str, phase: &str, states: [&str; 4]) -> Value {
        json!({"sessionUpdate": "workflow_updated", "run_id": "wf_1", "revision": revision,
            "name": "deep-research", "objective": "what is two plus two", "status": status,
            "foreground": false,
            "phases": [{"title": "Plan", "state": states[0]}, {"title": "Research", "state": states[1]},
                       {"title": "Verify", "state": states[2]}, {"title": "Report", "state": states[3]}],
            "current_phase": phase, "agents_used": 2, "elapsed_ms": 635,
            "agents": [{"label": "research-planner", "phase": "Plan", "state": "failed", "tokens_used": 24},
                       {"label": "researcher-0", "phase": "Research", "state": "completed", "tokens_used": 24}],
            "last_event": "workflow_completed"})
    }

    #[test]
    fn a_run_is_a_workflow_task_kept_at_its_latest_report() {
        let mut runs = Runs::default();
        let turn = TurnId::new();
        let active = report(
            10,
            "active",
            "Research",
            ["done", "active", "pending", "pending"],
        );
        assert!(runs.report(&active, Some(turn.clone())));
        let (items, live) = runs.view();
        assert_eq!(items[0].kind.as_deref(), Some("workflow"));
        assert_eq!(items[0].workflow_name.as_deref(), Some("deep-research"));
        assert_eq!(items[0].description, "what is two plus two");
        assert_eq!(items[0].status.as_deref(), Some("running"));
        assert_eq!(
            items[0].summary.as_deref(),
            Some("Research · 1 of 4 phases done · 2 agents · 48 tokens")
        );
        assert_eq!(items[0].origin_turn_id.as_ref(), Some(&turn));
        assert_eq!(live.len(), 1);
        // The same report again changes nothing; an older one is passed over.
        assert!(!runs.report(&active, None));
        let older = report(
            9,
            "active",
            "Plan",
            ["active", "pending", "pending", "pending"],
        );
        assert!(!runs.report(&older, None));
        // Done: no longer running, and still the turn it was launched in.
        let done = report(
            13,
            "complete",
            "Research",
            ["done", "done", "pending", "pending"],
        );
        assert!(runs.report(&done, None));
        let (items, live) = runs.view();
        assert_eq!(items[0].status.as_deref(), Some("completed"));
        assert_eq!(items[0].origin_turn_id.as_ref(), Some(&turn));
        assert!(items[0].error.is_none());
        assert!(live.is_empty());
        // Paused at its budget: said why.
        let limited = report(
            14,
            "budget_limited",
            "Research",
            ["done", "active", "pending", "pending"],
        );
        assert!(runs.report(&limited, None));
        let (items, _) = runs.view();
        assert_eq!(items[0].status.as_deref(), Some("paused"));
        assert_eq!(
            items[0].error.as_deref(),
            Some("budget limited: workflow_completed")
        );
        assert!(task(&json!({"status": "active"}), None).is_none());
    }
}
