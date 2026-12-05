use serde_json::Value;
use std::{sync::Arc, time::Duration};
use synchord_protocol::{
    AgentKind, ContinueNativeSessionParams, DeleteNativeSessionParams, ImportNativeSessionParams,
    ImportNativeSessionResponse, ReadNativeSessionParams, RpcClient, RpcRequest,
};

use crate::ServerState;

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    // A mutation must finish its rollback even when a client stops waiting.
    // Native calls themselves have bounded timeouts.
    if matches!(
        request.method.as_str(),
        "nativeHistory.continue" | "nativeHistory.delete" | "nativeHistory.deleteMany"
    ) {
        let result = dispatch(state, &request.method, request.params).await;
        match result {
            Ok(value) => client.respond_success(request.id, value).await?,
            Err(error) => client.respond_error(request.id, -32030, error).await?,
        }
        return Ok(true);
    }
    let result = tokio::time::timeout(
        Duration::from_secs(60),
        dispatch(state, &request.method, request.params),
    )
    .await;
    match result {
        Ok(Ok(value)) => client.respond_success(request.id, value).await?,
        Ok(Err(error)) => client.respond_error(request.id, -32030, error).await?,
        Err(_) => {
            let message = "Native history reading timed out; the conversation was not opened";
            client.respond_error(request.id, -32030, message).await?
        }
    }
    Ok(true)
}

