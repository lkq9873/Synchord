//! Fold MSP view items before publishing append-only chunks or a revision.
//! Deltas identify an item, not a kind. Full items replace only older revisions.

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use synchord_protocol::SessionEventKind;

const MAX_ITEMS: usize = 1024;
const MAX_CURSORS: usize = 32_768;
const MAX_TEXT: usize = 512 * 1024;
const MAX_SUMMARIES: usize = 256;

/// Full items and turn notifications can arrive after a newer turn starts.
/// Deltas omit the turn id and are accepted only for items in the current fold.
pub(crate) fn matches_turn(params: &Value, active: Option<&str>) -> bool {
    params
        .get("turnId")
        .or_else(|| params.pointer("/item/turnId"))
        .and_then(Value::as_str)
        .is_none_or(|id| Some(id) == active)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Channel {
    Message,
    Thought,
}

struct TextItem {
    channel: Channel,
    revision: u64,
    text: String,
    summaries: Vec<String>,
    completed: bool,
}

impl TextItem {
    fn visible(&self) -> String {
        if self.channel == Channel::Thought && !self.summaries.is_empty() {
            self.summaries.join("\n")
        } else {
            self.text.clone()
        }
    }
}

#[derive(Default)]
pub(crate) struct MspTextStream {
    items: HashMap<String, TextItem>,
    order: Vec<String>,
    cursors: HashSet<String>,
    message: String,
    thought: String,
    failed: bool,
}

impl MspTextStream {
    pub(crate) fn apply(
        &mut self,
        method: &str,
        params: &Value,
    ) -> Result<Option<SessionEventKind>, String> {
        if self.failed {
            return Ok(None);
        }
        let result = self.fold(method, params);
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    fn fold(&mut self, method: &str, params: &Value) -> Result<Option<SessionEventKind>, String> {
        if let Some(cursor) = params.get("viewCursor").and_then(Value::as_str) {
            if self.cursors.contains(cursor) {
                return Ok(None);
            }
            if cursor.len() > 512 || self.cursors.len() >= MAX_CURSORS {
                return Err("Muse text stream exceeded its per-turn cursor limit".to_owned());
            }
            self.cursors.insert(cursor.to_owned());
        }
        let channel = if method == "item/delta" {
            let Some(id) = params.get("itemId").and_then(Value::as_str) else {
                return Ok(None);
            };
            let Some(item) = self.items.get_mut(id) else {
                // A missing open is recovered by the authoritative full item.
                return Ok(None);
            };
            if item.completed {
                return Ok(None);
            }
            let Some(delta) = params.get("delta").and_then(Value::as_str) else {
                return Ok(None);
            };
            let field = params
                .get("field")
                .and_then(Value::as_str)
                .unwrap_or("text");
            let target = if field == "text" {
                &mut item.text
            } else if item.channel == Channel::Thought {
                let Some(index) = field
                    .strip_prefix("summary.")
                    .and_then(|s| s.parse::<usize>().ok())
                else {
                    return Ok(None);
                };
                if index >= MAX_SUMMARIES {
                    return Err("Muse reasoning exceeded its summary limit".to_owned());
                }
                item.summaries
                    .resize_with(item.summaries.len().max(index + 1), String::new);
                &mut item.summaries[index]
            } else {
                return Ok(None);
            };
            if target.len().saturating_add(delta.len()) > MAX_TEXT {
                return Err("Muse text exceeded its per-turn display limit".to_owned());
            }
            target.push_str(delta);
            item.channel
        } else {
            let Some(item) = params.get("item") else {
                return Ok(None);
            };
            let channel = match item
                .get("kind")
                .or_else(|| item.get("type"))
                .and_then(Value::as_str)
            {
                Some("agentMessage" | "assistantMessage" | "assistant_message" | "message") => {
                    Channel::Message
                }
                Some("reasoning" | "thought" | "thinking") => Channel::Thought,
                _ => return Ok(None),
            };
            let Some(id) = item
                .get("itemId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty() && s.len() <= 512)
            else {
                return Ok(None);
            };
            let Some(revision) = item
                .get("revision")
                .and_then(Value::as_u64)
                .filter(|r| *r > 0)
            else {
                return Ok(None);
            };
            if let Some(previous) = self.items.get(id) {
                if revision <= previous.revision {
                    return Ok(None);
                }
                if channel != previous.channel {
                    return Err("Muse changed the kind of an existing text item".to_owned());
                }
            } else {
                if self.items.len() >= MAX_ITEMS {
                    return Err("Muse exceeded its per-turn text item limit".to_owned());
                }
                self.order.push(id.to_owned());
            }
            let text = item.get("text").and_then(Value::as_str).unwrap_or_default();
            let mut summaries = Vec::new();
            let mut bytes = text.len();
            if let Some(parts) = item.get("summary").and_then(Value::as_array) {
                if parts.len() > MAX_SUMMARIES {
                    return Err("Muse reasoning exceeded its summary limit".to_owned());
                }
                for part in parts {
                    if let Some(part) = part.as_str() {
                        bytes = bytes.saturating_add(part.len() + 1);
                        if bytes > MAX_TEXT {
                            return Err("Muse text exceeded its per-turn display limit".to_owned());
                        }
                        summaries.push(part.to_owned());
                    }
                }
            }
            if bytes > MAX_TEXT {
                return Err("Muse text exceeded its per-turn display limit".to_owned());
            }
            self.items.insert(
                id.to_owned(),
                TextItem {
                    channel,
                    revision,
                    text: text.to_owned(),
                    summaries,
                    completed: method == "item/completed",
                },
            );
            channel
        };
        let mut text = String::new();
        let mut retained = 0usize;
        for id in &self.order {
            let item = &self.items[id];
            retained = retained.saturating_add(item.text.len());
            for part in &item.summaries {
                retained = retained.saturating_add(part.len() + 1);
            }
            if retained > MAX_TEXT * 2 {
                return Err("Muse text exceeded its per-turn display limit".to_owned());
            }
            if item.channel == channel {
                let visible = item.visible();
                if text.len().saturating_add(visible.len()) > MAX_TEXT {
                    return Err("Muse text exceeded its per-turn display limit".to_owned());
                }
                text.push_str(&visible);
            }
        }
        let previous = match channel {
            Channel::Message => &mut self.message,
            Channel::Thought => &mut self.thought,
        };
        if text == *previous {
            return Ok(None);
        }
        let event = if let Some(delta) = text.strip_prefix(previous.as_str()) {
            match channel {
                Channel::Message => SessionEventKind::AgentMessageChunk {
                    text: delta.to_owned(),
                },
                Channel::Thought => SessionEventKind::AgentThoughtChunk {
                    text: delta.to_owned(),
                },
            }
        } else {
            match channel {
                Channel::Message => SessionEventKind::AgentMessageSnapshot { text: text.clone() },
                Channel::Thought => SessionEventKind::AgentThoughtSnapshot { text: text.clone() },
            }
        };
        *previous = text;
        Ok(Some(event))
    }
}

/// Muse Code's view lost events it could not deliver (`view/gap`).
pub(crate) const VIEW_GAP: &str = "Some of Muse Code's updates did not arrive here; reopen the conversation to see everything it recorded.";

/// `session/modelRouteUnserved`: the sign-in Muse now uses cannot serve the
/// model the conversation has chosen.
pub(crate) fn route_unserved(params: &Value) -> Option<String> {
    let model = params.get("modelId")?.as_str()?;
    let installed = params
        .get("installedProviderId")
        .and_then(Value::as_str)
        .unwrap_or("the new provider");
    Some(format!(
        "Muse Code's sign-in now goes to {installed}, which cannot serve {model}; choose another model."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn full(id: &str, kind: &str, revision: u64, text: &str) -> Value {
        json!({"item":{"itemId":id,"kind":kind,"revision":revision,"text":text}})
    }

    #[test]
    fn late_items_and_completions_cannot_enter_another_turn() {
        assert!(!matches_turn(
            &json!({"item":{"turnId":"old"}}),
            Some("new")
        ));
        assert!(!matches_turn(&json!({"turnId":"old"}), Some("new")));
        assert!(!matches_turn(&json!({"turnId":"old"}), None));
        assert!(matches_turn(&json!({"item":{"turnId":"new"}}), Some("new")));
        assert!(matches_turn(
            &json!({"itemId":"a","delta":"text"}),
            Some("new")
        ));
    }

    #[test]
    fn official_conversation_streams_once_and_final_item_does_not_duplicate() {
        let mut stream = MspTextStream::default();
        let mut answer = String::new();
        let mut chunks = 0;
        for line in include_str!("../tests/fixtures/muse-conversation.ndjson").lines() {
            let envelope: Value = serde_json::from_str(line).unwrap();
            if envelope["dir"] != "server" {
                continue;
            }
            let event: Value = serde_json::from_str(envelope["raw"].as_str().unwrap()).unwrap();
            let Some(method) = event["method"].as_str().filter(|m| m.starts_with("item/")) else {
                continue;
            };
            match stream.apply(method, &event["params"]).unwrap() {
                Some(SessionEventKind::AgentMessageChunk { text }) => {
                    answer.push_str(&text);
                    chunks += 1;
                }
                Some(other) => panic!("unexpected text event: {other:?}"),
                None => {}
            }
        }
        assert_eq!(answer, "All 214 tests pass except two in tbh-agent...");
        assert_eq!(chunks, 2);
    }

    #[test]
    fn authoritative_revisions_replace_text_and_ignore_stale_full_items() {
        let mut s = MspTextStream::default();
        s.apply("item/started", &full("a", "agentMessage", 1, "wrong"))
            .unwrap();
        assert!(
            matches!(s.apply("item/updated", &full("a", "agentMessage", 2, "correct")).unwrap(),
            Some(SessionEventKind::AgentMessageSnapshot { text }) if text == "correct")
        );
        assert!(
            s.apply("item/completed", &full("a", "agentMessage", 1, "stale"))
                .unwrap()
                .is_none()
        );
        assert!(
            s.apply("item/completed", &full("a", "agentMessage", 3, "correct"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn completed_without_start_recovers_and_cursors_deduplicate_deltas() {
        let mut s = MspTextStream::default();
        assert!(
            matches!(s.apply("item/completed", &full("a", "agentMessage", 2, "first")).unwrap(), Some(SessionEventKind::AgentMessageChunk { text }) if text == "first")
        );
        s.apply("item/started", &full("b", "agentMessage", 1, ""))
            .unwrap();
        // An empty delta changes no text and publishes no chunk: a recorded
        // empty chunk could never be named by a feedback range.
        assert!(
            s.apply("item/delta", &json!({"itemId":"b","delta":""}))
                .unwrap()
                .is_none()
        );
        let delta = json!({"itemId":"b","delta":"你好","viewCursor":"opaque:2"});
        assert!(
            matches!(s.apply("item/delta", &delta).unwrap(), Some(SessionEventKind::AgentMessageChunk { text }) if text == "你好")
        );
        assert!(s.apply("item/delta", &delta).unwrap().is_none());
        assert!(
            s.apply("item/delta", &json!({"itemId":"a","delta":"late"}))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn reasoning_summaries_stay_separate_and_unknown_fields_do_not_leak() {
        let mut s = MspTextStream::default();
        s.apply("item/started", &full("r", "reasoning", 1, ""))
            .unwrap();
        assert!(
            matches!(s.apply("item/delta", &json!({"itemId":"r","field":"summary.0","delta":"Visible summary"})).unwrap(), Some(SessionEventKind::AgentThoughtChunk { text }) if text == "Visible summary")
        );
        assert!(
            s.apply(
                "item/delta",
                &json!({"itemId":"r","field":"encryptedContent","delta":"private"})
            )
            .unwrap()
            .is_none()
        );
        assert!(s.apply("item/completed", &json!({"item":{"itemId":"r","kind":"reasoning","revision":2,"summary":["Visible summary"],"encryptedContent":"private"}})).unwrap().is_none());
    }

    #[test]
    fn an_earlier_item_revision_preserves_later_items_and_bounds_memory() {
        let mut s = MspTextStream::default();
        s.apply("item/started", &full("a", "agentMessage", 1, "A"))
            .unwrap();
        s.apply("item/completed", &full("b", "agentMessage", 1, "B"))
            .unwrap();
        assert!(
            matches!(s.apply("item/updated", &full("a", "agentMessage", 2, "C")).unwrap(), Some(SessionEventKind::AgentMessageSnapshot { text }) if text == "CB")
        );
        assert!(
            s.apply(
                "item/updated",
                &full("a", "agentMessage", 3, &"x".repeat(MAX_TEXT + 1))
            )
            .is_err()
        );
        assert!(
            s.apply("item/updated", &full("a", "agentMessage", 4, "after limit"))
                .unwrap()
                .is_none()
        );
    }
}
