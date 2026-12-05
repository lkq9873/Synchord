//! Agent-neutral saved side identities, replay, and lifecycle admission.
use crate::{
    ServerState,
    event_journal::{EventJournal, ReplayPage},
    persistence::StoredSessionIdentity,
    session::SessionHandle,
    shared_host::{Hold, SharedHost},
};
use serde_json::{Value, json};
pub(crate) mod legacy;

use std::{collections::HashSet, sync::Arc, time::Duration};
use synchord_protocol::{
    AgentKind, DeleteSessionResponse, ListSavedSideConversationsResponse, RpcClient, SessionId,
    SessionSnapshot, SessionTransport, SideConversation, SideConversationRetention,
};

type Error = (i32, String);
fn failure(error: impl ToString) -> Error {
    (-32000, error.to_string())
}

/// A saved question remains beside its source; registration must not turn it
/// into an unrelated workspace writer that blocks the source's next prompt.
pub(crate) async fn same_family(state: &ServerState, left: &SessionId, right: &SessionId) -> bool {
    let store = state.durable_store.lock().await;
    let root = |id: &SessionId| {
        store
            .session(id)
            .and_then(|s| s.attached_to.as_ref())
            .map_or_else(|| id.clone(), |link| link.session_id.clone())
    };
    let (left, right) = (root(left), root(right));
    drop(store);
    left == right || state.teams.teammates(&left, &right)
}

/// None means an older temporary panel; a durable foreign id never falls back
/// to another parent's panel, even if that panel happens to be open.
pub(crate) async fn stored(
    state: &ServerState,
    parent: &SessionId,
    side: &SessionId,
) -> Result<Option<StoredSessionIdentity>, Error> {
    let store = state.durable_store.lock().await;
    let Some(side) = store.session(side).cloned() else {
        return Ok(None);
    };
    match &side.attached_to {
        Some(link) if link.session_id == *parent => Ok(Some(side)),
        _ => Err(failure(
            "The saved side conversation does not belong to this parent.",
        )),
    }
}

pub(crate) async fn view(
    state: &ServerState,
    parent: &SessionId,
    side: &SessionId,
    after: u64,
) -> Result<SideConversation, Error> {
    let record = stored(state, parent, side)
        .await?
        .ok_or_else(|| failure("Saved side not found."))?;
    let live = state.sessions.lock().await.get(side).cloned();
    // Resuming an adapter can start publishing events immediately. Read its
    // live snapshot and journal under the same gate as event delivery.
    match live {
        Some(SessionHandle::Codex(session)) => session.side_view(after).await.map_err(failure),
        Some(SessionHandle::AntigravityServer(session)) => {
            let (snapshot, page) = session.side_replay(after).await.map_err(failure)?;
            Ok(replay_view(parent, snapshot, page, after))
        }
        other => {
            let root = state.durable_store.lock().await.root().to_path_buf();
            let page = EventJournal::read_passive(&root, side, after).map_err(failure)?;
            let snapshot = if let Some(session) = other {
                session.snapshot().await
            } else {
                let replay = EventJournal::read_passive_all(&root, side).map_err(failure)?;
                crate::passive_sessions::recorded_view(&record, None, Some(replay)).0
            };
            Ok(replay_view(parent, snapshot, page, after))
        }
    }
}

pub(crate) fn replay_view(
    parent: &SessionId,
    snapshot: SessionSnapshot,
    page: ReplayPage,
    after: u64,
) -> SideConversation {
    // An empty incremental page can already be covered by the caller's
    // cursor, even if the last on-disk checkpoint was earlier.
    let through = page
        .events
        .last()
        .map_or(page.snapshot_seq, |event| event.seq)
        .max(after);
    SideConversation {
        parent_session_id: parent.clone(),
        events_omitted: page.compacted_prefix_omitted || page.has_more || through < snapshot.seq,
        snapshot,
        events: page.events,
        retention: Some(SideConversationRetention::Saved),
    }
}

