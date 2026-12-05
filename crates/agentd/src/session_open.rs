//! One recovery path for a person opening a conversation and scheduled wakeups.
use crate::{INTERNAL_ERROR, SESSION_RECOVERY_REPLACEABLE, ServerState, session::SessionIdentity};
use std::path::Path;
use std::sync::Arc;
use synchord_protocol::{
    CreateSessionResponse, OpenSessionParams, RpcClient, SessionEvent, SessionEventKind,
    SessionRuntimeState, SessionSnapshot, TurnStatus,
};

/// The service, rather than the Agent or the person, ended the previous turn.
/// This is carried by the existing `turn_completed.stop_reason` field.
pub(crate) const INTERRUPTED_TURN_REASON: &str = "service_interrupted";

pub(crate) fn never_used(root: &Path, view: &SessionSnapshot) -> bool {
    view.turns.is_empty() && crate::native_history::origin::is_absent(root, &view.session_id)
}

pub(crate) async fn open(
    state: &Arc<ServerState>,
    client: &RpcClient,
    params: OpenSessionParams,
    strict_identity: bool,
) -> Result<CreateSessionResponse, (i32, String)> {
    open_impl(state, client, params, strict_identity, false).await
}
pub(crate) async fn open_relocated(
    state: &Arc<ServerState>,
    client: &RpcClient,
    params: OpenSessionParams,
) -> Result<CreateSessionResponse, (i32, String)> {
    open_impl(state, client, params, true, true).await
}
async fn open_impl(
    state: &Arc<ServerState>,
    client: &RpcClient,
    params: OpenSessionParams,
    strict_identity: bool,
    relocating: bool,
) -> Result<CreateSessionResponse, (i32, String)> {
    if !params.defer_start
        && let Some(reason) = state.schedules.open_refusal(&params.session_id)
    {
        return Err((-32044, reason));
    }
    let lifecycle = state.session_lifecycle.lock().await;
    if !relocating && !params.defer_start {
        let store = state.durable_store.lock().await;
        if let Some(reason) =
            crate::relocation::refusal(store.root(), &params.session_id).or_else(|| {
                store.session(&params.session_id).and_then(|s| {
                    crate::relocation::workspace_refusal(store.root(), &s.workspace_path)
                })
            })
        {
            return Err((-32046, reason));
        }
    }
    crate::prune_inactive_sessions(state).await;
    if !params.defer_start
        && state
            .launching
            .lock()
            .await
            .contains_key(&params.session_id)
    {
        return Err((INTERNAL_ERROR, "this session is already opening".into()));
    }
    if let Some(session) = state.sessions.lock().await.get(&params.session_id).cloned() {
        return Ok(CreateSessionResponse {
            unavailable_reason: None,
            snapshot: session.snapshot().await,
            agent: session.agent(),
            opened_existing: true,
            native_resumed: true,
            interrupted_turn: false,
            pending_approvals_dropped: false,
            dormant: false,
        });
    }
    if !params.defer_start
        && !strict_identity
        && state.schedules.owner(&params.session_id).is_some()
    {
        return Err((-32021,"A scheduled run is opening or restoring this conversation; read its recorded history until it is live".into()));
    }
    let stored = state
        .durable_store
        .lock()
        .await
        .session(&params.session_id)
        .cloned()
        .ok_or((-32004, "durable session not found".into()))?;
    if !params.defer_start
        && let Some(reason) = crate::saved_sides::open_refusal(state, &stored).await
    {
        return Err((-32000, reason));
    }
    let strict_identity = strict_identity || stored.attached_to.is_some();
    let root = state.durable_store.lock().await.root().to_path_buf();
    // Validate without repairing/quarantining anything first. An unreadable
    // checkpoint must never become an empty, replaceable live conversation.
    let unreadable = |error| {
        (
            INTERNAL_ERROR,
            format!(
                "Recorded history is unavailable: {error}. This conversation has not been started or replaced. Retry when its saved record is accessible, or restore it from a backup."
            ),
        )
    };
    crate::session_snapshot::read_passive_state(&root, &stored.session_id)
        .map_err(|error| unreadable(error.to_string()))?;
    let journal =
        crate::event_journal::EventJournal::open_existing(&root, stored.session_id.clone())
            .map_err(|error| unreadable(error.to_string()))?;
    // Owning open has now revoked every old writer. Read again afterwards so
    // an old async task finishing during preflight cannot leave this view behind.
    let replay = crate::event_journal::EventJournal::read_passive_all(&root, &stored.session_id)
        .map_err(|error| unreadable(error.to_string()))?;
    let rewound = crate::muse_rewind::unrecorded(
        &root,
        &stored.session_id,
        &stored.native_session_id,
        &replay.events,
    );
    let (mut view, interruption, pending_approvals_dropped) =
        crate::passive_sessions::recorded_view(&stored, None, Some(replay));
    crate::conversation_directory::project_snapshot(&root, &stored, &mut view);
    // A conversation that went back, whose service ended before its record
    // said so, says it now: its Agent no longer holds those turns.
    if let Some(to_before) = rewound {
        let seq = journal
            .next_seq()
            .map_err(|error| (INTERNAL_ERROR, error.to_string()))?;
        let event = SessionEvent {
            session_id: stored.session_id.clone(),
            turn_id: None,
            seq,
            event: SessionEventKind::ConversationRewound { to_before },
        };
        journal.append(&event).map_err(|error| {
            (
                INTERNAL_ERROR,
                format!("failed to record the rewind: {error}"),
            )
        })?;
        view.apply_event(&event);
    }
    // The Agent starts with the settings this service kept, whatever the
    // saved record shows now.
    let settings_notice = crate::session_settings::settle(&root, &stored.session_id, &mut view);
    let interrupted_turn = interruption.was_running;
    // A passive view stops displaying the old turn as running, but that
    // projection alone leaves no durable completion for a transcript or a
    // later restart to distinguish from a person's cancellation. Opening the
    // conversation owns its journal and records exactly that interruption;
    // listing and inspection remain read-only. Append before applying, so a
    // failed write cannot turn a non-durable completion into a live snapshot.
    for turn_id in interruption.ids {
        let seq = journal
            .next_seq()
            .map_err(|error| (INTERNAL_ERROR, error.to_string()))?;
        let event = SessionEvent {
            session_id: stored.session_id.clone(),
            turn_id: Some(turn_id),
            seq,
            event: SessionEventKind::TurnCompleted {
                status: TurnStatus::Cancelled,
                stop_reason: INTERRUPTED_TURN_REASON.to_owned(),
            },
        };
        journal.append(&event).map_err(|error| {
            (
                INTERNAL_ERROR,
                format!("failed to record interrupted turn: {error}"),
            )
        })?;
        view.apply_event(&event);
    }
    let reason =
        crate::session::retired_transport_reason(stored.agent, stored.effective_transport())
            .or_else(|| {
                crate::native_history::origin::removed_reason(journal.root(), &stored.session_id)
            })
            .or_else(|| crate::team::removed_worktree_reason(state, &stored.session_id))
            .or_else(|| {
                crate::git::path_limit::preflight(std::path::Path::new(
                    stored.workspace_path.as_str(),
                ))
                .err()
            })
            .or_else(|| crate::worktree::unavailable(journal.root(), &stored.workspace_path));
    if reason.is_some() || params.defer_start {
        let dormant = reason.is_none() && params.defer_start;
        view.runtime = if reason.is_some() {
            SessionRuntimeState::Exited
        } else {
            SessionRuntimeState::Ready
        };
        view.accepts_turn_steering = false;
        if let Some(tasks) = &mut view.tasks {
            tasks.observing = false;
            tasks.live_background.clear();
        }
        return Ok(CreateSessionResponse {
            unavailable_reason: reason,
            snapshot: view,
            agent: synchord_protocol::AgentImplementation {
                id: stored.agent,
                name: crate::agent_registry::launch_for(stored.agent)
                    .name
                    .to_owned(),
                version: stored.agent_version.clone(),
                protocol_version: 1,
            },
            opened_existing: true,
            native_resumed: false,
            interrupted_turn,
            pending_approvals_dropped,
            dormant,
        });
    }
    if let Some(text) = settings_notice {
        eprintln!("agentd: {}: {text}", stored.session_id);
        let seq = journal
            .next_seq()
            .map_err(|error| (INTERNAL_ERROR, error.to_string()))?;
        let event = SessionEvent {
            session_id: stored.session_id.clone(),
            turn_id: None,
            seq,
            event: SessionEventKind::Notice {
                level: synchord_protocol::NoticeLevel::Warning,
                text: text.to_owned(),
            },
        };
        journal.append(&event).map_err(|error| {
            (
                INTERNAL_ERROR,
                format!("failed to record the restored settings: {error}"),
            )
        })?;
        view.apply_event(&event);
    }
    let allow_replacement =
        !strict_identity && (params.allow_replacement || never_used(journal.root(), &view));
    crate::reserve_session_launch(state, stored.session_id.clone(), stored.agent).await?;
    drop(lifecycle);
    let launched = crate::launch_session_bounded(crate::SessionLaunchRequest {
        desktop: client.clone(),
        desktop_tools: state.desktop_tools(),
        team: crate::team::launch(state, client, stored.agent, &stored.session_id),
        workspace_path: crate::team::launch_workspace(state, &stored),
        agent: stored.agent,
        model: None,
        reasoning_effort: None,
        permission_mode: None,
        web_search: None,
        plugin_dir: None,
        start_choices: None,
        identity: SessionIdentity {
            session_id: stored.session_id.clone(),
            attached_to: stored.attached_to.clone(),
            workspace_root: stored.workspace_root.clone(),
            native_session_id: Some(stored.native_session_id.clone()),
            transport: stored.effective_transport(),
            restored_snapshot: Some(view),
            allow_replacement,
        },
        event_journal: journal,
    })
    .await;
    let _lifecycle = state.session_lifecycle.lock().await;
    crate::release_session_launch(state, &stored.session_id).await;
    let session = launched.map_err(|e| {
        let text = e.to_string();
        match crate::replacement_offer_detail(&text) {
            Some(detail) => (SESSION_RECOVERY_REPLACEABLE, detail.to_owned()),
            None => (
                INTERNAL_ERROR,
                format!("failed to open agent session: {text}"),
            ),
        }
    })?;
    let native_resumed = session.native_session_id() == stored.native_session_id;
    if let Some(reason) = state.schedules.open_refusal(&stored.session_id) {
        session.close().await;
        return Err((-32044, reason));
    }
    if strict_identity && !native_resumed {
        session.close().await;
        return Err((
            SESSION_RECOVERY_REPLACEABLE,
            "Scheduled wakeup refused a replacement native conversation".into(),
        ));
    }
    let snapshot = session.snapshot().await;
    if let Some(thread) = session.team_tool_thread()
        && let Err(e) = state.teams.set_tool_thread(&stored.session_id, thread)
    {
        eprintln!("agentd: could not record the Codex thread's team tool: {e}");
    }
    let recorded = if stored.projectless {
        state.durable_store.lock().await.record_projectless_session(
            stored.session_id.clone(),
            stored.workspace_root.clone(),
            stored.workspace_path.clone(),
            &session.agent(),
            session.native_session_id(),
            session.transport(),
        )
    } else {
        state.durable_store.lock().await.record_session(
            stored.session_id.clone(),
            stored.workspace_root.clone(),
            stored.workspace_path.clone(),
            &session.agent(),
            session.native_session_id(),
            session.transport(),
        )
    };
    if let Err(e) = recorded {
        session.close().await;
        return Err((
            INTERNAL_ERROR,
            format!("failed to persist session identity: {e}"),
        ));
    }
    let response = CreateSessionResponse {
        unavailable_reason: None,
        snapshot,
        agent: session.agent(),
        opened_existing: true,
        native_resumed,
        interrupted_turn,
        pending_approvals_dropped,
        dormant: false,
    };
    state
        .sessions
        .lock()
        .await
        .insert(stored.session_id.clone(), session);
    crate::conversation_titles::watch(
        state,
        &stored.session_id,
        response.snapshot.turns.is_empty(),
    );
    Ok(response)
}
