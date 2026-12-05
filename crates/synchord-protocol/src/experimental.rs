//! Codex's experimental features, as its `/experimental` lists them: the
//! features in beta, each switched on or off in the person's config.toml.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::SessionId;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentalFeature {
    /// The key in config.toml's `[features]`.
    pub name: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    /// What Codex says when it introduces the feature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub announcement: Option<String>,
    pub enabled: bool,
    pub default_enabled: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionExperimentalFeaturesParams {
    pub session_id: SessionId,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionExperimentalFeaturesResponse {
    pub features: Vec<ExperimentalFeature>,
}

/// Switch features on or off, by name; those not named are left as they are.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetExperimentalFeaturesParams {
    pub session_id: SessionId,
    pub enablement: std::collections::BTreeMap<String, bool>,
}