/// Listing never resumes/focuses either identity. Local rows remain visible if
/// the vendor's catalog is unavailable, with a warning rather than fake zero.
pub(crate) async fn list(
    state: &ServerState,
    parent: &SessionId,
) -> Result<ListSavedSideConversationsResponse, Error> {
    let (mut sides, records) = {
        let store = state.durable_store.lock().await;
        if !store.contains_session(parent) {
            return Err(failure("Parent conversation not found."));
        }
        let sides = store.saved_sides(parent);
        let records = sides
            .iter()
            .filter_map(|s| store.session(&s.session_id).cloned())
            .collect::<Vec<_>>();
        (sides, records)
    };
    let mut warnings = Vec::new();
    match legacy::list(state, parent).await {
        Ok((legacy, notes)) => {
            sides.extend(legacy);
            warnings.extend(notes);
        }
        Err(reason) => warnings.push(format!(
            "Saved side transcripts could not be listed: {}. Their files were retained.",
            reason.1
        )),
    }
    let parents = records
        .iter()
        .filter(|s| {
            s.agent == AgentKind::Codex && s.effective_transport() == SessionTransport::Native
        })
        .filter_map(|s| s.attached_to.as_ref())
        .filter(|p| p.native_history)
        .map(|p| p.native_session_id.clone())
        .collect::<HashSet<_>>();
    if !parents.is_empty() {
        match SharedHost::acquire(crate::codex_session::host_spec()).await {
            Ok(hold) => {
                hold.launched();
                for native_parent in parents {
                    match attached_ids(&hold, &native_parent).await {
                        Ok(ids) => for record in &records {
                            if record.attached_to.as_ref().is_some_and(|p| p.native_history && p.native_session_id == native_parent)
                                && !ids.contains(&record.native_session_id) {
                                warnings.push(format!("Saved side {} is not in Codex's attached list; its local record is retained. Reopening may be unavailable.", record.session_id));
                            }
                        },
                        Err(reason) => warnings.push(format!("Codex attached history could not be verified: {reason}. Saved local sides remain listed.")),
                    }
                }
                hold.release().await;
            }
            Err(error) => warnings.push(format!("Codex attached history could not be read: {error}. Saved local sides remain listed.")),
        }
    }
    Ok(ListSavedSideConversationsResponse { sides, warnings })
}

async fn attached_ids(hold: &Arc<Hold>, parent: &str) -> Result<HashSet<String>, String> {
    let mut ids = HashSet::new();
    let mut cursors = HashSet::new();
    let mut cursor: Option<String> = None;
    for _ in 0..32 {
        let mut params = json!({"attachedToThreadId":parent, "limit":100, "useStateDbOnly":true});
        if let Some(cursor) = &cursor {
            params["cursor"] = json!(cursor);
        }
        let result = native_call(hold, "thread/list", params).await?;
        let rows = result
            .get("data")
            .and_then(Value::as_array)
            .filter(|v| v.len() <= 200)
            .ok_or("Codex returned an invalid attached thread list")?;
        for row in rows {
            let id = row
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty() && id.len() <= 1024)
                .ok_or("Codex attached list omitted a thread id")?;
            if row.get("attachedToThreadId").and_then(Value::as_str) != Some(parent) {
                return Err("Codex attached list contained a different parent".into());
            }
            if !ids.insert(id.to_owned()) {
                return Err("Codex attached list repeated a thread".into());
            }
        }
        cursor = match result.get("nextCursor") {
            Some(Value::Null) => return Ok(ids),
            Some(Value::String(value))
                if !value.is_empty() && value.len() <= 4096 && cursors.insert(value.clone()) =>
            {
                Some(value.clone())
            }
            _ => return Err("Codex returned an invalid attached-list cursor".into()),
        };
    }
    Err("Codex attached list exceeded its pagination limit".into())
}

