//! The extension RPCs, kept out of the request dispatcher: their futures are
//! large, and inline they widened every request's stack frame until a debug
//! build's review requests overflowed a worker's stack.

use std::{future::Future, pin::Pin, sync::Arc};

use serde::de::DeserializeOwned;
use serde_json::Value;
use synchord_protocol::{
    AddMcpServerParams, AgentKind, AgentPath, ApplyExtensionActionParams, ChangeMarketplaceParams,
    ConfigurePluginParams, ImportPluginsParams, InstallPluginFolderParams, InstallPluginParams,
    ReadAgentExtensionsParams, ReadPluginCatalogParams, ReadPluginOptionsParams, RpcClient,
    RpcRequest, SessionId, TurnStatus,
};

use crate::{ServerState, runtime_is_live, session::SessionHandle, session_handles};

type Handled = Result<bool, Box<dyn std::error::Error + Send + Sync>>;
type Error = (i32, String);

/// Boxed where it is built, so the dispatcher holds only a pointer.
pub(crate) fn handle_request(
    client: RpcClient,
    state: Arc<ServerState>,
    request: RpcRequest,
) -> Pin<Box<dyn Future<Output = Handled> + Send>> {
    Box::pin(async move {
        let result = match request.method.as_str() {
            "agent.extensions" => read(&state, request.params).await,
            "agent.extension.apply" => apply(&state, &client, request.params).await,
            "agent.mcp.add" => add_mcp(&state, request.params).await,
            "agent.plugins.catalog" => catalog(&state, request.params).await,
            "agent.plugin.install" => install_plugin(&state, request.params).await,
            "agent.plugin.options" => plugin_options(&state, request.params).await,
            "agent.plugin.configure" => configure_plugin(&state, request.params).await,
            "agent.plugin.installFolder" => install_plugin_folder(&state, request.params).await,
            "agent.plugin.import" => import_plugins(&state, request.params).await,
            "agent.plugin.marketplace" => change_marketplace(&state, request.params).await,
            "agent.plugins.reload" => reload_plugins(&state, request.params).await,
            _ => Err((-32601, "Unknown extension method.".into())),
        };
        match result {
            Ok(value) => client.respond_success(request.id, value).await?,
            Err((code, message)) => client.respond_error(request.id, code, message).await?,
        }
        Ok(true)
    })
}

fn parse<T: DeserializeOwned>(value: Value, invalid: &str) -> Result<T, Error> {
    serde_json::from_value(value).map_err(|_| (-32602, invalid.to_owned()))
}

fn value(result: impl serde::Serialize) -> Result<Value, Error> {
    serde_json::to_value(result).map_err(|error| (-32603, error.to_string()))
}

const MISMATCHED: &str = "The requested live conversation does not match this Agent and workspace.";

/// The live conversation a reading is for, when one is named.
async fn live_conversation(
    state: &Arc<ServerState>,
    agent: AgentKind,
    session_id: Option<&SessionId>,
    workspace: &AgentPath,
) -> Result<Option<SessionHandle>, Error> {
    let Some(id) = session_id else {
        return Ok(None);
    };
    let session = state.sessions.lock().await.get(id).cloned();
    let matches = match &session {
        Some(session) => {
            let snapshot = session.snapshot().await;
            session.agent().id == agent
                && snapshot.workspace_path == *workspace
                && runtime_is_live(&snapshot.runtime)
        }
        None => false,
    };
    if !matches {
        return Err((-32602, MISMATCHED.into()));
    }
    Ok(session)
}

async fn read(state: &Arc<ServerState>, params: Value) -> Result<Value, Error> {
    let params: ReadAgentExtensionsParams = serde_json::from_value(params)
        .map_err(|error| (-32602, format!("invalid params: {error}")))?;
    let live = live_conversation(
        state,
        params.agent,
        params.session_id.as_ref(),
        &params.workspace_path,
    )
    .await?;
    value(super::read(params, live, state.desktop_tools()).await)
}

async fn catalog(state: &Arc<ServerState>, params: Value) -> Result<Value, Error> {
    let params: ReadPluginCatalogParams = parse(params, "Invalid plugin catalog request.")?;
    let live = live_conversation(
        state,
        params.agent,
        params.session_id.as_ref(),
        &params.workspace_path,
    )
    .await?;
    value(super::plugins::catalog(params, live).await)
}

async fn install_plugin(state: &Arc<ServerState>, params: Value) -> Result<Value, Error> {
    let params: InstallPluginParams = parse(params, "Invalid plugin.")?;
    let _lifecycle = state.session_lifecycle.lock().await;
    let live = quiet_agent(
        state,
        params.agent,
        params.session_id.as_ref(),
        &params.workspace_path,
    )
    .await?;
    let result = super::plugins::install(params, live, state.desktop_tools())
        .await
        .map_err(|error| (-32002, error))?;
    value(result)
}

async fn plugin_options(state: &Arc<ServerState>, params: Value) -> Result<Value, Error> {
    let params: ReadPluginOptionsParams = parse(params, "Invalid plugin.")?;
    live_conversation(
        state,
        params.agent,
        params.session_id.as_ref(),
        &params.workspace_path,
    )
    .await?;
    let result = super::plugins::options(params)
        .await
        .map_err(|error| (-32002, error))?;
    value(result)
}

