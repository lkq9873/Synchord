//! Read-only discovery; mutations use the one Synchord-owned native writer.
use crate::{ServerState, antigravity_server::ServerSession};
use synchord_protocol::{
    ContinueNativeSessionParams, ImportNativeSessionResponse, NativeSessionIdentity, SessionId,
};

pub(in crate::native_history) async fn adopt(
    state: &ServerState,
    params: ContinueNativeSessionParams,
) -> Result<ImportNativeSessionResponse, String> {
    super::super::removal::validate_uuid(&params.identity)?;
    let _lifecycle = state.session_lifecycle.lock().await;
    let (root, existing) = {
        let store = state.durable_store.lock().await;
        (
            store.root().to_path_buf(),
            store
                .find_native(&params.identity)
                .map(|s| (s, false))
                .or_else(|| store.find_native_copy(&params.identity).map(|s| (s, true))),
        )
    };
    if let Some((session, copied_to_continue)) = existing {
        return Ok(ImportNativeSessionResponse {
            session,
            already_imported: true,
            copied_to_continue,
            source_newer: false,
        });
    }
    let read = super::read(&params.identity, super::desktop_location(state)).await?;
    if read.session.busy {
        return Err(
            "Finish this server conversation and its pending requests before adopting it".into(),
        );
    }
    let workspace = read
        .session
        .workspace_path
        .as_ref()
        .ok_or("This server conversation has no workspace")?;
    let session = SessionId::new();
    let adopted = ServerSession::adopt_history(workspace, &root, &session, &params).await?;
    let native_id = adopted.fork.native_session_id.clone();
    let result = state
        .durable_store
        .lock()
        .await
        .import_antigravity_copy(
            read.session,
            adopted.events,
            session,
            adopted.fork,
            adopted.options,
        )
        .map_err(|e| e.to_string());
    if result.is_err() && native_id != params.identity.native_session_id {
        ServerSession::discard_copy(&native_id).await;
    }
    result
}

pub(in crate::native_history) async fn delete_server_locked(
    state: &ServerState,
    identity: &NativeSessionIdentity,
    _lifecycle: &tokio::sync::MutexGuard<'_, ()>,
) -> Result<serde_json::Value, String> {
    super::super::removal::validate_uuid(identity)?;
    let launching = state.launching.lock().await;
    let store = state.durable_store.lock().await;
    if launching.keys().any(|id| {
        store.session(id).is_some_and(|s| {
            s.agent == identity.agent
                && s.effective_transport() == identity.transport
                && s.native_session_id == identity.native_session_id
        })
    }) {
        return Err(
            "This server conversation is opening in Synchord; close it before deleting".into(),
        );
    }
    drop(launching);
    if state.sessions.lock().await.values().any(|s| {
        s.agent().id == identity.agent && s.native_session_id() == identity.native_session_id
    }) {
        return Err("Close this Antigravity conversation in Synchord before deleting its server history; running turns cannot be deleted".into());
    }
    let owner = store.find_native(identity);
    let root = store.root().to_path_buf();
    drop(store);
    // Native preflight happens before publishing removal intent. No model call.
    ServerSession::check_history_removal(&identity.native_session_id).await?;
    if let Some(owner) = &owner {
        super::super::origin::mark_removed(&root, &owner.session_id).map_err(|e| e.to_string())?;
    }
    ServerSession::remove_history(&identity.native_session_id).await?;
    serde_json::to_value(synchord_protocol::DeleteNativeSessionResponse {
        success: true, operation: Some(synchord_protocol::NativeHistoryRemovalKind::Delete), reversible: Some(false),
        removed: vec!["Selected server conversation tree and artifacts; its verified private project when present".into()],
        retained: vec!["CLI/desktop history, independent forks, and Synchord's saved read-only record".into()],
        warnings: vec!["Antigravity can retain stale catalog summaries; rows with missing databases are omitted".into()],
    }).map_err(|e| e.to_string())
}
