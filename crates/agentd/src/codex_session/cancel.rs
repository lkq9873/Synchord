//! Codex can acknowledge turn/start before the executor installs that turn's
//! interrupt slot. Keep Stop attached to the requested identity through that
//! window; an older ID in an error is never a replacement cancel target.
use super::*;
use synchord_protocol::RpcTransportError;

pub(super) const STOP_DEADLINE: Duration = Duration::from_secs(10);
const START_RETRY: Duration = Duration::from_millis(25);

impl CodexSession {
    pub(super) async fn interrupt_starting_turn(&self, turn_id: &TurnId) -> Result<bool, String> {
        let mut target = None;
        loop {
            let active = self.current_turn.lock().await.clone();
            let Some(active) = active.filter(|t| &t.synchord_id == turn_id) else {
                return Ok(false);
            };
            let Some(native_id) = active.native_id else {
                // Stop can arrive from the TurnStarted event before the
                // native start response. Do not discard the user's request.
                sleep(START_RETRY).await;
                continue;
            };
            if let Some(target) = &target {
                if target != &native_id {
                    return Err("Codex changed the native identity of the turn being stopped; no other turn was interrupted.".to_owned());
                }
            } else {
                target = Some(native_id.clone());
            }
            match self
                .rpc
                .call(
                    "turn/interrupt",
                    json!({
                        "threadId": self.native_thread_id.as_ref(), "turnId": native_id
                    }),
                )
                .await
            {
                Ok(_) => {
                    // Completion can precede the interrupt response, and a
                    // goal can already have begun its next turn. Never
                    // withdraw that next turn's approvals or questions.
                    let active = self.current_turn.lock().await;
                    if active.as_ref().is_some_and(|t| &t.synchord_id == turn_id) {
                        self.inputs.cancel_all().await;
                        crate::session::cancel_pending_permissions(&self.pending_permissions).await;
                    }
                    return Ok(true);
                }
                Err(error) if interrupt_slot_not_ready(&error, &native_id) => {
                    // 0.164.0 reports either no slot, or the preceding slot.
                    // Retry exactly this thread and turn, with a deadline.
                    sleep(START_RETRY).await;
                }
                Err(error) => return Err(error.to_string()),
            }
        }
    }
}

fn interrupt_slot_not_ready(error: &RpcTransportError, native_id: &str) -> bool {
    matches!(error, RpcTransportError::Remote { code: -32600, message, .. }
        if message == "no active turn to interrupt"
            || message.starts_with(&format!("expected active turn id {native_id} but found ")))
}
