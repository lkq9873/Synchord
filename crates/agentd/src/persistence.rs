use std::collections::HashSet;
use std::env;
use std::fs::{self, OpenOptions};
// Only `sync_directory` opens a directory handle, and only on Unix.
#[cfg(unix)]
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use synchord_protocol::{
    AgentImplementation, AgentKind, AgentPath, DurableProject, DurableSession,
    GetDurableStateResponse, QueuedPrompt, QueuedPromptId, SectionId, SessionId, SessionTransport,
    SidebarSection, UserSettings, WorkspaceRootId,
};
use thiserror::Error;
use uuid::Uuid;

use crate::event_journal;
use crate::session_snapshot;

pub(crate) mod conversation_directory;
mod index_schema;
mod projectless_directory;
#[cfg(windows)]
mod windows_paths;

use index_schema::BASE_SCHEMA_VERSION;

const STATE_FILE_NAME: &str = "state.json";
const MAX_STATE_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PROJECTS: usize = 128;
const MAX_SESSIONS: usize = 512;
/// A conversation that would pass `MAX_SESSIONS` is refused in these words:
/// none is ever dropped to make room for it.
const SESSION_LIMIT: &str = "The saved-conversation limit (512) has been reached: delete conversations you no longer need, then try again";
/// A folder that would pass `MAX_PROJECTS` while every project has
/// conversations: a project's conversations never go with it to make room.
const PROJECT_LIMIT: &str = "The saved-project limit (128) has been reached: remove a project you no longer need, then try again";
const MAX_PATH_BYTES: usize = 4096;
const MAX_NATIVE_ID_BYTES: usize = 1024;
const MAX_DURABLE_ID_BYTES: usize = 128;
/// Prompts a single session may hold waiting for its running turn. The queue is
/// a composer affordance, not a batch runner: a user who has typed sixteen
/// follow-ups without seeing one answered wants the turn stopped, not a
/// seventeenth accepted. It also bounds what one session can add to `state.json`.
const MAX_QUEUED_PROMPTS: usize = 16;
const MAX_SETTING_BYTES: usize = 256;
const MAX_AGENT_VERSION_BYTES: usize = 128;
const MAX_CORRUPT_BACKUPS: usize = 3;
/// Custom sidebar sections a person can keep. A sidebar longer than this is
/// a filing system, not a sidebar; the bound also caps `state.json`.
const MAX_SECTIONS: usize = 64;
const MAX_SECTION_NAME_BYTES: usize = 128;
/// Conversations one batch organization may touch. Larger selections are
/// refused whole, before any item is attempted, so a runaway selection can
/// never half-apply an unbounded batch.
pub(crate) const MAX_BATCH_SESSIONS: usize = 50;
/// One batch's own outcome per conversation, in the order it was named:
/// the filed conversation, or why that one did not change.
pub(crate) type BatchSessionOutcomes = Vec<(SessionId, Result<DurableSession, String>)>;
/// Agents removed from Synchord on 2026-09-23, as saved state spells them:
/// Copilot, and the user-defined ACP Agents of "My Agents".
const REMOVED_AGENTS: [&str; 2] = ["copilot", "custom"];
/// Conversations with a removed Agent, moved here from the index with their
/// records unchanged. Their journals and other files stay where they are and
/// are never pruned.
const REMOVED_AGENT_SESSIONS_FILE_NAME: &str = "removed-agent-sessions.json";
/// One owned folder a projectless conversation, under the state
/// directory: `projectless/<session-id>`. The folder is the conversation's
/// whole working world; its lifetime is the conversation's (see
/// `DurableStore::delete_session` and the startup sweep).
pub(crate) const PROJECTLESS_DIRECTORY: &str = "projectless";

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Error)]
pub(crate) enum DurableStoreError {
    #[error("cannot resolve the Synchord state directory: {0}")]
    StateDirectory(String),
    #[error("cannot read or write durable state: {0}")]
    Io(#[from] io::Error),
    #[error("durable state uses unsupported schema version {0}")]
    UnsupportedSchema(u64),
    #[error("durable state exceeds a capacity boundary: {0}")]
    Capacity(String),
    #[error("durable state is invalid: {0}")]
    Invalid(String),
    #[error(
        "another Synchord service is already using {0}; close the other Synchord window or service and try again"
    )]
    InUse(String),
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StateFile {
    schema_version: u32,
    settings: UserSettings,
    projects: Vec<StoredProject>,
    sessions: Vec<StoredSessionIdentity>,
    /// Custom sidebar sections in sidebar order. Absent (and never written)
    /// while there are none, so a state file without sections keeps the
    /// exact shape older services wrote.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sections: Vec<StoredSection>,
}

impl Default for StateFile {
    fn default() -> Self {
        Self {
            schema_version: BASE_SCHEMA_VERSION,
            settings: UserSettings::default(),
            projects: Vec::new(),
            sessions: Vec::new(),
            sections: Vec::new(),
        }
    }
}

