//! An Agent's own settings read and changed without one of its conversations
//! open (`agent.*`), for the settings window's page of that Agent. Each method
//! answers as its `session.*` twin does, and the twins stay as they were for
//! the conversation's own dialogs.
//!
//! A setting kept per project names its folder in `workspace_path`, written as
//! the service that is asked writes paths; the desktop sends a call with a
//! folder to the service that folder belongs to, and one without a folder to
//! the service the page names. Whatever the Agent's own process is needed for
//! runs in a short-lived process of the service's that no conversation list
//! shows and that leaves no conversation record.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{
    AgentKind, AgentPath, AutoMemoryState, ClaudeImportSource, ClaudeSettingScope,
    GrokSettingScope, MemoryEntry, MemoryFile, MuseConfigStatus, MuseImportSource,
    MuseModelProfile, SessionCommand,
};

/// `agent.commands`: the commands a conversation of the Agent lists
/// (`SessionSnapshot.commands`), read with none of its conversations open, so
/// a page drawn from what those commands open needs none. Claude Code names
/// its own commands for a folder, so they are read in `workspace_path` (a
/// short-lived Claude Code's `initialize` there); no other Agent's depend on
/// a folder, and theirs ignore it. Answered as `AgentCommands`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentCommandsParams {
    pub agent: AgentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_path: Option<AgentPath>,
}

/// What `agent.commands` answers.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentCommands {
    pub agent: AgentKind,
    /// The folder the Agent was asked in: given, and one its commands depend
    /// on (Claude Code's). Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_path: Option<AgentPath>,
    /// As a conversation of this Agent opened now lists them, in the same
    /// shape and order, made by the code its conversations make them with.
    pub commands: Vec<SessionCommand>,
    /// What a conversation would list beyond `commands`, and why it is not
    /// here, in the service's words: an Agent that names some of its commands
    /// only to a conversation, or one that could not be asked. Absent when
    /// nothing is left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub incomplete: Option<String>,
}

/// `agent.claudeSettings.read`: Claude Code's settings as it resolves them for
/// a folder (`get_settings` of a short-lived Claude Code with no prompt), or
/// the person's own settings file alone when no folder is named. Answered as
/// `ClaudeSettings`.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentClaudeSettingsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_path: Option<AgentPath>,
}

/// `agent.claudeSettings.set`: one key written to one scope, as
/// `session.claudeSettings.set` writes it. The project and local scopes need
/// the folder. Answered as `ClaudeSettingsWrite`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetAgentClaudeSettingParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_path: Option<AgentPath>,
    pub key: String,
    pub scope: ClaudeSettingScope,
    pub value: Option<serde_json::Value>,
}

/// `agent.grokSettings.read`: Grok Build's user `config.toml`, and the
/// folder's `.grok/config.toml` when a folder is named. Answered as
/// `GrokSettings`.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentGrokSettingsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_path: Option<AgentPath>,
}

/// `agent.grokSettings.set`: the project scope needs the folder. Answered as
/// `GrokSettingsWrite`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetAgentGrokSettingParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_path: Option<AgentPath>,
    pub key: String,
    pub scope: GrokSettingScope,
    pub value: Option<serde_json::Value>,
}

/// `agent.museSettings.setKey`: one key of Muse Code's settings schema;
/// `value: null` clears it. `agent.museSettings.read` takes no parameters.
/// Both answer `SessionAgentSettings` without `conversationContributorMode`,
/// which only a conversation has.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetAgentMuseSettingParams {
    pub key: String,
    pub value: Option<serde_json::Value>,
}

/// `agent.museSettings.set`: contributor mode switched. Answered as
/// `SessionAgentSettings`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetAgentMuseContributorModeParams {
    pub contributor_mode: bool,
}

/// `agent.memoryFiles.read`: the instruction files an Agent reads in a folder
/// and the notes its memory keeps. Claude Code, Grok Build and Muse Code.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentMemoryFilesParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
}

/// What `session.memoryFiles.read` answers, for a folder rather than a
/// conversation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentMemoryFiles {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    pub files: Vec<MemoryFile>,
    pub auto_memory: AutoMemoryState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_folder: Option<AgentPath>,
    pub memories: Vec<MemoryEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub foreign_user_rules_note: Option<String>,
    /// Why the Agent's notes are not listed here, where they are not: Grok
    /// Build lists its memory only for one of its conversations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub notes_unavailable: Option<String>,
}

