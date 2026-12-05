use synchord_protocol::{
    AgentImplementation, AgentKind, AgentPath, ApprovalId, RpcClient, SessionConfigOption,
    SessionConfigValue, SessionEventKind, SessionId, SessionSnapshot, SessionTransport, TurnId,
    WorkspaceRootId,
};
use tokio::sync::oneshot;

use crate::acp_session::{AcpLaunchRequest, AcpSession};
use crate::claude_session::ClaudeSession;
use crate::codex_session::CodexSession;
use crate::event_journal::EventJournal;
use crate::muse_msp_session::MuseMspSession;

pub(crate) fn resolve_transport(
    agent: AgentKind,
    requested: Option<SessionTransport>,
) -> Result<SessionTransport, String> {
    if let Some(reason) = requested.and_then(|transport| retired_transport_reason(agent, transport))
    {
        return Err(reason);
    }
    match (agent, requested) {
        (AgentKind::Codex | AgentKind::Claude, Some(SessionTransport::Native)) => Ok(SessionTransport::Native),
        (AgentKind::Antigravity, Some(SessionTransport::AntigravityServer)) => Ok(SessionTransport::AntigravityServer),
        (AgentKind::Muse, Some(SessionTransport::Msp)) => Ok(SessionTransport::Msp),
        (AgentKind::Codex | AgentKind::Claude | AgentKind::Antigravity | AgentKind::Muse, None) => Err(
            "this Agent requires an explicit supported transport selection; Synchord will not silently switch transports".to_owned()
        ),
        (AgentKind::Grok, None | Some(SessionTransport::Acp)) => Ok(SessionTransport::Acp),
        _ => Err("the selected transport is not supported by this Agent".to_owned()),
    }
}

/// The route Synchord serves an Agent's new conversations on.
pub(crate) fn primary_transport(agent: AgentKind) -> SessionTransport {
    match agent {
        AgentKind::Codex | AgentKind::Claude => SessionTransport::Native,
        AgentKind::Antigravity => SessionTransport::AntigravityServer,
        AgentKind::Muse => SessionTransport::Msp,
        AgentKind::Grok => SessionTransport::Acp,
    }
}

pub(crate) fn retired_transport_reason(
    agent: AgentKind,
    transport: SessionTransport,
) -> Option<String> {
    let (name, replacement) = match (agent, transport) {
        (AgentKind::Claude, SessionTransport::Acp) => ("Claude Code ACP", "native"),
        (AgentKind::Codex, SessionTransport::Acp) => ("Codex ACP", "native"),
        (AgentKind::Antigravity, SessionTransport::Acp) => ("Antigravity ACP", "desktop server"),
        (AgentKind::Antigravity, SessionTransport::Native) => {
            ("Antigravity CLI print mode", "desktop server")
        }
        (AgentKind::Muse, SessionTransport::Native) => ("Muse Code exec", "MSP"),
        _ => return None,
    };
    Some(format!(
        "{name} transport has been retired. This conversation keeps its original transport and history; Synchord will not switch it. Create a new {replacement} conversation to continue separately."
    ))
}

/// What the Agent process that is running right now said it can do. Grouped
/// so a call site cannot silently swap two adjacent bools.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct SessionCapabilities {
    pub(crate) accepts_image_prompts: bool,
    pub(crate) image_input_supported: Option<bool>,
    pub(crate) accepts_turn_steering: bool,
    pub(crate) rewinds_conversation: bool,
    pub(crate) rewinds_files_with_conversation: bool,
    /// The PDF and Office types this process takes as the file (`file_input::native_types`).
    pub(crate) file_input_media_types: &'static [&'static str],
}

fn owned(types: &[&str]) -> Vec<String> {
    types.iter().map(|kind| (*kind).to_owned()).collect()
}

pub(crate) fn initial_session_snapshot(
    identity: &SessionIdentity,
    workspace_path: AgentPath,
    config_options: Vec<SessionConfigOption>,
    commands: Vec<synchord_protocol::SessionCommand>,
    capabilities: SessionCapabilities,
) -> SessionSnapshot {
    if let Some(mut restored) = identity.restored_snapshot.clone() {
        #[cfg(windows)]
        {
            restored.workspace_root = identity.workspace_root.clone();
        }
        restored.config_options = config_options;
        restored.commands = commands;
        // From the process that is running now, not the one that wrote the
        // snapshot: a restored session is a new Agent process and may have
        // initialized with different capabilities.
        restored.accepts_image_prompts = capabilities.accepts_image_prompts;
        restored.image_input_supported = capabilities.image_input_supported;
        restored.file_input_media_types = owned(capabilities.file_input_media_types);
        restored.accepts_turn_steering = capabilities.accepts_turn_steering;
        restored.rewinds_conversation = capabilities.rewinds_conversation;
        restored.rewinds_files_with_conversation = capabilities.rewinds_files_with_conversation;
        restored.transport = identity.transport;
        if let Some(tasks) = &mut restored.tasks {
            tasks.observing = false;
            tasks.live_background.clear();
        }
        restored
    } else {
        SessionSnapshot {
            session_id: identity.session_id.clone(),
            workspace_root: identity.workspace_root.clone(),
            workspace_path,
            transport: identity.transport,
            seq: 0,
            runtime: synchord_protocol::SessionRuntimeState::Ready,
            config_options,
            commands,
            accepts_image_prompts: capabilities.accepts_image_prompts,
            image_input_supported: capabilities.image_input_supported,
            file_input_media_types: owned(capabilities.file_input_media_types),
            accepts_turn_steering: capabilities.accepts_turn_steering,
            rewinds_conversation: capabilities.rewinds_conversation,
            rewinds_files_with_conversation: capabilities.rewinds_files_with_conversation,
            context_usage: None,
            tasks: None,
            goal: None,
            pending_plan: None,
            messages_closed: None,
            resident_sessions: None,
            turns: Vec::new(),
        }
    }
}

/// A snapshot as a conversation last open in `mode` saved it.
#[cfg(test)]
pub(crate) fn snapshot_saved_in(mode: &str) -> SessionSnapshot {
    let identity = SessionIdentity {
        attached_to: None,
        session_id: SessionId::new(),
        workspace_root: WorkspaceRootId::new(),
        native_session_id: None,
        transport: SessionTransport::Native,
        restored_snapshot: None,
        allow_replacement: false,
    };
    let saved = SessionConfigOption {
        id: "permission_mode".to_owned(),
        name: "Permission mode".to_owned(),
        description: None,
        category: Some("mode".to_owned()),
        current_value: SessionConfigValue::String(mode.to_owned()),
        choices: Vec::new(),
        change_behavior: synchord_protocol::SessionConfigChangeBehavior::Live,
    };
    initial_session_snapshot(
        &identity,
        crate::test_paths::agent_path("workspace"),
        vec![saved],
        Vec::new(),
        SessionCapabilities::default(),
    )
}

#[derive(Clone)]
pub(crate) struct SessionIdentity {
    pub(crate) session_id: SessionId,
    pub(crate) workspace_root: WorkspaceRootId,
    pub(crate) native_session_id: Option<String>,
    pub(crate) attached_to: Option<crate::persistence::StoredSessionParent>,
    pub(crate) transport: SessionTransport,
    pub(crate) restored_snapshot: Option<SessionSnapshot>,
    /// The caller has been told the Agent cannot recover this conversation and
    /// has chosen to continue under a fresh one. False means an adapter must
    /// fail instead of substituting.
    pub(crate) allow_replacement: bool,
}

/// Prefix that marks a launch failure as "the Agent could not recover the
/// stored conversation, but Synchord could continue under a fresh one if the
/// user asks".
///
/// A sentinel in the message rather than a typed error because the failure
/// crosses two boundaries that erase types: every adapter returns
/// `Box<dyn Error>`, and the Antigravity ACP adapter hands its startup result
/// through a oneshot channel carrying `String`. A downcast would work in three
/// of the five paths and silently miss the other two, which is the shape of
/// defect this whole change exists to remove.
pub(crate) const REPLACEMENT_OFFER_MARKER: &str = "synchord.recovery.replaceable: ";

/// Build the failure an adapter returns when recovery failed and replacing the
/// Agent conversation is the remaining option.
pub(crate) fn replacement_offer(
    agent_name: &str,
    native_session_id: &str,
    cause: impl std::fmt::Display,
) -> Box<dyn std::error::Error + Send + Sync> {
    replacement_offer_message(agent_name, native_session_id, cause).into()
}

pub(crate) fn replacement_offer_message(
    agent_name: &str,
    native_session_id: &str,
    cause: impl std::fmt::Display,
) -> String {
    format!(
        "{REPLACEMENT_OFFER_MARKER}{agent_name} could not recover conversation {native_session_id}: {cause}. Synchord kept its own transcript and will not replace the Agent conversation without being asked."
    )
}

/// The permission requests an Agent is still waiting on an answer for.
///
/// Keyed by the Synchord approval id so the handler can dismiss the Desktop's
/// dialog for the exact request it abandons.
pub(crate) type PendingPermissions =
    std::sync::Arc<tokio::sync::Mutex<std::collections::HashMap<ApprovalId, oneshot::Sender<()>>>>;

