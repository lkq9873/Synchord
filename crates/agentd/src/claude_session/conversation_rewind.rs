//! Putting the conversation back to before one of the person's messages, in
//! place: Claude Code's `rewind_conversation` control (2.1.289, measured
//! 2026-10-05 with a loopback model, a local measurement).
//!
//! `{target_message_uuid, interrupt_if_running, last_seen_user_message_uuid}`
//! cuts the conversation before the target -- Synchord's turn id is the
//! message's uuid -- and answers `{rewound: true, targetMessageUuid,
//! prefillText, precedingAssistantUuid}`; the model's next request and a
//! process resumed later see the cut conversation. `last_seen_user_message_uuid`
//! must be the latest message of the person's Claude Code holds, so that
//! nothing the host has not shown is dropped: without it the answer is
//! `{rewound: false, reason: "stale_target"}`, with an earlier one
//! `unseen_later_turn`. A turn Claude Code begins on its own (a task's
//! notification) adds a message the stream never shows; its uuid is then
//! read from the session's transcript.
//!
//! `prefillText` is what Claude Code was sent, which is more than the person
//! wrote when Synchord added to it -- a `!` command's output, measured with
//! 2.1.329 (the round-7 review, `claude_checkpoints_reopen_and_shell.py`) --
//! so the message comes back from the record, as the other Agents' do.
use serde_json::{Value, json};
use synchord_protocol::{RewindConversationResponse, SessionEvent, SessionEventKind, TurnId};

use super::ClaudeSession;

const WAIT: &str = "Wait for the turn to end before rewinding.";

/// The words the person sent as `turn`'s message, as the record keeps them.
fn recorded_prompt(events: &[SessionEvent], turn: &TurnId) -> Option<String> {
    events.iter().find_map(|event| match &event.event {
        SessionEventKind::TurnStarted { prompt, .. } if event.turn_id.as_ref() == Some(turn) => {
            Some(prompt.clone())
        }
        _ => None,
    })
}

/// A turn Synchord answered itself left no message in Claude Code's
/// conversation: there is nothing there to rewind to.
fn answered_here(events: &[SessionEvent], turn: &TurnId) -> bool {
    crate::session::held_turns(events)
        .iter()
        .any(|held| &held.id == turn && held.answered_by_synchord())
}

/// What a refusal means, in Synchord's words.
fn refused(reply: &Value) -> String {
    match reply.get("reason").and_then(Value::as_str) {
        Some("target_not_found") => {
            "Claude Code no longer holds that message in its conversation.".to_owned()
        }
        Some("turn_running") => WAIT.to_owned(),
        Some("target_splits_tool_call") => {
            "That message sits inside a tool call; Claude Code cannot rewind to it.".to_owned()
        }
        Some("stale_target" | "unseen_later_turn") => {
            "Claude Code's conversation has moved on since; try again.".to_owned()
        }
        _ => format!(
            "Claude Code did not rewind: {}",
            reply
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("it gave no reason")
        ),
    }
}

/// The uuid of the last message of the person's (or a task's) in a Claude
/// Code transcript: a user entry whose content is words, not a tool's result.
fn last_prompt(transcript: &str) -> Option<String> {
    transcript
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|entry| {
            entry.get("type").and_then(Value::as_str) == Some("user")
                && entry.get("uuid").and_then(Value::as_str).is_some()
                && entry.get("isMeta").and_then(Value::as_bool) != Some(true)
                && match entry.pointer("/message/content") {
                    Some(Value::String(_)) => true,
                    Some(Value::Array(blocks)) => blocks.iter().all(|block| {
                        block.get("type").and_then(Value::as_str) != Some("tool_result")
                    }),
                    _ => false,
                }
        })
        .and_then(|entry| entry.get("uuid").and_then(Value::as_str).map(str::to_owned))
}

impl ClaudeSession {
    async fn ask_rewind(&self, turn_id: &TurnId, last_seen: Option<&str>) -> Result<Value, String> {
        let mut request = json!({
            "subtype": "rewind_conversation",
            "target_message_uuid": turn_id.as_str(),
            "interrupt_if_running": false,
        });
        if let Some(last_seen) = last_seen {
            request["last_seen_user_message_uuid"] = Value::String(last_seen.to_owned());
        }
        self.call_control(request).await
    }

    /// Rewind the conversation to before `turn_id`'s message. The record
    /// keeps the turns and marks them rewound.
    pub(crate) async fn rewind_conversation(
        &self,
        turn_id: &TurnId,
    ) -> Result<RewindConversationResponse, String> {
        if self.current_turn.lock().await.is_some() {
            return Err(WAIT.to_owned());
        }
        let session = self.snapshot.lock().await.session_id.clone();
        let events = crate::event_journal::read_session(self.event_journal.root(), &session);
        if answered_here(&events, turn_id) {
            return Err("Synchord answered that message itself, so Claude Code's conversation holds nothing of it to rewind to.".to_owned());
        }
        let last_seen = self.last_prompt.lock().await.clone();
        let mut reply = self.ask_rewind(turn_id, last_seen.as_deref()).await?;
        if matches!(
            reply.get("reason").and_then(Value::as_str),
            Some("stale_target" | "unseen_later_turn")
        ) && let Some(latest) =
            crate::native_history::claude::transcript_path(&self.native_session_id)
                .and_then(|path| std::fs::read_to_string(path).ok())
                .and_then(|transcript| last_prompt(&transcript))
                .filter(|latest| Some(latest) != last_seen.as_ref())
        {
            reply = self.ask_rewind(turn_id, Some(&latest)).await?;
        }
        if reply.get("rewound").and_then(Value::as_bool) != Some(true) {
            return Err(refused(&reply));
        }
        // What the person's latest message is now cannot be known for sure:
        // the transcript says, if another rewind needs it.
        *self.last_prompt.lock().await = None;
        self.emit(
            None,
            SessionEventKind::ConversationRewound {
                to_before: turn_id.clone(),
            },
        )
        .await;
        // What the person wrote; what Claude Code was sent only when the
        // record does not hold the message.
        let prefill = recorded_prompt(&events, turn_id).or_else(|| {
            reply
                .get("prefillText")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
        Ok(RewindConversationResponse {
            prefill: prefill.filter(|text| !text.trim().is_empty()),
            restored_files: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_prompt_is_the_last_user_message_of_words() {
        let transcript = [
            json!({"type": "user", "uuid": "u1", "message": {"role": "user", "content": "first"}}),
            json!({"type": "assistant", "uuid": "a1", "message": {"role": "assistant", "content": [{"type": "text", "text": "hi"}]}}),
            json!({"type": "user", "uuid": "u2", "message": {"role": "user", "content": [{"type": "text", "text": "<task-notification>done</task-notification>"}]}}),
            json!({"type": "user", "uuid": "r1", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t", "content": "ok"}]}}),
            json!({"type": "user", "uuid": "m1", "isMeta": true, "message": {"role": "user", "content": "<command-name>/x</command-name>"}}),
        ]
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
        assert_eq!(last_prompt(&transcript).as_deref(), Some("u2"));
        assert_eq!(last_prompt("not json\n"), None);
    }

    #[test]
    fn a_refusal_says_why_in_synchords_words() {
        assert!(
            refused(&json!({"rewound": false, "reason": "target_not_found"}))
                .contains("no longer holds")
        );
        assert!(
            refused(&json!({"rewound": false, "reason": "unseen_later_turn"}))
                .contains("try again")
        );
        assert_eq!(
            refused(&json!({"rewound": false, "error": "boom"})),
            "Claude Code did not rewind: boom"
        );
    }
}
