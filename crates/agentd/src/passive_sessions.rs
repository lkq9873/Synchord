//! Passive readers deliberately bypass session lifecycle, launch and focus.
use crate::{
    ServerState,
    event_journal::{EventJournal, ReplayPage},
    persistence::StoredSessionIdentity,
    session_snapshot::DurableSnapshot,
};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use synchord_protocol::{
    InspectSessionParams, InspectSessionResponse, ListSessionsParams, ListSessionsResponse,
    RpcClient, RpcRequest, SessionEventKind, SessionId, SessionOverview, SessionRuntimeState,
    SessionSnapshot, TurnId, TurnStatus,
};

type FileStamp = Option<(u64, std::time::SystemTime)>;
type Stamp = (FileStamp, FileStamp);
/// Only small task/runtime projections are retained, never whole transcripts.
#[derive(Default)]
pub(crate) struct Cache(Mutex<HashMap<SessionId, (Stamp, SessionOverview)>>);

pub(crate) struct InterruptedTurns {
    pub(crate) was_running: bool,
    pub(crate) ids: Vec<TurnId>,
}

pub(crate) fn recorded_view(
    stored: &StoredSessionIdentity,
    durable: Option<DurableSnapshot>,
    replay: Option<ReplayPage>,
) -> (SessionSnapshot, InterruptedTurns, bool) {
    let mut view = replay
        .as_ref()
        .and_then(|page| page.snapshot.clone())
        .or_else(|| durable.as_ref().map(|record| record.snapshot.clone()))
        .unwrap_or_else(|| SessionSnapshot {
            session_id: stored.session_id.clone(),
            workspace_root: stored.workspace_root.clone(),
            workspace_path: stored.workspace_path.clone(),
            transport: stored.effective_transport(),
            seq: 0,
            runtime: SessionRuntimeState::Ready,
            config_options: vec![],
            commands: vec![],
            accepts_image_prompts: false,
            image_input_supported: None,
            file_input_media_types: Vec::new(),
            accepts_turn_steering: false,
            rewinds_conversation: false,
            rewinds_files_with_conversation: false,
            context_usage: None,
            tasks: None,
            goal: None,
            pending_plan: None,
            messages_closed: None,
            resident_sessions: None,
            turns: vec![],
        });
    // The route stays recorded; a snapshot may carry the actual managed
    // worktree directory while the durable index carries the project directory.
    view.transport = stored.effective_transport();
    #[cfg(windows)]
    {
        view.workspace_root = stored.workspace_root.clone();
    }
    let events = replay
        .map(|page| page.events)
        .or_else(|| durable.map(|record| record.events))
        .unwrap_or_default();
    view.apply_events(&events);
    let ids: Vec<_> = view
        .turns
        .iter()
        .filter(|turn| turn.status == TurnStatus::Running)
        .map(|turn| turn.turn_id.clone())
        .collect();
    let interrupted = view.runtime == SessionRuntimeState::Running || !ids.is_empty();
    let pending = approval_left_open(&events);
    if interrupted {
        view.runtime = SessionRuntimeState::Ready;
        for turn in &mut view.turns {
            if turn.status == TurnStatus::Running {
                turn.status = TurnStatus::Cancelled;
            }
        }
    }
    (
        view,
        InterruptedTurns {
            was_running: interrupted,
            ids,
        },
        pending,
    )
}

/// Whether the record ends inside a turn that had asked for an approval. One
/// asked for after its turn had ended is not a turn's to drop: an Antigravity
/// subagent asks while its parent's run is over, and is asked again by the
/// server itself when the conversation is next followed.
fn approval_left_open(events: &[synchord_protocol::SessionEvent]) -> bool {
    let mut pending = false;
    let mut running = None;
    for event in events {
        match event.event {
            SessionEventKind::TurnStarted { .. } => {
                running = event.turn_id.as_ref();
                pending = false;
            }
            SessionEventKind::TurnCompleted { .. } => {
                running = None;
                pending = false;
            }
            SessionEventKind::ApprovalRequested { .. } => {
                pending = running.is_some() && event.turn_id.as_ref() == running;
            }
            _ => {}
        }
    }
    pending
}