/// Answer every permission request this session is still holding, because the
/// turn they belong to has been cancelled.
///
/// The pinned SDK states this as a requirement of the client rather than of the
/// Agent (`agent-client-protocol-schema`, `RequestPermissionOutcome::Cancelled`):
/// "When a client sends a `session/cancel` notification to cancel an ongoing
/// prompt turn, it MUST respond to all pending `session/request_permission`
/// requests with this `Cancelled` outcome." Synchord answered none of them, so
/// the Agent kept waiting and the user was left with a dialog for a turn they
/// had already stopped. `claude_session` was the only adapter of six that
/// closed this loop, and it closed it from the Agent's side.
///
/// Returns how many were signalled, so a caller can tell "nothing was pending"
/// from "the map was never populated".
pub(crate) async fn cancel_pending_permissions(pending: &PendingPermissions) -> usize {
    let taken = std::mem::take(&mut *pending.lock().await);
    let count = taken.len();
    for (_, sender) in taken {
        let _ = sender.send(());
    }
    count
}

/// The command name a prompt invokes, if it invokes one.
///
/// Four adapters had their own copy of this, written three different ways and
/// agreeing only by accident -- the kind of duplication an earlier decision is about, at the
/// scale of one function. Shared so that changing the rule changes it once.
///
/// `"/ plan"` counts as `/plan`. That is deliberate rather than overlooked: the
/// only thing a command name decides is whether a prompt is *refused* or
/// forwarded to the model, so leniency errs toward refusing a command the
/// transport cannot honestly answer, never toward sending one it should have
/// caught.
/// The text after a slash command's name.
/// A message that is a shell command for the workspace, as in Codex's and
/// Muse Code's own terminals: `!` and the command. `!` alone is not one.
pub(crate) fn user_shell_command(prompt: &str) -> Option<&str> {
    prompt
        .trim()
        .strip_prefix('!')
        .map(str::trim)
        .filter(|command| !command.is_empty())
}

pub(crate) fn command_argument(prompt: &str) -> &str {
    prompt
        .trim()
        .strip_prefix('/')
        .and_then(|rest| rest.split_once(char::is_whitespace))
        .map_or("", |(_, argument)| argument.trim())
}

pub(crate) fn slash_command_name(prompt: &str) -> Option<&str> {
    prompt.trim().strip_prefix('/')?.split_whitespace().next()
}

/// Whether the conversation's current turn is still running as its snapshot
/// records it. Adapters hold a turn's slot while they journal its end and free
/// it in the same step, so a caller that reads the slot waits out an ending
/// turn instead of finding it still set; the snapshot confirms the turn has
/// not ended. No turn starts meanwhile: forking holds the lifecycle gate.
pub(crate) fn turn_running(snapshot: &SessionSnapshot, current: Option<&TurnId>) -> bool {
    current.is_some_and(|turn| {
        snapshot.turns.iter().any(|entry| {
            &entry.turn_id == turn && entry.status == synchord_protocol::TurnStatus::Running
        })
    })
}

/// One turn of a conversation being forked, as its durable journal records it.
#[derive(Clone, Debug)]
pub(crate) struct ForkTurn {
    pub(crate) id: TurnId,
    pub(crate) prompt: String,
    /// The skill it invoked, which some Agents record as `/name` text.
    pub(crate) skill: Option<String>,
    /// Why it ended. Commands Synchord answers itself end with their own
    /// markers, and never reached the Agent's history.
    pub(crate) stop_reason: Option<String>,
    /// Begun by someone else than the person: the Agent on its own (after a
    /// background task, toward a goal) or Synchord (a team's reports, a
    /// review's findings).
    pub(crate) background: bool,
}

impl ForkTurn {
    /// Whether Synchord answered this turn locally so the Agent never
    /// recorded a prompt/step for it: client commands, `!` composer shell
    /// commands, and legacy `/context` failures logged as `protocol_error`.
    pub(crate) fn answered_by_synchord(&self) -> bool {
        match self.stop_reason.as_deref() {
            Some(
                "client_command"
                | "client_command_failed"
                | "unsupported_client_command"
                | "synchord_user_shell"
                | "shell_failed"
                | "shell_approval_refused"
                | "shell_cancelled",
            ) => true,
            Some("protocol_error") => {
                !self.background
                    && self.skill.is_none()
                    && slash_command_name(&self.prompt)
                        .is_some_and(|cmd| cmd.eq_ignore_ascii_case("context"))
            }
            _ => false,
        }
    }
}

/// The turns of a conversation the Agent still holds, oldest first, from its
/// journal: those an in-place rewind took out are left out, as the Agent's
/// history leaves them out.
pub(crate) fn held_turns<'a>(
    events: impl IntoIterator<Item = &'a synchord_protocol::SessionEvent>,
) -> Vec<ForkTurn> {
    let mut turns: Vec<ForkTurn> = Vec::new();
    for event in events {
        match (&event.event, &event.turn_id) {
            (
                SessionEventKind::TurnStarted {
                    prompt,
                    skill,
                    origin,
                    ..
                },
                Some(turn_id),
            ) if !turns.iter().any(|turn| &turn.id == turn_id) => {
                turns.push(ForkTurn {
                    id: turn_id.clone(),
                    prompt: prompt.clone(),
                    skill: skill.as_ref().map(|skill| skill.name.clone()),
                    stop_reason: None,
                    background: origin.is_some(),
                });
            }
            (SessionEventKind::TurnCompleted { stop_reason, .. }, Some(turn_id)) => {
                if let Some(turn) = turns.iter_mut().find(|turn| &turn.id == turn_id) {
                    turn.stop_reason = Some(stop_reason.clone());
                }
            }
            (SessionEventKind::ConversationRewound { to_before }, _) => {
                if let Some(at) = turns.iter().position(|turn| &turn.id == to_before) {
                    turns.truncate(at);
                }
            }
            _ => {}
        }
    }
    turns
}

/// Where a fork cuts the source conversation's native history.
pub(crate) enum ForkCut<'a> {
    /// Everything the Agent has.
    Whole,
    /// Through the last of `turns`, inclusive. They are every turn up to it,
    /// oldest first, so an adapter whose history skips some of them can fall
    /// back to the latest one it holds; `later` are the turns after it.
    Through {
        turns: &'a [ForkTurn],
        later: &'a [ForkTurn],
    },
}

/// What an Agent branched: the new native identity, and for Claude Code the
/// start of a fork its CLI writes only with the first message.
pub(crate) struct NativeFork {
    pub(crate) native_session_id: String,
    pub(crate) pending: Option<crate::pending_fork::PendingFork>,
    pub(crate) state: Option<Box<dyn ForkState>>,
}

/// Adapter-owned coordinates are written before publishing a fork's identity.
/// The store knows only the lifecycle, never a vendor's protocol or file format.
pub(crate) trait ForkState: Send + Sync {
    fn save(&self, root: &std::path::Path, session: &SessionId) -> Result<(), String>;
    fn remove(&self, root: &std::path::Path, session: &SessionId);
}

/// Which path is about to hand a prompt to an adapter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PromptRoute {
    /// A new turn, from `turn.start` or the queue drain.
    Start,
    /// Waiting in the durable queue for the turn after this one.
    Queue,
    /// Into the turn that is running.
    Steer,
}

/// Why a prompt naming one of this conversation's commands cannot take `route`.
///
/// The desktop applies configuration commands through `session.setConfigOption`
/// and never sends them as prompts, but a queued `/model x` drains through
/// `turn.start` after the desktop has let go of it, and no adapter parses it:
/// Codex and Muse would hand it to the model as text. A command is also its own
/// turn, so steering one into a running turn is refused on every route rather
/// than trusting each Agent to read slash text mid-generation. Unavailable
/// commands keep their adapter's visible refusal on `Start`; a queue has no
/// reason to hold one.
pub(crate) fn command_refusal(
    prompt: &str,
    commands: &[synchord_protocol::SessionCommand],
    route: PromptRoute,
) -> Option<String> {
    use synchord_protocol::SessionCommandAction;
    if route == PromptRoute::Steer && user_shell_command(prompt).is_some() {
        return Some("Run a shell command as a separate turn.".into());
    }
    let name = slash_command_name(prompt)?;
    let command = commands.iter().find(|command| {
        command.name.eq_ignore_ascii_case(name)
            || command
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(name))
    })?;
    match (&command.action, route) {
        (SessionCommandAction::ShowSubagents, _) => Some(format!(
            "/{} opens subagent views through session.subagents.list; it is not a prompt.",
            command.name
        )),
        (SessionCommandAction::ImportSetup, _) => Some(format!(
            "/{} imports another Agent's setup through session.import; it is not a prompt.",
            command.name
        )),
        (SessionCommandAction::ManageExperimentalFeatures, _) => Some(format!(
            "/{} switches Codex's experimental features through session.experimentalFeatures; it is not a prompt.",
            command.name
        )),
        (SessionCommandAction::ManagePrivacy, _) => Some(format!(
            "/{} reads or changes the account's coding data setting through session.privacy; it is not a prompt.",
            command.name
        )),
        (SessionCommandAction::ManageAgentSettings, _) => Some(format!(
            "/{} reads or changes the Agent's own settings through session.agentSettings; it is not a prompt.",
            command.name
        )),
        (SessionCommandAction::ManageGrokSettings, _) => Some(format!(
            "/{} reads or changes Grok Build's config through session.grokSettings; it is not a prompt.",
            command.name
        )),
        (SessionCommandAction::ManageGrokMaintenance, _) => Some(format!(
            "/{} reads Grok Build's doctor, inspect summary and disk use through session.grokMaintenance; it is not a prompt.",
            command.name
        )),
        (SessionCommandAction::ImportGrokClaude, _) => Some(format!(
            "/{} previews or copies Claude Code's settings into Grok Build through session.grokImport; it is not a prompt.",
            command.name
        )),
        (SessionCommandAction::ImportClaudeSetup, _) => {
            Some(crate::claude_import::COMMAND_REASON.into())
        }
        (SessionCommandAction::ManageMemories, _) => Some(format!(
            "/{} opens memory controls through session.memories.read; it is not a prompt.",
            command.name
        )),
        (SessionCommandAction::ManagePermissions, _) => Some(format!(
            "/{} opens the permission rules through agent.permissions.read; it is not a prompt.",
            command.name
        )),
        (SessionCommandAction::ManageMemoryFiles, _) => Some(format!(
            "/{} opens the instruction files through session.memoryFiles.read; it is not a prompt.",
            command.name
        )),
        (SessionCommandAction::AddDirectory, _) => Some(format!(
            "/{} adds a folder through session.directories.change; it is not a prompt.",
            command.name
        )),
        (SessionCommandAction::ChangeDirectory, _) => Some(
            "Use session.changeDirectory to change this conversation's working directory.".into(),
        ),
        (SessionCommandAction::ShowWorkingDirectory, _) => {
            Some("Read the conversation's workspacePath to show its working directory.".into())
        }
        (SessionCommandAction::OpenSideConversation, _) => Some(format!(
            "/{} opens a temporary side conversation through session.side.open; it is not a parent prompt.",
            command.name
        )),
        (SessionCommandAction::ForkSession, _) => Some(format!(
            "/{} copies this conversation into a new one; it is not a prompt.",
            command.name
        )),
        (SessionCommandAction::ManageGoal, _) => Some(format!(
            "/{} sets, pauses, resumes or clears this conversation's goal; it is not a prompt.",
            command.name
        )),
        (SessionCommandAction::ReviewArtifacts, _) => Some(format!(
            "/{} opens artifact review through session.artifacts.*; it is not a prompt.",
            command.name
        )),
        (SessionCommandAction::RewindFiles, _) => Some(format!(
            "/{} restores files to how they were before a message; it is not a prompt.",
            command.name
        )),
        (SessionCommandAction::RewindConversation, _) => Some(format!(
            "/{} takes the conversation back to before a message; it is not a prompt.",
            command.name
        )),
        (SessionCommandAction::SetConfigOption { .. }, _) => Some(format!(
            "/{} changes this conversation's configuration. Use its controls, or send the command when no turn is running.",
            command.name
        )),
        (SessionCommandAction::Unavailable { reason }, PromptRoute::Queue | PromptRoute::Steer) => {
            Some(reason.clone())
        }
        (_, PromptRoute::Steer) => Some(format!(
            "/{} runs as its own turn. Queue it for after the current turn.",
            command.name
        )),
        _ => None,
    }
}

