use std::collections::{HashMap, HashSet};
use synchord_protocol::{
    ContextCategory, SessionContextReading, SessionEvent, SessionEventKind as E, ToolDetail,
    ToolKind,
};
const NOTE: &str = "Estimated from recorded text since the last observed compaction at four Unicode characters per token, scaled down to the reported occupancy when needed; the remainder is system prompt and tools. Hidden, omitted and pre-import text cannot be classified.";

pub(super) fn apply(
    reading: &mut SessionContextReading,
    events: &[SessionEvent],
    after: u64,
    summary: Option<u64>,
) {
    reading.categories.clear();
    let Some(total) = reading.used_tokens else {
        return;
    };
    let mut turns = Vec::new();
    let mut removed = HashSet::new();
    for e in events {
        match &e.event {
            E::TurnStarted { .. } => {
                if let Some(id) = &e.turn_id {
                    turns.push(id.clone());
                }
            }
            E::TurnRetracted { .. } => {
                if let Some(id) = &e.turn_id {
                    removed.insert(id.clone());
                }
            }
            E::ConversationRewound { to_before } => {
                if let Some(i) = turns.iter().position(|t| t == to_before) {
                    for id in turns.drain(i..) {
                        removed.insert(id);
                    }
                }
            }
            _ => {}
        }
    }
    let mut chars = [0u64; 6];
    let mut replies: HashMap<_, u64> = HashMap::new();
    let mut tools = HashMap::new();
    for e in events
        .iter()
        .filter(|e| e.seq > after && e.turn_id.as_ref().is_none_or(|id| !removed.contains(id)))
    {
        match &e.event {
            E::TurnStarted { prompt, .. } | E::TurnSteered { prompt, .. } => {
                chars[0] = chars[0].saturating_add(count(prompt))
            }
            E::AgentMessageChunk { text } => {
                let n = replies.entry(e.turn_id.clone()).or_default();
                *n = n.saturating_add(count(text));
            }
            E::AgentMessageSnapshot { text } => {
                replies.insert(e.turn_id.clone(), count(text));
            }
            E::ToolCall {
                tool_call_id,
                detail: Some(detail),
                kind,
                ..
            } => {
                tools.insert(tool_call_id.clone(), (detail, kind));
            }
            _ => {}
        }
    }
    chars[1] = replies.values().copied().fold(0, u64::saturating_add);
    for (detail, kind) in tools.values() {
        let (input, output) = match detail {
            ToolDetail::Command {
                command, output, ..
            } => (
                count(command),
                output.as_ref().map_or(0, |t| count(&t.text)),
            ),
            ToolDetail::Mcp {
                arguments, result, ..
            } => (
                arguments.as_ref().map_or(0, |t| count(&t.text)),
                result.as_ref().map_or(0, |t| count(&t.text)),
            ),
            ToolDetail::Text { input, output, .. } => (
                input.as_ref().map_or(0, |t| count(&t.text)),
                output.as_ref().map_or(0, |t| count(&t.text)),
            ),
            ToolDetail::Artifact { content, .. } => {
                (0, content.as_ref().map_or(0, |t| count(&t.text)))
            }
            _ => (0, 0),
        };
        chars[2] = chars[2].saturating_add(input);
        let index = if **kind == Some(ToolKind::Agent) {
            4
        } else {
            3
        };
        chars[index] = chars[index].saturating_add(output);
    }
    let mut raw = chars.map(|n| n.div_ceil(4));
    raw[5] = summary.unwrap_or(0);
    let sum = raw.iter().copied().fold(0, u64::saturating_add);
    let mut classified = 0;
    for (i, (id, label)) in [
        ("user_messages", "Your messages"),
        ("assistant_messages", "Replies"),
        ("tool_calls", "Tool calls"),
        ("tool_results", "Tool results"),
        ("subagent_results", "Subagent results"),
        ("compacted_summary", "Compacted summary"),
    ]
    .into_iter()
    .enumerate()
    {
        // A summary that the vendor hides is unavailable, not an invented zero.
        if i == 5 && summary.is_none() {
            continue;
        }
        let tokens = if sum > total {
            (raw[i] as u128 * total as u128 / sum as u128) as u64
        } else {
            raw[i]
        };
        classified += tokens;
        if raw[i] > 0 {
            reading.categories.push(ContextCategory {
                id: id.into(),
                label: label.into(),
                tokens: Some(tokens),
                kind: "used".into(),
                estimated: true,
                detail: None,
            });
        }
    }
    reading.categories.push(ContextCategory {
        id: "system_and_tools".into(),
        label: "System prompt and tools (unattributed)".into(),
        tokens: Some(total.saturating_sub(classified)),
        kind: "used".into(),
        estimated: true,
        detail: None,
    });
    if after > 0 && summary.is_none() {
        reading.categories.push(ContextCategory {id:"compacted_summary".into(),label:"Compacted summary".into(),tokens:None,kind:"used".into(),estimated:true,detail:Some("The Agent did not expose the compacted summary text; it is included in the unattributed remainder.".into())});
    }
    if !reading.notes.iter().any(|n| n == NOTE) {
        reading.notes.push(NOTE.into());
    }
}
fn count(s: &str) -> u64 {
    s.chars().count() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::{SessionId, TurnId};
    fn event(id: &SessionId, turn: &TurnId, seq: u64, event: E) -> SessionEvent {
        SessionEvent {
            session_id: id.clone(),
            turn_id: Some(turn.clone()),
            seq,
            event,
        }
    }
    fn prompt(s: &str) -> E {
        E::TurnStarted {
            prompt: s.into(),
            attachments: vec![],
            mentions: Vec::new(),
            skill: None,
            origin: None,
        }
    }
    #[test]
    fn estimates_unicode_text_once_and_scales_without_inventing_unknowns() {
        let id = SessionId::new();
        let turn = TurnId::new();
        let mut r = super::super::empty(id.clone());
        let events = vec![
            event(&id, &turn, 1, prompt("中文测试")),
            event(&id, &turn, 2, E::AgentMessageChunk { text: "old".into() }),
            event(
                &id,
                &turn,
                3,
                E::AgentMessageSnapshot {
                    text: "12345678".into(),
                },
            ),
        ];
        apply(&mut r, &events, 0, None);
        assert!(r.categories.is_empty());
        r.used_tokens = Some(2);
        apply(&mut r, &events, 0, None);
        assert_eq!(r.categories.iter().filter_map(|c| c.tokens).sum::<u64>(), 2);
        assert!(r.categories.iter().all(|c| c.estimated));
        assert!(r.window_tokens.is_none());
        r.used_tokens = Some(10);
        apply(&mut r, &events, 0, None);
        assert_eq!(
            r.categories
                .iter()
                .find(|c| c.id == "user_messages")
                .unwrap()
                .tokens,
            Some(1)
        );
        assert_eq!(
            r.categories
                .iter()
                .find(|c| c.id == "assistant_messages")
                .unwrap()
                .tokens,
            Some(2)
        );
    }
    #[test]
    fn compaction_and_rewind_exclude_old_text_and_keep_summary_distinct() {
        let id = SessionId::new();
        let a = TurnId::new();
        let b = TurnId::new();
        let mut r = super::super::empty(id.clone());
        r.used_tokens = Some(100);
        let events = vec![
            event(&id, &a, 1, prompt(&"x".repeat(80))),
            event(&id, &b, 2, prompt("1234")),
            event(
                &id,
                &b,
                3,
                E::ConversationRewound {
                    to_before: b.clone(),
                },
            ),
        ];
        apply(&mut r, &events, 1, Some(7));
        assert!(r.categories.iter().all(|c| c.id != "user_messages"));
        assert_eq!(
            r.categories
                .iter()
                .find(|c| c.id == "compacted_summary")
                .unwrap()
                .tokens,
            Some(7)
        );
        apply(&mut r, &events, 1, None);
        assert_eq!(
            r.categories
                .iter()
                .find(|c| c.id == "compacted_summary")
                .unwrap()
                .tokens,
            None
        );
    }
}
