//! An Agent's permission rules, as its own settings files keep them: Claude
//! Code's `permissions.allow`, `ask` and `deny` lists and the folders beyond
//! the workspace it may reach, per settings file -- and the folders one
//! conversation reaches besides.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{AgentKind, AgentPath, SessionId};

/// Which settings file a rule is kept in, as Claude Code names them.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum PermissionRuleScope {
    /// This workspace, for this person only (`.claude/settings.local.json`).
    Local,
    /// This workspace, shared with everyone who uses the repository
    /// (`.claude/settings.json`).
    Project,
    /// Every workspace of this person's (`~/.claude/settings.json`).
    User,
    /// The repository root's local settings (the main checkout's, for a
    /// worktree), which Claude Code merges into a workspace in a folder of
    /// the repository. Listed only where it is a different file than
    /// `Local` and it is there.
    RepositoryLocal,
}

/// What a matching tool call gets. Claude Code weighs deny over ask over
/// allow.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum PermissionBehavior {
    Allow,
    Ask,
    Deny,
}

/// A verbose `[permission]` object rule (`permission.rules`), as Grok Build's
/// `config.toml` writes `{ action = "allow", tool = "bash", pattern = "git *" }`
/// or `[[permission.rules]]`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StructuredPermissionRule {
    pub action: PermissionBehavior,
    /// Lowercase tool class accepted by Grok Build: `any`, `bash`, `read`,
    /// `edit`, `grep`, `mcp`, `webfetch`, `websearch`, `agentmessage` (or
    /// `agent_message`).
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pattern: Option<String>,
}

/// `agent.permissions.read`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadPermissionRulesParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
}

/// `agent.permissions.change`: one rule added to, or removed from, one
/// behavior's list in one settings file. Answered as `PermissionRules`, read
/// again.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChangePermissionRuleParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    pub scope: PermissionRuleScope,
    pub behavior: PermissionBehavior,
    /// As Claude Code or Grok Build writes it: `Bash(npm run test:*)`,
    /// `Read(./.env)`, `WebFetch(domain:example.com)`, `mcp__server__tool`.
    #[serde(default)]
    pub rule: String,
    /// Remove the rule rather than add it.
    #[serde(default)]
    pub remove: bool,
    /// Codex edits one occurrence in an ordered .rules file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub codex: Option<CodexPermissionRuleEdit>,
    /// Verbose `[permission]` object rule (`permission.rules`) to add or
    /// remove instead of a compact `allow` / `ask` / `deny` string rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub structured_rule: Option<StructuredPermissionRule>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CodexPermissionRuleEdit {
    pub file_path: AgentPath,
    pub revision: String,
    /// Omit to append. Supply the displayed line to replace or remove.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub line: Option<u32>,
}

/// `agent.permissions.directory`: one folder added to, or removed from, one
/// settings file's `permissions.additionalDirectories`. Answered as
/// `PermissionRules`, read again.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChangeAdditionalDirectoryParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    pub scope: PermissionRuleScope,
    /// As the Agent sees it. One added is an existing folder outside the
    /// workspace, written as a full path; one removed is as the file has it.
    pub directory: String,
    #[serde(default)]
    pub remove: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRules {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    /// Local, project and user settings, in that order.
    pub files: Vec<PermissionRuleFile>,
    /// Measured behavior for when changes take effect and scope gates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub note: Option<String>,
}

/// One settings file's rules, as written there.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRuleFile {
    pub scope: PermissionRuleScope,
    pub path: AgentPath,
    pub exists: bool,
    pub allow: Vec<String>,
    pub ask: Vec<String>,
    pub deny: Vec<String>,
    /// Of the rules above, the ones Claude Code drops when it reads the
    /// file, so they do not hold however they are listed. Still named in
    /// `allow`, `ask` or `deny` above, in the file's own order, so a rule
    /// can be removed from the list it is in.
    #[serde(default)]
    pub dropped_rules: Vec<String>,
    /// Verbose structured object rules (`permission.rules`), in file order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rules: Option<Vec<StructuredPermissionRule>>,
    /// Directories beyond the workspace the Agent may reach.
    pub additional_directories: Vec<String>,
    /// Whether the Agent currently applies this file's rules for `workspace_path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub applied: Option<bool>,
    /// Why the file could not be read; it is then not changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unreadable: Option<String>,
    /// Local settings in a Git repository: whether Git keeps them out of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ignored_by_git: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub codex: Option<CodexPermissionRuleFile>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CodexPermissionRuleFile {
    pub revision: String,
    /// Direct prefix_rule calls in source order.
    pub rules: Vec<CodexPermissionRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub inactive_reason: Option<String>,
    /// The project has no trust decision yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pending_trust_reason: Option<String>,
    /// Codex fails to load this file, in Codex's own words. While any file
    /// it loads fails, Codex applies no rule of any of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub load_error: Option<String>,
    /// Codex applies none of this file's rules right now although its layer
    /// is in force: a rules file it loads with this one fails to load, and
    /// Codex then drops every rules file. Names the file that fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub not_applied_reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CodexPermissionRule {
    pub line: u32,
    pub rule: String,
    /// A decision computed by Starlark has no literal value to display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub behavior: Option<PermissionBehavior>,
}

/// `agent.permissions.check` for Codex. These are literal command arguments.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CheckPermissionRulesParams {
    pub agent: AgentKind,
    pub workspace_path: AgentPath,
    pub command: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRuleCheck {
    pub files: Vec<AgentPath>,
    /// None when no file rule matches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub behavior: Option<PermissionBehavior>,
    pub matched_rules: Vec<PermissionRuleMatch>,
    /// The same preview if the user grants the pending project trust.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub if_trusted: Option<TrustedPermissionRuleCheck>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TrustedPermissionRuleCheck {
    pub files: Vec<AgentPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub behavior: Option<PermissionBehavior>,
    pub matched_rules: Vec<PermissionRuleMatch>,
    /// The current preview still succeeds if a pending rule cannot be parsed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRuleMatch {
    pub matched_prefix: Vec<String>,
    pub behavior: PermissionBehavior,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resolved_program: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub justification: Option<String>,
}

/// `session.directories.read`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionDirectoriesParams {
    pub session_id: SessionId,
}

/// `session.directories.change`: a folder this conversation's Agent may reach
/// besides its workspace, for this conversation only (Claude Code's
/// `/add-dir` "for this session"). Answered as `SessionDirectories`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChangeSessionDirectoryParams {
    pub session_id: SessionId,
    pub directory: String,
    #[serde(default)]
    pub remove: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionDirectories {
    pub session_id: SessionId,
    pub directories: Vec<AgentPath>,
    /// The conversation's Agent is running with exactly these. Otherwise
    /// Claude Code and Codex are given them when the process starts. Grok
    /// Build keeps the list and is not given it (1.0.89).
    pub running: bool,
}