/// Undo an optimistic cancel request whose delivery to the Agent failed.
///
/// Every adapter sets `cancel_requested` *before* asking the Agent to stop,
/// because the finish path treats that flag as authoritative over the Agent's
/// own stop reason -- `acp_session`'s
/// `accepted_cancel_request_overrides_inaccurate_agent_stop_reason` names why.
/// When the request itself fails the turn keeps running, so a flag left set
/// records a turn that completed normally as `Cancelled`, and the journal keeps
/// that answer across restart.
///
/// Shared rather than repeated, because this was four adapters implementing one
/// rule and only `acp_session` implementing it correctly.
pub(crate) async fn clear_failed_cancel_request(
    cancel_requested: &tokio::sync::Mutex<Option<TurnId>>,
    turn_id: &TurnId,
) {
    let mut requested = cancel_requested.lock().await;
    if requested.as_ref() == Some(turn_id) {
        requested.take();
    }
}

/// Strip the marker, returning the readable half. `None` means an ordinary
/// failure that no choice can resolve.
pub(crate) fn replacement_offer_detail(error: &str) -> Option<&str> {
    error.strip_prefix(REPLACEMENT_OFFER_MARKER)
}

#[derive(Clone)]
pub enum SessionHandle {
    Acp(AcpSession),
    MuseMsp(MuseMspSession),
    Codex(CodexSession),
    Claude(ClaudeSession),
    AntigravityServer(crate::antigravity_server::ServerSession),
}

pub(crate) struct SessionLaunchRequest {
    pub(crate) desktop: RpcClient,
    pub(crate) desktop_tools: crate::desktop_tools::DesktopTools,
    /// What a conversation needs to serve the team tool.
    pub(crate) team: Option<crate::team::LeadLaunch>,
    pub(crate) workspace_path: AgentPath,
    pub(crate) agent: AgentKind,
    pub(crate) model: Option<String>,
    pub(crate) reasoning_effort: Option<String>,
    pub(crate) permission_mode: Option<String>,
    /// Grok only. `Some(false)` starts web search off. `None` restores the
    /// saved boolean, and an old snapshot stays on. Another Agent rejects
    /// `Some(false)` at create.
    pub(crate) web_search: Option<bool>,
    /// Grok Build and Claude Code. `Some` is an absolute plugin root. `None`
    /// restores a saved path. Another Agent rejects a directory at create.
    pub(crate) plugin_dir: Option<String>,
    pub(crate) start_choices: Option<synchord_protocol::SessionStartChoices>,
    pub(crate) identity: SessionIdentity,
    pub(crate) event_journal: EventJournal,
}

pub(crate) fn validate_start_choices(
    agent: AgentKind,
    choices: &synchord_protocol::SessionStartChoices,
) -> Result<(), String> {
    if choices.agent_variant.is_some()
        && !matches!(agent, AgentKind::Claude | AgentKind::Antigravity)
    {
        return Err("Choosing an agent is supported only by Claude Code and Antigravity".into());
    }
    if choices.has_claude_only_fields() && agent != AgentKind::Claude {
        return Err("Start choices are currently supported only by Claude Code".into());
    }
    if choices.has_orchestrator_fields() && agent != AgentKind::Antigravity {
        return Err(
            "Orchestrator plan and execution models are supported only by Antigravity".into(),
        );
    }
    if choices.has_grok_fields() && agent != AgentKind::Grok {
        return Err("An agent profile is supported only by Grok Build".into());
    }
    if choices.has_muse_fields() && agent != AgentKind::Muse {
        return Err("A contributor choice is supported only by Muse Code".into());
    }
    if let Some(name) = choices.agent_profile.as_deref()
        && !name.is_empty()
        && !crate::acp_session::grok_agents::valid_name(name)
    {
        return Err("Grok Build agent profile has an invalid name".into());
    }
    Ok(())
}

impl SessionHandle {
    pub(crate) async fn reported_turn_tokens(
        &self,
        turn: &TurnId,
    ) -> Option<synchord_protocol::UsageCounts> {
        match self {
            Self::Acp(session) => session.reported_turn_tokens(turn).await,
            Self::Codex(session) => session.reported_turn_tokens(turn).await,
            _ => None,
        }
    }
    /// Cumulative counters with a known meaning; unavailable is not zero.
    /// Codex reports its thread total. Grok Build's prompt totals are summed
    /// on the process (`grok_usage`).
    pub(crate) async fn reported_tokens(&self) -> Option<synchord_protocol::UsageCounts> {
        match self {
            Self::Acp(session) => session.reported_tokens().await,
            Self::Codex(session) => session.reported_tokens().await,
            _ => None,
        }
    }
    pub async fn launch(
        request: SessionLaunchRequest,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let SessionLaunchRequest {
            desktop,
            desktop_tools,
            team,
            workspace_path,
            agent,
            model,
            reasoning_effort,
            permission_mode,
            web_search,
            plugin_dir,
            start_choices,
            identity,
            event_journal,
        } = request;
        if let Some(choices) = start_choices.as_ref() {
            validate_start_choices(agent, choices)?;
        }
        let event_journal = if let Some(parent) = &identity.attached_to {
            event_journal.with_side_parent(parent.session_id.clone())
        } else {
            event_journal
        };
        let run_reader = crate::runs::readonly::journal(&event_journal);
        if run_reader {
            crate::runs::readonly::held_workspace(
                event_journal.root(),
                std::path::Path::new(workspace_path.as_str()),
            )?;
        }
        let desktop_tools = if run_reader {
            crate::desktop_tools::DesktopTools::default()
        } else {
            desktop_tools
        };
        let team = if run_reader { None } else { team };
        if let Some(reason) = crate::native_history::origin::removed_reason(
            event_journal.root(),
            &identity.session_id,
        ) {
            return Err(reason.into());
        }
        resolve_transport(agent, Some(identity.transport))?;
        match agent {
            AgentKind::Muse => MuseMspSession::launch(
                desktop,
                desktop_tools,
                workspace_path,
                model,
                reasoning_effort,
                permission_mode,
                start_choices
                    .as_ref()
                    .and_then(|choices| choices.contributor),
                identity,
                event_journal,
                team,
            )
            .await
            .map(Self::MuseMsp),
            AgentKind::Codex => match identity.transport {
                // `resolve_transport` never hands these MSP.
                SessionTransport::Msp => Err("MSP is served only by Muse Code".into()),
                SessionTransport::AntigravityServer => {
                    Err("The desktop server is served only by Antigravity".into())
                }
                SessionTransport::Acp => unreachable!("retired transport rejected above"),
                SessionTransport::Native => CodexSession::launch(
                    desktop,
                    workspace_path,
                    model,
                    reasoning_effort,
                    permission_mode,
                    identity,
                    event_journal,
                    desktop_tools,
                    team,
                )
                .await
                .map(Self::Codex),
            },
            AgentKind::Claude => match identity.transport {
                // `resolve_transport` never hands these MSP.
                SessionTransport::Msp => Err("MSP is served only by Muse Code".into()),
                SessionTransport::AntigravityServer => {
                    Err("The desktop server is served only by Antigravity".into())
                }
                SessionTransport::Acp => unreachable!("retired transport rejected above"),
                SessionTransport::Native => ClaudeSession::launch(
                    desktop,
                    workspace_path,
                    model,
                    reasoning_effort,
                    permission_mode,
                    start_choices,
                    plugin_dir,
                    identity,
                    event_journal,
                    desktop_tools,
                    team,
                )
                .await
                .map(Self::Claude),
            },
            AgentKind::Antigravity => match identity.transport {
                // `resolve_transport` never hands these MSP.
                SessionTransport::Msp => Err("MSP is served only by Muse Code".into()),
                SessionTransport::AntigravityServer => {
                    crate::antigravity_server::ServerSession::launch(
                        desktop,
                        workspace_path,
                        model,
                        reasoning_effort,
                        permission_mode,
                        start_choices,
                        identity,
                        event_journal,
                        desktop_tools,
                        team,
                    )
                    .await
                    .map(Self::AntigravityServer)
                }
                SessionTransport::Acp | SessionTransport::Native => {
                    unreachable!("retired transport rejected above")
                }
            },
            AgentKind::Grok => AcpSession::launch(AcpLaunchRequest {
                desktop,
                desktop_tools,
                team,
                workspace_path,
                agent_kind: agent,
                model,
                reasoning_effort,
                permission_mode,
                web_search,
                plugin_dir,
                start_choices,
                identity,
                event_journal,
            })
            .await
            .map(Self::Acp),
        }
    }

