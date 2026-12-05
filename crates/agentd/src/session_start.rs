//! Start-time options use the requested workspace and explicit transport.
use synchord_protocol::{
    AgentKind, ReadSessionStartOptionsParams, ReadSessionStartOptionsResponse,
};
pub(crate) async fn request(
    client: &synchord_protocol::RpcClient,
    request: synchord_protocol::RpcRequest,
) -> crate::RequestOutcome {
    let params: ReadSessionStartOptionsParams = match serde_json::from_value(request.params) {
        Ok(p) => p,
        Err(e) => {
            client
                .respond_error(request.id, -32602, format!("invalid params: {e}"))
                .await?;
            return Ok(true);
        }
    };
    if let Err(error) = crate::session::resolve_transport(params.agent, params.transport) {
        client.respond_error(request.id, -32602, error).await?;
        return Ok(true);
    }
    let result = match params.agent {
        AgentKind::Claude => {
            crate::claude_session::choices::catalog(std::path::Path::new(
                params.workspace_path.as_str(),
            ))
            .await
        }
        AgentKind::Antigravity => {
            crate::antigravity_server::start_options(&params.workspace_path).await
        }
        AgentKind::Grok => crate::acp_session::grok_agents::start_options(std::path::Path::new(
            params.workspace_path.as_str(),
        )),
        _ => Ok(Vec::new()),
    };
    match result {
        Ok(options) => {
            client
                .respond_success(
                    request.id,
                    serde_json::to_value(ReadSessionStartOptionsResponse { options })?,
                )
                .await?
        }
        Err(error) => client.respond_error(request.id, -32000, error).await?,
    }
    Ok(true)
}
