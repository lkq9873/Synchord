//! Whitelist the display fields; no raw native payload is sent to the desktop.
use std::collections::HashSet;

use serde_json::Value;
use synchord_protocol::{SubagentItem, SubagentItemKind, SubagentStatus, SubagentSummary};

const MAX_REPLAY_BYTES: usize = 256 * 1024;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

pub(super) fn clip(text: &str, limit: usize) -> (String, bool) {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), end < text.len())
}

fn timestamp(value: &Value, key: &str, scale: u64) -> Option<u64> {
    value
        .get(key)?
        .as_u64()?
        .checked_mul(scale)
        .filter(|v| *v <= MAX_SAFE_INTEGER)
}

fn label(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| clip(s, 512).0)
}

pub(super) fn summary(thread: &Value) -> Result<SubagentSummary, String> {
    let status = match thread.pointer("/status/type").and_then(Value::as_str) {
        Some("idle") => SubagentStatus::Idle,
        Some("notLoaded") => SubagentStatus::NotLoaded,
        Some("systemError") => SubagentStatus::Error,
        Some("active") => {
            let flags = thread
                .pointer("/status/activeFlags")
                .and_then(Value::as_array);
            if flags.is_some_and(|f| f.iter().any(|v| v == "waitingOnApproval")) {
                SubagentStatus::WaitingForApproval
            } else if flags.is_some_and(|f| f.iter().any(|v| v == "waitingOnUserInput")) {
                SubagentStatus::WaitingForInput
            } else {
                SubagentStatus::Running
            }
        }
        _ => SubagentStatus::Unknown,
    };
    Ok(SubagentSummary {
        model: label(thread.get("model")),
        reasoning_effort: label(thread.get("reasoningEffort")),
        id: super::id(thread, "id")?,
        parent_id: super::parent_id(thread)?,
        name: label(thread.get("name")).or_else(|| label(thread.get("agentNickname"))),
        agent_path: label(thread.pointer("/source/subAgent/thread_spawn/agent_path")),
        task_id: None,
        status,
        created_at_unix_ms: timestamp(thread, "createdAt", 1000),
        updated_at_unix_ms: timestamp(thread, "updatedAt", 1000),
        last_message: None,
        last_message_unavailable_reason: None,
    })
}

pub(super) fn item_tail(
    data: &[Value],
    mut omitted: bool,
    text_limit: usize,
) -> Result<(Vec<SubagentItem>, bool), String> {
    let mut items = Vec::new();
    let mut bytes = 0;
    let mut seen = HashSet::new();
    for entry in data {
        let item = entry
            .get("item")
            .ok_or("Codex omitted a subagent history item.")?;
        let id = super::id(item, "id")?;
        let turn_id = super::id(entry, "turnId")?;
        if !seen.insert((turn_id.clone(), id.clone())) {
            return Err("Codex returned a duplicate subagent history item.".into());
        }
        let (kind, text, content_omitted) = display(item, text_limit)?;
        let projected = SubagentItem {
            id,
            turn_id,
            kind,
            text,
            content_omitted,
            started_at_unix_ms: timestamp(entry, "startedAtMs", 1),
            completed_at_unix_ms: timestamp(entry, "completedAtMs", 1),
        };
        bytes += serde_json::to_vec(&projected)
            .map_err(|e| e.to_string())?
            .len();
        if bytes > MAX_REPLAY_BYTES {
            omitted = true;
            break;
        }
        omitted |= content_omitted;
        items.push(projected);
    }
    items.reverse();
    Ok((items, omitted))
}

fn display(item: &Value, limit: usize) -> Result<(SubagentItemKind, String, bool), String> {
    let mut omitted = false;
    let mut text = String::new();
    let mut append = |part: &str| {
        if !text.is_empty() && text.len() < limit {
            text.push('\n');
        }
        let (part, cut) = clip(part, limit.saturating_sub(text.len()));
        text.push_str(&part);
        omitted |= cut;
    };
    let kind = match item.get("type").and_then(Value::as_str) {
        Some("userMessage") => {
            let content = item
                .get("content")
                .and_then(Value::as_array)
                .ok_or("Codex omitted a subagent message's content.")?;
            let mut attachments = false;
            for part in content {
                if part["type"] == "text" {
                    append(
                        part.get("text")
                            .and_then(Value::as_str)
                            .ok_or("Codex omitted message text.")?,
                    );
                } else {
                    attachments = true;
                }
            }
            if attachments {
                append("[Attachment omitted]");
            }
            omitted |= attachments;
            SubagentItemKind::UserMessage
        }
        Some("agentMessage" | "plan") => {
            append(
                item.get("text")
                    .and_then(Value::as_str)
                    .ok_or("Codex omitted message text.")?,
            );
            SubagentItemKind::AssistantMessage
        }
        Some("reasoning") => {
            if let Some(summary) = item.get("summary").and_then(Value::as_array) {
                for part in summary.iter().filter_map(Value::as_str) {
                    append(part);
                }
            }
            SubagentItemKind::ReasoningSummary
        }
        Some("commandExecution") => {
            append("Command");
            for key in ["status", "command", "aggregatedOutput"] {
                if let Some(value) = item.get(key).and_then(Value::as_str) {
                    append(value);
                }
            }
            SubagentItemKind::Tool
        }
        Some("fileChange") => {
            append("File changes");
            if let Some(changes) = item.get("changes").and_then(Value::as_array) {
                for change in changes {
                    if let Some(path) = change.get("path").and_then(Value::as_str) {
                        append(path);
                    }
                }
            }
            // The display lists files; raw diffs and payloads are not replayed.
            omitted = true;
            SubagentItemKind::Tool
        }
        _ => {
            append("[This native item is not supported in the read-only replay.]");
            omitted = true;
            SubagentItemKind::Notice
        }
    };
    Ok((kind, text, omitted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn future_states_and_unavailable_times_are_not_idle_or_zero() {
        let value = json!({"id":"child","parentThreadId":"parent",
            "source":{"subAgent":{"thread_spawn":{"parent_thread_id":"parent"}}},
            "status":{"type":"futureState"},"createdAt":-1,"updatedAt":i64::MAX});
        let summary = summary(&value).unwrap();
        assert_eq!(summary.status, SubagentStatus::Unknown);
        assert_eq!(summary.created_at_unix_ms, None);
        assert_eq!(summary.updated_at_unix_ms, None);
    }

    #[test]
    fn replay_keeps_the_newest_tail_and_never_serializes_raw_native_payloads() {
        let data = vec![
            json!({"turnId":"turn","item":{"id":"new","type":"agentMessage","text":"你好世界"},"startedAtMs":123}),
            json!({"turnId":"turn","item":{"id":"old","type":"futureTool","secret":"PRIVATE"}}),
        ];
        let (items, omitted) = item_tail(&data, false, 7).unwrap();
        assert!(omitted);
        assert_eq!(items[1].text, "你好");
        assert_eq!(items[1].started_at_unix_ms, Some(123));
        assert_eq!(items[0].kind, SubagentItemKind::Notice);
        assert!(!serde_json::to_string(&items).unwrap().contains("PRIVATE"));
        let large: Vec<_> = (0..100)
            .map(|n| {
                json!({"turnId":"turn","item":{
                    "id":n.to_string(),"type":"agentMessage","text":"\n".repeat(4096)
                }})
            })
            .collect();
        let (items, omitted) = item_tail(&large, false, 4096).unwrap();
        assert!(omitted && items.len() < 100);
        assert_eq!(items.last().unwrap().id, "0");
        assert!(serde_json::to_vec(&items).unwrap().len() < MAX_REPLAY_BYTES + 1024);
    }
}