    pub fn agent(&self) -> AgentImplementation {
        match self {
            Self::Acp(session) => session.agent(),
            Self::MuseMsp(session) => session.agent(),
            Self::Codex(session) => session.agent(),
            Self::Claude(session) => session.agent(),
            Self::AntigravityServer(session) => session.agent(),
        }
    }

    pub fn native_session_id(&self) -> String {
        match self {
            Self::Acp(session) => session.native_session_id().to_owned(),
            Self::MuseMsp(session) => session.native_session_id().to_owned(),
            Self::Codex(session) => session.native_session_id().to_owned(),
            Self::Claude(session) => session.native_session_id().to_owned(),
            Self::AntigravityServer(session) => session.native_session_id().to_owned(),
        }
    }

    pub(crate) async fn native_title(
        &self,
    ) -> Result<Option<(String, synchord_protocol::SessionTitleSource)>, String> {
        match self {
            Self::Claude(session) => {
                let id = session.native_session_id().to_owned();
                tokio::task::spawn_blocking(move || {
                    crate::native_history::claude::conversation_title(&id)
                })
                .await
                .map_err(|e| e.to_string())
            }
            Self::AntigravityServer(session) => session.native_title().await,
            Self::Codex(session) => session.native_title().await,
            Self::MuseMsp(session) => session.native_title().await,
            Self::Acp(session) => session.native_title().await,
        }
    }

    pub(crate) async fn generate_title(
        &self,
        prompt: &str,
        choice: &synchord_protocol::TitleModelChoice,
    ) -> Result<Option<String>, String> {
        match self {
            Self::Codex(session) => session.generate_title(prompt, choice).await,
            // Claude Code names it with its own helper model; there is no
            // choice of model to make.
            Self::Claude(session) => session.generate_title(prompt).await,
            _ => Ok(None),
        }
    }

    pub fn transport(&self) -> SessionTransport {
        match self {
            Self::Acp(_) => SessionTransport::Acp,
            Self::MuseMsp(_) => SessionTransport::Msp,
            Self::AntigravityServer(_) => SessionTransport::AntigravityServer,
            Self::Codex(_) | Self::Claude(_) => SessionTransport::Native,
        }
    }

    pub(crate) async fn read_memory(&self) -> Result<synchord_protocol::SessionMemory, String> {
        match self {
            Self::Codex(session) => session.read_memory().await,
            Self::Claude(session) => session.read_memory().await,
            Self::AntigravityServer(_) => Ok(synchord_protocol::SessionMemory::Unsupported {
                reason: "Antigravity does not provide a selected conversation memory summary. Its language server deprecated conversation memories and Knowledge Items, and loads explicit workspace or global rules (such as GEMINI.md and .agent/rules) into the prompt without exposing a readable memory summary.".into(),
            }),
            Self::MuseMsp(_) => Ok(synchord_protocol::SessionMemory::Unsupported {
                reason: "Muse Code does not provide a selected conversation memory summary. It loads workspace instructions such as AGENTS.md without listing them, and keeps no readable auto-memory of its own.".into(),
            }),
            _ => Ok(synchord_protocol::SessionMemory::Unsupported {
                reason: "This Agent does not provide a selected conversation memory summary."
                    .into(),
            }),
        }
    }

    pub async fn snapshot(&self) -> SessionSnapshot {
        match self {
            Self::Acp(session) => session.snapshot().await,
            Self::MuseMsp(session) => session.snapshot().await,
            Self::Codex(session) => session.snapshot().await,
            Self::Claude(session) => session.snapshot().await,
            Self::AntigravityServer(session) => session.snapshot().await,
        }
    }

    async fn native_skills(&self) -> Result<Vec<crate::skills::ResolvedSkill>, String> {
        match self {
            Self::Codex(s) => s.skills().await,
            Self::Claude(s) => s.skills().await,
            Self::Acp(s) => s.skills().await,
            Self::MuseMsp(s) => s.skills().await,
            Self::AntigravityServer(s) => s.skills().await,
        }
    }

    pub async fn skills(&self) -> Result<synchord_protocol::SessionSkills, String> {
        Ok(synchord_protocol::SessionSkills {
            session_id: self.snapshot().await.session_id,
            entries: self
                .native_skills()
                .await?
                .into_iter()
                .map(|s| s.entry)
                .collect(),
            supports_steering: matches!(self, Self::Codex(_) | Self::MuseMsp(_)),
        })
    }

    pub async fn resolve_skill(
        &self,
        reference: Option<synchord_protocol::SkillReference>,
    ) -> Result<Option<crate::skills::ResolvedSkill>, String> {
        let Some(reference) = reference else {
            return Ok(None);
        };
        let session_id = self.snapshot().await.session_id;
        if reference.session_id != session_id {
            return Err("The selected skill belongs to another conversation.".into());
        }
        crate::skills::resolve(&session_id, &reference, self.native_skills().await?).map(Some)
    }

    pub async fn start_turn(
        &self,
        turn: crate::attachments::PreparedTurn,
    ) -> Result<TurnId, String> {
        if turn.allow_commands
            && turn.skill.is_none()
            && let Some(command) = user_shell_command(&turn.prompt)
        {
            if !turn.attachments.is_empty() {
                return Err("A shell command takes no attachments.".into());
            }
            if matches!(
                self,
                Self::Acp(_) | Self::Claude(_) | Self::AntigravityServer(_)
            ) {
                crate::composer_shell::validate_command(command)?;
            }
        }
        let mut turn = self.deliver_files(turn).await?;
        if !turn.mentions.is_empty() && !matches!(self, Self::AntigravityServer(_)) {
            return Err(
                "Structured @ context mentions are currently supported only for Antigravity server sessions."
                    .into(),
            );
        }
        if turn.allow_commands
            && turn.skill.is_none()
            && let Some(refusal) = command_refusal(
                &turn.prompt,
                &self.snapshot().await.commands,
                PromptRoute::Start,
            )
        {
            return Err(refusal);
        }
        match self {
            Self::Acp(session) => session.start_turn(turn).await,
            // MSP takes images as `image` input parts, and Claude Code's
            // stream-json input as image content blocks.
            Self::MuseMsp(session) => session.start_turn(turn.into_native()).await,
            // App-server takes images as input items; the adapter refuses them
            // for a model whose catalog lists no image modality.
            Self::Codex(session) => session.start_turn(turn.into_native()).await,
            Self::Claude(session) => session.start_turn(turn.into_native()).await,
            Self::AntigravityServer(session) => {
                let mentions = std::mem::take(&mut turn.mentions);
                session
                    .start_turn_with_mentions(turn.into_native(), mentions)
                    .await
            }
        }
    }

    /// Ready a turn's PDF and Office files for this Agent: every start
    /// path -- the person's, the queue's, a schedule's, a team's -- comes
    /// through here, so none sends a file another way.
    async fn deliver_files(
        &self,
        mut turn: crate::attachments::PreparedTurn,
    ) -> Result<crate::attachments::PreparedTurn, String> {
        if !turn.has_files() {
            return Ok(turn);
        }
        let native = self.snapshot().await.file_input_media_types;
        let agent = self.agent().name;
        tokio::task::spawn_blocking(move || turn.deliver_files(&native, &agent).map(|()| turn))
            .await
            .map_err(|error| format!("Synchord could not read the attached files: {error}"))?
    }

    /// Branch the native conversation and return the new native identity.
    /// The caller owns the Synchord side: the copied transcript and the new
    /// durable conversation.
    pub async fn fork(&self, cut: ForkCut<'_>) -> Result<NativeFork, String> {
        let branched = |native_session_id: String| NativeFork {
            native_session_id,
            pending: None,
            state: None,
        };
        match self {
            Self::Codex(session) => session.fork(cut).await.map(branched),
            Self::MuseMsp(session) => session.fork(cut).await.map(branched),
            Self::Acp(session) if session.agent().id == AgentKind::Grok => {
                session.fork(cut).await.map(branched)
            }
            Self::Claude(session) => session.fork(cut).await,
            Self::AntigravityServer(session) => session.fork(cut).await,
            _ => Err(format!(
                "{} conversations cannot be forked in Synchord yet.",
                self.agent().name
            )),
        }
    }

