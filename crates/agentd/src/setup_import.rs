//! `session.import.detect` and `.run`: Codex's `/import` of Claude Code's
//! setup, through the conversation's live Codex. Nothing is imported until
//! the person chooses it. No implicit session start.
use std::sync::Arc;

use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use synchord_protocol::{
    RpcClient, RpcRequest, RunImportParams, RunImportResponse, SessionId,
    SessionImportItemsResponse, SessionImportParams,
};

use crate::{ServerState, codex_session::CodexSession, session::SessionHandle};

type Error = (i32, String);

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    match dispatch(state, &request.method, request.params).await {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err((code, message)) => client.respond_error(request.id, code, message).await?,
    }
    Ok(true)
}

fn parse<T: DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_json::from_value(value)
        .map_err(|error| (-32602, format!("Invalid import parameters: {error}")))
}

fn value<T: Serialize>(result: T) -> Result<Value, Error> {
    serde_json::to_value(result).map_err(|error| (-32603, error.to_string()))
}

async fn session(state: &ServerState, id: &SessionId) -> Result<CodexSession, Error> {
    let handle = state.sessions.lock().await.get(id).cloned();
    match handle {
        Some(SessionHandle::Codex(session)) => Ok(session),
        Some(_) => Err((
            -32000,
            "Importing Claude Code's setup is Codex's; this conversation is another Agent's."
                .into(),
        )),
        None => Err((
            -32001,
            "Live Codex conversation not found; open it before importing.".into(),
        )),
    }
}

async fn dispatch(state: &ServerState, method: &str, params: Value) -> Result<Value, Error> {
    match method {
        "session.import.detect" => {
            let params: SessionImportParams = parse(params)?;
            let items = session(state, &params.session_id)
                .await?
                .import_items()
                .await
                .map_err(|error| (-32000, error))?;
            value(SessionImportItemsResponse { items })
        }
        "session.import.run" => {
            let params: RunImportParams = parse(params)?;
            let results = session(state, &params.session_id)
                .await?
                .run_import(params.items)
                .await
                .map_err(|error| (-32000, error))?;
            value(RunImportResponse { results })
        }
        _ => Err((-32601, format!("Unknown method {method}"))),
    }
}
