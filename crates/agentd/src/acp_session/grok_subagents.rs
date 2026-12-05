//! Read-only projections of Grok Build child sessions.
//!
//! Measured 2026-10-05, grok 1.0.46, loopback deep-research
//! (a local measurement): the
//! parent session emits `_x.ai/session_notification` `subagent_spawned` /
//! `subagent_finished`, and the child then speaks with `session/update` under
//! `child_session_id`. Those updates are not the parent's transcript.
//! `session.subagents.list` / `read` serve the retained tail. They do not
//! call the model, load the child, or write the parent journal.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use synchord_protocol::{
    ListSubagentsResponse, SessionId, SessionTask, SubagentItem, SubagentItemKind, SubagentStatus,
    TurnId,
};

use crate::subagent_views::{Views, clip};

/// Session ids this child has spoken under, including a later resume.
#[derive(Debug, Default, Deserialize, Serialize)]
pub(super) struct Source {
    #[serde(default)]
    session_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workflow_run_id: Option<String>,
    /// `_x.ai/subagent/cancel` `subagentId` for the attempt that is running.
    /// Measured 2026-10-10, grok 1.0.46 and 1.0.50: this stops that agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stop_id: Option<String>,
    /// Synchord turn that spawned or last resumed this child, when one was open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin_turn: Option<String>,
}

pub(super) type Children = Result<Views<Source>, String>;

pub(super) struct Retention {
    pub(super) changed: bool,
    pub(super) adopt: Vec<String>,
    /// The running-subagent task strip may have changed.
    pub(super) tasks: bool,
}

impl Retention {
    fn unchanged() -> Self {
        Self {
            changed: false,
            adopt: Vec::new(),
            tasks: false,
        }
    }

    fn kept(adopt: Vec<String>) -> Self {
        Self {
            changed: true,
            adopt,
            tasks: true,
        }
    }
}

pub(super) fn load(root: &Path, session: &SessionId, parent: &str) -> Children {
    let mut views = Views::load(root, session, parent)?;
    views.not_loaded();
    Ok(views)
}

/// A closed Grok conversation. Running children become `not_loaded`; nothing
/// is launched and the record is not rewritten.
pub(crate) fn recorded(
    root: &Path,
    session: &SessionId,
    native: &str,
    id: Option<&str>,
) -> Result<Value, String> {
    if native.is_empty() {
        return if id.is_some() {
            Err("That subagent does not belong to this conversation".into())
        } else {
            serde_json::to_value(ListSubagentsResponse {
                subagents: Vec::new(),
                subagents_omitted: false,
            })
            .map_err(|error| error.to_string())
        };
    }
    let mut views = Views::<Source>::load(root, session, native)?;
    views.not_loaded();
    if let Some(id) = id {
        serde_json::to_value(views.read(id)?).map_err(|error| error.to_string())
    } else {
        serde_json::to_value(views.list()).map_err(|error| error.to_string())
    }
}

/// Parent `_x.ai/session_notification` `subagent_spawned`. Returns the child
/// session ids to route at this conversation. A spawn whose parent is not
/// this session, or a child already known here, is not a new row.
pub(super) fn note_spawn(views: &mut Views<Source>, params: &Value) -> Retention {
    let Some(update) = params.get("update") else {
        return Retention::unchanged();
    };
    if update.get("sessionUpdate").and_then(Value::as_str) != Some("subagent_spawned") {
        return Retention::unchanged();
    }
    let Some(child_session) = field(update, "child_session_id") else {
        return Retention::unchanged();
    };
    if opaque(child_session, "subagent id").is_err() || child_session == views.parent {
        return Retention::unchanged();
    }
    let Some(parent) = parent_of(views, field(update, "parent_session_id")) else {
        return Retention::unchanged();
    };
    let stamp = timestamp(params);
    let run = workflow_id(update);
    let subagent = field(update, "subagent_id").filter(|id| opaque(id, "subagent id").is_ok());
    let resumed = field(update, "resumed_from").filter(|id| opaque(id, "subagent id").is_ok());
    let mut adopt = vec![child_session.to_owned()];
    if let Some(subagent) = subagent.filter(|id| *id != child_session) {
        adopt.push((*subagent).to_owned());
    }

    if let Some(resumed) = resumed
        && let Some(id) = child_id_for_session(views, resumed)
    {
        remember(views, &id, child_session);
        if let Some(subagent) = subagent {
            remember(views, &id, subagent);
        }
        mark_running(views, &id, stamp, run);
        assign_stop(views, &id, subagent.unwrap_or(child_session));
        remember_model(views, &id, update);
        return Retention::kept(adopt);
    }
    if let Some(id) = child_id_for_session(views, child_session) {
        if let Some(subagent) = subagent {
            remember(views, &id, subagent);
        }
        mark_running(views, &id, stamp, run);
        assign_stop(views, &id, subagent.unwrap_or(child_session));
        remember_model(views, &id, update);
        return Retention::kept(adopt);
    }

    let mut session_ids = vec![child_session.to_owned()];
    if let Some(subagent) = subagent.filter(|id| *id != child_session) {
        session_ids.push((*subagent).to_owned());
    }
    let inserted = views.insert(
        child_session,
        &parent,
        spawn_name(update),
        Source {
            session_ids,
            workflow_run_id: run.map(str::to_owned),
            stop_id: None,
            origin_turn: None,
        },
    );
    if !inserted {
        // The cap flipped `subagents_omitted`. Do not route a child that was
        // not kept.
        return Retention {
            changed: true,
            adopt: Vec::new(),
            tasks: false,
        };
    }
    if let Some(child) = views.child_mut(child_session) {
        child.summary.created_at_unix_ms = stamp;
        child.summary.updated_at_unix_ms = stamp;
        child.summary.model = observed_model(update);
    }
    assign_stop(views, child_session, subagent.unwrap_or(child_session));
    Retention::kept(adopt)
}