    pub async fn cancel_turn(&self, turn_id: &TurnId) -> Result<bool, String> {
        match self {
            Self::Acp(session) => session
                .cancel_turn(turn_id)
                .await
                .map_err(|error| error.to_string()),
            Self::MuseMsp(session) => Ok(session.cancel_turn(turn_id).await),
            Self::Codex(session) => session.cancel_turn(turn_id).await,
            Self::Claude(session) => session.cancel_turn(turn_id).await,
            Self::AntigravityServer(session) => session.cancel_turn(turn_id).await,
        }
    }

    pub async fn steer_turn(
        &self,
        turn_id: &TurnId,
        mut prepared: crate::attachments::PreparedTurn,
    ) -> Result<bool, String> {
        if !prepared.mentions.is_empty() && !matches!(self, Self::AntigravityServer(_)) {
            return Err(
                "Structured @ context mentions are currently supported only for Antigravity server sessions."
                    .into(),
            );
        }
        if prepared.skill.is_some() && !matches!(self, Self::Codex(_) | Self::MuseMsp(_)) {
            return Err(
                "This transport does not report skill steering. Queue the skill for the next turn."
                    .into(),
            );
        }
        if prepared.skill.is_none()
            && let Some(refusal) = command_refusal(
                &prepared.prompt,
                &self.snapshot().await.commands,
                PromptRoute::Steer,
            )
        {
            return Err(refusal);
        }
        if prepared.has_images()
            && (matches!(self, Self::Acp(_)) || !self.snapshot().await.accepts_image_prompts)
        {
            return Err("This transport does not accept pictures while steering. Queue the message for the next turn.".into());
        }
        if prepared.has_files() {
            return Err(
                "Files go with a new message, not into a running turn. Queue the message for the next turn."
                    .into(),
            );
        }
        let mentions = std::mem::take(&mut prepared.mentions);
        let turn = prepared.into_native();
        match self {
            Self::Codex(session) => session.steer_turn(turn_id, turn).await,
            Self::Acp(session) => session.steer_turn(turn_id, turn).await,
            // MSP defines `turn/steer` in its method table, so a Muse session
            // on this transport always has it -- there is no capability to
            // advertise and none to check.
            Self::MuseMsp(session) => session.steer_turn(turn_id, turn).await,
            // The native Claude route writes the follow-up into the running
            // generation itself; it does not need the ACP wrapper to do it.
            Self::Claude(session) => session.steer_turn(turn_id, turn).await,
            Self::AntigravityServer(session) => {
                session
                    .steer_turn_with_mentions(turn_id, turn, mentions)
                    .await
            }
        }
    }

    pub async fn background_tool(
        &self,
        tool_call_id: &synchord_protocol::ToolCallId,
    ) -> Result<bool, String> {
        match self {
            Self::Claude(session) => session.background_tool(tool_call_id).await,
            Self::MuseMsp(session) => session.background_tool(tool_call_id).await,
            Self::Acp(session) => session.background_tool(tool_call_id).await,
            _ => Err("This transport does not support backgrounding a tool".to_owned()),
        }
    }

    /// Allow one more attempt at an action an automatic reviewer denied.
    /// Only Codex reviews actions in the person's place.
    pub async fn allow_denied_action(
        &self,
        tool_call_id: &synchord_protocol::ToolCallId,
    ) -> Result<(), String> {
        match self {
            Self::Codex(session) => session.allow_denied_action(tool_call_id).await,
            _ => Err(
                "This Agent has no automatic reviewer whose denial could be allowed.".to_owned(),
            ),
        }
    }

    /// A page of a tool's whole output, where the Agent keeps more than the
    /// tool's row shows: Muse Code's stored outputs and native output stores.
    pub async fn read_tool_output(
        &self,
        tool_call_id: &synchord_protocol::ToolCallId,
        offset: u64,
    ) -> Result<synchord_protocol::ToolOutputPage, String> {
        match self {
            Self::MuseMsp(session) => session.read_tool_output(tool_call_id, offset).await,
            Self::Codex(session) => session.read_tool_output(tool_call_id, offset),
            Self::Claude(session) => session.read_tool_output(tool_call_id, offset),
            _ => Err("This Agent keeps no more of a tool's output than its row shows.".to_owned()),
        }
    }

    pub async fn quota(&self, refresh: bool) -> Option<synchord_protocol::SessionQuota> {
        match self {
            Self::Claude(session) => Some(session.quota(refresh).await),
            Self::MuseMsp(session) => Some(session.quota(refresh).await),
            Self::AntigravityServer(session) => Some(session.quota(refresh).await),
            _ => None,
        }
    }

    /// The prompt that stops a workflow run of this conversation, when the
    /// Agent stops one with a prompt (Grok Build's `/workflow stop`).
    pub async fn workflow_stop_prompt(&self, task_id: &str) -> Option<String> {
        match self {
            Self::Acp(session) => session.workflow_stop_prompt(task_id).await,
            _ => None,
        }
    }

    pub async fn stop_task(&self, task_id: &str) -> Result<bool, String> {
        match self {
            Self::Claude(session) => session.stop_task(task_id).await,
            Self::Codex(session) => session.stop_task(task_id).await,
            Self::Acp(session) => session.stop_task(task_id).await,
            Self::MuseMsp(session) => session.stop_task(task_id).await,
            Self::AntigravityServer(session) => session.stop_task(task_id).await,
        }
    }

    /// The person's own words for a task that takes them
    /// (`SessionTask::accepts_messages`).
    pub async fn message_task(&self, task_id: &str, prompt: &str) -> Result<bool, String> {
        match self {
            Self::AntigravityServer(session) => session.message_task(task_id, prompt).await,
            Self::MuseMsp(session) => session.message_task(task_id, prompt).await,
            Self::Acp(session) => session.message_task(task_id, prompt).await,
            _ => Err("This Agent's tasks take no messages".to_owned()),
        }
    }

    /// Hold a running workflow where the Agent allows one (`task.pause`):
    /// a Muse workflow, held by `workflow/pause`. `false`: nothing runs as
    /// `task_id` that this Agent can hold.
    pub async fn pause_task(&self, task_id: &str) -> Result<bool, String> {
        match self {
            Self::MuseMsp(session) => session.pause_task(task_id).await,
            _ => Ok(false),
        }
    }

    /// Restart a running workflow's live child where the Agent allows one
    /// (`task.retry`): a Muse workflow, by `workflow/childControl` retry.
    /// `false`: nothing live is `task_id` that this Agent can retry.
    pub async fn retry_task(&self, task_id: &str) -> Result<bool, String> {
        match self {
            Self::MuseMsp(session) => session.retry_task(task_id).await,
            _ => Ok(false),
        }
    }

    /// Close a task for good where the Agent allows it (`task.close`):
    /// a Muse subagent whose result is ready, owner-closed. `false`:
    /// nothing closable is `task_id`.
    pub async fn close_task(&self, task_id: &str) -> Result<bool, String> {
        match self {
            Self::MuseMsp(session) => session.close_task(task_id).await,
            _ => Ok(false),
        }
    }

    /// Resume a held workflow where the Agent allows one (`task.resume`):
    /// a Muse workflow, by `workflow/resume`, on hosts of 1.4.6 and
    /// newer. `false`: nothing held is `task_id` that this Agent can
    /// resume.
    pub async fn resume_task(&self, task_id: &str) -> Result<bool, String> {
        match self {
            Self::MuseMsp(session) => session.resume_task(task_id).await,
            _ => Ok(false),
        }
    }

    /// What a task has done so far, where the conversation itself can say:
    /// an Antigravity subagent's steps. `None` leaves the record to answer.
    pub async fn task_output(
        &self,
        task_id: &str,
    ) -> Option<Result<synchord_protocol::ToolText, String>> {
        match self {
            Self::AntigravityServer(session) => session.task_output(task_id).await,
            _ => None,
        }
    }

    pub async fn set_config_option(
        &self,
        config_id: String,
        value: SessionConfigValue,
    ) -> Result<Vec<SessionConfigOption>, Box<dyn std::error::Error + Send + Sync>> {
        match self {
            Self::Acp(session) => session.set_config_option(config_id, value).await,
            // MSP has `session/setModel` and `session/setApprovalMode`, but this
            Self::MuseMsp(session) => session.set_config_option(config_id, value).await,
            Self::Codex(session) => session.set_config_option(config_id, value).await,
            Self::Claude(session) => session.set_config_option(config_id, value).await,
            Self::AntigravityServer(session) => session.set_config_option(config_id, value).await,
        }
    }

    pub async fn close(&self) {
        match self {
            Self::Acp(session) => session.close().await,
            Self::MuseMsp(session) => session.close().await,
            Self::Codex(session) => session.close().await,
            Self::Claude(session) => session.close().await,
            Self::AntigravityServer(session) => session.close().await,
        }
    }

    /// Name the native conversation after the Synchord one, where the Agent
    /// keeps a name of its own. `false`: this Agent has none to set.
    pub async fn rename_native(&self, name: &str) -> Result<bool, String> {
        match self {
            Self::Codex(session) => session.rename_native(name).await.map(|()| true),
            Self::Claude(session) => session.rename_native(name).await.map(|()| true),
            Self::MuseMsp(session) => session.rename_native(name).await.map(|()| true),
            Self::Acp(session) if session.agent().id == AgentKind::Grok => {
                session.rename_native(name).await.map(|()| true)
            }
            _ => Ok(false),
        }
    }

    /// Delete the Grok conversation this process is holding.
    ///
    /// The method has to go on this connection. A second process, or
    /// `grok sessions delete`, removes the files, and the holder's next
    /// prompt writes the directory again (1.0.46).
    pub async fn delete_open_grok_history(&self) -> Result<(), String> {
        match self {
            Self::Acp(session) if session.agent().id == AgentKind::Grok => {
                session.delete_native().await
            }
            _ => Err("Deleting this Agent's CLI history is not available".into()),
        }
    }

