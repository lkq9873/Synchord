use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;
use synchord_protocol::{
    SessionEvent, SessionEventKind, SessionId, ToolCallId, ToolCallStatus, ToolDetail, ToolKind,
    ToolText, TurnId, TurnStatus,
};

const MAX_ITEMS: usize = 4096;
const MAX_BYTES: usize = 4 * 1024 * 1024;

/// MSP items retain first-opened order and replace only older revisions. This
/// fold contains no approval handles, file reads, tool execution or raw payloads
/// in its Synchord output.
#[derive(Default)]
pub(super) struct MuseFold {
    items: BTreeMap<usize, Value>,
    next_index: usize,
    pub(super) truncated: bool,
    pub(super) unresolved_deltas: HashSet<String>,
    pub(super) allow_missing_open: bool,
    indices: HashMap<String, usize>,
    cursors: HashSet<String>,
    terminals: HashMap<String, TurnStatus>,
    bytes: usize,
}

impl MuseFold {
    pub(super) fn item(&mut self, mut item: Value) -> Result<(), String> {
        let id = item
            .get("itemId")
            .and_then(Value::as_str)
            .ok_or("Muse history item has no ID")?
            .to_owned();
        super::validate_opaque(&id, "history item ID", 1024)?;
        let revision = item
            .get("revision")
            .and_then(Value::as_u64)
            .filter(|r| *r > 0)
            .ok_or("Muse history item has no valid revision")?;
        let index = self.indices.get(&id).copied();
        if let Some(index) = index {
            // An updated old item retains its first-opened position; it must
            // not displace the newest conversation just because it changed.
            let Some(old) = self.items.get(&index) else {
                return Ok(());
            };
            if old.get("revision").and_then(Value::as_u64).unwrap_or(0) >= revision {
                return Ok(());
            }
            self.bytes = self
                .bytes
                .saturating_sub(serde_json::to_vec(old).map_err(|e| e.to_string())?.len());
        }
        self.truncated |= super::tail::clip(&mut item);
        let mut size = serde_json::to_vec(&item).map_err(|e| e.to_string())?.len();
        if size > MAX_BYTES / 2 {
            self.truncated = true;
            let mut reduced = serde_json::Map::new();
            for field in ["itemId", "turnId", "revision", "kind", "status"] {
                if let Some(value) = item.get(field) {
                    reduced.insert(field.into(), value.clone());
                }
            }
            reduced.insert(
                "text".into(),
                Value::String("[Native display item omitted: preview budget]".into()),
            );
            reduced.insert(
                "visibleOutput".into(),
                Value::String("[Native display output omitted: preview budget]".into()),
            );
            reduced.insert(
                "fallbackText".into(),
                Value::String("[Native display item omitted: preview budget]".into()),
            );
            item = Value::Object(reduced);
            size = serde_json::to_vec(&item).map_err(|e| e.to_string())?.len();
        }
        self.unresolved_deltas.remove(&id);
        let index = index.unwrap_or_else(|| {
            let index = self.next_index;
            self.next_index += 1;
            index
        });
        self.indices.insert(id, index);
        self.items.insert(index, item);
        self.bytes += size;
        self.prune();
        Ok(())
    }
    fn prune(&mut self) {
        while self.items.len() > MAX_ITEMS || self.bytes > MAX_BYTES {
            let (_, item) = self.items.pop_first().expect("over-budget items");
            self.bytes = self
                .bytes
                .saturating_sub(serde_json::to_vec(&item).map_or(0, |v| v.len()));
            self.truncated = true;
        }
    }

