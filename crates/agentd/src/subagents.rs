//! Parent-scoped child views. Never ensure-live, focus or change approval ownership.
use std::{sync::Arc, time::Duration};

use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use synchord_protocol::{
    ListSubagentsParams, ReadSubagentParams, RpcClient, RpcRequest, SessionId,
};

use crate::{ServerState, session::SessionHandle};

type Error = (i32, String);

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    let result = {
        let _lifecycle = state.session_lifecycle.lock().await;
        tokio::time::timeout(
            Duration::from_secs(10),
            dispatch(state, &request.method, request.params),
        )
        .await
        .unwrap_or_else(|_| {
            Err((
                -32000,
                "The subagent read timed out; retry to refresh it.".into(),
            ))
        })
    };
    match result {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err((code, message)) => client.respond_error(request.id, code, message).await?,
    }
    Ok(true)
}

fn parse<T: DeserializeOwned>(params: Value) -> Result<T, Error> {
    serde_json::from_value(params)
        .map_err(|e| (-32602, format!("Invalid subagent parameters: {e}")))
}

fn value<T: Serialize>(result: Result<T, String>) -> Result<Value, Error> {
    serde_json::to_value(result.map_err(|e| (-32000, e))?).map_err(|e| (-32603, e.to_string()))
}

async fn read(state: &ServerState, id: &SessionId, child: Option<&str>) -> Result<Value, Error> {
    let live = state.sessions.lock().await.get(id).cloned();
    match live {
        Some(SessionHandle::Codex(session)) => {
            return match child {
                Some(child) => value(session.read_subagent(child).await),
                None => value(session.list_subagents().await),
            };
        }
        Some(SessionHandle::Claude(session)) => {
            return match child {
                Some(child) => value(session.read_subagent(child).await),
                None => value(session.list_subagents().await),
            };
        }
        Some(SessionHandle::Acp(session))
            if session.agent().id == synchord_protocol::AgentKind::Grok =>
        {
            return match child {
                Some(child) => value(session.read_subagent(child).await),
                None => value(session.list_subagents().await),
            };
        }
        Some(SessionHandle::MuseMsp(session)) => {
            return match child {
                Some(child) => value(session.read_subagent(child).await),
                None => value(session.list_subagents().await),
            };
        }
        Some(_) => {
            return Err((
                -32000,
                "Subagent views are unavailable for this Agent transport.".into(),
            ));
        }
        None => {}
    }
    let (root, session) = {
        let store = state.durable_store.lock().await;
        (
            store.root().to_path_buf(),
            store
                .session(id)
                .cloned()
                .ok_or((-32001, "Conversation not found.".to_owned()))?,
        )
    };
    if session.agent == synchord_protocol::AgentKind::Claude
        && session.effective_transport() == synchord_protocol::SessionTransport::Native
    {
        return crate::claude_session::subagents::recorded(
            &root,
            id,
            &session.native_session_id,
            child,
        )
        .map_err(|error| (-32000, error));
    }
    if session.agent == synchord_protocol::AgentKind::Grok
        && session.effective_transport() == synchord_protocol::SessionTransport::Acp
    {
        return crate::acp_session::grok_subagents::recorded(
            &root,
            id,
            &session.native_session_id,
            child,
        )
        .map_err(|error| (-32000, error));
    }
    if session.agent == synchord_protocol::AgentKind::Muse
        && session.effective_transport() == synchord_protocol::SessionTransport::Msp
    {
        return crate::muse_msp_subagents::recorded(&root, id, &session.native_session_id, child)
            .map_err(|error| (-32000, error));
    }
    Err((
        -32000,
        "Subagent views require a native Codex, Claude Code, Grok Build or Muse Code conversation."
            .into(),
    ))
}

async fn dispatch(state: &ServerState, method: &str, params: Value) -> Result<Value, Error> {
    match method {
        "session.subagents.list" => {
            let params: ListSubagentsParams = parse(params)?;
            read(state, &params.session_id, None).await
        }
        "session.subagents.read" => {
            let params: ReadSubagentParams = parse(params)?;
            crate::native_history::validate_opaque(&params.subagent_id, "subagent id", 256)
                .map_err(|e| (-32602, e))?;
            read(state, &params.session_id, Some(&params.subagent_id)).await
        }
        _ => Err((-32601, "Unknown subagent method".into())),
    }
}
