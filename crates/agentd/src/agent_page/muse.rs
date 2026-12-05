//! Muse Code's settings, import and health, with no conversation. Its
//! settings were already read and written through a `muse serve` of their
//! own, its import is files, and its health is its own CLI; a conversation
//! only gave its folder, its model, and the contributor mode it started
//! with, which a page without one leaves out.
use synchord_protocol::{
    AgentKind, AgentMuseImportParams, AgentMuseMaintenance, AgentMuseMaintenanceParams,
    MuseImportPreview, MuseImportRun, RunAgentMuseImportParams, SessionAgentSettings,
    SetAgentMuseContributorModeParams, SetAgentMuseSettingParams,
};

use super::{Error, folder};
use crate::muse_settings::SettingsSnapshot;

fn program() -> std::path::PathBuf {
    std::path::PathBuf::from(crate::agent_registry::launch_for(AgentKind::Muse).command)
}

fn answered(snapshot: SettingsSnapshot) -> SessionAgentSettings {
    SessionAgentSettings {
        contributor_mode: snapshot.contributor_mode(),
        conversation_contributor_mode: None,
        keys: snapshot.keys,
        values: snapshot.values,
    }
}

pub(super) async fn read_settings() -> Result<SessionAgentSettings, Error> {
    crate::muse_settings::read_settings(&program())
        .await
        .map(answered)
        .map_err(|reason| (-32000, reason))
}

pub(super) async fn set_key(
    params: SetAgentMuseSettingParams,
) -> Result<SessionAgentSettings, Error> {
    crate::muse_settings::write_setting(&program(), &params.key, params.value)
        .await
        .map(answered)
        .map_err(|reason| (-32000, reason))
}

pub(super) async fn set_contributor_mode(
    params: SetAgentMuseContributorModeParams,
) -> Result<SessionAgentSettings, Error> {
    crate::muse_settings::set_contributor_mode(&program(), params.contributor_mode)
        .await
        .map_err(|reason| (-32000, reason))?;
    read_settings().await
}

pub(super) fn import_preview(params: AgentMuseImportParams) -> Result<MuseImportPreview, Error> {
    let plan = crate::muse_import::plan(params.source)?;
    Ok(crate::muse_import::preview(&plan))
}

pub(super) fn import_run(params: RunAgentMuseImportParams) -> Result<MuseImportRun, Error> {
    if !params.confirmed {
        return Err((-32000, crate::muse_import::CONFIRM.to_owned()));
    }
    let plan = crate::muse_import::plan(params.source)?;
    crate::muse_import::run(&plan)
}

pub(super) async fn health(
    params: AgentMuseMaintenanceParams,
) -> Result<AgentMuseMaintenance, Error> {
    if let Some(workspace) = &params.workspace_path {
        folder(workspace)?;
    }
    Ok(crate::muse_maintenance::read_health(
        params.workspace_path.as_ref().map(|path| path.as_str()),
        params.model.as_deref(),
        " No model was named, so no model profile was read.",
    )
    .await)
}
