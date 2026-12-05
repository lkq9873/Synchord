//! Display budgets apply to the newest evidence, never to native context.
use serde_json::Value;
use std::collections::VecDeque;
use synchord_protocol::{NoticeLevel, SessionEvent, SessionEventKind, ToolText};

pub(super) const MAX_ITEMS: usize = 4096;
pub(super) const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_TEXT: usize = 64 * 1024;

pub(super) fn tool_text(value: &str) -> ToolText {
    let mut start = value.len().saturating_sub(MAX_TEXT);
    while !value.is_char_boundary(start) {
        start += 1;
    }
    ToolText {
        text: if start > 0 {
            format!("[Earlier output omitted]\n{}", &value[start..])
        } else {
            value.to_owned()
        },
        output_readable: false,
        omitted_bytes: (start > 0).then_some(start as u64),
    }
}

pub(crate) fn clip(value: &mut Value) -> bool {
    match value {
        Value::String(text) if text.len() > MAX_TEXT => {
            let mut start = text.len() - MAX_TEXT;
            while !text.is_char_boundary(start) {
                start += 1;
            }
            *text = format!("[Earlier output omitted]\n{}", &text[start..]);
            true
        }
        Value::Array(values) => {
            let mut cut = false;
            for value in values {
                cut |= clip(value);
            }
            cut
        }
        Value::Object(values) => {
            let mut cut = false;
            for value in values.values_mut() {
                cut |= clip(value);
            }
            cut
        }
        _ => false,
    }
}

#[derive(Default)]
pub(crate) struct EventTail {
    events: VecDeque<(SessionEvent, usize)>,
    bytes: usize,
    pub(super) truncated: bool,
}
impl EventTail {
    pub(crate) fn push(&mut self, mut event: SessionEvent) -> Result<(), String> {
        let mut value = serde_json::to_value(&event).map_err(|e| e.to_string())?;
        self.truncated |= clip(&mut value);
        event = serde_json::from_value(value).map_err(|e| e.to_string())?;
        let mut size = serde_json::to_vec(&event).map_err(|e| e.to_string())?.len();
        if size > 1024 * 1024 - 4096 {
            self.truncated = true;
            event.event = SessionEventKind::Notice {
                level: NoticeLevel::Warning,
                text: "This native display item exceeded the preview budget and was omitted."
                    .into(),
            };
            size = serde_json::to_vec(&event).map_err(|e| e.to_string())?.len();
        }
        self.bytes += size;
        self.events.push_back((event, size));
        while self.events.len() >= MAX_ITEMS || self.bytes > MAX_BYTES - 8192 {
            let (_, size) = self.events.pop_front().expect("over-budget tail");
            self.bytes -= size;
            self.truncated = true;
        }
        Ok(())
    }
    pub(crate) fn finish(self) -> (Vec<SessionEvent>, bool) {
        let mut events = self.events.into_iter().map(|(e, _)| e).collect::<Vec<_>>();
        if self.truncated
            && let Some(first) = events.first()
            && first.turn_id.is_some()
            && !matches!(first.event, SessionEventKind::TurnStarted { .. })
        {
            let mut start = first.clone();
            start.event = SessionEventKind::TurnStarted {
                skill: None,
                prompt: String::new(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                origin: None,
            };
            events.insert(0, start);
        }
        for (i, event) in events.iter_mut().enumerate() {
            event.seq = i as u64 + 1;
        }
        (events, self.truncated)
    }
}
pub(crate) fn events(events: Vec<SessionEvent>) -> Result<(Vec<SessionEvent>, bool), String> {
    let mut tail = EventTail::default();
    for event in events {
        tail.push(event)?;
    }
    Ok(tail.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::{SessionId, TurnId};
    #[test]
    fn latest_text_survives_item_byte_and_unicode_boundaries() {
        let mut tail = EventTail::default();
        for i in 0..5000 {
            tail.push(SessionEvent {
                session_id: SessionId::parse("preview").unwrap(),
                seq: i + 1,
                turn_id: Some(TurnId::parse("long-turn").unwrap()),
                event: SessionEventKind::AgentMessageChunk {
                    text: format!("message-{i}"),
                },
            })
            .unwrap();
        }
        tail.push(SessionEvent {
            session_id: SessionId::parse("preview").unwrap(),
            seq: 5001,
            turn_id: Some(TurnId::parse("long-turn").unwrap()),
            event: SessionEventKind::AgentMessageChunk {
                text: format!("{}LATEST", "界".repeat(MAX_TEXT)),
            },
        })
        .unwrap();
        let (events, cut) = tail.finish();
        assert!(cut);
        assert!(events.len() <= MAX_ITEMS);
        assert!(serde_json::to_vec(&events).unwrap().len() < MAX_BYTES);
        assert!(matches!(
            events[0].event,
            SessionEventKind::TurnStarted { .. }
        ));
        assert!(
            matches!(&events.last().unwrap().event, SessionEventKind::AgentMessageChunk { text } if text.ends_with("LATEST") && text.starts_with("[Earlier output omitted]"))
        );
        assert!(events.windows(2).all(|p| p[0].seq + 1 == p[1].seq));
    }
}
