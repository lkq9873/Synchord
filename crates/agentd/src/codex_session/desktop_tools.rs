//! Native Codex dynamic tools mapped to the desktop-owned tool protocol.
use super::*;
use crate::desktop_tools::DesktopTool;
use synchord_protocol::{AgentKind, DesktopToolContext};

pub(super) type CallKey = (String, String, String);

/// Native callbacks in flight, independently owned even in one parent turn.
#[derive(Clone, Default)]
pub(super) struct Owners(Arc<Mutex<HashMap<ApprovalId, Owner>>>);

#[derive(Clone)]
struct Owner {
    thread: String,
    turn: String,
    root_turn: String,
    subagent: Option<String>,
}

fn tool_of(session: &CodexSession, params: &Value) -> Option<DesktopTool> {
    if params
        .get("namespace")
        .is_some_and(|value| !value.is_null())
    {
        return None;
    }
    let tool = params["tool"]
        .as_str()
        .and_then(DesktopTool::of_call)
        .filter(|tool| params["tool"] == tool.name())?;
    session
        .desktop_tools
        .offered()
        .any(|offered| offered == tool)
        .then_some(tool)
}

fn failed(message: impl ToString) -> Value {
    json!({"success":false,"contentItems":[{"type":"inputText","text":message.to_string()}]})
}

fn active_child(session: &CodexSession, thread: &str, turn: &str, root_turn: &str) -> bool {
    session
        .hold
        .host()
        .family(&session.native_thread_id)
        .iter()
        .any(|(id, active)| id == thread && active.as_deref() == Some(turn))
        && session.hold.host().turn_root(thread, turn).as_deref() == Some(root_turn)
}

async fn owner(
    session: &CodexSession,
    params: &Value,
    current: &Option<ActiveTurn>,
) -> Option<Owner> {
    if session.closing.load(Ordering::Relaxed) || session.cancel_requested.lock().await.is_some() {
        return None;
    }
    let current = current.as_ref()?;
    let root_turn = current.native_id.as_deref()?;
    let thread = params["threadId"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 256)?;
    let turn = params["turnId"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 256)?;
    let subagent = if thread == session.native_thread_id.as_ref() {
        if current.native_id.as_deref() != Some(turn) {
            return None;
        }
        None
    } else {
        if !active_child(session, thread, turn, root_turn) {
            return None;
        }
        // Routing's single-inbox fallback is not authorization. Check native
        // spawn provenance all the way to this conversation, without resume.
        Some(session.desktop_subagent_label(thread).await.ok()?)
    };
    Some(Owner {
        thread: thread.into(),
        turn: turn.into(),
        root_turn: root_turn.into(),
        subagent,
    })
}

async fn live(session: &CodexSession, context: &DesktopToolContext, owner: &Owner) -> bool {
    if session.closing.load(Ordering::Relaxed)
        || session.cancel_requested.lock().await.as_ref() == Some(&context.turn_id)
    {
        return false;
    }
    let current = session.current_turn.lock().await;
    current.as_ref().is_some_and(|turn| {
        turn.synchord_id == context.turn_id
            && turn.native_id.as_deref() == Some(owner.root_turn.as_str())
            && if owner.thread == session.native_thread_id.as_ref() {
                turn.native_id.as_deref() == Some(owner.turn.as_str())
            } else {
                active_child(session, &owner.thread, &owner.turn, &owner.root_turn)
            }
    })
}

/// A child ending withdraws only its own waits, not a sibling's or parent's.
pub(super) async fn cancel_child_turn(session: &CodexSession, thread: &str, turn: Option<&str>) {
    let Some(turn) = turn else {
        return;
    };
    let ids: Vec<ApprovalId> = session
        .desktop_tool_owners
        .0
        .lock()
        .await
        .iter()
        .filter(|(_, owner)| owner.thread == thread && owner.turn == turn)
        .map(|(id, _)| id.clone())
        .collect();
    let mut pending = session.pending_tool_calls.lock().await;
    for id in ids {
        if let Some(cancel) = pending.remove(&id) {
            let _ = cancel.send(());
        }
    }
}