/// Parent `subagent_finished`. Unknown children are ignored.
pub(super) fn note_finish(views: &mut Views<Source>, params: &Value) -> bool {
    let Some(update) = params.get("update") else {
        return false;
    };
    if update.get("sessionUpdate").and_then(Value::as_str) != Some("subagent_finished") {
        return false;
    }
    let child_session = field(update, "child_session_id");
    let subagent = field(update, "subagent_id");
    let Some(id) = child_session
        .and_then(|session| child_id_for_session(views, session))
        .or_else(|| subagent.and_then(|session| child_id_for_session(views, session)))
    else {
        return false;
    };
    let stamp = timestamp(params);
    if let Some(child) = views.child_mut(&id) {
        child.summary.status = finish_status(update);
        if let Some(stamp) = stamp {
            child.summary.updated_at_unix_ms = Some(stamp);
        }
    }
    let output = update
        .get("output")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty());
    // A cancel carries the reason on `error` and no `output` (1.0.50 and
    // 1.0.52). Keep that sentence; do not drop it for a repeat
    // of the child's last message, which `output` already skips.
    let error = update
        .get("error")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty());
    if let Some(text) = output.or(error) {
        let label = child_session.unwrap_or(id.as_str());
        remember_output(views, &id, label, text, stamp);
    }
    true
}

/// A `session/update` whose `sessionId` is a child this conversation spawned.
/// Anything else, including a session nobody spawned, is left untouched.
pub(super) fn note_update(views: &mut Views<Source>, params: &Value) -> bool {
    let Some(session_id) = params.get("sessionId").and_then(Value::as_str) else {
        return false;
    };
    let Some(child_id) = child_id_for_session(views, session_id) else {
        return false;
    };
    let stamp = timestamp(params);
    touch(views, &child_id, stamp);
    let Some(update) = params.get("update") else {
        views.omitted(&child_id);
        return true;
    };
    match update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("")
    {
        "user_message_chunk" => {
            if let Some(text) = chunk_text(update) {
                let (item_id, turn_id) = user_ids(params, update, session_id);
                append_chunk(
                    views,
                    &child_id,
                    &item_id,
                    &turn_id,
                    SubagentItemKind::UserMessage,
                    text,
                    stamp,
                );
            }
        }
        "agent_message_chunk" => {
            if let Some(text) = chunk_text(update) {
                let (item_id, turn_id) = message_ids("assistant", params, session_id);
                append_chunk(
                    views,
                    &child_id,
                    &item_id,
                    &turn_id,
                    SubagentItemKind::AssistantMessage,
                    text,
                    stamp,
                );
            }
        }
        // Not in the 2026-10-05 capture. Same ACP chunk shape as the parent.
        "agent_thought_chunk" => {
            if let Some(text) = chunk_text(update) {
                let (item_id, turn_id) = message_ids("thought", params, session_id);
                append_chunk(
                    views,
                    &child_id,
                    &item_id,
                    &turn_id,
                    SubagentItemKind::ReasoningSummary,
                    text,
                    stamp,
                );
            }
        }
        // Not in the 2026-10-05 capture. Title and status, plus content text.
        // `rawInput` stays out.
        "tool_call" | "tool_call_update" => project_tool(views, &child_id, update, stamp),
        // Not in the 2026-10-05 capture. Entry content only.
        "plan" => project_plan(views, &child_id, update, stamp),
        "available_commands_update"
        | "config_option_update"
        | "current_mode_update"
        | "session_info_update"
        | "usage_update" => {}
        _ => views.omitted(&child_id),
    }
    true
}

fn mark_running(views: &mut Views<Source>, id: &str, stamp: Option<u64>, run: Option<&str>) {
    let Some(child) = views.child_mut(id) else {
        return;
    };
    child.summary.status = SubagentStatus::Running;
    if let Some(stamp) = stamp {
        child.summary.updated_at_unix_ms = Some(stamp);
    }
    if let Some(run) = run {
        child.source.workflow_run_id = Some(run.to_owned());
    }
}

/// The id `_x.ai/subagent/cancel` takes for the attempt that is running.
/// A workflow run id stops the whole run, so it is not this id.
fn assign_stop(views: &mut Views<Source>, id: &str, stop: &str) {
    if opaque(stop, "subagent id").is_err() {
        return;
    }
    let Some(child) = views.child_mut(id) else {
        return;
    };
    child.source.stop_id = Some(stop.to_owned());
    child.summary.task_id = Some(stop.to_owned());
}

/// The Synchord turn that spawned or last resumed this child, when one was open.
pub(super) fn remember_turn(views: &mut Views<Source>, session_id: &str, turn: &str) {
    if turn.is_empty() {
        return;
    }
    let Some(id) = child_id_for_session(views, session_id) else {
        return;
    };
    if let Some(child) = views.child_mut(&id) {
        child.source.origin_turn = Some(turn.to_owned());
    }
}