fn dormant(
    root: &Path,
    stored: &StoredSessionIdentity,
) -> Result<SessionSnapshot, crate::event_journal::EventJournalError> {
    let page = EventJournal::read_passive_state(root, &stored.session_id)?;
    let (mut view, _, _) = recorded_view(stored, None, Some(page));
    crate::conversation_directory::project_snapshot(root, stored, &mut view);
    view.runtime = SessionRuntimeState::Ready;
    view.accepts_turn_steering = false;
    if let Some(tasks) = &mut view.tasks {
        tasks.observing = false;
        tasks.live_background.clear();
    }
    Ok(view)
}

fn overlay(summary: &mut SessionOverview, view: &SessionSnapshot, live: bool) {
    summary.runtime = view.runtime.clone();
    summary.live = live;
    summary.seq = view.seq;
    summary.active_turn_id = live
        .then(|| {
            view.turns
                .iter()
                .rev()
                .find(|turn| turn.status == TurnStatus::Running)
                .map(|turn| turn.turn_id.clone())
        })
        .flatten();
    summary.accepts_turn_steering = live && view.accepts_turn_steering;
    summary.tasks = view.tasks.clone();
}

fn unavailable(state: &ServerState, stored: &StoredSessionIdentity) -> Option<String> {
    crate::session::retired_transport_reason(stored.agent, stored.effective_transport())
        .or_else(|| crate::team::removed_worktree_reason(state, &stored.session_id))
}

pub(crate) async fn list(state: &ServerState) -> ListSessionsResponse {
    let (root, projects, stored, sections) = {
        let store = state.durable_store.lock().await;
        let (projects, stored, sections) = store.session_catalog();
        (store.root().to_path_buf(), projects, stored, sections)
    };
    let mut live = HashMap::new();
    for (id, handle) in crate::session_handles(state).await {
        let snapshot = handle.snapshot().await;
        if crate::runtime_is_live(&snapshot.runtime) {
            live.insert(id, snapshot);
        }
    }
    let mut cache = state
        .passive_sessions
        .0
        .lock()
        .expect("passive session cache poisoned");
    cache.retain(|id, _| stored.iter().any(|record| &record.session_id == id));
    let mut sessions = Vec::with_capacity(stored.len());
    for record in stored {
        let mut summary = record.overview(&root);
        if let Some(view) = live.get(&record.session_id) {
            overlay(&mut summary, view, true);
        } else {
            let stamp = EventJournal::stamp(&root, &record.session_id).and_then(|journal| {
                crate::session_snapshot::stamp(&root, &record.session_id)
                    .map(|snapshot| (journal, snapshot))
            });
            let result = stamp.and_then(|stamp| {
                if let Some((previous, cached)) = cache.get(&record.session_id)
                    && *previous == stamp
                {
                    return Ok(cached.clone());
                }
                let view = dormant(&root, &record).map_err(std::io::Error::other)?;
                let mut projected = record.overview(&root);
                overlay(&mut projected, &view, false);
                cache.insert(record.session_id.clone(), (stamp, projected.clone()));
                Ok(projected)
            });
            match result {
                Ok(cached) => {
                    summary.runtime = cached.runtime;
                    summary.seq = cached.seq;
                    summary.tasks = cached.tasks;
                }
                Err(_) => {
                    summary.runtime = SessionRuntimeState::ProtocolError;
                    summary.unavailable_reason =
                        Some("Recorded history is unavailable. Check the desktop.".into());
                }
            }
            // Retirement must not hide a corrupt recorded journal/snapshot.
            if summary.runtime != SessionRuntimeState::ProtocolError
                && let Some(reason) = unavailable(state, &record)
            {
                summary.runtime = SessionRuntimeState::Exited;
                summary.unavailable_reason = Some(reason);
            }
        }
        sessions.push(summary);
    }
    sessions.sort_by(|a, b| {
        b.updated_at_unix_ms
            .cmp(&a.updated_at_unix_ms)
            .then_with(|| a.session_id.as_str().cmp(b.session_id.as_str()))
    });
    ListSessionsResponse {
        projects,
        sessions,
        sections,
    }
}

