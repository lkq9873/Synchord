//! Bridge the existing Claude Code / Grok Build / Muse Code transcript store
//! into the same side listing and explicit lifecycle, without fake native ids.
use super::*;
use crate::side_store::SideRecord;

pub(crate) async fn find(
    state: &ServerState,
    parent: &SessionId,
    side: &SessionId,
) -> Result<Option<SideRecord>, Error> {
    let store = state.durable_store.lock().await;
    let Some(source) = store.session(parent) else {
        return Err(failure("Parent conversation not found."));
    };
    let record = crate::side_store::find(store.root(), parent, side).map_err(failure)?;
    if let Some(record) = &record
        && serde_json::to_value(source.agent)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .as_deref()
            != Some(record.agent.as_str())
    {
        return Err(failure(
            "Saved side belongs to a different Agent; its history was retained.",
        ));
    }
    Ok(record)
}

pub(crate) async fn list(
    state: &ServerState,
    parent: &SessionId,
) -> Result<(Vec<synchord_protocol::DurableSession>, Vec<String>), Error> {
    let store = state.durable_store.lock().await;
    let source = store
        .session(parent)
        .ok_or_else(|| failure("Parent conversation not found."))?;
    let base = store.durable_session(source);
    let records = crate::side_store::saved(store.root(), parent).map_err(failure)?;
    let mut rows = Vec::new();
    let mut warnings = Vec::new();
    for record in records {
        if serde_json::to_value(source.agent)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .as_deref()
            != Some(record.agent.as_str())
        {
            warnings.push(format!(
                "Saved side {} belongs to a different Agent; its record was retained.",
                record.side_session_id
            ));
            continue;
        }
        let mut row = base.clone();
        row.session_id = record.side_session_id.clone();
        row.attached_to_session_id = Some(parent.clone());
        row.workspace_root = record.snapshot.workspace_root.clone();
        row.workspace_path = record.snapshot.workspace_path.clone();
        row.native_origin = None;
        row.team_lead = None;
        row.queued_prompts.clear();
        row.favorite = false;
        row.archived = false;
        row.title = record
            .exchanges
            .first()
            .map(|(q, _)| q.chars().take(96).collect())
            .or_else(|| {
                record.events.iter().find_map(|e| {
                    if let synchord_protocol::SessionEventKind::TurnStarted { prompt, .. } =
                        &e.event
                    {
                        Some(prompt.chars().take(96).collect())
                    } else {
                        None
                    }
                })
            })
            .unwrap_or_default();
        row.title_source = None;
        row.created_at_unix_ms = record.created_at_unix_ms.unwrap_or(0);
        row.updated_at_unix_ms = record.updated_at_unix_ms.unwrap_or(0);
        if record.created_at_unix_ms.is_none() {
            warnings.push(format!(
                "Saved side {} predates saved-side timestamps; its time is unavailable.",
                record.side_session_id
            ));
        }
        rows.push(row);
    }
    Ok((rows, warnings))
}

pub(crate) async fn is_current(state: &ServerState, parent: &SessionId, side: &SessionId) -> bool {
    let store = state.durable_store.lock().await;
    crate::side_store::load(store.root(), parent).is_some_and(|r| r.side_session_id == *side)
}

pub(crate) async fn reopen(
    state: &Arc<ServerState>,
    client: &RpcClient,
    parent: &SessionId,
    side: &SessionId,
) -> Result<SideConversation, Error> {
    {
        let _lifecycle = state.session_lifecycle.lock().await;
        find(state, parent, side)
            .await?
            .ok_or_else(|| failure("Saved side not found; a temporary side cannot be reopened."))?;
        let store = state.durable_store.lock().await;
        crate::side_store::select(store.root(), parent, side).map_err(failure)?;
    }
    // These Agents answer through the source. This explicit reopen restores it
    // with its recorded native identity; read/current/list never take this path.
    let opened = crate::session_open::open(
        state,
        client,
        synchord_protocol::OpenSessionParams {
            session_id: parent.clone(),
            allow_replacement: false,
            defer_start: false,
        },
        true,
    )
    .await?;
    if let Some(reason) = opened.unavailable_reason {
        return Err(failure(reason));
    }
    let _lifecycle = state.session_lifecycle.lock().await;
    let source = state
        .sessions
        .lock()
        .await
        .get(parent)
        .cloned()
        .ok_or_else(|| {
            failure("The parent closed while reopening its saved side; retry after inspecting it.")
        })?;
    let current = match source {
        SessionHandle::Claude(s) => crate::side_questions::current(&s).await,
        SessionHandle::Acp(s) => crate::side_questions::current(&s).await,
        SessionHandle::MuseMsp(s) => {
            let current = s.current_side().await.map_err(failure)?;
            // Muse's side is a native session of its own: resumed now, and
            // one Muse no longer has is put back as it was (listed, not
            // open) and said, never replaced by a new native side.
            if current.is_some()
                && let Err(gone) = s.resume_saved_side().await
            {
                let _ = s.unload_saved_side(side).await;
                let store = state.durable_store.lock().await;
                let _ = crate::side_store::remove(store.root(), parent);
                return Err(failure(gone));
            }
            current
        }
        _ => {
            return Err(failure(
                "This Agent does not provide restoration of this saved transcript.",
            ));
        }
    }
    .ok_or_else(|| {
        failure("The Agent could not restore the saved side; its transcript was retained.")
    })?;
    if current.snapshot.session_id != *side {
        return Err(failure(
            "The Agent restored a different side; the requested record was retained.",
        ));
    }
    Ok(current)
}

