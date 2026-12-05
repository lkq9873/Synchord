//! `session.agentSettings.*`: the conversation's Agent's own settings that
//! Synchord offers to change. Muse Code only (`muse_settings.rs`): every
//! key of its settings schema, contributor mode among them, which its
//! `/settings` changes in its terminal.
//! `session.claudeSettings.*` is Claude Code's own (`claude_settings.rs`):
//! the catalog of keys its settings files accept, the values in effect
//! for a conversation's folder, and one key written at a time to the
//! scope chosen, as its own `/config` changes them.
use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;
use synchord_protocol::{
    AgentKind, AgentSettingsParams, ClaudeSettingSource, ClaudeSettings, ClaudeSettingsParams,
    ClaudeSettingsWrite, RpcClient, RpcRequest, SessionAgentSettings, SessionAgentSettingsParams,
    SetAgentSettingParams, SetClaudeSettingParams, SetMuseSettingParams,
    SetSessionAgentSettingsParams,
};

use crate::{ServerState, agent_registry::launch_for, session::SessionHandle};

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

/// The setting is Muse's, not the conversation's: the conversation says
/// which Agent is meant, that it is open, and the mode its host was held to
/// when it started, if Synchord held it (`contributor_override`).
async fn muse(
    state: &ServerState,
    session: &synchord_protocol::SessionId,
) -> Result<Option<bool>, Error> {
    match state.sessions.lock().await.get(session) {
        Some(SessionHandle::MuseMsp(muse)) => Ok(muse.contributor_mode()),
        Some(_) => Err((
            -32602,
            "This Agent's own settings are not offered here.".to_owned(),
        )),
        None => Err((
            -32001,
            "Live conversation not found; open it first.".to_owned(),
        )),
    }
}

fn answered(
    snapshot: crate::muse_settings::SettingsSnapshot,
    conversation_contributor_mode: Option<bool>,
) -> SessionAgentSettings {
    SessionAgentSettings {
        contributor_mode: snapshot.contributor_mode(),
        conversation_contributor_mode,
        keys: snapshot.keys,
        values: snapshot.values,
    }
}

async fn dispatch(state: &ServerState, method: &str, params: Value) -> Result<Value, Error> {
    let path = || std::path::PathBuf::from(launch_for(AgentKind::Muse).command);
    if method == "session.agentSettings.read" {
        let params: SessionAgentSettingsParams = parse(params)?;
        let conversation_contributor_mode = muse(state, &params.session_id).await?;
        let snapshot = crate::muse_settings::read_settings(&path())
            .await
            .map_err(|reason| (-32000, reason))?;
        return value(answered(snapshot, conversation_contributor_mode));
    }
    if method == "session.agentSettings.setKey" {
        let params: SetMuseSettingParams = parse(params)?;
        let conversation_contributor_mode = muse(state, &params.session_id).await?;
        let snapshot = crate::muse_settings::write_setting(&path(), &params.key, params.value)
            .await
            .map_err(|reason| (-32000, reason))?;
        return value(answered(snapshot, conversation_contributor_mode));
    }
    let params: SetSessionAgentSettingsParams = parse(params)?;
    let conversation_contributor_mode = muse(state, &params.session_id).await?;
    crate::muse_settings::set_contributor_mode(&path(), params.contributor_mode)
        .await
        .map_err(|reason| (-32000, reason))?;
    let snapshot = crate::muse_settings::read_settings(&path())
        .await
        .map_err(|reason| (-32000, reason))?;
    value(answered(snapshot, conversation_contributor_mode))
}

/// The Claude Code conversation a settings request names, open.
async fn claude(
    state: &ServerState,
    session: &synchord_protocol::SessionId,
) -> Result<crate::claude_session::ClaudeSession, Error> {
    match state.sessions.lock().await.get(session) {
        Some(SessionHandle::Claude(session)) => Ok(session.clone()),
        Some(_) => Err((
            -32602,
            "Claude Code's own settings belong to a Claude Code conversation.".to_owned(),
        )),
        None => Err((
            -32001,
            "Live conversation not found; open it first.".to_owned(),
        )),
    }
}

