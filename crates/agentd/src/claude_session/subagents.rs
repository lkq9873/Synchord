//! Read-only child conversations from Claude Code's forwarded messages and
//! the transcript explicitly named by its Agent result/task notification.
use std::{
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use synchord_protocol::{
    ListSubagentsResponse, ReadSubagentResponse, SessionId, SubagentItem, SubagentItemKind,
    SubagentStatus,
};

use super::*;
use crate::subagent_views::{Views, clip};

#[derive(Default, Deserialize, Serialize)]
pub(super) struct NativeChild {
    tool_use_ids: Vec<String>,
    agent_id: Option<String>,
    output_file: Option<PathBuf>,
}

pub(super) type Children = Result<Views<NativeChild>, String>;

pub(super) fn load(root: &Path, session: &SessionId, native: &str) -> Children {
    let mut views = Views::load(root, session, native)?;
    views.not_loaded();
    Ok(views)
}

fn child_for_tool(views: &Views<NativeChild>, tool: &str) -> Option<String> {
    views
        .children
        .iter()
        .find(|child| child.source.tool_use_ids.iter().any(|id| id == tool))
        .map(|child| child.summary.id.clone())
}

fn start_child(
    views: &mut Views<NativeChild>,
    native: &str,
    id: &str,
    parent: &str,
    input: &Value,
    live: bool,
) {
    let resume = input.get("resume").and_then(Value::as_str);
    if crate::native_history::validate_opaque(native, "Claude Code tool id", 256).is_err() {
        return;
    }
    let existing = child_for_tool(views, native).or_else(|| {
        resume
            .and_then(|resume| {
                views
                    .children
                    .iter()
                    .find(|child| child.source.agent_id.as_deref() == Some(resume))
            })
            .map(|child| child.summary.id.clone())
    });
    let id = if let Some(id) = existing {
        let child = views.child_mut(&id).expect("existing child");
        if !child.source.tool_use_ids.iter().any(|tool| tool == native) {
            if child.source.tool_use_ids.len() >= 32 {
                child.source.tool_use_ids.remove(1);
            }
            child.source.tool_use_ids.push(native.into());
        }
        if live {
            child.summary.status = SubagentStatus::Running;
        }
        id
    } else {
        let name = input
            .get("description")
            .or_else(|| input.get("subagent_type"))
            .and_then(Value::as_str);
        views.insert(
            id,
            parent,
            name,
            NativeChild {
                tool_use_ids: vec![native.into()],
                agent_id: resume.map(str::to_owned),
                output_file: None,
            },
        );
        if !live && let Some(child) = views.child_mut(id) {
            child.summary.status = SubagentStatus::NotLoaded;
        }
        id.to_owned()
    };
    if let Some(prompt) = input.get("prompt").and_then(Value::as_str) {
        views.push(
            &id,
            item(
                format!("prompt:{native}"),
                native,
                SubagentItemKind::UserMessage,
                prompt.into(),
                false,
            ),
        );
    }
}

impl ClaudeSession {
    fn persist_children(&self, views: &Views<NativeChild>) {
        let session = self.event_journal.session_id();
        if let Err(error) = views.save(self.event_journal.root(), session) {
            eprintln!("Cannot retain Claude Code child views: {error}");
        }
    }

    pub(super) async fn subagent_started(&self, native: &str, tool: &ToolCallId, input: &Value) {
        let mut state = self.subagents.lock().await;
        let Ok(views) = &mut *state else {
            return;
        };
        let parent = views.parent.clone();
        start_child(views, native, tool.as_str(), &parent, input, true);
        self.persist_children(views);
    }

    /// Every forwarded frame stays out of the parent's transcript, including
    /// frames for unknown tool ids and streamed copies of whole messages.
    pub(super) async fn forwarded_subagent(&self, value: &Value) -> bool {
        let Some(parent_tool) = value
            .get("parent_tool_use_id")
            .filter(|value| !value.is_null())
        else {
            return false;
        };
        let Some(parent_tool) = parent_tool.as_str() else {
            return true;
        };
        let mut state = self.subagents.lock().await;
        let Ok(views) = &mut *state else {
            return true;
        };
        let Some(id) = child_for_tool(views, parent_tool) else {
            return true;
        };
        if matches!(
            value.get("type").and_then(Value::as_str),
            Some("assistant" | "user")
        ) {
            project(views, &id, &id, value, true);
            self.persist_children(views);
        }
        true
    }

    pub(super) async fn subagent_result(
        &self,
        native: &str,
        reported: Option<&Value>,
        block: &Value,
    ) {
        let mut state = self.subagents.lock().await;
        let Ok(views) = &mut *state else {
            return;
        };
        finish_child(views, native, reported, block);
        self.persist_children(views);
    }

    pub(super) async fn subagent_task(&self, value: &Value) {
        let Some(task_id) = value
            .get("task_id")
            .and_then(Value::as_str)
            .filter(|id| id.len() <= 512)
        else {
            return;
        };
        let mut state = self.subagents.lock().await;
        let Ok(views) = &mut *state else {
            return;
        };
        let id = value
            .get("tool_use_id")
            .and_then(Value::as_str)
            .and_then(|tool| child_for_tool(views, tool))
            .or_else(|| {
                views
                    .children
                    .iter()
                    .find(|child| {
                        child.summary.task_id.as_deref() == Some(task_id)
                            || child.source.agent_id.as_deref() == Some(task_id)
                    })
                    .map(|child| child.summary.id.clone())
            });
        let Some(id) = id else {
            return;
        };
        let fields = value.get("patch").unwrap_or(value);
        let child = views.child_mut(&id).expect("known child");
        child.summary.task_id = Some(task_id.to_owned());
        if let Some(path) = fields
            .get("output_file")
            .and_then(Value::as_str)
            .filter(|path| path.len() <= 4096)
        {
            child.source.output_file = Some(path.into());
        }
        if let Some(status) = fields.get("status").and_then(Value::as_str) {
            child.summary.status = match status {
                "running" | "pending" => SubagentStatus::Running,
                "completed" | "stopped" | "killed" => SubagentStatus::Idle,
                "failed" => SubagentStatus::Error,
                _ => SubagentStatus::Unknown,
            };
        }
        self.persist_children(views);
    }

    pub(crate) async fn list_subagents(&self) -> Result<ListSubagentsResponse, String> {
        let mut state = self.subagents.lock().await;
        let views = state.as_mut().map_err(|error| error.clone())?;
        refresh(views, None);
        self.persist_children(views);
        Ok(views.list())
    }

    pub(crate) async fn read_subagent(&self, id: &str) -> Result<ReadSubagentResponse, String> {
        let mut state = self.subagents.lock().await;
        let views = state.as_mut().map_err(|error| error.clone())?;
        views.read(id)?;
        refresh(views, Some(id));
        self.persist_children(views);
        views.read(id)
    }
}

pub(crate) fn recorded(
    root: &Path,
    session: &SessionId,
    native: &str,
    id: Option<&str>,
) -> Result<Value, String> {
    let mut views = Views::<NativeChild>::load(root, session, native)?;
    if let Some(id) = id {
        views.read(id)?;
    }
    refresh(&mut views, id);
    views.not_loaded();
    if let Some(id) = id {
        serde_json::to_value(views.read(id)?).map_err(|e| e.to_string())
    } else {
        serde_json::to_value(views.list()).map_err(|e| e.to_string())
    }
}

fn finish_child(
    views: &mut Views<NativeChild>,
    native: &str,
    reported: Option<&Value>,
    block: &Value,
) {
    let Some(id) = child_for_tool(views, native) else {
        return;
    };
    let child = views.child_mut(&id).expect("known child");
    if let Some(agent) = reported
        .and_then(|value| value.get("agentId"))
        .and_then(Value::as_str)
        && crate::native_history::validate_opaque(agent, "Claude Code agent id", 256).is_ok()
    {
        if child
            .source
            .agent_id
            .as_deref()
            .is_none_or(|known| known == agent)
        {
            child.source.agent_id = Some(agent.into());
        } else {
            child.summary.last_message_unavailable_reason =
                Some("Claude Code reported a different agent for this child".into());
        }
    }
    if let Some(path) = reported
        .and_then(|value| value.get("outputFile"))
        .and_then(Value::as_str)
        .filter(|path| path.len() <= 4096)
    {
        child.source.output_file = Some(path.into());
    }
    let status = reported
        .and_then(|value| value.get("status"))
        .and_then(Value::as_str);
    let asynchronous = status == Some("async_launched")
        || reported
            .and_then(|value| value.get("isAsync"))
            .and_then(Value::as_bool)
            == Some(true);
    child.summary.status = if block.get("is_error").and_then(Value::as_bool) == Some(true) {
        SubagentStatus::Error
    } else if asynchronous {
        SubagentStatus::Running
    } else {
        SubagentStatus::Idle
    };
    if !asynchronous {
        let text = reported
            .and_then(|value| value.get("content"))
            .map(tool_result_text)
            .unwrap_or_else(|| tool_result_text(&block["content"]));
        if !text.is_empty() {
            views.push(
                &id,
                item(
                    format!("result:{native}"),
                    native,
                    SubagentItemKind::AssistantMessage,
                    text,
                    false,
                ),
            );
        }
    }
}

fn item(
    id: String,
    turn: &str,
    kind: SubagentItemKind,
    text: String,
    content_omitted: bool,
) -> SubagentItem {
    SubagentItem {
        id,
        turn_id: turn.into(),
        kind,
        text,
        content_omitted,
        started_at_unix_ms: None,
        completed_at_unix_ms: None,
    }
}

fn project(views: &mut Views<NativeChild>, child: &str, turn: &str, value: &Value, live: bool) {
    let role = value.get("type").and_then(Value::as_str);
    if !matches!(role, Some("assistant" | "user")) {
        return;
    }
    if role == Some("assistant")
        && let Some(model) = value.pointer("/message/model").and_then(Value::as_str)
        && !model.trim().is_empty()
        && model != "<synthetic>"
        && let Some(child) = views.child_mut(child)
    {
        child.summary.model = Some(clip(model, 512).0);
    }
    let uuid = value
        .get("uuid")
        .or_else(|| value.pointer("/message/id"))
        .and_then(Value::as_str)
        .map(|id| clip(id, 256).0)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let content = &value["message"]["content"];
    if let Some(text) = content.as_str() {
        views.push(
            child,
            item(
                format!("{uuid}:text"),
                turn,
                if role == Some("user") {
                    SubagentItemKind::UserMessage
                } else {
                    SubagentItemKind::AssistantMessage
                },
                text.into(),
                false,
            ),
        );
        return;
    }
    let Some(blocks) = content.as_array() else {
        return;
    };
    for (index, block) in blocks.iter().enumerate() {
        if block["type"] == "tool_result"
            && let Some(native) = block["tool_use_id"].as_str()
        {
            finish_child(views, native, value.get("tool_use_result"), block);
        }
        let (kind, text, omitted) = match block["type"].as_str() {
            Some("text") => (
                if role == Some("user") {
                    SubagentItemKind::UserMessage
                } else {
                    SubagentItemKind::AssistantMessage
                },
                block["text"].as_str().unwrap_or_default().into(),
                false,
            ),
            Some("thinking") => (
                SubagentItemKind::ReasoningSummary,
                block["thinking"].as_str().unwrap_or_default().into(),
                false,
            ),
            Some("tool_use") => {
                let name = block["name"].as_str().unwrap_or("Tool");
                if matches!(name, "Agent" | "Task")
                    && let Some(native) = block["id"].as_str()
                {
                    start_child(
                        views,
                        native,
                        ToolCallId::new().as_str(),
                        child,
                        &block["input"],
                        live,
                    );
                }
                (
                    SubagentItemKind::Tool,
                    tool_title(name, &block["input"]),
                    false,
                )
            }
            Some("tool_result") => (
                SubagentItemKind::Tool,
                tool_result_text(&block["content"]),
                block["content"]
                    .as_array()
                    .is_some_and(|parts| parts.iter().any(|part| part["type"] != "text")),
            ),
            _ => (
                SubagentItemKind::Notice,
                "[Unsupported content omitted]".into(),
                true,
            ),
        };
        if !text.is_empty() {
            views.push(
                child,
                item(format!("{uuid}:{index}"), turn, kind, text, omitted),
            );
        }
    }
}

fn refresh(views: &mut Views<NativeChild>, selected: Option<&str>) {
    let ids: Vec<_> = views
        .children
        .iter()
        .filter(|child| selected.is_none_or(|id| child.summary.id == id))
        .map(|child| child.summary.id.clone())
        .collect();
    for id in ids {
        let child = views.child_mut(&id).expect("known child");
        let Some(agent) = child.source.agent_id.clone() else {
            continue;
        };
        let path = child.source.output_file.clone().or_else(|| {
            let transcript = crate::native_history::claude::transcript_path(&views.parent)?;
            Some(
                transcript
                    .parent()?
                    .join(&views.parent)
                    .join("subagents")
                    .join(format!("agent-{agent}.jsonl")),
            )
        });
        let result = path
            .ok_or("Claude Code has not provided this child's transcript".to_owned())
            .and_then(|path| transcript(&path, &views.parent, &agent));
        match result {
            Ok((messages, omitted)) => {
                // The Agent prompt stands in until its native user message
                // is written. Once that message arrives, show it once. Keep
                // a resumed prompt not yet on disk after the older history.
                let initial_prompt = views.child_mut(&id).and_then(|child| {
                    child
                        .source
                        .tool_use_ids
                        .first()
                        .map(|tool| format!("prompt:{tool}"))
                });
                let mut prompts = HashMap::<String, usize>::new();
                for message in &messages {
                    if message["type"] == "user" {
                        let text = tool_result_text(&message["message"]["content"]);
                        if !text.is_empty() {
                            *prompts.entry(clip(&text, 4096).0).or_default() += 1;
                        }
                    }
                }
                let previous = views.take_items(&id);
                let mut matched = HashSet::new();
                for prompt in previous
                    .iter()
                    .filter(|item| item.id.starts_with("prompt:"))
                {
                    if let Some(count) = prompts.get_mut(&prompt.text)
                        && *count > 0
                    {
                        *count -= 1;
                        matched.insert(prompt.id.clone());
                    } else if initial_prompt.as_deref() == Some(prompt.id.as_str()) {
                        views.push(&id, prompt.clone());
                    }
                }
                for message in messages {
                    project(views, &id, &id, &message, false);
                }
                for item in previous {
                    if !matched.contains(&item.id) && !views.has_item(&id, &item) {
                        views.push(&id, item);
                    }
                }
                let child = views.child_mut(&id).expect("known child");
                child.summary.last_message_unavailable_reason = None;
                if omitted {
                    views.omitted(&id);
                }
            }
            Err(error) => {
                views.omitted(&id);
                views
                    .child_mut(&id)
                    .expect("known child")
                    .summary
                    .last_message_unavailable_reason = Some(clip(&error, 512).0)
            }
        }
    }
}

fn transcript(path: &Path, parent: &str, agent: &str) -> Result<(Vec<Value>, bool), String> {
    let projects = crate::native_history::claude::projects_dir()
        .ok_or("Claude Code projects directory is unavailable")?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    // The task's .output alias can be a symlink, but its resolved target must
    // be this root's transcript for the explicitly reported native agent id.
    let path = path.canonicalize().map_err(|e| e.to_string())?;
    let parts: Vec<_> = path
        .strip_prefix(&projects)
        .map_err(|_| "Child transcript is outside Claude Code projects")?
        .components()
        .collect();
    if parts.len() < 4
        || !parts
            .iter()
            .all(|part| matches!(part, Component::Normal(_)))
        || parts[1].as_os_str() != parent
        || parts[2].as_os_str() != "subagents"
        || path
            .file_name()
            .is_none_or(|name| name != format!("agent-{agent}.jsonl").as_str())
    {
        return Err("Child transcript does not belong to this conversation and agent".into());
    }
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Err("Child transcript is not a regular file".into());
    }
    const TAIL: u64 = 512 * 1024;
    let start = metadata.len().saturating_sub(TAIL);
    file.seek(SeekFrom::Start(start))
        .map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(file.take(TAIL));
    if start > 0 {
        let mut partial = Vec::new();
        reader
            .read_until(b'\n', &mut partial)
            .map_err(|e| e.to_string())?;
    }
    let mut messages = Vec::new();
    let mut omitted = start > 0;
    for line in reader.lines() {
        let line = line.map_err(|e| e.to_string())?;
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            omitted = true;
            continue;
        };
        if value
            .get("agentId")
            .and_then(Value::as_str)
            .is_some_and(|id| id != agent)
        {
            return Err("Child transcript reported a different agent".into());
        }
        if matches!(value["type"].as_str(), Some("assistant" | "user")) {
            messages.push(value);
        }
    }
    Ok((messages, omitted))
}