    /// Restore the workspace's files to how they were before the message
    /// that began `turn_id`, from the Agent's file checkpoints: Claude Code's,
    /// and Grok Build's rewind points.
    pub async fn rewind_files(
        &self,
        turn_id: &TurnId,
        dry_run: bool,
    ) -> Result<synchord_protocol::RewindFilesResponse, String> {
        match self {
            Self::Claude(session) => session.rewind_files(turn_id, dry_run).await,
            Self::AntigravityServer(session) => session.rewind_files(turn_id, dry_run).await,
            Self::Acp(session) if session.agent().id == AgentKind::Grok => {
                session.rewind_grok_files(turn_id, dry_run).await
            }
            _ => Err("This Agent keeps no file checkpoints to restore.".to_owned()),
        }
    }

    /// Put the conversation back to before `turn_id`'s message, in place, as
    /// the Agent's own `/rewind` does: Claude Code's `rewind_conversation`,
    /// Grok Build's `conversation_only` rewind, Codex's `thread/revert`, or
    /// Antigravity's `RevertToCascadeStep` (optionally restoring files).
    /// Muse Code's begins a session of its own, which the conversation
    /// moves onto (`muse_rewind`).
    pub async fn rewind_conversation(
        &self,
        turn_id: &TurnId,
        restore_files: bool,
    ) -> Result<synchord_protocol::RewindConversationResponse, String> {
        if restore_files && !matches!(self, Self::AntigravityServer(_)) {
            return Err(
                "Restoring files together with rewinding the conversation is supported only by Antigravity; use session.rewindFiles for this Agent."
                    .into(),
            );
        }
        match self {
            Self::Claude(session) => session.rewind_conversation(turn_id).await,
            Self::Codex(session) => session.rewind_conversation(turn_id).await,
            Self::AntigravityServer(session) => {
                session.rewind_conversation(turn_id, restore_files).await
            }
            Self::Acp(session) if session.agent().id == AgentKind::Grok => {
                session.rewind_grok_conversation(turn_id).await
            }
            _ => Err("This Agent cannot rewind its conversation in place.".to_owned()),
        }
    }

    /// Set, pause, resume or clear the goal the Agent pursues on its own.
    /// Codex (its thread goal), Muse Code (its session goal), Grok Build
    /// (its `/goal`) and Antigravity (its `/goal`) keep one; every other Agent
    /// refuses.
    pub async fn set_goal(
        &self,
        action: synchord_protocol::SessionGoalAction,
    ) -> Result<Option<synchord_protocol::SessionGoal>, String> {
        match self {
            Self::Codex(session) => session.set_goal(action).await,
            Self::MuseMsp(session) => session.set_goal(action).await,
            Self::Acp(session) if session.agent().id == AgentKind::Grok => {
                session.set_grok_goal(action).await
            }
            Self::AntigravityServer(session) => session.set_goal(action).await,
            Self::Claude(session) => session.set_goal(action).await,
            _ => Err("This Agent keeps no goal it works toward on its own.".to_owned()),
        }
    }

    /// Whether a choice the process reads only at start changed since it
    /// started (Claude Code's fallback model), so the conversation starts its
    /// process again before the next message.
    pub async fn restarts_before_turn(&self) -> bool {
        match self {
            Self::Claude(session) => session.restarts_for_fallback().await,
            _ => false,
        }
    }

    /// The permission mode to restart the conversation's process with, when a
    /// change is one the process fixes when it starts. Only Muse's sandbox is
    /// such a live setting today.
    pub fn restart_mode(&self, config_id: &str, value: &SessionConfigValue) -> Option<String> {
        match (self, value) {
            (Self::MuseMsp(session), SessionConfigValue::String(mode))
                if session.needs_host_restart(config_id, mode) =>
            {
                Some(mode.clone())
            }
            _ => None,
        }
    }

    /// Whether the conversation loaded the team MCP server. A Codex thread
    /// keeps the tools it started with, which its team record says.
    pub fn leads_team(&self) -> bool {
        match self {
            Self::Claude(session) => session.leads_team(),
            Self::Acp(session) => session.leads_team(),
            Self::MuseMsp(session) => session.leads_team(),
            Self::AntigravityServer(session) => session.leads_team(),
            Self::Codex(_) => true,
        }
    }

    /// The Codex thread this process started with the team tool, if it did.
    pub fn team_tool_thread(&self) -> Option<String> {
        match self {
            Self::Codex(session) => session.team_tool_thread(),
            _ => None,
        }
    }

