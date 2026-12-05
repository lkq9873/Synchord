//! Claude Code's task list as the turn's plan.
//!
//! Claude Code 2.1.283's model keeps a to-do list with its `TaskCreate`,
//! `TaskUpdate` and `TaskList` tools (measured through a loopback Messages
//! endpoint, a local measurement).
//! `TaskCreate {subject, description, activeForm?}` answers
//! `tool_use_result: {task: {id, subject}}`; `TaskUpdate {taskId, status?,
//! subject?, ...}` answers `{success, taskId, updatedFields, statusChange:
//! {from, to}}`, a `deleted` status removing the task; `TaskList` answers the
//! whole list, `{tasks: [{id, subject, status, blockedBy}]}`. Synchord keeps
//! the list from those answers and shows it, whole, as the plan of each turn
//! that changes it.

use serde_json::Value;
use synchord_protocol::{PlanEntry, PlanEntryStatus};

use crate::tool_text::truncate_line;

/// Tasks kept at most; a model rarely keeps more than a handful.
const TASKS_KEPT: usize = 200;

struct Task {
    id: String,
    subject: String,
    status: PlanEntryStatus,
}

#[derive(Default)]
pub(super) struct Tasks(Vec<Task>);

fn status(value: Option<&Value>) -> Option<PlanEntryStatus> {
    match value.and_then(Value::as_str)? {
        "pending" => Some(PlanEntryStatus::Pending),
        "in_progress" => Some(PlanEntryStatus::InProgress),
        "completed" => Some(PlanEntryStatus::Completed),
        _ => None,
    }
}

fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(|text| truncate_line(text, 1024))
}

/// A task id as Claude Code gives it: a string, or a number.
fn id(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(id) if !id.is_empty() && id.len() <= 64 => Some(id.clone()),
        Value::Number(id) => Some(id.to_string()),
        _ => None,
    }
}

impl Tasks {
    /// Takes in a task tool's answer. `true` when the list changed.
    pub(super) fn apply(&mut self, name: &str, input: &Value, result: Option<&Value>) -> bool {
        let Some(result) = result else {
            return false;
        };
        match name {
            "TaskCreate" => {
                let Some(id) = id(result.pointer("/task/id")) else {
                    return false;
                };
                if self.0.iter().any(|task| task.id == id) || self.0.len() >= TASKS_KEPT {
                    return false;
                }
                let Some(subject) =
                    text(result.pointer("/task/subject")).or_else(|| text(input.get("subject")))
                else {
                    return false;
                };
                self.0.push(Task {
                    id,
                    subject,
                    status: PlanEntryStatus::Pending,
                });
                true
            }
            "TaskUpdate" => {
                if result.get("success").and_then(Value::as_bool) != Some(true) {
                    return false;
                }
                let Some(id) = id(result.get("taskId")).or_else(|| id(input.get("taskId"))) else {
                    return false;
                };
                let to = result
                    .pointer("/statusChange/to")
                    .or_else(|| input.get("status"));
                if to.and_then(Value::as_str) == Some("deleted") {
                    let before = self.0.len();
                    self.0.retain(|task| task.id != id);
                    return self.0.len() != before;
                }
                let subject = text(input.get("subject"));
                let status = status(to);
                if let Some(task) = self.0.iter_mut().find(|task| task.id == id) {
                    let before = (task.subject.clone(), task.status);
                    if let Some(subject) = subject {
                        task.subject = subject;
                    }
                    if let Some(status) = status {
                        task.status = status;
                    }
                    return before != (task.subject.clone(), task.status);
                }
                // One from before this process: known by its id alone.
                if self.0.len() >= TASKS_KEPT {
                    return false;
                }
                self.0.push(Task {
                    subject: subject.unwrap_or_else(|| format!("Task #{id}")),
                    id,
                    status: status.unwrap_or(PlanEntryStatus::Pending),
                });
                true
            }
            "TaskList" => {
                let Some(listed) = result.get("tasks").and_then(Value::as_array) else {
                    return false;
                };
                let tasks: Vec<Task> = listed
                    .iter()
                    .filter_map(|task| {
                        Some(Task {
                            id: id(task.get("id"))?,
                            subject: text(task.get("subject"))?,
                            status: status(task.get("status"))?,
                        })
                    })
                    .take(TASKS_KEPT)
                    .collect();
                let changed = tasks.len() != self.0.len()
                    || tasks.iter().zip(&self.0).any(|(new, old)| {
                        new.id != old.id || new.subject != old.subject || new.status != old.status
                    });
                self.0 = tasks;
                changed
            }
            _ => false,
        }
    }

