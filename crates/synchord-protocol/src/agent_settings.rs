//! An Agent's own settings that Synchord offers to change, as the Agent's own
//! settings command changes them: Muse Code's `/settings` (contributor mode).
//! The Agent keeps them, so its own terminal and the conversations that
//! leave them to it follow the same choice.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{AgentKind, SessionId};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionAgentSettingsParams {
    pub session_id: SessionId,
}

/// One key of Muse Code's settings schema (`settings/readSchema`), as
/// Muse words it: its wire type (`boolean` or `string`), the accepted
/// values of an enumerated key, and whether Synchord offers to write it.
/// `model` and `provider` are listed but not writable through Muse's
/// settings service on 1.4.24 (measured: every `settings/writeValue`
/// for them is refused `is not writable as given`); a write is still
/// forwarded, so a Muse that accepts them needs no new Synchord.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MuseSettingKey {
    pub key: String,
    /// `boolean` or `string`, as the schema names it.
    pub kind: String,
    /// Whether Synchord offers to change this key. Advisory only: Muse
    /// itself refuses a write it does not accept, and says why.
    pub writable: bool,
    /// Why a key is not offered for writing, where that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub note: Option<String>,
    /// The accepted values of an enumerated key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    /// Muse marks the key hidden in its own `/settings` (contributor mode).
    #[serde(default)]
    pub hidden: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionAgentSettings {
    /// Muse Code's contributor mode: each model runs as its Contributor
    /// variant, whose content Meta may use for product improvement. Absent
    /// when the Agent, or this version of it, has no such setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub contributor_mode: Option<bool>,
    /// The mode this conversation's host was started with, where Synchord
    /// set it (`muse serve --contributor-mode`, Muse Code 1.4.8 and later):
    /// on for a conversation started on a `-contributor` model, off for one
    /// started on a plain model, whatever `contributor_mode` says. Absent
    /// where Muse's own setting decides: an older Muse, or no model named
    /// when the conversation started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub conversation_contributor_mode: Option<bool>,
    /// Every key Muse's settings schema names, in schema order. Empty
    /// where this Muse serves no settings schema.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<MuseSettingKey>,
    /// The effective value of each key Muse reports (`settings/read`).
    /// A key Muse does not report runs on its own built-in fallback.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub values: std::collections::BTreeMap<String, serde_json::Value>,
}

/// One setting, written by the Agent; answered as `SessionAgentSettings`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetSessionAgentSettingsParams {
    pub session_id: SessionId,
    pub contributor_mode: bool,
}

/// Write one key of Muse's settings schema by name
/// (`session.agentSettings.setKey`); `value: null` clears the key back to
/// Muse's built-in fallback. Answered as `SessionAgentSettings`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetMuseSettingParams {
    pub session_id: SessionId,
    pub key: String,
    pub value: Option<serde_json::Value>,
}

/// Claude Code's own settings (`session.claudeSettings.*`): the keys its
/// settings files accept, the values in effect for a conversation's
/// folder, and one key written at a time to the scope chosen — as its
/// own `/config` (`key=value`) changes them. Credentials and permission
/// rules never travel through these types: the sensitive keys are
/// omitted from every reading, and only catalogued keys can be written.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSettingsParams {
    pub session_id: SessionId,
}

/// Which of Claude Code's settings files a value lives in. Claude Code
/// composes local over project over user; its managed/policy and
/// per-session flag layers are its own and never written here.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum ClaudeSettingScope {
    User,
    Project,
    Local,
}

/// One key Claude Code 2.1.300 accepts, as its schema describes it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSettingKey {
    pub key: String,
    /// `boolean`, `string`, `integer`, `enum` or `string_list`; `object`, a
    /// value of the named `fields`; `string_map`, names of the person's
    /// choosing each with one of `choices`.
    pub kind: String,
    pub description: String,
    /// The value in effect when no file sets the key, where Claude Code
    /// states one; absent where its default is contextual.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default_value: Option<serde_json::Value>,
    /// The accepted values of an `enum` key, or of each name in a
    /// `string_map`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    /// The files this key may live in.
    pub scopes: Vec<ClaudeSettingScope>,
    /// The fields of an `object` key, each optional.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<ClaudeSettingField>,
}

/// One field of an `object` setting, as Claude Code's schema describes it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSettingField {
    pub key: String,
    /// A scalar, string list, nested object, or list of objects.
    pub kind: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fields: Option<Vec<ClaudeSettingField>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub choices: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub required: Option<bool>,
}