/// `agent.memoryFiles.readFile`: one file the last `agent.memoryFiles.read`
/// for this Agent and folder named. Answered as `MemoryFileContent`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadAgentMemoryFileParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    pub path: AgentPath,
}

/// `agent.memoryFiles.writeFile`: the whole file, written over what
/// `expected_version` read. Answered as `MemoryFileContent`, read again.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WriteAgentMemoryFileParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    pub path: AgentPath,
    pub content: String,
    pub expected_version: String,
}

/// `agent.memoryFiles.setAutoMemory`: Claude Code's auto memory switched in
/// the person's own settings, as its `/memory` switches it. Answered as
/// `AgentMemoryFiles`, read again.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetAgentAutoMemoryParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    pub enabled: bool,
}

/// `agent.experimentalFeatures.read`: Codex's features in beta. Answered as
/// `SessionExperimentalFeaturesResponse`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentExperimentalFeaturesParams {
    pub agent: AgentKind,
}

/// `agent.experimentalFeatures.set`: features switched by name, those not
/// named left as they are. Answered as `SessionExperimentalFeaturesResponse`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetAgentExperimentalFeaturesParams {
    pub agent: AgentKind,
    pub enablement: std::collections::BTreeMap<String, bool>,
}

/// `agent.memories.read` and `agent.memories.enable`: Codex's memory
/// defaults, resolved for the folder when one is named. Answered as
/// `SessionMemoriesResponse` and `UpdateSessionMemoriesResponse`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentMemoriesParams {
    pub agent: AgentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_path: Option<AgentPath>,
}

/// `agent.memories.update`: only the defaults named are saved. No thread is
/// open, so `currentThreadGenerationApplied` is never answered. Answered as
/// `UpdateSessionMemoriesResponse`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAgentMemoriesParams {
    pub agent: AgentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_path: Option<AgentPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub use_memories: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub generate_memories: Option<bool>,
}

/// `agent.memories.reset`: every Codex memory in this home deleted, across
/// conversations. Answered as `ResetSessionMemoriesResponse`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ResetAgentMemoriesParams {
    pub agent: AgentKind,
    pub confirm: bool,
}

/// `agent.privacy.read`: whether Grok Build's vendor may keep and train on
/// the account's coding data. Answered as `SessionPrivacy`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentPrivacyParams {
    pub agent: AgentKind,
}

/// `agent.privacy.set`: the account's choice, sent by the Agent to its
/// vendor. Answered as `SessionPrivacy`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetAgentPrivacyParams {
    pub agent: AgentKind,
    pub coding_data_opted_in: bool,
}

/// `agent.claudeImport.preview`: Claude Code's own `/import` dry run in the
/// folder. Answered as `ClaudeImportPreview`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentClaudeImportParams {
    pub workspace_path: AgentPath,
    pub source: ClaudeImportSource,
}

/// `agent.claudeImport.run`: the previewed import, refused unless confirmed
/// and unchanged. Answered as `ClaudeImportRun`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunAgentClaudeImportParams {
    pub workspace_path: AgentPath,
    pub source: ClaudeImportSource,
    pub confirmation: String,
    pub confirmed: bool,
}

/// `agent.import.detect`: what Codex finds of Claude Code's setup in the
/// person's home and, when one is named, the folder. Answered as
/// `SessionImportItemsResponse`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentImportParams {
    pub agent: AgentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_path: Option<AgentPath>,
}

/// `agent.import.run`: items of the last detection for the same Agent and
/// folder, by index. Answered as `RunImportResponse`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunAgentImportParams {
    pub agent: AgentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_path: Option<AgentPath>,
    pub items: Vec<u32>,
}

/// `agent.grokImport.run`: the copy `agent.grokImport.preview` (no
/// parameters) showed, refused unless confirmed. Answered as `GrokImportRun`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunAgentGrokImportParams {
    pub confirmed: bool,
}

/// `agent.museImport.preview`. Answered as `MuseImportPreview`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentMuseImportParams {
    pub source: MuseImportSource,
}

/// `agent.museImport.run`, refused unless confirmed. Answered as
/// `MuseImportRun`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunAgentMuseImportParams {
    pub source: MuseImportSource,
    pub confirmed: bool,
}

/// `agent.museMaintenance.read`: Muse Code's health, read only. Its CLI runs
/// in the folder when one is named, and a model's profile is read when one is
/// named.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentMuseMaintenanceParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_path: Option<AgentPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
}

/// What `session.museMaintenance.read` answers, without a conversation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentMuseMaintenance {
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