    pub(super) fn plan(&self) -> Vec<PlanEntry> {
        self.0
            .iter()
            .map(|task| PlanEntry {
                content: task.subject.clone(),
                status: task.status,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn shown(tasks: &Tasks) -> Vec<(String, PlanEntryStatus)> {
        tasks
            .plan()
            .into_iter()
            .map(|entry| (entry.content, entry.status))
            .collect()
    }

    /// The answers Claude Code 2.1.283 gave, in order.
    #[test]
    fn claude_codes_task_answers_keep_the_list() {
        let mut tasks = Tasks::default();
        assert!(tasks.apply(
            "TaskCreate",
            &json!({"subject": "Read the parser", "description": "x"}),
            Some(&json!({"task": {"id": "1", "subject": "Read the parser"}}))
        ));
        assert!(tasks.apply(
            "TaskCreate",
            &json!({"subject": "Fix the bug", "description": "y"}),
            Some(&json!({"task": {"id": "2", "subject": "Fix the bug"}}))
        ));
        assert!(tasks.apply(
            "TaskUpdate",
            &json!({"taskId": "1", "status": "in_progress"}),
            Some(
                &json!({"success": true, "taskId": "1", "updatedFields": ["status"],
                "statusChange": {"from": "pending", "to": "in_progress"}})
            )
        ));
        assert_eq!(
            shown(&tasks),
            [
                ("Read the parser".to_owned(), PlanEntryStatus::InProgress),
                ("Fix the bug".to_owned(), PlanEntryStatus::Pending),
            ]
        );
        // Deleted, it is gone; the same update again changes nothing.
        let deleted = json!({"success": true, "taskId": "2", "updatedFields": ["deleted"],
            "statusChange": {"from": "pending", "to": "deleted"}});
        assert!(tasks.apply(
            "TaskUpdate",
            &json!({"taskId": "2", "status": "deleted"}),
            Some(&deleted)
        ));
        assert!(!tasks.apply(
            "TaskUpdate",
            &json!({"taskId": "2", "status": "deleted"}),
            Some(&deleted)
        ));
        // A failed update, or no answer, is no change.
        assert!(!tasks.apply(
            "TaskUpdate",
            &json!({"taskId": "1", "status": "completed"}),
            Some(&json!({"success": false}))
        ));
        assert!(!tasks.apply("TaskCreate", &json!({"subject": "z"}), None));
        // The list itself is authoritative.
        assert!(tasks.apply(
            "TaskList",
            &json!({}),
            Some(&json!({"tasks": [{"id": "1", "subject": "Read the parser", "status": "completed", "blockedBy": []}]}))
        ));
        assert_eq!(
            shown(&tasks),
            [("Read the parser".to_owned(), PlanEntryStatus::Completed)]
        );
        assert!(!tasks.apply(
            "TaskList",
            &json!({}),
            Some(&json!({"tasks": [{"id": "1", "subject": "Read the parser", "status": "completed"}]}))
        ));
        // A task from before this process shows by its id.
        assert!(tasks.apply(
            "TaskUpdate",
            &json!({"taskId": "7", "status": "in_progress"}),
            Some(&json!({"success": true, "taskId": "7", "statusChange": {"from": "pending", "to": "in_progress"}}))
        ));
        assert_eq!(
            shown(&tasks)[1],
            ("Task #7".to_owned(), PlanEntryStatus::InProgress)
        );
        // Not a task tool.
        assert!(!tasks.apply("Task", &json!({}), Some(&json!({}))));
    }
}
