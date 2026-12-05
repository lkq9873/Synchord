//! Plugin catalogs, installation and marketplaces, through each Agent's own
//! interface. Nothing here carries a plugin's files, commands or credentials.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{AgentKind, AgentPath, ExtensionReadStatus, ExtensionScope, SessionId};

/// `agent.plugins.catalog`: what the Agent's marketplaces offer, searched.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadPluginCatalogParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    #[serde(default)]
    #[ts(optional)]
    pub session_id: Option<SessionId>,
    /// Words a shown plugin's name, description, category, developer or
    /// marketplace contains, in any case.
    #[serde(default)]
    #[ts(optional)]
    pub query: Option<String>,
    /// Only this marketplace's plugins.
    #[serde(default)]
    #[ts(optional)]
    pub marketplace: Option<String>,
    /// How many to show at most: 50 unless asked, 200 at most.
    #[serde(default)]
    #[ts(optional)]
    pub limit: Option<u32>,
    /// Ask the Agent again rather than reuse its listing of the last minutes.
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PluginCatalog {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub session_id: Option<SessionId>,
    pub status: ExtensionReadStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<String>,
    pub marketplaces: Vec<PluginMarketplace>,
    /// The first plugins matching the search: installed and featured ones
    /// first, then the most installed, then by name.
    pub plugins: Vec<CatalogPlugin>,
    /// How many plugins match the search.
    pub total: usize,
    /// Where a plugin can be installed, the default first; empty when the
    /// Agent takes no scope.
    pub install_scopes: Vec<ExtensionScope>,
    /// Whether marketplaces can be added here.
    pub adds_marketplaces: bool,
    /// Marketplace-level third-party source trust disclaimer text reported by
    /// the Agent (e.g. Antigravity's `third-party-tools-disclaimer-text`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub trust_notice: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PluginMarketplace {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub display_name: Option<String>,
    /// Where it comes from: a repository, a URL or a folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source: Option<String>,
    pub removable: bool,
    /// Removing it uninstalls its plugins too.
    pub removal_uninstalls: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CatalogPlugin {
    /// What the Agent installs it by.
    pub id: String,
    pub name: String,
    pub marketplace: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub developer: Option<String>,
    pub installed: bool,
    pub featured: bool,
    /// What it brings that runs here, when the Agent says: `hooks`, `mcp`,
    /// `agents`, `skills`, `apps`.
    pub components: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub install_count: Option<u64>,
    /// Why it cannot be installed, when the Agent says.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unavailable: Option<String>,
    /// The command its install runs on this computer, which a person accepts
    /// first (Claude Code's command-sourced plugins).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub runs_command: Option<String>,
    /// Verbatim source-trust or caution disclaimer reported by the Agent for
    /// non-official/partner plugins. When present, `agent.plugin.install`
    /// requires explicit `acceptTrust: true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub trust_notice: Option<String>,
    /// Optional repository or homepage URL published in the catalog entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository: Option<String>,
}

/// `agent.plugin.install`, answered as `ApplyExtensionActionResponse`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct InstallPluginParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    #[serde(default)]
    #[ts(optional)]
    pub session_id: Option<SessionId>,
    /// A catalog plugin's `id`.
    pub plugin: String,
    #[serde(default)]
    #[ts(optional)]
    pub scope: Option<ExtensionScope>,
    /// The `sha256` of the command a person accepted, as the answer's
    /// `commandToAccept` gave it: the install runs exactly that command.
    #[serde(default)]
    #[ts(optional)]
    pub accept_command: Option<String>,
    /// Explicit confirmation after showing a plugin's `trustNotice`
    /// disclaimer (required for third-party/partner plugins).
    #[serde(default)]
    #[ts(optional)]
    pub accept_trust: Option<bool>,
}

/// A command a plugin's install runs on this computer, shown to a person
/// before it runs.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PluginInstallCommand {
    pub command: String,
    /// What names this command when it is accepted.
    pub sha256: String,
    pub kind: PluginCommandKind,
    /// Where the archive it fetches is, for `archive`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub archive_url: Option<String>,
    /// The person accepted another command: this one changed since.
    #[serde(default)]
    pub changed: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum PluginCommandKind {
    /// It makes the plugin.
    Install,
    /// It helps fetch the plugin's archive.
    Archive,
}

/// `agent.plugin.options`: the settings an installed plugin declares.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadPluginOptionsParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    #[serde(default)]
    #[ts(optional)]
    pub session_id: Option<SessionId>,
    /// An installed plugin's `id`.
    pub plugin: String,
}

/// `agent.plugin.configure`: values for an installed plugin's settings,
/// answered as `PluginOptions`, read again.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ConfigurePluginParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    #[serde(default)]
    #[ts(optional)]
    pub session_id: Option<SessionId>,
    pub plugin: String,
    /// By the option's key, as text: numbers and true/false included.
    pub values: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PluginOptions {
    pub agent: AgentKind,
    pub plugin: String,
    pub options: Vec<PluginOption>,
}

/// One setting a plugin declares in its manifest's `userConfig`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PluginOption {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    pub kind: PluginOptionKind,
    pub required: bool,
    /// Kept apart by the Agent, and never read back.
    pub sensitive: bool,
    /// Its value now, when it is set and not sensitive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum PluginOptionKind {
    Text,
    Number,
    Boolean,
}

/// `agent.plugin.installFolder`: a plugin from a folder the person names,
/// answered as `ApplyExtensionActionResponse`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct InstallPluginFolderParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    #[serde(default)]
    #[ts(optional)]
    pub session_id: Option<SessionId>,
    /// The plugin's folder, in the Agent's namespace.
    pub folder: AgentPath,
}

/// `agent.plugin.import`: import plugins from another Agent (`"claude"` or
/// `"gemini"` for Antigravity via `agy plugin import`), answered as
/// `ApplyExtensionActionResponse` with read-back verification.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ImportPluginsParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    #[serde(default)]
    #[ts(optional)]
    pub session_id: Option<SessionId>,
    /// Named import source (`"claude"` or `"gemini"`).
    pub source: String,
}

/// `agent.plugin.marketplace`, answered as `ApplyExtensionActionResponse`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChangeMarketplaceParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    #[serde(default)]
    #[ts(optional)]
    pub session_id: Option<SessionId>,
    pub change: MarketplaceChange,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MarketplaceChange {
    /// A folder, `owner/repo` or Git URL.
    Add {
        source: String,
    },
    Remove {
        name: String,
    },
}