    /// Close, and wait until the native conversation can be resumed by a new
    /// process.
    pub async fn close_and_wait(&self) {
        match self {
            Self::MuseMsp(session) => session.close_and_wait().await,
            _ => self.close().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn image_input_capability_is_replaced_even_when_the_new_process_does_not_declare_it() {
        let mut identity = SessionIdentity {
            attached_to: None,
            session_id: SessionId::new(),
            workspace_root: WorkspaceRootId::new(),
            native_session_id: None,
            transport: SessionTransport::Acp,
            restored_snapshot: None,
            allow_replacement: false,
        };
        for declared in [Some(true), Some(false), None] {
            let snapshot = initial_session_snapshot(
                &identity,
                crate::test_paths::agent_path("workspace"),
                Vec::new(),
                Vec::new(),
                SessionCapabilities {
                    accepts_image_prompts: true,
                    image_input_supported: declared,
                    ..Default::default()
                },
            );
            assert!(snapshot.accepts_image_prompts);
            assert_eq!(snapshot.image_input_supported, declared);
            assert_eq!(snapshot.session_id, identity.session_id);
            identity.restored_snapshot = Some(snapshot);
        }
    }

    /// The turns an in-place rewind took out are no turns the Agent holds;
    /// those begun after it are.
    #[test]
    fn a_rewind_takes_its_turns_out_of_the_held_ones() {
        let session = SessionId::new();
        let turns: Vec<TurnId> = (0..5).map(|_| TurnId::new()).collect();
        let event =
            |turn: Option<&TurnId>, event: SessionEventKind| synchord_protocol::SessionEvent {
                session_id: session.clone(),
                seq: 0,
                turn_id: turn.cloned(),
                event,
            };
        let started = |at: usize, origin: Option<synchord_protocol::TurnOrigin>| {
            event(
                Some(&turns[at]),
                SessionEventKind::TurnStarted {
                    prompt: format!("message {at}"),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    skill: None,
                    origin,
                },
            )
        };
        let completed = |at: usize| {
            event(
                Some(&turns[at]),
                SessionEventKind::TurnCompleted {
                    status: synchord_protocol::TurnStatus::Completed,
                    stop_reason: "end_turn".to_owned(),
                },
            )
        };
        let held = held_turns(&[
            started(0, None),
            completed(0),
            started(1, None),
            completed(1),
            started(2, None),
            completed(2),
            event(
                None,
                SessionEventKind::ConversationRewound {
                    to_before: turns[1].clone(),
                },
            ),
            started(3, None),
            completed(3),
            started(4, Some(synchord_protocol::TurnOrigin::Agent)),
        ]);
        let ids: Vec<&TurnId> = held.iter().map(|turn| &turn.id).collect();
        assert_eq!(ids, [&turns[0], &turns[3], &turns[4]]);
        assert_eq!(held[1].stop_reason.as_deref(), Some("end_turn"));
        assert!(!held[1].background && held[2].background);
        assert_eq!(held[2].stop_reason, None);
    }

    /// A turn whose completion is published is over, even while its adapter
    /// is still clearing it; a turn the snapshot shows running is not.
    #[test]
    fn a_turn_is_running_only_while_its_snapshot_says_so() {
        let mut snapshot = snapshot_saved_in("allowAll");
        let turn = TurnId::new();
        assert!(!turn_running(&snapshot, None));
        snapshot.turns.push(synchord_protocol::TurnSnapshot {
            turn_id: turn.clone(),
            status: synchord_protocol::TurnStatus::Running,
            model_for_turn: None,
            retracted: false,
        });
        assert!(turn_running(&snapshot, Some(&turn)));
        snapshot.turns[0].status = synchord_protocol::TurnStatus::Completed;
        assert!(!turn_running(&snapshot, Some(&turn)));
    }

    #[test]
    fn primary_and_companion_transports_are_explicit_and_other_products_stay_bounded() {
        assert!(resolve_transport(AgentKind::Antigravity, None).is_err());
        // Retired once native asking was accepted.
        assert!(
            resolve_transport(AgentKind::Antigravity, Some(SessionTransport::Acp))
                .unwrap_err()
                .contains("retired")
        );
        assert!(
            resolve_transport(AgentKind::Antigravity, Some(SessionTransport::Native))
                .unwrap_err()
                .contains("retired")
        );
        assert_eq!(
            resolve_transport(
                AgentKind::Antigravity,
                Some(SessionTransport::AntigravityServer)
            )
            .unwrap(),
            SessionTransport::AntigravityServer
        );
        assert_eq!(
            resolve_transport(AgentKind::Grok, None).unwrap(),
            SessionTransport::Acp
        );
        assert!(
            resolve_transport(AgentKind::Codex, Some(SessionTransport::Acp))
                .unwrap_err()
                .contains("retired")
        );
        assert_eq!(
            resolve_transport(AgentKind::Codex, Some(SessionTransport::Native)).unwrap(),
            SessionTransport::Native
        );
        assert!(resolve_transport(AgentKind::Codex, None).is_err());
        assert!(
            resolve_transport(AgentKind::Claude, Some(SessionTransport::Acp))
                .unwrap_err()
                .contains("retired")
        );
        assert_eq!(
            resolve_transport(AgentKind::Claude, Some(SessionTransport::Native)).unwrap(),
            SessionTransport::Native
        );
        assert!(resolve_transport(AgentKind::Claude, None).is_err());
    }

    /// A head is started on its Agent's primary route, which must be a
    /// route the service still serves.
    #[test]
    fn every_primary_transport_is_served() {
        for agent in [
            AgentKind::Codex,
            AgentKind::Claude,
            AgentKind::Grok,
            AgentKind::Muse,
            AgentKind::Antigravity,
        ] {
            let primary = primary_transport(agent);
            assert_eq!(resolve_transport(agent, Some(primary)), Ok(primary));
        }
    }

    #[test]
    fn a_recovery_offer_survives_being_turned_into_a_string() {
        // Every adapter returns Box<dyn Error> and one of them routes its
        // failure through a String channel, so the marker has to survive both.
        let boxed = replacement_offer("Codex", "01a03aee", "ACP session/load failed: -32603");
        let detail = replacement_offer_detail(&boxed.to_string())
            .expect("a boxed offer is still recognisable once stringified")
            .to_owned();
        assert!(detail.starts_with("Codex could not recover conversation 01a03aee"));
        assert!(detail.contains("-32603"));
        // The marker is machinery, not copy: it must not reach a reader.
        assert!(!detail.contains(REPLACEMENT_OFFER_MARKER));
    }

    /// Every adapter that can start a different Agent conversation than the
    /// one it was asked for, paired with the source that has to gate it.
    ///
    /// Pinned rather than globbed so adding an adapter is a decision someone
    /// makes, not a file that quietly joins the set. A mechanism every
    /// surface must join needs a check that fails when one does not — and this
    /// is the mechanism whose absence let five adapters replace a user's
    /// conversation without asking.
    const REPLACING_ADAPTERS: [(&str, &str); 4] = [
        ("acp_session.rs", include_str!("acp_session.rs")),
        (
            "antigravity_server/session.rs",
            include_str!("antigravity_server/session.rs"),
        ),
        ("claude_session.rs", include_str!("claude_session.rs")),
        ("codex_session.rs", include_str!("codex_session.rs")),
    ];

    #[test]
    fn no_adapter_can_replace_a_conversation_without_consulting_the_gate() {
        for (name, source) in REPLACING_ADAPTERS {
            assert!(
                source.contains("allow_replacement"),
                "{name} can start a fresh Agent conversation but never reads identity.allow_replacement, so it would substitute silently"
            );
            assert!(
                source.contains("replacement_offer"),
                "{name} gates replacement but has no way to offer the choice, so recovery failure would read as a plain error"
            );
        }
    }

    #[tokio::test]
    async fn clearing_a_failed_cancel_touches_only_the_turn_that_failed() {
        let requested = tokio::sync::Mutex::new(None);
        let first = TurnId::new();
        let second = TurnId::new();

        *requested.lock().await = Some(first.clone());
        clear_failed_cancel_request(&requested, &first).await;
        assert_eq!(
            *requested.lock().await,
            None,
            "the failed request stays recorded"
        );

        // A later turn's request must survive an older turn's rollback, or a
        // cancel the user did ask for would be dropped.
        *requested.lock().await = Some(second.clone());
        clear_failed_cancel_request(&requested, &first).await;
        assert_eq!(*requested.lock().await, Some(second));
    }

    #[test]
    fn only_prompts_a_route_can_carry_reach_the_adapter() {
        use synchord_protocol::{SessionCommand, SessionCommandAction};
        let command = |name: &str, aliases: &[&str], action| SessionCommand {
            name: name.to_owned(),
            description: String::new(),
            input_hint: None,
            aliases: aliases.iter().map(|alias| (*alias).to_owned()).collect(),
            action,
        };
        let commands = [
            command(
                "model",
                &["m"],
                SessionCommandAction::SetConfigOption {
                    config_id: "model".to_owned(),
                },
            ),
            command("compact", &[], SessionCommandAction::CompactSession),
            command(
                "clear",
                &["new"],
                SessionCommandAction::Unavailable {
                    reason: "use New conversation".to_owned(),
                },
            ),
            command("review", &[], SessionCommandAction::Prompt),
            command("fork", &[], SessionCommandAction::ForkSession),
            command("goal", &[], SessionCommandAction::ManageGoal),
            command("memories", &[], SessionCommandAction::ManageMemories),
            command(
                "agents",
                &["agent", "subagents"],
                SessionCommandAction::ShowSubagents,
            ),
        ];
        let refused = |prompt: &str, route| command_refusal(prompt, &commands, route);

        // Configuration never travels as a prompt, whatever the spelling.
        for route in [PromptRoute::Start, PromptRoute::Queue, PromptRoute::Steer] {
            assert!(refused("/model gpt-5", route).is_some(), "{route:?}");
            assert!(refused("/M gpt-5", route).is_some(), "{route:?}");
        }
        // Forking and the goal are operations of their own, never a prompt on
        // any route.
        for route in [PromptRoute::Start, PromptRoute::Queue, PromptRoute::Steer] {
            assert!(refused("/fork", route).is_some(), "{route:?}");
            assert!(refused("/goal Ship it", route).is_some(), "{route:?}");
            assert!(refused(" / MEMORIES reset", route).is_some(), "{route:?}");
            for name in ["/agents", "/agent", " / SUBAGENTS"] {
                assert!(refused(name, route).is_some(), "{name} {route:?}");
            }
        }
        // A command is its own turn: it starts or waits, but never steers.
        assert_eq!(refused("/compact", PromptRoute::Start), None);
        assert_eq!(refused("/review the diff", PromptRoute::Queue), None);
        assert!(refused("/compact", PromptRoute::Steer).is_some());
        assert!(refused("/review", PromptRoute::Steer).is_some());
        // An unavailable command keeps its adapter's visible refusal when sent,
        // and has no business waiting in a queue.
        assert_eq!(refused("/new", PromptRoute::Start), None);
        assert_eq!(
            refused("/clear", PromptRoute::Queue).as_deref(),
            Some("use New conversation")
        );
        // Prose and names the conversation does not report pass through: the
        // adapter decides, and the desktop refuses unknown commands itself.
        for prompt in ["please /compact", "/tmp is full", "compact", ""] {
            for route in [PromptRoute::Start, PromptRoute::Queue, PromptRoute::Steer] {
                assert_eq!(refused(prompt, route), None, "{prompt:?} {route:?}");
            }
        }
    }

    #[test]
    fn a_slash_command_is_the_first_word_after_a_leading_slash() {
        assert_eq!(slash_command_name("/plan"), Some("plan"));
        assert_eq!(slash_command_name("  /plan the work  "), Some("plan"));
        assert_eq!(slash_command_name("/plan\tthe work"), Some("plan"));
        // Prose containing a slash is not a command, or every path in a prompt
        // would become one.
        assert_eq!(slash_command_name("see src/main.rs"), None);
        assert_eq!(slash_command_name("plan"), None);
        assert_eq!(slash_command_name(""), None);
        assert_eq!(slash_command_name("   "), None);
        // A slash with nothing after it names nothing.
        assert_eq!(slash_command_name("/"), None);
        assert_eq!(slash_command_name("/   "), None);
        // Lenient on purpose, and only in the safe direction: this decides
        // whether a prompt is refused, so reading "/ quota" as /quota refuses a
        // command the transport cannot answer rather than sending it.
        assert_eq!(slash_command_name("/ plan"), Some("plan"));
    }

    #[test]
    fn no_adapter_keeps_its_own_copy_of_the_command_parser() {
        for (name, source) in [
            ("acp_session.rs", include_str!("acp_session.rs")),
            ("claude_session.rs", include_str!("claude_session.rs")),
            ("codex_session.rs", include_str!("codex_session.rs")),
        ] {
            assert!(
                !source.contains("fn slash_command_name("),
                "{name} defines slash_command_name again; four copies agreeing by accident is what this replaced"
            );
            assert!(
                source.contains("slash_command_name("),
                "{name} no longer parses slash commands at all"
            );
        }
    }

    #[tokio::test]
    async fn cancelling_answers_every_permission_the_agent_is_waiting_on() {
        let pending: PendingPermissions = Arc::new(tokio::sync::Mutex::new(HashMap::new()));
        let mut receivers = Vec::new();
        for _ in 0..3 {
            let (sender, receiver) = oneshot::channel();
            pending.lock().await.insert(ApprovalId::new(), sender);
            receivers.push(receiver);
        }

        assert_eq!(cancel_pending_permissions(&pending).await, 3);
        for receiver in receivers {
            // Bounded, so an implementation that keeps the sender alive fails
            // here instead of hanging the suite. Removing the signal was
            // verified to time out this assertion rather than pass it.
            let signalled = tokio::time::timeout(Duration::from_secs(5), receiver).await;
            assert!(
                matches!(signalled, Ok(Ok(()))),
                "a pending permission was left waiting: {signalled:?}"
            );
        }
        assert!(
            pending.lock().await.is_empty(),
            "a signalled permission stays in the map and would be signalled twice"
        );

        // Nothing pending is not an error, and it is distinguishable from a map
        // that was never populated.
        assert_eq!(cancel_pending_permissions(&pending).await, 0);
    }

    #[test]
    fn a_cancelled_turn_does_not_leave_the_agent_waiting_for_an_answer() {
        // The pinned schema states this as a client obligation, not an Agent
        // one: a client that sends `session/cancel` MUST answer every pending
        // `session/request_permission` with `Cancelled`. Synchord answered none
        // of them, so the Agent kept waiting and the user was left holding a
        // dialog for a turn they had already stopped.
        for (name, source) in [
            ("acp_session.rs", include_str!("acp_session.rs")),
            ("codex_session.rs", include_str!("codex_session.rs")),
        ] {
            let body = cancel_turn_body(name, source);
            assert!(
                body.contains("cancel_pending_permissions"),
                "{name} cancels the turn but leaves the Agent waiting on any permission it had asked for"
            );
            assert!(
                source.contains("approval.dismiss"),
                "{name} abandons the Desktop dialog for a cancelled approval instead of dismissing it"
            );
        }
    }

    /// Every approval a user sees says what it is for.
    ///
    /// The approval dialog is the product's safety boundary, and for its whole
    /// life it carried one `title`: Codex's patch approvals were the constant
    /// "Apply file changes", which names no file. `ApprovalRequest::detail`
    /// closes that, and this keeps it closed -- an adapter that sends an
    /// approval without filling in a detail has quietly reopened it.
    ///
    /// Muse is named as absent rather than omitted: its `approval/requested`
    /// payload has not been read against an exported MSP schema, and an
    /// invented argument list on a safety dialog is worse than an honest gap.
    #[test]
    fn an_approval_says_what_it_is_asking_to_do() {
        for (name, source) in [
            ("acp_session.rs", include_str!("acp_session.rs")),
            ("codex_session.rs", include_str!("codex_session.rs")),
            ("claude_session.rs", include_str!("claude_session.rs")),
        ] {
            assert!(
                source.contains("ApprovalRequest {"),
                "{name} no longer sends approvals; drop it from this list rather than leaving a guard that cannot fail"
            );
            assert!(
                source.contains("acp_tool_call_detail") || source.contains("approval_detail("),
                "{name} asks the user to allow a call without telling them what it does"
            );
        }
        let muse = include_str!("muse_msp_session.rs");
        assert!(
            muse.contains("detail: None"),
            "Muse either gained an approval detail -- add it above -- or dropped the note that says why it has none"
        );
    }

    #[test]
    fn claude_closes_the_same_loop_from_the_agents_side() {
        // Named so its absence from the list above is a decision. Claude Code
        // sends its own `control_cancel_request` for a permission it no longer
        // needs, and `cancel_control_request` turns that into the same
        // `approval.dismiss`; it was the only adapter of six that closed this
        // loop at all before the three above joined it.
        let claude = include_str!("claude_session.rs");
        assert!(claude.contains("control_cancel_request"));
        assert!(claude.contains("approval.dismiss"));
    }

    /// Per-session process adapters whose cancel request can fail. The shared
    /// Antigravity server's rollback is covered by its production RPC tests.
    const REQUESTING_CANCEL_ADAPTERS: [(&str, &str); 3] = [
        ("acp_session.rs", include_str!("acp_session.rs")),
        ("claude_session.rs", include_str!("claude_session.rs")),
        ("codex_session.rs", include_str!("codex_session.rs")),
    ];

    /// The body of one method, so a guard reads the window it means rather
    /// than the whole file. The lesson in the other direction: the first
    /// version of `every_adapter_claims_its_turn_slot_under_one_lock` globbed
    /// the file and failed on `set_config_option`, which checks `current_turn`
    /// for a different reason and is right to drop the guard immediately.
    fn method_body(name: &str, source: &str, signature: &str) -> String {
        let start = source
            .find(signature)
            .unwrap_or_else(|| panic!("{name} has no {signature}"));
        let rest = &source[start..];
        let end = rest
            .find("\n    }\n")
            .unwrap_or_else(|| panic!("{name}'s {signature} does not end"));
        rest[..end].to_owned()
    }

    fn cancel_turn_body(name: &str, source: &str) -> String {
        method_body(name, source, "pub async fn cancel_turn")
    }

    #[test]
    fn a_cancel_request_that_failed_does_not_stay_recorded() {
        // The flag is set before the Agent is asked, and the finish path treats
        // it as authoritative over the Agent's own stop reason. If the request
        // fails the turn keeps running, so a flag left set reports a turn that
        // completed normally as cancelled -- and journals that answer.
        for (name, source) in REQUESTING_CANCEL_ADAPTERS {
            let body = cancel_turn_body(name, source);
            assert!(
                body.contains("cancel_requested"),
                "{name} does not record the cancel it is about to request"
            );
            assert!(
                body.contains("clear_failed_cancel_request"),
                "{name} sets cancel_requested optimistically but never restores it when the request fails"
            );
        }
    }

    #[test]
    fn a_dead_process_ends_at_exited_in_every_adapter_that_owns_one() {
        // `apply_event` maps `TurnCompleted` to `Ready` and `AgentExited` to
        // `Exited`, so an adapter that finishes the turn *after* announcing the
        // exit reports `Ready` with no process behind it -- and
        // `runtime_is_reclaimable` only reclaims `Exited`, so that handle keeps
        // a live-session slot and goes on blocking same-Agent authentication
        // and managed-worktree removal for good.
        //
        // Antigravity native is the reason this exists: it emitted
        // `TurnCompleted` and no `AgentExited` at all whenever `agy` died
        // during a turn.
        for (name, source) in [
            ("acp_session.rs", include_str!("acp_session.rs")),
            ("claude_session.rs", include_str!("claude_session.rs")),
            ("codex_session.rs", include_str!("codex_session.rs")),
        ] {
            let exit = source
                .rfind("SessionEventKind::AgentExited")
                .unwrap_or_else(|| {
                    panic!("{name} owns a native process but never projects its exit")
                });
            let last_completion = source.rfind("SessionEventKind::TurnCompleted");
            if let Some(completion) = last_completion {
                assert!(
                    completion < exit,
                    "{name} finishes a turn after announcing the exit, so the runtime is reset to Ready"
                );
            }
        }
    }

    #[test]
    fn every_adapter_claims_its_turn_slot_under_one_lock() {
        // Four adapters test-and-set under a single acquisition; Claude and
        // Codex used to check at the top of `start_turn` and set later in
        // `begin_turn`, relying on `main.rs` holding `session_lifecycle` across
        // `start_turn` to close the window. Each adapter owns its own
        // invariant now.
        for (name, source) in [
            ("acp_session.rs", include_str!("acp_session.rs")),
            ("claude_session.rs", include_str!("claude_session.rs")),
            ("codex_session.rs", include_str!("codex_session.rs")),
        ] {
            // Claude and Codex claim the slot inside `begin_turn`; the other
            // four claim it inline in `start_turn`. Read both, and only those.
            let claiming = [
                method_body(name, source, "pub async fn start_turn"),
                source
                    .find("async fn begin_turn")
                    .map(|_| method_body(name, source, "async fn begin_turn"))
                    .unwrap_or_default(),
            ]
            .concat();
            let claim = "let mut current = self.current_turn.lock().await;";
            let scoped = "let mut current = self.state.current_turn.lock().await;";
            let start = claiming
                .find(claim)
                .or_else(|| claiming.find(scoped))
                .unwrap_or_else(|| panic!("{name} never claims current_turn under a held guard"));
            let window = &claiming[start..claiming.len().min(start + 400)];
            assert!(
                window.contains("if current.is_some()") && window.contains("*current = Some("),
                "{name} does not test and set its turn slot under one lock acquisition"
            );
            assert!(
                !claiming.contains("if self.current_turn.lock().await.is_some()"),
                "{name} checks the turn slot with a guard it drops before claiming it"
            );
        }
    }

    #[test]
    fn the_offer_keeps_the_wording_the_desktop_classifies_on() {
        // agentErrors.ts matches these two phrases to explain the failure when
        // it arrives somewhere without the choice dialog. The string is owned
        // here, so the coupling is asserted here.
        let message = replacement_offer_message("Codex", "01a03aee", "ACP session/load failed");
        assert!(message.contains("could not recover conversation"));
        assert!(message.contains("will not replace the Agent conversation"));
    }

    #[test]
    fn an_ordinary_failure_is_not_mistaken_for_a_recovery_offer() {
        // -32005 must mean exactly one thing, or the Desktop will offer to
        // replace a conversation over an unrelated launch failure.
        assert_eq!(
            replacement_offer_detail("Official Codex ACP wrapper is not installed"),
            None
        );
        assert_eq!(replacement_offer_detail("ACP session/new timed out"), None);
        // A marker anywhere but the front is not an offer either, so a nested
        // Agent message quoting one cannot promote itself.
        assert_eq!(
            replacement_offer_detail(&format!("agent said: {REPLACEMENT_OFFER_MARKER}nope")),
            None
        );
    }

    #[test]
    fn answered_by_synchord_matches_client_commands_shell_turns_and_legacy_context_errors() {
        let make = |prompt: &str, stop_reason: Option<&str>, background: bool| ForkTurn {
            id: TurnId::new(),
            prompt: prompt.to_owned(),
            skill: None,
            stop_reason: stop_reason.map(str::to_owned),
            background,
        };
        for reason in [
            "client_command",
            "client_command_failed",
            "unsupported_client_command",
            "synchord_user_shell",
            "shell_failed",
            "shell_approval_refused",
            "shell_cancelled",
        ] {
            assert!(make("! echo hi", Some(reason), false).answered_by_synchord());
        }
        assert!(make("/context", Some("protocol_error"), false).answered_by_synchord());
        assert!(make("  /CONTEXT ", Some("protocol_error"), false).answered_by_synchord());
        assert!(!make("hello", Some("protocol_error"), false).answered_by_synchord());
        assert!(!make("/context", Some("protocol_error"), true).answered_by_synchord());
        assert!(!make("! true", Some("end_turn"), false).answered_by_synchord());
        assert!(!make("/status", None, false).answered_by_synchord());
    }
}
