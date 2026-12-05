//! A message for Grok Build while its turn runs: `_x.ai/interject {sessionId,
//! text, interjectionId}`, which Grok answers `{result: {status: "queued"}}`
//! (1.0.46, measured 2026-10-05 with a loopback model,
//! a local measurement). Grok advertises
//! no steering capability, and its `x.ai/queue/*` methods stay its pager's,
//! but this one is served on `agent stdio`.
//!
//! Grok holds the message for the next safe point of the running turn --
//! after a tool batch, before a model call, before the turn returns -- and
//! the model reads it there as "The user sent a message while you were
//! working:", within the same prompt. One that arrives after the turn's last
//! such point is not lost: Grok runs it as a prompt of its own once the turn
//! ends, `interject-fallback-<id>`, which reaches Synchord as a turn Grok
//! began (`grok_queue_changed`), with a notice saying why. Stopping the turn
//! drops a message still held, as stopping should. Grok echoes each message
//! in `_x.ai/session/interjection`; the steer Synchord records is that echo.

use serde_json::{Value, json};
use synchord_protocol::{SessionEventKind, TurnId};

use super::AcpSession;

/// The prompt id Grok gives a message that missed its turn.
pub(super) const FALLBACK_PREFIX: &str = "interject-fallback-";
/// Said in the turn Grok runs for such a message.
pub(super) const LATE: &str = "Your message reached Grok Build as its turn ended, so Grok Build answers it in a turn of its own.";

impl AcpSession {
    /// `prompt` into Grok's running turn; the caller has checked the turn is
    /// the one running.
    pub(super) async fn interject_grok(
        &self,
        turn_id: &TurnId,
        display_prompt: String,
        prompt: String,
        attachments: Vec<synchord_protocol::AttachmentSummary>,
    ) -> Result<bool, String> {
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            self.acp.call(
                "_x.ai/interject",
                json!({
                    "sessionId": self.acp_session_id.as_ref(),
                    "text": prompt,
                    "interjectionId": uuid::Uuid::new_v4().to_string(),
                }),
            ),
        )
        .await
        .map_err(|_| "Grok Build did not take the message in time.".to_owned())?
        .map_err(|error| format!("Grok Build could not take the message: {error}"))?;
        let status = response
            .pointer("/result/status")
            .or_else(|| response.get("status"))
            .and_then(Value::as_str);
        if status != Some("queued") {
            return Err(format!(
                "Grok Build did not take the message ({}).",
                status.unwrap_or("no status")
            ));
        }
        self.emit(
            Some(turn_id.clone()),
            SessionEventKind::TurnSteered {
                attachments,
                prompt: display_prompt,
                skill: None,
                mentions: Vec::new(),
            },
        )
        .await;
        Ok(true)
    }
}