async fn native_call(hold: &Arc<Hold>, method: &str, params: Value) -> Result<Value, String> {
    tokio::time::timeout(
        Duration::from_secs(30),
        hold.host().rpc.call(method, params),
    )
    .await
    .map_err(|_| format!("Codex {method} timed out; inspect history before retrying"))?
    .map_err(|error| error.to_string())
}

/// Called under lifecycle, both for ordinary opens and explicit side reopen.
pub(crate) async fn open_refusal(
    state: &ServerState,
    record: &StoredSessionIdentity,
) -> Option<String> {
    let link = record.attached_to.as_ref()?;
    if !link.native_history {
        return Some("This Agent kept a local side transcript only; native continuation is not provided. Read its saved history instead.".into());
    }
    let others = state
        .durable_store
        .lock()
        .await
        .saved_sides(&link.session_id);
    let sessions = state.sessions.lock().await.clone();
    let launching = state.launching.lock().await.clone();
    for other in others {
        if other.session_id == record.session_id {
            continue;
        }
        if launching.contains_key(&other.session_id) {
            return Some(
                "Another saved side of this parent is opening; wait for it and close it first."
                    .into(),
            );
        }
        if let Some(session) = sessions.get(&other.session_id)
            && crate::runtime_is_live(&session.snapshot().await.runtime)
        {
            return Some("Close the current side before reopening another saved side.".into());
        }
    }
    if let Some(SessionHandle::Codex(parent)) = sessions.get(&link.session_id)
        && parent.has_side().await
        && parent.side_session(&record.session_id).await.is_err()
    {
        return Some("Close the current side before reopening another saved side.".into());
    }
    None
}

/// Caller releases lifecycle: the normal open path owns its own admission gate.
pub(crate) async fn reopen(
    state: &Arc<ServerState>,
    client: &RpcClient,
    parent: &SessionId,
    side: &SessionId,
) -> Result<SideConversation, Error> {
    if stored(state, parent, side).await?.is_none() {
        return legacy::reopen(state, client, parent, side).await;
    }
    crate::session_open::open(
        state,
        client,
        synchord_protocol::OpenSessionParams {
            session_id: side.clone(),
            allow_replacement: false,
            defer_start: false,
        },
        true,
    )
    .await?;
    let _lifecycle = state.session_lifecycle.lock().await;
    let sessions = state.sessions.lock().await.clone();
    if let (Some(SessionHandle::Codex(parent)), Some(SessionHandle::Codex(child))) =
        (sessions.get(parent), sessions.get(side))
    {
        parent
            .adopt_saved_side(child.clone())
            .await
            .map_err(failure)?;
    }
    view(state, parent, side, 0).await
}

/// Caller holds lifecycle. A close unloads the side, retaining both records.
pub(crate) async fn close(state: &ServerState, side: &SessionId) -> bool {
    crate::conversation_titles::stop(side);
    crate::close_session_terminals(state, side).await;
    let session = state.sessions.lock().await.remove(side);
    if let Some(session) = session {
        if let SessionHandle::AntigravityServer(s) = &session
            && !s.snapshot().await.turns.is_empty()
        {
            let _ = tokio::time::timeout(Duration::from_secs(5), s.read_context()).await;
        }
        session.close_and_wait().await;
        true
    } else {
        false
    }
}

