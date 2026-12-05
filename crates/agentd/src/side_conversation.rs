//! Saved sides share one listing: native journal identities and existing
//! per-parent transcript stores. Read/current never wake either conversation.
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::sync::Arc;
use synchord_protocol::{
    CancelSideTurnParams, CancelTurnResponse, CloseSessionResponse, CloseSideConversationParams,
    CurrentSideConversationParams, CurrentSideConversationResponse, OpenSideConversationParams,
    ReadSideConversationParams, RpcClient, RpcRequest, SessionId, SideConversationResponse,
    StartSideTurnParams, StartTurnResponse,
};

use crate::{
    ServerState, acp_session::AcpSession, antigravity_server::ServerSession as AntigravitySession,
    claude_session::ClaudeSession, codex_session::CodexSession, muse_msp_session::MuseMspSession,
    session::SessionHandle,
};

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    // Serializes open/send/close against parent close and idle release. Running
    // parent and side turns continue streaming without this admission gate.
    if request.method == "session.side.reopen" {
        let result = match parse::<CloseSideConversationParams>(request.params) {
            Ok(params) => crate::saved_sides::reopen(
                state,
                client,
                &params.session_id,
                &params.side_session_id,
            )
            .await
            .and_then(|side| {
                value(SideConversationResponse {
                    side,
                    turn_id: None,
                })
            }),
            Err(error) => Err(error),
        };
        let result = match result {
            Ok(value) => crate::saved_sides::legacy::decorate(state, value).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(value) => client.respond_success(request.id, value).await?,
            Err((code, message)) => client.respond_error(request.id, code, message).await?,
        }
        return Ok(true);
    }
    let _lifecycle = state.session_lifecycle.lock().await;
    let result = match dispatch(state, &request.method, request.params).await {
        Ok(value) => crate::saved_sides::legacy::decorate(state, value).await,
        Err(error) => Err(error),
    };
    match result {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err((code, message)) => client.respond_error(request.id, code, message).await?,
    }
    Ok(true)
}

type Error = (i32, String);

fn parse<T: DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_json::from_value(value)
        .map_err(|e| (-32602, format!("Invalid side conversation parameters: {e}")))
}

fn failure(message: String) -> Error {
    (-32000, message)
}

/// A conversation that can open a side one: Codex forks its thread for it;
/// Grok Build and Claude Code answer `/btw` questions that Synchord keeps as
/// one (`side_questions`); Muse Code opens a second native session beside
/// the live one (`session/sideChat`).
enum Parent {
    Codex(CodexSession),
    Antigravity(AntigravitySession),
    Grok(AcpSession),
    Claude(ClaudeSession),
    Muse(MuseMspSession),
}

async fn ensure_no_live_saved_side(state: &ServerState, parent: &SessionId) -> Result<(), Error> {
    let saved = state.durable_store.lock().await.saved_sides(parent);
    for record in saved {
        let live = state.sessions.lock().await.get(&record.session_id).cloned();
        if state
            .launching
            .lock()
            .await
            .contains_key(&record.session_id)
            || if let Some(live) = live {
                crate::runtime_is_live(&live.snapshot().await.runtime)
            } else {
                false
            }
        {
            return Err(failure(
                "Close the current side before opening another side conversation.".into(),
            ));
        }
    }
    Ok(())
}

async fn parent(state: &ServerState, id: &SessionId) -> Result<Parent, Error> {
    match state.sessions.lock().await.get(id) {
        Some(SessionHandle::Codex(session)) => Ok(Parent::Codex(session.clone())),
        Some(SessionHandle::AntigravityServer(session)) => {
            Ok(Parent::Antigravity(session.clone()))
        }
        Some(SessionHandle::Acp(session))
            if session.agent().id == synchord_protocol::AgentKind::Grok =>
        {
            Ok(Parent::Grok(session.clone()))
        }
        Some(SessionHandle::Claude(session)) => Ok(Parent::Claude(session.clone())),
        Some(SessionHandle::MuseMsp(session)) => Ok(Parent::Muse(session.clone())),
        Some(_) => Err((
            -32000,
            "Side conversations require a Codex, Claude Code, Antigravity, Grok Build or Muse Code conversation."
                .into(),
        )),
        None => Err((
            -32001,
            "Parent conversation not found; reopen it before starting a side conversation.".into(),
        )),
    }
}

fn value<T: serde::Serialize>(result: T) -> Result<Value, Error> {
    serde_json::to_value(result).map_err(|e| (-32603, e.to_string()))
}

