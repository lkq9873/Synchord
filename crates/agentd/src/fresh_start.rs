//! Conversations whose Agent conversation should start afresh before their
//! first turn.
//!
//! Grok Build builds a conversation's instructions and skills when it begins
//! the conversation, and keeps them when it is loaded again, so a folder
//! trusted after that counts only from a new one (1.0.46,
//! `acp_session/grok_trust.rs`). A conversation that has had no turn loses
//! nothing by starting again: the service restarts it in place on a new
//! native conversation (`restart_afresh`), as a mode its process fixes is
//! applied.
use std::sync::OnceLock;

use synchord_protocol::SessionId;
use tokio::sync::mpsc;

static REQUESTS: OnceLock<mpsc::UnboundedSender<SessionId>> = OnceLock::new();

/// Ask for `session` to start afresh; nothing happens without a service.
pub(crate) fn request(session: SessionId) {
    if let Some(requests) = REQUESTS.get() {
        let _ = requests.send(session);
    }
}

/// The requests, for the service to act on; `None` after the first call.
pub(crate) fn requests() -> Option<mpsc::UnboundedReceiver<SessionId>> {
    let (sender, receiver) = mpsc::unbounded_channel();
    REQUESTS.set(sender).ok().map(|()| receiver)
}
