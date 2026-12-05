//! Grok Build's `/btw` as a side conversation (C9), kept by
//! `side_questions`.
//!
//! `_x.ai/btw {sessionId, question}` asks one question over the session's
//! conversation so far and answers `{result: {answer}}` (1.0.41, loopback
//! models endpoint). Grok keeps the exchange out of the
//! conversation and runs none of the client's tools for it (its hosted search
//! still runs), and it remembers nothing from one question to the next: each
//! later question carries the exchanges before it in its text. Grok cannot
//! be told to stop answering; the side stops waiting instead.

use std::time::Duration;

use serde_json::{Value, json};
use synchord_protocol::{RpcClient, SessionSnapshot};
use tokio::time::timeout;

use super::{AcpSession, Ordering};
use crate::side_questions::{SideAsker, SideQuestions};
use crate::tool_text::truncate_line;

/// The earlier exchanges each question carries, newest first, at most.
const CARRIED_BYTES: usize = 24 * 1024;
const CARRIED_ANSWER_BYTES: usize = 4 * 1024;
/// A side question is one model call with Grok's own retries.
const ANSWER_WAIT: Duration = Duration::from_secs(10 * 60);

/// What Grok is asked: the question, after the exchanges it follows.
pub(super) fn btw_question(earlier: &[(String, String)], question: &str) -> String {
    let mut carried = Vec::new();
    let mut budget = CARRIED_BYTES;
    for (asked, answer) in earlier.iter().rev() {
        let exchange = format!(
            "Q: {}\nA: {}\n",
            asked.trim(),
            truncate_line(answer.trim(), CARRIED_ANSWER_BYTES)
        );
        if exchange.len() > budget {
            break;
        }
        budget -= exchange.len();
        carried.push(exchange);
    }
    if carried.is_empty() {
        return question.trim().to_owned();
    }
    carried.reverse();
    format!(
        "Earlier in this side conversation:\n\n{}\nNow: {}",
        carried.join("\n"),
        question.trim()
    )
}

impl SideAsker for AcpSession {
    fn side_questions(&self) -> &SideQuestions {
        &self.grok_side
    }

    fn side_desktop(&self) -> &RpcClient {
        &self.desktop
    }

    fn side_store_root(&self) -> &std::path::Path {
        self.event_journal.root()
    }

    fn side_agent(&self) -> &'static str {
        "grok"
    }

    fn side_live(&self) -> bool {
        !self.closing.load(Ordering::Relaxed) && self.hold.host().running()
    }

    async fn side_parent(&self) -> SessionSnapshot {
        self.snapshot().await
    }

    async fn ask_side(
        &self,
        _id: String,
        question: String,
        earlier: Vec<(String, String)>,
    ) -> Result<String, String> {
        if self.history_deleted.load(Ordering::SeqCst) {
            return Err(super::HISTORY_DELETED.to_owned());
        }
        let _standing_model = self.turn_model.side_question()?;
        let reply = timeout(
            ANSWER_WAIT,
            self.acp.call(
                "_x.ai/btw",
                json!({
                    "sessionId": self.acp_session_id.as_ref(),
                    "question": btw_question(&earlier, &question),
                }),
            ),
        )
        .await
        .map_err(|_| "Grok Build did not answer the side question in time.".to_owned())?
        .map_err(|error| format!("Grok Build could not answer the side question: {error}"))?;
        reply
            .pointer("/result/answer")
            .or_else(|| reply.get("answer"))
            .and_then(Value::as_str)
            .filter(|answer| !answer.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| "Grok Build gave the side question no answer.".to_owned())
    }

    async fn cancel_side(&self, _id: String) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follow_ups_carry_the_exchanges_before_them() {
        assert_eq!(btw_question(&[], " What is X? "), "What is X?");
        let earlier = vec![
            ("What is X?".to_owned(), "X is a parser.".to_owned()),
            ("Where?".to_owned(), "In src/x.rs.".to_owned()),
        ];
        assert_eq!(
            btw_question(&earlier, "And its tests?"),
            "Earlier in this side conversation:\n\nQ: What is X?\nA: X is a parser.\n\nQ: Where?\nA: In src/x.rs.\n\nNow: And its tests?"
        );
        // The newest exchanges are kept when they do not all fit.
        let long = vec![
            ("old".to_owned(), "a".repeat(CARRIED_ANSWER_BYTES)),
            ("older".to_owned(), "b".repeat(CARRIED_ANSWER_BYTES)),
        ];
        let many: Vec<(String, String)> = (0..10).flat_map(|_| long.clone()).collect();
        let asked = btw_question(&many, "now?");
        assert!(asked.len() <= CARRIED_BYTES + 200, "{}", asked.len());
        assert!(asked.contains("Q: older"));
        assert!(asked.ends_with("Now: now?"));
    }
}
