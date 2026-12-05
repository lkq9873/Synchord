//! Codex's durable read state (0.163.0, experimental): a thread's first
//! unread completed result and an opaque revision, kept on disk where Codex
//! Desktop reads it too. Measured on 2026-10-21 in the acceptance home: a
//! finished turn leaves its thread unread at that turn; a mark made through
//! one app-server is read at once through another, which is not told of it;
//! a mark against a revision Codex has moved past is refused (`-32600`,
//! `readStateConflict`, with the current state).
use super::*;
use synchord_protocol::RpcTransportError;

/// How long each of the two calls may take before the mark is given up.
const READ_STATE_TIMEOUT: Duration = Duration::from_secs(5);

impl CodexSession {
    /// Marks this conversation's thread read (`mark_thread_read`), unless the
    /// conversation is closing.
    pub(crate) async fn mark_read(&self) -> Result<bool, String> {
        if self.closing.load(Ordering::Relaxed) {
            return Ok(false);
        }
        mark_thread_read(&self.rpc, &self.native_thread_id).await
    }
}

/// Marks a thread read where Codex holds it unread, against the revision just
/// read, and says whether a mark was made. A thread without a durable read
/// state (an older Codex, an ineligible thread) has none to mark; one that
/// changed between the read and the mark keeps Codex's state, since Codex asks
/// for a fresh look rather than a retry ("conflicts require a fresh user
/// action").
pub(crate) async fn mark_thread_read(rpc: &RpcClient, thread_id: &str) -> Result<bool, String> {
    let read = timeout(
        READ_STATE_TIMEOUT,
        rpc.call(
            "thread/read",
            json!({"threadId": thread_id, "includeTurns": false}),
        ),
    )
    .await
    .map_err(|_| "Codex did not answer the read state in time.".to_owned())?
    .map_err(|error| error.to_string())?;
    let Some(state) = read.get("readState").filter(|state| state.is_object()) else {
        return Ok(false);
    };
    let Some(revision) = state["revision"].as_str() else {
        return Ok(false);
    };
    if state["firstUnread"].is_null() {
        return Ok(false);
    }
    match timeout(
        READ_STATE_TIMEOUT,
        rpc.call(
            "thread/readState/update",
            json!({
                "threadId": thread_id,
                "expectedRevision": revision,
                "operation": {"type": "read"},
            }),
        ),
    )
    .await
    {
        Ok(Ok(_)) => Ok(true),
        Ok(Err(RpcTransportError::Remote {
            data: Some(data), ..
        })) if data["reason"] == "readStateConflict" => Ok(false),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err("Codex did not answer the read mark in time.".into()),
    }
}
