//! Admission for memory controls. No implicit session start, focus or idle touch.
use std::sync::Arc;

use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use synchord_protocol::{
    ResetSessionMemoriesParams, ResetSessionMemoriesResponse, RpcClient, RpcRequest, SessionId,
    SessionMemoriesParams, SessionMemoriesResponse, UpdateSessionMemoriesParams,
};

use crate::{ServerState, codex_session::CodexSession, session::SessionHandle};

type Error = (i32, String);

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    // Global config writes must serialize across siblings on the shared host,
    // and a thread must not close/release halfway through its generation update.
    let result = {
        let _lifecycle = state.session_lifecycle.lock().await;
        dispatch(state, &request.method, request.params).await
    };
    match result {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err((code, message)) => client.respond_error(request.id, code, message).await?,
    }
    Ok(true)
}

fn parse<T: DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_json::from_value(value).map_err(|e| (-32602, format!("Invalid memory parameters: {e}")))
}

fn value<T: Serialize>(result: T) -> Result<Value, Error> {
    serde_json::to_value(result).map_err(|e| (-32603, e.to_string()))
}

fn failure(message: String) -> Error {
    (-32000, message)
}

async fn session(state: &ServerState, id: &SessionId) -> Result<CodexSession, Error> {
    let handle = state.sessions.lock().await.get(id).cloned();
    match handle {
        Some(SessionHandle::Codex(session)) => Ok(session),
        Some(_) => Err(failure(
            "Memory controls require a live native Codex conversation.".into(),
        )),
        None => Err((
            -32001,
            "Live Codex conversation not found; open it before using memory controls.".into(),
        )),
    }
}

async fn dispatch(state: &ServerState, method: &str, params: Value) -> Result<Value, Error> {
    match method {
        "session.memory.read" => {
            let params: synchord_protocol::ReadSessionMemoryParams = parse(params)?;
            let handle = state
                .sessions
                .lock()
                .await
                .get(&params.session_id)
                .cloned()
                .ok_or((
                    -32001,
                    "Conversation not found; open it before reading its memory.".into(),
                ))?;
            let snapshot = handle.snapshot().await;
            if !crate::runtime_is_live(&snapshot.runtime) {
                return Err(failure(
                    "Conversation is not running; reopen it before reading its memory.".into(),
                ));
            }
            let memory = handle.read_memory().await.map_err(failure)?;
            value(synchord_protocol::ReadSessionMemoryResponse { memory })
        }
        "session.memories.read" => {
            let params: SessionMemoriesParams = parse(params)?;
            let settings = session(state, &params.session_id)
                .await?
                .read_memories()
                .await
                .map_err(failure)?;
            value(SessionMemoriesResponse { settings })
        }
        "session.memories.enable" => {
            let params: SessionMemoriesParams = parse(params)?;
            value(
                session(state, &params.session_id)
                    .await?
                    .enable_memories()
                    .await
                    .map_err(failure)?,
            )
        }
        "session.memories.update" => {
            let params: UpdateSessionMemoriesParams = parse(params)?;
            if params.use_memories.is_none() && params.generate_memories.is_none() {
                return Err((-32602, "Choose a memory setting to update.".into()));
            }
            value(
                session(state, &params.session_id)
                    .await?
                    .update_memories(params.use_memories, params.generate_memories)
                    .await
                    .map_err(failure)?,
            )
        }
        "session.memories.reset" => {
            let params: ResetSessionMemoriesParams = parse(params)?;
            if !params.confirm {
                return Err((
                    -32602,
                    "Confirm resetting all Codex memories across conversations.".into(),
                ));
            }
            session(state, &params.session_id)
                .await?
                .reset_memories()
                .await
                .map_err(failure)?;
            value(ResetSessionMemoriesResponse { reset: true })
        }
        _ => Err((-32601, "Unknown memory method".into())),
    }
}
