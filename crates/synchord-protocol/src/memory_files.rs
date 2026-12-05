//! An Agent's instruction and memory files, as it reads them: Claude Code's
//! `CLAUDE.md` files and the notes its auto memory keeps. Read, edited and
//! switched through `session.memoryFiles.*`; never a conversation turn.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{AgentPath, SessionId};

/// `session.memoryFiles.read`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionMemoryFilesParams {
    pub session_id: SessionId,
}

/// Which instruction file it is, as the Agent names it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum MemoryFileKind {
    /// The person's own, for every workspace (`~/.claude/CLAUDE.md`).
    User,
    /// The workspace's, shared through its repository (`./CLAUDE.md` or
    /// `./.claude/CLAUDE.md`).
    Project,
    /// The workspace's, for this person only (`./CLAUDE.local.md`).
    Local,
    /// Any other it reads: a parent folder's, a rules file, an import.
    Other,
}

/// One instruction file the Agent reads for this conversation, or would read
/// once it is written.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MemoryFile {
    pub kind: MemoryFileKind,
    pub path: AgentPath,
    /// How the Agent shows it: a path relative to the workspace or the home
    /// folder for one of kind `other`.
    pub label: String,
    pub exists: bool,
    /// Read through another file's `@` import.
    #[serde(default)]
    pub imported: bool,
}

/// One note in the auto memory folder.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MemoryEntry {
    /// Its file's name, such as `MEMORY.md` or `prefers-tabs.md`.
    pub name: String,
    pub path: AgentPath,
    /// The index the Agent reads at every start (`MEMORY.md`), rather than a
    /// note it reads when needed.
    pub index: bool,
    /// What the note says it is about (its frontmatter's `description`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    /// Its frontmatter's `type`: `user`, `feedback`, `project` or `reference`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub note_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub modified_at_unix_ms: Option<u64>,
}

/// Whether the Agent keeps notes of its own across conversations.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AutoMemoryState {
    pub enabled: bool,
    /// Whether it can be switched here: the switch writes the person's own
    /// settings, which another settings file, the environment or the model
    /// can overrule.
    pub toggleable: bool,
    /// The Agent's own words for it, such as `off, set by shared project
    /// settings`.
    pub status: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionMemoryFiles {
    pub session_id: SessionId,
    pub files: Vec<MemoryFile>,
    pub auto_memory: AutoMemoryState,
    /// Where auto memory keeps its notes, while it is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_folder: Option<AgentPath>,
    pub memories: Vec<MemoryEntry>,
    /// Said beside the person's own instruction file while it does not
    /// exist and the Agent is reading another Agent's personal rules in
    /// its place: creating the person's file ends that. Present only
    /// then, in the Agent's service's own words for the interface to show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub foreign_user_rules_note: Option<String>,
}

/// `session.memoryFiles.readFile`: one of the files the last
/// `session.memoryFiles.read` named.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadMemoryFileParams {
    pub session_id: SessionId,
    pub path: AgentPath,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MemoryFileContent {
    pub path: AgentPath,
    pub exists: bool,
    /// Empty for a file not written yet.
    pub content: String,
    /// What was read, as a token handed back on writing, so that a change
    /// made meanwhile -- by the Agent's own memory, say -- is not overwritten.
    pub version: String,
}

/// `session.memoryFiles.writeFile`: the whole file, written in place of what
/// `expected_version` read. Answered as `MemoryFileContent`, read again.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WriteMemoryFileParams {
    pub session_id: SessionId,
    pub path: AgentPath,
    pub content: String,
    pub expected_version: String,
}

/// `session.memoryFiles.setAutoMemory`: answered as `SessionMemoryFiles`,
/// read again from the Agent.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetAutoMemoryParams {
    pub session_id: SessionId,
    pub enabled: bool,
}

/// `session.memoryFiles.deleteNote`: one note the last
/// `session.memoryFiles.read` listed. Answered as `SessionMemoryFiles`,
/// read again. Grok Build forgets the note. Another Agent is told to edit
/// the file instead.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DeleteMemoryNoteParams {
    pub session_id: SessionId,
    pub path: AgentPath,
}