/// The canonical hold is acquired BEFORE closing the child so the recorder is
/// released by its original app-server. Failure never discards its local row.
/// Parents with children are refused whole; callers must delete children first.
pub(crate) async fn delete(
    state: &ServerState,
    side: &SessionId,
) -> Result<DeleteSessionResponse, Error> {
    let record = state
        .durable_store
        .lock()
        .await
        .session(side)
        .cloned()
        .ok_or_else(|| failure("Saved side not found."))?;
    let link = record
        .attached_to
        .as_ref()
        .ok_or_else(|| failure("This conversation is not a saved side."))?;
    if state.launching.lock().await.contains_key(side) {
        return Err(failure(
            "This side is opening; wait and close it before deleting.",
        ));
    }
    if let Some(reason) = state.durable_store.lock().await.attached_refusal(side) {
        return Err(failure(reason));
    }
    if link.native_history {
        match (record.agent, record.effective_transport()) {
            (AgentKind::Codex, SessionTransport::Native) => {
                delete_codex_side(state, side, &record.native_session_id).await?;
            }
            (AgentKind::Antigravity, SessionTransport::AntigravityServer) => {
                delete_antigravity_side(state, side, &record.native_session_id).await?;
            }
            _ => {
                return Err(failure(
                    "Safe native deletion of this Agent's saved side is not provided yet; its local record was retained.",
                ));
            }
        }
    } else {
        close(state, side).await;
    }
    let opening = state
        .launching
        .lock()
        .await
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    let deleted = state
        .durable_store
        .lock()
        .await
        .delete_session(side, &opening)
        .map_err(failure)?;
    Ok(DeleteSessionResponse {
        deleted,
        retained: Vec::new(),
        warnings: Vec::new(),
    })
}

async fn delete_codex_side(
    state: &ServerState,
    side: &SessionId,
    native_id: &str,
) -> Result<(), Error> {
    let hold = SharedHost::acquire(crate::codex_session::host_spec())
        .await
        .map_err(failure)?;
    hold.launched();
    close(state, side).await;
    let result = async {
        if hold.host().holds_thread(native_id) {
            return Err(
                "The native side is held by another conversation; it was not deleted.".to_owned(),
            );
        }
        hold.host().root(native_id);
        let result = tokio::time::timeout(
            Duration::from_secs(30),
            hold.host()
                .rpc
                .call("thread/delete", json!({"threadId": native_id})),
        )
        .await
        .map_err(|_| "Codex side deletion timed out; its saved record was retained.".to_owned())?;
        let result = match result {
            Ok(result) => result,
            // An earlier confirmed delete can precede a local write error,
            // or the person may already have deleted native history. Only
            // this exact native identity's explicit absence permits retry.
            Err(synchord_protocol::RpcTransportError::Remote {
                code: -32600,
                message,
                ..
            }) if message == format!("thread not found: {native_id}") => json!({}),
            Err(error) => return Err(error.to_string()),
        };
        if !result.is_object() {
            return Err(
                "Codex did not confirm side deletion; its saved record was retained.".into(),
            );
        }
        Ok(())
    }
    .await;
    hold.release().await;
    result.map_err(|reason| {
        failure(format!(
            "Codex side history was not confirmed deleted; its saved record was retained. Close any native client holding this side and retry. Native reason: {reason}"
        ))
    })
}

async fn delete_antigravity_side(
    state: &ServerState,
    side: &SessionId,
    native_id: &str,
) -> Result<(), Error> {
    let held_elsewhere = {
        let launching = state.launching.lock().await;
        let store = state.durable_store.lock().await;
        launching.keys().any(|id| {
            id != side
                && store.session(id).is_some_and(|s| {
                    s.agent == AgentKind::Antigravity
                        && s.effective_transport() == SessionTransport::AntigravityServer
                        && s.native_session_id == native_id
                })
        })
    } || state.sessions.lock().await.iter().any(|(id, session)| {
        id != side
            && session.agent().id == AgentKind::Antigravity
            && session.transport() == SessionTransport::AntigravityServer
            && session.native_session_id() == native_id
    });
    if held_elsewhere {
        return Err(failure(
            "Antigravity side history was not deleted because another live Synchord conversation still holds its native session; its saved record was retained.",
        ));
    }
    close(state, side).await;
    crate::antigravity_server::delete_side_history(native_id)
        .await
        .map_err(|reason| {
            failure(format!(
                "Antigravity side history was not confirmed deleted; its saved record was retained. Native reason: {reason}"
            ))
        })
}
