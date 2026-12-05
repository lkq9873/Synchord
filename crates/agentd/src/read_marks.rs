//! `session.markRead`: the window says the person has seen a
//! conversation -- in view in a window that has the focus, as it opens or as
//! a turn of it ends. A Codex conversation's thread is then marked read in
//! Codex's durable read state, which Codex Desktop draws from, so what was
//! read here does not wait there as unread (`codex_session::read_state`).
//! The other Agents keep no such state. No conversation is started, focused
//! or kept alive by it: one whose Agent is not running -- given up after its
//! idle minutes out of view, the usual way a result waits unread -- is marked
//! through a reader of its own, which ends with the mark.
use std::sync::Arc;

use synchord_protocol::{
    AgentKind, MarkSessionReadParams, MarkSessionReadResponse, RpcClient, RpcRequest,
    SessionTransport,
};

use crate::{ServerState, session::SessionHandle};

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    let params: MarkSessionReadParams = match serde_json::from_value(request.params) {
        Ok(params) => params,
        Err(error) => {
            client
                .respond_error(request.id, -32602, format!("invalid params: {error}"))
                .await?;
            return Ok(true);
        }
    };
    let handle = state.sessions.lock().await.get(&params.session_id).cloned();
    let marked = match handle {
        Some(SessionHandle::Codex(session)) => session.mark_read().await,
        Some(_) => Ok(false),
        None => match dormant_codex_thread(state, &params.session_id).await {
            Some(thread) => crate::native_history::mark_codex_thread_read(&thread).await,
            None => Ok(false),
        },
    };
    match marked {
        Ok(marked) => {
            client
                .respond_success(
                    request.id,
                    serde_json::to_value(MarkSessionReadResponse { marked })?,
                )
                .await?
        }
        Err(message) => client.respond_error(request.id, -32000, message).await?,
    }
    Ok(true)
}

/// The Codex thread of a saved native Codex conversation, if that is what the
/// conversation is.
async fn dormant_codex_thread(
    state: &ServerState,
    session_id: &synchord_protocol::SessionId,
) -> Option<String> {
    let store = state.durable_store.lock().await;
    let stored = store.session(session_id)?;
    (stored.agent == AgentKind::Codex
        && stored.effective_transport() == SessionTransport::Native
        && !stored.native_session_id.is_empty()
        && !stored.native_session_id.starts_with("desktop:"))
    .then(|| stored.native_session_id.clone())
}