/// One settings source's own values, as Claude Code resolved them for
/// the conversation's folder (sensitive keys omitted).
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSettingSource {
    /// `user`, `project` or `local` for the writable files; any other
    /// layer Claude Code reports keeps its own name and is read-only.
    pub scope: String,
    pub values: std::collections::BTreeMap<String, serde_json::Value>,
}

/// The catalog and what is in effect, so what a write would change is
/// shown before it is written.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSettings {
    pub keys: Vec<ClaudeSettingKey>,
    /// Every key in effect for the folder, catalogued or not (sensitive
    /// keys omitted).
    pub values: std::collections::BTreeMap<String, serde_json::Value>,
    pub sources: Vec<ClaudeSettingSource>,
}

/// Write one key to one scope; `value: null` removes the key there.
/// Answered as `ClaudeSettingsWrite`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetClaudeSettingParams {
    pub session_id: SessionId,
    pub key: String,
    pub scope: ClaudeSettingScope,
    pub value: Option<serde_json::Value>,
}

/// What one write changed: the refreshed reading, and the key's
/// effective value before and after.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSettingsWrite {
    pub settings: ClaudeSettings,
    pub key: String,
    pub scope: ClaudeSettingScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub previous_effective: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub effective: Option<serde_json::Value>,
}

/// Global Agent-owned settings (`agent.settings.*`): the keys an Agent's
/// server or runtime exposes for Synchord conversations, their effective
/// values, the sources they come from (marking CLI-only files and keys that
/// do not affect Synchord conversations), and read-only account readings
/// such as AI credits balance.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentSettingsParams {
    pub agent: AgentKind,
}

/// One field of an `object` Agent setting.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentSettingField {
    pub key: String,
    /// `boolean` or `string`.
    pub kind: String,
    pub description: String,
    #[serde(default)]
    pub required: bool,
}

/// One catalogued Agent setting key, modeled after `ClaudeSettingKey` and
/// extended with explicit writability and CLI-only metadata so settings that
/// only apply to a vendor's standalone CLI (or are overridden per
/// conversation) are never presented as writable server settings.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentSettingKey {
    pub key: String,
    /// `boolean`, `string`, `integer`, `enum`, `string_list`, `object` or `string_map`.
    pub kind: String,
    pub description: String,
    /// Whether Synchord allows changing this key through `agent.settings.set`.
    /// `false` for CLI-only keys or keys overridden by per-conversation policy.
    pub writable: bool,
    /// Plain-language note explaining writability, CLI-only status or how the
    /// key maps to the vendor's CLI configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub note: Option<String>,
    /// The vendor CLI's own key name when it differs from the server key
    /// (for example `useG1Credits` for `useAiCredits`, `queuedMessages` for
    /// `queuedMessageDeliveryStrategy`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cli_key: Option<String>,
    /// `true` when the key exists only in the vendor's standalone CLI settings
    /// file and is never read by the server Synchord drives.
    #[serde(default)]
    pub cli_only: bool,
    /// Effective fallback when unset, where known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default_value: Option<serde_json::Value>,
    /// Accepted values for `enum` or `string_map` keys.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    /// Fields of an `object` key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<AgentSettingField>,
}

/// One configuration source observed for an Agent (sensitive values such as
/// credentials or proxy passwords omitted).
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentSettingSource {
    /// For example `server_config` (Antigravity's `config.json` read through
    /// the language server) or `cli_settings` (standalone CLI `settings.json`,
    /// read-only).
    pub scope: String,
    pub writable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
    pub values: std::collections::BTreeMap<String, serde_json::Value>,
}

/// Read-only AI credits balance reported by the Agent's server (for example
/// Antigravity's Google One AI credits shown by `/credits`). An unavailable
/// pool reports `available: false` and `balance: None`, never zero.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentCreditsBalance {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub credit_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub balance: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub minimum_for_usage: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plan_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<String>,
}

/// Answer to `agent.settings.read`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentSettings {
    pub agent: AgentKind,
    pub keys: Vec<AgentSettingKey>,
    /// Effective values active for Synchord conversations (sensitive keys
    /// omitted).
    pub values: std::collections::BTreeMap<String, serde_json::Value>,
    pub sources: Vec<AgentSettingSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub credits: Option<AgentCreditsBalance>,
}

/// Write one catalogued writable setting; `value: null` clears or resets it.
/// Answered as `AgentSettingsWrite`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetAgentSettingParams {
    pub agent: AgentKind,
    pub key: String,
    pub value: Option<serde_json::Value>,
}

/// What one write changed: the refreshed reading, effective value before and
/// after, and whether the server's read-back matched the requested change.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentSettingsWrite {
    pub settings: AgentSettings,
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub previous_effective: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub effective: Option<serde_json::Value>,
    pub verified: bool,
}
