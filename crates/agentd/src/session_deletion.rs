//! A saved conversation belongs to Synchord. Vendor cleanup cannot veto it.
use crate::ServerState;
use std::time::Duration;
use synchord_protocol::{DeleteSessionResponse, SessionId, SessionTransport};

// The desktop waits 15 seconds for session.delete. Starting an unavailable
// server alone can take longer than that; native cleanup is never the result.
const NATIVE_CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) async fn delete_saved(
    state: &ServerState,
    id: &SessionId,
    opening: &[SessionId],
) -> Result<DeleteSessionResponse, crate::persistence::DurableStoreError> {
    let mut store = state.durable_store.lock().await;
    let native = store.session(id).map(|s| {
        (
            s.agent,
            s.effective_transport(),
            s.native_session_id.clone(),
        )
    });
    let deleted = store.delete_session(id, opening)?;
    drop(store);
    let mut response = DeleteSessionResponse {
        deleted,
        retained: Vec::new(),
        warnings: Vec::new(),
    };
    if deleted && let Some((agent, transport, native_id)) = native {
        if transport == SessionTransport::AntigravityServer {
            let error = match tokio::time::timeout(NATIVE_CLEANUP_TIMEOUT, crate::antigravity_server::forget(&native_id)).await {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(error),
                Err(_) => Some("Antigravity server history cleanup timed out; an already submitted native deletion may still finish on the server".into()),
            };
            if let Some(error) = error {
                // The native-history API keeps its saved record on refusal.
                // This route has already deleted that local record.
                let error = error
                    .strip_suffix("; the saved record was retained")
                    .unwrap_or(&error);
                response.retained.push(
                    "Any remaining Antigravity server history and artifacts for this conversation"
                        .into(),
                );
                response.warnings.push(format!(
                    "Synchord's saved conversation was deleted; Antigravity server history cleanup could not be confirmed: {error}"
                ));
            }
        } else {
            let name = match agent {
                synchord_protocol::AgentKind::Codex => "Codex",
                synchord_protocol::AgentKind::Claude => "Claude Code",
                synchord_protocol::AgentKind::Antigravity => "Antigravity",
                synchord_protocol::AgentKind::Grok => "Grok Build",
                synchord_protocol::AgentKind::Muse => "Muse Code",
            };
            response.retained.push(format!(
                "Any {name} native history is managed separately and was not removed by this request"
            ));
        }
    }
    Ok(response)
}