    pub(super) fn event(&mut self, method: &str, params: &Value) -> Result<(), String> {
        if let Some(cursor) = params.get("viewCursor").and_then(Value::as_str) {
            if !self.cursors.insert(cursor.to_owned()) {
                return Ok(());
            }
            if self.cursors.len() > 20_000 {
                return Err("Muse history exceeds the view-event limit".into());
            }
        }
        match method {
            "item/started" | "item/updated" | "item/completed" => {
                self.item(
                    params
                        .get("item")
                        .cloned()
                        .ok_or("Muse view event omitted its item")?,
                )?;
            }
            "item/delta" => {
                let id = params
                    .get("itemId")
                    .and_then(Value::as_str)
                    .ok_or("Muse history delta omitted its item ID")?;
                let Some(index) = self.indices.get(id).copied() else {
                    if self.truncated || self.allow_missing_open {
                        self.unresolved_deltas.insert(id.to_owned());
                        return Ok(());
                    }
                    return Err("Muse history delta arrived without its opening item".into());
                };
                let delta = params
                    .get("delta")
                    .and_then(Value::as_str)
                    .ok_or("Muse history delta omitted its text")?;
                let field = params
                    .get("field")
                    .and_then(Value::as_str)
                    .ok_or("Muse history delta omitted its field")?;
                let Some(item) = self.items.get_mut(&index) else {
                    return Ok(());
                };
                let previous_size = serde_json::to_vec(item).map_err(|e| e.to_string())?.len();
                if item.get("status").and_then(Value::as_str) != Some("inProgress") {
                    return Ok(());
                }
                let target = match field {
                    "text" => &mut item["text"],
                    "output" => &mut item["visibleOutput"],
                    field if field.starts_with("summary.") => {
                        let part = field[8..]
                            .parse::<usize>()
                            .ok()
                            .filter(|index| *index < 256)
                            .ok_or("Muse history summary index is invalid")?;
                        if item.get("summary").is_none() {
                            item["summary"] = Value::Array(Vec::new());
                        }
                        let parts = item["summary"]
                            .as_array_mut()
                            .ok_or("Muse history summary is not an array")?;
                        parts.resize_with(parts.len().max(part + 1), || {
                            Value::String(String::new())
                        });
                        &mut parts[part]
                    }
                    _ => return Ok(()),
                };
                if target.is_null() {
                    *target = Value::String(String::new());
                }
                let value = target
                    .as_str()
                    .ok_or("Muse history delta targets a non-text value")?;
                *target = Value::String(format!("{value}{delta}"));
                self.truncated |= super::tail::clip(item);
                let size = serde_json::to_vec(item).map_err(|e| e.to_string())?.len();
                self.bytes = self.bytes.saturating_sub(previous_size) + size;
                self.prune();
            }
            "turn/completed" => {
                if let (Some(id), Some(terminal)) = (
                    params.get("turnId").and_then(Value::as_str),
                    params.get("terminal").and_then(Value::as_str),
                ) {
                    let status = match terminal {
                        "completed" => TurnStatus::Completed,
                        "failed" => TurnStatus::Failed,
                        "cancelled" => TurnStatus::Cancelled,
                        _ => return Ok(()),
                    };
                    self.terminals.insert(id.to_owned(), status);
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn project(self) -> Result<(Vec<SessionEvent>, Vec<String>), String> {
        let session_id =
            SessionId::parse("native-history-preview").map_err(|error| error.to_string())?;
        let mut events = Vec::new();
        let mut turns = Vec::<String>::new();
        let mut grouped = HashMap::<String, Vec<Value>>::new();
        let mut notes = Vec::new();
        for item in self.items.into_values() {
            let id = item
                .get("turnId")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    format!(
                        "native-item-{}",
                        item["itemId"].as_str().unwrap_or_default()
                    )
                });
            super::validate_opaque(&id, "native turn ID", 1024)?;
            if !grouped.contains_key(&id) {
                turns.push(id.clone());
            }
            grouped.entry(id).or_default().push(item);
        }
        for id in turns {
            let turn_id = TurnId::parse(&id).map_err(|error| error.to_string())?;
            let items = grouped.remove(&id).expect("grouped turn");
            let first_prompt = items.iter().position(|item| item["kind"] == "userMessage");
            let mut emit = |event| {
                events.push(SessionEvent {
                    session_id: session_id.clone(),
                    seq: events.len() as u64 + 1,
                    turn_id: Some(turn_id.clone()),
                    event,
                });
            };
            emit(SessionEventKind::TurnStarted {
                skill: None,
                prompt: first_prompt
                    .map(|index| {
                        text(&items[index], "displayText")
                            .or_else(|| text(&items[index], "text"))
                            .unwrap_or_default()
                            .to_owned()
                    })
                    .unwrap_or_default(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                origin: None,
            });
            for (index, item) in items.iter().enumerate() {
                let kind = text(item, "kind").unwrap_or("unknown");
                match kind {
                    "userMessage" => {
                        if item["retracted"] == true {
                            notes.push(
                                "The native history includes a retracted user message.".into(),
                            );
                        }
                        if index != first_prompt.unwrap_or(usize::MAX) {
                            emit(SessionEventKind::TurnSteered {
                                attachments: Vec::new(),
                                mentions: Vec::new(),
                                skill: None,
                                prompt: text(item, "displayText")
                                    .or_else(|| text(item, "text"))
                                    .unwrap_or_default()
                                    .to_owned(),
                            });
                        }
                        if item
                            .get("attachments")
                            .and_then(Value::as_array)
                            .is_some_and(|items| !items.is_empty())
                        {
                            notes.push(
                                "Native attachment payloads are not included in this transcript."
                                    .into(),
                            );
                        }
                    }
                    "agentMessage" => emit(SessionEventKind::AgentMessageChunk {
                        text: format!("{}\n\n", text(item, "text").unwrap_or_default()),
                    }),
                    "reasoning" => {
                        let summaries =
                            item.get("summary").and_then(Value::as_array).map(|parts| {
                                parts
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            });
                        emit(SessionEventKind::AgentThoughtChunk {
                            text: summaries.filter(|value| !value.is_empty()).unwrap_or_else(
                                || text(item, "text").unwrap_or_default().to_owned(),
                            ),
                        });
                    }
                    "toolCall" | "userShell" => {
                        let status = match text(item, "status").unwrap_or("unknown") {
                            "completed" => Some(ToolCallStatus::Completed),
                            "failed" | "rejected" => Some(ToolCallStatus::Failed),
                            "cancelled" => Some(ToolCallStatus::Cancelled),
                            "inProgress" => Some(ToolCallStatus::InProgress),
                            _ => None,
                        };
                        if let Some(status) = status {
                            emit(SessionEventKind::ToolCall {
                                tool_call_id: ToolCallId::parse(
                                    text(item, "itemId").unwrap_or_default(),
                                )
                                .map_err(|error| error.to_string())?,
                                title: text(item, "tool")
                                    .or_else(|| text(item, "commandText"))
                                    .unwrap_or(kind)
                                    .to_owned(),
                                status,
                                kind: Some(ToolKind::Other),
                                detail: Some(ToolDetail::Text {
                                    input: text(item, "args")
                                        .or_else(|| text(item, "commandText"))
                                        .map(bounded),
                                    output: text(item, "visibleOutput")
                                        .or_else(|| text(item, "failureReason"))
                                        .map(bounded),
                                    images: None,
                                }),
                            });
                        } else {
                            emit(generic(item));
                        }
                    }
                    _ => emit(generic(item)),
                }
                if item["truncated"] == true
                    || item.get("outputRef").is_some()
                    || item.get("patchRef").is_some()
                {
                    notes.push("Some native tool output or text is abbreviated; the complete output remains in the CLI history.".into());
                }
            }
            if let Some(status) = self.terminals.get(&id) {
                emit(SessionEventKind::TurnCompleted {
                    status: status.clone(),
                    stop_reason: "Native history".into(),
                });
            }
        }
        notes.sort();
        notes.dedup();
        Ok((events, notes))
    }
}

fn text<'a>(item: &'a Value, key: &str) -> Option<&'a str> {
    item.get(key).and_then(Value::as_str)
}
fn bounded(value: &str) -> ToolText {
    super::tail::tool_text(value)
}
fn generic(item: &Value) -> SessionEventKind {
    SessionEventKind::AgentMessageChunk {
        text: format!(
            "[{} · {}] {}\n\n",
            text(item, "kind").unwrap_or("unknown"),
            text(item, "status").unwrap_or("unknown"),
            text(item, "fallbackText").unwrap_or_default()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn later_revision_of_an_evicted_item_does_not_displace_the_newest_answer() {
        let mut fold = MuseFold::default();
        for i in 0..5000 {
            fold.item(json!({"itemId":format!("item-{i}"),"turnId":"turn",
                "kind":"agentMessage","status":"completed","revision":1,
                "text":format!("answer-{i}")}))
                .unwrap();
        }
        fold.item(
            json!({"itemId":"item-0","turnId":"turn","kind":"agentMessage",
            "status":"completed","revision":2,"text":"old item revised later"}),
        )
        .unwrap();
        assert!(fold.truncated);
        let (events, _) = fold.project().unwrap();
        assert!(
            matches!(&events.last().unwrap().event, SessionEventKind::AgentMessageChunk { text } if text.trim() == "answer-4999")
        );
        assert!(!events.iter().any(|e| matches!(&e.event, SessionEventKind::AgentMessageChunk { text } if text.contains("old item revised"))));
    }

    #[test]
    fn revisions_deltas_and_duplicate_cursors_do_not_duplicate_text() {
        let mut fold = MuseFold::default();
        let first = json!({"itemId":"answer","turnId":"turn","kind":"agentMessage","status":"inProgress","revision":1,"text":"Hello"});
        fold.item(first.clone()).unwrap();
        let delta =
            json!({"viewCursor":"opaque-one","itemId":"answer","field":"text","delta":" world"});
        fold.event("item/delta", &delta).unwrap();
        fold.event("item/delta", &delta).unwrap();
        fold.item(first).unwrap();
        let (events, _) = fold.project().unwrap();
        let text = events
            .into_iter()
            .filter_map(|event| {
                if let SessionEventKind::AgentMessageChunk { text } = event.event {
                    Some(text)
                } else {
                    None
                }
            })
            .collect::<String>();
        assert_eq!(text.trim(), "Hello world");
    }

    #[test]
    fn terminal_unknown_items_are_visible_without_fabricating_success() {
        let mut fold = MuseFold::default();
        fold.item(json!({"itemId":"future","turnId":"turn","kind":"futureKind","revision":1,"status":"vendorState","fallbackText":"An unfamiliar operation"})).unwrap();
        let (events, _) = fold.project().unwrap();
        assert!(events.iter().any(|event| matches!(&event.event, SessionEventKind::AgentMessageChunk { text } if text.contains("futureKind · vendorState") && text.contains("An unfamiliar operation"))));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event.event, SessionEventKind::TurnCompleted { .. }))
        );
    }

    #[test]
    fn missing_item_open_is_refused_but_oversized_text_keeps_its_tail() {
        let mut fold = MuseFold::default();
        assert!(
            fold.event(
                "item/delta",
                &json!({"itemId":"missing","delta":"text","field":"text"})
            )
            .is_err()
        );
        fold.item(json!({"itemId":"huge","kind":"agentMessage","revision":1,"status":"completed","text":format!("{}LATEST", "x".repeat(MAX_BYTES))})).unwrap();
        assert!(fold.truncated);
        let (events, _) = fold.project().unwrap();
        assert!(events.iter().any(|e| matches!(&e.event, SessionEventKind::AgentMessageChunk { text } if text.trim_end().ends_with("LATEST"))));
    }
}