pub(crate) async fn inspect(
    state: &ServerState,
    id: &SessionId,
) -> Result<InspectSessionResponse, (i32, &'static str)> {
    let (root, stored) = {
        let store = state.durable_store.lock().await;
        let stored = store
            .session(id)
            .cloned()
            .ok_or((-32004, "Conversation not found."))?;
        (store.root().to_path_buf(), stored)
    };
    let handle = state.sessions.lock().await.get(id).cloned();
    let snapshot = match handle {
        Some(handle) => Some(handle.snapshot().await),
        None => None,
    };
    let live = snapshot
        .as_ref()
        .is_some_and(|view| crate::runtime_is_live(&view.runtime));
    let mut snapshot = if live {
        snapshot.unwrap()
    } else {
        dormant(&root, &stored).map_err(|_| {
            (
                -32021,
                "Recorded history is unavailable. Check the desktop.",
            )
        })?
    };
    let mut summary = stored.overview(&root);
    if !live && let Some(reason) = unavailable(state, &stored) {
        summary.unavailable_reason = Some(reason);
        snapshot.runtime = SessionRuntimeState::Exited;
    }
    overlay(&mut summary, &snapshot, live);
    Ok(InspectSessionResponse {
        session: summary,
        snapshot,
    })
}

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &ServerState,
    request: RpcRequest,
) -> crate::RequestOutcome {
    if request.method == "session.list" {
        if serde_json::from_value::<ListSessionsParams>(request.params).is_err() {
            client
                .respond_error(request.id, -32602, "session.list requires an empty object")
                .await?;
        } else {
            client
                .respond_success(request.id, serde_json::to_value(list(state).await)?)
                .await?;
        }
    } else {
        match serde_json::from_value::<InspectSessionParams>(request.params) {
            Err(_) => {
                client
                    .respond_error(request.id, -32602, "session.inspect requires sessionId")
                    .await?
            }
            Ok(params) => match inspect(state, &params.session_id).await {
                Ok(view) => {
                    client
                        .respond_success(request.id, serde_json::to_value(view)?)
                        .await?
                }
                Err((code, message)) => client.respond_error(request.id, code, message).await?,
            },
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::SessionEvent;

    fn events(rows: &[(&str, serde_json::Value)]) -> Vec<SessionEvent> {
        rows.iter()
            .enumerate()
            .map(|(seq, (turn, event))| {
                serde_json::from_value(serde_json::json!({
                    "sessionId": "00000000-0000-4000-8000-000000000001",
                    "seq": seq + 1, "turnId": turn, "event": event,
                }))
                .unwrap()
            })
            .collect()
    }

    #[test]
    fn only_an_approval_of_the_turn_still_running_was_left_open() {
        let (first, second) = (
            "00000000-0000-4000-8000-00000000000a",
            "00000000-0000-4000-8000-00000000000b",
        );
        let started = serde_json::json!({"type": "turn_started", "prompt": "", "attachments": []});
        let asked = serde_json::json!({"type": "approval_requested",
            "approval_id": "00000000-0000-4000-8000-0000000000aa", "title": "Run", "options": []});
        let done = serde_json::json!({"type": "turn_completed", "status": "completed", "stop_reason": "end_turn"});
        // Asked inside a turn that never ended: dropped with it.
        assert!(approval_left_open(&events(&[
            (first, started.clone()),
            (first, asked.clone())
        ])));
        // Answered, and the turn ended.
        assert!(!approval_left_open(&events(&[
            (first, started.clone()),
            (first, asked.clone()),
            (first, done.clone())
        ])));
        // A subagent's, recorded with a turn that had ended: not a turn's.
        assert!(!approval_left_open(&events(&[
            (first, started.clone()),
            (first, done.clone()),
            (first, asked.clone())
        ])));
        // Nor does it hide one the running turn then asks itself.
        assert!(approval_left_open(&events(&[
            (first, started.clone()),
            (first, done),
            (first, asked.clone()),
            (second, started),
            (second, asked)
        ])));
    }
}