async fn dispatch(state: &ServerState, method: &str, params: Value) -> Result<Value, String> {
    let _permit = state
        .history_access
        .acquire()
        .await
        .map_err(|error| error.to_string())?;
    match method {
        "nativeHistory.continue" => {
            let params: ContinueNativeSessionParams = serde_json::from_value(params)
                .map_err(|error| format!("Invalid history parameters: {error}"))?;
            super::validate_identity(&params.identity)?;
            if super::codex_desktop::is_desktop(&params.identity) {
                return serde_json::to_value(
                    super::codex_desktop::continue_history(state, params).await?,
                )
                .map_err(|e| e.to_string());
            }
            if super::claude::is_desktop(&params.identity) {
                return serde_json::to_value(super::claude::continue_history(state, params).await?)
                    .map_err(|e| e.to_string());
            }
            if params.identity.agent != AgentKind::Antigravity {
                return Err("Use nativeHistory.import to continue this Agent's history".into());
            }
            serde_json::to_value(super::antigravity::continue_history(state, params).await?)
                .map_err(|error| error.to_string())
        }
        "nativeHistory.list" => {
            let params: synchord_protocol::ListNativeSessionsParams =
                serde_json::from_value(params)
                    .map_err(|error| format!("Invalid history parameters: {error}"))?;
            let mut result = if params.agent == AgentKind::Codex {
                super::codex_desktop::list(state, params).await?
            } else {
                super::list(state, params).await?
            };
            let store = state.durable_store.lock().await;
            // A session a conversation left as it went back is that
            // conversation's, which its own row stands for.
            result
                .sessions
                .retain(|summary| store.rewound(&summary.identity).is_none());
            for summary in &mut result.sessions {
                summary.imported_session_id = store
                    .find_native_copy(&summary.identity)
                    .or_else(|| store.find_native(&summary.identity))
                    .map(|session| session.session_id);
            }
            serde_json::to_value(result).map_err(|error| error.to_string())
        }
        "nativeHistory.read" => {
            let params: ReadNativeSessionParams = serde_json::from_value(params)
                .map_err(|error| format!("Invalid history parameters: {error}"))?;
            let mut result = if super::codex_desktop::is_desktop(&params.identity) {
                super::codex_desktop::read(state, &params.identity).await?
            } else {
                super::read(state, &params.identity).await?
            };
            let store = state.durable_store.lock().await;
            result.session.imported_session_id = store
                .find_native_copy(&params.identity)
                .or_else(|| store.find_native(&params.identity))
                .map(|session| session.session_id);
            serde_json::to_value(result).map_err(|error| error.to_string())
        }
        "nativeHistory.import" => {
            let params: ImportNativeSessionParams = serde_json::from_value(params)
                .map_err(|error| format!("Invalid history parameters: {error}"))?;
            super::validate_identity(&params.identity)?;
            if super::codex_desktop::is_desktop(&params.identity) {
                return Err("Use nativeHistory.continue with a host-mapped workspacePath to copy Codex desktop history".into());
            }
            if super::claude::is_desktop(&params.identity) {
                return Err("Use nativeHistory.continue with a host-mapped workspacePath to copy Claude Code desktop history".into());
            }
            if params.identity.agent == AgentKind::Antigravity
                && params.identity.transport
                    == synchord_protocol::SessionTransport::AntigravityServer
            {
                return serde_json::to_value(
                    super::antigravity::adopt(
                        state,
                        ContinueNativeSessionParams {
                            identity: params.identity,
                            model: None,
                            reasoning_effort: None,
                            permission_mode: None,
                            workspace_path: None,
                            copy_again: false,
                        },
                    )
                    .await?,
                )
                .map_err(|error| error.to_string());
            }
            let offer = super::offer(params.identity.agent);
            if !offer.resume && !offer.import_read_only {
                return Err("Importing this Agent's CLI history is not available".into());
            }
            // A conversation copied to continue it opens as that copy, the
            // one History names for it, and says whether its original has
            // gone on since; it used to save a read-only one beside it.
            if params.identity.agent == AgentKind::Antigravity
                && state
                    .durable_store
                    .lock()
                    .await
                    .find_native_copy(&params.identity)
                    .is_some()
            {
                return serde_json::to_value(
                    super::antigravity::continue_history(
                        state,
                        ContinueNativeSessionParams {
                            identity: params.identity,
                            model: None,
                            reasoning_effort: None,
                            permission_mode: None,
                            workspace_path: params.workspace_path,
                            copy_again: false,
                        },
                    )
                    .await?,
                )
                .map_err(|error| error.to_string());
            }
            if let Some(session) = state
                .durable_store
                .lock()
                .await
                .find_native(&params.identity)
            {
                return serde_json::to_value(ImportNativeSessionResponse {
                    session,
                    already_imported: true,
                    copied_to_continue: false,
                    source_newer: false,
                })
                .map_err(|error| error.to_string());
            }
            // Re-read on explicit import. A stale catalog is not enough to
            // choose a workspace or acquire someone else's pending request.
            if params.identity.agent == AgentKind::Antigravity {
                let mut read = super::antigravity::read(
                    &params.identity,
                    super::antigravity::desktop_location(state),
                )
                .await?;
                if params.identity.native_session_id.starts_with("desktop:")
                    && let Some(workspace) = params.workspace_path
                {
                    read.session.workspace_path = Some(workspace);
                }
                let _lifecycle = state.session_lifecycle.lock().await;
                let mut store = state.durable_store.lock().await;
                let result = if read.history_complete || read.truncated {
                    store.import_native(read)
                } else {
                    // Save the original retired identity when the transcript
                    // cannot be decoded. Never fabricate a partial journal.
                    store.register_antigravity_history(read.session)
                }
                .map_err(|error| error.to_string())?;
                return serde_json::to_value(result).map_err(|error| error.to_string());
            }
            #[cfg(windows)]
            if params.identity.agent == AgentKind::Grok {
                super::grok::ensure_unheld(&params.identity.native_session_id).await?;
            }
            let read = super::read(state, &params.identity).await?;
            let _lifecycle = state.session_lifecycle.lock().await;
            let result = state
                .durable_store
                .lock()
                .await
                .import_native(read)
                .map_err(|error| error.to_string())?;
            serde_json::to_value(result).map_err(|error| error.to_string())
        }
        "nativeHistory.delete" => {
            let params: DeleteNativeSessionParams = serde_json::from_value(params)
                .map_err(|error| format!("Invalid history parameters: {error}"))?;
            super::removal::delete(state, params).await
        }
        "nativeHistory.deleteMany" => {
            let params: synchord_protocol::DeleteNativeSessionsParams =
                serde_json::from_value(params)
                    .map_err(|error| format!("Invalid history parameters: {error}"))?;
            serde_json::to_value(super::removal::delete_many(state, params).await?)
                .map_err(|error| error.to_string())
        }
        _ => Err("Unknown native history operation".into()),
    }
}
