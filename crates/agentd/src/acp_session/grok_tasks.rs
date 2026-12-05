//! Grok Build's background commands for the task strip. 1.0.40 lists them in
//! `_x.ai/session_notification` `background_tasks` (the session's whole list
//! each time), ends each with `_x.ai/task_completed`, and stops one with
//! `_x.ai/task/kill` (measured through a loopback models endpoint).
//!
//! A later list is not the whole history. After a reopen, or once a command
//! has left Grok's list, the tasks it no longer names stay, ended, with the
//! exit and duration `task_completed` already gave. A task Grok does not list
//! is never shown as running.

use std::collections::HashSet;

use serde_json::Value;
use synchord_protocol::{
    AgentPath, BackgroundTaskReference, SessionTask, SessionTasks, ToolCallId, TurnId,
};

use crate::tool_text::truncate_line;

/// Tasks from one of Grok's lists, and tasks kept after Grok has dropped them.
/// Each bound is its own: a long live list does not erase the history, and
/// the history does not grow without a limit.
const TASKS_KEPT: usize = 64;
const HISTORY_KEPT: usize = 64;
const TASK_ID_LIMIT: usize = 256;
/// `grok_controls::SCHEDULE_PREFIX`. Named here so this module does not call
/// back into the controls that call it.
const SCHEDULE_PREFIX: &str = "loop:";

/// Grok's status in the strip's words: a command the user stopped is
/// `failed` with the `killed` signal in Grok's list.
fn status(task: &Value) -> Option<String> {
    let status = task.get("status").and_then(Value::as_str)?;
    let killed = task.get("signal").and_then(Value::as_str) == Some("killed");
    Some(
        if status == "failed" && killed {
            "killed"
        } else {
            status
        }
        .to_owned(),
    )
}

fn path(task: &Value, key: &str) -> Option<AgentPath> {
    task.get(key)
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .and_then(|path| AgentPath::new(path).ok())
}

/// The strip's items from Grok's list, plus commands that list no longer
/// names. What the list lacks on a command it still names -- a finished
/// command's exit code and duration, from `task_completed`, and the turn
/// that started it when this process has not seen that tool call -- is kept
/// from before. `owner` names the turn whose tool call started a task.
///
/// A command Grok no longer names stays as history. If it was still
/// `running`, it is ended: an exit code already known says completed or
/// failed, and none says stopped. It is not left running.
pub(super) fn listed(
    tasks: &[Value],
    before: &[SessionTask],
    owner: impl Fn(&str) -> Option<TurnId>,
) -> Vec<SessionTask> {
    let listed_ids: HashSet<&str> = tasks.iter().filter_map(task_id).collect();
    let mut items: Vec<SessionTask> = tasks
        .iter()
        .filter_map(|task| {
            let id = task_id(task)?;
            let command = task
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let known = before.iter().find(|item| item.id == id);
            let origin_turn_id =
                owner(id).or_else(|| known.and_then(|item| item.origin_turn_id.clone()));
            Some(SessionTask {
                model: None,
                reasoning_effort: None,
                id: id.to_owned(),
                description: truncate_line(
                    task.get("description")
                        .and_then(Value::as_str)
                        .filter(|description| !description.is_empty())
                        .unwrap_or(command),
                    512,
                ),
                kind: task
                    .get("kind")
                    .and_then(Value::as_str)
                    .map(|kind| truncate_line(kind, 64)),
                workflow_name: None,
                tool_call_id: origin_turn_id
                    .as_ref()
                    .and_then(|_| ToolCallId::parse(id.to_owned()).ok()),
                origin_turn_id,
                status: status(task),
                backgrounded: Some(true),
                ambient: false,
                summary: (!command.is_empty()).then(|| truncate_line(command, 512)),
                report: None,
                output_file: path(task, "output_file"),
                cwd: path(task, "cwd"),
                exit_code: known.and_then(|item| item.exit_code),
                duration_ms: known.and_then(|item| item.duration_ms),
                usage: None,
                error: None,
                accepts_messages: false,
                retryable: false,
                resumable: false,
                pausable: false,
                closable: false,
            })
        })
        .collect();
    let skip = items.len().saturating_sub(TASKS_KEPT);
    items.drain(..skip);
    let mut history: Vec<SessionTask> = before
        .iter()
        .filter(|item| is_background_command(item) && !listed_ids.contains(item.id.as_str()))
        .cloned()
        .collect();
    for item in &mut history {
        settle_dropped(item);
    }
    let drop = history.len().saturating_sub(HISTORY_KEPT);
    history.drain(..drop);
    history.append(&mut items);
    history
}