pub(super) fn origin_turn(views: &Views<Source>, session_id: &str) -> Option<String> {
    let id = child_id_for_session(views, session_id)?;
    views
        .children
        .iter()
        .find(|child| child.summary.id == id)?
        .source
        .origin_turn
        .clone()
}

fn live(status: &SubagentStatus) -> bool {
    matches!(
        status,
        SubagentStatus::Running
            | SubagentStatus::WaitingForApproval
            | SubagentStatus::WaitingForInput
    )
}

pub(super) fn is_live(views: &Views<Source>, session_id: &str) -> bool {
    let Some(id) = child_id_for_session(views, session_id) else {
        return false;
    };
    views
        .children
        .iter()
        .find(|child| child.summary.id == id)
        .is_some_and(|child| live(&child.summary.status))
}

/// Running children as tasks the existing stop control can name.
/// Idle, failed, unknown and not-loaded children are omitted.
pub(super) fn running_tasks(views: &Views<Source>) -> Vec<SessionTask> {
    views
        .children
        .iter()
        .filter(|child| live(&child.summary.status))
        .map(|child| {
            let id = child
                .source
                .stop_id
                .clone()
                .unwrap_or_else(|| child.summary.id.clone());
            let description = child
                .summary
                .name
                .clone()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| id.clone());
            SessionTask {
                // The spawn names the child's model. It does not name an
                // effort; the parent's session effort is not copied in.
                model: child.summary.model.clone(),
                reasoning_effort: child.summary.reasoning_effort.clone(),
                id,
                description: clip(&description, 512).0,
                kind: Some("subagent".to_owned()),
                workflow_name: None,
                tool_call_id: None,
                origin_turn_id: child
                    .source
                    .origin_turn
                    .as_deref()
                    .and_then(|turn| TurnId::parse(turn).ok()),
                status: Some("running".to_owned()),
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
                // A running child takes one note (`_x.ai/subagent/message`).
                // The process is started with the variable that registers it.
                accepts_messages: true,
                retryable: false,
                resumable: false,
                pausable: false,
                closable: false,
            }
        })
        .collect()
}

pub(super) fn is_running_stop(views: &Views<Source>, id: &str) -> bool {
    running_tasks(views).iter().any(|task| task.id == id)
}

const MESSAGE_LIMIT: usize = 4000;

pub(super) fn checked_message(prompt: &str) -> Result<&str, String> {
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return Err("A message to a subagent needs words".into());
    }
    if prompt.chars().count() > MESSAGE_LIMIT {
        return Err("That is too much to send a subagent at once".into());
    }
    Ok(prompt)
}

pub(super) fn message_params(session_id: &str, agent: &str, text: &str) -> Value {
    serde_json::json!({
        "sessionId": session_id,
        "agentAddress": agent,
        "content": [{"type": "text", "text": text}],
    })
}

/// `accepted` is taken, including the nested `result.kind` 1.0.89 returns.
/// Any other kind, including `rejected`, is the reason the note was not taken.
pub(super) fn message_outcome(value: &Value) -> Result<(), String> {
    let kind = value
        .get("kind")
        .and_then(Value::as_str)
        .or_else(|| value.pointer("/result/kind").and_then(Value::as_str));
    match kind.map(|kind| kind.to_ascii_lowercase()).as_deref() {
        Some("accepted") => Ok(()),
        Some(kind) => Err(format!("Grok did not take the message ({kind}).")),
        None => Err("Grok did not take the message.".into()),
    }
}

fn touch(views: &mut Views<Source>, id: &str, stamp: Option<u64>) {
    let Some(child) = views.child_mut(id) else {
        return;
    };
    if child.summary.status == SubagentStatus::NotLoaded {
        child.summary.status = SubagentStatus::Running;
    }
    if let Some(stamp) = stamp {
        child.summary.updated_at_unix_ms = Some(stamp);
    }
}

fn remember(views: &mut Views<Source>, id: &str, session_id: &str) {
    if child_id_for_session(views, session_id).is_some_and(|owner| owner != id) {
        return;
    }
    let Some(child) = views.child_mut(id) else {
        return;
    };
    if child
        .source
        .session_ids
        .iter()
        .any(|known| known == session_id)
    {
        return;
    }
    if child.source.session_ids.len() >= 32 && child.source.session_ids.len() > 1 {
        child.source.session_ids.remove(1);
    }
    if child.source.session_ids.len() >= 32 {
        return;
    }
    child.source.session_ids.push(session_id.to_owned());
}

fn remember_output(
    views: &mut Views<Source>,
    child_id: &str,
    session_id: &str,
    output: &str,
    stamp: Option<u64>,
) {
    let repeated = views
        .items(child_id)
        .iter()
        .rev()
        .find(|item| item.kind == SubagentItemKind::AssistantMessage)
        .is_some_and(|last| {
            last.text == output
                || (last.content_omitted && !last.text.is_empty() && output.starts_with(&last.text))
        });
    if repeated {
        return;
    }
    views.push(
        child_id,
        SubagentItem {
            id: format!("result:{session_id}"),
            turn_id: "result".into(),
            kind: SubagentItemKind::AssistantMessage,
            text: output.to_owned(),
            content_omitted: false,
            started_at_unix_ms: stamp,
            completed_at_unix_ms: stamp,
        },
    );
}

