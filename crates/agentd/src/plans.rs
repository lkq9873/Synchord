//! Plan decision admission. Creation is explicit; a stale selection never starts work.
use crate::{ServerState, codex_session::CodexSession, session::SessionHandle};
use serde_json::json;
use std::sync::Arc;
use synchord_protocol::{
    DecideSessionPlanParams, DecideSessionPlanResponse, PendingSessionPlan, RpcClient, RpcRequest,
    SessionId, SessionPlanDecision, SessionSnapshot,
};

type Error = (i32, String);
fn failure(message: impl Into<String>) -> Error {
    (-32000, message.into())
}

pub(crate) struct Execution {
    source: SessionId,
    plan_id: String,
    fresh: bool,
}

/// Called while start_turn_now holds lifecycle, after its ordinary ownership
/// and workspace admission checks. No mode change can race the following turn.
pub(crate) async fn prepare_execution(
    state: &ServerState,
    target: &SessionHandle,
    execution: &Execution,
) -> Result<String, Error> {
    let (source, plan) = source(state, &execution.source, &execution.plan_id, true).await?;
    let SessionHandle::Codex(target) = target else {
        return Err(failure("This Agent does not provide plan execution."));
    };
    if execution.fresh && !target.snapshot().await.turns.is_empty() {
        return Err(failure(
            "The prepared conversation already has messages; no plan was submitted.",
        ));
    }
    source.verify_native_plan(&plan).await.map_err(failure)?;
    let prompt = target
        .prepare_plan(&plan, execution.fresh)
        .await
        .map_err(failure)?;
    // Consume before submission: an unconfirmed turn/start must not be retried
    // by replaying the source decision into another fresh conversation.
    source.dismiss_plan().await;
    Ok(prompt)
}

async fn source(
    state: &ServerState,
    id: &SessionId,
    plan_id: &str,
    executing: bool,
) -> Result<(CodexSession, PendingSessionPlan), Error> {
    let root = state.durable_store.lock().await.root().to_path_buf();
    if let Some(reason) = crate::relocation::refusal(&root, id) {
        return Err((-32046, reason));
    }
    if crate::runs::readonly::contains(&root, id)
        || state.runs.owns_active(id)
        || state.schedules.owner(id).is_some()
    {
        return Err(failure(
            "A run owns this conversation; stop it before deciding on the plan.",
        ));
    }
    if executing
        && state
            .durable_store
            .lock()
            .await
            .session(id)
            .is_some_and(|s| s.has_queued_prompts())
    {
        return Err(failure(
            "Queued messages go first; clear the queue before deciding on the plan.",
        ));
    }
    let handle = state.sessions.lock().await.get(id).cloned().ok_or((
        -32001,
        "Conversation not found; reopen it before deciding on its plan.".into(),
    ))?;
    let SessionHandle::Codex(session) = handle else {
        return Err(failure("This Agent does not provide plan decisions."));
    };
    if executing
        && session
            .snapshot()
            .await
            .goal
            .is_some_and(|g| g.status == synchord_protocol::GoalStatus::Active)
    {
        return Err(failure(
            "Pause the active goal before implementing this plan, so it cannot start another turn first.",
        ));
    }
    let plan = session.pending_plan(plan_id).await.map_err(failure)?;
    Ok((session, plan))
}

fn choice(snapshot: &SessionSnapshot, id: &str) -> Option<String> {
    snapshot
        .config_options
        .iter()
        .find(|o| o.id == id)
        .and_then(|o| match &o.current_value {
            synchord_protocol::SessionConfigValue::String(s) => Some(s.clone()),
            _ => None,
        })
}

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> crate::RequestOutcome {
    let mut prepared_session_id = None;
    let result = match serde_json::from_value::<DecideSessionPlanParams>(request.params) {
        Ok(params) => decide(client, state, params, &mut prepared_session_id).await,
        Err(error) => Err((-32602, format!("Invalid plan decision parameters: {error}"))),
    };
    match result {
        Ok(response) => {
            client
                .respond_success(request.id, serde_json::to_value(response)?)
                .await?
        }
        Err((code, message)) => {
            client
                .respond_error_object(
                    request.id,
                    synchord_protocol::RpcError {
                        code,
                        message,
                        data: prepared_session_id
                            .map(|prepared_session_id| {
                                serde_json::to_value(
                                    synchord_protocol::SessionPlanDecisionErrorData {
                                        prepared_session_id,
                                    },
                                )
                            })
                            .transpose()?,
                    },
                )
                .await?
        }
    }
    Ok(true)
}