async fn configure_plugin(state: &Arc<ServerState>, params: Value) -> Result<Value, Error> {
    let params: ConfigurePluginParams = parse(params, "Invalid plugin settings.")?;
    let _lifecycle = state.session_lifecycle.lock().await;
    quiet_agent(
        state,
        params.agent,
        params.session_id.as_ref(),
        &params.workspace_path,
    )
    .await?;
    let result = super::plugins::configure(params)
        .await
        .map_err(|error| (-32002, error))?;
    value(result)
}

async fn install_plugin_folder(state: &Arc<ServerState>, params: Value) -> Result<Value, Error> {
    let params: InstallPluginFolderParams = parse(params, "Invalid plugin folder.")?;
    let _lifecycle = state.session_lifecycle.lock().await;
    let live = quiet_agent(
        state,
        params.agent,
        params.session_id.as_ref(),
        &params.workspace_path,
    )
    .await?;
    let result = super::plugins::install_folder(params, live, state.desktop_tools())
        .await
        .map_err(|error| (-32002, error))?;
    value(result)
}

async fn import_plugins(state: &Arc<ServerState>, params: Value) -> Result<Value, Error> {
    let params: ImportPluginsParams = parse(params, "Invalid plugin import request.")?;
    let _lifecycle = state.session_lifecycle.lock().await;
    let live = quiet_agent(
        state,
        params.agent,
        params.session_id.as_ref(),
        &params.workspace_path,
    )
    .await?;
    let result = super::plugins::import(params, live, state.desktop_tools())
        .await
        .map_err(|error| (-32002, error))?;
    value(result)
}

async fn change_marketplace(state: &Arc<ServerState>, params: Value) -> Result<Value, Error> {
    let params: ChangeMarketplaceParams = parse(params, "Invalid marketplace change.")?;
    let _lifecycle = state.session_lifecycle.lock().await;
    let live = quiet_agent(
        state,
        params.agent,
        params.session_id.as_ref(),
        &params.workspace_path,
    )
    .await?;
    let result = super::plugins::change_marketplace(params, live, state.desktop_tools())
        .await
        .map_err(|error| (-32002, error))?;
    value(result)
}

/// The conversation an extension change is made in, when one is named, once
/// this Agent is quiet: a plugin or tool must not disappear underneath an
/// admitted turn or background work. Called under the lifecycle lock.
async fn quiet_agent(
    state: &Arc<ServerState>,
    agent: AgentKind,
    session_id: Option<&SessionId>,
    workspace: &AgentPath,
) -> Result<Option<SessionHandle>, Error> {
    let mut live = None;
    let mut busy = state
        .launching
        .lock()
        .await
        .values()
        .any(|launching| *launching == agent);
    for (id, session) in session_handles(state).await {
        if session.agent().id != agent {
            continue;
        }
        let snapshot = session.snapshot().await;
        busy |= snapshot
            .turns
            .iter()
            .any(|turn| turn.status == TurnStatus::Running)
            || snapshot.tasks.as_ref().is_some_and(|tasks| {
                tasks.observing && tasks.live_background.iter().any(|task| !task.ambient)
            });
        if session_id == Some(&id)
            && snapshot.workspace_path == *workspace
            && runtime_is_live(&snapshot.runtime)
        {
            live = Some(session);
        }
    }
    if session_id.is_some() && live.is_none() {
        return Err((-32602, MISMATCHED.into()));
    }
    if busy {
        return Err((
            -32002,
            "Finish this Agent's active turns and background tasks before changing its extensions."
                .into(),
        ));
    }
    Ok(live)
}

async fn apply(
    state: &Arc<ServerState>,
    client: &RpcClient,
    params: Value,
) -> Result<Value, Error> {
    let params: ApplyExtensionActionParams = parse(params, "Invalid extension operation.")?;
    // Serialize with native conversation admission and close.
    let _lifecycle = state.session_lifecycle.lock().await;
    let live = quiet_agent(
        state,
        params.agent,
        params.session_id.as_ref(),
        &params.workspace_path,
    )
    .await?;
    let result = super::management::apply(params, live, state.desktop_tools(), client.clone())
        .await
        .map_err(|error| (-32002, error))?;
    value(result)
}

async fn add_mcp(state: &Arc<ServerState>, params: Value) -> Result<Value, Error> {
    let params: AddMcpServerParams = parse(params, "Invalid MCP server.")?;
    let _lifecycle = state.session_lifecycle.lock().await;
    let live = quiet_agent(
        state,
        params.agent,
        params.session_id.as_ref(),
        &params.workspace_path,
    )
    .await?;
    let result = super::management::add_mcp(params, live, state.desktop_tools())
        .await
        .map_err(|error| (-32002, error))?;
    value(result)
}

async fn reload_plugins(state: &Arc<ServerState>, params: Value) -> Result<Value, Error> {
    let params: ReadAgentExtensionsParams = parse(params, "Invalid plugin reload.")?;
    if params.session_id.is_none() {
        return Err((
            -32602,
            "Name the conversation whose plugins to reload.".into(),
        ));
    }
    // Its tools change: not underneath a turn.
    let _lifecycle = state.session_lifecycle.lock().await;
    let live = quiet_agent(
        state,
        params.agent,
        params.session_id.as_ref(),
        &params.workspace_path,
    )
    .await?;
    let result = super::plugins::reload(params, live, state.desktop_tools())
        .await
        .map_err(|error| (-32002, error))?;
    value(result)
}