/// A custom sidebar section. Its place is its place in `StateFile::sections`;
/// only its identity and the person's name for it are stored.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredSection {
    id: SectionId,
    name: String,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RemovedAgentSessionsFile {
    sessions: Vec<serde_json::Value>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredProject {
    workspace_root: WorkspaceRootId,
    workspace_path: AgentPath,
    last_opened_at_unix_ms: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StoredSessionParent {
    pub(crate) session_id: SessionId,
    pub(crate) native_session_id: String,
    /// True only when the adapter verified a saved native side history.
    #[serde(default)]
    pub(crate) native_history: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StoredSessionIdentity {
    pub(crate) session_id: SessionId,
    pub(crate) workspace_root: WorkspaceRootId,
    pub(crate) workspace_path: AgentPath,
    pub(crate) agent: AgentKind,
    pub(crate) agent_version: String,
    pub(crate) native_session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) attached_to: Option<StoredSessionParent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) transport: Option<SessionTransport>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    favorite: bool,
    #[serde(default)]
    archived: bool,
    /// Sidebar project membership, apart from the execution identity above:
    /// `workspace_root`/`workspace_path` say where the Agent runs and stay
    /// bound to the native conversation, this says which project heading
    /// lists the conversation. Absent while that is the project it runs in
    /// -- every record written before the two were separated, and every one
    /// never filed elsewhere since -- so such a record keeps the shape older
    /// services read: their index refuses a field it does not know, and
    /// writing the obvious would turn a downgrade into a reset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) project_id: Option<WorkspaceRootId>,
    /// Custom sidebar section holding this conversation, if any. A Synchord
    /// identity only; no vendor section is ever stored here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) section_id: Option<SectionId>,
    /// Manual place inside that section, dense from 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) section_position: Option<u64>,
    /// This conversation chose no project: `workspace_path` is a folder
    /// Synchord allocated for it alone under its state directory and
    /// `workspace_root` names no listed project. Stored only while true --
    /// every record with a project, which is every record written before
    /// projectless chats, keeps the shape older services read, on the same
    /// terms as `project_id`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) projectless: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) queued_prompts: Vec<QueuedPrompt>,
    created_at_unix_ms: u64,
    updated_at_unix_ms: u64,
}

impl StoredSessionIdentity {
    /// The project listing this conversation: its recorded membership, or
    /// its execution project for a record written before the two separated.
    pub(crate) fn project_id(&self) -> WorkspaceRootId {
        self.project_id
            .clone()
            .unwrap_or_else(|| self.workspace_root.clone())
    }

    /// Where this conversation is listed, as the wire says it: its filed
    /// project when it has one, nowhere while a projectless conversation
    /// is unfiled, and where it runs for an ordinary record.
    pub(crate) fn listing_project(&self) -> Option<WorkspaceRootId> {
        match &self.project_id {
            Some(project) => Some(project.clone()),
            None if self.projectless => None,
            None => Some(self.workspace_root.clone()),
        }
    }

    /// Record `project` as this conversation's listing project, stored only
    /// when it is not the one it runs in (`project_id`).
    fn list_under(&mut self, project: WorkspaceRootId) {
        self.project_id = stored_listing(project, &self.workspace_root);
    }

    pub(crate) fn overview(&self, root: &Path) -> synchord_protocol::SessionOverview {
        synchord_protocol::SessionOverview {
            session_id: self.session_id.clone(),
            workspace_root: self.workspace_root.clone(),
            workspace_path: self.workspace_path.clone(),
            agent: self.agent,
            agent_version: self.agent_version.clone(),
            transport: self.effective_transport(),
            title: self.title.clone(),
            title_source: crate::conversation_titles::metadata::source(
                root,
                &self.session_id,
                &self.title,
            ),
            favorite: self.favorite,
            archived: self.archived,
            project_id: self.listing_project(),
            section_id: self.section_id.clone(),
            section_position: self.section_position,
            projectless: self.projectless,
            created_at_unix_ms: self.created_at_unix_ms,
            updated_at_unix_ms: self.updated_at_unix_ms,
            runtime: synchord_protocol::SessionRuntimeState::Ready,
            live: false,
            seq: 0,
            active_turn_id: None,
            accepts_turn_steering: false,
            tasks: None,
            unavailable_reason: None,
        }
    }
    pub(crate) fn title(&self) -> &str {
        &self.title
    }

    pub(crate) fn has_queued_prompts(&self) -> bool {
        !self.queued_prompts.is_empty()
    }

    pub(crate) fn effective_transport(&self) -> SessionTransport {
        self.transport.unwrap_or(match self.agent {
            AgentKind::Grok => SessionTransport::Acp,
            AgentKind::Muse | AgentKind::Codex | AgentKind::Claude | AgentKind::Antigravity => {
                SessionTransport::Native
            }
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StateFileV0 {
    #[serde(default)]
    settings: UserSettingsV0,
    #[serde(default)]
    projects: Vec<StoredProject>,
    #[serde(default)]
    sessions: Vec<StoredSessionIdentity>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UserSettingsV0 {
    preferred_agent: Option<AgentKind>,
    preferred_model: Option<String>,
    preferred_reasoning_effort: Option<String>,
}

enum LoadFailure {
    Io(io::Error),
    Corrupt(String),
    UnsupportedSchema(u64),
    #[cfg(windows)]
    WindowsAliases(String),
}

struct LoadedState {
    state: StateFile,
    /// The file on disk is not in the current shape and should be rewritten.
    rewrite: bool,
    /// Index records of conversations with a removed Agent, as they were saved.
    removed_agent_sessions: Vec<serde_json::Value>,
}

#[derive(Debug)]
pub(crate) struct DurableStore {
    root: PathBuf,
    environment: Option<synchord_protocol::ProjectEnvironment>,
    state: StateFile,
    recovery_warning: Option<String>,
    /// This service's hold on the state directory, for as long as it runs.
    _owner: Option<fs::File>,
}

impl DurableStore {
    /// The service's own store: the directory is locked first, so a second
    /// service cannot read, overwrite or prune it underneath this one.
    pub(crate) fn open_default() -> Result<Self, DurableStoreError> {
        let root = resolve_state_directory()?;
        let owner = lock_state_directory(&root, OWNER_WAIT)?;
        secure_directory(&root)?;
        let environment =
            crate::service_identity::load(&root, crate::service_identity::environment()?)?;
        let mut store = Self::open(root)?;
        store._owner = owner;
        store.environment = Some(environment);
        Ok(store)
    }

    pub(crate) fn project_environment(&self) -> Option<&synchord_protocol::ProjectEnvironment> {
        self.environment.as_ref()
    }

    pub(crate) fn exclusively_owned(&self) -> bool {
        self._owner.is_some()
    }

    fn describe_project(&self, project: &StoredProject) -> DurableProject {
        let mut description = crate::project_details::describe(
            &self.root,
            &project.workspace_root,
            &project.workspace_path,
            project.last_opened_at_unix_ms,
        );
        description.environment = self.environment.clone();
        description
    }

    fn open(root: PathBuf) -> Result<Self, DurableStoreError> {
        // Read afresh by this store, then kept as read while it is open.
        crate::session_tool_restrictions::forget_remembered(&root);
        let store = Self::open_index(root)?;
        crate::session_directories::remember_on_open(&store.root);
        crate::pending_fork::remember_on_open(&store.root);
        crate::conversation_directory::remember_on_open(&store.root);
        crate::muse_rewind::remember_on_open(&store.root);
        crate::session_settings::remember_on_open(
            &store.root,
            store
                .state
                .sessions
                .iter()
                .map(|session| session.session_id.clone()),
        );
        crate::worktree::remember_on_open(&store.root);
        crate::relocation::remember_on_open(&store.root);
        // A listed project's record is the one read now or saved by this
        // service later (`project_details::TRUSTED`).
        crate::project_details::trust_on_open(
            &store.root,
            store
                .state
                .projects
                .iter()
                .map(|project| (&project.workspace_root, &project.workspace_path)),
        );
        Ok(store)
    }

    fn open_index(root: PathBuf) -> Result<Self, DurableStoreError> {
        #[cfg(windows)]
        synchord_platform::secure_state_tree(&root)?;
        fs::create_dir_all(&root)?;
        secure_directory(&root)?;
        let state_path = root.join(STATE_FILE_NAME);
        if !state_path.exists() {
            // Conversations' files with no index to name them are set aside,
            // never pruned as if no conversation existed.
            let set_aside = set_aside_session_files(&root, &Uuid::new_v4().to_string(), None)?;
            let store = Self {
                root,
                state: StateFile::default(),
                recovery_warning: set_aside.map(|directory| {
                    format!(
                        "the index was missing; conversation files were moved to {}",
                        directory.display()
                    )
                }),
                _owner: None,
                environment: None,
            };
            store.persist(&store.state)?;
            prune_session_files(&store.root, &[])?;
            return Ok(store);
        }

        match load_state(&state_path) {
            Ok(LoadedState {
                mut state,
                rewrite,
                removed_agent_sessions,
            }) => {
                if let Err(reason) = validate_state(&state) {
                    return reset_after_corruption(root, &state_path, reason);
                }
                // Before the index forgets them, so their files are never pruned.
                keep_removed_agent_sessions(&root, removed_agent_sessions)?;
                let before = state.clone();
                normalize_retention(&mut state);
                migrate_sidebar(&mut state);
                index_schema::upgrade(&mut state, &root);
                let store = Self {
                    root,
                    state,
                    recovery_warning: None,
                    _owner: None,
                    environment: None,
                };
                if rewrite || store.state != before {
                    store.persist(&store.state)?;
                }
                let retained = store
                    .state
                    .sessions
                    .iter()
                    .map(|session| session.session_id.clone())
                    .collect::<Vec<_>>();
                prune_session_files(&store.root, &retained)?;
                sweep_projectless_folders(&store.root, &store.state);
                for session in &store.state.sessions {
                    crate::queued_attachments::Store::new(&store.root, &session.session_id)
                        .prune_unreferenced(
                            &session
                                .queued_prompts
                                .iter()
                                .flat_map(|q| q.attachments.clone())
                                .collect::<Vec<_>>(),
                        )?;
                    crate::queued_mentions::Store::new(&store.root, &session.session_id)
                        .prune_unreferenced(
                            &session
                                .queued_prompts
                                .iter()
                                .flat_map(|q| q.mentions.clone())
                                .collect::<Vec<_>>(),
                        )?;
                }
                Ok(store)
            }
            Err(LoadFailure::UnsupportedSchema(version)) => {
                Err(DurableStoreError::UnsupportedSchema(version))
            }
            Err(LoadFailure::Io(error)) => Err(DurableStoreError::Io(error)),
            Err(LoadFailure::Corrupt(reason)) => reset_after_corruption(root, &state_path, reason),
            #[cfg(windows)]
            Err(LoadFailure::WindowsAliases(reason)) => Err(DurableStoreError::Invalid(reason)),
        }
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn schema_version(&self) -> u32 {
        self.state.schema_version
    }

    pub(crate) fn recovery_warning(&self) -> Option<&str> {
        self.recovery_warning.as_deref()
    }

    pub(crate) fn contains_session(&self, session_id: &SessionId) -> bool {
        self.state
            .sessions
            .iter()
            .any(|session| &session.session_id == session_id)
    }

    pub(crate) fn contains_project(&self, project_id: &WorkspaceRootId) -> bool {
        self.state
            .projects
            .iter()
            .any(|project| &project.workspace_root == project_id)
    }

    pub(crate) fn contains_section(&self, section_id: &SectionId) -> bool {
        self.state
            .sections
            .iter()
            .any(|section| &section.id == section_id)
    }

    /// The owned folder of one projectless conversation, whether or not it
    /// has been created yet.
    pub(crate) fn projectless_workspace(&self, session_id: &SessionId) -> PathBuf {
        self.root
            .join(PROJECTLESS_DIRECTORY)
            .join(session_id.as_str())
    }

    /// Allocate a projectless conversation's own folder and the workspace
    /// identity that names it (no listed project). The folder exists before
    /// any Agent starts in it; if no conversation is ever recorded for it,
    /// the startup sweep takes it back.
    pub(crate) fn prepare_projectless_workspace(
        &self,
        session_id: &SessionId,
    ) -> Result<(WorkspaceRootId, AgentPath), DurableStoreError> {
        let directory = self.projectless_workspace(session_id);
        fs::create_dir_all(&directory)?;
        let path = AgentPath::new(directory.to_string_lossy().into_owned())
            .map_err(|error| DurableStoreError::Invalid(error.to_string()))?;
        Ok((WorkspaceRootId::new(), path))
    }

    /// Take back a folder `prepare_projectless_workspace` allocated for a
    /// conversation that was never recorded (its launch failed first). A
    /// recorded conversation's folder is `delete_session`'s to remove.
    pub(crate) fn discard_projectless_workspace(&self, session_id: &SessionId) {
        let owned = self.root.join(PROJECTLESS_DIRECTORY);
        projectless_directory::remove_if_unused(
            &self.state,
            &owned,
            &self.projectless_workspace(session_id),
        );
    }

    pub(crate) fn snapshot(&self) -> GetDurableStateResponse {
        GetDurableStateResponse {
            schema_version: self.schema_version(),
            settings: UserSettings {
                generate_session_titles: crate::conversation_titles::metadata::generation_choice(
                    &self.root,
                ),
                generate_muse_titles: crate::conversation_titles::metadata::muse_generation_choice(
                    &self.root,
                ),
                title_models: Some(crate::conversation_titles::metadata::title_models(
                    &self.root,
                )),
                claude_requests_as_synchord: crate::claude_entrypoint::choice(&self.root),
                run_repository_hooks: crate::git::repository_hooks::choice(&self.root),
                ..self.state.settings.clone()
            },
            projects: self
                .state
                .projects
                .iter()
                .map(|project| self.describe_project(project))
                .collect(),
            sessions: self
                .state
                .sessions
                .iter()
                .map(|session| self.durable_session(session))
                .collect(),
            sections: self.sidebar_sections(),
        }
    }

    /// Custom sidebar sections in sidebar order.
    pub(crate) fn sidebar_sections(&self) -> Vec<SidebarSection> {
        self.state
            .sections
            .iter()
            .enumerate()
            .map(|(index, section)| SidebarSection {
                id: section.id.clone(),
                name: section.name.clone(),
                position: index as u64,
            })
            .collect()
    }

    /// The index only: no settings, native-history sidecar reads or queued prompts.
    pub(crate) fn session_catalog(
        &self,
    ) -> (
        Vec<DurableProject>,
        Vec<StoredSessionIdentity>,
        Vec<SidebarSection>,
    ) {
        (
            self.state
                .projects
                .iter()
                .map(|project| self.describe_project(project))
                .collect(),
            self.state.sessions.clone(),
            self.sidebar_sections(),
        )
    }

    pub(crate) fn durable_session(&self, session: &StoredSessionIdentity) -> DurableSession {
        DurableSession {
            session_id: session.session_id.clone(),
            workspace_root: session.workspace_root.clone(),
            workspace_path: session.workspace_path.clone(),
            agent: session.agent,
            agent_version: session.agent_version.clone(),
            transport: session.effective_transport(),
            native_origin: crate::native_history::origin::read(&self.root, &session.session_id)
                .filter(|origin| {
                    origin.agent == session.agent
                        && ((origin.transport == session.effective_transport()
                            && (origin.native_session_id == session.native_session_id
                                || self.rewound_from(session, &origin.native_session_id)))
                            || (matches!(session.agent, AgentKind::Codex | AgentKind::Claude)
                                && session.effective_transport() == SessionTransport::Native
                                && origin.transport == SessionTransport::Native
                                && origin.native_session_id.starts_with("desktop:"))
                            || (session.agent == AgentKind::Antigravity
                                && session.effective_transport()
                                    == SessionTransport::AntigravityServer
                                && matches!(
                                    origin.transport,
                                    SessionTransport::Native | SessionTransport::AntigravityServer
                                )))
                }),
            // The service fills a head's link from its lead's team record.
            attached_to_session_id: session.attached_to.as_ref().map(|p| p.session_id.clone()),
            team_lead: None,
            title: session.title.clone(),
            title_source: crate::conversation_titles::metadata::source(
                &self.root,
                &session.session_id,
                &session.title,
            ),
            favorite: session.favorite,
            archived: session.archived,
            project_id: session.listing_project(),
            section_id: session.section_id.clone(),
            section_position: session.section_position,
            projectless: session.projectless,
            queued_prompts: session.queued_prompts.clone(),
            created_at_unix_ms: session.created_at_unix_ms,
            updated_at_unix_ms: session.updated_at_unix_ms,
        }
    }

    pub(crate) fn update_settings(
        &mut self,
        settings: UserSettings,
    ) -> Result<UserSettings, DurableStoreError> {
        validate_settings(&settings).map_err(DurableStoreError::Invalid)?;
        let title_choice = settings.generate_session_titles;
        let muse_title_choice = settings.generate_muse_titles;
        let title_models = settings.title_models.clone();
        let claude_name = settings.claude_requests_as_synchord;
        let repository_hooks = settings.run_repository_hooks;
        // An older desktop still sends the retired cap.
        let settings = UserSettings {
            retired_max_live_sessions: None,
            generate_session_titles: None,
            generate_muse_titles: None,
            title_models: None,
            claude_requests_as_synchord: None,
            run_repository_hooks: None,
            ..settings
        };
        let mut next = self.state.clone();
        next.settings = settings.clone();
        self.commit(next)?;
        if let Some(enabled) = title_choice {
            crate::conversation_titles::metadata::set_generation(&self.root, enabled)?;
        }
        if let Some(enabled) = muse_title_choice {
            crate::conversation_titles::metadata::set_muse_generation(&self.root, enabled)?;
        }
        if let Some(models) = &title_models {
            crate::conversation_titles::metadata::set_title_models(&self.root, models)?;
        }
        // Read by each Claude Code launch; a conversation already running
        // keeps the name it started with until its process starts again.
        if let Some(synchord) = claude_name {
            crate::claude_entrypoint::set_choice(&self.root, synchord)?;
        }
        // Read by the next git Synchord starts for the person.
        if let Some(run) = repository_hooks {
            crate::git::repository_hooks::set_choice(&self.root, run)?;
        }
        Ok(self.snapshot().settings)
    }

    pub(crate) fn touch_project(
        &mut self,
        workspace_path: &AgentPath,
    ) -> Result<WorkspaceRootId, DurableStoreError> {
        validate_text("workspace path", workspace_path.as_str(), MAX_PATH_BYTES)
            .map_err(DurableStoreError::Capacity)?;
        let mut next = self.state.clone();
        let now = next_timestamp(&next)?;
        let workspace_root = if let Some(project) = next
            .projects
            .iter_mut()
            .find(|project| project.workspace_path == *workspace_path)
        {
            project.last_opened_at_unix_ms = now;
            project.workspace_root.clone()
        } else {
            // Past the cap a project listed without conversations makes room
            // (`normalize_retention`). One whose conversations would go with
            // it never does: they used to, unseen, and their files went at
            // the next start.
            if next.projects.len() >= MAX_PROJECTS
                && next
                    .projects
                    .iter()
                    .all(|project| project_in_use(&next, &project.workspace_root))
            {
                return Err(DurableStoreError::Capacity(PROJECT_LIMIT.into()));
            }
            let workspace_root = WorkspaceRootId::new();
            next.projects.push(StoredProject {
                workspace_root: workspace_root.clone(),
                workspace_path: workspace_path.clone(),
                last_opened_at_unix_ms: now,
            });
            workspace_root
        };
        normalize_retention(&mut next);
        self.commit(next)?;
        Ok(workspace_root)
    }

    /// The project for this path, if it is listed.
    pub(crate) fn project(&self, workspace_path: &AgentPath) -> Option<DurableProject> {
        self.state
            .projects
            .iter()
            .find(|project| project.workspace_path == *workspace_path)
            .map(|project| self.describe_project(project))
    }

    pub(crate) fn update_project(
        &self,
        id: &WorkspaceRootId,
        name: Option<String>,
        folders: Option<Vec<AgentPath>>,
        worktree_setup: Option<synchord_protocol::ProjectWorktreeSetup>,
    ) -> Result<DurableProject, DurableStoreError> {
        let project = self
            .state
            .projects
            .iter()
            .find(|p| &p.workspace_root == id)
            .ok_or_else(|| DurableStoreError::Invalid("Project not found".into()))?;
        crate::project_details::update(
            &self.root,
            id,
            &project.workspace_path,
            name,
            folders,
            worktree_setup,
        )
        .map_err(DurableStoreError::Invalid)?;
        Ok(self.describe_project(project))
    }

    pub(crate) fn project_extra_folders(
        &self,
        id: &WorkspaceRootId,
    ) -> Result<Vec<String>, DurableStoreError> {
        let project = self
            .state
            .projects
            .iter()
            .find(|p| &p.workspace_root == id)
            .ok_or_else(|| DurableStoreError::Invalid("Project not found".into()))?;
        crate::project_details::extra_folders(&self.root, id, &project.workspace_path)
            .map_err(DurableStoreError::Invalid)
    }

    /// Take a project off the list. Only one without conversations: a
    /// project's conversations are listed under it, and removing it must not
    /// remove them. Its folder is not touched.
    pub(crate) fn remove_project(
        &mut self,
        workspace_path: &AgentPath,
    ) -> Result<bool, DurableStoreError> {
        let Some(project) = self
            .state
            .projects
            .iter()
            .find(|project| project.workspace_path == *workspace_path)
        else {
            return Ok(false);
        };
        if self.state.sessions.iter().any(|session| {
            // Listed under it, or running in its folder: either tie keeps the
            // project while the conversation does. Moving a conversation's
            // listing elsewhere does not free the folder it still runs in.
            session.project_id() == project.workspace_root
                || session.workspace_root == project.workspace_root
                || session.workspace_path == *workspace_path
        }) {
            return Err(DurableStoreError::Invalid(
                "the project still has conversations; delete them first".to_owned(),
            ));
        }
        let mut next = self.state.clone();
        next.projects
            .retain(|project| project.workspace_path != *workspace_path);
        self.commit(next)?;
        Ok(true)
    }

    /// A Synchord worktree's project record once the worktree is gone or
    /// archived, when nothing needs it: no conversation listed under it or
    /// running in it, and nothing of the person's own on it. A conversation
    /// moved into a worktree made one, which outlived the move back and the
    /// worktree, listed first as the start page's folder.
    pub(crate) fn forget_unused_folder(
        &mut self,
        workspace_path: &AgentPath,
    ) -> Result<bool, DurableStoreError> {
        let Some(project) = self
            .state
            .projects
            .iter()
            .find(|project| project.workspace_path == *workspace_path)
        else {
            return Ok(false);
        };
        let used = self.state.sessions.iter().any(|session| {
            session.project_id() == project.workspace_root
                || session.workspace_root == project.workspace_root
                || crate::path_guard::contains_workspace(workspace_path, &session.workspace_path)
        });
        if used
            || crate::project_details::has_own(&self.root, &project.workspace_root, workspace_path)
        {
            return Ok(false);
        }
        let mut next = self.state.clone();
        next.projects
            .retain(|project| project.workspace_path != *workspace_path);
        self.commit(next)?;
        Ok(true)
    }

    /// Register before the first side prompt. This is an Agent-neutral index;
    /// adapters are responsible for proving native retention or saving a local transcript.
    pub(crate) fn record_saved_side(
        &mut self,
        parent_id: &SessionId,
        snapshot: &synchord_protocol::SessionSnapshot,
        agent: &AgentImplementation,
        native_id: String,
        native_history: bool,
    ) -> Result<(), DurableStoreError> {
        let parent = self
            .session(parent_id)
            .cloned()
            .ok_or_else(|| DurableStoreError::Invalid("parent conversation not found".into()))?;
        if parent.attached_to.is_some()
            || parent.session_id == snapshot.session_id
            || parent.agent != agent.id
            || parent.effective_transport() != snapshot.transport
            || parent.workspace_root != snapshot.workspace_root
            || parent.workspace_path != snapshot.workspace_path
            || parent.native_session_id == native_id
        {
            return Err(DurableStoreError::Invalid(
                "Saved side identity does not match its parent.".into(),
            ));
        }
        if self.state.sessions.iter().any(|s| {
            s.session_id != snapshot.session_id
                && s.agent == agent.id
                && s.effective_transport() == snapshot.transport
                && s.native_session_id == native_id
        }) {
            return Err(DurableStoreError::Invalid(
                "This native conversation already has a saved identity; reopen it instead.".into(),
            ));
        }
        self.record_session_as(
            snapshot.session_id.clone(),
            parent.workspace_root,
            parent.workspace_path,
            agent,
            native_id,
            snapshot.transport,
            parent.projectless,
            Some(StoredSessionParent {
                session_id: parent_id.clone(),
                native_session_id: parent.native_session_id,
                native_history,
            }),
        )
    }

    pub(crate) fn saved_sides(&self, parent: &SessionId) -> Vec<DurableSession> {
        self.state
            .sessions
            .iter()
            .filter(|s| {
                s.attached_to
                    .as_ref()
                    .is_some_and(|p| p.session_id == *parent)
            })
            .map(|s| self.durable_session(s))
            .collect()
    }

    pub(crate) fn attached_refusal(&self, id: &SessionId) -> Option<String> {
        let legacy = match crate::side_store::saved(&self.root, id) {
            Ok(records) => records,
            Err(error) => {
                return Some(format!(
                    "Saved side history is unreadable: {error}. No conversation was deleted; restore its record before deleting the parent."
                ));
            }
        };
        if !legacy.is_empty() {
            return Some(format!(
                "Delete this conversation's saved side conversations first ({}). No conversation was deleted.",
                legacy
                    .iter()
                    .map(|r| r.side_session_id.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        let children = self
            .state
            .sessions
            .iter()
            .filter(|s| s.attached_to.as_ref().is_some_and(|p| p.session_id == *id))
            .map(|s| s.session_id.to_string())
            .collect::<Vec<_>>();
        (!children.is_empty()).then(|| format!("Delete this conversation's saved side conversations first ({}). No conversation was deleted.", children.join(", ")))
    }

    pub(crate) fn native_attached_refusal(
        &self,
        identity: &synchord_protocol::NativeSessionIdentity,
    ) -> Option<String> {
        for parent in &self.state.sessions {
            if parent.agent == identity.agent
                && parent.effective_transport() == identity.transport
                && parent.native_session_id == identity.native_session_id
            {
                match crate::side_store::saved(&self.root,&parent.session_id) {
                    Ok(records) if !records.is_empty() => return Some("Delete the saved side conversations before their native parent. No history was deleted.".into()),
                    Err(error) => return Some(format!("Saved side history is unreadable: {error}. No history was deleted.")),
                    _=>{},
                }
            }
        }
        let children = self
            .state
            .sessions
            .iter()
            .filter(|s| {
                s.agent == identity.agent
                    && s.effective_transport() == identity.transport
                    && s.attached_to.as_ref().is_some_and(|p| {
                        p.native_session_id == identity.native_session_id
                            || self.session(&p.session_id).is_some_and(|parent| {
                                parent.native_session_id == identity.native_session_id
                            })
                    })
            })
            .map(|s| s.session_id.to_string())
            .collect::<Vec<_>>();
        (!children.is_empty()).then(|| format!("Delete the saved side conversations before their native parent ({}). No history was deleted.", children.join(", ")))
    }

    pub(crate) fn record_session(
        &mut self,
        session_id: SessionId,
        workspace_root: WorkspaceRootId,
        workspace_path: AgentPath,
        agent: &AgentImplementation,
        native_session_id: String,
        transport: SessionTransport,
    ) -> Result<(), DurableStoreError> {
        self.record_session_as(
            session_id,
            workspace_root,
            workspace_path,
            agent,
            native_session_id,
            transport,
            false,
            None,
        )
    }

    /// Register a projectless conversation: its `workspace_root`
    /// names no listed project and its folder is the owned one
    /// `prepare_projectless_workspace` allocated. Everything else a
    /// registration carries -- title, queue, filing -- is the same.
    pub(crate) fn record_projectless_session(
        &mut self,
        session_id: SessionId,
        workspace_root: WorkspaceRootId,
        workspace_path: AgentPath,
        agent: &AgentImplementation,
        native_session_id: String,
        transport: SessionTransport,
    ) -> Result<(), DurableStoreError> {
        self.record_session_as(
            session_id,
            workspace_root,
            workspace_path,
            agent,
            native_session_id,
            transport,
            true,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn record_session_as(
        &mut self,
        session_id: SessionId,
        workspace_root: WorkspaceRootId,
        workspace_path: AgentPath,
        agent: &AgentImplementation,
        native_session_id: String,
        transport: SessionTransport,
        projectless: bool,
        attached_to: Option<StoredSessionParent>,
    ) -> Result<(), DurableStoreError> {
        validate_text("workspace path", workspace_path.as_str(), MAX_PATH_BYTES)
            .map_err(DurableStoreError::Capacity)?;
        validate_text("Agent version", &agent.version, MAX_AGENT_VERSION_BYTES)
            .map_err(DurableStoreError::Capacity)?;
        validate_text("native session ID", &native_session_id, MAX_NATIVE_ID_BYTES)
            .map_err(DurableStoreError::Capacity)?;
        if !projectless
            && !self.state.projects.iter().any(|project| {
                project.workspace_root == workspace_root
                    && crate::path_guard::contains_workspace(
                        &project.workspace_path,
                        &workspace_path,
                    )
            })
        {
            return Err(DurableStoreError::Invalid(
                "session project identity is not present in durable state".to_owned(),
            ));
        }
        let mut next = self.state.clone();
        let now = next_timestamp(&next)?;
        let existing = next
            .sessions
            .iter()
            .find(|session| session.session_id == session_id);
        // A new conversation never evicts an old one: the oldest used to go,
        // with its files, unseen. A listed one registered again
        // is not new.
        if existing.is_none() && next.sessions.len() >= MAX_SESSIONS {
            return Err(DurableStoreError::Capacity(SESSION_LIMIT.into()));
        }
        if let Some(previous) = existing
            && previous.attached_to.is_some()
            && (previous.native_session_id != native_session_id
                || previous.agent != agent.id
                || previous.effective_transport() != transport
                || previous.workspace_path != workspace_path
                || attached_to
                    .as_ref()
                    .is_some_and(|p| Some(p) != previous.attached_to.as_ref()))
        {
            return Err(DurableStoreError::Invalid(
                "A saved side must keep its original native identity and parent.".into(),
            ));
        }
        let existing_title = existing
            .map(|session| session.title.clone())
            .unwrap_or_default();
        let existing_favorite = existing.map(|session| session.favorite).unwrap_or(false);
        let existing_archived = existing.map(|session| session.archived).unwrap_or(false);
        let existing_created = existing.map(|session| session.created_at_unix_ms);
        // Re-registration replaces the whole record, so anything the user owns
        // has to be carried across it -- the queue for the same reason as the
        // title. Reopening a session must not silently drop what it was holding.
        let existing_queued = existing
            .map(|session| session.queued_prompts.clone())
            .unwrap_or_default();
        // Filing is the person's too: which project lists the conversation
        // and which section holds it survive a reopen exactly as its title
        // does. A first registration lists it where it runs, in no section.
        let existing_project = existing.map(|session| session.project_id());
        let attached_to = attached_to.or_else(|| existing.and_then(|s| s.attached_to.clone()));
        let existing_section = existing.and_then(|session| session.section_id.clone());
        let existing_position = existing.and_then(|session| session.section_position);
        next.sessions
            .retain(|session| session.session_id != session_id);
        next.sessions.push(StoredSessionIdentity {
            session_id,
            workspace_root: workspace_root.clone(),
            workspace_path,
            agent: agent.id,
            agent_version: agent.version.clone(),
            native_session_id,
            attached_to,
            transport: Some(transport),
            title: existing_title,
            favorite: existing_favorite,
            archived: existing_archived,
            project_id: existing_project
                .and_then(|project| stored_listing(project, &workspace_root)),
            section_id: existing_section,
            section_position: existing_position,
            projectless,
            queued_prompts: existing_queued,
            created_at_unix_ms: existing_created.unwrap_or(now),
            updated_at_unix_ms: now,
        });
        normalize_retention(&mut next);
        // Nothing is swept here. A registration makes no room -- a new
        // conversation past the cap is refused above, and every
        // conversation's project is listed -- and a conversation being
        // created has its journal and its tool restrictions before the index
        // names it: a sweep by the index alone took them, and the
        // conversation reopened without its restrictions. Whatever the index
        // lets go of is swept at the next start, before anything opens.
        self.commit(next)
    }

    /// Change execution identity only. Filing, queue, native identity and history are retained.
    pub(crate) fn relocate_session(
        &mut self,
        id: &SessionId,
        from: &AgentPath,
        to: &AgentPath,
    ) -> Result<(), DurableStoreError> {
        let old = self
            .session(id)
            .cloned()
            .ok_or_else(|| DurableStoreError::Invalid("session not found".into()))?;
        if old.workspace_path == *to {
            return Ok(());
        }
        if old.workspace_path != *from || old.projectless {
            return Err(DurableStoreError::Invalid(
                "conversation root changed outside relocation".into(),
            ));
        }
        let target = self.touch_project(to)?;
        let mut next = self.state.clone();
        let now = next_timestamp(&next)?;
        let s = next
            .sessions
            .iter_mut()
            .find(|s| s.session_id == *id)
            .expect("session exists");
        let listing = s.project_id();
        s.workspace_root = target.clone();
        s.workspace_path = to.clone();
        s.project_id = stored_listing(listing, &target);
        s.updated_at_unix_ms = now;
        self.commit(next)
    }

    pub(crate) fn session(&self, session_id: &SessionId) -> Option<&StoredSessionIdentity> {
        self.state
            .sessions
            .iter()
            .find(|session| &session.session_id == session_id)
    }

    /// The native ids of `agent`'s conversations saved here.
    pub(crate) fn native_ids(
        &self,
        agent: synchord_protocol::AgentKind,
    ) -> std::collections::HashSet<String> {
        self.state
            .sessions
            .iter()
            .filter(|session| session.agent == agent && !session.native_session_id.is_empty())
            .map(|session| session.native_session_id.clone())
            .collect()
    }

    /// Saved conversations for `agent`, as `(session_id, title, native_session_id)`.
    pub(crate) fn sessions_for(
        &self,
        agent: synchord_protocol::AgentKind,
    ) -> Vec<(SessionId, String, String)> {
        self.state
            .sessions
            .iter()
            .filter(|session| session.agent == agent)
            .map(|session| {
                (
                    session.session_id.clone(),
                    session.title.clone(),
                    session.native_session_id.clone(),
                )
            })
            .collect()
    }

    pub(crate) fn find_native(
        &self,
        identity: &synchord_protocol::NativeSessionIdentity,
    ) -> Option<DurableSession> {
        let same = |session: &&StoredSessionIdentity| {
            session.agent == identity.agent && session.effective_transport() == identity.transport
        };
        let stored = self
            .state
            .sessions
            .iter()
            .filter(same)
            .find(|session| session.native_session_id == identity.native_session_id)
            .or_else(|| self.rewound(identity))?;
        Some(self.durable_session(stored))
    }

    /// The conversation that left this native session as it went back, or
    /// had it begun for that: it is that conversation's, though not the one
    /// it is in.
    pub(crate) fn rewound(
        &self,
        identity: &synchord_protocol::NativeSessionIdentity,
    ) -> Option<&StoredSessionIdentity> {
        if identity.agent != AgentKind::Muse {
            return None;
        }
        let owner = crate::muse_rewind::owner(&self.root, &identity.native_session_id)?;
        self.session(&owner).filter(|session| {
            session.agent == identity.agent
                && session.effective_transport() == identity.transport
                && session.native_session_id != identity.native_session_id
        })
    }

    /// Whether the conversation was in this native session before it went
    /// back.
    fn rewound_from(&self, session: &StoredSessionIdentity, native: &str) -> bool {
        session.agent == AgentKind::Muse
            && crate::muse_rewind::moved_between(&self.root, &session.session_id, native)
    }

    /// Stage the read-only transcript and provenance, then publish one index
    /// change. Import never launches a process or evicts another conversation.
    pub(crate) fn import_native(
        &mut self,
        read: synchord_protocol::ReadNativeSessionResponse,
    ) -> Result<synchord_protocol::ImportNativeSessionResponse, DurableStoreError> {
        let identity = &read.session.identity;
        crate::native_history::validate_identity(identity).map_err(DurableStoreError::Invalid)?;
        if let Some(session) = self.find_native(identity) {
            return Ok(synchord_protocol::ImportNativeSessionResponse {
                session,
                already_imported: true,
                copied_to_continue: false,
                source_newer: false,
            });
        }
        if !read.history_complete && !read.truncated {
            return Err(DurableStoreError::Invalid(
                "The native transcript is incomplete; refresh its history before importing".into(),
            ));
        }
        self.record_native_history(
            read.session,
            crate::native_history::preview_events(read.events, read.truncated),
            None,
        )
    }

    /// Register a retired Antigravity CLI conversation as read-only, preserving
    /// its origin even with no local turns. Do not invent a complete transcript
    /// or replay the summary's preview as a message. This remains the fallback
    /// when a native transcript cannot be decoded completely.
    pub(crate) fn register_antigravity_history(
        &mut self,
        summary: synchord_protocol::NativeSessionSummary,
    ) -> Result<synchord_protocol::ImportNativeSessionResponse, DurableStoreError> {
        if summary.identity.agent != AgentKind::Antigravity
            || summary.identity.transport != SessionTransport::Native
        {
            return Err(DurableStoreError::Invalid(
                "Summary-only history requires Antigravity's original CLI transport".into(),
            ));
        }
        self.record_native_history(summary, Vec::new(), None)
    }

    /// A continuation is a separate server identity; a prior read-only import
    /// remains intact. Its source provenance makes retries idempotent.
    pub(crate) fn find_native_copy(
        &self,
        identity: &synchord_protocol::NativeSessionIdentity,
    ) -> Option<DurableSession> {
        self.state
            .sessions
            .iter()
            .rev()
            .find(|session| {
                ((session.agent == AgentKind::Antigravity
                    && session.effective_transport() == SessionTransport::AntigravityServer)
                    || (session.agent == AgentKind::Codex
                        && identity.agent == AgentKind::Codex
                        && identity.native_session_id.starts_with("desktop:")
                        && session.effective_transport() == SessionTransport::Native)
                    || (session.agent == AgentKind::Claude
                        && identity.agent == AgentKind::Claude
                        && identity.native_session_id.starts_with("desktop:")
                        && session.effective_transport() == SessionTransport::Native))
                    && crate::native_history::origin::read(&self.root, &session.session_id).as_ref()
                        == Some(identity)
            })
            .map(|session| self.durable_session(session))
    }

    pub(crate) fn import_antigravity_copy(
        &mut self,
        summary: synchord_protocol::NativeSessionSummary,
        events: Vec<synchord_protocol::SessionEvent>,
        session_id: SessionId,
        fork: crate::session::NativeFork,
        options: Vec<synchord_protocol::SessionConfigOption>,
    ) -> Result<synchord_protocol::ImportNativeSessionResponse, DurableStoreError> {
        if summary.identity.agent != AgentKind::Antigravity
            || !matches!(
                summary.identity.transport,
                SessionTransport::Native | SessionTransport::AntigravityServer
            )
        {
            return Err(DurableStoreError::Invalid(
                "Only Antigravity native history can be continued".into(),
            ));
        }
        self.record_native_history(summary, events, Some((session_id, fork, options)))
    }

    pub(crate) fn import_claude_desktop_copy(
        &mut self,
        summary: synchord_protocol::NativeSessionSummary,
        events: Vec<synchord_protocol::SessionEvent>,
        session_id: SessionId,
        native_session_id: String,
        options: Vec<synchord_protocol::SessionConfigOption>,
    ) -> Result<synchord_protocol::ImportNativeSessionResponse, DurableStoreError> {
        if summary.identity.agent != AgentKind::Claude
            || summary.identity.transport != SessionTransport::Native
            || !summary.identity.native_session_id.starts_with("desktop:")
        {
            return Err(DurableStoreError::Invalid(
                "Only Claude Code desktop history can use this copy route".into(),
            ));
        }
        self.record_native_history(
            summary,
            events,
            Some((
                session_id,
                crate::session::NativeFork {
                    native_session_id,
                    pending: None,
                    state: None,
                },
                options,
            )),
        )
    }

    pub(crate) fn import_codex_desktop_copy(
        &mut self,
        summary: synchord_protocol::NativeSessionSummary,
        events: Vec<synchord_protocol::SessionEvent>,
        session_id: SessionId,
        native_session_id: String,
        options: Vec<synchord_protocol::SessionConfigOption>,
    ) -> Result<synchord_protocol::ImportNativeSessionResponse, DurableStoreError> {
        if summary.identity.agent != AgentKind::Codex
            || summary.identity.transport != SessionTransport::Native
            || !summary.identity.native_session_id.starts_with("desktop:")
        {
            return Err(DurableStoreError::Invalid(
                "Only Codex desktop history can use this copy route".into(),
            ));
        }
        self.record_native_history(
            summary,
            events,
            Some((
                session_id,
                crate::session::NativeFork {
                    native_session_id,
                    pending: None,
                    state: None,
                },
                options,
            )),
        )
    }

    fn record_native_history(
        &mut self,
        summary: synchord_protocol::NativeSessionSummary,
        mut events: Vec<synchord_protocol::SessionEvent>,
        copy: Option<(
            SessionId,
            crate::session::NativeFork,
            Vec<synchord_protocol::SessionConfigOption>,
        )>,
    ) -> Result<synchord_protocol::ImportNativeSessionResponse, DurableStoreError> {
        let identity = &summary.identity;
        crate::native_history::validate_identity(identity).map_err(DurableStoreError::Invalid)?;
        if copy.is_none()
            && let Some(session) = self.find_native(identity)
        {
            return Ok(synchord_protocol::ImportNativeSessionResponse {
                session,
                already_imported: true,
                copied_to_continue: false,
                source_newer: false,
            });
        }
        if summary.busy {
            return Err(DurableStoreError::Invalid("Finish the native session's active turn or pending request in its current client before importing".into()));
        }
        if self.state.sessions.len() >= MAX_SESSIONS {
            return Err(DurableStoreError::Capacity(SESSION_LIMIT.into()));
        }
        let workspace_path = summary.workspace_path.ok_or_else(|| {
            DurableStoreError::Invalid("The native session did not report its workspace".into())
        })?;
        validate_text("workspace path", workspace_path.as_str(), MAX_PATH_BYTES)
            .map_err(DurableStoreError::Invalid)?;
        if !Path::new(workspace_path.as_str()).is_absolute()
            || !Path::new(workspace_path.as_str()).is_dir()
        {
            return Err(DurableStoreError::Invalid(
                "The native session's original workspace is unavailable".into(),
            ));
        }
        let transport = if copy.is_some() {
            if matches!(identity.agent, AgentKind::Codex | AgentKind::Claude) {
                SessionTransport::Native
            } else {
                SessionTransport::AntigravityServer
            }
        } else {
            identity.transport
        };
        let native_id = copy
            .as_ref()
            .map(|(_, fork, _)| fork.native_session_id.clone())
            .unwrap_or_else(|| identity.native_session_id.clone());
        let copied_to_continue = copy
            .as_ref()
            .is_some_and(|(_, fork, _)| fork.native_session_id != identity.native_session_id);
        let config_options = copy
            .as_ref()
            .map(|(_, _, options)| options.clone())
            .unwrap_or_default();
        let copy_state = copy.as_ref().and_then(|(_, fork, _)| fork.state.as_deref());
        let mut next = self.state.clone();
        let now = next_timestamp(&next)?;
        let workspace_root = if let Some(project) = next
            .projects
            .iter()
            .find(|project| project.workspace_path == workspace_path)
        {
            project.workspace_root.clone()
        } else {
            if next.projects.len() >= MAX_PROJECTS {
                return Err(DurableStoreError::Capacity(PROJECT_LIMIT.into()));
            }
            let workspace_root = WorkspaceRootId::new();
            next.projects.push(StoredProject {
                workspace_root: workspace_root.clone(),
                workspace_path: workspace_path.clone(),
                last_opened_at_unix_ms: now,
            });
            workspace_root
        };
        let session_id = copy
            .as_ref()
            .map(|(session, _, _)| session.clone())
            .unwrap_or_default();
        let mut title = summary.title;
        while title.len() > MAX_SETTING_BYTES {
            title.pop();
        }
        next.sessions.push(StoredSessionIdentity {
            attached_to: None,
            session_id: session_id.clone(),
            workspace_root: workspace_root.clone(),
            workspace_path: workspace_path.clone(),
            agent: identity.agent,
            agent_version: "unknown".into(),
            native_session_id: native_id,
            transport: Some(transport),
            title,
            favorite: false,
            archived: false,
            // Listed where it runs.
            project_id: None,
            section_id: None,
            section_position: None,
            projectless: false,
            queued_prompts: Vec::new(),
            created_at_unix_ms: now,
            updated_at_unix_ms: now,
        });
        for (index, event) in events.iter_mut().enumerate() {
            event.session_id = session_id.clone();
            event.seq = index as u64 + 1;
        }
        let mut snapshot = synchord_protocol::SessionSnapshot {
            session_id: session_id.clone(),
            workspace_root,
            workspace_path,
            transport,
            seq: 0,
            runtime: synchord_protocol::SessionRuntimeState::Exited,
            config_options,
            commands: Vec::new(),
            accepts_image_prompts: false,
            image_input_supported: None,
            file_input_media_types: Vec::new(),
            accepts_turn_steering: false,
            rewinds_conversation: false,
            rewinds_files_with_conversation: false,
            context_usage: None,
            tasks: None,
            goal: None,
            pending_plan: None,
            messages_closed: None,
            resident_sessions: None,
            turns: Vec::new(),
        };
        snapshot.apply_events(&events);
        // Item-only history contains no turn terminals. Absence is not a
        // running Synchord turn and must not fabricate a recovery warning.
        snapshot
            .turns
            .retain(|turn| turn.status != synchord_protocol::TurnStatus::Running);
        snapshot.runtime = synchord_protocol::SessionRuntimeState::Exited;
        crate::native_history::origin::create(&self.root, &session_id, identity)?;
        if let Err(error) =
            crate::session_settings::keep(&self.root, &session_id, &snapshot.config_options)
                .map_err(io::Error::other)
                .and_then(|()| {
                    session_snapshot::replace(&self.root, &snapshot, &events)
                        .map_err(io::Error::other)
                })
        {
            crate::native_history::origin::remove(&self.root, &session_id);
            return Err(DurableStoreError::Io(error));
        }
        if let Some(state) = copy_state
            && let Err(error) = state.save(&self.root, &session_id)
        {
            state.remove(&self.root, &session_id);
            crate::native_history::origin::remove(&self.root, &session_id);
            let _ = session_snapshot::remove(&self.root, &session_id);
            return Err(DurableStoreError::Invalid(error));
        }
        if let Err(error) = self.commit(next) {
            if let Some(state) = copy_state {
                state.remove(&self.root, &session_id);
            }
            crate::native_history::origin::remove(&self.root, &session_id);
            let _ = session_snapshot::remove(&self.root, &session_id);
            return Err(error);
        }
        let session = self
            .snapshot()
            .sessions
            .into_iter()
            .find(|session| session.session_id == session_id)
            .expect("committed import");
        Ok(synchord_protocol::ImportNativeSessionResponse {
            session,
            already_imported: false,
            copied_to_continue,
            source_newer: false,
        })
    }

    /// Publish a fork of `source` as a new conversation bound to the native
    /// branch `native_session_id`, with `events` (the source's history through
    /// the cut) as its transcript and the source's configuration, so reopening
    /// keeps its model, effort and approval mode. The source is not touched.
    pub(crate) fn fork_session(
        &mut self,
        source: &SessionId,
        native_session_id: String,
        mut events: Vec<synchord_protocol::SessionEvent>,
        config_options: Vec<synchord_protocol::SessionConfigOption>,
        pending: Option<&crate::pending_fork::PendingFork>,
        state: Option<&dyn crate::session::ForkState>,
    ) -> Result<DurableSession, DurableStoreError> {
        let source = self
            .session(source)
            .cloned()
            .ok_or_else(|| DurableStoreError::Invalid("durable session not found".to_owned()))?;
        if native_session_id.is_empty() || native_session_id.len() > MAX_SETTING_BYTES {
            return Err(DurableStoreError::Invalid(
                "The Agent reported an unusable fork identity".into(),
            ));
        }
        if self.state.sessions.len() >= MAX_SESSIONS {
            return Err(DurableStoreError::Capacity(SESSION_LIMIT.into()));
        }
        let mut next = self.state.clone();
        let now = next_timestamp(&next)?;
        let session_id = SessionId::new();
        let mut title = if source.title.trim().is_empty() {
            "Fork".to_owned()
        } else {
            format!("{} (fork)", source.title)
        };
        while title.len() > MAX_SETTING_BYTES {
            title.pop();
        }
        next.sessions.push(StoredSessionIdentity {
            attached_to: None,
            session_id: session_id.clone(),
            workspace_root: source.workspace_root.clone(),
            workspace_path: source.workspace_path.clone(),
            agent: source.agent,
            agent_version: source.agent_version.clone(),
            native_session_id: native_session_id.clone(),
            transport: Some(source.effective_transport()),
            title,
            favorite: false,
            archived: false,
            // Listed with its source; it starts in no section, as a new
            // conversation does.
            project_id: stored_listing(source.project_id(), &source.workspace_root),
            section_id: None,
            section_position: None,
            // A fork runs where its source runs: in a project folder, or in
            // the same owned folder for a projectless source (its folder
            // then outlives either conversation, until the last one goes).
            projectless: source.projectless,
            queued_prompts: Vec::new(),
            created_at_unix_ms: now,
            updated_at_unix_ms: now,
        });
        for (index, event) in events.iter_mut().enumerate() {
            event.session_id = session_id.clone();
            event.seq = index as u64 + 1;
        }
        let mut snapshot = synchord_protocol::SessionSnapshot {
            session_id: session_id.clone(),
            workspace_root: source.workspace_root.clone(),
            workspace_path: source.workspace_path.clone(),
            transport: source.effective_transport(),
            seq: 0,
            runtime: synchord_protocol::SessionRuntimeState::Exited,
            config_options,
            commands: Vec::new(),
            accepts_image_prompts: false,
            image_input_supported: None,
            file_input_media_types: Vec::new(),
            accepts_turn_steering: false,
            rewinds_conversation: false,
            rewinds_files_with_conversation: false,
            context_usage: None,
            tasks: None,
            goal: None,
            pending_plan: None,
            messages_closed: None,
            resident_sessions: None,
            turns: Vec::new(),
        };
        snapshot.apply_events(&events);
        snapshot.runtime = synchord_protocol::SessionRuntimeState::Exited;
        let launch_options_id = source
            .attached_to
            .as_ref()
            .map_or(&source.session_id, |parent| &parent.session_id);
        crate::session_tool_restrictions::copy(&self.root, launch_options_id, &session_id)?;
        crate::conversation_directory::copy(&self.root, &source, &snapshot, &native_session_id)?;
        if let Some(pending) = pending {
            crate::pending_fork::create(&self.root, &session_id, pending)?;
        }
        // The fork's settings are its source's, as this service holds them.
        if let Err(error) =
            crate::session_settings::keep(&self.root, &session_id, &snapshot.config_options)
                .map_err(io::Error::other)
                .and_then(|()| {
                    session_snapshot::replace(&self.root, &snapshot, &events)
                        .map_err(io::Error::other)
                })
        {
            crate::pending_fork::remove(&self.root, &session_id);
            return Err(DurableStoreError::Io(error));
        }
        if let Some(state) = state
            && let Err(error) = state.save(&self.root, &session_id)
        {
            state.remove(&self.root, &session_id);
            crate::pending_fork::remove(&self.root, &session_id);
            let _ = session_snapshot::remove(&self.root, &session_id);
            return Err(DurableStoreError::Invalid(error));
        }
        if let Err(error) = self.commit(next) {
            if let Some(state) = state {
                state.remove(&self.root, &session_id);
            }
            crate::pending_fork::remove(&self.root, &session_id);
            let _ = session_snapshot::remove(&self.root, &session_id);
            return Err(error);
        }
        // The pictures its copied turns name go with them: tools' results
        // and those sent with a turn.
        crate::tool_images::ToolImageStore::new(&self.root, &source.session_id).copy_named(
            &crate::tool_images::ToolImageStore::new(&self.root, &session_id),
            &crate::tool_images::named_images(&events),
        );
        crate::tool_outputs::ToolOutputStore::new(&self.root, &source.session_id).copy_named(
            &crate::tool_outputs::ToolOutputStore::new(&self.root, &session_id),
            &events,
        );
        Ok(self
            .snapshot()
            .sessions
            .into_iter()
            .find(|session| session.session_id == session_id)
            .expect("committed fork"))
    }

    pub(crate) fn update_session(
        &mut self,
        session_id: &SessionId,
        title: Option<String>,
        favorite: Option<bool>,
        archived: Option<bool>,
    ) -> Result<DurableSession, DurableStoreError> {
        let mut next = self.state.clone();
        let session = next
            .sessions
            .iter_mut()
            .find(|session| &session.session_id == session_id)
            .ok_or_else(|| DurableStoreError::Invalid("durable session not found".to_owned()))?;
        if let Some(title) = title {
            if !title.is_empty() {
                validate_text("session title", &title, MAX_SETTING_BYTES)
                    .map_err(DurableStoreError::Capacity)?;
            }
            crate::conversation_titles::metadata::set_source(
                &self.root,
                session_id,
                &title,
                synchord_protocol::SessionTitleSource::User,
            )?;
            session.title = title;
        }
        self.finish_session_update(next, session_id, favorite, archived)
    }

    /// Create a custom sidebar section after the existing ones.
    pub(crate) fn create_section(
        &mut self,
        name: String,
    ) -> Result<(SidebarSection, Vec<SidebarSection>), DurableStoreError> {
        let name = validate_section_name(&name).map_err(DurableStoreError::Invalid)?;
        if self.state.sections.len() >= MAX_SECTIONS {
            return Err(DurableStoreError::Capacity(format!(
                "the sidebar already holds {MAX_SECTIONS} sections; remove one before adding another"
            )));
        }
        let mut next = self.state.clone();
        let section = StoredSection {
            id: SectionId::new(),
            name,
        };
        next.sections.push(section);
        self.commit(next)?;
        let sections = self.sidebar_sections();
        let created = sections
            .last()
            .cloned()
            .expect("the committed section is listed");
        Ok((created, sections))
    }

    pub(crate) fn rename_section(
        &mut self,
        section_id: &SectionId,
        name: String,
    ) -> Result<Vec<SidebarSection>, DurableStoreError> {
        let name = validate_section_name(&name).map_err(DurableStoreError::Invalid)?;
        let mut next = self.state.clone();
        let section = next
            .sections
            .iter_mut()
            .find(|section| &section.id == section_id)
            .ok_or_else(|| DurableStoreError::Invalid("sidebar section not found".to_owned()))?;
        section.name = name;
        self.commit(next)?;
        Ok(self.sidebar_sections())
    }

    /// Remove a section. Its conversations are not removed with it: each
    /// simply leaves the section, as it was before sections existed.
    pub(crate) fn delete_section(
        &mut self,
        section_id: &SectionId,
    ) -> Result<Vec<SidebarSection>, DurableStoreError> {
        if !self
            .state
            .sections
            .iter()
            .any(|section| &section.id == section_id)
        {
            return Err(DurableStoreError::Invalid(
                "sidebar section not found".to_owned(),
            ));
        }
        let mut next = self.state.clone();
        next.sections.retain(|section| &section.id != section_id);
        for session in &mut next.sessions {
            if session.section_id.as_ref() == Some(section_id) {
                session.section_id = None;
                session.section_position = None;
            }
        }
        normalize_section_positions(&mut next);
        self.commit(next)?;
        Ok(self.sidebar_sections())
    }

    /// Set the sidebar's section order whole. A list that is not exactly the
    /// current sections, once each, is refused and changes nothing.
    pub(crate) fn reorder_sections(
        &mut self,
        section_ids: Vec<SectionId>,
    ) -> Result<Vec<SidebarSection>, DurableStoreError> {
        let mut seen = HashSet::new();
        if section_ids.len() != self.state.sections.len()
            || section_ids.iter().any(|id| {
                !seen.insert(id.as_str()) || !self.state.sections.iter().any(|s| &s.id == id)
            })
        {
            return Err(DurableStoreError::Invalid(
                "the new section order must name every section exactly once".to_owned(),
            ));
        }
        let mut next = self.state.clone();
        next.sections.sort_by_key(|section| {
            section_ids
                .iter()
                .position(|id| id == &section.id)
                .expect("the order was checked whole")
        });
        self.commit(next)?;
        Ok(self.sidebar_sections())
    }

    /// Set one section's conversation order whole, on the same terms as
    /// `reorder_sections`. Filing order is not activity: no conversation's
    /// `updated_at_unix_ms` moves, so recency order elsewhere is untouched.
    pub(crate) fn reorder_section_sessions(
        &mut self,
        section_id: &SectionId,
        session_ids: Vec<SessionId>,
    ) -> Result<Vec<DurableSession>, DurableStoreError> {
        if !self
            .state
            .sections
            .iter()
            .any(|section| &section.id == section_id)
        {
            return Err(DurableStoreError::Invalid(
                "sidebar section not found".to_owned(),
            ));
        }
        let members: HashSet<&str> = self
            .state
            .sessions
            .iter()
            .filter(|session| session.section_id.as_ref() == Some(section_id))
            .map(|session| session.session_id.as_str())
            .collect();
        let mut seen = HashSet::new();
        if session_ids.len() != members.len()
            || session_ids
                .iter()
                .any(|id| !seen.insert(id.as_str()) || !members.contains(id.as_str()))
        {
            return Err(DurableStoreError::Invalid(
                "the new order must name every conversation in the section exactly once".to_owned(),
            ));
        }
        let mut next = self.state.clone();
        for (position, session_id) in session_ids.iter().enumerate() {
            let session = next
                .sessions
                .iter_mut()
                .find(|session| &session.session_id == session_id)
                .expect("membership was checked whole");
            session.section_position = Some(position as u64);
        }
        self.commit(next)?;
        Ok(session_ids
            .iter()
            .map(|session_id| {
                let stored = self
                    .session(session_id)
                    .expect("the reordered conversation is stored");
                self.durable_session(stored)
            })
            .collect())
    }

    /// File one conversation: list it under another project and/or move it
    /// into or out of a section, and archive or unarchive it. Where it runs
    /// never changes. Filing alone does not move `updated_at_unix_ms`;
    /// archiving does, as it always has.
    pub(crate) fn update_session_organization(
        &mut self,
        session_id: &SessionId,
        project_id: Option<WorkspaceRootId>,
        section_id: Option<SectionId>,
        clear_section: bool,
        archived: Option<bool>,
    ) -> Result<DurableSession, DurableStoreError> {
        if section_id.is_some() && clear_section {
            return Err(DurableStoreError::Invalid(
                "say either a section to move into or that the section is cleared, not both"
                    .to_owned(),
            ));
        }
        let mut next = self.state.clone();
        if let Some(project_id) = &project_id
            && !next
                .projects
                .iter()
                .any(|project| &project.workspace_root == project_id)
        {
            return Err(DurableStoreError::Invalid("project not found".to_owned()));
        }
        if let Some(section_id) = &section_id
            && !next
                .sections
                .iter()
                .any(|section| &section.id == section_id)
        {
            return Err(DurableStoreError::Invalid(
                "sidebar section not found".to_owned(),
            ));
        }
        let now = next_timestamp(&next)?;
        let position = next_section_position(&next, section_id.as_ref(), session_id);
        {
            let session = next
                .sessions
                .iter_mut()
                .find(|session| &session.session_id == session_id)
                .ok_or_else(|| {
                    DurableStoreError::Invalid("durable session not found".to_owned())
                })?;
            apply_organization(
                session,
                project_id.as_ref(),
                section_id.as_ref(),
                clear_section,
                archived,
                now,
                position,
            );
        }
        // The position above was computed against the pre-change index; a
        // move within the same section keeps its place instead.
        normalize_section_positions(&mut next);
        self.commit(next)?;
        self.snapshot()
            .sessions
            .into_iter()
            .find(|session| &session.session_id == session_id)
            .ok_or_else(|| DurableStoreError::Invalid("durable session not found".to_owned()))
    }

    /// Apply one filing to several conversations, each on its own terms:
    /// the returned outcomes are in request order, one per conversation,
    /// and a conversation that cannot be filed says why while the rest
    /// still are. Only a batch that is itself unusable -- empty, over
    /// `MAX_BATCH_SESSIONS`, asking for no change, or naming both a section
    /// and its clearing -- is refused whole, before anything is attempted.
    pub(crate) fn batch_update_sessions(
        &mut self,
        session_ids: &[SessionId],
        project_id: Option<WorkspaceRootId>,
        section_id: Option<SectionId>,
        clear_section: bool,
        archived: Option<bool>,
    ) -> Result<BatchSessionOutcomes, DurableStoreError> {
        if session_ids.is_empty() {
            return Err(DurableStoreError::Invalid(
                "choose at least one conversation".to_owned(),
            ));
        }
        if session_ids.len() > MAX_BATCH_SESSIONS {
            return Err(DurableStoreError::Capacity(format!(
                "one batch covers at most {MAX_BATCH_SESSIONS} conversations; this one names {}",
                session_ids.len()
            )));
        }
        if project_id.is_none() && section_id.is_none() && !clear_section && archived.is_none() {
            return Err(DurableStoreError::Invalid(
                "say what changes for the chosen conversations".to_owned(),
            ));
        }
        if section_id.is_some() && clear_section {
            return Err(DurableStoreError::Invalid(
                "say either a section to move into or that the section is cleared, not both"
                    .to_owned(),
            ));
        }
        // A missing target fails every item alike, but still item by item:
        // the caller can say exactly which conversations did not move.
        let target_error = project_id
            .as_ref()
            .filter(|project_id| {
                !self
                    .state
                    .projects
                    .iter()
                    .any(|project| &project.workspace_root == *project_id)
            })
            .map(|_| "project not found".to_owned())
            .or_else(|| {
                section_id
                    .as_ref()
                    .filter(|section_id| {
                        !self
                            .state
                            .sections
                            .iter()
                            .any(|section| &section.id == *section_id)
                    })
                    .map(|_| "sidebar section not found".to_owned())
            });
        let mut next = self.state.clone();
        let now = next_timestamp(&next)?;
        let mut seen = HashSet::new();
        let mut filed: Vec<SessionId> = Vec::new();
        let mut outcomes: Vec<(SessionId, Result<(), String>)> = Vec::new();
        for session_id in session_ids {
            if !seen.insert(session_id.as_str()) {
                outcomes.push((
                    session_id.clone(),
                    Err("this conversation is named twice in the batch".to_owned()),
                ));
                continue;
            }
            if let Some(error) = &target_error {
                outcomes.push((session_id.clone(), Err(error.clone())));
                continue;
            }
            let Some(index) = next
                .sessions
                .iter()
                .position(|session| &session.session_id == session_id)
            else {
                outcomes.push((
                    session_id.clone(),
                    Err("durable session not found".to_owned()),
                ));
                continue;
            };
            let position = next_section_position(&next, section_id.as_ref(), session_id);
            apply_organization(
                &mut next.sessions[index],
                project_id.as_ref(),
                section_id.as_ref(),
                clear_section,
                archived,
                now,
                position,
            );
            filed.push(session_id.clone());
            outcomes.push((session_id.clone(), Ok(())));
        }
        if !filed.is_empty() {
            normalize_section_positions(&mut next);
            if let Err(error) = self.commit(next) {
                // Nothing was filed; say so for every item alike rather than
                // reporting filings that never reached the disk.
                let message = error.to_string();
                return Ok(outcomes
                    .into_iter()
                    .map(|(session_id, _)| (session_id, Err(message.clone())))
                    .collect());
            }
        }
        Ok(outcomes
            .into_iter()
            .map(|(session_id, outcome)| {
                let outcome = outcome.and_then(|()| {
                    self.session(&session_id)
                        .map(|stored| self.durable_session(stored))
                        .ok_or_else(|| "durable session not found".to_owned())
                });
                (session_id, outcome)
            })
            .collect())
    }

    /// A client's first words for a conversation that has no name yet (the
    /// desktop names a new conversation by its first prompt). They are a
    /// derived title: they name nothing that has a name, a cleared one
    /// included, and a title the Agent or a model gives later takes their
    /// place. The desktop sent them as a rename, which made
    /// every such title the person's and kept every automatic one out.
    pub(crate) fn derive_session_title(
        &mut self,
        session_id: &SessionId,
        title: String,
    ) -> Result<DurableSession, DurableStoreError> {
        validate_text("session title", &title, MAX_SETTING_BYTES)
            .map_err(DurableStoreError::Capacity)?;
        let mut next = self.state.clone();
        let session = next
            .sessions
            .iter_mut()
            .find(|session| &session.session_id == session_id)
            .ok_or_else(|| DurableStoreError::Invalid("durable session not found".to_owned()))?;
        if session.title.is_empty()
            && !crate::conversation_titles::metadata::protected(&self.root, session_id, "")
        {
            crate::conversation_titles::metadata::set_source(
                &self.root,
                session_id,
                &title,
                synchord_protocol::SessionTitleSource::Derived,
            )?;
            session.title = title;
        }
        self.finish_session_update(next, session_id, None, None)
    }

    /// The first words as the title of a conversation that has none yet,
    /// whichever client began it; `None` where it has a title, or the person
    /// left it empty on purpose (nothing is written then).
    pub(crate) fn derive_title_if_untitled(
        &mut self,
        session_id: &SessionId,
        title: String,
    ) -> Result<Option<DurableSession>, DurableStoreError> {
        let untitled = self
            .session(session_id)
            .is_some_and(|session| session.title.is_empty());
        if !untitled
            || title.is_empty()
            || crate::conversation_titles::metadata::protected(&self.root, session_id, "")
        {
            return Ok(None);
        }
        self.derive_session_title(session_id, title).map(Some)
    }

    fn finish_session_update(
        &mut self,
        mut next: StateFile,
        session_id: &SessionId,
        favorite: Option<bool>,
        archived: Option<bool>,
    ) -> Result<DurableSession, DurableStoreError> {
        let now = next_timestamp(&next)?;
        let session = next
            .sessions
            .iter_mut()
            .find(|session| &session.session_id == session_id)
            .ok_or_else(|| DurableStoreError::Invalid("durable session not found".to_owned()))?;
        if let Some(favorite) = favorite {
            session.favorite = favorite;
        }
        if let Some(archived) = archived {
            session.archived = archived;
        }
        session.updated_at_unix_ms = now;
        self.commit(next)?;
        self.snapshot()
            .sessions
            .into_iter()
            .find(|session| &session.session_id == session_id)
            .ok_or_else(|| DurableStoreError::Invalid("durable session not found".to_owned()))
    }

    /// A delayed native/generated suggestion cannot replace a manual title,
    /// including a deliberately empty one. Metadata is independently bound
    /// to the title so an older reader's edits also lose no user authority.
    pub(crate) fn suggest_title(
        &mut self,
        id: &SessionId,
        title: String,
        source: synchord_protocol::SessionTitleSource,
    ) -> Result<Option<DurableSession>, DurableStoreError> {
        validate_text("session title", &title, MAX_SETTING_BYTES)
            .map_err(DurableStoreError::Invalid)?;
        let mut next = self.state.clone();
        let now = next_timestamp(&next)?;
        let Some(session) = next.sessions.iter_mut().find(|s| &s.session_id == id) else {
            return Ok(None);
        };
        if session.title == title {
            return Ok(None);
        }
        // A person's own native rename (Claude Code's `custom-title`, read
        // back as `User`) is a later word from the same authority: it takes
        // the place of their earlier Synchord name. An empty title stays
        // protected -- a name cleared on purpose is not refilled by the
        // transcript's older rename -- and no automatic suggestion ever
        // replaces a person's.
        let renamed_by_person = source == synchord_protocol::SessionTitleSource::User
            && !session.title.is_empty()
            && crate::conversation_titles::metadata::source(&self.root, id, &session.title)
                == Some(synchord_protocol::SessionTitleSource::User);
        if !renamed_by_person
            && crate::conversation_titles::metadata::protected(&self.root, id, &session.title)
        {
            return Ok(None);
        }
        // A derived title is the least of them (a first prompt): read again
        // at a later turn's end, it does not take the place of one an Agent
        // or a model gave since.
        if source == synchord_protocol::SessionTitleSource::Derived
            && matches!(
                crate::conversation_titles::metadata::source(&self.root, id, &session.title),
                Some(
                    synchord_protocol::SessionTitleSource::Agent
                        | synchord_protocol::SessionTitleSource::Generated
                )
            )
        {
            return Ok(None);
        }
        crate::conversation_titles::metadata::set_source(&self.root, id, &title, source)?;
        session.title = title;
        session.updated_at_unix_ms = now;
        self.commit(next)?;
        Ok(self
            .snapshot()
            .sessions
            .into_iter()
            .find(|s| &s.session_id == id))
    }

    pub(crate) fn claim_title_generation(&self, id: &SessionId) -> Result<bool, DurableStoreError> {
        use crate::conversation_titles::metadata;
        // Each Agent that is asked for a title has its own choice; unchosen is
        // on. Claude Code is asked for its own, as its desktop app asks, and no
        // choice of Synchord's stands between them.
        let agent = self
            .state
            .sessions
            .iter()
            .find(|s| &s.session_id == id)
            .map(|s| s.agent);
        let chosen = match agent {
            Some(synchord_protocol::AgentKind::Muse) => {
                metadata::muse_generation_choice(&self.root)
            }
            Some(synchord_protocol::AgentKind::Claude) => Some(true),
            _ => metadata::generation_choice(&self.root),
        };
        if !chosen.unwrap_or(true) {
            return Ok(false);
        }
        let Some(session) = self.state.sessions.iter().find(|s| &s.session_id == id) else {
            return Ok(false);
        };
        // Asked only where there is no title, or only a derived one (Muse
        // Code's own, the first prompt): never over a name someone gave.
        let derived = metadata::source(&self.root, id, &session.title)
            == Some(synchord_protocol::SessionTitleSource::Derived);
        if (!session.title.is_empty() && !derived)
            || crate::conversation_titles::metadata::protected(&self.root, id, &session.title)
        {
            return Ok(false);
        }
        Ok(crate::conversation_titles::metadata::claim(
            &self.root,
            id,
            &session.title,
        )?)
    }

    #[cfg(test)]
    pub(crate) fn enqueue_prompt(
        &mut self,
        session_id: &SessionId,
        prompt: String,
    ) -> Result<Vec<QueuedPrompt>, DurableStoreError> {
        self.enqueue_prompt_with_skill(session_id, prompt, None)
    }

    #[cfg(test)]
    pub(crate) fn enqueue_prompt_with_skill(
        &mut self,
        session_id: &SessionId,
        prompt: String,
        skill: Option<synchord_protocol::SkillInvocation>,
    ) -> Result<Vec<QueuedPrompt>, DurableStoreError> {
        self.enqueue_prompt_with_attachments(session_id, prompt, skill, Vec::new())
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn enqueue_prompt_with_attachments(
        &mut self,
        session_id: &SessionId,
        prompt: String,
        skill: Option<synchord_protocol::SkillInvocation>,
        attachments: Vec<synchord_protocol::TurnAttachment>,
    ) -> Result<Vec<QueuedPrompt>, DurableStoreError> {
        self.enqueue_prompt_with_attachments_and_mentions(
            session_id,
            prompt,
            skill,
            attachments,
            Vec::new(),
        )
    }

    pub(crate) fn enqueue_prompt_with_attachments_and_mentions(
        &mut self,
        session_id: &SessionId,
        prompt: String,
        skill: Option<synchord_protocol::SkillInvocation>,
        attachments: Vec<synchord_protocol::TurnAttachment>,
        mentions: Vec<synchord_protocol::ContextMention>,
    ) -> Result<Vec<QueuedPrompt>, DurableStoreError> {
        if skill
            .as_ref()
            .is_some_and(|s| &s.reference.session_id != session_id)
        {
            return Err(DurableStoreError::Invalid(
                "The skill belongs to another conversation".into(),
            ));
        }
        if prompt.len() > MAX_SETTING_BYTES {
            return Err(DurableStoreError::Capacity(
                "queued prompt exceeds the size limit".into(),
            ));
        }
        if !prompt.trim().is_empty() || (skill.is_none() && attachments.is_empty()) {
            validate_text("queued prompt", &prompt, MAX_SETTING_BYTES)
                .map_err(DurableStoreError::Capacity)?;
        }
        let mut next = self.state.clone();
        let now = next_timestamp(&next)?;
        let session = next
            .sessions
            .iter_mut()
            .find(|session| &session.session_id == session_id)
            .ok_or_else(|| DurableStoreError::Invalid("durable session not found".to_owned()))?;
        if session.queued_prompts.len() >= MAX_QUEUED_PROMPTS {
            return Err(DurableStoreError::Capacity(format!(
                "this session already holds {MAX_QUEUED_PROMPTS} queued prompts; send or remove one before adding another"
            )));
        }
        let bodies = crate::queued_attachments::Store::new(&self.root, session_id);
        let attachments = if attachments.is_empty() {
            Vec::new()
        } else {
            bodies
                .save(attachments)
                .map_err(DurableStoreError::Invalid)?
        };
        let mention_bodies = crate::queued_mentions::Store::new(&self.root, session_id);
        let mentions = if mentions.is_empty() {
            Vec::new()
        } else {
            match mention_bodies.save(mentions) {
                Ok(saved) => saved,
                Err(error) => {
                    bodies.remove(&attachments);
                    return Err(DurableStoreError::Invalid(error));
                }
            }
        };
        session.queued_prompts.push(QueuedPrompt {
            id: QueuedPromptId::new(),
            attachments: attachments.clone(),
            mentions: mentions.clone(),
            prompt,
            queued_at_unix_ms: now,
            skill,
        });
        session.updated_at_unix_ms = now;
        let queued = session.queued_prompts.clone();
        if let Err(error) = self.commit(next) {
            bodies.remove(&attachments);
            mention_bodies.remove(&mentions);
            return Err(error);
        }
        Ok(queued)
    }

    pub(crate) fn unqueue_prompt(
        &mut self,
        session_id: &SessionId,
        queued_id: &QueuedPromptId,
    ) -> Result<Vec<QueuedPrompt>, DurableStoreError> {
        let mut next = self.state.clone();
        let now = next_timestamp(&next)?;
        let session = next
            .sessions
            .iter_mut()
            .find(|session| &session.session_id == session_id)
            .ok_or_else(|| DurableStoreError::Invalid("durable session not found".to_owned()))?;
        let removed = session
            .queued_prompts
            .iter()
            .filter(|q| &q.id == queued_id)
            .flat_map(|q| q.attachments.clone())
            .collect::<Vec<_>>();
        let removed_mentions = session
            .queued_prompts
            .iter()
            .filter(|q| &q.id == queued_id)
            .flat_map(|q| q.mentions.clone())
            .collect::<Vec<_>>();
        session
            .queued_prompts
            .retain(|queued| &queued.id != queued_id);
        session.updated_at_unix_ms = now;
        let queued = session.queued_prompts.clone();
        self.commit(next)?;
        crate::queued_attachments::Store::new(&self.root, session_id).remove(&removed);
        crate::queued_mentions::Store::new(&self.root, session_id).remove(&removed_mentions);
        Ok(queued)
    }

    /// Remove and return the oldest queued prompt, committing the removal before
    /// the caller starts a turn with it.
    ///
    /// Taking and starting are one operation at the RPC boundary for the reason
    /// `StartNextQueuedPromptResponse` records: a caller that started the turn
    /// and then failed to remove the entry would send the same prompt twice.
    /// Committing the removal first means the failure mode is a lost prompt the
    /// user can see is gone, not a duplicate they cannot explain.
    pub(crate) fn take_next_queued_prompt(
        &mut self,
        session_id: &SessionId,
    ) -> Result<Option<(QueuedPrompt, Vec<QueuedPrompt>)>, DurableStoreError> {
        let mut next = self.state.clone();
        let now = next_timestamp(&next)?;
        let session = next
            .sessions
            .iter_mut()
            .find(|session| &session.session_id == session_id)
            .ok_or_else(|| DurableStoreError::Invalid("durable session not found".to_owned()))?;
        if session.queued_prompts.is_empty() {
            return Ok(None);
        }
        let taken = session.queued_prompts.remove(0);
        session.updated_at_unix_ms = now;
        let queued = session.queued_prompts.clone();
        self.commit(next)?;
        Ok(Some((taken, queued)))
    }

    /// Move one queued prompt one place towards the front or the back.
    ///
    /// One step rather than an absolute index: the queue drains while the user
    /// is looking at it, so an index chosen from a stale view would move the
    /// wrong entry, while "before the one it is behind" stays true whatever
    /// else changed. A move at either end is a no-op, not an error.
    pub(crate) fn move_queued_prompt(
        &mut self,
        session_id: &SessionId,
        queued_id: &QueuedPromptId,
        towards_front: bool,
    ) -> Result<Vec<QueuedPrompt>, DurableStoreError> {
        let mut next = self.state.clone();
        let now = next_timestamp(&next)?;
        let session = next
            .sessions
            .iter_mut()
            .find(|session| &session.session_id == session_id)
            .ok_or_else(|| DurableStoreError::Invalid("durable session not found".to_owned()))?;
        if let Some(at) = session
            .queued_prompts
            .iter()
            .position(|queued| &queued.id == queued_id)
        {
            let to = if towards_front {
                at.checked_sub(1)
            } else {
                (at + 1 < session.queued_prompts.len()).then_some(at + 1)
            };
            if let Some(to) = to {
                session.queued_prompts.swap(at, to);
                session.updated_at_unix_ms = now;
            }
        }
        let queued = session.queued_prompts.clone();
        self.commit(next)?;
        Ok(queued)
    }

    /// Replace the text of a queued prompt, keeping its identity and its place.
    #[cfg(test)]
    pub(crate) fn edit_queued_prompt(
        &mut self,
        session_id: &SessionId,
        queued_id: &QueuedPromptId,
        prompt: String,
    ) -> Result<Vec<QueuedPrompt>, DurableStoreError> {
        self.edit_queued_prompt_with_attachments(session_id, queued_id, prompt, None)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn edit_queued_prompt_with_attachments(
        &mut self,
        session_id: &SessionId,
        queued_id: &QueuedPromptId,
        prompt: String,
        attachments: Option<Vec<synchord_protocol::TurnAttachment>>,
    ) -> Result<Vec<QueuedPrompt>, DurableStoreError> {
        self.edit_queued_prompt_with_attachments_and_mentions(
            session_id,
            queued_id,
            prompt,
            attachments,
            None,
        )
    }

    pub(crate) fn edit_queued_prompt_with_attachments_and_mentions(
        &mut self,
        session_id: &SessionId,
        queued_id: &QueuedPromptId,
        prompt: String,
        attachments: Option<Vec<synchord_protocol::TurnAttachment>>,
        mentions: Option<Vec<synchord_protocol::ContextMention>>,
    ) -> Result<Vec<QueuedPrompt>, DurableStoreError> {
        let mut next = self.state.clone();
        let now = next_timestamp(&next)?;
        let session = next
            .sessions
            .iter_mut()
            .find(|session| &session.session_id == session_id)
            .ok_or_else(|| DurableStoreError::Invalid("durable session not found".to_owned()))?;
        let bodies = crate::queued_attachments::Store::new(&self.root, session_id);
        let mention_bodies = crate::queued_mentions::Store::new(&self.root, session_id);
        let mut replaced = Vec::new();
        let mut created = Vec::new();
        let mut replaced_mentions = Vec::new();
        let mut created_mentions = Vec::new();
        if let Some(queued) = session
            .queued_prompts
            .iter_mut()
            .find(|queued| &queued.id == queued_id)
        {
            if prompt.len() > MAX_SETTING_BYTES {
                return Err(DurableStoreError::Capacity(
                    "queued prompt exceeds the size limit".into(),
                ));
            }
            if !prompt.trim().is_empty()
                || (queued.skill.is_none()
                    && attachments
                        .as_ref()
                        .map_or(queued.attachments.is_empty(), Vec::is_empty))
            {
                validate_text("queued prompt", &prompt, MAX_SETTING_BYTES)
                    .map_err(DurableStoreError::Capacity)?;
            }
            if let Some(attachments) = attachments {
                let refs = if attachments.is_empty() {
                    Vec::new()
                } else {
                    bodies
                        .save(attachments)
                        .map_err(DurableStoreError::Invalid)?
                };
                replaced = std::mem::replace(&mut queued.attachments, refs.clone());
                created = refs;
            }
            if let Some(mentions) = mentions {
                let refs = if mentions.is_empty() {
                    Vec::new()
                } else {
                    match mention_bodies.save(mentions) {
                        Ok(saved) => saved,
                        Err(error) => {
                            bodies.remove(&created);
                            return Err(DurableStoreError::Invalid(error));
                        }
                    }
                };
                replaced_mentions = std::mem::replace(&mut queued.mentions, refs.clone());
                created_mentions = refs;
            }
            queued.prompt = prompt;
            session.updated_at_unix_ms = now;
        }
        let queued = session.queued_prompts.clone();
        if let Err(error) = self.commit(next) {
            bodies.remove(&created);
            mention_bodies.remove(&created_mentions);
            return Err(error);
        }
        bodies.remove(&replaced);
        mention_bodies.remove(&replaced_mentions);
        Ok(queued)
    }

    /// Remove one queued prompt by id and return it, for a caller that is about
    /// to do something with its text. Committed before the caller acts, and
    /// restorable, exactly like `take_next_queued_prompt`.
    pub(crate) fn take_queued_prompt(
        &mut self,
        session_id: &SessionId,
        queued_id: &QueuedPromptId,
    ) -> Result<Option<(QueuedPrompt, usize, Vec<QueuedPrompt>)>, DurableStoreError> {
        let mut next = self.state.clone();
        let now = next_timestamp(&next)?;
        let session = next
            .sessions
            .iter_mut()
            .find(|session| &session.session_id == session_id)
            .ok_or_else(|| DurableStoreError::Invalid("durable session not found".to_owned()))?;
        let Some(at) = session
            .queued_prompts
            .iter()
            .position(|queued| &queued.id == queued_id)
        else {
            return Ok(None);
        };
        let taken = session.queued_prompts.remove(at);
        session.updated_at_unix_ms = now;
        let queued = session.queued_prompts.clone();
        self.commit(next)?;
        Ok(Some((taken, at, queued)))
    }

    /// Put a taken prompt back at the head after the turn it was taken for
    /// failed to start.
    ///
    /// Safe in the direction that matters: no turn ran, so restoring cannot
    /// duplicate anything. The unsafe order would be the mirror -- start the
    /// turn, then try to remove the entry -- which is why taking commits first.
    pub(crate) fn restore_queued_prompt(
        &mut self,
        session_id: &SessionId,
        prompt: QueuedPrompt,
        at: usize,
    ) -> Result<Vec<QueuedPrompt>, DurableStoreError> {
        let mut next = self.state.clone();
        let now = next_timestamp(&next)?;
        let session = next
            .sessions
            .iter_mut()
            .find(|session| &session.session_id == session_id)
            .ok_or_else(|| DurableStoreError::Invalid("durable session not found".to_owned()))?;
        // Back where it was, not at the head: a prompt taken from the middle
        // and returned to the front would silently reorder the queue the user
        // is looking at.
        session
            .queued_prompts
            .insert(at.min(session.queued_prompts.len()), prompt);
        // A concurrent enqueue may have filled the slot while delivery failed.
        // Preserve both messages; capacity blocks additions until it drains.
        session.updated_at_unix_ms = now;
        let queued = session.queued_prompts.clone();
        self.commit(next)?;
        Ok(queued)
    }

    /// Delete a conversation, then sweep every conversation file the index no
    /// longer names -- except those of `opening`: a conversation being opened
    /// has its journal and team record before the index names it, because
    /// the service starts its Agent outside the lifecycle lock, and the sweep
    /// had taken them from under it.
    pub(crate) fn delete_session(
        &mut self,
        session_id: &SessionId,
        opening: &[SessionId],
    ) -> Result<bool, DurableStoreError> {
        if let Some(reason) = self.attached_refusal(session_id) {
            return Err(DurableStoreError::Invalid(reason));
        }
        let Some(removed) = self.session(session_id).cloned() else {
            return Ok(false);
        };
        let mut next = self.state.clone();
        next.sessions
            .retain(|session| &session.session_id != session_id);
        normalize_section_positions(&mut next);
        self.commit(next)?;
        let retained = self
            .state
            .sessions
            .iter()
            .map(|session| session.session_id.clone())
            .chain(opening.iter().filter(|id| *id != session_id).cloned())
            .collect::<Vec<_>>();
        prune_session_files(&self.root, &retained)?;
        if removed.projectless {
            let owned = self.root.join(PROJECTLESS_DIRECTORY);
            let path = Path::new(removed.workspace_path.as_str());
            if let Some(folder) = projectless_directory::enclosing(&owned, path)
                && !opening.iter().any(|id| owned.join(id.as_str()) == folder)
            {
                projectless_directory::remove_if_unused(&self.state, &owned, &folder);
            }
        }
        Ok(true)
    }

    fn commit(&mut self, mut next: StateFile) -> Result<(), DurableStoreError> {
        validate_state(&next).map_err(DurableStoreError::Invalid)?;
        index_schema::upgrade(&mut next, &self.root);
        self.persist(&next)?;
        let removed = self.state.projects.iter().any(|project| {
            !next
                .projects
                .iter()
                .any(|retained| retained.workspace_root == project.workspace_root)
        });
        self.state = next;
        if removed {
            let retained = self
                .state
                .projects
                .iter()
                .map(|p| p.workspace_root.clone())
                .collect::<Vec<_>>();
            if let Err(error) = crate::project_details::prune_except(&self.root, &retained) {
                eprintln!("agentd: could not remove obsolete project metadata: {error}");
            }
        }
        Ok(())
    }

    fn persist(&self, state: &StateFile) -> Result<(), DurableStoreError> {
        let mut disk = state.clone();
        disk.settings.generate_session_titles = None;
        disk.settings.generate_muse_titles = None;
        disk.settings.title_models = None;
        let bytes = serde_json::to_vec_pretty(&disk)
            .map_err(|error| DurableStoreError::Invalid(error.to_string()))?;
        if bytes.len() as u64 > MAX_STATE_FILE_BYTES {
            return Err(DurableStoreError::Capacity(format!(
                "serialized index is {} bytes; maximum is {MAX_STATE_FILE_BYTES}",
                bytes.len()
            )));
        }
        write_atomically(&self.root, STATE_FILE_NAME, &bytes)?;
        Ok(())
    }
}

/// An unreadable index is replaced by an empty one. First the conversations'
/// files are moved aside with a copy of that index, so that neither this
/// start nor the next -- which keeps only what the index names -- deletes them. Each step leaves nothing to delete if the service stops after it.
fn reset_after_corruption(
    root: PathBuf,
    state_path: &Path,
    reason: String,
) -> Result<DurableStore, DurableStoreError> {
    let label = Uuid::new_v4().to_string();
    let set_aside = set_aside_session_files(&root, &label, Some(state_path))?;
    let backup = quarantine_corrupt_file(&root, state_path, &label)?;
    prune_corrupt_backups(&root)?;
    let mut warning = format!(
        "durable state was reset after corruption ({reason}); original moved to {}",
        backup.display()
    );
    if let Some(directory) = set_aside {
        warning.push_str(&format!(
            "; its conversation files were moved to {}",
            directory.display()
        ));
    }
    let store = DurableStore {
        root,
        state: StateFile::default(),
        recovery_warning: Some(warning),
        _owner: None,
        environment: None,
    };
    store.persist(&store.state)?;
    Ok(store)
}

/// Every directory of per-conversation files that `prune_session_files`
/// prunes by the index. One left out is pruned by the empty index that
/// follows a lost one: the start limits were (round 20, U8), so a
/// conversation put back would have opened without them.
fn session_file_directories() -> [&'static str; 23] {
    [
        crate::session_settings::DIRECTORY,
        event_journal::EVENTS_DIRECTORY,
        session_snapshot::SNAPSHOTS_DIRECTORY,
        crate::side_store::DIRECTORY,
        crate::tool_images::DIRECTORY,
        crate::queued_attachments::DIRECTORY,
        crate::queued_mentions::DIRECTORY,
        crate::tool_outputs::DIRECTORY,
        crate::subagent_views::DIRECTORY,
        crate::attachments::DIRECTORY,
        crate::pending_fork::DIRECTORY,
        crate::antigravity_server::STATE_DIRECTORY,
        crate::native_history::origin::DIRECTORY,
        crate::turn_attribution::DIRECTORY,
        crate::review::RECORDS_DIRECTORY,
        crate::team::RECORDS_DIRECTORY,
        crate::session_directories::DIRECTORY,
        crate::conversation_directory::DIRECTORY,
        crate::muse_rewind::DIRECTORY,
        crate::session_context::DIRECTORY,
        crate::session_tool_restrictions::DIRECTORY,
        crate::feedback::DIRECTORY,
        // A projectless conversation's working folder holds the person's
        // files like any workspace; losing the index sets it aside with
        // the rest, never prunes it as if no conversation existed.
        PROJECTLESS_DIRECTORY,
    ]
}

/// Take back owned projectless folders no indexed conversation runs in:
/// one allocated for a launch that failed before its conversation was
/// recorded, or left by a deletion whose removal failed. Runs only on a
/// successfully loaded index -- a lost index sets folders aside instead
/// (`set_aside_session_files`), so this never guesses from absence.
fn sweep_projectless_folders(root: &Path, state: &StateFile) {
    let owned = root.join(PROJECTLESS_DIRECTORY);
    let Ok(entries) = fs::read_dir(&owned) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        projectless_directory::remove_if_unused(state, &owned, &entry.path());
    }
}

/// Moves the conversations' files into `recovered-<label>` (with a copy of
/// the index that named them, if any) when the index is lost. Recovered
/// directories are never pruned. Returns where they went, if anything moved.
fn set_aside_session_files(
    root: &Path,
    label: &str,
    index: Option<&Path>,
) -> io::Result<Option<PathBuf>> {
    let present = session_file_directories()
        .into_iter()
        .map(|name| root.join(name))
        .filter(|directory| {
            fs::read_dir(directory).is_ok_and(|mut entries| entries.next().is_some())
        })
        .collect::<Vec<_>>();
    if present.is_empty() {
        return Ok(None);
    }
    let recovered = root.join(format!("recovered-{label}"));
    fs::create_dir(&recovered)?;
    if let Some(index) = index {
        fs::copy(index, recovered.join(STATE_FILE_NAME))?;
    }
    for directory in present {
        let name = directory.file_name().expect("a named directory");
        fs::rename(&directory, recovered.join(name))?;
    }
    sync_directory(root)?;
    Ok(Some(recovered))
}

/// How long a starting service waits for one that is still stopping.
const OWNER_WAIT: Duration = Duration::from_secs(5);
const OWNER_FILE_NAME: &str = "agentd.lock";

/// An exclusive lock on the state directory, held while the returned
/// file is open; the operating system releases it when the service exits,
/// however it exits. A file system that cannot lock is said and not fatal.
fn lock_state_directory(
    root: &Path,
    wait: Duration,
) -> Result<Option<fs::File>, DurableStoreError> {
    use fs2::FileExt;
    #[cfg(windows)]
    synchord_platform::ensure_private_directory(root)?;
    fs::create_dir_all(root)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(OWNER_FILE_NAME))?;
    let deadline = std::time::Instant::now() + wait;
    loop {
        match file.try_lock_exclusive() {
            Ok(()) => return Ok(Some(file)),
            Err(error)
                if error.raw_os_error() == fs2::lock_contended_error().raw_os_error()
                    || error.kind() == io::ErrorKind::WouldBlock =>
            {
                if std::time::Instant::now() >= deadline {
                    return Err(DurableStoreError::InUse(root.display().to_string()));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => {
                eprintln!(
                    "agentd durability warning: {} cannot be locked ({error}); another service could share it",
                    root.display()
                );
                return Ok(None);
            }
        }
    }
}

fn resolve_state_directory() -> Result<PathBuf, DurableStoreError> {
    state_directory_with(|key| env::var_os(key))
}

/// The directory this process keeps its own files in, when one is configured.
pub(crate) fn state_directory() -> Option<PathBuf> {
    resolve_state_directory().ok()
}

fn state_directory_with(
    mut get: impl FnMut(&str) -> Option<std::ffi::OsString>,
) -> Result<PathBuf, DurableStoreError> {
    if let Some(path) = get("SYNCHORD_STATE_DIR") {
        return absolute_state_path(path.into(), "SYNCHORD_STATE_DIR");
    }
    if let Some(path) = get("XDG_STATE_HOME") {
        return absolute_state_path(PathBuf::from(path).join("synchord"), "XDG_STATE_HOME");
    }
    // Retain explicit and existing HOME-based state. A normal Windows process
    // has USERPROFILE/LOCALAPPDATA instead of HOME; do not require a WSL home.
    if let Some(home) = get("HOME") {
        return absolute_state_path(PathBuf::from(home).join(".local/state/synchord"), "HOME");
    }
    #[cfg(windows)]
    {
        if let Some(path) = get("LOCALAPPDATA") {
            return absolute_state_path(PathBuf::from(path).join("Synchord/state"), "LOCALAPPDATA");
        }
        if let Some(path) = get("USERPROFILE") {
            return absolute_state_path(
                PathBuf::from(path).join(".local/state/synchord"),
                "USERPROFILE",
            );
        }
    }
    Err(DurableStoreError::StateDirectory(
        "No home or state directory is available; set an absolute SYNCHORD_STATE_DIR".to_owned(),
    ))
}

fn absolute_state_path(path: PathBuf, source: &str) -> Result<PathBuf, DurableStoreError> {
    if !path.is_absolute() {
        return Err(DurableStoreError::StateDirectory(format!(
            "{source} must resolve to an absolute path: {}",
            path.display()
        )));
    }
    Ok(path)
}

fn load_state(path: &Path) -> Result<LoadedState, LoadFailure> {
    let link_metadata = fs::symlink_metadata(path).map_err(LoadFailure::Io)?;
    if link_metadata.file_type().is_symlink() || !link_metadata.is_file() {
        return Err(LoadFailure::Corrupt(
            "state path is not a regular file".to_owned(),
        ));
    }
    secure_file(path).map_err(LoadFailure::Io)?;
    let metadata = fs::metadata(path).map_err(LoadFailure::Io)?;
    if metadata.len() > MAX_STATE_FILE_BYTES {
        return Err(LoadFailure::Corrupt(format!(
            "state file is {} bytes; maximum is {MAX_STATE_FILE_BYTES}",
            metadata.len()
        )));
    }
    let bytes = fs::read(path).map_err(LoadFailure::Io)?;
    let mut value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|error| LoadFailure::Corrupt(error.to_string()))?;
    let versioned = index_schema::has_supported_version(value.get("schemaVersion"))?;
    let removed = retire_removed_agents(&mut value);
    #[cfg(windows)]
    let removed = {
        let mut removed = removed;
        if versioned {
            removed.changed |=
                windows_paths::migrate(path.parent().expect("state directory"), &mut value, &bytes)
                    .map_err(LoadFailure::WindowsAliases)?;
        }
        removed
    };
    if versioned {
        let state = serde_json::from_value(value)
            .map_err(|error| LoadFailure::Corrupt(error.to_string()))?;
        Ok(LoadedState {
            state,
            rewrite: removed.changed,
            removed_agent_sessions: removed.sessions,
        })
    } else {
        let legacy = serde_json::from_value(value)
            .map_err(|error| LoadFailure::Corrupt(error.to_string()))?;
        Ok(LoadedState {
            state: migrate_v0(legacy),
            rewrite: true,
            removed_agent_sessions: removed.sessions,
        })
    }
}

struct RemovedAgents {
    changed: bool,
    sessions: Vec<serde_json::Value>,
}

/// Takes what the removed Agents left behind out of a saved state before it
/// is decoded: `myAgents`, definition IDs, their entries in the Agent
/// visibility and order settings, a preference for one of them (with the
/// model and effort chosen for it), and their conversations, which are
/// returned whole for `keep_removed_agent_sessions`.
///
/// It runs on every load, so a file the older installed service writes back
/// is cleaned again. Everything it leaves is a shape that service still reads.
fn retire_removed_agents(value: &mut serde_json::Value) -> RemovedAgents {
    let removed_agent = |agent: &serde_json::Value| {
        agent
            .as_str()
            .is_some_and(|agent| REMOVED_AGENTS.contains(&agent))
    };
    let mut removed = RemovedAgents {
        changed: false,
        sessions: Vec::new(),
    };
    let Some(state) = value.as_object_mut() else {
        return removed;
    };
    removed.changed |= state.remove("myAgents").is_some();
    if let Some(settings) = state
        .get_mut("settings")
        .and_then(serde_json::Value::as_object_mut)
    {
        removed.changed |= settings.remove("preferredAgentDefinitionId").is_some();
        if settings.get("preferredAgent").is_some_and(removed_agent) {
            for key in [
                "preferredAgent",
                "preferredModel",
                "preferredReasoningEffort",
            ] {
                settings.remove(key);
            }
            removed.changed = true;
        }
        for key in ["hiddenBuiltinAgents", "builtinAgentOrder"] {
            if let Some(agents) = settings
                .get_mut(key)
                .and_then(serde_json::Value::as_array_mut)
            {
                let before = agents.len();
                agents.retain(|agent| !removed_agent(agent));
                removed.changed |= agents.len() != before;
            }
        }
    }
    if let Some(sessions) = state
        .get_mut("sessions")
        .and_then(serde_json::Value::as_array_mut)
    {
        for mut session in std::mem::take(sessions) {
            if session.get("agent").is_some_and(removed_agent) {
                removed.sessions.push(session);
                continue;
            }
            if let Some(fields) = session.as_object_mut() {
                removed.changed |= fields.remove("agentDefinitionId").is_some();
            }
            sessions.push(session);
        }
        removed.changed |= !removed.sessions.is_empty();
    }
    removed
}

fn read_removed_agent_sessions(root: &Path) -> Result<RemovedAgentSessionsFile, String> {
    let path = root.join(REMOVED_AGENT_SESSIONS_FILE_NAME);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(RemovedAgentSessionsFile::default());
        }
        Err(error) => return Err(error.to_string()),
    };
    if bytes.len() as u64 > MAX_STATE_FILE_BYTES {
        return Err(format!(
            "{REMOVED_AGENT_SESSIONS_FILE_NAME} exceeds {MAX_STATE_FILE_BYTES} bytes"
        ));
    }
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

/// Adds conversations with a removed Agent to their own file, once each.
fn keep_removed_agent_sessions(
    root: &Path,
    sessions: Vec<serde_json::Value>,
) -> Result<(), DurableStoreError> {
    if sessions.is_empty() {
        return Ok(());
    }
    let mut kept = read_removed_agent_sessions(root).map_err(|error| {
        DurableStoreError::Invalid(format!(
            "cannot keep conversations with removed Agents: {error}"
        ))
    })?;
    for session in sessions {
        let id = session.get("sessionId");
        if !kept
            .sessions
            .iter()
            .any(|existing| existing.get("sessionId") == id)
        {
            kept.sessions.push(session);
        }
    }
    let bytes = serde_json::to_vec_pretty(&kept)
        .map_err(|error| DurableStoreError::Invalid(error.to_string()))?;
    write_atomically(root, REMOVED_AGENT_SESSIONS_FILE_NAME, &bytes)?;
    Ok(())
}

fn migrate_v0(legacy: StateFileV0) -> StateFile {
    StateFile {
        schema_version: BASE_SCHEMA_VERSION,
        settings: UserSettings {
            preferred_agent: legacy.settings.preferred_agent,
            preferred_model: legacy.settings.preferred_model,
            preferred_reasoning_effort: legacy.settings.preferred_reasoning_effort,
            ..UserSettings::default()
        },
        projects: legacy.projects,
        sessions: legacy.sessions,
        sections: Vec::new(),
    }
}

/// The sidebar migration, run on every load alongside retention: a record
/// written before projects and execution folders were separated names no
/// listing project, and is listed where it runs -- exactly where the old
/// folder-keyed sidebar already showed it -- with nothing written for it.
/// One naming the project it runs in is made the same. Nothing is created,
/// dropped or reordered: every project and conversation in the file stays,
/// with its title, flags, queue and native identity untouched. Section
/// places are made dense, and a section reference no section answers for
/// is cleared rather than left pointing nowhere.
fn migrate_sidebar(state: &mut StateFile) {
    for session in &mut state.sessions {
        if let Some(project) = session.project_id.take() {
            session.list_under(project);
        }
    }
    normalize_section_positions(state);
}

/// A listing project as stored: absent where it is the project the
/// conversation runs in (`StoredSessionIdentity::project_id`).
fn stored_listing(project: WorkspaceRootId, runs_in: &WorkspaceRootId) -> Option<WorkspaceRootId> {
    (project != *runs_in).then_some(project)
}

fn validate_section_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("a sidebar section needs a name".to_owned());
    }
    if name.len() > MAX_SECTION_NAME_BYTES {
        return Err(format!(
            "a sidebar section name is {} bytes; maximum is {MAX_SECTION_NAME_BYTES}",
            name.len()
        ));
    }
    if name.chars().any(char::is_control) {
        return Err("a sidebar section name cannot contain control characters".to_owned());
    }
    Ok(name.to_owned())
}

/// Where a conversation entering `target` goes: after its current members.
/// The conversation on the move does not count itself, so re-filing it into
/// the section already holding it can be told apart from a new arrival.
fn next_section_position(state: &StateFile, target: Option<&SectionId>, moving: &SessionId) -> u64 {
    let Some(target) = target else {
        return 0;
    };
    state
        .sessions
        .iter()
        .filter(|session| {
            session.section_id.as_ref() == Some(target) && &session.session_id != moving
        })
        .filter_map(|session| session.section_position)
        .max()
        .map_or(0, |last| last.saturating_add(1))
}

/// File one stored conversation. `append_position` comes from
/// `next_section_position` against the same index the caller is mutating,
/// so several arrivals in one batch keep the order they were named in.
fn apply_organization(
    session: &mut StoredSessionIdentity,
    project_id: Option<&WorkspaceRootId>,
    section_id: Option<&SectionId>,
    clear_section: bool,
    archived: Option<bool>,
    now: u64,
    append_position: u64,
) {
    if let Some(project_id) = project_id {
        // Filing under a project changes only where it is listed: where it
        // runs -- an owned projectless folder included -- and its native
        // identity do not move, so `projectless` (where it runs) stands.
        session.list_under(project_id.clone());
    }
    if clear_section {
        session.section_id = None;
        session.section_position = None;
    } else if let Some(section_id) = section_id
        && session.section_id.as_ref() != Some(section_id)
    {
        session.section_id = Some(section_id.clone());
        session.section_position = Some(append_position);
    }
    if let Some(archived) = archived
        && session.archived != archived
    {
        session.archived = archived;
        session.updated_at_unix_ms = now;
    }
}

/// Make every section's places dense from 0, keeping the order the stored
/// places say; a member with no place (an arrival just filed, a record
/// written before places) goes after the placed ones, newest first as the
/// recency list had it. Conversations in no section carry no place.
fn normalize_section_positions(state: &mut StateFile) {
    let section_ids: Vec<SectionId> = state
        .sections
        .iter()
        .map(|section| section.id.clone())
        .collect();
    for session in &mut state.sessions {
        match &session.section_id {
            None => session.section_position = None,
            Some(id) if !section_ids.contains(id) => {
                session.section_id = None;
                session.section_position = None;
            }
            Some(_) => {}
        }
    }
    for section_id in &section_ids {
        let mut members: Vec<usize> = state
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, session)| session.section_id.as_ref() == Some(section_id))
            .map(|(index, _)| index)
            .collect();
        members.sort_by(|&left, &right| {
            let left = &state.sessions[left];
            let right = &state.sessions[right];
            left.section_position
                .unwrap_or(u64::MAX)
                .cmp(&right.section_position.unwrap_or(u64::MAX))
                .then_with(|| right.updated_at_unix_ms.cmp(&left.updated_at_unix_ms))
                .then_with(|| left.session_id.as_str().cmp(right.session_id.as_str()))
        });
        for (position, index) in members.into_iter().enumerate() {
            state.sessions[index].section_position = Some(position as u64);
        }
    }
}

fn validate_state(state: &StateFile) -> Result<(), String> {
    if !index_schema::supports(state.schema_version) {
        return Err(format!("unsupported index schema {}", state.schema_version));
    }
    validate_settings(&state.settings)?;
    let mut project_ids = HashSet::new();
    let mut project_paths = HashSet::new();
    for project in &state.projects {
        validate_text(
            "workspace root ID",
            project.workspace_root.as_str(),
            MAX_DURABLE_ID_BYTES,
        )?;
        validate_text(
            "workspace path",
            project.workspace_path.as_str(),
            MAX_PATH_BYTES,
        )?;
        if !project_ids.insert(project.workspace_root.as_str()) {
            return Err("duplicate workspace root ID".to_owned());
        }
        if !project_paths.insert(project.workspace_path.as_str()) {
            return Err("duplicate workspace path".to_owned());
        }
    }
    if state.sections.len() > MAX_SECTIONS {
        return Err(format!(
            "the sidebar holds {} sections; maximum is {MAX_SECTIONS}",
            state.sections.len()
        ));
    }
    let mut section_ids = HashSet::new();
    for section in &state.sections {
        validate_text(
            "sidebar section ID",
            section.id.as_str(),
            MAX_DURABLE_ID_BYTES,
        )?;
        validate_section_name(&section.name)?;
        if !section_ids.insert(section.id.as_str()) {
            return Err("duplicate sidebar section ID".to_owned());
        }
    }
    let mut section_places = HashSet::new();
    let mut session_ids = HashSet::new();
    for session in &state.sessions {
        validate_text(
            "Synchord session ID",
            session.session_id.as_str(),
            MAX_DURABLE_ID_BYTES,
        )?;
        validate_text(
            "workspace path",
            session.workspace_path.as_str(),
            MAX_PATH_BYTES,
        )?;
        validate_text(
            "Agent version",
            &session.agent_version,
            MAX_AGENT_VERSION_BYTES,
        )?;
        validate_text(
            "native session ID",
            &session.native_session_id,
            MAX_NATIVE_ID_BYTES,
        )?;
        if !session_ids.insert(session.session_id.as_str()) {
            return Err("duplicate Synchord session ID".to_owned());
        }
        if let Some(link) = &session.attached_to {
            validate_text(
                "side parent native identity",
                &link.native_session_id,
                MAX_NATIVE_ID_BYTES,
            )?;
            let parent = state
                .sessions
                .iter()
                .find(|s| s.session_id == link.session_id)
                .ok_or("saved side refers to a missing parent")?;
            if parent.session_id == session.session_id
                || parent.attached_to.is_some()
                || parent.agent != session.agent
                || parent.effective_transport() != session.effective_transport()
                || parent.workspace_path != session.workspace_path
                || parent.workspace_root != session.workspace_root
            {
                return Err("saved side has an invalid parent relationship".into());
            }
        }
        if session.projectless {
            // No listed project answers for its workspace identity: it
            // runs in its owned folder, listed nowhere until filed into a
            // project (checked below like any listing project).
        } else if !state.projects.iter().any(|project| {
            project.workspace_root == session.workspace_root
                && crate::path_guard::contains_workspace(
                    &project.workspace_path,
                    &session.workspace_path,
                )
        }) {
            return Err("session refers to a missing or mismatched project".to_owned());
        }
        // The listing project is a separate tie, checked on its own terms:
        // it must be listed, but it need not be where the session runs.
        if let Some(project_id) = &session.project_id
            && !project_ids.contains(project_id.as_str())
        {
            return Err("session is listed under a missing project".to_owned());
        }
        match (&session.section_id, session.section_position) {
            (None, Some(_)) => {
                return Err("a conversation in no section carries a section place".to_owned());
            }
            (Some(section_id), place) => {
                if !section_ids.contains(section_id.as_str()) {
                    return Err("session refers to a missing sidebar section".to_owned());
                }
                if let Some(place) = place
                    && !section_places.insert((section_id.as_str(), place))
                {
                    return Err("two conversations hold one place in a section".to_owned());
                }
            }
            (None, None) => {}
        }
    }
    Ok(())
}

fn validate_settings(settings: &UserSettings) -> Result<(), String> {
    if let Some(model) = &settings.preferred_model {
        validate_text("preferred model", model, MAX_SETTING_BYTES)?;
    }
    if let Some(effort) = &settings.preferred_reasoning_effort {
        validate_text("preferred reasoning effort", effort, MAX_SETTING_BYTES)?;
    }
    // A title model is an Agent's own id for it, sent back to that Agent.
    if let Some(models) = &settings.title_models {
        for choice in [&models.codex, &models.muse].into_iter().flatten() {
            for (label, value) in [
                ("title model", &choice.model),
                ("title effort", &choice.effort),
            ] {
                let Some(value) = value else { continue };
                validate_text(label, value, 128)?;
                if !value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._:/@[]-".contains(&byte))
                {
                    return Err(format!("{label} is not a model's or an effort's name"));
                }
            }
        }
    }
    let mut hidden = HashSet::new();
    for agent in &settings.hidden_builtin_agents {
        if !hidden.insert(*agent) {
            return Err("hidden built-in Agents must be unique".to_owned());
        }
    }
    let mut ordered = HashSet::new();
    for agent in &settings.builtin_agent_order {
        if !ordered.insert(*agent) {
            return Err("built-in Agent order must not repeat an Agent".to_owned());
        }
    }
    Ok(())
}

fn validate_text(label: &str, value: &str, maximum: usize) -> Result<(), String> {
    if value.is_empty() {
        return Err(format!("{label} cannot be empty"));
    }
    if value.len() > maximum {
        return Err(format!(
            "{label} is {} bytes; maximum is {maximum}",
            value.len()
        ));
    }
    Ok(())
}

/// A project a conversation runs in or is listed under.
fn project_in_use(state: &StateFile, project: &WorkspaceRootId) -> bool {
    state
        .sessions
        .iter()
        .any(|session| session.workspace_root == *project || session.project_id() == *project)
}

fn normalize_retention(state: &mut StateFile) {
    state.projects.sort_by(|left, right| {
        right
            .last_opened_at_unix_ms
            .cmp(&left.last_opened_at_unix_ms)
            .then_with(|| {
                left.workspace_root
                    .as_str()
                    .cmp(right.workspace_root.as_str())
            })
    });
    // Past the cap, a project listed without conversations goes before one
    // whose conversations would go with it, oldest first.
    if state.projects.len() > MAX_PROJECTS {
        // A project is in use where a conversation runs or where one is
        // listed; either tie keeps it while the conversation does.
        let in_use: HashSet<String> = state
            .sessions
            .iter()
            .flat_map(|session| {
                [
                    session.workspace_root.as_str().to_owned(),
                    session.project_id().as_str().to_owned(),
                ]
            })
            .collect();
        while state.projects.len() > MAX_PROJECTS {
            let Some(oldest_empty) = state
                .projects
                .iter()
                .rposition(|project| !in_use.contains(project.workspace_root.as_str()))
            else {
                break;
            };
            state.projects.remove(oldest_empty);
        }
    }
    state.projects.truncate(MAX_PROJECTS);
    let retained_projects: HashSet<_> = state
        .projects
        .iter()
        .map(|project| project.workspace_root.as_str())
        .collect();
    state.sessions.retain(|session| {
        // A projectless conversation's workspace names no listed project;
        // the project cap never drops it for that.
        session.projectless || retained_projects.contains(session.workspace_root.as_str())
    });
    // A listing project past the cap goes with its project; the conversation
    // falls back to being listed where it runs rather than pointing nowhere.
    for session in &mut state.sessions {
        if let Some(project_id) = &session.project_id
            && !retained_projects.contains(project_id.as_str())
        {
            session.project_id = None;
        }
    }
    state.sessions.sort_by(|left, right| {
        right
            .updated_at_unix_ms
            .cmp(&left.updated_at_unix_ms)
            .then_with(|| left.session_id.as_str().cmp(right.session_id.as_str()))
    });
    if state.sessions.len() > MAX_SESSIONS {
        let kept = retained_past_the_cap(&state.sessions);
        state
            .sessions
            .retain(|session| kept.contains(session.session_id.as_str()));
    }
}

/// The conversations kept past the cap, most recently used first. A saved
/// side lives on its parent: its start limits are the parent's record, and an
/// index naming a side without its parent is refused as invalid at the next
/// start. So a side and its parent go together, used as recently as the most
/// recent of them, the parent before its sides (round 20, U7: the parent went
/// while its newer side stayed, and the side reopened without the parent's
/// start limits).
fn retained_past_the_cap(sessions: &[StoredSessionIdentity]) -> HashSet<String> {
    let group = |session: &StoredSessionIdentity| {
        session
            .attached_to
            .as_ref()
            .map_or(&session.session_id, |parent| &parent.session_id)
            .as_str()
            .to_owned()
    };
    let mut used = std::collections::HashMap::<String, u64>::new();
    for session in sessions {
        let at = used.entry(group(session)).or_default();
        *at = (*at).max(session.updated_at_unix_ms);
    }
    let mut order: Vec<&StoredSessionIdentity> = sessions.iter().collect();
    order.sort_by(|left, right| {
        let (left_group, right_group) = (group(left), group(right));
        used[&right_group]
            .cmp(&used[&left_group])
            .then_with(|| left_group.cmp(&right_group))
            .then_with(|| left.attached_to.is_some().cmp(&right.attached_to.is_some()))
            .then_with(|| right.updated_at_unix_ms.cmp(&left.updated_at_unix_ms))
            .then_with(|| left.session_id.as_str().cmp(right.session_id.as_str()))
    });
    order.truncate(MAX_SESSIONS);
    order
        .into_iter()
        .map(|session| session.session_id.as_str().to_owned())
        .collect()
}

fn prune_session_files(root: &Path, retained: &[SessionId]) -> Result<(), DurableStoreError> {
    // Conversations with a removed Agent left the index but keep their files;
    // when their record cannot be read, nothing is pruned at all.
    let removed = match read_removed_agent_sessions(root) {
        Ok(removed) => removed,
        Err(error) => {
            eprintln!(
                "agentd durability warning: kept every session file because {REMOVED_AGENT_SESSIONS_FILE_NAME} is unreadable: {error}"
            );
            return Ok(());
        }
    };
    let retained = retained
        .iter()
        .cloned()
        .chain(removed.sessions.iter().filter_map(|session| {
            serde_json::from_value::<SessionId>(session.get("sessionId")?.clone()).ok()
        }))
        .collect::<Vec<_>>();
    let retained = retained.as_slice();
    crate::conversation_titles::metadata::prune_except(root, retained)?;
    crate::native_history::origin::prune_except(root, retained)?;
    crate::team::prune_except(root, retained)?;
    crate::review::prune_except(root, retained)?;
    crate::pending_fork::prune_except(root, retained)?;
    crate::antigravity_server::prune_except(root, retained)?;
    crate::session_directories::prune_except(root, retained)?;
    crate::session_settings::prune_except(root, retained)?;
    crate::session_tool_restrictions::prune_except(root, retained)?;
    crate::conversation_directory::prune_except(root, retained)?;
    crate::muse_rewind::prune_except(root, retained)?;
    crate::session_context::prune_except(root, retained)?;
    crate::tool_images::prune_except(root, retained)?;
    crate::queued_attachments::prune_except(root, retained)?;
    crate::queued_mentions::prune_except(root, retained)?;
    crate::feedback::prune_except(root, retained)?;
    crate::tool_outputs::prune_except(root, retained)?;
    crate::side_store::prune_except(root, retained)
        .map_err(|error| DurableStoreError::Io(io::Error::other(error)))?;
    crate::subagent_views::prune_except(root, retained)?;
    event_journal::prune_except(root, retained)
        .map_err(|error| DurableStoreError::Io(io::Error::other(error)))?;
    session_snapshot::prune_except(root, retained)
        .map_err(|error| DurableStoreError::Io(io::Error::other(error)))?;
    crate::turn_attribution::prune_except(root, retained)
        .map_err(|error| DurableStoreError::Io(io::Error::other(error)))?;
    Ok(())
}

#[cfg(test)]
mod native_import_tests {
    use super::*;
    use serde_json::json;

    fn read(root: &Path) -> synchord_protocol::ReadNativeSessionResponse {
        serde_json::from_value(json!({
            "session":{"identity":{"agent":"muse","transport":"msp","nativeSessionId":"original"},"title":"Imported history","workspacePath":root,"busy":false},
            "events":[{"sessionId":"preview","seq":1,"turnId":"native-turn","event":{"type":"turn_started","prompt":"Original question","attachments":[]}},
                {"sessionId":"preview","seq":2,"turnId":"native-turn","event":{"type":"agent_message_chunk","text":"Original answer"}}],
            "historyComplete":true,"notes":[]
        })).unwrap()
    }

    #[test]
    fn import_remains_compatible_with_the_old_index_and_preserves_origin_on_reregistration() {
        let root = tempfile::tempdir().unwrap();
        let mut store = DurableStore::open(root.path().join("state")).unwrap();
        let imported = store.import_native(read(root.path())).unwrap();
        let id = imported.session.session_id;
        let bytes = fs::read(store.root.join("state.json")).unwrap();
        let legacy: StateFile = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(legacy.sessions[0].native_session_id, "original");
        assert!(!String::from_utf8(bytes).unwrap().contains("nativeOrigin"));
        let stored = store.session(&id).unwrap().clone();
        store
            .record_session(
                id.clone(),
                stored.workspace_root,
                stored.workspace_path,
                &AgentImplementation {
                    id: AgentKind::Muse,
                    name: "Muse Code".into(),
                    version: "1.3.0".into(),
                    protocol_version: 1,
                },
                stored.native_session_id,
                SessionTransport::Msp,
            )
            .unwrap();
        let store = DurableStore::open(store.root.clone()).unwrap();
        assert_eq!(
            store.snapshot().sessions[0]
                .native_origin
                .as_ref()
                .unwrap()
                .native_session_id,
            "original"
        );
        let snapshot = session_snapshot::load(&store.root, &id).unwrap().unwrap();
        assert!(
            snapshot.snapshot.turns.is_empty(),
            "Unreported terminals are not live Synchord turns"
        );
        assert_eq!(snapshot.events.len(), 2);
        assert_eq!(store.recovery_warning(), None);
    }

    #[test]
    fn busy_incomplete_or_missing_workspaces_do_not_change_state() {
        let root = tempfile::tempdir().unwrap();
        let mut store = DurableStore::open(root.path().join("state")).unwrap();
        for scenario in 0..3 {
            let mut read = read(root.path());
            match scenario {
                0 => read.session.busy = true,
                1 => read.history_complete = false,
                _ => read.session.workspace_path = None,
            }
            assert!(store.import_native(read).is_err());
            assert!(store.snapshot().sessions.is_empty());
            assert!(store.snapshot().projects.is_empty());
        }
    }

    #[test]
    fn summary_history_keeps_provenance_without_claiming_a_transcript() {
        let root = tempfile::tempdir().unwrap();
        let mut store = DurableStore::open(root.path().join("state")).unwrap();
        let mut summary = read(root.path()).session;
        assert!(store.register_antigravity_history(summary.clone()).is_err());
        summary.identity.agent = AgentKind::Antigravity;
        summary.identity.transport = SessionTransport::Native;
        let mut undecoded = read(root.path());
        undecoded.session = summary.clone();
        undecoded.history_complete = false;
        assert!(
            store.import_native(undecoded).is_err(),
            "Incomplete transcript imports remain refused"
        );
        let imported = store.register_antigravity_history(summary.clone()).unwrap();
        let id = imported.session.session_id;
        assert_eq!(
            imported.session.native_origin,
            Some(summary.identity.clone())
        );
        let snapshot = session_snapshot::load(store.root(), &id).unwrap().unwrap();
        assert!(snapshot.events.is_empty());
        assert!(snapshot.snapshot.turns.is_empty());
        assert_eq!(snapshot.snapshot.seq, 0);
        assert_eq!(
            snapshot.snapshot.runtime,
            synchord_protocol::SessionRuntimeState::Exited
        );
        drop(store);
        let mut store = DurableStore::open(root.path().join("state")).unwrap();
        let again = store.register_antigravity_history(summary).unwrap();
        assert!(again.already_imported);
        assert_eq!(again.session.session_id, id);
        assert_eq!(again.session.native_origin, imported.session.native_origin);
        assert_eq!(store.snapshot().sessions.len(), 1);
    }
}

fn now_unix_ms() -> Result<u64, DurableStoreError> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| DurableStoreError::Invalid(error.to_string()))?;
    u64::try_from(elapsed.as_millis())
        .map_err(|_| DurableStoreError::Capacity("system time is out of range".to_owned()))
}

fn next_timestamp(state: &StateFile) -> Result<u64, DurableStoreError> {
    let latest_project = state
        .projects
        .iter()
        .map(|project| project.last_opened_at_unix_ms)
        .max()
        .unwrap_or(0);
    let latest_session = state
        .sessions
        .iter()
        .map(|session| session.updated_at_unix_ms)
        .max()
        .unwrap_or(0);
    Ok(now_unix_ms()?.max(latest_project.max(latest_session).saturating_add(1)))
}

pub(crate) fn write_atomically(root: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    crate::atomic_file::write(&root.join(name), bytes)
}

fn sync_directory(root: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        File::open(root)?.sync_all()?;
    }
    // The durability step is Unix-only; the argument is still part of the
    // signature, so it is consumed rather than renamed for one platform.
    #[cfg(not(unix))]
    let _ = root;
    Ok(())
}

fn secure_directory(root: &Path) -> io::Result<()> {
    #[cfg(not(unix))]
    let _ = root;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let metadata = fs::metadata(root)?;
        if metadata.mode() & 0o777 != 0o700 {
            fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

fn secure_file(path: &Path) -> io::Result<()> {
    #[cfg(not(unix))]
    let _ = path;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let metadata = fs::metadata(path)?;
        if metadata.mode() & 0o777 != 0o600 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
    }
    Ok(())
}

fn quarantine_corrupt_file(root: &Path, state_path: &Path, label: &str) -> io::Result<PathBuf> {
    let backup = root.join(format!("state.corrupt-{label}.json"));
    fs::rename(state_path, &backup)?;
    sync_directory(root)?;
    Ok(backup)
}

fn prune_corrupt_backups(root: &Path) -> io::Result<()> {
    let mut backups = fs::read_dir(root)?
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("state.corrupt-") && name.ends_with(".json"))
        })
        .map(|entry| {
            let modified = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .unwrap_or(UNIX_EPOCH);
            (modified, entry.path())
        })
        .collect::<Vec<_>>();
    backups.sort_by_key(|(modified, _)| *modified);
    let remove_count = backups.len().saturating_sub(MAX_CORRUPT_BACKUPS);
    for (_, path) in backups.into_iter().take(remove_count) {
        fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn state_overrides_are_preserved_and_invalid_paths_never_fall_back() {
        let root = tempfile::tempdir().unwrap();
        let explicit = root.path().join("explicit");
        let xdg = root.path().join("xdg");
        let home = root.path().join("home");
        let values = [
            ("SYNCHORD_STATE_DIR", &explicit),
            ("XDG_STATE_HOME", &xdg),
            ("HOME", &home),
        ];
        let resolve = |skip: usize| {
            super::state_directory_with(|key| {
                values[skip..]
                    .iter()
                    .find(|(name, _)| *name == key)
                    .map(|(_, path)| path.as_os_str().to_owned())
            })
        };
        assert_eq!(resolve(0).unwrap(), explicit);
        assert_eq!(resolve(1).unwrap(), xdg.join("synchord"));
        assert_eq!(resolve(2).unwrap(), home.join(".local/state/synchord"));
        assert!(super::state_directory_with(|_| Some("relative".into())).is_err());
        assert!(super::state_directory_with(|_| None).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_without_home_uses_local_app_data_or_user_profile() {
        let root = tempfile::tempdir().unwrap();
        let local = root.path().join("local");
        let profile = root.path().join("profile");
        let resolve = |with_local: bool| {
            super::state_directory_with(|key| match key {
                "LOCALAPPDATA" if with_local => Some(local.as_os_str().to_owned()),
                "USERPROFILE" => Some(profile.as_os_str().to_owned()),
                _ => None,
            })
        };
        assert_eq!(resolve(true).unwrap(), local.join("Synchord/state"));
        assert_eq!(
            resolve(false).unwrap(),
            profile.join(".local/state/synchord")
        );
        assert!(
            super::state_directory_with(|key| (key == "LOCALAPPDATA").then(|| "relative".into()))
                .is_err()
        );
    }
    use super::*;
    use serde_json::json;

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let path = env::temp_dir().join(format!("synchord-durable-store-{}", Uuid::new_v4()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn project(path: &str, timestamp: u64) -> StoredProject {
        StoredProject {
            workspace_root: WorkspaceRootId::new(),
            workspace_path: AgentPath::new(path).unwrap(),
            last_opened_at_unix_ms: timestamp,
        }
    }

    fn implementation(id: AgentKind, version: &str) -> AgentImplementation {
        AgentImplementation {
            id,
            name: format!("{id:?}"),
            version: version.to_owned(),
            protocol_version: synchord_protocol::PROTOCOL_VERSION,
        }
    }

    fn seeded_session(directory: &TestDirectory) -> (DurableStore, SessionId) {
        let mut store = DurableStore::open(directory.0.clone()).unwrap();
        let path = crate::test_paths::agent_path("workspace");
        let root = store.touch_project(&path).unwrap();
        let session_id = SessionId::new();
        store
            .record_session(
                session_id.clone(),
                root,
                path,
                &implementation(AgentKind::Codex, "1.2.3"),
                "native".to_owned(),
                SessionTransport::Native,
            )
            .unwrap();
        (store, session_id)
    }

    #[test]
    fn saved_side_index_is_agent_neutral_preserves_parent_and_refuses_parent_deletion() {
        for agent in [
            AgentKind::Codex,
            AgentKind::Claude,
            AgentKind::Muse,
            AgentKind::Grok,
        ] {
            let directory = TestDirectory::new();
            let (mut store, parent) = seeded_session(&directory);
            store.state.sessions[0].agent = agent;
            let original = store.session(&parent).unwrap().clone();
            let mut snapshot = crate::passive_sessions::recorded_view(&original, None, None).0;
            snapshot.session_id = SessionId::new();
            store
                .record_saved_side(
                    &parent,
                    &snapshot,
                    &implementation(agent, "owned"),
                    "saved-child".into(),
                    false,
                )
                .unwrap();
            let child = snapshot.session_id.clone();
            assert_eq!(
                store.saved_sides(&parent)[0].attached_to_session_id,
                Some(parent.clone())
            );
            let bytes = fs::read(directory.0.join(STATE_FILE_NAME)).unwrap();
            assert!(store.delete_session(&parent, &[]).is_err());
            assert_eq!(fs::read(directory.0.join(STATE_FILE_NAME)).unwrap(), bytes);
            store
                .record_session(
                    child.clone(),
                    snapshot.workspace_root.clone(),
                    snapshot.workspace_path.clone(),
                    &implementation(agent, "owned"),
                    "saved-child".into(),
                    snapshot.transport,
                )
                .unwrap();
            assert!(
                store
                    .record_session(
                        child.clone(),
                        snapshot.workspace_root.clone(),
                        snapshot.workspace_path.clone(),
                        &implementation(agent, "owned"),
                        "replacement".into(),
                        snapshot.transport
                    )
                    .is_err()
            );
            drop(store);
            let mut store = DurableStore::open(directory.0.clone()).unwrap();
            assert_eq!(store.saved_sides(&parent)[0].session_id, child);
            assert!(store.delete_session(&child, &[]).unwrap());
            assert!(store.delete_session(&parent, &[]).unwrap());
        }
    }

    #[test]
    fn queued_skill_identity_survives_edit_restore_and_reopening_the_store() {
        let directory = TestDirectory::new();
        let (mut store, session_id) = seeded_session(&directory);
        let skill = synchord_protocol::SkillInvocation {
            reference: synchord_protocol::SkillReference {
                session_id: session_id.clone(),
                id: "plugin:review".into(),
            },
            name: "plugin:review".into(),
            kind: synchord_protocol::SkillKind::Skill,
            source: Some("plugin".into()),
        };
        let queued = store
            .enqueue_prompt_with_skill(&session_id, String::new(), Some(skill.clone()))
            .unwrap();
        store
            .edit_queued_prompt(&session_id, &queued[0].id, "arguments".into())
            .unwrap();
        let (taken, _, _) = store
            .take_queued_prompt(&session_id, &queued[0].id)
            .unwrap()
            .unwrap();
        store.restore_queued_prompt(&session_id, taken, 0).unwrap();
        drop(store);
        let reopened = DurableStore::open(directory.0.clone()).unwrap();
        let restored = &reopened.snapshot().sessions[0].queued_prompts[0];
        assert_eq!(restored.skill, Some(skill));
        assert_eq!(restored.prompt, "arguments");
        assert_eq!(restored.id, queued[0].id);
    }

    #[test]
    fn a_queued_prompt_survives_the_process_that_queued_it() {
        // The reason the queue is durable rather than Desktop state: a turn at
        // high reasoning effort runs for tens of minutes, and a message queued
        // against it must still be there when the window comes back.
        let directory = TestDirectory::new();
        let (mut store, session_id) = seeded_session(&directory);
        store
            .enqueue_prompt(&session_id, "first".to_owned())
            .unwrap();
        store
            .enqueue_prompt(&session_id, "second".to_owned())
            .unwrap();

        let reopened = DurableStore::open(directory.0.clone()).unwrap();
        let queued = &reopened.snapshot().sessions[0].queued_prompts;
        assert_eq!(
            queued.iter().map(|q| q.prompt.as_str()).collect::<Vec<_>>(),
            ["first", "second"]
        );
    }

    #[test]
    fn re_registering_a_session_keeps_what_it_was_holding() {
        // `record_session` replaces the whole record, so the queue has to be
        // carried across it the way the title already is. Reopening a session
        // must not silently drop the messages waiting on it.
        let directory = TestDirectory::new();
        let (mut store, session_id) = seeded_session(&directory);
        store
            .enqueue_prompt(&session_id, "held".to_owned())
            .unwrap();
        let path = crate::test_paths::agent_path("workspace");
        let root = store.touch_project(&path).unwrap();
        store
            .record_session(
                session_id.clone(),
                root,
                path,
                &implementation(AgentKind::Codex, "1.2.3"),
                "native".to_owned(),
                SessionTransport::Native,
            )
            .unwrap();
        assert_eq!(store.snapshot().sessions[0].queued_prompts.len(), 1);
    }

    #[test]
    fn taking_commits_the_removal_so_a_prompt_cannot_run_twice() {
        // The invariant the whole design turns on. Taking removes and commits
        // before any turn starts, so a caller that crashes between the two
        // loses the prompt -- visibly -- instead of replaying it.
        let directory = TestDirectory::new();
        let (mut store, session_id) = seeded_session(&directory);
        store
            .enqueue_prompt(&session_id, "only".to_owned())
            .unwrap();

        let (taken, rest) = store.take_next_queued_prompt(&session_id).unwrap().unwrap();
        assert_eq!(taken.prompt, "only");
        assert!(rest.is_empty());
        assert!(
            DurableStore::open(directory.0.clone())
                .unwrap()
                .snapshot()
                .sessions[0]
                .queued_prompts
                .is_empty(),
            "the removal must be on disk before the turn starts"
        );
        assert!(
            store
                .take_next_queued_prompt(&session_id)
                .unwrap()
                .is_none()
        );

        // Restoring is the safe direction: no turn ran, so it cannot duplicate.
        store.restore_queued_prompt(&session_id, taken, 0).unwrap();
        assert_eq!(
            store.snapshot().sessions[0].queued_prompts[0].prompt,
            "only"
        );
    }

    #[test]
    fn a_queued_prompt_can_be_reordered_edited_and_taken_from_the_middle() {
        let directory = TestDirectory::new();
        let (mut store, session_id) = seeded_session(&directory);
        for text in ["a", "b", "c"] {
            store.enqueue_prompt(&session_id, text.to_owned()).unwrap();
        }
        let ids: Vec<_> = store.snapshot().sessions[0]
            .queued_prompts
            .iter()
            .map(|queued| queued.id.clone())
            .collect();
        let text = |store: &DurableStore| {
            store.snapshot().sessions[0]
                .queued_prompts
                .iter()
                .map(|queued| queued.prompt.clone())
                .collect::<Vec<_>>()
        };

        store
            .move_queued_prompt(&session_id, &ids[2], true)
            .unwrap();
        assert_eq!(text(&store), ["a", "c", "b"]);
        // A move at either end is a no-op, not an error: the queue drains under
        // the user, so a control that errored at the edge would error at random.
        store
            .move_queued_prompt(&session_id, &ids[0], true)
            .unwrap();
        assert_eq!(text(&store), ["a", "c", "b"]);
        store
            .move_queued_prompt(&session_id, &ids[1], false)
            .unwrap();
        assert_eq!(text(&store), ["a", "c", "b"]);

        store
            .edit_queued_prompt(&session_id, &ids[1], "b edited".to_owned())
            .unwrap();
        assert_eq!(text(&store), ["a", "c", "b edited"]);

        // Taking from the middle and putting it back must not reorder what the
        // user is looking at, which restoring at the head would.
        let (taken, at, rest) = store
            .take_queued_prompt(&session_id, &ids[2])
            .unwrap()
            .unwrap();
        assert_eq!(taken.prompt, "c");
        assert_eq!(at, 1);
        assert_eq!(rest.len(), 2);
        store.restore_queued_prompt(&session_id, taken, at).unwrap();
        assert_eq!(text(&store), ["a", "c", "b edited"]);

        // An entry already drained or removed elsewhere is simply absent.
        assert!(
            store
                .take_queued_prompt(&session_id, &QueuedPromptId::new())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn the_queue_is_bounded_and_removable_by_id() {
        let directory = TestDirectory::new();
        let (mut store, session_id) = seeded_session(&directory);
        for index in 0..MAX_QUEUED_PROMPTS {
            store
                .enqueue_prompt(&session_id, format!("prompt {index}"))
                .unwrap();
        }
        // A user with sixteen unanswered follow-ups wants the turn stopped, not
        // a seventeenth accepted.
        assert!(
            store
                .enqueue_prompt(&session_id, "one too many".to_owned())
                .is_err()
        );

        let second = store.snapshot().sessions[0].queued_prompts[1].id.clone();
        let rest = store.unqueue_prompt(&session_id, &second).unwrap();
        assert_eq!(rest.len(), MAX_QUEUED_PROMPTS - 1);
        assert!(!rest.iter().any(|queued| queued.id == second));
        // Removing something already gone is not an error; two windows may both
        // drop the same entry.
        assert_eq!(
            store.unqueue_prompt(&session_id, &second).unwrap().len(),
            MAX_QUEUED_PROMPTS - 1
        );
    }

    #[test]
    fn a_failed_delivery_never_drops_a_concurrent_enqueue_to_restore_capacity() {
        let directory = TestDirectory::new();
        let (mut store, session_id) = seeded_session(&directory);
        for i in 0..MAX_QUEUED_PROMPTS {
            store
                .enqueue_prompt(&session_id, format!("message {i}"))
                .unwrap();
        }
        let (taken, _) = store.take_next_queued_prompt(&session_id).unwrap().unwrap();
        store
            .enqueue_prompt(&session_id, "arrived during delivery".into())
            .unwrap();
        let restored = store.restore_queued_prompt(&session_id, taken, 0).unwrap();
        assert_eq!(restored.len(), MAX_QUEUED_PROMPTS + 1);
        assert_eq!(restored.last().unwrap().prompt, "arrived during delivery");
        assert!(
            store
                .enqueue_prompt(&session_id, "wait for space".into())
                .is_err()
        );
        assert_eq!(
            DurableStore::open(directory.0.clone())
                .unwrap()
                .snapshot()
                .sessions[0]
                .queued_prompts,
            restored
        );
    }

    #[test]
    fn a_project_without_conversations_can_be_listed_and_taken_off_the_list() {
        let directory = TestDirectory::new();
        let mut store = DurableStore::open(directory.0.clone()).unwrap();
        let empty = crate::test_paths::agent_path("empty");
        let busy = crate::test_paths::agent_path("busy");
        store.touch_project(&empty).unwrap();
        let root = store.touch_project(&busy).unwrap();
        store
            .record_session(
                SessionId::new(),
                root,
                busy.clone(),
                &implementation(AgentKind::Codex, "1.2.3"),
                "native-thread".to_owned(),
                SessionTransport::Native,
            )
            .unwrap();
        assert_eq!(
            store.project(&empty).map(|project| project.workspace_path),
            Some(empty.clone())
        );

        // Its conversations are listed under it; it stays while they do.
        assert!(store.remove_project(&busy).is_err());
        assert!(store.remove_project(&empty).unwrap());
        assert!(!store.remove_project(&empty).unwrap(), "already gone");
        let reopened = DurableStore::open(directory.0.clone()).unwrap().snapshot();
        assert_eq!(
            reopened
                .projects
                .iter()
                .map(|project| &project.workspace_path)
                .collect::<Vec<_>>(),
            [&busy]
        );
        assert_eq!(reopened.sessions.len(), 1);
    }

    #[test]
    fn a_failed_fork_coordinate_write_never_publishes_an_identity_or_keeps_partial_state() {
        struct FailingState;
        impl crate::session::ForkState for FailingState {
            fn save(&self, root: &Path, id: &SessionId) -> Result<(), String> {
                fs::write(root.join(format!("partial-{id}")), "partial").unwrap();
                Err("coordinate failure".into())
            }
            fn remove(&self, root: &Path, id: &SessionId) {
                fs::remove_file(root.join(format!("partial-{id}"))).unwrap();
            }
        }
        let directory = TestDirectory::new();
        let mut store = DurableStore::open(directory.0.clone()).unwrap();
        let path = crate::test_paths::agent_path("fork-coordinates");
        let root = store.touch_project(&path).unwrap();
        let source = SessionId::new();
        store
            .record_session(
                source.clone(),
                root,
                path,
                &implementation(AgentKind::Antigravity, "2.19.1"),
                "source-native".into(),
                SessionTransport::AntigravityServer,
            )
            .unwrap();
        assert!(
            store
                .fork_session(
                    &source,
                    "fork-native".into(),
                    Vec::new(),
                    Vec::new(),
                    None,
                    Some(&FailingState)
                )
                .is_err()
        );
        assert_eq!(store.snapshot().sessions.len(), 1);
        assert!(!fs::read_dir(&directory.0).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("partial-")
        }));
        assert_eq!(
            DurableStore::open(directory.0.clone())
                .unwrap()
                .snapshot()
                .sessions
                .len(),
            1
        );
    }

    #[test]
    fn past_the_project_cap_an_empty_project_goes_before_one_with_conversations() {
        let mut state = StateFile::default();
        // The oldest project has a conversation; every newer one is empty.
        for index in 0..=MAX_PROJECTS {
            state.projects.push(project(
                &crate::test_paths::absolute(&format!("workspace-{index}")),
                index as u64 + 1,
            ));
        }
        let oldest = state.projects[0].clone();
        state.sessions.push(StoredSessionIdentity {
            attached_to: None,
            session_id: SessionId::new(),
            workspace_root: oldest.workspace_root.clone(),
            workspace_path: oldest.workspace_path.clone(),
            agent: AgentKind::Muse,
            agent_version: "test".to_owned(),
            native_session_id: SessionId::new().to_string(),
            transport: Some(SessionTransport::Native),
            title: String::new(),
            favorite: false,
            archived: false,
            project_id: None,
            section_id: None,
            section_position: None,
            projectless: false,
            queued_prompts: Vec::new(),
            created_at_unix_ms: 1,
            updated_at_unix_ms: 1,
        });

        normalize_retention(&mut state);
        assert_eq!(state.projects.len(), MAX_PROJECTS);
        assert!(
            state.projects.contains(&oldest),
            "its conversation keeps it"
        );
        assert_eq!(state.sessions.len(), 1);
        assert!(
            !state
                .projects
                .iter()
                .any(|project| project.last_opened_at_unix_ms == 2),
            "the oldest empty project went instead"
        );
    }

    #[test]
    fn automatic_titles_preserve_manual_authority_attempts_and_old_state_format() {
        use synchord_protocol::SessionTitleSource as Source;
        let directory = TestDirectory::new();
        let (mut store, id) = seeded_session(&directory);
        assert!(store.claim_title_generation(&id).unwrap());
        assert!(!store.claim_title_generation(&id).unwrap());
        assert_eq!(
            store
                .suggest_title(&id, "Fix parser".into(), Source::Generated)
                .unwrap()
                .unwrap()
                .title_source,
            Some(Source::Generated)
        );
        assert_eq!(
            DurableStore::open(directory.0.clone())
                .unwrap()
                .snapshot()
                .sessions[0]
                .title_source,
            Some(Source::Generated)
        );
        store
            .update_session(&id, Some(String::new()), None, None)
            .unwrap();
        assert!(
            store
                .suggest_title(&id, "Delayed native title".into(), Source::Agent)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store.snapshot().sessions[0].title_source,
            Some(Source::User)
        );
        store
            .update_settings(UserSettings {
                generate_session_titles: Some(false),
                ..Default::default()
            })
            .unwrap();
        store.update_settings(UserSettings::default()).unwrap();
        let mut reopened = DurableStore::open(directory.0.clone()).unwrap();
        assert_eq!(
            reopened.snapshot().settings.generate_session_titles,
            Some(false)
        );
        assert!(!reopened.claim_title_generation(&id).unwrap());
        let disk = std::fs::read(directory.0.join("state.json")).unwrap();
        let old: StateFile = serde_json::from_slice(&disk).unwrap();
        assert_eq!(old.settings.generate_session_titles, None);
        assert!(!String::from_utf8(disk).unwrap().contains("titleSource"));
        reopened
            .update_session(&id, Some("Chosen name".into()), None, None)
            .unwrap();
        assert!(
            reopened
                .suggest_title(&id, "Native name".into(), Source::Agent)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_native_rename_by_the_person_takes_the_place_of_their_earlier_name() {
        use synchord_protocol::SessionTitleSource as Source;
        let directory = TestDirectory::new();
        let (mut store, id) = seeded_session(&directory);
        store
            .update_session(&id, Some("First name".into()), None, None)
            .unwrap();
        // The person's later native rename wins over their earlier one;
        // no automatic title wins over either.
        assert_eq!(
            store
                .suggest_title(&id, "Latest name".into(), Source::User)
                .unwrap()
                .unwrap()
                .title,
            "Latest name"
        );
        assert!(
            store
                .suggest_title(&id, "Generated name".into(), Source::Generated)
                .unwrap()
                .is_none()
        );
        // A name cleared on purpose is not refilled by the older rename.
        store
            .update_session(&id, Some(String::new()), None, None)
            .unwrap();
        assert!(
            store
                .suggest_title(&id, "Latest name".into(), Source::User)
                .unwrap()
                .is_none()
        );
        assert_eq!(store.snapshot().sessions[0].title, "");
    }

    #[test]
    fn persists_settings_projects_and_private_native_mapping() {
        let directory = TestDirectory::new();
        let mut store = DurableStore::open(directory.0.clone()).unwrap();
        let settings = UserSettings {
            preferred_agent: Some(AgentKind::Codex),
            preferred_model: Some("gpt-test".to_owned()),
            preferred_reasoning_effort: Some("high".to_owned()),
            ..UserSettings::default()
        };
        store.update_settings(settings.clone()).unwrap();
        let path = crate::test_paths::agent_path("workspace");
        let root = store.touch_project(&path).unwrap();
        let session_id = SessionId::new();
        store
            .record_session(
                session_id.clone(),
                root,
                path,
                &implementation(AgentKind::Codex, "1.2.3"),
                "native-thread-private".to_owned(),
                SessionTransport::Native,
            )
            .unwrap();

        let reopened = DurableStore::open(directory.0.clone()).unwrap();
        let snapshot = reopened.snapshot();
        // The title models are reported whole: automatic, where none is chosen.
        assert_eq!(
            snapshot.settings,
            UserSettings {
                title_models: Some(Default::default()),
                ..settings
            }
        );
        assert_eq!(snapshot.projects.len(), 1);
        assert_eq!(snapshot.sessions[0].session_id, session_id);
        assert_eq!(snapshot.sessions[0].transport, SessionTransport::Native);
        let public = serde_json::to_string(&snapshot).unwrap();
        assert!(!public.contains("native-thread-private"));
        let private = fs::read_to_string(directory.0.join(STATE_FILE_NAME)).unwrap();
        assert!(private.contains("native-thread-private"));
        assert!(!private.contains("credential"));
        assert!(!private.contains("accessToken"));
    }

    /// Copilot and My Agents were removed on 2026-09-23. A state file saved
    /// before then still loads: the Agent settings forget them, and their
    /// conversations leave the index for their own file with every journal
    /// kept, however often the store prunes.
    #[test]
    fn a_state_naming_removed_agents_loads_without_them_and_keeps_their_conversations() {
        let directory = TestDirectory::new();
        let workspace_root = WorkspaceRootId::new();
        let workspace_path = crate::test_paths::agent_path("workspace");
        let session = |agent: &str| {
            json!({
                "sessionId": SessionId::new(), "workspaceRoot": workspace_root,
                "workspacePath": workspace_path, "agent": agent, "agentVersion": "saved",
                "nativeSessionId": format!("{agent}-native"),
                "transport": if agent == "codex" { "native" } else { "acp" },
                "title": "Keep my history", "createdAtUnixMs": 1, "updatedAtUnixMs": 1
            })
        };
        let codex = session("codex");
        let copilot = session("copilot");
        let mut custom = session("custom");
        custom["agentDefinitionId"] = json!("local-acp");
        fs::write(
            directory.0.join(STATE_FILE_NAME),
            serde_json::to_vec(&json!({
                "schemaVersion": 1,
                "settings": {
                    "preferredAgent": "custom", "preferredAgentDefinitionId": "local-acp",
                    "preferredModel": "local-model", "preferredReasoningEffort": "high",
                    "hiddenBuiltinAgents": ["copilot", "grok"],
                    "builtinAgentOrder": ["copilot", "codex", "claude"]
                },
                "projects": [{
                    "workspaceRoot": workspace_root, "workspacePath": workspace_path,
                    "lastOpenedAtUnixMs": 1
                }],
                "sessions": [codex, copilot, custom],
                "myAgents": [{
                    "id": "local-acp", "name": "Local ACP", "command": "/opt/local-acp",
                    "enabled": true, "order": 0
                }]
            }))
            .unwrap(),
        )
        .unwrap();
        let events = directory.0.join("events");
        fs::create_dir_all(&events).unwrap();
        let journal = |saved: &serde_json::Value| {
            let id: SessionId = serde_json::from_value(saved["sessionId"].clone()).unwrap();
            events.join(format!("{}.jsonl", event_journal::encoded_session_id(&id)))
        };
        for saved in [&codex, &copilot, &custom] {
            fs::write(journal(saved), b"{}\n").unwrap();
        }

        let mut store = DurableStore::open(directory.0.clone()).unwrap();
        let settings = store.snapshot().settings;
        assert_eq!(settings.preferred_agent, None);
        assert_eq!(settings.preferred_model, None);
        assert_eq!(settings.preferred_reasoning_effort, None);
        assert_eq!(settings.hidden_builtin_agents, [AgentKind::Grok]);
        assert_eq!(
            settings.builtin_agent_order,
            [AgentKind::Codex, AgentKind::Claude]
        );
        let sessions = store.snapshot().sessions;
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].agent, AgentKind::Codex);

        // Only removals: the installed older service still reads what is left.
        let written: serde_json::Value =
            serde_json::from_slice(&fs::read(directory.0.join(STATE_FILE_NAME)).unwrap()).unwrap();
        let keys = written.as_object().unwrap().keys().collect::<Vec<_>>();
        assert_eq!(keys, ["schemaVersion", "settings", "projects", "sessions"]);
        let text = written.to_string();
        for gone in [
            "copilot",
            "custom",
            "myAgents",
            "agentDefinitionId",
            "local-model",
        ] {
            assert!(!text.contains(gone), "{gone} survived in {text}");
        }
        let kept = || -> serde_json::Value {
            serde_json::from_slice(
                &fs::read(directory.0.join(REMOVED_AGENT_SESSIONS_FILE_NAME)).unwrap(),
            )
            .unwrap()
        };
        assert_eq!(kept()["sessions"], json!([copilot, custom]));

        let root = store.touch_project(&workspace_path).unwrap();
        store
            .record_session(
                SessionId::new(),
                root,
                workspace_path.clone(),
                &implementation(AgentKind::Claude, "2.0.0"),
                "claude-native".to_owned(),
                SessionTransport::Native,
            )
            .unwrap();
        drop(store);
        DurableStore::open(directory.0.clone()).unwrap();
        assert_eq!(
            kept()["sessions"],
            json!([copilot, custom]),
            "reopening added a duplicate"
        );
        for saved in [&codex, &copilot, &custom] {
            assert!(journal(saved).exists(), "a journal was pruned: {saved}");
        }
    }

    #[test]
    fn an_unreadable_removed_agent_record_prunes_nothing() {
        let directory = TestDirectory::new();
        DurableStore::open(directory.0.clone()).unwrap();
        fs::write(
            directory.0.join(REMOVED_AGENT_SESSIONS_FILE_NAME),
            b"not json",
        )
        .unwrap();
        let events = directory.0.join("events");
        fs::create_dir_all(&events).unwrap();
        let journal = events.join(format!(
            "{}.jsonl",
            event_journal::encoded_session_id(&SessionId::new())
        ));
        fs::write(&journal, b"{}\n").unwrap();
        DurableStore::open(directory.0.clone()).unwrap();
        assert!(journal.exists());
    }

    #[test]
    fn legacy_antigravity_identity_stays_native_without_cross_transport_migration() {
        let directory = TestDirectory::new();
        let workspace_path = crate::test_paths::agent_path("workspace");
        let workspace_root = WorkspaceRootId::new();
        fs::write(
            directory.0.join(STATE_FILE_NAME),
            serde_json::to_vec(&json!({
                "schemaVersion": 1,
                "settings": {},
                "projects": [{
                    "workspaceRoot": workspace_root,
                    "workspacePath": workspace_path,
                    "lastOpenedAtUnixMs": 1
                }],
                "sessions": [{
                    "sessionId": SessionId::new(),
                    "workspaceRoot": workspace_root,
                    "workspacePath": workspace_path,
                    "agent": "antigravity",
                    "agentVersion": "1.1.19",
                    "nativeSessionId": "legacy-native-session",
                    "title": "Legacy Antigravity",
                    "favorite": false,
                    "archived": false,
                    "createdAtUnixMs": 1,
                    "updatedAtUnixMs": 1
                }]
            }))
            .unwrap(),
        )
        .unwrap();

        let store = DurableStore::open(directory.0.clone()).unwrap();
        let session = &store.state.sessions[0];
        assert_eq!(session.transport, None);
        assert_eq!(session.effective_transport(), SessionTransport::Native);
        assert_eq!(
            store.snapshot().sessions[0].transport,
            SessionTransport::Native
        );
    }

    #[cfg(unix)]
    #[test]
    fn creates_user_only_directory_and_file_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let directory = TestDirectory::new();
        DurableStore::open(directory.0.clone()).unwrap();
        assert_eq!(
            fs::metadata(&directory.0).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(directory.0.join(STATE_FILE_NAME))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[test]
    fn migrates_unversioned_v0_settings() {
        let directory = TestDirectory::new();
        let old_project = project(&crate::test_paths::absolute("old-workspace"), 10);
        fs::write(
            directory.0.join(STATE_FILE_NAME),
            serde_json::to_vec(&json!({
                "settings": {"preferredAgent": "muse", "preferredModel": "muse-test"},
                "projects": [old_project],
                "sessions": []
            }))
            .unwrap(),
        )
        .unwrap();

        let store = DurableStore::open(directory.0.clone()).unwrap();
        assert_eq!(store.snapshot().schema_version, BASE_SCHEMA_VERSION);
        assert_eq!(
            store.snapshot().settings.preferred_agent,
            Some(AgentKind::Muse)
        );
        let migrated: serde_json::Value =
            serde_json::from_slice(&fs::read(directory.0.join(STATE_FILE_NAME)).unwrap()).unwrap();
        assert_eq!(migrated["schemaVersion"], BASE_SCHEMA_VERSION);
    }

    /// The retired cap on live conversations is still read, from a
    /// state file written before it and from an older desktop's update, and
    /// is never written again: the service that wrote it defaults it.
    #[test]
    fn the_retired_live_session_limit_is_read_and_never_written() {
        let directory = TestDirectory::new();
        fs::write(
            directory.0.join(STATE_FILE_NAME),
            serde_json::to_vec(&json!({
                "schemaVersion": 1,
                "settings": {
                    "preferredAgent": "codex",
                    "maxLiveSessions": 7
                },
                "projects": [],
                "sessions": []
            }))
            .unwrap(),
        )
        .unwrap();

        let mut store = DurableStore::open(directory.0.clone()).unwrap();
        assert_eq!(
            store.snapshot().settings.preferred_agent,
            Some(AgentKind::Codex)
        );
        let updated = store
            .update_settings(
                serde_json::from_value(json!({"preferredAgent": "muse", "maxLiveSessions": 0}))
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(updated.retired_max_live_sessions, None);
        let written: serde_json::Value =
            serde_json::from_slice(&fs::read(directory.0.join(STATE_FILE_NAME)).unwrap()).unwrap();
        assert_eq!(written["settings"]["preferredAgent"], "muse");
        assert!(written["settings"].get("maxLiveSessions").is_none());
    }

    #[test]
    fn quarantines_corruption_and_starts_with_safe_defaults() {
        let directory = TestDirectory::new();
        fs::write(directory.0.join(STATE_FILE_NAME), b"{ definitely not json").unwrap();

        let store = DurableStore::open(directory.0.clone()).unwrap();
        assert!(store.recovery_warning().is_some());
        assert!(store.snapshot().projects.is_empty());
        assert!(store.snapshot().sessions.is_empty());
        let backups = fs::read_dir(&directory.0)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("state.corrupt-")
            })
            .count();
        assert_eq!(backups, 1);
        serde_json::from_slice::<StateFile>(&fs::read(directory.0.join(STATE_FILE_NAME)).unwrap())
            .unwrap();
    }

    /// A conversation's journal and snapshot, written where the stores keep them.
    fn conversation_files(root: &Path, session: &SessionId) -> Vec<PathBuf> {
        let encoded = event_journal::encoded_session_id(session);
        let files = [
            root.join(event_journal::EVENTS_DIRECTORY)
                .join(format!("{encoded}.jsonl")),
            root.join(session_snapshot::SNAPSHOTS_DIRECTORY)
                .join(format!("{encoded}.json")),
        ];
        for file in &files {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, b"history").unwrap();
        }
        files.to_vec()
    }

    fn recovered(root: &Path) -> Vec<PathBuf> {
        fs::read_dir(root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("recovered-")
            })
            .map(|entry| entry.path())
            .collect()
    }

    #[test]
    fn corruption_recovery_keeps_conversation_files_through_the_next_start_and_registration() {
        let directory = TestDirectory::new();
        let (store, session_id) = seeded_session(&directory);
        drop(store);
        let files = conversation_files(&directory.0, &session_id);
        fs::write(directory.0.join(STATE_FILE_NAME), b"{ torn").unwrap();

        let store = DurableStore::open(directory.0.clone()).unwrap();
        let warning = store.recovery_warning().unwrap().to_owned();
        drop(store);
        let [set_aside] = recovered(&directory.0).try_into().unwrap();
        assert!(warning.contains(&set_aside.display().to_string()));
        // The corrupt index goes with them, for whoever recovers them.
        assert_eq!(
            fs::read(set_aside.join(STATE_FILE_NAME)).unwrap(),
            b"{ torn"
        );
        let moved = |file: &PathBuf| set_aside.join(file.strip_prefix(&directory.0).unwrap());
        assert!(
            files
                .iter()
                .all(|file| !file.exists() && moved(file).exists())
        );

        // The next start, and registering a conversation, prune by an index
        // that names none of them: nothing set aside is touched.
        let (mut store, _) = seeded_session(&directory);
        let path = crate::test_paths::agent_path("workspace");
        let root = store.touch_project(&path).unwrap();
        store
            .record_session(
                SessionId::new(),
                root,
                path,
                &implementation(AgentKind::Codex, "1.2.3"),
                "another".to_owned(),
                SessionTransport::Native,
            )
            .unwrap();
        drop(store);
        DurableStore::open(directory.0.clone()).unwrap();
        assert!(files.iter().all(|file| moved(file).exists()));
    }

    #[test]
    fn a_missing_index_sets_conversation_files_aside_rather_than_pruning_them() {
        let directory = TestDirectory::new();
        let session_id = SessionId::new();
        let files = conversation_files(&directory.0, &session_id);
        let store = DurableStore::open(directory.0.clone()).unwrap();
        assert!(store.recovery_warning().is_some());
        let [set_aside] = recovered(&directory.0).try_into().unwrap();
        assert!(files.iter().all(|file| {
            set_aside
                .join(file.strip_prefix(&directory.0).unwrap())
                .exists()
        }));
        // A first start with nothing to keep says nothing.
        let empty = TestDirectory::new();
        assert!(
            DurableStore::open(empty.0.clone())
                .unwrap()
                .recovery_warning()
                .is_none()
        );
        assert!(recovered(&empty.0).is_empty());
    }

    /// The limits a conversation was started with go aside with its other
    /// files when the index is lost or torn, rather than being pruned by the
    /// empty index that follows: put back, the conversation keeps them
    /// (round 20, U8). Its feedback record goes with them too.
    #[test]
    fn a_lost_index_sets_the_start_limits_aside_with_the_conversation() {
        for torn in [false, true] {
            let directory = TestDirectory::new();
            let session_id = SessionId::new();
            if torn {
                drop(seeded_session(&directory));
                fs::write(directory.0.join(STATE_FILE_NAME), b"{ torn").unwrap();
            }
            conversation_files(&directory.0, &session_id);
            let limits = synchord_protocol::SessionToolRestrictions {
                disable_shell: Some(true),
                ..Default::default()
            };
            crate::session_tool_restrictions::save(
                &directory.0,
                &session_id,
                AgentKind::Antigravity,
                Some(&limits),
                Some("Keep to the docs folder."),
            )
            .unwrap();
            let encoded = event_journal::encoded_session_id(&session_id);
            // Not the titles' folder: it holds the person's title settings
            // beside each conversation's title record.
            let others = [crate::feedback::DIRECTORY].map(|name| {
                let file = directory.0.join(name).join(format!("{encoded}.json"));
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(&file, b"{}").unwrap();
                file
            });

            let store = DurableStore::open(directory.0.clone()).unwrap();
            assert!(store.recovery_warning().is_some());
            drop(store);
            // A start after it prunes by the new index, which names nothing.
            DurableStore::open(directory.0.clone()).unwrap();
            let [set_aside] = recovered(&directory.0).try_into().unwrap();
            let options = crate::session_tool_restrictions::read_launch_options(
                &set_aside,
                &session_id,
                AgentKind::Antigravity,
            )
            .unwrap();
            assert_eq!(
                options.tool_restrictions, limits,
                "torn: {torn}: the start limits were not set aside"
            );
            assert_eq!(
                options.append_system_prompt.as_deref(),
                Some("Keep to the docs folder.")
            );
            for file in others {
                assert!(
                    set_aside
                        .join(file.strip_prefix(&directory.0).unwrap())
                        .exists(),
                    "torn: {torn}: {} was not set aside",
                    file.display()
                );
            }
        }
    }

    #[test]
    fn a_second_service_cannot_take_a_state_directory_in_use() {
        let directory = TestDirectory::new();
        let first = lock_state_directory(&directory.0, Duration::ZERO).unwrap();
        assert!(first.is_some());
        let second = lock_state_directory(&directory.0, Duration::from_millis(200)).unwrap_err();
        assert!(matches!(second, DurableStoreError::InUse(_)));
        assert!(second.to_string().contains("already using"));
        // Released when the first service's hold ends, however it ends. A
        // process another test forks in between holds a copy of the file
        // until it executes (measured under load), hence the short wait.
        drop(first);
        assert!(
            lock_state_directory(&directory.0, Duration::from_secs(2))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn quarantines_structurally_invalid_and_oversized_state() {
        let directory = TestDirectory::new();
        let invalid = StateFile {
            sessions: vec![StoredSessionIdentity {
                attached_to: None,
                session_id: SessionId::new(),
                workspace_root: WorkspaceRootId::new(),
                workspace_path: crate::test_paths::agent_path("missing-project"),
                agent: AgentKind::Codex,
                agent_version: "test".to_owned(),
                native_session_id: "native".to_owned(),
                transport: Some(SessionTransport::Native),
                title: String::new(),
                favorite: false,
                archived: false,
                project_id: None,
                section_id: None,
                section_position: None,
                projectless: false,
                queued_prompts: Vec::new(),
                created_at_unix_ms: 1,
                updated_at_unix_ms: 1,
            }],
            ..StateFile::default()
        };
        fs::write(
            directory.0.join(STATE_FILE_NAME),
            serde_json::to_vec(&invalid).unwrap(),
        )
        .unwrap();
        let recovered = DurableStore::open(directory.0.clone()).unwrap();
        assert!(recovered.recovery_warning().is_some());
        assert!(recovered.snapshot().sessions.is_empty());

        fs::write(
            directory.0.join(STATE_FILE_NAME),
            vec![b'x'; MAX_STATE_FILE_BYTES as usize + 1],
        )
        .unwrap();
        let recovered = DurableStore::open(directory.0.clone()).unwrap();
        assert!(recovered.recovery_warning().is_some());
        assert!(recovered.snapshot().projects.is_empty());
    }

    #[test]
    fn corrupt_backup_retention_is_bounded() {
        let directory = TestDirectory::new();
        for index in 0..(MAX_CORRUPT_BACKUPS + 2) {
            fs::write(
                directory.0.join(STATE_FILE_NAME),
                format!("{{ corrupt-{index}"),
            )
            .unwrap();
            DurableStore::open(directory.0.clone()).unwrap();
        }
        let backups = fs::read_dir(&directory.0)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("state.corrupt-")
            })
            .count();
        assert_eq!(backups, MAX_CORRUPT_BACKUPS);
    }

    #[test]
    fn preserves_a_newer_schema_instead_of_resetting_it() {
        let directory = TestDirectory::new();
        let path = directory.0.join(STATE_FILE_NAME);
        let owned = directory.0.join(PROJECTLESS_DIRECTORY).join("owned-folder");
        fs::create_dir_all(&owned).unwrap();
        let work = owned.join("kept.txt");
        fs::write(&work, "the person's work").unwrap();

        for version in [3, 99, u64::from(u32::MAX) + 1] {
            let bytes = serde_json::to_vec(&json!({
                "schemaVersion": version,
                "futureField": "kept",
            }))
            .unwrap();
            fs::write(&path, &bytes).unwrap();
            let error = DurableStore::open(directory.0.clone()).unwrap_err();
            assert!(
                matches!(error, DurableStoreError::UnsupportedSchema(saved) if saved == version),
                "{error}"
            );
            assert_eq!(fs::read(&path).unwrap(), bytes);
            assert_eq!(fs::read_to_string(&work).unwrap(), "the person's work");
            assert!(fs::read_dir(&directory.0).unwrap().all(|entry| {
                let name = entry.unwrap().file_name();
                !name.to_string_lossy().starts_with("state.corrupt-")
                    && !name.to_string_lossy().starts_with("recovered-")
            }));
        }
    }

    #[test]
    fn retention_keeps_recent_bounded_projects_and_sessions() {
        let mut state = StateFile::default();
        for index in 0..(MAX_PROJECTS + 5) {
            let stored_project = project(
                &crate::test_paths::absolute(&format!("workspace-{index}")),
                index as u64,
            );
            let root = stored_project.workspace_root.clone();
            let path = stored_project.workspace_path.clone();
            state.projects.push(stored_project);
            for session_index in 0..5 {
                state.sessions.push(StoredSessionIdentity {
                    attached_to: None,
                    session_id: SessionId::new(),
                    workspace_root: root.clone(),
                    workspace_path: path.clone(),
                    agent: AgentKind::Muse,
                    agent_version: "test".to_owned(),
                    native_session_id: SessionId::new().to_string(),
                    transport: Some(SessionTransport::Native),
                    title: String::new(),
                    favorite: false,
                    archived: false,
                    project_id: None,
                    section_id: None,
                    section_position: None,
                    projectless: false,
                    queued_prompts: Vec::new(),
                    created_at_unix_ms: session_index,
                    updated_at_unix_ms: (index * 10 + session_index as usize) as u64,
                });
            }
        }

        normalize_retention(&mut state);
        assert_eq!(state.projects.len(), MAX_PROJECTS);
        assert_eq!(state.sessions.len(), MAX_SESSIONS);
        assert!(
            state
                .projects
                .iter()
                .all(|item| item.workspace_path.as_str()
                    != crate::test_paths::absolute("workspace-0"))
        );
        let retained: HashSet<_> = state
            .projects
            .iter()
            .map(|item| item.workspace_root.as_str())
            .collect();
        assert!(
            state
                .sessions
                .iter()
                .all(|item| retained.contains(item.workspace_root.as_str()))
        );
    }

    #[test]
    fn retention_removes_orphaned_snapshots_with_expired_identities() {
        let directory = TestDirectory::new();
        let mut store = DurableStore::open(directory.0.clone()).unwrap();
        let path = crate::test_paths::agent_path("workspace");
        let root = store.touch_project(&path).unwrap();
        let retained = SessionId::new();
        store
            .record_session(
                retained.clone(),
                root,
                path,
                &implementation(AgentKind::Codex, "test"),
                "native".to_owned(),
                SessionTransport::Native,
            )
            .unwrap();
        let expired = SessionId::new();
        let snapshot = |session_id: &SessionId| synchord_protocol::SessionSnapshot {
            session_id: session_id.clone(),
            workspace_root: WorkspaceRootId::new(),
            workspace_path: crate::test_paths::agent_path("workspace"),
            transport: SessionTransport::Native,
            seq: 4,
            runtime: synchord_protocol::SessionRuntimeState::Ready,
            config_options: Vec::new(),
            commands: Vec::new(),
            accepts_image_prompts: false,
            image_input_supported: None,
            file_input_media_types: Vec::new(),
            accepts_turn_steering: false,
            rewinds_conversation: false,
            rewinds_files_with_conversation: false,
            context_usage: None,
            tasks: None,
            goal: None,
            pending_plan: None,
            messages_closed: None,
            resident_sessions: None,
            turns: Vec::new(),
        };
        session_snapshot::replace(&directory.0, &snapshot(&retained), &[]).unwrap();
        session_snapshot::replace(&directory.0, &snapshot(&expired), &[]).unwrap();
        DurableStore::open(directory.0.clone()).unwrap();
        assert!(
            session_snapshot::load(&directory.0, &retained)
                .unwrap()
                .is_some()
        );
        assert!(
            session_snapshot::load(&directory.0, &expired)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn rejects_oversized_fields_and_credential_shaped_settings() {
        let directory = TestDirectory::new();
        let mut store = DurableStore::open(directory.0.clone()).unwrap();
        let path = crate::test_paths::agent_path("workspace");
        let root = store.touch_project(&path).unwrap();
        let error = store
            .record_session(
                SessionId::new(),
                root,
                path,
                &implementation(AgentKind::Codex, "test"),
                "x".repeat(MAX_NATIVE_ID_BYTES + 1),
                SessionTransport::Native,
            )
            .unwrap_err();
        assert!(matches!(error, DurableStoreError::Capacity(_)));
        assert!(
            serde_json::from_value::<UserSettings>(json!({
                "theme": "dark",
                "accessToken": "must-not-be-accepted"
            }))
            .is_err()
        );
    }
}

#[cfg(test)]
mod sidebar_tests {
    use super::*;
    use serde_json::json;

    fn implementation() -> AgentImplementation {
        AgentImplementation {
            id: AgentKind::Codex,
            name: "Codex".into(),
            version: "test".into(),
            protocol_version: synchord_protocol::PROTOCOL_VERSION,
        }
    }

    fn add_session(
        store: &mut DurableStore,
        root: &WorkspaceRootId,
        path: &AgentPath,
        native: &str,
    ) -> SessionId {
        let session_id = SessionId::new();
        store
            .record_session(
                session_id.clone(),
                root.clone(),
                path.clone(),
                &implementation(),
                native.to_owned(),
                SessionTransport::Native,
            )
            .unwrap();
        session_id
    }

    type Seeded = (
        tempfile::TempDir,
        DurableStore,
        (WorkspaceRootId, AgentPath),
        (WorkspaceRootId, AgentPath),
        Vec<SessionId>,
    );

    /// A store with two projects, the first holding two conversations and
    /// the second one.
    fn seeded() -> Seeded {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("state");
        let mut store = DurableStore::open(root).unwrap();
        let path_a = crate::test_paths::agent_path("sidebar-a");
        let path_b = crate::test_paths::agent_path("sidebar-b");
        let root_a = store.touch_project(&path_a).unwrap();
        let root_b = store.touch_project(&path_b).unwrap();
        let sessions = vec![
            add_session(&mut store, &root_a, &path_a, "native-a1"),
            add_session(&mut store, &root_a, &path_a, "native-a2"),
            add_session(&mut store, &root_b, &path_b, "native-b1"),
        ];
        (
            directory,
            store,
            (root_a, path_a),
            (root_b, path_b),
            sessions,
        )
    }

    fn durable(store: &DurableStore, session_id: &SessionId) -> DurableSession {
        store
            .snapshot()
            .sessions
            .into_iter()
            .find(|session| &session.session_id == session_id)
            .expect("the conversation is listed")
    }

    #[test]
    fn a_conversation_in_a_project_subdirectory_advances_the_index_version() {
        let (_directory, mut store, (_, project), _, sessions) = seeded();
        let root = store.root().to_owned();
        let index = root.join(STATE_FILE_NAME);
        let read = || serde_json::from_slice::<StateFile>(&fs::read(&index).unwrap()).unwrap();
        assert_eq!(store.snapshot().schema_version, 1);
        assert_eq!(read().schema_version, 1);

        let source = store.session(&sessions[0]).unwrap().clone();
        let nested = Path::new(project.as_str()).join("subdirectory");
        let change = store
            .plan_directory_change(
                &source,
                AgentPath::new(nested.to_str().unwrap()).unwrap(),
                false,
            )
            .unwrap();
        store.commit_directory_change(&source, &change).unwrap();
        assert_eq!(store.snapshot().schema_version, 2);
        let expected = read();
        assert_eq!(expected.schema_version, 2);
        drop(store);

        let reopened = DurableStore::open(root.clone()).unwrap();
        assert_eq!(reopened.state, expected);
        drop(reopened);

        // A service that allowed the change before versioning it wrote v1.
        let mut old = expected.clone();
        old.schema_version = 1;
        fs::write(&index, serde_json::to_vec(&old).unwrap()).unwrap();
        let mut upgraded = DurableStore::open(root).unwrap();
        assert_eq!(upgraded.state, expected);
        assert_eq!(read(), expected);

        let source = upgraded.session(&sessions[0]).unwrap().clone();
        let change = upgraded
            .plan_directory_change(&source, project, false)
            .unwrap();
        upgraded.commit_directory_change(&source, &change).unwrap();
        assert_eq!(read().schema_version, 2);
    }

    #[test]
    fn a_folder_keyed_state_migrates_with_every_record_kept() {
        let (directory, mut store, (root_a, path_a), (root_b, _), sessions) = seeded();
        store
            .update_session(&sessions[0], Some("Kept title".into()), Some(true), None)
            .unwrap();
        store
            .update_session(&sessions[1], None, None, Some(true))
            .unwrap();
        store
            .enqueue_prompt(&sessions[0], "held for later".into())
            .unwrap();
        let root = store.root().to_path_buf();
        drop(store);

        // The file as a service from before sections wrote it: no section
        // list, and no conversation naming a listing project or a section.
        let path = root.join(STATE_FILE_NAME);
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        value.as_object_mut().unwrap().remove("sections");
        for session in value["sessions"].as_array_mut().unwrap() {
            let fields = session.as_object_mut().unwrap();
            fields.remove("projectId");
            fields.remove("sectionId");
            fields.remove("sectionPosition");
        }
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();

        let reopened = DurableStore::open(root.clone()).unwrap();
        let snapshot = reopened.snapshot();
        assert_eq!(snapshot.projects.len(), 2, "no project was lost");
        assert_eq!(snapshot.sessions.len(), 3, "no conversation was lost");
        assert!(snapshot.sections.is_empty());
        let mut listed: Vec<(String, String)> = snapshot
            .sessions
            .iter()
            .map(|session| {
                (
                    session.session_id.to_string(),
                    session.project_id.clone().unwrap().to_string(),
                )
            })
            .collect();
        listed.sort();
        let mut expected: Vec<(String, String)> = sessions
            .iter()
            .map(|session_id| {
                let project = if durable(&reopened, session_id).workspace_path == path_a {
                    root_a.clone()
                } else {
                    root_b.clone()
                };
                (session_id.to_string(), project.to_string())
            })
            .collect();
        expected.sort();
        assert_eq!(listed, expected, "each is listed where it runs");
        // What the person owned survived untouched beside the new field.
        let first = durable(&reopened, &sessions[0]);
        assert_eq!(first.title, "Kept title");
        assert!(first.favorite);
        assert_eq!(first.queued_prompts.len(), 1);
        assert_eq!(first.queued_prompts[0].prompt, "held for later");
        assert!(durable(&reopened, &sessions[1]).archived);
        assert_eq!(first.workspace_path, path_a);
        // Listed where they run, the records need nothing new: the file
        // keeps the shape services before sections read, which refuse a
        // field they do not know. Only a conversation filed elsewhere names
        // its listing project.
        let listing_projects = |root: &Path| -> Vec<String> {
            let written: serde_json::Value =
                serde_json::from_slice(&fs::read(root.join(STATE_FILE_NAME)).unwrap()).unwrap();
            written["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|session| session.get("projectId").is_some())
                .map(|session| session["sessionId"].as_str().unwrap().to_owned())
                .collect()
        };
        assert!(listing_projects(&root).is_empty());
        let mut reopened = reopened;
        reopened
            .update_session_organization(&sessions[0], Some(root_b.clone()), None, false, None)
            .unwrap();
        assert_eq!(listing_projects(&root), [sessions[0].to_string()]);
        reopened
            .update_session_organization(&sessions[0], Some(root_a.clone()), None, false, None)
            .unwrap();
        assert!(
            listing_projects(&root).is_empty(),
            "filed back where it runs"
        );
        drop(reopened);
        assert_eq!(
            DurableStore::open(directory.path().join("state"))
                .unwrap()
                .snapshot()
                .sessions
                .len(),
            3,
            "reopening the migrated state loses nothing either"
        );
    }

    #[test]
    fn an_unversioned_state_migrates_with_its_conversation_kept() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("state");
        fs::create_dir_all(&root).unwrap();
        let workspace_root = WorkspaceRootId::new();
        let workspace_path = crate::test_paths::agent_path("sidebar-legacy");
        let session_id = SessionId::new();
        fs::write(
            root.join(STATE_FILE_NAME),
            serde_json::to_vec(&json!({
                "settings": {"preferredAgent": "codex"},
                "projects": [{
                    "workspaceRoot": workspace_root,
                    "workspacePath": workspace_path,
                    "lastOpenedAtUnixMs": 7
                }],
                "sessions": [{
                    "sessionId": session_id,
                    "workspaceRoot": workspace_root,
                    "workspacePath": workspace_path,
                    "agent": "codex",
                    "agentVersion": "saved",
                    "nativeSessionId": "legacy-native",
                    "title": "From before projects separated",
                    "createdAtUnixMs": 3,
                    "updatedAtUnixMs": 4
                }]
            }))
            .unwrap(),
        )
        .unwrap();

        let store = DurableStore::open(root).unwrap();
        let snapshot = store.snapshot();
        assert_eq!(snapshot.projects.len(), 1);
        assert_eq!(snapshot.sessions.len(), 1);
        let session = &snapshot.sessions[0];
        assert_eq!(session.session_id, session_id);
        assert_eq!(session.title, "From before projects separated");
        assert_eq!(session.project_id, Some(workspace_root.clone()));
        assert_eq!(session.workspace_root, workspace_root);
        assert_eq!(session.section_id, None);
    }

    #[test]
    fn sections_are_created_renamed_reordered_and_deleted() {
        let (_directory, mut store, _, _, sessions) = seeded();
        let (first, sections) = store.create_section("  Triage  ".into()).unwrap();
        assert_eq!(sections.len(), 1);
        assert_eq!(first.name, "Triage", "the name is kept as read");
        assert_eq!(first.position, 0);
        let (second, _) = store.create_section("Later".into()).unwrap();
        assert_eq!(second.position, 1);

        let sections = store.rename_section(&second.id, "Backlog".into()).unwrap();
        assert_eq!(sections[1].name, "Backlog");
        let sections = store
            .reorder_sections(vec![second.id.clone(), first.id.clone()])
            .unwrap();
        assert_eq!(sections[0].id, second.id);
        assert_eq!(sections[0].position, 0);
        assert_eq!(sections[1].id, first.id);

        // An order naming only some sections changes nothing.
        assert!(store.reorder_sections(vec![first.id.clone()]).is_err());
        assert_eq!(store.sidebar_sections()[0].id, second.id);
        // Names are the person's words, bounded like other settings.
        assert!(store.create_section("   ".into()).is_err());
        assert!(store.create_section("x".repeat(129)).is_err());
        assert!(store.create_section("bad\nname".into()).is_err());
        assert!(
            store
                .rename_section(&SectionId::new(), "Nobody".into())
                .is_err()
        );

        // Deleting a section files its conversations back out of it; the
        // conversations themselves stay.
        store
            .update_session_organization(&sessions[0], None, Some(first.id.clone()), false, None)
            .unwrap();
        assert_eq!(
            durable(&store, &sessions[0]).section_id,
            Some(first.id.clone())
        );
        let sections = store.delete_section(&first.id).unwrap();
        assert_eq!(sections.len(), 1);
        let kept = durable(&store, &sessions[0]);
        assert_eq!(kept.section_id, None);
        assert_eq!(kept.section_position, None);
        assert!(store.delete_section(&first.id).is_err());
    }

    #[test]
    fn the_section_cap_is_a_whole_refusal() {
        let (_directory, mut store, _, _, _) = seeded();
        for index in 0..MAX_SECTIONS {
            store.create_section(format!("Section {index}")).unwrap();
        }
        let error = store.create_section("One too many".into()).unwrap_err();
        assert!(matches!(error, DurableStoreError::Capacity(_)));
        assert_eq!(store.sidebar_sections().len(), MAX_SECTIONS);
    }

    #[test]
    fn manual_order_inside_a_section_survives_and_stays_dense() {
        let (directory, mut store, _, _, sessions) = seeded();
        let (section, _) = store.create_section("Ordered".into()).unwrap();
        for session_id in &sessions {
            store
                .update_session_organization(
                    session_id,
                    None,
                    Some(section.id.clone()),
                    false,
                    None,
                )
                .unwrap();
        }
        // Arrivals keep the order they were filed in.
        for (index, session_id) in sessions.iter().enumerate() {
            assert_eq!(
                durable(&store, session_id).section_position,
                Some(index as u64)
            );
        }
        let reversed: Vec<SessionId> = sessions.iter().rev().cloned().collect();
        let ordered = store
            .reorder_section_sessions(&section.id, reversed.clone())
            .unwrap();
        assert_eq!(
            ordered
                .iter()
                .map(|session| session.session_id.clone())
                .collect::<Vec<_>>(),
            reversed
        );
        // A partial or foreign order is refused whole.
        assert!(
            store
                .reorder_section_sessions(&section.id, sessions[..2].to_vec())
                .is_err()
        );
        assert!(
            store
                .reorder_section_sessions(&SectionId::new(), reversed.clone())
                .is_err()
        );

        let root = store.root().to_path_buf();
        drop(store);
        let mut reopened = DurableStore::open(root).unwrap();
        for (index, session_id) in reversed.iter().enumerate() {
            assert_eq!(
                durable(&reopened, session_id).section_position,
                Some(index as u64),
                "the manual order survived a restart"
            );
        }
        // Filing the middle one out closes the gap behind it.
        reopened
            .update_session_organization(&reversed[1], None, None, true, None)
            .unwrap();
        assert_eq!(durable(&reopened, &reversed[0]).section_position, Some(0));
        assert_eq!(durable(&reopened, &reversed[2]).section_position, Some(1));
        assert_eq!(durable(&reopened, &reversed[1]).section_id, None);
        drop(reopened);
        let _ = directory;
    }

    #[test]
    fn a_conversation_lists_under_another_project_than_it_runs_in() {
        let (_directory, mut store, (root_a, path_a), (root_b, path_b), sessions) = seeded();
        let moved = store
            .update_session_organization(&sessions[0], Some(root_b.clone()), None, false, None)
            .unwrap();
        assert_eq!(moved.project_id, Some(root_b.clone()));
        assert_eq!(moved.workspace_root, root_a, "where it runs did not move");
        assert_eq!(moved.workspace_path, path_a);

        // Both ties keep their project: the listing one and the running one.
        assert!(store.remove_project(&path_b).is_err());
        assert!(store.remove_project(&path_a).is_err());
        store
            .update_session_organization(&sessions[0], Some(root_a.clone()), None, false, None)
            .unwrap();
        assert!(
            store.remove_project(&path_b).is_err(),
            "its own conversation stays"
        );
        // A missing listing project or section is refused, changing nothing.
        assert!(
            store
                .update_session_organization(
                    &sessions[0],
                    Some(WorkspaceRootId::new()),
                    None,
                    false,
                    None
                )
                .is_err()
        );
        assert!(
            store
                .update_session_organization(
                    &sessions[0],
                    None,
                    Some(SectionId::new()),
                    false,
                    None
                )
                .is_err()
        );
        assert_eq!(durable(&store, &sessions[0]).project_id, Some(root_a));
    }

    #[test]
    fn a_batch_reports_each_conversation_and_files_the_rest() {
        let (_directory, mut store, (root_a, path_a), (root_b, _), sessions) = seeded();
        let missing = SessionId::new();
        let outcomes = store
            .batch_update_sessions(
                &[
                    sessions[0].clone(),
                    missing.clone(),
                    sessions[1].clone(),
                    sessions[0].clone(),
                ],
                Some(root_b.clone()),
                None,
                false,
                None,
            )
            .unwrap();
        assert_eq!(outcomes.len(), 4, "one outcome per named conversation");
        assert!(outcomes[0].1.is_ok());
        assert_eq!(
            outcomes[1].1.as_ref().unwrap_err().as_str(),
            "durable session not found"
        );
        assert!(outcomes[2].1.is_ok(), "one failure did not block the rest");
        assert!(
            outcomes[3].1.as_ref().unwrap_err().contains("twice"),
            "a duplicate is said, not silently filed twice"
        );
        for session_id in &sessions[..2] {
            let session = durable(&store, session_id);
            assert_eq!(session.project_id, Some(root_b.clone()));
            assert_eq!(session.workspace_root, root_a);
            assert_eq!(session.workspace_path, path_a);
        }

        // A missing target fails each item on its own, and files nothing.
        let outcomes = store
            .batch_update_sessions(
                &[sessions[0].clone()],
                Some(WorkspaceRootId::new()),
                None,
                false,
                None,
            )
            .unwrap();
        assert_eq!(
            outcomes[0].1.as_ref().unwrap_err().as_str(),
            "project not found"
        );
        assert_eq!(durable(&store, &sessions[0]).project_id, Some(root_b));

        // Archiving several at once reports the same way.
        let outcomes = store
            .batch_update_sessions(
                &[sessions[0].clone(), missing.clone()],
                None,
                None,
                false,
                Some(true),
            )
            .unwrap();
        assert!(outcomes[0].1.as_ref().unwrap().archived);
        assert!(outcomes[1].1.is_err());
        assert!(durable(&store, &sessions[0]).archived);

        // Filing into a section keeps the order the batch named.
        let (section, _) = store.create_section("Batch".into()).unwrap();
        let outcomes = store
            .batch_update_sessions(
                &[sessions[1].clone(), sessions[0].clone()],
                None,
                Some(section.id.clone()),
                false,
                None,
            )
            .unwrap();
        assert!(outcomes.iter().all(|(_, outcome)| outcome.is_ok()));
        assert_eq!(durable(&store, &sessions[1]).section_position, Some(0));
        assert_eq!(durable(&store, &sessions[0]).section_position, Some(1));
    }

    #[test]
    fn a_batch_that_is_itself_unusable_is_refused_whole() {
        let (_directory, mut store, _, _, sessions) = seeded();
        assert!(
            store
                .batch_update_sessions(&[], None, None, false, Some(true))
                .is_err(),
            "an empty batch"
        );
        let too_many: Vec<SessionId> = (0..=MAX_BATCH_SESSIONS).map(|_| SessionId::new()).collect();
        let error = store
            .batch_update_sessions(&too_many, None, None, false, Some(true))
            .unwrap_err();
        assert!(matches!(error, DurableStoreError::Capacity(_)));
        assert!(
            store
                .batch_update_sessions(&sessions[..1], None, None, false, None)
                .is_err(),
            "a batch naming no change"
        );
        let (section, _) = store.create_section("Both".into()).unwrap();
        assert!(
            store
                .batch_update_sessions(&sessions[..1], None, Some(section.id), true, None)
                .is_err(),
            "a section and its clearing together"
        );
        // Exactly at the bound the batch runs, item by item.
        let at_bound: Vec<SessionId> = (0..MAX_BATCH_SESSIONS).map(|_| SessionId::new()).collect();
        let outcomes = store
            .batch_update_sessions(&at_bound, None, None, false, Some(true))
            .unwrap();
        assert_eq!(outcomes.len(), MAX_BATCH_SESSIONS);
        assert!(outcomes.iter().all(|(_, outcome)| outcome.is_err()));
    }

    #[test]
    fn reopening_a_session_keeps_its_filing() {
        let (_directory, mut store, (root_a, path_a), (root_b, _), sessions) = seeded();
        let (section, _) = store.create_section("Kept".into()).unwrap();
        store
            .update_session_organization(
                &sessions[0],
                Some(root_b.clone()),
                Some(section.id.clone()),
                false,
                None,
            )
            .unwrap();
        // The reopen path: the same identity registered again.
        store
            .record_session(
                sessions[0].clone(),
                root_a.clone(),
                path_a.clone(),
                &implementation(),
                "native-a1".into(),
                SessionTransport::Native,
            )
            .unwrap();
        let kept = durable(&store, &sessions[0]);
        assert_eq!(kept.project_id, Some(root_b));
        assert_eq!(kept.section_id, Some(section.id));
        assert_eq!(kept.section_position, Some(0));
    }

    /// A store holding one projectless conversation beside the seeded
    /// projects: its allocated identity, path and session id.
    fn projectless(store: &mut DurableStore) -> (SessionId, WorkspaceRootId, AgentPath) {
        let session_id = SessionId::new();
        let (root, path) = store.prepare_projectless_workspace(&session_id).unwrap();
        store
            .record_projectless_session(
                session_id.clone(),
                root.clone(),
                path.clone(),
                &implementation(),
                "projectless-native".into(),
                SessionTransport::Native,
            )
            .unwrap();
        (session_id, root, path)
    }

    #[test]
    fn a_projectless_conversation_runs_in_its_own_folder_and_lists_nowhere() {
        let (_directory, mut store, _, _, sessions) = seeded();
        let projects_before = store.snapshot().projects.len();
        let (session_id, root, path) = projectless(&mut store);
        assert!(Path::new(path.as_str()).is_dir(), "its folder exists first");
        assert!(
            path.as_str()
                .starts_with(store.root().join(PROJECTLESS_DIRECTORY).to_str().unwrap()),
            "and it is Synchord's own, never the person's home"
        );
        let session = durable(&store, &session_id);
        assert!(session.projectless);
        assert_eq!(session.project_id, None, "listed under no project");
        assert_eq!(session.workspace_root, root);
        assert_eq!(session.workspace_path, path);
        assert_eq!(
            store.snapshot().projects.len(),
            projects_before,
            "no project was listed for it"
        );
        // Only this record carries the new word; the seeded ones keep the
        // shape services before projectless chats read.
        let written: serde_json::Value =
            serde_json::from_slice(&fs::read(store.root().join(STATE_FILE_NAME)).unwrap()).unwrap();
        let flagged: Vec<&serde_json::Value> = written["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|record| record.get("projectless").is_some())
            .collect();
        assert_eq!(flagged.len(), 1);
        assert_eq!(flagged[0]["projectless"], json!(true));
        assert_eq!(flagged[0]["sessionId"], json!(session_id.to_string()));
        let _ = sessions;
    }

    #[test]
    fn filing_a_projectless_conversation_under_a_project_moves_no_folder() {
        let (directory, mut store, _, (root_b, _), _) = seeded();
        let (session_id, _root, path) = projectless(&mut store);
        let moved = store
            .update_session_organization(&session_id, Some(root_b.clone()), None, false, None)
            .unwrap();
        assert!(moved.projectless, "it still runs in its owned folder");
        assert_eq!(moved.project_id, Some(root_b.clone()));
        assert_eq!(moved.workspace_path, path, "where it runs did not move");
        assert_eq!(
            store.session(&session_id).unwrap().native_session_id,
            "projectless-native",
            "nor did its native identity change"
        );
        assert!(
            Path::new(path.as_str()).is_dir(),
            "its files stay where they are"
        );
        // Re-registering on reopen keeps both facts: the owned folder it
        // runs in and the project it was filed under.
        let stored = store.session(&session_id).unwrap().clone();
        store
            .record_projectless_session(
                session_id.clone(),
                stored.workspace_root.clone(),
                stored.workspace_path.clone(),
                &implementation(),
                "projectless-native".into(),
                SessionTransport::Native,
            )
            .unwrap();
        let kept = durable(&store, &session_id);
        assert!(kept.projectless);
        assert_eq!(kept.project_id, Some(root_b));
        drop(store);
        let _ = directory;
    }

    #[test]
    fn a_projectless_folder_lives_exactly_as_long_as_its_conversations() {
        let (_directory, mut store, _, _, _) = seeded();
        let (session_id, _root, path) = projectless(&mut store);
        assert_eq!(store.snapshot().schema_version, 1);
        fs::write(
            Path::new(path.as_str()).join("work.txt"),
            "the person's work",
        )
        .unwrap();
        // A fork runs in the same folder, as a fork in a project runs in
        // that project: deleting the source leaves the folder to the fork.
        let fork = store
            .fork_session(
                &session_id,
                "projectless-fork-native".into(),
                Vec::new(),
                Vec::new(),
                None,
                None,
            )
            .unwrap();
        assert!(fork.projectless);
        assert_eq!(fork.project_id, None);
        assert_eq!(fork.workspace_path, path);
        let nested = Path::new(path.as_str()).join("nested");
        fs::create_dir(&nested).unwrap();
        let source = store.session(&fork.session_id).unwrap().clone();
        let change = store
            .plan_directory_change(
                &source,
                AgentPath::new(nested.to_str().unwrap()).unwrap(),
                false,
            )
            .unwrap();
        store.commit_directory_change(&source, &change).unwrap();
        assert_eq!(store.snapshot().schema_version, 2);
        assert!(store.delete_session(&session_id, &[]).unwrap());
        assert!(
            Path::new(path.as_str()).join("work.txt").exists(),
            "the fork still runs there"
        );
        // The last conversation out takes the folder with it.
        assert!(store.delete_session(&fork.session_id, &[]).unwrap());
        assert!(!Path::new(path.as_str()).exists());
    }

    #[test]
    fn an_unrecorded_projectless_folder_is_taken_back_and_a_kept_one_is_not() {
        let (directory, mut store, _, _, _) = seeded();
        let (session_id, _root, path) = projectless(&mut store);
        let stray = SessionId::new();
        let (stray_root, stray_path) = store.prepare_projectless_workspace(&stray).unwrap();
        let _ = stray_root;
        fs::write(
            Path::new(stray_path.as_str()).join("half.txt"),
            "never recorded",
        )
        .unwrap();
        let root = store.root().to_path_buf();
        drop(store);

        let reopened = DurableStore::open(root).unwrap();
        assert!(
            Path::new(path.as_str()).is_dir(),
            "a recorded conversation keeps its folder across a restart"
        );
        assert!(
            !Path::new(stray_path.as_str()).exists(),
            "one no conversation was recorded for is swept"
        );
        // And reopening the recorded one through the projectless
        // registration keeps it projectless, listed nowhere.
        let stored = reopened.session(&session_id).unwrap().clone();
        let mut reopened = reopened;
        reopened
            .record_projectless_session(
                session_id.clone(),
                stored.workspace_root.clone(),
                stored.workspace_path.clone(),
                &implementation(),
                "projectless-native".into(),
                SessionTransport::Native,
            )
            .unwrap();
        let kept = durable(&reopened, &session_id);
        assert!(kept.projectless);
        assert_eq!(kept.project_id, None);
        drop(reopened);
        let _ = directory;
    }

    #[test]
    fn a_state_from_before_projectless_opens_with_its_shape_unchanged() {
        let (directory, store, _, _, sessions) = seeded();
        // Nothing in this store is projectless, so the word is never
        // written: the file is exactly what a service before projectless
        // chats would have written, and reads back exactly as it was.
        let root = store.root().to_path_buf();
        let text = fs::read_to_string(root.join(STATE_FILE_NAME)).unwrap();
        assert!(!text.contains("projectless"), "no new word was written");
        drop(store);

        let reopened = DurableStore::open(directory.path().join("state")).unwrap();
        let snapshot = reopened.snapshot();
        assert_eq!(snapshot.sessions.len(), sessions.len(), "nothing was lost");
        assert!(snapshot.sessions.iter().all(|session| !session.projectless));
        assert!(
            snapshot
                .sessions
                .iter()
                .all(|session| session.project_id.is_some()),
            "each still lists where it runs"
        );
        let text = fs::read_to_string(root.join(STATE_FILE_NAME)).unwrap();
        assert!(
            !text.contains("projectless"),
            "reopening wrote nothing new either"
        );
    }
}

#[cfg(test)]
mod limit_tests {
    //! A conversation or a project is never dropped to make room for a new
    //! one, and a delete does not sweep away a conversation still opening.
    use super::*;

    fn implementation() -> AgentImplementation {
        AgentImplementation {
            id: AgentKind::Codex,
            name: "Codex".into(),
            version: "test".into(),
            protocol_version: synchord_protocol::PROTOCOL_VERSION,
        }
    }

    fn stored(root: &WorkspaceRootId, path: &AgentPath, at: u64) -> StoredSessionIdentity {
        StoredSessionIdentity {
            attached_to: None,
            session_id: SessionId::new(),
            workspace_root: root.clone(),
            workspace_path: path.clone(),
            agent: AgentKind::Codex,
            agent_version: "test".to_owned(),
            native_session_id: format!("native-{at}"),
            transport: Some(SessionTransport::Native),
            title: String::new(),
            favorite: false,
            archived: false,
            project_id: None,
            section_id: None,
            section_position: None,
            projectless: false,
            queued_prompts: Vec::new(),
            created_at_unix_ms: at,
            updated_at_unix_ms: at,
        }
    }

    /// Round 20, U7. Past the cap the oldest conversations go from the
    /// index, by when each was last used; a saved side is used on its own,
    /// so its parent could be the one that went while the side stayed. The
    /// side's start limits are its parent's record, which went with the
    /// parent: the side reopened with none (and the next start found a side
    /// without its parent). A side's use now keeps its parent; the oldest
    /// other conversation goes instead.
    #[test]
    fn a_side_whose_parent_leaves_the_index_keeps_the_parents_start_limits() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state");
        let mut store = DurableStore::open(state.clone()).unwrap();
        let path = crate::test_paths::agent_path("sides");
        let root = store.touch_project(&path).unwrap();
        let antigravity = |mut stored: StoredSessionIdentity| {
            stored.agent = AgentKind::Antigravity;
            stored.transport = Some(SessionTransport::AntigravityServer);
            stored
        };
        let parent = antigravity(stored(&root, &path, 0));
        let mut side = antigravity(stored(&root, &path, 10_000));
        side.attached_to = Some(StoredSessionParent {
            session_id: parent.session_id.clone(),
            native_session_id: parent.native_session_id.clone(),
            native_history: true,
        });
        let (parent_id, side_id) = (parent.session_id.clone(), side.session_id.clone());
        let limits = synchord_protocol::SessionToolRestrictions {
            disable_write: Some(true),
            disable_shell: Some(true),
            ..Default::default()
        };
        crate::session_tool_restrictions::save(
            &store.root,
            &parent_id,
            AgentKind::Antigravity,
            Some(&limits),
            Some("Stay in docs."),
        )
        .unwrap();
        store.state.sessions.push(parent);
        for at in 1..MAX_SESSIONS as u64 {
            store.state.sessions.push(stored(&root, &path, at));
        }
        store.state.sessions.push(side);
        let saved = store.state.clone();
        store.persist(&saved).unwrap();
        drop(store);

        for start in ["the start past the cap", "the start after it"] {
            let store = DurableStore::open(state.clone()).unwrap();
            assert!(
                store.recovery_warning().is_none(),
                "{start}: {:?}",
                store.recovery_warning()
            );
            assert_eq!(store.snapshot().sessions.len(), MAX_SESSIONS);
            assert!(
                store.session(&side_id).is_some(),
                "{start}: the side is listed"
            );
            assert!(
                store.session(&parent_id).is_some(),
                "{start}: the parent of a listed side went from the index"
            );
            let options =
                crate::session_tool_restrictions::launch_options_of(&store, &side_id).unwrap();
            assert_eq!(
                options.tool_restrictions, limits,
                "{start}: the side reopened without its parent's start limits"
            );
            assert_eq!(
                options.append_system_prompt.as_deref(),
                Some("Stay in docs.")
            );
        }
    }

    fn journals(store: &DurableStore) -> usize {
        fs::read_dir(store.root.join(event_journal::EVENTS_DIRECTORY))
            .map(|entries| entries.count())
            .unwrap_or(0)
    }

    #[test]
    fn a_new_conversation_at_the_limit_is_refused_and_the_oldest_stays() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = DurableStore::open(directory.path().join("state")).unwrap();
        let path = crate::test_paths::agent_path("full");
        let root = store.touch_project(&path).unwrap();
        for at in 0..MAX_SESSIONS as u64 {
            store.state.sessions.push(stored(&root, &path, at));
        }
        let oldest = store.state.sessions[0].session_id.clone();
        drop(event_journal::EventJournal::open(&store.root, oldest.clone()).unwrap());

        let refused = store.record_session(
            SessionId::new(),
            root.clone(),
            path.clone(),
            &implementation(),
            "one-more".into(),
            SessionTransport::Native,
        );
        assert!(
            matches!(&refused, Err(DurableStoreError::Capacity(text)) if text == SESSION_LIMIT),
            "{refused:?}"
        );
        assert_eq!(store.state.sessions.len(), MAX_SESSIONS);
        assert!(store.session(&oldest).is_some());
        assert_eq!(journals(&store), 1);

        // Registering a listed conversation again, as an open does, is not a new one.
        store
            .record_session(
                oldest.clone(),
                root,
                path,
                &implementation(),
                "native-0".into(),
                SessionTransport::Native,
            )
            .unwrap();
        assert_eq!(store.state.sessions.len(), MAX_SESSIONS);
        assert_eq!(journals(&store), 1);
    }

    #[test]
    fn a_new_folder_at_the_project_limit_waits_for_a_project_without_conversations() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = DurableStore::open(directory.path().join("state")).unwrap();
        for at in 0..MAX_PROJECTS as u64 {
            let project = StoredProject {
                workspace_root: WorkspaceRootId::new(),
                workspace_path: crate::test_paths::agent_path(&format!("project-{at}")),
                last_opened_at_unix_ms: at,
            };
            store
                .state
                .sessions
                .push(stored(&project.workspace_root, &project.workspace_path, at));
            store.state.projects.push(project);
        }
        let new_folder = crate::test_paths::agent_path("one-more");

        let refused = store.touch_project(&new_folder);
        assert!(
            matches!(&refused, Err(DurableStoreError::Capacity(text)) if text == PROJECT_LIMIT),
            "{refused:?}"
        );
        assert_eq!(store.state.projects.len(), MAX_PROJECTS);
        assert_eq!(store.state.sessions.len(), MAX_PROJECTS);

        // A project whose last conversation was deleted makes room, as before.
        let emptied = store.state.sessions.remove(0).workspace_root;
        store.touch_project(&new_folder).unwrap();
        assert_eq!(store.state.projects.len(), MAX_PROJECTS);
        assert!(
            store
                .state
                .projects
                .iter()
                .all(|project| project.workspace_root != emptied)
        );
        assert!(
            store
                .state
                .projects
                .iter()
                .any(|project| project.workspace_path == new_folder)
        );
        assert_eq!(store.state.sessions.len(), MAX_PROJECTS - 1);
    }

    #[test]
    fn a_delete_keeps_the_files_of_a_conversation_still_opening() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = DurableStore::open(directory.path().join("state")).unwrap();
        let path = crate::test_paths::agent_path("opening");
        let root = store.touch_project(&path).unwrap();
        let first = SessionId::new();
        let second = SessionId::new();
        for (id, native) in [(&first, "first"), (&second, "second")] {
            store
                .record_session(
                    id.clone(),
                    root.clone(),
                    path.clone(),
                    &implementation(),
                    native.into(),
                    SessionTransport::Native,
                )
                .unwrap();
        }
        // Opening, it has its journal before the index names it.
        let opening = SessionId::new();
        drop(event_journal::EventJournal::open(&store.root, opening.clone()).unwrap());
        assert_eq!(journals(&store), 1);

        assert!(
            store
                .delete_session(&first, std::slice::from_ref(&opening))
                .unwrap()
        );
        assert_eq!(
            journals(&store),
            1,
            "the opening conversation's journal was swept"
        );

        // Once nothing opens, an unlisted journal is an orphan and the sweep takes it.
        assert!(store.delete_session(&second, &[]).unwrap());
        assert_eq!(journals(&store), 0);
    }

    /// Round 10, U2. A conversation being created has its journal and its
    /// tool restrictions before the index names it. A registration that
    /// lets a conversation go from the index swept every file the index did
    /// not name, those included: the conversation reopened without its
    /// restrictions. Registration sweeps nothing; the next start does, when
    /// nothing is opening.
    #[test]
    fn a_registration_keeps_the_files_of_a_conversation_still_opening() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = DurableStore::open(directory.path().join("state")).unwrap();
        let path = crate::test_paths::agent_path("opening");
        let root = store.touch_project(&path).unwrap();
        // One past what the index keeps: the registration below lets the
        // oldest go, as a registration that makes room would.
        for at in 0..=MAX_SESSIONS as u64 {
            store.state.sessions.push(stored(&root, &path, at));
        }
        let oldest = store.state.sessions[0].session_id.clone();
        let newest = store.state.sessions[MAX_SESSIONS].session_id.clone();
        let opening = SessionId::new();
        drop(event_journal::EventJournal::open(&store.root, opening.clone()).unwrap());
        let restricted = synchord_protocol::SessionToolRestrictions {
            disallow_tools: Some(vec!["WebFetch".to_owned()]),
            ..Default::default()
        };
        crate::session_tool_restrictions::save(
            &store.root,
            &opening,
            AgentKind::Claude,
            Some(&restricted),
            None,
        )
        .unwrap();
        let restrictions = |root: &Path| {
            crate::session_tool_restrictions::read(root, &opening, AgentKind::Claude).unwrap()
        };

        store
            .record_session(
                newest,
                root,
                path,
                &implementation(),
                "native-again".into(),
                SessionTransport::Native,
            )
            .unwrap();
        assert!(store.session(&oldest).is_none());
        assert_eq!(
            journals(&store),
            1,
            "the opening conversation's journal was swept"
        );
        assert_eq!(restrictions(&store.root), restricted);

        // The next start opens nothing yet: unlisted files are orphans.
        let state = store.root.clone();
        drop(store);
        let store = DurableStore::open(state.clone()).unwrap();
        assert_eq!(journals(&store), 0);
        assert_eq!(restrictions(&state), Default::default());
    }
}