async fn dispatch(state: &Arc<ServerState>, method: &str, params: Value) -> Result<Value, Error> {
    match method {
        "session.side.list" => {
            let params: synchord_protocol::ListSavedSideConversationsParams = parse(params)?;
            value(crate::saved_sides::list(state, &params.session_id).await?)
        }
        "session.side.delete" => {
            let params: CloseSideConversationParams = parse(params)?;
            if crate::saved_sides::stored(state, &params.session_id, &params.side_session_id)
                .await?
                .is_some()
            {
                value(crate::saved_sides::delete(state, &params.side_session_id).await?)
            } else {
                value(
                    crate::saved_sides::legacy::delete(
                        state,
                        &params.session_id,
                        &params.side_session_id,
                    )
                    .await?,
                )
            }
        }
        "session.side.current" => {
            let params: CurrentSideConversationParams = parse(params)?;
            let saved = state
                .durable_store
                .lock()
                .await
                .saved_sides(&params.session_id);
            for side in saved {
                let live = state.sessions.lock().await.get(&side.session_id).cloned();
                if let Some(session) = live
                    && crate::runtime_is_live(&session.snapshot().await.runtime)
                {
                    return value(CurrentSideConversationResponse {
                        side: Some(
                            crate::saved_sides::view(
                                state,
                                &params.session_id,
                                &side.session_id,
                                0,
                            )
                            .await?,
                        ),
                    });
                }
            }
            // Read only existing handles/records. In particular, do not use the
            // open/ensure-live paths or touch focus and idle-release timestamps.
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            let side = match session {
                Some(SessionHandle::Codex(session)) => {
                    session.current_side().await.map_err(failure)?
                }
                Some(SessionHandle::Acp(session)) => crate::side_questions::current(&session).await,
                Some(SessionHandle::Claude(session)) => {
                    crate::side_questions::current(&session).await
                }
                Some(SessionHandle::MuseMsp(session)) => {
                    session.current_side().await.map_err(failure)?
                }
                Some(_) => None,
                None => {
                    let store = state.durable_store.lock().await;
                    if !store.contains_session(&params.session_id) {
                        return Err((-32001, "session not found".into()));
                    }
                    // A kept side reads from its record while its parent
                    // is closed; nothing is woken to answer this.
                    crate::side_store::load(store.root(), &params.session_id)
                        .map(|record| record.view(0))
                }
            };
            value(CurrentSideConversationResponse { side })
        }
        "session.side.open" => {
            let params: OpenSideConversationParams = parse(params)?;
            let source = parent(state, &params.session_id).await?;
            if params.save == Some(false) && !matches!(&source, Parent::Codex(_)) {
                return Err(failure("This Agent does not provide an explicit temporary-side option. Omit save to keep its transcript.".into()));
            }
            let (side, turn_id) = match source {
                Parent::Codex(session) => {
                    if let Some(prompt) = &params.prompt { crate::codex_session::side::validate_prompt(prompt).map_err(failure)?; }
                    ensure_no_live_saved_side(state, &params.session_id).await?;
                    let side_id = SessionId::new();
                    crate::reserve_session_launch(state,side_id.clone(),synchord_protocol::AgentKind::Codex).await?;
                    let opened = session.open_side(None,side_id.clone(),params.save.unwrap_or(true)).await;
                    crate::release_session_launch(state,&side_id).await;
                    let (view,_) = opened.map_err(failure)?;
                    let side = session.side_session(&side_id).await.map_err(failure)?;
                    let saved = side.saved_side_parent().is_some();
                    if saved {
                        let record = state.durable_store.lock().await.record_saved_side(&params.session_id,
                            &view.snapshot, &side.agent(), side.native_session_id().to_owned(),true);
                        if let Err(error) = record {
                            let cleanup = side.discard_unused_saved_side().await;
                            session.close_side(&side_id).await.map_err(failure)?;
                            return Err(failure(format!("Could not index saved side {side_id} (native {}): {error}. No question was submitted. {}",side.native_session_id(),
                                match cleanup { Ok(()) => "The unused new native side was deleted.".to_owned(), Err(reason) => format!("Native cleanup could not be confirmed; inspect native {} before retrying: {reason}",side.native_session_id()) })));
                        }
                        state.sessions.lock().await.insert(side_id.clone(),SessionHandle::Codex(side.clone()));
                    }
                    let turn = if let Some(prompt) = params.prompt {
                        match side.send_side_prompt(prompt).await {
                            Ok(turn) => Some(turn),
                            Err(error) => {
                                if !saved { session.close_side(&side_id).await.map_err(failure)?; }
                                return Err(failure(format!("{error}. {}",if saved {format!("Saved side {side_id} was retained; inspect it before retrying.")} else {"The temporary side was closed.".into()})));
                            }
                        }
                    } else { None };
                    Ok((side.side_view(0).await.map_err(failure)?,turn))
                },
                Parent::Antigravity(session) => {
                    if let Some(prompt) = &params.prompt {
                        crate::codex_session::side::validate_prompt(prompt).map_err(failure)?;
                    }
                    ensure_no_live_saved_side(state, &params.session_id).await?;
                    let side_id = SessionId::new();
                    crate::reserve_session_launch(
                        state,
                        side_id.clone(),
                        synchord_protocol::AgentKind::Antigravity,
                    )
                    .await?;
                    let opened = session.open_side(side_id.clone()).await;
                    crate::release_session_launch(state, &side_id).await;
                    let side = opened.map_err(failure)?;
                    let snapshot = side.snapshot().await;
                    let record = state.durable_store.lock().await.record_saved_side(
                        &params.session_id,
                        &snapshot,
                        &side.agent(),
                        side.native_session_id().to_owned(),
                        true,
                    );
                    if let Err(error) = record {
                        let cleanup = side.discard_unused_saved_side().await;
                        return Err(failure(format!(
                            "Could not index saved side {side_id} (native {}): {error}. No question was submitted. {}",
                            side.native_session_id(),
                            match cleanup {
                                Ok(()) => "The unused new native side was deleted.".to_owned(),
                                Err(reason) => format!(
                                    "Native cleanup could not be confirmed; inspect native {} before retrying: {reason}",
                                    side.native_session_id()
                                ),
                            }
                        )));
                    }
                    state.sessions.lock().await.insert(
                        side_id.clone(),
                        SessionHandle::AntigravityServer(side.clone()),
                    );
                    crate::conversation_titles::watch(state, &side_id, true);
                    let turn = if let Some(prompt) = params.prompt {
                        match side.send_side_prompt(prompt).await {
                            Ok(turn) => Some(turn),
                            Err(error) => {
                                return Err(failure(format!(
                                    "{error}. Saved side {side_id} was retained; inspect it before retrying."
                                )));
                            }
                        }
                    } else {
                        None
                    };
                    let view = crate::saved_sides::view(state, &params.session_id, &side_id, 0)
                        .await
                        .map_err(|e| e.1);
                    view.map(|view| (view, turn))
                }
                Parent::Grok(session) => crate::side_questions::open(&session, params.prompt).await,
                Parent::Claude(session) => {
                    crate::side_questions::open(&session, params.prompt).await
                }
                Parent::Muse(session) => session.open_side(params.prompt).await,
            }
            .map_err(failure)?;
            value(SideConversationResponse { side, turn_id })
        }
        "session.side.read" => {
            let params: ReadSideConversationParams = parse(params)?;
            if crate::saved_sides::stored(state, &params.session_id, &params.side_session_id)
                .await?
                .is_some()
            {
                return value(SideConversationResponse {
                    side: crate::saved_sides::view(
                        state,
                        &params.session_id,
                        &params.side_session_id,
                        params.after_seq,
                    )
                    .await?,
                    turn_id: None,
                });
            }
            if let Some(record) =
                crate::saved_sides::legacy::find(state, &params.session_id, &params.side_session_id)
                    .await?
                && (!crate::saved_sides::legacy::is_current(
                    state,
                    &params.session_id,
                    &params.side_session_id,
                )
                .await
                    || !state.sessions.lock().await.contains_key(&params.session_id))
            {
                return value(SideConversationResponse {
                    side: record.view(params.after_seq),
                    turn_id: None,
                });
            }
            let side = match parent(state, &params.session_id).await? {
                Parent::Codex(session) => {
                    session
                        .side_session(&params.side_session_id)
                        .await
                        .map_err(failure)?
                        .side_view(params.after_seq)
                        .await
                }
                Parent::Antigravity(_) => Err("Saved side not found.".into()),
                Parent::Grok(session) => {
                    crate::side_questions::read(&session, &params.side_session_id, params.after_seq)
                        .await
                }
                Parent::Claude(session) => {
                    crate::side_questions::read(&session, &params.side_session_id, params.after_seq)
                        .await
                }
                Parent::Muse(session) => {
                    session
                        .read_side(&params.side_session_id, params.after_seq)
                        .await
                }
            }
            .map_err(failure)?;
            value(SideConversationResponse {
                side,
                turn_id: None,
            })
        }
        "session.side.startTurn" => {
            let params: StartSideTurnParams = parse(params)?;
            if crate::saved_sides::stored(state, &params.session_id, &params.side_session_id)
                .await?
                .is_some()
            {
                let side = state
                    .sessions
                    .lock()
                    .await
                    .get(&params.side_session_id)
                    .cloned();
                let turn_id = match side {
                    Some(SessionHandle::Codex(side)) => side.send_side_prompt(params.prompt).await,
                    Some(SessionHandle::AntigravityServer(side)) => {
                        side.send_side_prompt(params.prompt).await
                    }
                    Some(_) | None => {
                        return Err(failure("Reopen the saved side before sending a question; its parent does not need to be running.".into()));
                    }
                }
                .map_err(failure)?;
                return value(StartTurnResponse { turn_id });
            }
            if crate::saved_sides::legacy::find(state, &params.session_id, &params.side_session_id)
                .await?
                .is_some()
                && !crate::saved_sides::legacy::is_current(
                    state,
                    &params.session_id,
                    &params.side_session_id,
                )
                .await
            {
                return Err(failure(
                    "Reopen this saved side before asking another question.".into(),
                ));
            }
            let turn_id = match parent(state, &params.session_id).await? {
                Parent::Codex(session) => {
                    session
                        .side_session(&params.side_session_id)
                        .await
                        .map_err(failure)?
                        .send_side_prompt(params.prompt)
                        .await
                }
                Parent::Antigravity(_) => Err("Saved side not found.".into()),
                Parent::Grok(session) => {
                    crate::side_questions::ask(&session, &params.side_session_id, params.prompt)
                        .await
                }
                Parent::Claude(session) => {
                    crate::side_questions::ask(&session, &params.side_session_id, params.prompt)
                        .await
                }
                Parent::Muse(session) => {
                    session
                        .start_side_turn(&params.side_session_id, params.prompt)
                        .await
                }
            }
            .map_err(failure)?;
            value(StartTurnResponse { turn_id })
        }
        "session.side.cancelTurn" => {
            let params: CancelSideTurnParams = parse(params)?;
            if crate::saved_sides::stored(state, &params.session_id, &params.side_session_id)
                .await?
                .is_some()
            {
                let side = state
                    .sessions
                    .lock()
                    .await
                    .get(&params.side_session_id)
                    .cloned();
                return value(CancelTurnResponse {
                    cancelled: if let Some(side) = side {
                        side.cancel_turn(&params.turn_id).await.map_err(failure)?
                    } else {
                        false
                    },
                });
            }
            if crate::saved_sides::legacy::find(state, &params.session_id, &params.side_session_id)
                .await?
                .is_some()
                && (!crate::saved_sides::legacy::is_current(
                    state,
                    &params.session_id,
                    &params.side_session_id,
                )
                .await
                    || !state.sessions.lock().await.contains_key(&params.session_id))
            {
                return value(CancelTurnResponse { cancelled: false });
            }
            let cancelled = match parent(state, &params.session_id).await? {
                Parent::Codex(session) => {
                    session
                        .side_session(&params.side_session_id)
                        .await
                        .map_err(failure)?
                        .cancel_turn(&params.turn_id)
                        .await
                }
                Parent::Antigravity(_) => Err("Saved side not found.".into()),
                Parent::Grok(session) => {
                    crate::side_questions::cancel(
                        &session,
                        &params.side_session_id,
                        &params.turn_id,
                    )
                    .await
                }
                Parent::Claude(session) => {
                    crate::side_questions::cancel(
                        &session,
                        &params.side_session_id,
                        &params.turn_id,
                    )
                    .await
                }
                Parent::Muse(session) => {
                    session
                        .cancel_side_turn(&params.side_session_id, &params.turn_id)
                        .await
                }
            }
            .map_err(failure)?;
            value(CancelTurnResponse { cancelled })
        }
        "session.side.close" => {
            let params: CloseSideConversationParams = parse(params)?;
            if crate::saved_sides::stored(state, &params.session_id, &params.side_session_id)
                .await?
                .is_some()
            {
                return value(CloseSessionResponse {
                    closed: crate::saved_sides::close(state, &params.side_session_id).await,
                });
            }
            if crate::saved_sides::legacy::find(state, &params.session_id, &params.side_session_id)
                .await?
                .is_some()
            {
                return value(CloseSessionResponse {
                    closed: crate::saved_sides::legacy::close(
                        state,
                        &params.session_id,
                        &params.side_session_id,
                    )
                    .await?,
                });
            }
            let closed = match parent(state, &params.session_id).await? {
                Parent::Codex(session) => session.close_side(&params.side_session_id).await,
                Parent::Antigravity(_) => Ok(false),
                Parent::Grok(session) => {
                    crate::side_questions::close(&session, &params.side_session_id).await
                }
                Parent::Claude(session) => {
                    crate::side_questions::close(&session, &params.side_session_id).await
                }
                Parent::Muse(session) => session.close_side(&params.side_session_id).await,
            }
            .map_err(failure)?;
            value(CloseSessionResponse { closed })
        }
        _ => Err((-32601, "Unknown side conversation method".into())),
    }
}
