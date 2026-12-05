//! Muse Code's own health, read only (`session.museMaintenance.read`):
//! the enterprise configuration's state and one model's profile, from
//! Muse's own CLI. Nothing here changes anything; Muse Code 1.4.24 has
//! no `doctor` outside its terminal, so no such section is offered.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::SessionId;

/// Read Muse Code's health for one open conversation. Nothing is fixed,
/// validated into place or deleted.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MuseMaintenanceParams {
    pub session_id: SessionId,
}

/// One configuration source `muse config status` names.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MuseConfigSource {
    pub plane: String,
    pub source_class: String,
    pub state: String,
}

/// What `muse config status --json` reports: the enterprise
/// configuration's generation and where each plane comes from.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MuseConfigStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub generation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub schema_version: Option<u64>,
    pub sources: Vec<MuseConfigSource>,
}

/// `muse model-profile show <model>`, whole: what the conversation's
/// model resolves to, knob by knob.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MuseModelProfile {
    pub model: String,
    pub text: String,
}

/// The read-only page: the Muse version, the configuration's state and
/// the conversation's model profile, with what could not be read named.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MuseMaintenance {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub config: Option<MuseConfigStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model_profile: Option<MuseModelProfile>,
    pub note: String,
}