fn append_chunk(
    views: &mut Views<Source>,
    child_id: &str,
    item_id: &str,
    turn_id: &str,
    kind: SubagentItemKind,
    delta: &str,
    stamp: Option<u64>,
) {
    if delta.is_empty() {
        return;
    }
    if let Some(previous) = views.item(child_id, item_id, turn_id).cloned() {
        if previous.content_omitted || previous.text.len() >= 4096 {
            if !previous.content_omitted {
                let mut marked = previous;
                marked.content_omitted = true;
                views.push(child_id, marked);
            }
            return;
        }
        let room = 4096usize
            .saturating_sub(previous.text.len())
            .saturating_add(4);
        let extra = if delta.len() > room {
            clip(delta, room).0
        } else {
            delta.to_owned()
        };
        let mut text = previous.text;
        text.push_str(&extra);
        views.push(
            child_id,
            SubagentItem {
                id: item_id.to_owned(),
                turn_id: turn_id.to_owned(),
                kind,
                text,
                content_omitted: false,
                started_at_unix_ms: previous.started_at_unix_ms.or(stamp),
                completed_at_unix_ms: stamp.or(previous.completed_at_unix_ms),
            },
        );
        return;
    }
    views.push(
        child_id,
        SubagentItem {
            id: item_id.to_owned(),
            turn_id: turn_id.to_owned(),
            kind,
            text: delta.to_owned(),
            content_omitted: false,
            started_at_unix_ms: stamp,
            completed_at_unix_ms: stamp,
        },
    );
}

fn project_tool(views: &mut Views<Source>, child_id: &str, update: &Value, stamp: Option<u64>) {
    let Some(tool_id) = update.get("toolCallId").and_then(Value::as_str) else {
        views.omitted(child_id);
        return;
    };
    if opaque(tool_id, "tool call id").is_err() {
        views.omitted(child_id);
        return;
    }
    let title = update
        .get("title")
        .and_then(Value::as_str)
        .filter(|title| !title.is_empty())
        .unwrap_or("tool");
    let status = update.get("status").and_then(Value::as_str).unwrap_or("");
    let mut text = if status.is_empty() {
        title.to_owned()
    } else {
        format!("{title} ({status})")
    };
    let output = content_lines(update);
    if !output.is_empty() {
        text.push('\n');
        text.push_str(&output);
    }
    let turn_id = views
        .items(child_id)
        .iter()
        .find(|item| item.id == tool_id)
        .map(|item| item.turn_id.clone())
        .unwrap_or_else(|| tool_id.to_owned());
    let started = views
        .item(child_id, tool_id, &turn_id)
        .and_then(|item| item.started_at_unix_ms)
        .or(stamp);
    views.push(
        child_id,
        SubagentItem {
            id: tool_id.to_owned(),
            turn_id,
            kind: SubagentItemKind::Tool,
            text,
            content_omitted: false,
            started_at_unix_ms: started,
            completed_at_unix_ms: stamp,
        },
    );
}

fn project_plan(views: &mut Views<Source>, child_id: &str, update: &Value, stamp: Option<u64>) {
    let Some(entries) = update.get("entries").and_then(Value::as_array) else {
        return;
    };
    let lines: Vec<&str> = entries
        .iter()
        .filter_map(|entry| entry.get("content").and_then(Value::as_str))
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return;
    }
    views.push(
        child_id,
        SubagentItem {
            id: "plan".into(),
            turn_id: "plan".into(),
            kind: SubagentItemKind::Notice,
            text: lines.join("\n"),
            content_omitted: false,
            started_at_unix_ms: stamp,
            completed_at_unix_ms: stamp,
        },
    );
}

fn content_lines(update: &Value) -> String {
    update
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|entry| entry.get("type").and_then(Value::as_str) == Some("content"))
        .filter_map(|entry| entry.pointer("/content/text").and_then(Value::as_str))
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn finish_status(update: &Value) -> SubagentStatus {
    // `will_wake` says the finish wakes the parent (`subagent-completed-<id>`).
    // It does not keep the child at work. Measured 2026-10-11, 1.0.46 and a
    // scratch 1.0.50: `completed` with `will_wake: true` is already
    // `completed` on `_x.ai/subagent/get`, and no later finish arrived in 60s.
    match update.get("status").and_then(Value::as_str).unwrap_or("") {
        // The only finish status in the 2026-10-05 capture.
        "completed" => SubagentStatus::Idle,
        // Not in that capture. A failed workflow uses the same word.
        "failed" => SubagentStatus::Error,
        // A real `_x.ai/subagent/cancel` on 1.0.50 and 1.0.52 finishes
        // `cancelled` with `will_wake: false`. The child is not running and
        // did not fail. Claude's stop and Muse's cancel are idle the same way.
        "cancelled" => SubagentStatus::Idle,
        _ => SubagentStatus::Unknown,
    }
}

fn child_id_for_session(views: &Views<Source>, session_id: &str) -> Option<String> {
    views
        .children
        .iter()
        .find(|child| {
            child.summary.id == session_id
                || child
                    .source
                    .session_ids
                    .iter()
                    .any(|known| known == session_id)
        })
        .map(|child| child.summary.id.clone())
}

fn parent_of(views: &Views<Source>, parent_session: Option<&str>) -> Option<String> {
    let parent_session = parent_session?;
    if parent_session == views.parent {
        return Some(views.parent.clone());
    }
    child_id_for_session(views, parent_session)
}

