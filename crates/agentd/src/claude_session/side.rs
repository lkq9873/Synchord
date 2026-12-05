//! Claude Code's `/btw` as a side conversation, kept by `side_questions`.
//!
//! Claude Code 2.1.283 answers the `side_question` control request
//! `{question, history?: [{question, response}]}` with `{response,
//! synthetic}`, over the conversation so far, in its model and without tools
//! (measured through a loopback Messages endpoint,
//! a local measurement). The earlier exchanges go in `history`
//! and reach the model as turns of their own. It answers while a turn runs
//! too, reports progress as `control_request_progress` system messages, and
//! `control_cancel_request` stops it ("Side question cancelled"). An answer
//! it could not get is `synthetic`: its own note, such as an API error.

use std::time::Duration;

use serde_json::{Value, json};
use synchord_protocol::{RpcClient, SessionSnapshot};

use super::{ClaudeSession, Ordering};
use crate::side_questions::{SideAsker, SideQuestions};

/// Claude Code gives a side question 600 s itself.
const ANSWER_WAIT: Duration = Duration::from_secs(620);

impl SideAsker for ClaudeSession {
    fn side_questions(&self) -> &SideQuestions {
        &self.side_questions
    }

    fn side_desktop(&self) -> &RpcClient {
        &self.desktop
    }

    fn side_store_root(&self) -> &std::path::Path {
        self.event_journal.root()
    }

    fn side_agent(&self) -> &'static str {
        "claude"
    }

    fn side_live(&self) -> bool {
        !self.closing.load(Ordering::Relaxed)
    }

    async fn side_parent(&self) -> SessionSnapshot {
        self.snapshot.lock().await.clone()
    }

    async fn ask_side(
        &self,
        id: String,
        question: String,
        earlier: Vec<(String, String)>,
    ) -> Result<String, String> {
        let _standing_model = self.turn_model.side_question()?;
        let mut request = json!({"subtype": "side_question", "question": question});
        if !earlier.is_empty() {
            request["history"] = earlier
                .into_iter()
                .map(|(question, response)| json!({"question": question, "response": response}))
                .collect();
        }
        let reply = self
            .call_control_as(id, request, ANSWER_WAIT)
            .await
            .map_err(|error| format!("Claude Code could not answer the side question: {error}"))?;
        answer(&reply)
    }

    async fn cancel_side(&self, id: String) {
        self.pending_controls.lock().await.remove(&id);
        let _ = self
            .write_json(&json!({"type": "control_cancel_request", "request_id": id}))
            .await;
    }
}

/// The answer, or Claude Code's note on why there is none.
fn answer(reply: &Value) -> Result<String, String> {
    let text = reply
        .get("response")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty());
    let synthetic = reply
        .get("synthetic")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    match text {
        Some(text) if !synthetic => Ok(text.to_owned()),
        Some(note) => Err(note.to_owned()),
        None => Err("Claude Code gave the side question no answer.".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Claude Code 2.1.283's answers, with a loopback model and without one.
    #[test]
    fn an_answer_or_claude_codes_note_on_why_there_is_none() {
        assert_eq!(
            answer(&json!({"response": "SIDE-ANSWER-1", "synthetic": false})),
            Ok("SIDE-ANSWER-1".to_owned())
        );
        assert_eq!(
            answer(
                &json!({"response": "(API error: No internet route — check your connection or VPN (ENETUNREACH))", "synthetic": true})
            ),
            Err(
                "(API error: No internet route — check your connection or VPN (ENETUNREACH))"
                    .to_owned()
            )
        );
        assert!(answer(&json!({"response": null, "synthetic": false})).is_err());
        assert!(answer(&json!({})).is_err());
    }
}
