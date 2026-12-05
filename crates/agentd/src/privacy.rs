//! `session.privacy.*`: whether the conversation's Agent's vendor may keep
//! and train on the person's coding data. Grok Build only
//! (`acp_session/grok_privacy.rs`).
use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;
use synchord_protocol::{
    AgentKind, RpcClient, RpcRequest, SessionPrivacyParams, SetSessionPrivacyParams,
};

use crate::{ServerState, acp_session::AcpSession, session::SessionHandle};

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

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_json::from_value(value).map_err(|error| (-32602, format!("invalid params: {error}")))
}

fn value<T: Serialize>(result: T) -> Result<Value, Error> {
    serde_json::to_value(result).map_err(|error| (-32603, error.to_string()))
}

async fn grok(
    state: &ServerState,
    session: &synchord_protocol::SessionId,
) -> Result<AcpSession, Error> {
    match state.sessions.lock().await.get(session) {
        Some(SessionHandle::Acp(session)) if session.agent().id == AgentKind::Grok => {
            Ok(session.clone())
        }
        Some(_) => Err((
            -32602,
            "This Agent's coding data setting is not offered here.".to_owned(),
        )),
        None => Err((
            -32001,
            "Live conversation not found; open it first.".to_owned(),
        )),
    }
}

async fn dispatch(state: &ServerState, method: &str, params: Value) -> Result<Value, Error> {
    if method == "session.privacy.read" {
        let params: SessionPrivacyParams = parse(params)?;
        let session = grok(state, &params.session_id).await?;
        return value(
            session
                .grok_privacy()
                .await
                .map_err(|reason| (-32000, reason))?,
        );
    }
    let params: SetSessionPrivacyParams = parse(params)?;
    let session = grok(state, &params.session_id).await?;
    if !session
        .grok_privacy()
        .await
        .map_err(|reason| (-32000, reason))?
        .signed_in
    {
        return Err((
            -32602,
            "Sign in to Grok Build with an account to choose this.".to_owned(),
        ));
    }
    value(
        session
            .grok_set_privacy(params.coding_data_opted_in)
            .await
            .map_err(|reason| (-32000, reason))?,
    )
}