pub(crate) async fn close(
    state: &ServerState,
    parent: &SessionId,
    side: &SessionId,
) -> Result<bool, Error> {
    if !is_current(state, parent, side).await {
        return Ok(false);
    }
    let record = find(state, parent, side)
        .await?
        .ok_or_else(|| failure("Saved side not found."))?;
    {
        let store = state.durable_store.lock().await;
        crate::side_store::save(store.root(), &record).map_err(failure)?;
    }
    let source = state.sessions.lock().await.get(parent).cloned();
    match source {
        Some(SessionHandle::Claude(s)) => crate::side_questions::end(&s).await,
        Some(SessionHandle::Acp(s)) => crate::side_questions::end(&s).await,
        Some(SessionHandle::MuseMsp(s)) => {
            s.unload_saved_side(side).await.map_err(failure)?;
        }
        _ => {}
    }
    {
        let store = state.durable_store.lock().await;
        crate::side_store::remove(store.root(), parent).map_err(failure)?;
    }
    let closed = true;
    Ok(closed)
}

pub(crate) async fn delete(
    state: &ServerState,
    parent: &SessionId,
    side: &SessionId,
) -> Result<DeleteSessionResponse, Error> {
    let record = find(state, parent, side)
        .await?
        .ok_or_else(|| failure("Saved side not found."))?;
    close(state, parent, side).await?;
    let deleted = {
        let store = state.durable_store.lock().await;
        crate::side_store::remove_side(store.root(), parent, side).map_err(failure)?
    };
    Ok(DeleteSessionResponse {
        deleted,
        retained: if record.native_id.is_some() {
            vec!["Any Agent-native side history is managed separately; this request removed Synchord's saved side transcript.".into()]
        } else {
            Vec::new()
        },
        warnings: Vec::new(),
    })
}

pub(crate) async fn parent_of(
    state: &ServerState,
    side: &SessionId,
) -> Result<Option<SessionId>, Error> {
    let store = state.durable_store.lock().await;
    for parent in store.snapshot().sessions {
        if crate::side_store::find(store.root(), &parent.session_id, side)
            .map_err(failure)?
            .is_some()
        {
            return Ok(Some(parent.session_id));
        }
    }
    Ok(None)
}

/// Existing live adapters predate retention reports. Confirm their local file
/// rather than inferring saved history from the Agent's brand name.
pub(crate) async fn decorate(state: &ServerState, mut value: Value) -> Result<Value, Error> {
    let Some(raw) = value.get_mut("side") else {
        return Ok(value);
    };
    let Ok(mut side) = serde_json::from_value::<SideConversation>(raw.clone()) else {
        return Ok(value);
    };
    if side.retention.is_none() {
        let record = find(state, &side.parent_session_id, &side.snapshot.session_id).await;
        side.retention=Some(match record {
            Ok(Some(record)) if record.snapshot.seq >= side.snapshot.seq || side.snapshot.runtime == synchord_protocol::SessionRuntimeState::Running =>SideConversationRetention::Saved,
            Ok(Some(_))=>SideConversationRetention::Temporary {reason:"The newest side transcript could not be confirmed saved; the older saved record was retained.".into()},
            Ok(None)=>SideConversationRetention::Temporary {reason:"This side's transcript could not be confirmed saved; it may be unavailable after closing.".into()},
            Err((_,reason))=>SideConversationRetention::Temporary {reason:format!("Saved-side storage could not be verified: {reason}")},
        });
        *raw = serde_json::to_value(side).map_err(failure)?;
    }
    Ok(value)
}
