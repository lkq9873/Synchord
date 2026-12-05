//! Codex's route to the team tool: a dynamic tool call answered by the
//! lead's port, owned by the turn that made it.
use super::*;

fn answer(text: impl Into<String>, is_error: bool) -> Value {
    json!({"success":!is_error,"contentItems":[{"type":"inputText","text":text.into()}]})
}

pub(super) async fn dispatch(session: &CodexSession, request: synchord_protocol::RpcRequest) {
    let turn = session.current_turn.lock().await.clone();
    let owned = !session.closing.load(Ordering::Relaxed)
        && request.params["threadId"].as_str() == Some(session.native_thread_id.as_ref())
        && turn.as_ref().is_some_and(|turn| {
            turn.native_id
                .as_deref()
                .is_some_and(|id| request.params["turnId"].as_str() == Some(id))
        })
        && session.cancel_requested.lock().await.is_none()
        && request
            .params
            .get("namespace")
            .is_none_or(|namespace| namespace.is_null());
    let Some(port) = session.team.clone().filter(|_| owned) else {
        let _ = session
            .rpc
            .respond_success(
                request.id,
                answer("The team call has no active, supported owner.", true),
            )
            .await;
        return;
    };
    // Answered when the turn ends or is cancelled, as a browser call is.
    let (cancel, cancelled) = tokio::sync::oneshot::channel();
    let key = ApprovalId::new();
    session
        .pending_tool_calls
        .lock()
        .await
        .insert(key.clone(), cancel);
    let session = session.clone();
    tokio::spawn(async move {
        let result = port
            .call(request.params["arguments"].clone(), async {
                let _ = cancelled.await;
            })
            .await;
        session.pending_tool_calls.lock().await.remove(&key);
        let _ = session
            .rpc
            .respond_success(request.id, answer(result.text, result.is_error))
            .await;
    });
}