fn task_id(task: &Value) -> Option<&str> {
    task.get("task_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty() && id.len() <= TASK_ID_LIMIT)
}

/// A background command, rather than a schedule, a workflow or a subagent.
/// Those share the published task list and are rebuilt from their own stores.
pub(super) fn is_background_command(task: &SessionTask) -> bool {
    if task.id.starts_with(SCHEDULE_PREFIX) {
        return false;
    }
    match task.kind.as_deref() {
        Some("loop" | "workflow" | "subagent") => false,
        _ => task.workflow_name.is_none() && !task.accepts_messages && task.model.is_none(),
    }
}

/// A command Grok no longer lists has ended. An exit already recorded says
/// how; none does not become success. Disappearing is not a zero exit.
fn settle_dropped(task: &mut SessionTask) {
    if task.status.as_deref() != Some("running") {
        return;
    }
    task.status = Some(
        match task.exit_code {
            Some(0) => "completed",
            Some(_) => "failed",
            None => "stopped",
        }
        .to_owned(),
    );
}

/// Commands to show again when a conversation opens. Anything still marked
/// running belonged to the process that wrote the record; this process has
/// not seen Grok list it, so it is not running. Schedules, workflows and
/// subagents stay in the record for their own stores and are not copied here.
pub(super) fn remember(recorded: Option<&mut SessionTasks>) -> Vec<SessionTask> {
    let Some(recorded) = recorded else {
        return Vec::new();
    };
    for item in &mut recorded.items {
        if is_background_command(item) {
            settle_dropped(item);
        }
    }
    let mut commands: Vec<SessionTask> = recorded
        .items
        .iter()
        .filter(|item| is_background_command(item))
        .cloned()
        .collect();
    let drop = commands.len().saturating_sub(HISTORY_KEPT);
    if drop > 0 {
        let removed: HashSet<String> = commands.drain(..drop).map(|task| task.id).collect();
        recorded.items.retain(|item| !removed.contains(&item.id));
    }
    commands
}

/// A finished command's outcome from its `task_completed` snapshot.
pub(super) fn ended(
    item: &mut SessionTask,
    killed: bool,
    exit_code: Option<i32>,
    duration_ms: Option<u64>,
) {
    item.status = Some(
        if killed {
            "killed"
        } else if exit_code == Some(0) {
            "completed"
        } else {
            "failed"
        }
        .to_owned(),
    );
    item.exit_code = exit_code;
    item.duration_ms = duration_ms;
}

/// Move a foreground command to the background. The call's body is not
/// success: an unknown id answers at once and never appears in the list,
/// and a real id's answer can arrive after the list already names it.
/// The wait stops when the id is listed, when the call ends without it,
/// or at eight seconds, whichever comes first. It does not wait for the
/// command itself to exit.
pub(super) async fn background_terminal<F, Fut>(
    acp: &synchord_protocol::RpcClient,
    session_id: &str,
    terminal_id: &str,
    mut seen: F,
) -> Result<bool, String>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    use std::time::Duration;
    use tokio::time::{Instant, sleep};

    const TIMEOUT: Duration = Duration::from_secs(8);
    const POLL: Duration = Duration::from_millis(20);
    /// A reply and the list notice can be in the same burst. An id that
    /// never appears is still false after this settle.
    const SETTLE: Duration = Duration::from_millis(400);

    let call = acp.call(
        "_x.ai/terminal/background",
        serde_json::json!({
            "sessionId": session_id,
            "terminalId": terminal_id,
        }),
    );
    tokio::pin!(call);
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if seen().await {
            return Ok(true);
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(
                "Couldn't move the call to the background: the request timed out".to_owned(),
            );
        }
        let tick = sleep(POLL.min(deadline - now));
        tokio::pin!(tick);
        tokio::select! {
            result = &mut call => {
                result.map_err(|error| {
                    format!("Grok Build could not move the call to the background: {error}")
                })?;
                let settle = Instant::now() + SETTLE;
                while Instant::now() < settle {
                    if seen().await {
                        return Ok(true);
                    }
                    sleep(POLL).await;
                }
                return Ok(false);
            }
            () = &mut tick => {}
        }
    }
}

pub(super) fn running(items: &[SessionTask], task_id: &str) -> bool {
    items
        .iter()
        .any(|item| item.id == task_id && item.status.as_deref() == Some("running"))
}

