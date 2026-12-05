//! Claude Code's settings, memory files and import for a folder, with no
//! conversation: what its conversation's dialog asked the live Claude Code
//! for is asked of a short-lived one (`claude_probe`), and every write goes
//! to the file the conversation's dialog writes.
use std::path::Path;

use serde_json::json;
use synchord_protocol::{
    AgentClaudeImportParams, AgentClaudeSettingsParams, AgentPath, ClaudeImportPreview,
    ClaudeImportRun, ClaudeSettingScope, ClaudeSettings, ClaudeSettingsWrite,
    RunAgentClaudeImportParams, SessionId, SessionMemoryFiles, SetAgentClaudeSettingParams,
};

use super::claude_probe::{ClaudeProbe, offers_command};
use super::{Error, folder};
use crate::agent_settings::{checked_claude_write, claude_settings_from, write_claude_value};

pub(super) async fn read_settings(
    params: AgentClaudeSettingsParams,
) -> Result<ClaudeSettings, Error> {
    reading(params.workspace_path.as_ref()).await
}

/// Claude Code's own resolution for the folder; without one, the person's
/// own file, which is every folder's lowest writable layer.
async fn reading(workspace: Option<&AgentPath>) -> Result<ClaudeSettings, Error> {
    let Some(workspace) = workspace else {
        return user_settings();
    };
    let mut probe = ClaudeProbe::start(folder(workspace)?).await?;
    let reported = probe.request("get_settings").await;
    probe.finish().await;
    Ok(claude_settings_from(
        &crate::claude_settings::without_probe_layer(reported?),
    ))
}

fn user_settings() -> Result<ClaudeSettings, Error> {
    let path = crate::claude_settings::user_settings_path().ok_or_else(|| {
        (
            -32000,
            "Claude Code's settings folder is unavailable.".to_owned(),
        )
    })?;
    let settings = crate::claude_settings::load(&path)
        .map_err(|reason| (-32000, format!("{}: {reason}", path.display())))?
        .unwrap_or_default();
    let settings = serde_json::to_value(settings).map_err(|error| (-32603, error.to_string()))?;
    Ok(claude_settings_from(&json!({
        "effective": settings,
        "sources": [{"source": "userSettings", "settings": settings}],
    })))
}

pub(super) async fn set_setting(
    params: SetAgentClaudeSettingParams,
) -> Result<ClaudeSettingsWrite, Error> {
    let checked = checked_claude_write(&params.key, params.scope, params.value.as_ref())?;
    let workspace = match &params.workspace_path {
        Some(path) => Some(folder(path)?),
        None if params.scope == ClaudeSettingScope::User => None,
        None => {
            return Err((
                -32602,
                "Choose a project to change its own Claude Code settings.".to_owned(),
            ));
        }
    };
    let before = reading(params.workspace_path.as_ref()).await?;
    let previous_effective = before.values.get(&params.key).cloned();
    write_claude_value(workspace, &params.key, params.scope, checked).await?;
    let settings = reading(params.workspace_path.as_ref()).await?;
    let effective = settings.values.get(&params.key).cloned();
    Ok(ClaudeSettingsWrite {
        settings,
        key: params.key,
        scope: params.scope,
        previous_effective,
        effective,
    })
}

/// What Claude Code's `/memory` dialog lists for the folder.
pub(super) async fn memory_files(workspace: &Path) -> Result<SessionMemoryFiles, Error> {
    let mut probe = ClaudeProbe::start(workspace).await?;
    let answer = probe.request("get_memory_dialog").await;
    probe.finish().await;
    let answer = answer.map_err(|(code, reason)| {
        (
            code,
            format!("Claude Code did not list its memory files ({reason}). It may need an update."),
        )
    })?;
    crate::claude_session::memory::parse_memory_files(&SessionId::new(), &answer)
        .map_err(|reason| (-32000, reason))
}

/// This Claude Code offers `/import`: otherwise the command would reach a
/// model as a prompt.
async fn offers_import(workspace: &Path) -> Result<(), Error> {
    let probe = ClaudeProbe::start(workspace).await?;
    let offered = offers_command(&probe.initialized, "import");
    probe.finish().await;
    if offered {
        Ok(())
    } else {
        Err((
            -32602,
            "This Claude Code does not offer /import.".to_owned(),
        ))
    }
}

pub(super) async fn import_preview(
    params: AgentClaudeImportParams,
) -> Result<ClaudeImportPreview, Error> {
    let workspace = folder(&params.workspace_path)?;
    offers_import(workspace).await?;
    crate::claude_import::preview(workspace, crate::claude_import::source_name(params.source))
        .await
        .map_err(|reason| (-32602, reason))
}

pub(super) async fn import_run(
    params: RunAgentClaudeImportParams,
) -> Result<ClaudeImportRun, Error> {
    if !params.confirmed {
        return Err((-32602, crate::claude_import::CONFIRM.to_owned()));
    }
    let workspace = folder(&params.workspace_path)?;
    offers_import(workspace).await?;
    crate::claude_import::import(
        workspace,
        crate::claude_import::source_name(params.source),
        &params.confirmation,
    )
    .await
    .map_err(|reason| (-32602, reason))
}