fn spawn_name(update: &Value) -> Option<&str> {
    label(update, "description").or_else(|| label(update, "subagent_type"))
}

fn user_ids(params: &Value, update: &Value, session_id: &str) -> (String, String) {
    if let Some(prompt) = prompt_id(params) {
        return (format!("user:{prompt}"), prompt.to_owned());
    }
    if let Some(index) = update.pointer("/_meta/promptIndex").and_then(Value::as_u64) {
        let turn = format!("index:{index}");
        return (format!("user:{turn}"), turn);
    }
    (format!("user:{session_id}"), session_id.to_owned())
}

fn message_ids(prefix: &str, params: &Value, session_id: &str) -> (String, String) {
    if let Some(prompt) = prompt_id(params) {
        (format!("{prefix}:{prompt}"), prompt.to_owned())
    } else {
        (format!("{prefix}:{session_id}"), session_id.to_owned())
    }
}

fn prompt_id(params: &Value) -> Option<&str> {
    params
        .pointer("/_meta/promptId")
        .and_then(Value::as_str)
        .filter(|id| opaque(id, "prompt id").is_ok())
        .or_else(|| {
            params
                .pointer("/update/_meta/promptId")
                .and_then(Value::as_str)
                .filter(|id| opaque(id, "prompt id").is_ok())
        })
}