pub(super) fn view(items: &[SessionTask]) -> SessionTasks {
    SessionTasks {
        items: items.to_vec(),
        live_background: items
            .iter()
            .filter(|item| item.status.as_deref() == Some("running"))
            .map(|item| BackgroundTaskReference {
                id: item.id.clone(),
                description: item.description.clone(),
                ambient: false,
            })
            .collect(),
        observing: true,
        last_message: None,
        observation_error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The list Grok 1.0.40 sent for a command it moved to the background,
    /// then after the user stopped it (a local measurement).
    #[test]
    fn grok_lists_become_the_strip_with_a_stopped_command_as_stopped() {
        let turn = TurnId::new();
        let owner = |id: &str| (id == "call_bg").then(|| turn.clone());
        let started = json!({"task_id": "call_bg", "command": "sleep 60 && echo BG-DONE",
            "description": "Slow background job", "cwd": "/work", "kind": "bash", "status": "running",
            "started_at": "2026-09-24T11:17:08.025137523+00:00", "output_file": "/home/u/.grok/sessions/s/terminal/call_bg.log"});
        let items = listed(std::slice::from_ref(&started), &[], owner);
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.description, "Slow background job");
        assert_eq!(item.summary.as_deref(), Some("sleep 60 && echo BG-DONE"));
        assert_eq!(item.kind.as_deref(), Some("bash"));
        assert_eq!(item.origin_turn_id.as_ref(), Some(&turn));
        assert_eq!(
            item.tool_call_id.as_ref().map(|id| id.as_str()),
            Some("call_bg")
        );
        assert!(running(&items, "call_bg"));
        assert_eq!(view(&items).live_background.len(), 1);

        let mut items = items;
        ended(&mut items[0], true, None, Some(15_100));
        let mut stopped = started.clone();
        stopped["status"] = json!("failed");
        stopped["signal"] = json!("killed");
        let items = listed(&[stopped], &items, owner);
        assert_eq!(items[0].status.as_deref(), Some("killed"));
        assert_eq!(
            items[0].duration_ms,
            Some(15_100),
            "kept from task_completed"
        );
        assert!(view(&items).live_background.is_empty());
        assert!(!running(&items, "call_bg"));

        // A task no tool call of this conversation started has no owner.
        let other = listed(
            &[json!({"task_id": "x", "command": "true", "status": "completed"})],
            &[],
            owner,
        );
        assert_eq!(other[0].origin_turn_id, None);
        assert_eq!(other[0].tool_call_id, None);
        assert_eq!(other[0].description, "true");
        // An empty or oversized id is not a task.
        assert!(
            listed(
                &[json!({"task_id": ""}), json!({"task_id": "x".repeat(300)})],
                &[],
                owner
            )
            .is_empty()
        );
    }

    #[test]
    fn a_task_grok_no_longer_lists_stays_ended_with_what_it_finished_as() {
        let turn = TurnId::new();
        let owner = |id: &str| (id == "call_bg").then(|| turn.clone());
        let started = json!({"task_id": "call_bg", "command": "sleep 60",
            "description": "Slow background job", "kind": "bash", "status": "running"});
        let mut items = listed(std::slice::from_ref(&started), &[], owner);
        ended(&mut items[0], false, Some(0), Some(4_200));
        // Grok's next list names a new command and drops the finished one.
        let items = listed(
            &[json!({"task_id": "call_next", "command": "echo next", "status": "running"})],
            &items,
            owner,
        );
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "call_bg");
        assert_eq!(items[0].status.as_deref(), Some("completed"));
        assert_eq!(items[0].exit_code, Some(0));
        assert_eq!(items[0].duration_ms, Some(4_200));
        assert_eq!(items[0].origin_turn_id.as_ref(), Some(&turn));
        assert!(running(&items, "call_next"));
        assert!(!running(&items, "call_bg"));
        assert_eq!(view(&items).live_background.len(), 1);
        assert_eq!(view(&items).live_background[0].id, "call_next");

        // Still running when Grok drops it: ended, and not as success.
        let running_only = listed(std::slice::from_ref(&started), &[], owner);
        let dropped = listed(&[], &running_only, owner);
        assert_eq!(dropped[0].status.as_deref(), Some("stopped"));
        assert_eq!(dropped[0].exit_code, None);
        assert!(view(&dropped).live_background.is_empty());

        // A known failing exit stays a failure, not a stop and not a success.
        let mut failed = running_only;
        failed[0].exit_code = Some(2);
        failed[0].duration_ms = Some(90);
        let dropped = listed(&[], &failed, owner);
        assert_eq!(dropped[0].status.as_deref(), Some("failed"));
        assert_eq!(dropped[0].exit_code, Some(2));
        assert_eq!(dropped[0].duration_ms, Some(90));
    }

    #[test]
    fn history_is_bounded_and_a_reopen_does_not_keep_a_command_running() {
        let owner = |_id: &str| None;
        let mut before = Vec::new();
        for n in 0..(HISTORY_KEPT + 5) {
            // Each new list names only the command that just started, the way
            // a reopened session's list omits what already finished.
            before = listed(
                &[json!({
                    "task_id": format!("old-{n}"),
                    "command": format!("echo {n}"),
                    "status": "completed"
                })],
                &before,
                owner,
            );
        }
        // The command Grok still names, plus the newest history that fits.
        assert_eq!(before.len(), HISTORY_KEPT + 1);
        let newest = HISTORY_KEPT + 4;
        assert_eq!(before[0].id, format!("old-{}", newest - HISTORY_KEPT));
        assert_eq!(before.last().unwrap().id, format!("old-{newest}"));

        let mut recorded = view(&before);
        let running_index = recorded.items.len() - 1;
        let running_id = recorded.items[running_index].id.clone();
        recorded.items[running_index].status = Some("running".to_owned());
        recorded.items[running_index].exit_code = Some(0);
        recorded.items[running_index].duration_ms = Some(15);
        recorded.live_background.push(BackgroundTaskReference {
            id: running_id.clone(),
            description: recorded.items[running_index].description.clone(),
            ambient: false,
        });
        recorded.items.push(
            serde_json::from_value(json!({
                "id": "loop:nightly",
                "description": "every minute",
                "kind": "loop",
                "ambient": false,
                "status": "scheduled"
            }))
            .unwrap(),
        );
        recorded.items.push(
            serde_json::from_value(json!({
                "id": "child",
                "description": "Reply with only hi.",
                "kind": "subagent",
                "ambient": false,
                "status": "running",
                "acceptsMessages": true,
                "model": "grok-4.5"
            }))
            .unwrap(),
        );
        // One past the history bound, so the oldest command leaves the record.
        recorded.items.insert(0, recorded.items[0].clone());
        recorded.items[0].id = "older-than-the-bound".to_owned();
        recorded.items[0].status = Some("completed".to_owned());
        let commands = remember(Some(&mut recorded));
        assert_eq!(commands.len(), HISTORY_KEPT);
        assert!(
            commands
                .iter()
                .all(|item| item.id != "older-than-the-bound")
        );
        assert!(commands.iter().all(is_background_command));
        let settled = commands.iter().find(|item| item.id == running_id).unwrap();
        assert_eq!(settled.status.as_deref(), Some("completed"));
        assert_eq!(settled.exit_code, Some(0));
        assert_eq!(settled.duration_ms, Some(15));
        assert!(view(&commands).live_background.is_empty());
        assert!(recorded.items.iter().any(|item| item.id == "loop:nightly"));
        assert!(recorded.items.iter().any(|item| item.id == "child"));
        assert!(
            recorded
                .items
                .iter()
                .find(|item| item.id == "child")
                .is_some_and(|item| item.status.as_deref() == Some("running"))
        );
        assert!(
            !recorded
                .items
                .iter()
                .any(|item| item.id == "older-than-the-bound")
        );

        // A command with no exit, still marked running, is stopped rather
        // than shown running on a process that has not seen it.
        let mut unknown = view(&listed(
            &[json!({"task_id": "call_bg", "command": "sleep 60", "status": "running"})],
            &[],
            owner,
        ));
        let commands = remember(Some(&mut unknown));
        assert_eq!(commands[0].status.as_deref(), Some("stopped"));
        assert_eq!(commands[0].exit_code, None);
        assert!(view(&commands).live_background.is_empty());

        // The turn that started a command Grok still lists is kept when this
        // process has not seen the tool call.
        let kept_turn = TurnId::new();
        let mut earlier = commands.clone();
        earlier[0].origin_turn_id = Some(kept_turn.clone());
        earlier[0].tool_call_id = ToolCallId::parse(earlier[0].id.clone()).ok();
        let id = earlier[0].id.clone();
        let again = listed(
            &[json!({"task_id": id, "command": "sleep 60", "status": "running"})],
            &earlier,
            owner,
        );
        let revived = again.iter().find(|item| item.id == id).unwrap();
        assert_eq!(revived.status.as_deref(), Some("running"));
        assert_eq!(revived.origin_turn_id.as_ref(), Some(&kept_turn));
        assert!(running(&again, &id));
    }
}