/// One source's values with the sensitive keys left out.
fn visible(source: &Value) -> std::collections::BTreeMap<String, Value> {
    source
        .as_object()
        .map(|entries| {
            entries
                .iter()
                .filter(|(key, _)| !crate::claude_settings::is_sensitive(key))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// The catalog plus what Claude Code itself resolved for this folder
/// (`get_settings`: effective values and each source's own), so what a
/// write would change is known before it is written.
async fn read_claude_settings(
    session: &crate::claude_session::ClaudeSession,
) -> Result<ClaudeSettings, Error> {
    let reported = session
        .settings()
        .await
        .map_err(|reason| (-32000, reason))?;
    Ok(claude_settings_from(&reported))
}

/// The catalog and a `get_settings` answer, as the settings dialog reads
/// them: the values in effect and each source's own, sensitive keys left out.
pub(crate) fn claude_settings_from(reported: &Value) -> ClaudeSettings {
    let values = visible(reported.get("effective").unwrap_or(&Value::Null));
    let sources = reported
        .get("sources")
        .and_then(Value::as_array)
        .map(|sources| {
            sources
                .iter()
                .map(|source| ClaudeSettingSource {
                    scope: match source.get("source").and_then(Value::as_str) {
                        Some("userSettings") => "user".to_owned(),
                        Some("projectSettings") => "project".to_owned(),
                        Some("localSettings") => "local".to_owned(),
                        Some(name) => name.to_owned(),
                        None => "settings".to_owned(),
                    },
                    values: visible(source.get("settings").unwrap_or(&Value::Null)),
                })
                .collect()
        })
        .unwrap_or_default();
    ClaudeSettings {
        keys: crate::claude_settings::catalog(),
        values,
        sources,
    }
}

/// One write checked against the catalog before anything is read or written:
/// the key is offered, at that scope, and its value is one it takes. `None`
/// removes the key.
pub(crate) fn checked_claude_write(
    key: &str,
    scope: synchord_protocol::ClaudeSettingScope,
    value: Option<&Value>,
) -> Result<Option<crate::claude_settings::Json>, Error> {
    let catalog = crate::claude_settings::catalog();
    let entry = catalog
        .iter()
        .find(|entry| entry.key == key)
        .ok_or_else(|| {
            (
                -32602,
                format!("{key} is not a Claude Code setting Synchord offers to change."),
            )
        })?;
    if !entry.scopes.contains(&scope) {
        return Err((-32602, format!("{key} cannot be set at that scope.")));
    }
    value
        .map(|next| {
            crate::claude_settings::checked_value(entry, next).map_err(|reason| (-32602, reason))
        })
        .transpose()
}

/// A checked value written into its scope's file (or removed from it): the
/// person's own for `user`, the folder's for `project` and `local`. A local
/// file this creates is kept out of the folder's repository, as Claude Code
/// and the permission rules editor keep the ones they create.
pub(crate) async fn write_claude_value(
    workspace: Option<&std::path::Path>,
    key: &str,
    scope: synchord_protocol::ClaudeSettingScope,
    checked: Option<crate::claude_settings::Json>,
) -> Result<(), Error> {
    let path = match workspace {
        Some(workspace) => crate::claude_settings::scope_path(scope, workspace),
        None if scope == synchord_protocol::ClaudeSettingScope::User => {
            crate::claude_settings::user_settings_path()
        }
        None => {
            return Err((
                -32602,
                "Choose a project to change its own Claude Code settings.".to_owned(),
            ));
        }
    }
    .ok_or_else(|| {
        (
            -32000,
            "Claude Code's settings folder is unavailable.".to_owned(),
        )
    })?;
    let creating = scope == synchord_protocol::ClaudeSettingScope::Local
        && checked.is_some()
        && !path.exists();
    let changed = match checked {
        Some(next) => crate::claude_settings::set_value(&path, key, next),
        None => crate::claude_settings::remove_value(&path, key),
    }
    .map_err(|reason| (-32000, reason))?;
    if let (true, true, Some(workspace)) = (creating, changed, workspace) {
        crate::settings_files::keep_local_out_of_git(workspace).await;
    }
    Ok(())
}

pub(crate) async fn handle_claude_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    match claude_dispatch(state, &request.method, request.params).await {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err((code, message)) => client.respond_error(request.id, code, message).await?,
    }
    Ok(true)
}

async fn claude_dispatch(state: &ServerState, method: &str, params: Value) -> Result<Value, Error> {
    if method == "session.claudeSettings.read" {
        let params: ClaudeSettingsParams = parse(params)?;
        let session = claude(state, &params.session_id).await?;
        return read_claude_settings(&session).await.and_then(value);
    }
    let params: SetClaudeSettingParams = parse(params)?;
    let session = claude(state, &params.session_id).await?;
    let checked = checked_claude_write(&params.key, params.scope, params.value.as_ref())?;
    let before = read_claude_settings(&session).await?;
    let previous_effective = before.values.get(&params.key).cloned();
    let workspace = session.snapshot().await.workspace_path;
    write_claude_value(
        Some(std::path::Path::new(workspace.as_str())),
        &params.key,
        params.scope,
        checked,
    )
    .await?;
    let settings = read_claude_settings(&session).await?;
    let effective = settings.values.get(&params.key).cloned();
    value(ClaudeSettingsWrite {
        settings,
        key: params.key,
        scope: params.scope,
        previous_effective,
        effective,
    })
}

pub(crate) async fn handle_global_request(
    client: &RpcClient,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    match global_dispatch(&request.method, request.params).await {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err((code, message)) => client.respond_error(request.id, code, message).await?,
    }
    Ok(true)
}

async fn global_dispatch(method: &str, params: Value) -> Result<Value, Error> {
    if method == "agent.settings.read" {
        let params: AgentSettingsParams = parse(params)?;
        return match params.agent {
            AgentKind::Antigravity => crate::antigravity_server::settings::read()
                .await
                .map_err(|reason| (-32000, reason))
                .and_then(value),
            _ => Err((
                -32602,
                "Global Agent settings via agent.settings are not offered for this Agent yet."
                    .to_owned(),
            )),
        };
    }
    let params: SetAgentSettingParams = parse(params)?;
    match params.agent {
        AgentKind::Antigravity => {
            crate::antigravity_server::settings::set(&params.key, params.value)
                .await
                .map_err(|reason| (-32602, reason))
                .and_then(value)
        }
        _ => Err((
            -32602,
            "Global Agent settings via agent.settings are not offered for this Agent yet."
                .to_owned(),
        )),
    }
}