fn chunk_text(update: &Value) -> Option<&str> {
    update
        .pointer("/content/text")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

fn workflow_id(update: &Value) -> Option<&str> {
    field(update, "workflow_run_id").filter(|id| opaque(id, "workflow run").is_ok())
}

fn timestamp(params: &Value) -> Option<u64> {
    params
        .pointer("/_meta/agentTimestampMs")
        .and_then(Value::as_u64)
        .or_else(|| {
            params
                .pointer("/update/_meta/agentTimestampMs")
                .and_then(Value::as_u64)
        })
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

fn label<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn opaque(value: &str, name: &str) -> Result<(), String> {
    crate::native_history::validate_opaque(value, name, 256)
}

/// `subagent_spawned.model` on 1.0.52 is the child's resolved model.
/// The same notification has no effort field. A missing model stays
/// unreported; the parent's model is not a substitute.
fn observed_model(update: &Value) -> Option<String> {
    let model = label(update, "model")?;
    Some(clip(model, 512).0).filter(|text| !text.is_empty())
}

fn remember_model(views: &mut Views<Source>, id: &str, update: &Value) {
    let Some(model) = observed_model(update) else {
        return;
    };
    if let Some(child) = views.child_mut(id) {
        child.summary.model = Some(model);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use synchord_protocol::{ReadSubagentResponse, SubagentItemKind};

    use super::*;

    fn scratch(parent: &str) -> (tempfile::TempDir, SessionId, Views<Source>) {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new();
        let views = Views::load(root.path(), &session, parent).unwrap();
        (root, session, views)
    }

    fn spawn(child: &str, parent: &str, extra: Value) -> Value {
        let mut update = json!({
            "sessionUpdate": "subagent_spawned",
            "subagent_id": child,
            "attempt_id": format!("attempt-{child}"),
            "parent_session_id": parent,
            "child_session_id": child,
            "subagent_type": "general-purpose",
            "description": "research-planner",
            "effective_context_source": "new",
            "capability_mode": "read-only",
            "model": "grok-fixture",
            "workflow_run_id": "wf_01a10c5fe13079a0a2ba884522560941"
        });
        if let (Some(update), Some(extra)) = (update.as_object_mut(), extra.as_object()) {
            for (key, value) in extra {
                update.insert(key.clone(), value.clone());
            }
        }
        json!({
            "sessionId": parent,
            "update": update,
            "_meta": {"agentTimestampMs": 1791208972628_u64}
        })
    }

    fn chunk(
        session: &str,
        kind: &str,
        text: &str,
        prompt_id: Option<&str>,
        index: Option<u64>,
        stamp: u64,
    ) -> Value {
        let mut update = json!({
            "sessionUpdate": kind,
            "content": {"type": "text", "text": text}
        });
        if let Some(index) = index {
            update["_meta"] = json!({"modelId": "grok-fixture", "promptIndex": index});
        }
        let mut meta = json!({"agentTimestampMs": stamp, "eventId": format!("{session}-e")});
        if let Some(prompt_id) = prompt_id {
            meta["promptId"] = json!(prompt_id);
            meta["chunkId"] = json!(1);
        }
        json!({"sessionId": session, "update": update, "_meta": meta})
    }

    fn finish(child: &str, output: &str, status: &str, will_wake: bool) -> Value {
        json!({
            "sessionId": "parent",
            "update": {
                "sessionUpdate": "subagent_finished",
                "subagent_id": child,
                "attempt_id": format!("attempt-{child}"),
                "child_session_id": child,
                "status": status,
                "tool_calls": 0,
                "turns": 1,
                "duration_ms": 133,
                "tokens_used": 12,
                "output": output,
                "will_wake": will_wake
            },
            "_meta": {"agentTimestampMs": 1791208972781_u64}
        })
    }

    #[test]
    fn measured_spawn_appends_chunks_and_does_not_repeat_the_finish() {
        let (_root, _session, mut views) = scratch("parent");
        let spawned = note_spawn(&mut views, &spawn("child-1", "parent", json!({})));
        assert_eq!(spawned.adopt, ["child-1"]);
        assert!(note_update(
            &mut views,
            &chunk(
                "child-1",
                "user_message_chunk",
                "Count ",
                None,
                Some(0),
                1791208972669
            )
        ));
        assert!(note_update(
            &mut views,
            &chunk(
                "child-1",
                "user_message_chunk",
                "one",
                None,
                Some(0),
                1791208972670
            )
        ));
        assert!(note_update(
            &mut views,
            &chunk(
                "child-1",
                "agent_message_chunk",
                "Research note: ",
                Some("prompt-child"),
                None,
                1791208972739
            )
        ));
        assert!(note_update(
            &mut views,
            &chunk(
                "child-1",
                "agent_message_chunk",
                "the answer is 4.",
                Some("prompt-child"),
                None,
                1791208972740
            )
        ));
        assert!(note_update(
            &mut views,
            &json!({
                "sessionId": "child-1",
                "update": {"sessionUpdate": "available_commands_update", "availableCommands": []}
            })
        ));
        assert!(!note_update(
            &mut views,
            &chunk(
                "foreign-child",
                "agent_message_chunk",
                "FOREIGN_CHILD_MUST_NOT_SURFACE",
                Some("prompt-foreign"),
                None,
                1
            )
        ));
        assert!(note_finish(
            &mut views,
            &finish(
                "child-1",
                "Research note: the answer is 4.",
                "completed",
                false
            )
        ));

        let listed = views.list();
        assert_eq!(listed.subagents.len(), 1);
        assert!(!listed.subagents_omitted);
        let row = &listed.subagents[0];
        assert_eq!(row.id, "child-1");
        assert_eq!(row.parent_id, "parent");
        assert_eq!(row.name.as_deref(), Some("research-planner"));
        assert_eq!(row.model.as_deref(), Some("grok-fixture"));
        assert!(row.reasoning_effort.is_none());
        assert_eq!(row.task_id.as_deref(), Some("child-1"));
        assert_eq!(row.status, SubagentStatus::Idle);
        assert_eq!(row.created_at_unix_ms, Some(1791208972628));
        let view = views.read("child-1").unwrap();
        let texts: Vec<&str> = view.items.iter().map(|item| item.text.as_str()).collect();
        assert_eq!(texts, ["Count one", "Research note: the answer is 4."]);
        assert_eq!(view.items[0].kind, SubagentItemKind::UserMessage);
        assert_eq!(view.items[0].started_at_unix_ms, Some(1791208972669));
        assert_eq!(view.items[0].completed_at_unix_ms, Some(1791208972670));
        assert_eq!(view.items[1].kind, SubagentItemKind::AssistantMessage);
        assert!(!view.items_omitted);
        assert!(
            !serde_json::to_string(&view)
                .unwrap()
                .contains("FOREIGN_CHILD_MUST_NOT_SURFACE")
        );
    }

    #[test]
    fn a_resume_appends_to_the_child_it_names() {
        let (_root, _session, mut views) = scratch("parent");
        note_spawn(&mut views, &spawn("child-1", "parent", json!({})));
        note_update(
            &mut views,
            &chunk(
                "child-1",
                "agent_message_chunk",
                "Research note: the answer is 4.",
                Some("prompt-child"),
                None,
                10,
            ),
        );
        let resumed = note_spawn(
            &mut views,
            &spawn(
                "child-1b",
                "parent",
                json!({
                    "effective_context_source": "resumed",
                    "resumed_from": "child-1"
                }),
            ),
        );
        assert_eq!(resumed.adopt, ["child-1b"]);
        note_update(
            &mut views,
            &chunk(
                "child-1b",
                "user_message_chunk",
                "Next question",
                None,
                Some(1),
                20,
            ),
        );
        note_update(
            &mut views,
            &chunk(
                "child-1b",
                "agent_message_chunk",
                "Resumed note.",
                Some("prompt-resumed"),
                None,
                21,
            ),
        );
        note_finish(
            &mut views,
            &finish("child-1b", "Resumed note.", "completed", false),
        );
        assert_eq!(views.list().subagents.len(), 1);
        assert_eq!(views.list().subagents[0].id, "child-1");
        assert_eq!(views.list().subagents[0].status, SubagentStatus::Idle);
        assert_eq!(
            views.list().subagents[0].task_id.as_deref(),
            Some("child-1b")
        );
        let view = views.read("child-1").unwrap();
        let texts: Vec<&str> = view.items.iter().map(|item| item.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Research note: the answer is 4.",
                "Next question",
                "Resumed note."
            ]
        );
    }

    #[test]
    fn a_running_child_names_its_own_stop_and_the_turn_that_spawned_it() {
        let (_root, _session, mut views) = scratch("parent");
        note_spawn(&mut views, &spawn("child-1", "parent", json!({})));
        remember_turn(&mut views, "child-1", "turn-1");
        let tasks = running_tasks(&views);
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].id, "child-1");
        assert_ne!(tasks[0].id, "wf_01a10c5fe13079a0a2ba884522560941");
        assert_eq!(tasks[0].kind.as_deref(), Some("subagent"));
        assert_eq!(tasks[0].status.as_deref(), Some("running"));
        assert_eq!(tasks[0].description, "research-planner");
        assert_eq!(tasks[0].model.as_deref(), Some("grok-fixture"));
        assert!(tasks[0].reasoning_effort.is_none());
        assert!(tasks[0].accepts_messages);
        assert!(message_outcome(&json!({"kind": "Accepted"})).is_ok());
        assert!(message_outcome(&json!({"result": {"kind": "accepted"}})).is_ok());
        let rejected = message_outcome(&json!({"result": {"kind": "rejected"}})).unwrap_err();
        assert!(rejected.contains("(rejected)"), "{rejected}");
        assert!(message_outcome(&json!({})).is_err());
        assert!(checked_message("  ").is_err());
        assert_eq!(
            checked_message("  one more sentence ").unwrap(),
            "one more sentence"
        );
        assert!(checked_message(&"n".repeat(4001)).is_err());
        assert_eq!(
            tasks[0].origin_turn_id.as_ref().map(|id| id.as_str()),
            Some("turn-1")
        );
        assert!(is_running_stop(&views, "child-1"));
        assert!(is_live(&views, "child-1"));
        note_finish(&mut views, &finish("child-1", "done", "completed", true));
        assert!(
            !is_live(&views, "child-1"),
            "will_wake wakes the parent; the finished child leaves the strip"
        );
        assert!(running_tasks(&views).is_empty());
        note_finish(&mut views, &finish("child-1", "done", "completed", false));
        assert!(running_tasks(&views).is_empty());
        assert!(!is_running_stop(&views, "child-1"));
        assert_eq!(
            views.list().subagents[0].task_id.as_deref(),
            Some("child-1"),
            "the id stays on the row after it leaves the strip"
        );
    }

    #[test]
    fn a_spawn_without_a_model_leaves_the_child_model_unreported() {
        let (_root, _session, mut views) = scratch("parent");
        note_spawn(
            &mut views,
            &spawn("child-1", "parent", json!({"model": null})),
        );
        let listed = views.list();
        assert!(listed.subagents[0].model.is_none());
        assert!(listed.subagents[0].reasoning_effort.is_none());
        assert!(running_tasks(&views)[0].model.is_none());
    }

    #[test]
    fn a_nested_child_keeps_its_direct_parent_and_a_foreign_spawn_is_dropped() {
        let (_root, _session, mut views) = scratch("parent");
        note_spawn(&mut views, &spawn("child-1", "parent", json!({})));
        let nested = note_spawn(
            &mut views,
            &spawn(
                "child-nested",
                "child-1",
                json!({"description": "nested-reader"}),
            ),
        );
        assert_eq!(nested.adopt, ["child-nested"]);
        note_update(
            &mut views,
            &chunk(
                "child-nested",
                "agent_message_chunk",
                "Nested note.",
                Some("prompt-nested"),
                None,
                30,
            ),
        );
        let foreign = note_spawn(
            &mut views,
            &spawn(
                "child-foreign",
                "someone-else",
                json!({"description": "nope"}),
            ),
        );
        assert!(!foreign.changed);
        assert!(foreign.adopt.is_empty());
        assert_eq!(views.list().subagents.len(), 2);
        let nested = views.read("child-nested").unwrap();
        assert_eq!(nested.subagent.parent_id, "child-1");
        assert_eq!(nested.items[0].text, "Nested note.");
        assert!(views.read("child-foreign").is_err());
        let unnamed = note_spawn(
            &mut views,
            &spawn(
                "child-typed",
                "parent",
                json!({"description": "  ", "subagent_type": "explorer"}),
            ),
        );
        assert!(unnamed.changed);
        assert_eq!(
            views.read("child-typed").unwrap().subagent.name.as_deref(),
            Some("explorer")
        );
    }

    #[test]
    fn finish_status_follows_only_the_measured_completed_word() {
        let (_root, _session, mut views) = scratch("parent");
        for (child, status, wake, expect) in [
            ("child-done", "completed", false, SubagentStatus::Idle),
            ("child-wake", "completed", true, SubagentStatus::Idle),
            ("child-fail", "failed", false, SubagentStatus::Error),
            ("child-fail-wake", "failed", true, SubagentStatus::Error),
            ("child-odd", "cancelled", false, SubagentStatus::Idle),
            ("child-blank", "", false, SubagentStatus::Unknown),
        ] {
            note_spawn(&mut views, &spawn(child, "parent", json!({})));
            note_finish(&mut views, &finish(child, "Odd output.", status, wake));
            assert_eq!(
                views.read(child).unwrap().subagent.status,
                expect,
                "{child}"
            );
        }
        let odd = views.read("child-odd").unwrap();
        assert_eq!(odd.items.len(), 1);
        assert_eq!(odd.items[0].text, "Odd output.");
        assert_eq!(odd.items[0].id, "result:child-odd");
    }

    #[test]
    fn a_cancel_with_only_an_error_keeps_that_sentence() {
        let (_root, _session, mut views) = scratch("parent");
        note_spawn(&mut views, &spawn("child-stop", "parent", json!({})));
        note_finish(
            &mut views,
            &json!({
                "sessionId": "parent",
                "update": {
                    "sessionUpdate": "subagent_finished",
                    "subagent_id": "child-stop",
                    "child_session_id": "child-stop",
                    "status": "cancelled",
                    "will_wake": false,
                    "error": "Subagent was cancelled"
                },
                "_meta": {"agentTimestampMs": 1791208972781_u64}
            }),
        );
        let stopped = views.read("child-stop").unwrap();
        assert_eq!(stopped.subagent.status, SubagentStatus::Idle);
        assert_eq!(stopped.items.len(), 1);
        assert_eq!(stopped.items[0].text, "Subagent was cancelled");
        assert_eq!(stopped.items[0].id, "result:child-stop");
    }

    #[test]
    fn later_deltas_keep_the_start_of_a_capped_item() {
        let (_root, _session, mut views) = scratch("parent");
        note_spawn(&mut views, &spawn("child-1", "parent", json!({})));
        note_update(
            &mut views,
            &chunk(
                "child-1",
                "user_message_chunk",
                &"a".repeat(4000),
                None,
                Some(0),
                1,
            ),
        );
        note_update(
            &mut views,
            &chunk(
                "child-1",
                "user_message_chunk",
                &"b".repeat(200),
                None,
                Some(0),
                2,
            ),
        );
        let capped = views.read("child-1").unwrap().items[0].clone();
        assert!(capped.content_omitted);
        assert!(capped.text.starts_with(&"a".repeat(4000)));
        assert_eq!(capped.text.len(), 4096);
        note_update(
            &mut views,
            &chunk(
                "child-1",
                "user_message_chunk",
                &"c".repeat(50),
                None,
                Some(0),
                3,
            ),
        );
        assert_eq!(views.read("child-1").unwrap().items[0].text, capped.text);
    }

    #[test]
    fn unmeasured_tool_thought_and_plan_shapes_stay_out_of_raw_arguments() {
        let (_root, _session, mut views) = scratch("parent");
        note_spawn(&mut views, &spawn("child-1", "parent", json!({})));
        note_update(
            &mut views,
            &json!({
                "sessionId": "child-1",
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "call-1",
                    "title": "read_file",
                    "status": "in_progress",
                    "rawInput": {"path": "SECRET_PATH"}
                }
            }),
        );
        note_update(
            &mut views,
            &json!({
                "sessionId": "child-1",
                "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "call-1",
                    "title": "read_file",
                    "status": "completed",
                    "rawInput": {"path": "SECRET_PATH"},
                    "content": [{"type": "content", "content": {"type": "text", "text": "file body"}}]
                }
            }),
        );
        note_update(
            &mut views,
            &chunk(
                "child-1",
                "agent_thought_chunk",
                "thinking",
                Some("prompt-thought"),
                None,
                4,
            ),
        );
        note_update(
            &mut views,
            &json!({
                "sessionId": "child-1",
                "update": {
                    "sessionUpdate": "plan",
                    "entries": [{"content": "Read the parser", "status": "pending"}]
                }
            }),
        );
        note_update(
            &mut views,
            &json!({
                "sessionId": "child-1",
                "update": {"sessionUpdate": "usage_update"}
            }),
        );
        note_update(
            &mut views,
            &json!({
                "sessionId": "child-1",
                "update": {"sessionUpdate": "something_new"}
            }),
        );
        let view = views.read("child-1").unwrap();
        assert!(view.items_omitted);
        let rendered = serde_json::to_string(&view).unwrap();
        assert!(!rendered.contains("SECRET_PATH"));
        assert!(rendered.contains("read_file (completed)"));
        assert!(rendered.contains("file body"));
        assert_eq!(
            view.items.iter().filter(|item| item.id == "call-1").count(),
            1
        );
        assert!(view.items.iter().any(|item| {
            item.kind == SubagentItemKind::ReasoningSummary && item.text == "thinking"
        }));
        assert!(view.items.iter().any(|item| {
            item.kind == SubagentItemKind::Notice && item.text == "Read the parser"
        }));
        assert!(
            view.items
                .iter()
                .all(|item| item.kind != SubagentItemKind::Notice || item.text == "Read the parser")
        );
    }

    #[test]
    fn a_closed_read_marks_a_running_child_not_loaded_and_leaves_idle() {
        let (root, session, mut views) = scratch("parent");
        note_spawn(&mut views, &spawn("child-run", "parent", json!({})));
        note_update(
            &mut views,
            &chunk(
                "child-run",
                "agent_message_chunk",
                "Still working.",
                Some("prompt-run"),
                None,
                5,
            ),
        );
        note_spawn(&mut views, &spawn("child-idle", "parent", json!({})));
        note_finish(
            &mut views,
            &finish("child-idle", "Done.", "completed", false),
        );
        views.save(root.path(), &session).unwrap();
        let listed: ListSubagentsResponse =
            serde_json::from_value(recorded(root.path(), &session, "parent", None).unwrap())
                .unwrap();
        let run = listed
            .subagents
            .iter()
            .find(|row| row.id == "child-run")
            .unwrap();
        let idle = listed
            .subagents
            .iter()
            .find(|row| row.id == "child-idle")
            .unwrap();
        assert_eq!(run.status, SubagentStatus::NotLoaded);
        assert_eq!(idle.status, SubagentStatus::Idle);
        let again: ReadSubagentResponse = serde_json::from_value(
            recorded(root.path(), &session, "parent", Some("child-run")).unwrap(),
        )
        .unwrap();
        assert_eq!(again.items[0].text, "Still working.");
        assert_eq!(again.subagent.status, SubagentStatus::NotLoaded);
        assert!(recorded(root.path(), &session, "parent", Some("missing")).is_err());
    }
}
