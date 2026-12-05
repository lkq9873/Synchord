//! Grok Build's own config (`session.grokSettings.*`): the keys its
//! `config.toml` accepts among compatibility, session, workflow runtime
//! and feature switches, the value in effect for a conversation, and one
//! key written at a time. Credentials never travel through these types.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::SessionId;

/// Read Grok Build's settings for one open conversation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokSettingsParams {
    pub session_id: SessionId,
}

/// Which `config.toml` a value lives in. Grok Build 1.0.89 applies the
/// keys offered here from the user file. The project file is still
/// written and shown.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum GrokSettingScope {
    User,
    Project,
}

/// One key Grok Build's user guide describes and Synchord offers to change.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokSettingKey {
    pub key: String,
    /// `boolean`, `integer` or `enum`.
    pub kind: String,
    /// What the key does, in Grok Build's own words.
    pub description: String,
    /// The value in effect when the user file does not set the key, where
    /// the guide states one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default_value: Option<serde_json::Value>,
    /// The accepted values of an `enum` key. `true` and `false` in this
    /// list are written as bare booleans; every other choice is a string.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    /// The files this key may be written to.
    pub scopes: Vec<GrokSettingScope>,
    /// When a change takes effect, in Grok Build's own terms.
    pub takes_effect: String,
    /// Whether Grok Build 1.0.89 applies a copy of this key from the
    /// project file. False means the project copy is stored and shown.
    pub project_applies: bool,
}

/// One file's own values for the keys offered here.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokSettingSource {
    /// `user` or `project`.
    pub scope: String,
    pub path: String,
    /// Whether Grok Build 1.0.89 applies the values in this file for the
    /// keys offered here.
    pub applied: bool,
    pub values: std::collections::BTreeMap<String, serde_json::Value>,
}

/// The catalog and what is in effect, so what a write would change is
/// shown before it is written.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokSettings {
    pub keys: Vec<GrokSettingKey>,
    /// Every offered key Grok Build applies: the user file's value, or the
    /// key's default when the user file does not set it.
    pub values: std::collections::BTreeMap<String, serde_json::Value>,
    pub sources: Vec<GrokSettingSource>,
    /// What was measured about when these keys are read.
    pub note: String,
}

/// Write one key to one file. `value: null` removes the key there.
/// Answered as `GrokSettingsWrite`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetGrokSettingParams {
    pub session_id: SessionId,
    pub key: String,
    pub scope: GrokSettingScope,
    pub value: Option<serde_json::Value>,
}

/// What one write changed. `read_back` is the value read from the file
/// just written, absent when the key was removed.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokSettingsWrite {
    pub settings: GrokSettings,
    pub key: String,
    pub scope: GrokSettingScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub previous_effective: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub effective: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub read_back: Option<serde_json::Value>,
}
