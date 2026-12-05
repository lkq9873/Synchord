//! `session.experimentalFeatures.read` and `.set`: Codex's `/experimental`,
//! read from and saved through the conversation's live Codex. No implicit
//! session start.
use std::sync::Arc;

use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use synchord_protocol::{
    RpcClient, RpcRequest, SessionExperimentalFeaturesParams, SessionExperimentalFeaturesResponse,
    SessionId, SetExperimentalFeaturesParams,
};

use crate::{ServerState, codex_session::CodexSession, session::SessionHandle};

type Error = (i32, String);

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    // Config writes serialize across the conversations of the shared host.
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
    serde_json::from_value(value).map_err(|error| {
        (
            -32602,
            format!("Invalid experimental feature parameters: {error}"),
        )
    })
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
            "Experimental features are Codex's; this conversation is another Agent's.".into(),
        )),
        None => Err((
            -32001,
            "Live Codex conversation not found; open it before switching its features.".into(),
        )),
    }
}

async fn dispatch(state: &ServerState, method: &str, params: Value) -> Result<Value, Error> {
    let features = match method {
        "session.experimentalFeatures.read" => {
            let params: SessionExperimentalFeaturesParams = parse(params)?;
            session(state, &params.session_id)
                .await?
                .experimental_features()
                .await
        }
        "session.experimentalFeatures.set" => {
            let params: SetExperimentalFeaturesParams = parse(params)?;
            session(state, &params.session_id)
                .await?
                .set_experimental_features(params.enablement)
                .await
        }
        _ => return Err((-32601, format!("Unknown method {method}"))),
    }
    .map_err(|error| (-32000, error))?;
    value(SessionExperimentalFeaturesResponse { features })
}