async fn decide(
    client: &RpcClient,
    state: &Arc<ServerState>,
    params: DecideSessionPlanParams,
    prepared_session_id: &mut Option<SessionId>,
) -> Result<DecideSessionPlanResponse, Error> {
    let (snapshot, stored) = {
        let _lifecycle = state.session_lifecycle.lock().await;
        let (session, _) = source(
            state,
            &params.session_id,
            &params.plan_id,
            params.decision != SessionPlanDecision::KeepPlanning,
        )
        .await?;
        if params.decision == SessionPlanDecision::KeepPlanning {
            session.dismiss_plan().await;
            return Ok(DecideSessionPlanResponse {
                snapshot: session.snapshot().await,
                turn_id: None,
            });
        }
        let stored = state
            .durable_store
            .lock()
            .await
            .session(&params.session_id)
            .cloned()
            .ok_or_else(|| failure("The conversation has no saved identity."))?;
        (session.snapshot().await, stored)
    };
    let fresh = params.decision == SessionPlanDecision::ImplementFresh;
    let target = if fresh {
        // Sharing the source's owned scratch directory would let deleting its
        // owner remove the new conversation's workspace. Never silently move
        // the approved plan to a different directory instead.
        if stored.projectless {
            return Err(failure(
                "Fresh plan execution is unavailable for a projectless conversation; implement in the original conversation.",
            ));
        }
        let create = serde_json::from_value(json!({
            "agent": "codex", "transport": "native", "workspacePath": snapshot.workspace_path,
            "model": choice(&snapshot,"model"), "reasoningEffort": choice(&snapshot,"reasoning_effort"),
            "permissionMode": choice(&snapshot,"permission_mode"),
            "projectId": stored.listing_project(), "sectionId": stored.section_id,
        })).map_err(|e| failure(format!("Could not prepare fresh plan settings: {e}")))?;
        crate::create_session(state, client, create, None)
            .await?
            .snapshot
            .session_id
    } else {
        params.session_id.clone()
    };
    if fresh {
        *prepared_session_id = Some(target.clone());
    }
    let execution = Execution {
        source: params.session_id,
        plan_id: params.plan_id,
        fresh,
    };
    let started = crate::start_turn_with_action(
        state,
        &target,
        "Implement the plan.".into(),
        Vec::new(),
        None,
        crate::TurnSource::Forwarded(None),
        Some(crate::TurnStartAction::ImplementPlan(execution)),
    )
    .await;
    match started {
        Ok(turn_id) => {
            let handle = state.sessions.lock().await.get(&target).cloned()
                .ok_or_else(|| failure(format!("Implementation was admitted in conversation {target}; reopen it to inspect the result.")))?;
            Ok(DecideSessionPlanResponse {
                snapshot: handle.snapshot().await,
                turn_id: Some(turn_id),
            })
        }
        Err(error) => {
            // A start may already have reached native code. A conversation with
            // even one local turn is always retained and named in the error.
            if fresh {
                let cleanup = discard_unused(state, &target).await;
                let detail = match cleanup {
                    Ok(()) => {
                        *prepared_session_id = None;
                        "The unused fresh conversation was removed.".into()
                    }
                    Err(e) => format!("Prepared conversation {target} was retained: {e}"),
                };
                Err((error.code, format!("{} {detail}", error.message)))
            } else {
                Err((error.code, error.message))
            }
        }
    }
}

async fn discard_unused(state: &ServerState, id: &SessionId) -> Result<(), String> {
    let _lifecycle = state.session_lifecycle.lock().await;
    let handle = state
        .sessions
        .lock()
        .await
        .get(id)
        .cloned()
        .ok_or("prepared session not found")?;
    let SessionHandle::Codex(session) = &handle else {
        return Err("unexpected Agent identity".into());
    };
    session.discard_unused_plan_thread().await?;
    state.sessions.lock().await.remove(id);
    let opening = state
        .launching
        .lock()
        .await
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    state
        .durable_store
        .lock()
        .await
        .delete_session(id, &opening)
        .map_err(|e| e.to_string())?;
    Ok(())
}