pub(super) async fn dispatch(session: &CodexSession, request: synchord_protocol::RpcRequest) {
    let Some(tool) = tool_of(session, &request.params) else {
        let _ = session
            .rpc
            .respond_success(
                request.id,
                failed("This dynamic tool is not supported by Synchord."),
            )
            .await;
        return;
    };
    let noun = tool.noun();
    let turn = session.current_turn.lock().await.clone();
    let Some(owner) = owner(session, &request.params, &turn).await else {
        let _ = session
            .rpc
            .respond_success(
                request.id,
                failed(format!("The {noun} call has no active, supported owner.")),
            )
            .await;
        return;
    };
    let operation = tool.operation(request.params["arguments"].clone());
    let call_id = request.params["callId"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 256);
    let error = if let Err(error) = &operation {
        Some(error.clone())
    } else if let Some(call_id) = call_id {
        let key = (owner.thread.clone(), owner.turn.clone(), call_id.to_owned());
        let mut calls = session.desktop_calls.lock().await;
        let made = calls.values().filter(|made| **made == tool).count();
        if made >= tool.turn_limit() || calls.contains_key(&key) {
            Some(format!(
                "The {noun} call is duplicated or exceeds the turn limit."
            ))
        } else {
            calls.insert(key, tool);
            None
        }
    } else {
        Some(format!("The {noun} call has no valid call ID."))
    };
    if let Some(error) = error {
        let _ = session.rpc.respond_success(request.id, failed(error)).await;
        return;
    }
    let context = DesktopToolContext {
        request_id: ApprovalId::new(),
        session_id: session.id().await,
        turn_id: turn.expect("validated parent turn").synchord_id,
    };
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
    session
        .pending_tool_calls
        .lock()
        .await
        .insert(context.request_id.clone(), cancel_tx);
    session
        .desktop_tool_owners
        .0
        .lock()
        .await
        .insert(context.request_id.clone(), owner.clone());
    let session = session.clone();
    tokio::spawn(async move {
        let answer = tokio::select! {
            biased;
            _ = cancel_rx => failed(format!("The {noun} operation was cancelled.")),
            result = execute(&session, tool, &context, &owner, operation.expect("validated operation")) => result.unwrap_or_else(failed)
        };
        crate::desktop_tools::cleanup(&session.desktop, tool, &context).await;
        session
            .pending_tool_calls
            .lock()
            .await
            .remove(&context.request_id);
        session
            .desktop_tool_owners
            .0
            .lock()
            .await
            .remove(&context.request_id);
        let _ = session.rpc.respond_success(request.id, answer).await;
    });
}

async fn execute(
    session: &CodexSession,
    tool: DesktopTool,
    context: &DesktopToolContext,
    owner: &Owner,
    operation: Value,
) -> Result<Value, String> {
    let noun = tool.noun();
    let check = || async move {
        if live(session, context, owner).await {
            Ok(owner.subagent.clone())
        } else {
            Err(format!("The {noun} call's turn ended."))
        }
    };
    check().await?;
    // Read at the call: a mode changed mid-conversation counts from then.
    let full_access = crate::full_access::in_full_access(
        AgentKind::Codex,
        &session.snapshot.lock().await.config_options,
    );
    let result = crate::desktop_tools::execute_checked(
        &session.desktop,
        tool,
        context,
        operation,
        &session.desktop_grants,
        full_access,
        |kind| session.emit(Some(context.turn_id.clone()), kind),
        &check,
    )
    .await?;
    check().await?;
    let mut content = vec![json!({"type":"inputText","text":result.text})];
    if let Some(image) = result.image_data_url {
        content.push(json!({"type":"inputImage","imageUrl":image}));
    }
    Ok(json!({"success":result.success,"contentItems":content}))
}
