mod acp_session;
mod agent_auth;
mod agent_extensions;
mod agent_health;
mod agent_page;
mod agent_registry;
mod agent_settings;
mod agent_update;
mod antigravity_server;
mod atomic_file;
mod attachments;
mod browser_tools;
mod claude_builtin_tools;
mod claude_cli;
mod claude_edit_preview;
mod claude_entrypoint;
mod claude_import;
mod claude_insights;
mod claude_permissions;
mod claude_project_purge;
mod claude_session;
mod claude_settings;
mod codex_permissions;
mod codex_project_trust;
mod codex_session;
mod composer_shell;
mod conversation_directory;
mod conversation_export;
mod conversation_search;
mod conversation_titles;
mod desktop_mcp;
mod desktop_tools;
mod event_journal;
mod event_tap;
mod experimental_features;
mod feedback;
mod file_diffs;
mod file_input;
mod file_rewind;
mod folder_list;
mod followups;
mod fresh_start;
mod full_access;
mod git;
mod grok_feedback;
mod grok_mcp_auth;
mod grok_model_catalog;
mod grok_update;
#[cfg(test)]
mod history_migration_verification;
mod mcp_bridge;
mod memories;
mod memory_files;
mod model_catalog;
mod muse_allowance;
mod muse_catalog;
mod muse_cli;
mod muse_feedback;
mod muse_import;
mod muse_maintenance;
mod muse_memory;
mod muse_msp_goal;
pub mod muse_msp_history;
mod muse_msp_patches;
mod muse_msp_session;
mod muse_msp_subagents;
mod muse_msp_tasks;
mod muse_msp_text;
mod muse_msp_tools;
mod muse_msp_workflows;
mod muse_rewind;
mod muse_settings;
mod muse_title;
mod native_history;
mod native_reload;
mod notice_queue;
mod old_versions;
mod passive_sessions;
mod path_guard;
mod pending_fork;
mod persistence;
mod plans;
mod privacy;
mod process_tree;
mod project_details;
mod pull_requests;
mod queued_attachments;
mod queued_mentions;
mod read_marks;
mod relocation;
mod review;
mod rpc_budget;
mod runs;
mod saved_sides;
mod schedules;
mod service_identity;
mod session;
mod session_context;
mod session_deletion;
mod session_directories;
mod session_open;
mod session_settings;
mod session_snapshot;
mod session_start;
mod session_tool_restrictions;
mod settings_files;
mod setup_import;
mod shared_host;
mod shell_command;
mod side_conversation;
mod side_questions;
mod side_store;
mod sidebar;
mod skills;
#[cfg(test)]
mod state_crash_tests;
mod subagent_views;
mod subagents;
mod task_output;
mod team;
mod terminal;
#[cfg(test)]
mod test_paths;
mod tool_images;
mod tool_outputs;
mod tool_text;
mod turn_attribution;
mod turn_model;
mod turn_source;
mod usage_stats;
mod user_input;
mod windows_tools;
mod workspace;
mod workspace_branch;
mod worktree;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use persistence::DurableStore;
use session::{SessionHandle, SessionIdentity, SessionLaunchRequest, replacement_offer_detail};

/// The Agent could not recover the stored conversation. Synchord kept its own
/// transcript and is refusing to substitute a fresh Agent conversation until the
/// caller opts in with `allowReplacement`. Its own code, so the Desktop can
/// offer that choice without reading the message.
const SESSION_RECOVERY_REPLACEABLE: i32 = -32005;
use synchord_protocol::{
    AddProjectParams, AddProjectResponse, AgentPath, AgentdCapabilities, AgentdInitializeResponse,
    CancelTurnParams, CancelTurnResponse, CheckAgentsHealthParams, CheckAgentsHealthResponse,
    CloseSessionParams, CloseSessionResponse, CloseTerminalParams, CloseTerminalResponse,
    CloseWorkspaceTerminalsParams, CloseWorkspaceTerminalsResponse, CreateGitPullRequestParams,
    CreateManagedWorktreeParams, CreateSessionParams, CreateSessionResponse, DeleteSessionParams,
    DiscardGitHunkParams, EditQueuedPromptParams, EnqueuePromptParams, GetDurableStateParams,
    GetGitHistoryParams, GetGitRemoteStatusParams, GetGitStatusParams,
    GetTurnFileAttributionParams, GitHunkAction, GitMutationKind, INTERNAL_ERROR, INVALID_REQUEST,
    InspectWorkspacePathsParams, IntegrateManagedWorktreeParams, ListAgentsParams,
    ListAgentsResponse, ListManagedWorktreesParams, ListManagedWorktreesResponse,
    ListWorkspaceDirectoryParams, METHOD_NOT_FOUND, MoveQueuedPromptParams, MutateGitHunkParams,
    MutateGitParams, OpenSessionParams, OpenTerminalParams, OpenTerminalResponse, PingParams,
    PlanManagedWorktreeIntegrationParams, PromptQueueResponse, PushGitParams, QueueMove,
    ReadGitDiffParams, ReadSessionEventsParams, ReadSessionEventsResponse, ReadToolImageParams,
    ReadWorkspaceFileParams, ReadWorkspaceImageParams, RemoveManagedWorktreeParams,
    RemoveManagedWorktreeResponse, RemoveProjectParams, RemoveProjectResponse,
    ResizeTerminalParams, ResizeTerminalResponse, RpcClient, RpcInbound, RpcRequest,
    SearchWorkspaceFilesParams, SessionId, SetSessionConfigOptionParams,
    SetSessionConfigOptionResponse, SetupManagedWorktreeParams, ShutdownResponse, SnapshotParams,
    StartAgentAuthParams, StartAgentAuthResponse, StartNextQueuedPromptParams,
    StartNextQueuedPromptResponse, StartTurnParams, StartTurnResponse, SteerQueuedPromptParams,
    SteerTurnParams, SteerTurnResponse, SwitchWorkspaceBranchParams, TerminalId, TerminalOwner,
    UnqueuePromptParams, UpdateDurableSessionParams, UpdateUserSettingsParams,
    UpdateUserSettingsResponse, WriteTerminalParams, WriteTerminalResponse, connect_rpc,
};
use tokio::sync::Mutex;
use turn_source::TurnSource;

fn has_active_workspace_peer(
    target_id: &SessionId,
    target_path: &synchord_protocol::AgentPath,
    sessions: &[(SessionId, synchord_protocol::AgentPath, bool)],
) -> bool {
    sessions
        .iter()
        .any(|(session_id, workspace_path, has_running_turn)| {
            session_id != target_id
                && *has_running_turn
                && path_guard::same_checkout(target_path, workspace_path)
        })
}

fn runtime_is_live(runtime: &synchord_protocol::SessionRuntimeState) -> bool {
    !matches!(runtime, synchord_protocol::SessionRuntimeState::Exited)
}

async fn session_handles(state: &ServerState) -> Vec<(SessionId, SessionHandle)> {
    state
        .sessions
        .lock()
        .await
        .iter()
        .map(|(id, session)| (id.clone(), session.clone()))
        .collect()
}

async fn live_session_snapshots(
    state: &ServerState,
) -> Vec<(SessionId, synchord_protocol::SessionSnapshot)> {
    let mut result = Vec::new();
    for (id, session) in session_handles(state).await {
        let snapshot = session.snapshot().await;
        if runtime_is_live(&snapshot.runtime) {
            result.push((id, snapshot));
        }
    }
    result
}

/// A handle may only leave the registry once its native process is provably gone.
/// `ProtocolError` is *not* proof: adapters emit it for recoverable stream and
/// app-server diagnostics while the Agent process keeps running, so reclaiming
/// such a handle would orphan a live child that nothing can close afterwards.
fn runtime_is_reclaimable(runtime: &synchord_protocol::SessionRuntimeState) -> bool {
    matches!(runtime, synchord_protocol::SessionRuntimeState::Exited)
}

/// Removes handles whose native process has already exited. Adapter cleanup is
/// detached because ACP close handshakes can wait up to five seconds even after a
/// monitor has reaped the child; lifecycle admission must not wait for that stale
/// protocol timeout. Callers hold `session_lifecycle` so a concurrent reopen cannot
/// be removed. Sessions that merely reported a protocol error stay registered and
/// therefore remain closable through `session.close` and `agentd.shutdown`.
async fn prune_inactive_sessions(state: &ServerState) {
    let mut reclaimable = Vec::new();
    for (id, session) in session_handles(state).await {
        if runtime_is_reclaimable(&session.snapshot().await.runtime) {
            reclaimable.push(id);
        }
    }
    for id in reclaimable {
        let removed = state.sessions.lock().await.remove(&id);
        conversation_titles::stop(&id);
        if let Some(session) = removed {
            tokio::spawn(async move { session.close().await });
        }
    }
}

struct ServerState {
    service: synchord_protocol::ServiceIdentity,
    service_scope_available: bool,
    /// The desktop at the other end of stdio, for work the service does on
    /// its own, such as a team's heads.
    desktop: RpcClient,
    /// What the desktop said it can host, when it connected.
    browser_tools: std::sync::atomic::AtomicBool,
    windows_tools: std::sync::atomic::AtomicBool,
    sessions: Mutex<HashMap<SessionId, SessionHandle>>,
    /// Every lead's team, kept beside the durable store.
    teams: team::Teams,
    /// Every cross-Agent review, kept beside the durable store.
    reviews: review::Reviews,
    runs: runs::Runs,
    feedback: Mutex<()>,
    schedules: schedules::Schedules,
    /// Turn starts in flight per conversation; see `TurnStarting`.
    turn_starts: std::sync::Mutex<HashMap<SessionId, usize>>,
    session_lifecycle: Mutex<()>,
    /// The conversation the desktop shows: it keeps its process.
    focused: std::sync::Mutex<Option<SessionId>>,
    /// Since when each live conversation has been idle out of view.
    idle_since: std::sync::Mutex<HashMap<SessionId, std::time::Instant>>,
    history_access: tokio::sync::Semaphore,
    native_history_locations: std::sync::Mutex<Vec<synchord_protocol::NativeHistoryLocation>>,
    passive_sessions: passive_sessions::Cache,
    launching: Mutex<HashMap<SessionId, synchord_protocol::AgentKind>>,
    grok_updater: grok_update::GrokUpdater,
    agent_updater: agent_update::AgentUpdater,
    worktree_mutation: Mutex<()>,
    git_mutation: Mutex<()>,
    terminal_lifecycle: Mutex<()>,
    terminals: Mutex<HashMap<TerminalId, ManagedTerminal>>,
    auth_terminals: Mutex<HashMap<TerminalId, synchord_protocol::AgentKind>>,
    durable_store: Mutex<DurableStore>,
}

impl ServerState {
    /// The desktop tools a conversation starting now is offered.
    fn desktop_tools(&self) -> desktop_tools::DesktopTools {
        use std::sync::atomic::Ordering::Relaxed;
        desktop_tools::DesktopTools {
            browser: self.browser_tools.load(Relaxed),
            windows: self.windows_tools.load(Relaxed),
        }
    }
}

/// Caller holds both admission locks until the update is marked Installing.
async fn agent_update_blocker(
    state: &ServerState,
    kind: synchord_protocol::AgentKind,
) -> Option<synchord_protocol::AgentUpdateIssue> {
    use synchord_protocol::AgentUpdateIssue;
    if state
        .launching
        .lock()
        .await
        .values()
        .any(|agent| *agent == kind)
    {
        return Some(AgentUpdateIssue::BusySessions);
    }
    for (_, session) in session_handles(state).await {
        if session.agent().id == kind && runtime_is_live(&session.snapshot().await.runtime) {
            return Some(AgentUpdateIssue::BusySessions);
        }
    }
    if state
        .auth_terminals
        .lock()
        .await
        .values()
        .any(|agent| *agent == kind)
    {
        return Some(AgentUpdateIssue::BusyAuth);
    }
    None
}

const DEFAULT_SESSION_LAUNCH_TIMEOUT: Duration = Duration::from_secs(45);
const SESSION_LAUNCH_TIMEOUT_ENV: &str = "SYNCHORD_SESSION_LAUNCH_TIMEOUT_MS";

fn session_launch_timeout() -> Duration {
    parse_session_launch_timeout(std::env::var(SESSION_LAUNCH_TIMEOUT_ENV).ok().as_deref())
}

fn parse_session_launch_timeout(raw: Option<&str>) -> Duration {
    raw.and_then(|value| value.parse().ok())
        .filter(|ms: &u64| (200..=120_000).contains(ms))
        .map(Duration::from_millis)
        .unwrap_or(DEFAULT_SESSION_LAUNCH_TIMEOUT)
}

/// A conversation that is being opened is not deleted until it is open.
const OPENING_REFUSAL: &str = "This conversation is opening; delete it once it has opened";

async fn reserve_session_launch(
    state: &ServerState,
    session_id: SessionId,
    agent: synchord_protocol::AgentKind,
) -> Result<(), (i32, String)> {
    if (agent == synchord_protocol::AgentKind::Grok && state.grok_updater.installing().await)
        || state.agent_updater.installing(agent).await
    {
        return Err((
            -32017,
            "This Agent is updating; wait for verification before opening a session".to_owned(),
        ));
    }
    if let Some(reason) =
        team::launch_refusal(state, &session_id).or_else(|| state.runs.launch_refusal(&session_id))
    {
        return Err((-32002, reason));
    }
    let mut launching = state.launching.lock().await;
    if launching.contains_key(&session_id) {
        return Err((INTERNAL_ERROR, "this session is already opening".to_owned()));
    }
    launching.insert(session_id, agent);
    Ok(())
}

async fn release_session_launch(state: &ServerState, session_id: &SessionId) {
    state.launching.lock().await.remove(session_id);
}

async fn launch_session_bounded(request: SessionLaunchRequest) -> Result<SessionHandle, String> {
    let id = request.identity.session_id.clone();
    match tokio::time::timeout(session_launch_timeout(), SessionHandle::launch(request)).await {
        Ok(Ok(session)) => {
            native_reload::opened(&id, &session).await;
            Ok(session)
        }
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => {
            let timeout = session_launch_timeout();
            let waited = if timeout.as_secs() == 0 {
                format!("{}ms", timeout.as_millis())
            } else {
                format!("{}s", timeout.as_secs())
            };
            Err(format!(
                "opening the Agent session timed out after {waited}; the native process was stopped so other work can continue"
            ))
        }
    }
}

const MAX_SERVICE_TERMINALS: usize = 16;
const MAX_SESSION_TERMINALS: usize = 4;

/// Four per owner, sixteen per service. The per-owner half counts whichever
/// owner is asking -- a session or a workspace -- so a workspace terminal
/// cannot be used to walk around the session limit.
fn terminal_capacity_available(total: usize, for_owner: usize) -> bool {
    total < MAX_SERVICE_TERMINALS && for_owner < MAX_SESSION_TERMINALS
}

#[derive(Clone)]
struct ManagedTerminal {
    terminal: terminal::WorkspaceTerminal,
    /// `None` for the Agent-authentication terminal, which belongs to neither a
    /// session nor a workspace and is tracked separately in `auth_terminals`.
    owner: Option<TerminalOwner>,
}

async fn prune_inactive_terminals(state: &ServerState) {
    let inactive = state
        .terminals
        .lock()
        .await
        .iter()
        .filter_map(|(id, entry)| (!entry.terminal.is_active()).then_some(id.clone()))
        .collect::<Vec<_>>();
    if inactive.is_empty() {
        return;
    }
    let mut terminals = state.terminals.lock().await;
    let mut auth = state.auth_terminals.lock().await;
    for id in inactive {
        terminals.remove(&id);
        auth.remove(&id);
    }
}

/// Close every terminal a workspace owns. Leaving the workspace is a workspace
/// terminal's end, the way a session closing is a session terminal's.
/// A removed or archived Synchord worktree's project record, when nothing
/// needs it any more (`DurableStore::forget_unused_folder`).
async fn forget_worktree_project(state: &ServerState, folder: &AgentPath) {
    if let Err(error) = state
        .durable_store
        .lock()
        .await
        .forget_unused_folder(folder)
    {
        eprintln!("could not forget a removed worktree's project: {error}");
    }
}

async fn close_workspace_terminals(state: &ServerState, workspace_path: &AgentPath) -> usize {
    let _lifecycle = state.terminal_lifecycle.lock().await;
    let ids = state
        .terminals
        .lock()
        .await
        .iter()
        .filter_map(|(id, entry)| {
            matches!(&entry.owner, Some(TerminalOwner::Workspace { workspace_path: owned }) if path_guard::contains_workspace(workspace_path, owned))
                .then_some(id.clone())
        })
        .collect::<Vec<_>>();
    let closed = ids.len();
    for id in ids {
        let entry = state.terminals.lock().await.remove(&id);
        if let Some(entry) = entry {
            let _ = entry.terminal.close().await;
        }
    }
    closed
}

async fn close_session_terminals(state: &ServerState, session_id: &SessionId) {
    let _lifecycle = state.terminal_lifecycle.lock().await;
    close_session_terminals_locked(state, session_id).await;
}

/// Caller holds terminal_lifecycle.
async fn close_session_terminals_locked(state: &ServerState, session_id: &SessionId) {
    let ids = state
        .terminals
        .lock()
        .await
        .iter()
        .filter_map(|(id, entry)| {
            matches!(&entry.owner, Some(TerminalOwner::Session { session_id: owned }) if owned == session_id)
                .then_some(id.clone())
        })
        .collect::<Vec<_>>();
    for id in ids {
        if let Some(entry) = state.terminals.lock().await.remove(&id) {
            let _ = entry.terminal.close().await;
        }
    }
}

fn agentd_version_line() -> String {
    format!(
        "agentd {} protocol {}",
        env!("CARGO_PKG_VERSION"),
        synchord_protocol::PROTOCOL_VERSION
    )
}

fn is_version_flag(args: &[std::ffi::OsString]) -> bool {
    args.len() == 1 && (args[0] == "--version" || args[0] == "-V")
}

/// Each worker thread's stack. The request dispatcher's future is large in a
/// debug build, which keeps a stack slot for every arm's temporaries, and
/// tokio's default 2 MiB ran out under review requests once two more arms
/// were added.
const WORKER_STACK_BYTES: usize = 8 * 1024 * 1024;

fn main() {
    #[cfg(windows)]
    {
        if std::env::args_os().nth(1).as_deref()
            == Some(std::ffi::OsStr::new("--windows-pty-child"))
        {
            let result = terminal::run_windows_pty_child();
            match result {
                Ok(code) => std::process::exit(code),
                Err(error) => {
                    eprintln!("terminal child: {error}");
                    std::process::exit(1);
                }
            }
        }
        if let Err(error) = synchord_platform::contain_service() {
            eprintln!("agentd process containment: {error}");
            std::process::exit(1);
        }
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(WORKER_STACK_BYTES)
        .build()
        .expect("agentd's runtime starts");
    runtime.block_on(run());
}

async fn run() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if is_version_flag(&args) {
        println!("{}", agentd_version_line());
        return;
    }
    if let [flag, rest @ ..] = args.as_slice()
        && flag == "--browser-mcp"
        && rest.len() <= 1
    {
        let channel = match rest.first() {
            Some(value) => match value.to_str() {
                Some(name) => Some(name),
                None => {
                    eprintln!("Synchord MCP: invalid channel name");
                    std::process::exit(1);
                }
            },
            None => None,
        };
        if let Err(error) = mcp_bridge::serve_stdio(channel).await {
            eprintln!("Synchord MCP: {error}");
            std::process::exit(1);
        }
        std::process::exit(0);
    }
    if let [action, port, ticket, mode @ ..] = args.as_slice()
        && action == "--antigravity-login-terminal"
        && (mode.is_empty() || mode == ["--paste-code"])
    {
        if let Err(error) = antigravity_server::terminal_helper(
            &port.to_string_lossy(),
            &ticket.to_string_lossy(),
            !mode.is_empty(),
        ) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    if args.as_slice() != ["--stdio"] {
        eprintln!("usage: agentd --stdio\n       agentd --version");
        std::process::exit(2);
    }

    if let Err(error) = serve_stdio().await {
        eprintln!("agentd fatal error: {error}");
        std::process::exit(1);
    }
    // Tokio's stdin uses a blocking read which cannot be cancelled reliably.
    // Exit after the final response has been flushed instead of waiting for it.
    std::process::exit(0);
}

async fn serve_stdio() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let durable_store = DurableStore::open_default()?;
    {
        let root = durable_store.root().to_path_buf();
        let waiting = session_settings::unrecorded(&durable_store);
        std::thread::spawn(move || session_settings::keep_unrecorded(&root, waiting));
    }
    let service = service_identity::start(
        durable_store
            .project_environment()
            .expect("default store owns its service identity"),
    );
    let service_scope_available = durable_store.exclusively_owned();
    usage_stats::initialize(durable_store.root());
    eprintln!(
        "agentd durable state: {} (schema v{})",
        durable_store.root().display(),
        durable_store.schema_version()
    );
    if let Some(warning) = durable_store.recovery_warning() {
        eprintln!("agentd durability warning: {warning}");
    }
    let (client, mut inbox) = connect_rpc(tokio::io::stdin(), tokio::io::stdout());
    client.bind_service_scope(service.scope.clone(), false)?;
    antigravity_server::browser::attach(client.clone());
    let teams = team::Teams::load(durable_store.root());
    let reviews = review::Reviews::load(durable_store.root());
    let runs = runs::Runs::load(durable_store.root());
    let schedules = schedules::Schedules::open(durable_store.root());
    let state = Arc::new(ServerState {
        service,
        service_scope_available,
        desktop: client.clone(),
        browser_tools: std::sync::atomic::AtomicBool::new(false),
        windows_tools: std::sync::atomic::AtomicBool::new(false),
        sessions: Mutex::new(HashMap::new()),
        teams,
        reviews,
        runs,
        feedback: Mutex::new(()),
        schedules,
        turn_starts: std::sync::Mutex::new(HashMap::new()),
        session_lifecycle: Mutex::new(()),
        focused: std::sync::Mutex::new(None),
        idle_since: std::sync::Mutex::new(HashMap::new()),
        history_access: tokio::sync::Semaphore::new(2),
        native_history_locations: std::sync::Mutex::new(Vec::new()),
        launching: Mutex::new(HashMap::new()),
        grok_updater: grok_update::GrokUpdater::new(),
        agent_updater: agent_update::AgentUpdater::new(),
        worktree_mutation: Mutex::new(()),
        git_mutation: Mutex::new(()),
        terminal_lifecycle: Mutex::new(()),
        terminals: Mutex::new(HashMap::new()),
        auth_terminals: Mutex::new(HashMap::new()),
        durable_store: Mutex::new(durable_store),
        passive_sessions: passive_sessions::Cache::default(),
    });
    // Before serving, so no head being started can be taken for a stray.
    team::sweep_worktrees(&state).await;
    schedules::start(&state).await;
    tokio::spawn(release_idle_sessions(Arc::downgrade(&state)));
    if let Some(requests) = fresh_start::requests() {
        tokio::spawn(start_afresh(Arc::downgrade(&state), requests));
    }
    // Versions an earlier update left in use go now, or once nothing uses
    // them any more.
    tokio::spawn(old_versions::keep_pruning(old_versions::home()));
    eprintln!("agentd ready on stdio");

    let mut requests = tokio::task::JoinSet::new();
    let mut closed = false;
    while let Some(inbound) = inbox.recv().await {
        match inbound {
            RpcInbound::Request(request) => {
                if let Err(error) = client.validate_service_scope(request.service_scope.as_ref()) {
                    client.respond_error_object(request.id, error).await?;
                    continue;
                }
                // Negotiate in wire order. The reader may already have queued
                // unscoped frames from the same flush; dispatch rechecks them.
                // Poll the large dispatcher on a worker (Windows debug stack).
                if request.method == "agentd.initialize" {
                    // Strict admission is sticky even if parameter validation
                    // or the expected-service check rejects this handshake.
                    if request
                        .params
                        .get("requireServiceScope")
                        .and_then(serde_json::Value::as_bool)
                        == Some(true)
                    {
                        client.bind_service_scope(state.service.scope.clone(), true)?;
                    }
                    let request_client = client.clone();
                    let request_state = Arc::clone(&state);
                    tokio::spawn(async move {
                        handle_request(&request_client, &request_state, request).await
                    })
                    .await??;
                    continue;
                }
                if request.method == "agentd.shutdown" {
                    let drain = async {
                        while let Some(result) = requests.join_next().await {
                            if let Err(error) = result {
                                eprintln!("agentd request task failed: {error}");
                            }
                        }
                    };
                    if tokio::time::timeout(std::time::Duration::from_secs(15), drain)
                        .await
                        .is_err()
                    {
                        eprintln!("agentd shutdown aborted request tasks that did not drain");
                        requests.abort_all();
                        while requests.join_next().await.is_some() {}
                    }
                    shutdown_service(&client, &state, request).await?;
                    closed = true;
                    break;
                } else {
                    let request_client = client.clone();
                    let request_state = Arc::clone(&state);
                    requests.spawn(async move {
                        if let Err(error) =
                            handle_request(&request_client, &request_state, request).await
                        {
                            eprintln!("agentd request failed: {error}");
                        }
                    });
                }
                while let Some(result) = requests.try_join_next() {
                    if let Err(error) = result {
                        eprintln!("agentd request task failed: {error}");
                    }
                }
            }
            RpcInbound::Notification(notification) => {
                eprintln!("ignoring unknown notification: {}", notification.method);
            }
            RpcInbound::ProtocolError(error) => {
                eprintln!("protocol error: {error}");
            }
        }
    }

    requests.shutdown().await;
    // The desktop went away without asking (its stdin closed): what it left
    // running is still this service's to stop before the process exits, or
    // the Agents' own children outlive everything that owned them.
    if !closed
        && tokio::time::timeout(CLOSE_TIMEOUT, close_resources(&state))
            .await
            .is_err()
    {
        eprintln!("agentd could not close every conversation in time");
    }
    eprintln!("agentd stdio connection closed");
    Ok(())
}

/// How long closing everything may take once the desktop is gone.
const CLOSE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Stops what the service runs: the updaters, the terminals and every open
/// conversation, whose Agents' process groups go with them. The same whether
/// the desktop asked (`agentd.shutdown`) or simply went away.
async fn close_resources(state: &ServerState) {
    schedules::shutdown(state).await;
    runs::shutdown(state).await;
    state.grok_updater.shutdown().await;
    state.agent_updater.shutdown().await;
    let terminals: Vec<_> = state
        .terminals
        .lock()
        .await
        .drain()
        .map(|(_, entry)| entry.terminal)
        .collect();
    for terminal in terminals {
        let _ = terminal.close().await;
    }
    let sessions: Vec<_> = state.sessions.lock().await.values().cloned().collect();
    for session in sessions {
        session.close().await;
    }
    antigravity_server::shutdown().await;
}

// Keep shutdown out of the general dispatcher: polling that large future on
// the main thread overflowed the native Windows debug stack. Ordinary requests
// run on worker tasks; shutdown still waits for them before closing resources.
async fn shutdown_service(
    client: &RpcClient,
    state: &ServerState,
    request: RpcRequest,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    close_resources(state).await;
    client
        .respond_success(
            request.id,
            serde_json::to_value(ShutdownResponse {
                shutting_down: true,
            })?,
        )
        .await?;
    Ok(())
}

/// Why a prompt cannot wait in this conversation's queue, judged against the
/// live conversation's own commands. A conversation that is not live has no
/// catalog to judge by; its drain is checked again when the turn starts.
async fn queued_command_refusal(
    state: &ServerState,
    session_id: &SessionId,
    prompt: &str,
) -> Option<String> {
    let live = state.sessions.lock().await.get(session_id).cloned()?;
    session::command_refusal(
        prompt,
        &live.snapshot().await.commands,
        session::PromptRoute::Queue,
    )
}

/// Reopen an idle conversation on the same native identity. A permission
/// change may require another host, while an MCP change is scoped to this
/// conversation. Commit the change under the lifecycle gate once the launch
/// is reserved, so a turn or second configuration cannot see it half applied.
async fn restart_session(
    state: &Arc<ServerState>,
    client: &RpcClient,
    session_id: &SessionId,
    lifecycle: tokio::sync::MutexGuard<'_, ()>,
    permission_mode: Option<String>,
    keep_model: bool,
    prepare: impl FnOnce() -> Result<(), (i32, String)>,
) -> Result<Vec<synchord_protocol::SessionConfigOption>, (i32, String)> {
    let Some(session) = state.sessions.lock().await.get(session_id).cloned() else {
        return Err((-32001, "session not found".to_owned()));
    };
    let snapshot = session.snapshot().await;
    if snapshot.runtime != synchord_protocol::SessionRuntimeState::Ready
        || snapshot
            .turns
            .iter()
            .any(|turn| turn.status == synchord_protocol::TurnStatus::Running)
    {
        return Err((
            -32002,
            "This change restarts the Agent's process; wait for the current turn to finish"
                .to_owned(),
        ));
    }
    let Some(stored) = state
        .durable_store
        .lock()
        .await
        .session(session_id)
        .cloned()
    else {
        return Err((-32004, "durable session not found".to_owned()));
    };
    let previous = snapshot
        .config_options
        .iter()
        .find(|option| option.id == "permission_mode")
        .and_then(|option| match &option.current_value {
            synchord_protocol::SessionConfigValue::String(mode) => Some(mode.clone()),
            _ => None,
        });
    let keeping_mode = permission_mode.is_none();
    let permission_mode = permission_mode.or_else(|| previous.clone()).ok_or((
        -32002,
        "This conversation reports no permission mode to restart with.".to_owned(),
    ))?;
    if stored.agent == synchord_protocol::AgentKind::Muse
        && permission_mode == "full-access"
        && session_tool_restrictions::read(
            state.durable_store.lock().await.root(),
            session_id,
            stored.agent,
        )
        .map_err(|error| (-32002, error))?
        .sandbox_network
        .is_some()
    {
        return Err((
            -32002,
            session_tool_restrictions::MUSE_SANDBOX_REQUIRED.into(),
        ));
    }
    reserve_session_launch(state, session_id.clone(), stored.agent).await?;
    if let Err(error) = prepare() {
        release_session_launch(state, session_id).await;
        return Err(error);
    }
    state.sessions.lock().await.remove(session_id);
    conversation_titles::stop(session_id);
    session.close_and_wait().await;
    // Closing can journal events of its own (Claude Code records its tasks as
    // no longer observed), so the new process continues from the snapshot as
    // it stands now, not from the one read before: that one would reuse their
    // sequence numbers.
    let snapshot = session.snapshot().await;
    drop(lifecycle);
    let (relaunched, outcome) = match relaunch_session(
        state,
        client,
        &stored,
        &snapshot,
        permission_mode,
        keep_model,
    )
    .await
    {
        Ok(session) => (Some(session), Ok(())),
        Err(error) => {
            let restored = match previous {
                Some(mode) => relaunch_session(state, client, &stored, &snapshot, mode, keep_model)
                    .await
                    .ok(),
                None => None,
            };
            let outcome = if restored.is_some() && keeping_mode {
                Ok(())
            } else if restored.is_some() {
                Err(format!(
                    "{error}; the conversation continues in its previous mode"
                ))
            } else {
                Err(format!("{error}. Reopen this conversation to continue."))
            };
            (restored, outcome)
        }
    };
    let _lifecycle = state.session_lifecycle.lock().await;
    release_session_launch(state, session_id).await;
    let options = match relaunched {
        Some(session) => {
            let options = session.snapshot().await.config_options;
            state
                .sessions
                .lock()
                .await
                .insert(session_id.clone(), session);
            conversation_titles::watch(state, session_id, snapshot.turns.is_empty());
            options
        }
        None => {
            let released = synchord_protocol::SessionReleasedNotification {
                session_id: session_id.clone(),
            };
            if let Ok(params) = serde_json::to_value(released) {
                let _ = client.notify("session.released", params).await;
            }
            Vec::new()
        }
    };
    outcome
        .map(|()| options)
        .map_err(|message| (-32002, message))
}

/// Change a mode that the Agent's process fixes at startup. If the new host
/// fails to open, the restart path tries to recover with the previous mode.
async fn restart_with_permission_mode(
    state: &Arc<ServerState>,
    client: &RpcClient,
    session_id: &SessionId,
    permission_mode: String,
    keep_model: bool,
) -> Result<Vec<synchord_protocol::SessionConfigOption>, (i32, String)> {
    let lifecycle = state.session_lifecycle.lock().await;
    restart_session(
        state,
        client,
        session_id,
        lifecycle,
        Some(permission_mode),
        keep_model,
        || Ok(()),
    )
    .await
}

/// Start a conversation's process again for its stored native conversation.
/// `keep_model` asks again for the model and effort it shows, as a restart the
/// user did not ask for should not change them.
async fn relaunch_session(
    state: &Arc<ServerState>,
    client: &RpcClient,
    stored: &persistence::StoredSessionIdentity,
    snapshot: &synchord_protocol::SessionSnapshot,
    permission_mode: String,
    keep_model: bool,
) -> Result<SessionHandle, String> {
    relaunch(
        state,
        client,
        stored,
        snapshot,
        Some(permission_mode),
        keep_model,
        RelaunchIdentity::Resume,
    )
    .await
}

#[derive(PartialEq, Eq)]
enum RelaunchIdentity {
    Resume,
    ResumeOrReplaceUnused,
    Fresh,
}

async fn relaunch(
    state: &Arc<ServerState>,
    client: &RpcClient,
    stored: &persistence::StoredSessionIdentity,
    snapshot: &synchord_protocol::SessionSnapshot,
    permission_mode: Option<String>,
    keep_model: bool,
    identity: RelaunchIdentity,
) -> Result<SessionHandle, String> {
    if stored.attached_to.is_some() && identity == RelaunchIdentity::Fresh {
        return Err("A saved side must retain its exact native identity; starting it afresh is unavailable.".into());
    }
    let shown = |id: &str| {
        snapshot
            .config_options
            .iter()
            .find(|option| option.id == id)
            .and_then(|option| match &option.current_value {
                synchord_protocol::SessionConfigValue::String(value) => Some(value.clone()),
                _ => None,
            })
    };
    let (model, reasoning_effort) = if keep_model {
        // A model with no effort levels shows an empty one.
        (
            shown("model").filter(|model| model != "default" && !model.is_empty()),
            shown("reasoning_effort").filter(|effort| !effort.is_empty()),
        )
    } else {
        (None, None)
    };
    let event_journal = event_journal::EventJournal::open_existing(
        state.durable_store.lock().await.root(),
        stored.session_id.clone(),
    )
    .map_err(|error| format!("failed to open session event journal: {error}"))?;
    // Closing may leave a detached control task. Owning open revokes its
    // journal handle; include any events it finished before that takeover.
    let replay =
        event_journal::EventJournal::read_passive_all(event_journal.root(), &stored.session_id)
            .map_err(|error| format!("failed to read session history: {error}"))?;
    // The caller's view is this service's own; the record read here is not.
    let live_options = snapshot.config_options.clone();
    let mut snapshot = snapshot.clone();
    if let Some(recorded) = replay.snapshot
        && recorded.seq > snapshot.seq
    {
        snapshot = recorded;
    }
    snapshot.apply_events(&replay.events);
    conversation_directory::project_snapshot(event_journal.root(), stored, &mut snapshot);
    // A setting the record changes is one this service saved meanwhile, or
    // the process starts with the settings its view had.
    if snapshot.config_options != live_options
        && let Some(text) =
            session_settings::settle(event_journal.root(), &stored.session_id, &mut snapshot)
    {
        eprintln!("agentd: {}: {text}", stored.session_id);
        snapshot.config_options = live_options;
    }
    let allow_replacement = identity == RelaunchIdentity::ResumeOrReplaceUnused
        && stored.attached_to.is_none()
        && session_open::never_used(event_journal.root(), &snapshot);
    launch_session_bounded(SessionLaunchRequest {
        desktop: client.clone(),
        desktop_tools: state.desktop_tools(),
        team: team::launch(state, client, stored.agent, &stored.session_id),
        workspace_path: team::launch_workspace(state, stored),
        agent: stored.agent,
        model,
        reasoning_effort,
        permission_mode,
        web_search: None,
        plugin_dir: None,
        start_choices: None,
        identity: SessionIdentity {
            session_id: stored.session_id.clone(),
            attached_to: stored.attached_to.clone(),
            workspace_root: stored.workspace_root.clone(),
            native_session_id: (identity != RelaunchIdentity::Fresh)
                .then(|| stored.native_session_id.clone()),
            transport: stored.effective_transport(),
            restored_snapshot: Some(snapshot),
            allow_replacement,
        },
        event_journal,
    })
    .await
}

/// Restart a conversation's process on the same native conversation, with the
/// mode, model and effort it shows, to read turns written outside Synchord.
async fn restart_in_place(
    state: &Arc<ServerState>,
    client: &RpcClient,
    session_id: &SessionId,
) -> Result<(), (i32, String)> {
    let lifecycle = state.session_lifecycle.lock().await;
    restart_session(state, client, session_id, lifecycle, None, true, || Ok(()))
        .await
        .map(|_| ())
}

/// Branch a live conversation natively, then publish a new conversation with
/// the source's history through the cut. The lifecycle gate keeps a turn from
/// starting, or the conversation from closing, while the branch is taken.
async fn fork_session(
    state: &ServerState,
    params: synchord_protocol::ForkSessionParams,
) -> Result<synchord_protocol::DurableSession, String> {
    use synchord_protocol::SessionEventKind;
    let _lifecycle = state.session_lifecycle.lock().await;
    let session = state
        .sessions
        .lock()
        .await
        .get(&params.session_id)
        .cloned()
        .ok_or("Open this conversation before forking it.")?;
    let snapshot = session.snapshot().await;
    if snapshot
        .turns
        .iter()
        .any(|turn| turn.status == synchord_protocol::TurnStatus::Running)
    {
        return Err("Wait for the current turn to finish before forking.".into());
    }
    let root = state.durable_store.lock().await.root().to_path_buf();
    let events = event_journal::EventJournal::read_passive_all(&root, &params.session_id)
        .map_err(|error| error.to_string())?
        .events;
    // A turn an in-place rewind took out is in no Agent's history to fork.
    let turns = session::held_turns(&events);
    let (native, prefix) = match &params.turn_id {
        None => (session.fork(session::ForkCut::Whole).await?, events),
        Some(cut) => {
            let position = turns
                .iter()
                .position(|turn| &turn.id == cut)
                .ok_or("That turn is not part of this conversation.")?;
            if turns[position].stop_reason.is_none() {
                return Err("Fork from a turn that has finished.".into());
            }
            let kept: std::collections::HashSet<_> = turns[..=position]
                .iter()
                .map(|turn| turn.id.clone())
                .collect();
            // Everything before the next turn began, except details that
            // belong to later turns; a turn's timing and diff can follow its
            // completion.
            let next_start = turns.get(position + 1).and_then(|next| {
                events.iter().position(|event| {
                    event.turn_id.as_ref() == Some(&next.id)
                        && matches!(event.event, SessionEventKind::TurnStarted { .. })
                })
            });
            let prefix = events
                .iter()
                .enumerate()
                .filter(|(index, event)| {
                    next_start.is_none_or(|start| *index < start)
                        && event
                            .turn_id
                            .as_ref()
                            .is_none_or(|turn| kept.contains(turn))
                        // The turns a rewind took out are not copied, nor
                        // the rewind.
                        && !matches!(
                            &event.event,
                            SessionEventKind::ConversationRewound { to_before }
                                if !kept.contains(to_before)
                        )
                })
                .map(|(_, event)| event.clone())
                .collect::<Vec<_>>();
            (
                session
                    .fork(session::ForkCut::Through {
                        turns: &turns[..=position],
                        later: &turns[position + 1..],
                    })
                    .await?,
                prefix,
            )
        }
    };
    state
        .durable_store
        .lock()
        .await
        .fork_session(
            &params.session_id,
            native.native_session_id,
            prefix,
            snapshot.config_options,
            native.pending.as_ref(),
            native.state.as_deref(),
        )
        .map_err(|error| error.to_string())
}

/// Create a conversation and launch its Agent: `session.create`, and each head
/// a lead starts. The Agent works in `launch_in` when given, while the
/// conversation belongs to its workspace's project: a head in its own
/// worktree is its lead's.
async fn create_session(
    state: &Arc<ServerState>,
    client: &RpcClient,
    params: CreateSessionParams,
    launch_in: Option<AgentPath>,
) -> Result<CreateSessionResponse, (i32, String)> {
    create_session_with_access(state, client, params, launch_in, false)
        .await
        .map_err(codex_project_trust::CreateRefusal::into_pair)
}

async fn create_session_with_access(
    state: &Arc<ServerState>,
    client: &RpcClient,
    params: CreateSessionParams,
    launch_in: Option<AgentPath>,
    read_only: bool,
) -> Result<CreateSessionResponse, codex_project_trust::CreateRefusal> {
    session_tool_restrictions::validate_create(&params).map_err(|reason| (-32602, reason))?;
    if let Some(choices) = params.start_choices.as_ref() {
        session::validate_start_choices(params.agent, choices)
            .map_err(|message| (-32602, message))?;
    }
    // Before any session is recorded. False is Grok's process flag; another
    // Agent must not be told search was turned off.
    crate::acp_session::validated_web_search(params.agent, params.web_search)
        .map_err(|message| (-32602, message))?;
    // Before any session is recorded. The directory is Grok's session field
    // and Claude Code's `--plugin-dir`; another Agent must not be told a
    // plugin root was chosen.
    let plugin_dir =
        crate::acp_session::validated_plugin_dir(params.agent, params.plugin_dir.as_ref())
            .map_err(|message| (-32602, message))?;
    if let Some(reason) = params.team.as_ref().and_then(team::reject_creation) {
        return Err((-32602, reason).into());
    }
    // Where it runs and where it is listed are separate questions, and a
    // projectless start answers both: it runs in a folder of its own and
    // lists under no project. Naming a folder, a listing project or a team
    // beside it contradicts that answer and is refused before anything is
    // allocated or started.
    let projectless = params.projectless;
    let (requested_project, requested_section) =
        (params.project_id.clone(), params.section_id.clone());
    match (projectless, &params.workspace_path) {
        (true, Some(_)) => {
            return Err((
                -32602,
                "a projectless conversation runs in its own folder; do not name one".to_owned(),
            )
                .into());
        }
        (false, None) => {
            return Err((
                -32602,
                "name a project folder, or start without a project".to_owned(),
            )
                .into());
        }
        _ => {}
    }
    if projectless && requested_project.is_some() {
        return Err((
            -32602,
            "a projectless conversation lists under no project; file it under one after it starts"
                .to_owned(),
        )
            .into());
    }
    if projectless && params.team.as_ref().is_some_and(|team| team.enabled) {
        return Err((
            -32602,
            "a conversation leading a team needs a project folder".to_owned(),
        )
            .into());
    }
    if let Some(path) = &params.workspace_path {
        git::path_limit::preflight(std::path::Path::new(path.as_str()))
            .map_err(|reason| (-32602, reason))?;
    }
    if params
        .team
        .as_ref()
        .is_some_and(|team| team.enabled && team.worktrees)
        && let Some(workspace_path) = &params.workspace_path
        && let Some(reason) = team::worktrees_unavailable(workspace_path.as_str()).await
    {
        return Err((-32602, reason).into());
    }
    let named_workspace = params.workspace_path;
    if let Some(path) = named_workspace.as_ref()
        && let Some(reason) =
            relocation::workspace_refusal(state.durable_store.lock().await.root(), path)
    {
        return Err((-32046, reason).into());
    }
    let transport = session::resolve_transport(params.agent, params.transport)
        .map_err(|message| (INVALID_REQUEST, message))?;
    let trust = Box::pin(codex_project_trust::prepare(
        params.agent,
        launch_in.as_ref().or(named_workspace.as_ref()),
        params.codex_project_trust.as_ref(),
    ))
    .await?;
    // Delete snapshots the reserved launches and sweeps under this lock.
    // Protect creation from its first per-session write through reservation,
    // so a journal/folder cannot exist in neither ownership set mid-sweep.
    let lifecycle = state.session_lifecycle.lock().await;
    let session_id = SessionId::new();
    if read_only {
        runs::readonly::set(state.durable_store.lock().await.root(), &session_id).map_err(|e| {
            (
                INTERNAL_ERROR,
                format!("Could not persist read-only access: {e}"),
            )
        })?;
    }
    // A projectless conversation's folder is allocated before its Agent
    // starts (a process cannot start in a folder that is not there) and is
    // taken back if the launch fails; a project conversation's folder is
    // listed as a project, as before.
    let (workspace_root, workspace_path) = if projectless {
        state
            .durable_store
            .lock()
            .await
            .prepare_projectless_workspace(&session_id)
            .map_err(|error| {
                (
                    INTERNAL_ERROR,
                    format!("failed to allocate the conversation's folder: {error}"),
                )
            })?
    } else {
        let workspace_path = named_workspace.expect("a folder was named or refused above");
        let workspace_root = state
            .durable_store
            .lock()
            .await
            .touch_project(&workspace_path)
            .map_err(|error| {
                (
                    INTERNAL_ERROR,
                    format!("failed to persist project: {error}"),
                )
            })?;
        (workspace_root, workspace_path)
    };
    // A filing target that does not exist refuses the creation before any
    // Agent starts, on the same terms a later move would be refused.
    if let Some(project_id) = &requested_project {
        let store = state.durable_store.lock().await;
        if !store.contains_project(project_id) {
            return Err((-32602, "project not found".to_owned()).into());
        }
    }
    if let Some(section_id) = &requested_section {
        let store = state.durable_store.lock().await;
        if !store.contains_section(section_id) {
            return Err((-32602, "sidebar section not found".to_owned()).into());
        }
    }
    // Freeze the project's extra folders for this conversation before its
    // Agent starts. Editing a project later cannot widen an existing session.
    // A projectless conversation has no project, so nothing is frozen for it.
    {
        let store = state.durable_store.lock().await;
        let directories = if projectless {
            Vec::new()
        } else {
            store
                .project_extra_folders(&workspace_root)
                .map_err(|error| (-32602, error.to_string()))?
        };
        session_directories::write(store.root(), &session_id, &directories).map_err(|error| {
            (
                INTERNAL_ERROR,
                format!("failed to save project folders: {error}"),
            )
        })?;
        session_tool_restrictions::save(
            store.root(),
            &session_id,
            params.agent,
            params.tool_restrictions.as_ref(),
            params.append_system_prompt.as_deref(),
        )
        .map_err(|error| {
            (
                INTERNAL_ERROR,
                format!("Could not save conversation launch options: {error}"),
            )
        })?;
    }
    let event_journal = event_journal::EventJournal::open(
        state.durable_store.lock().await.root(),
        session_id.clone(),
    )
    .map_err(|error| {
        (
            INTERNAL_ERROR,
            format!("failed to create session event journal: {error}"),
        )
    })?;
    prune_inactive_sessions(state).await;
    reserve_session_launch(state, session_id.clone(), params.agent).await?;
    drop(lifecycle);
    // A lead's settings are saved before its Agent starts: Claude loads the
    // team server, and a new Codex thread gets the tool, only while they say
    // delegation is on.
    let leads = params.team.filter(|team| team.enabled);
    if let Some(settings) = leads.clone()
        && let Err(error) = state.teams.set_settings(&session_id, settings)
    {
        release_session_launch(state, &session_id).await;
        return Err((INTERNAL_ERROR, format!("failed to save the team: {error}")).into());
    }
    let launched = launch_session_bounded(SessionLaunchRequest {
        desktop: client.clone(),
        desktop_tools: if read_only {
            crate::desktop_tools::DesktopTools::default()
        } else {
            state.desktop_tools()
        },
        team: if read_only {
            None
        } else {
            team::launch(state, client, params.agent, &session_id)
        },
        workspace_path: trust
            .as_ref()
            .map(|admission| admission.workspace.clone())
            .or(launch_in)
            .unwrap_or_else(|| workspace_path.clone()),
        agent: params.agent,
        model: params.model,
        reasoning_effort: params.reasoning_effort,
        permission_mode: params.permission_mode,
        web_search: params.web_search,
        plugin_dir,
        start_choices: params.start_choices,
        identity: SessionIdentity {
            attached_to: None,
            session_id: session_id.clone(),
            workspace_root: workspace_root.clone(),
            native_session_id: None,
            transport,
            restored_snapshot: None,
            // Nothing to recover, so nothing can be replaced.
            allow_replacement: false,
        },
        event_journal,
    })
    .await;
    let _lifecycle = state.session_lifecycle.lock().await;
    drop(trust);
    release_session_launch(state, &session_id).await;
    let forget_team = || {
        if leads.is_some() {
            state.teams.remove(&session_id);
        }
    };
    let session = match launched {
        Ok(session) => session,
        Err(error) => {
            forget_team();
            // No conversation was recorded, so its allocated folder is
            // taken back now rather than left for the startup sweep.
            if projectless {
                state
                    .durable_store
                    .lock()
                    .await
                    .discard_projectless_workspace(&session_id);
            }
            return Err((
                INTERNAL_ERROR,
                format!("failed to create agent session: {error}"),
            )
                .into());
        }
    };
    let agent = session.agent();
    let recorded = if projectless {
        state.durable_store.lock().await.record_projectless_session(
            session_id.clone(),
            workspace_root,
            workspace_path,
            &agent,
            session.native_session_id(),
            session.transport(),
        )
    } else {
        state.durable_store.lock().await.record_session(
            session_id.clone(),
            workspace_root,
            workspace_path,
            &agent,
            session.native_session_id(),
            session.transport(),
        )
    };
    if let Err(error) = recorded {
        session.close().await;
        forget_team();
        if projectless {
            state
                .durable_store
                .lock()
                .await
                .discard_projectless_workspace(&session_id);
        }
        return Err((
            INTERNAL_ERROR,
            format!("failed to persist session identity: {error}"),
        )
            .into());
    }
    // Filed as asked, or the creation fails whole: a conversation must
    // never appear listed somewhere other than where it was asked to be.
    if (requested_project.is_some() || requested_section.is_some())
        && let Err(error) = state
            .durable_store
            .lock()
            .await
            .update_session_organization(
                &session_id,
                requested_project,
                requested_section,
                false,
                None,
            )
    {
        session.close().await;
        forget_team();
        return Err((
            INTERNAL_ERROR,
            format!("failed to file the new conversation: {error}"),
        )
            .into());
    }
    if let Some(thread) = session.team_tool_thread()
        && let Err(error) = state.teams.set_tool_thread(&session_id, thread)
    {
        eprintln!("agentd: could not record the Codex thread's team tool: {error}");
    }
    let response = CreateSessionResponse {
        unavailable_reason: None,
        snapshot: session.snapshot().await,
        agent,
        opened_existing: false,
        native_resumed: false,
        interrupted_turn: false,
        pending_approvals_dropped: false,
        dormant: false,
    };
    state
        .sessions
        .lock()
        .await
        .insert(session_id.clone(), session);
    conversation_titles::watch(state, &session_id, response.snapshot.turns.is_empty());
    Ok(response)
}

/// Stop a conversation's Agent process and keep the conversation.
async fn close_live_session(state: &ServerState, session_id: &SessionId) -> bool {
    let _lifecycle = state.session_lifecycle.lock().await;
    // Its terminals go with it whether or not its Agent still runs: one
    // released while idle keeps the terminals it had.
    close_session_terminals(state, session_id).await;
    conversation_titles::stop(session_id);
    let Some(session) = state.sessions.lock().await.remove(session_id) else {
        return false;
    };
    state
        .idle_since
        .lock()
        .expect("idle lock poisoned")
        .remove(session_id);
    session.close().await;
    true
}

/// How long a conversation sits idle out of view before its Agent process is
/// released, as Droppy Code lets a thread's process go.
/// `SYNCHORD_IDLE_RELEASE_MS` shortens it for tests.
const DEFAULT_IDLE_RELEASE: Duration = Duration::from_secs(10 * 60);
const IDLE_RELEASE_ENV: &str = "SYNCHORD_IDLE_RELEASE_MS";

fn idle_release_after() -> Duration {
    parse_idle_release(std::env::var(IDLE_RELEASE_ENV).ok().as_deref())
}

fn parse_idle_release(raw: Option<&str>) -> Duration {
    raw.and_then(|value| value.parse().ok())
        .filter(|ms: &u64| (100..=86_400_000).contains(ms))
        .map(Duration::from_millis)
        .unwrap_or(DEFAULT_IDLE_RELEASE)
}

fn in_view(state: &ServerState, session_id: &SessionId) -> bool {
    state.focused.lock().expect("focus lock poisoned").as_ref() == Some(session_id)
}

/// Whether a live conversation needs its Agent process now: a turn
/// runs or is starting (an approval or a question waits inside one), a
/// prompt waits in its queue, background work runs, its Codex goal goes on by
/// itself, or members it leads are at work and will report to it.
async fn keeps_process(
    state: &ServerState,
    session_id: &SessionId,
    session: &SessionHandle,
) -> bool {
    // A temporary transcript cannot be recovered after releasing its host.
    if let SessionHandle::Codex(session) = session
        && session.has_side().await
    {
        return true;
    }
    if TurnStarting::count(state, session_id) > 0
        || state.schedules.owner(session_id).is_some()
        || state.launching.lock().await.contains_key(session_id)
        || state.teams.working(session_id)
        || state.runs.keeps_process(session_id)
        || state
            .durable_store
            .lock()
            .await
            .session(session_id)
            .is_some_and(|stored| stored.has_queued_prompts())
    {
        return true;
    }
    let snapshot = session.snapshot().await;
    matches!(
        snapshot.runtime,
        synchord_protocol::SessionRuntimeState::Starting
            | synchord_protocol::SessionRuntimeState::Running
    ) || snapshot
        .turns
        .iter()
        .any(|turn| turn.status == synchord_protocol::TurnStatus::Running)
        || snapshot.tasks.as_ref().is_some_and(|tasks| {
            tasks.observing && tasks.live_background.iter().any(|task| !task.ambient)
        })
        || snapshot
            .goal
            .as_ref()
            .is_some_and(|goal| goal.status == synchord_protocol::GoalStatus::Active)
}

/// Close the Agent process of every conversation that has been idle and out
/// of view for `idle_release_after`. The conversation and its record
/// stay; the desktop is told, and the Agent starts again when it is used.
async fn release_idle_sessions(state: std::sync::Weak<ServerState>) {
    let after = idle_release_after();
    let every = (after / 4).clamp(Duration::from_millis(25), Duration::from_secs(30));
    loop {
        tokio::time::sleep(every).await;
        let Some(state) = state.upgrade() else {
            return;
        };
        let now = std::time::Instant::now();
        let mut idle = Vec::new();
        let live = session_handles(&state).await;
        for (id, session) in &live {
            if !in_view(&state, id) && !keeps_process(&state, id, session).await {
                idle.push(id.clone());
            }
        }
        let due: Vec<SessionId> = {
            let mut since = state.idle_since.lock().expect("idle lock poisoned");
            since.retain(|id, _| idle.contains(id));
            idle.into_iter()
                .filter(|id| now.duration_since(*since.entry(id.clone()).or_insert(now)) >= after)
                .collect()
        };
        for id in due {
            release_idle_session(&state, &id).await;
        }
    }
}

/// Start each conversation asked to (`fresh_start`) on a new native
/// conversation while it still has had no turn, in place: the same
/// conversation, mode, model and effort, its Agent's empty conversation
/// replaced. If the new one cannot start, it goes on with the old.
async fn start_afresh(
    state: std::sync::Weak<ServerState>,
    mut requests: tokio::sync::mpsc::UnboundedReceiver<SessionId>,
) {
    while let Some(session_id) = requests.recv().await {
        let Some(state) = state.upgrade() else {
            return;
        };
        if let Err(message) = restart_afresh(&state, &session_id).await {
            eprintln!("agentd: {session_id} did not start afresh: {message}");
        }
    }
}

async fn restart_afresh(state: &Arc<ServerState>, session_id: &SessionId) -> Result<(), String> {
    let lifecycle = state.session_lifecycle.lock().await;
    let Some(session) = state.sessions.lock().await.get(session_id).cloned() else {
        return Ok(());
    };
    let snapshot = session.snapshot().await;
    if !snapshot.turns.is_empty() || keeps_process(state, session_id, &session).await {
        return Ok(());
    }
    let Some(stored) = state
        .durable_store
        .lock()
        .await
        .session(session_id)
        .cloned()
    else {
        return Err("durable session not found".to_owned());
    };
    if stored.attached_to.is_some() {
        return Ok(());
    }
    let Some(mode) = snapshot
        .config_options
        .iter()
        .find(|option| option.id == "permission_mode")
        .and_then(|option| match &option.current_value {
            synchord_protocol::SessionConfigValue::String(mode) => Some(mode.clone()),
            _ => None,
        })
    else {
        return Err("it reports no permission mode to start with".to_owned());
    };
    reserve_session_launch(state, session_id.clone(), stored.agent)
        .await
        .map_err(|(_, message)| message)?;
    state.sessions.lock().await.remove(session_id);
    conversation_titles::stop(session_id);
    session.close_and_wait().await;
    let snapshot = session.snapshot().await;
    drop(lifecycle);
    let desktop = state.desktop.clone();
    let (relaunched, outcome) = match relaunch(
        state,
        &desktop,
        &stored,
        &snapshot,
        Some(mode.clone()),
        true,
        RelaunchIdentity::Fresh,
    )
    .await
    {
        Ok(session) => (Some(session), Ok(())),
        Err(error) => (
            relaunch_session(state, &desktop, &stored, &snapshot, mode, true)
                .await
                .ok(),
            Err(error),
        ),
    };
    let _lifecycle = state.session_lifecycle.lock().await;
    release_session_launch(state, session_id).await;
    let Some(session) = relaunched else {
        let released = synchord_protocol::SessionReleasedNotification {
            session_id: session_id.clone(),
        };
        if let Ok(params) = serde_json::to_value(released) {
            let _ = state.desktop.notify("session.released", params).await;
        }
        return outcome;
    };
    let relaunch_recorded = if session.native_session_id() == stored.native_session_id {
        Ok(())
    } else if stored.projectless {
        state.durable_store.lock().await.record_projectless_session(
            stored.session_id.clone(),
            stored.workspace_root.clone(),
            stored.workspace_path.clone(),
            &session.agent(),
            session.native_session_id(),
            session.transport(),
        )
    } else {
        state.durable_store.lock().await.record_session(
            stored.session_id.clone(),
            stored.workspace_root.clone(),
            stored.workspace_path.clone(),
            &session.agent(),
            session.native_session_id(),
            session.transport(),
        )
    };
    if let Err(error) = relaunch_recorded {
        session.close().await;
        return Err(format!("failed to persist session identity: {error}"));
    }
    state
        .sessions
        .lock()
        .await
        .insert(session_id.clone(), session);
    conversation_titles::watch(state, session_id, snapshot.turns.is_empty());
    outcome
}

async fn release_idle_session(state: &ServerState, session_id: &SessionId) {
    let _lifecycle = state.session_lifecycle.lock().await;
    let Some(session) = state.sessions.lock().await.get(session_id).cloned() else {
        return;
    };
    // Again under the gate every turn start and open holds, so that nothing
    // begins between the look and the close.
    if in_view(state, session_id) || keeps_process(state, session_id, &session).await {
        state
            .idle_since
            .lock()
            .expect("idle lock poisoned")
            .remove(session_id);
        return;
    }
    state.sessions.lock().await.remove(session_id);
    conversation_titles::stop(session_id);
    state
        .idle_since
        .lock()
        .expect("idle lock poisoned")
        .remove(session_id);
    session.close().await;
    let released = synchord_protocol::SessionReleasedNotification {
        session_id: session_id.clone(),
    };
    if let Ok(params) = serde_json::to_value(released) {
        let _ = state.desktop.notify("session.released", params).await;
    }
}

/// Why a turn cannot start in `workspace` now: another live conversation's
/// turn is running there. A lead and its heads are one team, and their turns
/// share the lead's workspace.
async fn workspace_peer_refusal(
    state: &ServerState,
    session_id: &SessionId,
    workspace: &AgentPath,
) -> Option<String> {
    let mut live_snapshots = Vec::new();
    for (id, live) in session_handles(state).await {
        if state.teams.teammates(session_id, &id)
            || saved_sides::same_family(state, session_id, &id).await
        {
            continue;
        }
        let snapshot = live.snapshot().await;
        let has_running_turn = snapshot
            .turns
            .iter()
            .any(|turn| turn.status == synchord_protocol::TurnStatus::Running);
        live_snapshots.push((
            snapshot.session_id,
            snapshot.workspace_path,
            has_running_turn,
        ));
    }
    has_active_workspace_peer(session_id, workspace, &live_snapshots).then(|| {
        "another live Agent turn is already running in this workspace; wait for it to finish or use a separate Git worktree path".to_owned()
    })
}

/// Why a turn could not be started, in the shape the RPC boundary answers with.
struct TurnStartRefusal {
    code: i32,
    message: String,
}

/// A turn Synchord begins on its own gave way to the user's.
const TURN_YIELDED: i32 = -32024;

/// A turn start in flight for a conversation, counted from before its git
/// observation until it returns, and from before a queue drain takes its
/// prompt. A turn Synchord begins on its own gives way while another is
/// counted, so a message the user is sending is not refused for it.
struct TurnStarting<'a> {
    state: &'a ServerState,
    session_id: SessionId,
}

impl<'a> TurnStarting<'a> {
    fn new(state: &'a ServerState, session_id: &SessionId) -> Self {
        *state
            .turn_starts
            .lock()
            .expect("turn start lock poisoned")
            .entry(session_id.clone())
            .or_default() += 1;
        Self {
            state,
            session_id: session_id.clone(),
        }
    }

    fn count(state: &ServerState, session_id: &SessionId) -> usize {
        state
            .turn_starts
            .lock()
            .expect("turn start lock poisoned")
            .get(session_id)
            .copied()
            .unwrap_or_default()
    }
}

impl Drop for TurnStarting<'_> {
    fn drop(&mut self) {
        let mut starts = self
            .state
            .turn_starts
            .lock()
            .expect("turn start lock poisoned");
        if let Some(count) = starts.get_mut(&self.session_id) {
            *count -= 1;
            if *count == 0 {
                starts.remove(&self.session_id);
            }
        }
    }
}

/// Start a turn on a session right now, or say why not.
///
/// Extracted so `turn.start` and the queue drain run the same admission: the
/// same attribution baseline, the same lifecycle gate, the same
/// same-workspace-peer refusal, the same attachment validation. A drain that
/// took a shorter path would be a second, quieter way to start a turn, and the
/// two would drift.
/// Background a running tool or stop a task (`task.background`,
/// `task.stop`), off the dispatcher: its turn start for a run stopped with a
/// prompt grew the dispatcher's future past a worker thread's stack.
async fn task_control(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> RequestOutcome {
    let parsed: Result<
        (
            SessionId,
            Option<synchord_protocol::ToolCallId>,
            Option<String>,
        ),
        _,
    > = if request.method == "task.background" {
        serde_json::from_value::<synchord_protocol::BackgroundToolParams>(request.params)
            .map(|params| (params.session_id, Some(params.tool_call_id), None))
    } else if request.method == "task.pause" {
        serde_json::from_value::<synchord_protocol::PauseSessionTaskParams>(request.params)
            .map(|params| (params.session_id, None, Some(params.task_id)))
    } else if request.method == "task.retry" {
        serde_json::from_value::<synchord_protocol::RetrySessionTaskParams>(request.params)
            .map(|params| (params.session_id, None, Some(params.task_id)))
    } else if request.method == "task.resume" {
        serde_json::from_value::<synchord_protocol::ResumeSessionTaskParams>(request.params)
            .map(|params| (params.session_id, None, Some(params.task_id)))
    } else if request.method == "task.close" {
        serde_json::from_value::<synchord_protocol::CloseSessionTaskParams>(request.params)
            .map(|params| (params.session_id, None, Some(params.task_id)))
    } else {
        serde_json::from_value::<synchord_protocol::StopSessionTaskParams>(request.params)
            .map(|params| (params.session_id, None, Some(params.task_id)))
    };
    let (session_id, tool_call_id, task_id) = match parsed {
        Ok(params) => params,
        Err(error) => {
            client
                .respond_error(request.id, -32602, format!("invalid params: {error}"))
                .await?;
            return Ok(true);
        }
    };
    let session = state.sessions.lock().await.get(&session_id).cloned();
    // A workflow Grok Build stops with a prompt: sent as one, a turn
    // of the person's in the conversation. A hold, a retry or a resume
    // is never that.
    if request.method != "task.pause"
        && request.method != "task.retry"
        && request.method != "task.resume"
        && request.method != "task.close"
        && let (Some(session), Some(task)) = (&session, &task_id)
        && let Some(prompt) = session.workflow_stop_prompt(task).await
    {
        stop_with_prompt(state, client, request.id, &session_id, prompt).await?;
        return Ok(true);
    }
    match session {
        Some(session) => {
            let result = if let Some(tool) = tool_call_id {
                session.background_tool(&tool).await
            } else if request.method == "task.pause" {
                session.pause_task(task_id.as_deref().unwrap_or("")).await
            } else if request.method == "task.retry" {
                session.retry_task(task_id.as_deref().unwrap_or("")).await
            } else if request.method == "task.resume" {
                session.resume_task(task_id.as_deref().unwrap_or("")).await
            } else if request.method == "task.close" {
                session.close_task(task_id.as_deref().unwrap_or("")).await
            } else {
                session.stop_task(task_id.as_deref().unwrap_or("")).await
            };
            match result {
                Ok(accepted) => {
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(synchord_protocol::SessionTaskControlResponse {
                                accepted,
                            })?,
                        )
                        .await?
                }
                Err(error) => client.respond_error(request.id, -32000, error).await?,
            }
        }
        None => {
            client
                .respond_error(request.id, -32001, "session not found")
                .await?
        }
    }
    Ok(true)
}

/// Stop a run its Agent stops with a prompt (Grok Build's `/workflow stop`):
/// the prompt sent as a turn, and the stop accepted once the turn starts.
async fn stop_with_prompt(
    state: &Arc<ServerState>,
    client: &RpcClient,
    id: synchord_protocol::RpcId,
    session_id: &SessionId,
    prompt: String,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    match start_turn_now(
        state,
        session_id,
        prompt,
        Vec::new(),
        None,
        TurnSource::UserAction,
    )
    .await
    {
        Ok(_) => {
            client
                .respond_success(
                    id,
                    serde_json::to_value(synchord_protocol::SessionTaskControlResponse {
                        accepted: true,
                    })?,
                )
                .await?
        }
        Err(TurnStartRefusal { code, message }) => client.respond_error(id, code, message).await?,
    }
    Ok(())
}

async fn start_turn_now(
    state: &Arc<ServerState>,
    session_id: &SessionId,
    prompt: String,
    attachments: Vec<synchord_protocol::TurnAttachment>,
    skill: Option<synchord_protocol::SkillReference>,
    source: TurnSource,
) -> Result<synchord_protocol::TurnId, TurnStartRefusal> {
    start_turn_with_action(state, session_id, prompt, attachments, skill, source, None).await
}

enum TurnStartAction {
    ImplementPlan(plans::Execution),
    UseModel(String),
}

async fn start_turn_with_action(
    state: &Arc<ServerState>,
    session_id: &SessionId,
    prompt: String,
    attachments: Vec<synchord_protocol::TurnAttachment>,
    skill: Option<synchord_protocol::SkillReference>,
    source: TurnSource,
    action: Option<TurnStartAction>,
) -> Result<synchord_protocol::TurnId, TurnStartRefusal> {
    start_turn_with_mentions_and_action(
        state,
        session_id,
        prompt,
        attachments,
        skill,
        Vec::new(),
        source,
        action,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn start_turn_with_mentions_and_action(
    state: &Arc<ServerState>,
    session_id: &SessionId,
    prompt: String,
    attachments: Vec<synchord_protocol::TurnAttachment>,
    skill: Option<synchord_protocol::SkillReference>,
    mentions: Vec<synchord_protocol::ContextMention>,
    source: TurnSource,
    action: Option<TurnStartAction>,
) -> Result<synchord_protocol::TurnId, TurnStartRefusal> {
    let user_sent = matches!(source, TurnSource::User);
    let origin = source.origin();
    let implementing_plan = matches!(&action, Some(TurnStartAction::ImplementPlan(_)));
    if runs::readonly::contains(state.durable_store.lock().await.root(), session_id)
        && !matches!(origin, Some(synchord_protocol::TurnOrigin::Run { .. }))
    {
        return Err(TurnStartRefusal {
            code: -32002,
            message: "This is a read-only run evaluator conversation.".into(),
        });
    }
    if (origin.is_none() || matches!(origin, Some(synchord_protocol::TurnOrigin::Schedule { .. })))
        && state.runs.owns_active(session_id)
    {
        return Err(TurnStartRefusal { code: -32002, message: "This conversation is owned by an active collaboration run. Stop the run before continuing it.".into() });
    }
    let _starting = TurnStarting::new(state, session_id);
    // A conversation restarting its process -- a mode that needs another, or
    // starting afresh -- is waited for rather than refused as not found.
    let restarting = tokio::time::Instant::now() + session_launch_timeout();
    while tokio::time::Instant::now() < restarting
        && !state.sessions.lock().await.contains_key(session_id)
        && state.launching.lock().await.contains_key(session_id)
    {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Claude Code and Grok Build: a turn their CLI wrote since Synchord last
    // read the conversation is read by opening it again before this send
    // (native_reload). Only an idle conversation restarts.
    // Taken apart from the lock: restarting takes `sessions` again, and a
    // guard kept alive by `if let` held it through the restart (it hung).
    let live = state.sessions.lock().await.get(session_id).cloned();
    if let Some(session) = live {
        let snapshot = session.snapshot().await;
        let idle = snapshot.runtime == synchord_protocol::SessionRuntimeState::Ready
            && !snapshot
                .turns
                .iter()
                .any(|turn| turn.status == synchord_protocol::TurnStatus::Running);
        // A choice its process reads only at start restarts it too.
        if idle
            && (native_reload::outside_turn(session_id, &session).await
                || session.restarts_before_turn().await)
        {
            restart_in_place(state, &state.desktop, session_id)
                .await
                .map_err(|(code, message)| TurnStartRefusal { code, message })?;
        }
    }
    // Git observation is intentionally outside the short global lifecycle gate.
    // Admission is re-resolved below; if the session closes or a peer starts while
    // observation runs, the authoritative check rejects or resolves that state.
    let attribution_baseline =
        if let Some(session) = state.sessions.lock().await.get(session_id).cloned() {
            let snapshot = session.snapshot().await;
            turn_attribution::capture(&snapshot.workspace_path)
                .await
                .map(|baseline| (baseline, snapshot.workspace_path))
        } else {
            None
        };
    let _lifecycle = state.session_lifecycle.lock().await;
    if let Some(reason) = relocation::refusal(state.durable_store.lock().await.root(), session_id) {
        return Err(TurnStartRefusal {
            code: -32046,
            message: reason,
        });
    }
    if let Some(owner) = state.schedules.owner(session_id)
        && !matches!(origin, Some(synchord_protocol::TurnOrigin::Schedule { run_id, .. }) if run_id == &owner)
    {
        return Err(TurnStartRefusal { code: -32021, message: "A scheduled run owns this conversation until its settings are restored; stop it before continuing".into() });
    }
    let session = state
        .sessions
        .lock()
        .await
        .get(session_id)
        .cloned()
        .ok_or_else(|| TurnStartRefusal {
            code: -32001,
            message: "session not found".to_owned(),
        })?;
    let target = session.snapshot().await;
    let model_for_turn = if let Some(TurnStartAction::UseModel(model)) = &action {
        turn_model::validate(&target, &session.agent().name, &prompt, model).map_err(
            |message| TurnStartRefusal {
                code: -32602,
                message,
            },
        )?;
        Some(model.clone())
    } else {
        None
    };
    // A `/loop` typed in a Claude Code conversation becomes a
    // same-conversation scheduled prompt in Synchord's scheduler rather
    // than Claude's own in-process loop; forms the scheduler cannot carry
    // (no fixed interval, a slash-command prompt) fall through and reach
    // Claude Code verbatim. Only the person's own typing is intercepted:
    // a scheduled run's prompt is plain text by construction.
    let chosen_skill = match (&session, &skill) {
        (SessionHandle::Claude(_), Some(reference)) if user_sent => session
            .resolve_skill(Some(reference.clone()))
            .await
            .ok()
            .flatten()
            .map(|resolved| resolved.invocation()),
        _ => None,
    };
    if user_sent
        && let SessionHandle::Claude(claude) = &session
        && let Some(argument) = crate::claude_session::loop_command::requested(
            &prompt,
            chosen_skill.as_ref().map(|skill| skill.name.as_str()),
        )
        && let crate::claude_session::loop_command::LoopMapping::Schedule {
            every_seconds,
            prompt: scheduled_prompt,
        } = crate::claude_session::loop_command::map_loop(&argument)
    {
        let task = schedules::create_loop_task(state, session_id, every_seconds, scheduled_prompt)
            .await
            .map_err(|message| TurnStartRefusal {
                code: -32000,
                message,
            })?;
        let text = format!(
            "### Claude Code /loop\n\nScheduled in Synchord: this conversation runs the prompt every {} (task `{}`). The first run is at the next interval; pause, edit or delete it with the scheduled tasks for this conversation.",
            crate::claude_session::loop_command::describe_interval(every_seconds),
            task.id
        );
        return claude
            .start_loop_turn(
                prompt,
                chosen_skill.filter(|skill| matches!(skill.name.as_str(), "loop" | "proactive")),
                text,
            )
            .await
            .map_err(|message| TurnStartRefusal {
                code: -32000,
                message,
            });
    }
    // Synchord's own turn gives way to the user's: a message on its way or
    // waiting in the queue goes first, and this one is tried again after.
    if matches!(
        origin,
        Some(
            synchord_protocol::TurnOrigin::Team { .. }
                | synchord_protocol::TurnOrigin::Schedule { .. }
        )
    ) && (TurnStarting::count(state, session_id) > 1
        || state
            .durable_store
            .lock()
            .await
            .session(session_id)
            .is_some_and(|stored| stored.has_queued_prompts()))
    {
        return Err(TurnStartRefusal {
            code: TURN_YIELDED,
            message: "A message of the user's goes first.".to_owned(),
        });
    }
    if let Some(message) = workspace_peer_refusal(state, session_id, &target.workspace_path).await {
        return Err(TurnStartRefusal {
            code: -32021,
            message,
        });
    }
    let prompt = if let Some(TurnStartAction::ImplementPlan(execution)) = action {
        plans::prepare_execution(state, &session, &execution)
            .await
            .map_err(|(code, message)| TurnStartRefusal { code, message })?
    } else {
        prompt
    };
    let skill = session
        .resolve_skill(skill)
        .await
        .map_err(|message| TurnStartRefusal {
            code: -32602,
            message,
        })?;
    // A lead learns how to delegate with its user's message: a block lead in
    // the message, Codex in the turn's developer context.
    let plain = origin.is_none()
        && skill.is_none()
        && session::slash_command_name(&prompt).is_none()
        && session::user_shell_command(&prompt).is_none();
    let team::Briefing {
        prompt,
        context,
        told,
    } = team::brief_lead(state, session_id, prompt, plain).await;
    let mut prepared = attachments::PreparedTurn::with_skill(prompt, attachments, skill)
        .map_err(|error| TurnStartRefusal {
            code: -32602,
            message: error,
        })?
        .with_source(source)
        .with_team_context(context);
    prepared.model_for_turn = model_for_turn;
    prepared.mentions = mentions;
    workspace::validate_attachment_references(
        std::path::Path::new(target.workspace_path.as_str()),
        &prepared.workspace_references(),
    )
    .map_err(|error| TurnStartRefusal {
        code: -32602,
        message: error.to_string(),
    })?;
    // The turn's pictures are kept with the conversation for its message to
    // show, and taken back if the turn does not start.
    let pictures =
        tool_images::ToolImageStore::new(state.durable_store.lock().await.root(), session_id);
    prepared.keep_images(&pictures);
    let kept = prepared.kept_images();
    let reload_watch = native_reload::watch(session_id, &session);
    let started = if implementing_plan {
        tokio::time::timeout(Duration::from_secs(30), session.start_turn(prepared)).await.unwrap_or_else(|_| Err(format!("Plan implementation admission was not confirmed within 30 seconds in conversation {session_id}; inspect that conversation before retrying.")))
    } else {
        session.start_turn(prepared).await
    };
    let turn_id = started.map_err(|error| {
        for image_id in &kept {
            pictures.remove(image_id);
        }
        TurnStartRefusal {
            code: -32000,
            message: error,
        }
    })?;
    if let Some(watch) = reload_watch {
        watch.started(turn_id.clone());
    }
    team::block_turn_started(state, session_id, &turn_id, told).await;
    if let Some((baseline, workspace_path)) = attribution_baseline
        && workspace_path == target.workspace_path
    {
        let root = state.durable_store.lock().await.root().to_path_buf();
        turn_attribution::track(
            root,
            target.session_id.clone(),
            turn_id.clone(),
            workspace_path,
            session.clone(),
            baseline,
        );
    }
    Ok(turn_id)
}

type RequestOutcome = Result<bool, Box<dyn std::error::Error + Send + Sync>>;

/// One request, on the heap. Its future is large in a debug build, and held
/// inline by the task that runs it, that task's frame took 1.2 MiB of a
/// worker's 2 MiB stack: a review's turn, the deepest path, overflowed it.
fn handle_request<'a>(
    client: &'a RpcClient,
    state: &'a Arc<ServerState>,
    request: RpcRequest,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = RequestOutcome> + Send + 'a>> {
    Box::pin(handle_request_inline(client, state, request))
}

async fn handle_request_inline(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> RequestOutcome {
    match request.method.as_str() {
        method if method.starts_with("schedule.") => {
            return Box::pin(schedules::handle_request(client, state, request)).await;
        }
        method if method.starts_with("session.feedback.") => {
            return Box::pin(feedback::handle_request(client, state, request)).await;
        }
        method if method.starts_with("session.artifacts.") => {
            return Box::pin(antigravity_server::artifact_review::handle_request(
                client, state, request,
            ))
            .await;
        }
        method if method.starts_with("session.mentions.") => {
            return Box::pin(antigravity_server::mentions::handle_request(
                client, state, request,
            ))
            .await;
        }
        method if method.starts_with("git.pr.") => {
            return Box::pin(pull_requests::handle_request(client, state, request)).await;
        }
        method if method.starts_with("sidebar.") || method == "session.batchUpdate" => {
            return sidebar::handle_request(client, state, request).await;
        }
        "run.createCompetition"
        | "run.createDiscussion"
        | "run.speak"
        | "run.createReviewLoop"
        | "run.retryReview"
        | "run.capabilities"
        | "run.get"
        | "run.list"
        | "run.stop"
        | "run.judge"
        | "run.resume"
        | "run.gather"
        | "run.adopt"
        | "run.discard"
        | "run.delete" => {
            return Box::pin(runs::handle_request(client, state, request)).await;
        }
        method
            if method == "session.move"
                || method.starts_with("session.move.")
                || matches!(
                    method,
                    "git.worktree.archivePreview" | "git.worktree.archive" | "git.worktree.restore"
                ) =>
        {
            return Box::pin(relocation::handle_request(client, state, request)).await;
        }
        "session.context" | "session.compact" => {
            return Box::pin(session_context::handle_request(client, state, request)).await;
        }
        "session.launchOptions" => {
            return Box::pin(session_tool_restrictions::handle_read(
                client, state, request,
            ))
            .await;
        }
        "session.markRead" => {
            return read_marks::handle_request(client, state, request).await;
        }
        "session.list" | "session.inspect" => {
            return passive_sessions::handle_request(client, state, request).await;
        }
        "session.subagents.list" | "session.subagents.read" => {
            return subagents::handle_request(client, state, request).await;
        }
        "session.plan.decide" => {
            return Box::pin(plans::handle_request(client, state, request)).await;
        }
        "session.memory.read"
        | "session.memories.read"
        | "session.memories.enable"
        | "session.memories.update"
        | "session.memories.reset" => {
            return memories::handle_request(client, state, request).await;
        }
        "session.experimentalFeatures.read" | "session.experimentalFeatures.set" => {
            return experimental_features::handle_request(client, state, request).await;
        }
        "session.import.detect" | "session.import.run" => {
            return setup_import::handle_request(client, state, request).await;
        }
        "session.claudeImport.preview" | "session.claudeImport.run" => {
            return Box::pin(claude_import::handle_request(client, state, request)).await;
        }
        "agent.claudePurge.preview" | "agent.claudePurge.run" => {
            return Box::pin(claude_project_purge::handle_request(client, state, request)).await;
        }
        "session.claudeInsights.report" => {
            return claude_insights::handle_request(client, state, request).await;
        }
        "session.agentSettings.read"
        | "session.agentSettings.set"
        | "session.agentSettings.setKey" => {
            return Box::pin(agent_settings::handle_request(client, state, request)).await;
        }
        "agent.settings.read" | "agent.settings.set" => {
            return Box::pin(agent_settings::handle_global_request(client, request)).await;
        }
        // The settings window's page of an Agent, with no conversation open.
        method if agent_page::serves(method) => {
            return Box::pin(agent_page::handle_request(client, state, request)).await;
        }
        "session.claudeSettings.read" | "session.claudeSettings.set" => {
            return Box::pin(agent_settings::handle_claude_request(
                client, state, request,
            ))
            .await;
        }
        "session.grokSettings.read" | "session.grokSettings.set" => {
            return Box::pin(acp_session::grok_settings::handle_request(
                client, state, request,
            ))
            .await;
        }
        "session.grokMaintenance.read" | "session.grokMaintenance.apply" => {
            return Box::pin(acp_session::grok_maintenance::handle_request(
                client, state, request,
            ))
            .await;
        }
        "session.museMaintenance.read" => {
            return muse_maintenance::handle_request(client, state, request).await;
        }
        "session.museFeedback.preview" | "session.museFeedback.submit" => {
            return muse_feedback::handle_request(client, state, request).await;
        }
        "session.grokFeedback.preview" | "session.grokFeedback.submit" => {
            return grok_feedback::handle_request(client, state, request).await;
        }
        "session.museImport.preview" | "session.museImport.run" => {
            return muse_import::handle_request(client, state, request).await;
        }
        "session.grokImport.preview" | "session.grokImport.run" => {
            return Box::pin(acp_session::grok_import::handle_request(
                client, state, request,
            ))
            .await;
        }
        "session.privacy.read" | "session.privacy.set" => {
            // Boxed, so the dispatcher's own future stays small.
            return Box::pin(privacy::handle_request(client, state, request)).await;
        }
        "session.side.current"
        | "session.side.open"
        | "session.side.read"
        | "session.side.startTurn"
        | "session.side.cancelTurn"
        | "session.side.close"
        | "session.side.list"
        | "session.side.reopen"
        | "session.side.delete" => {
            return side_conversation::handle_request(client, state, request).await;
        }
        "nativeHistory.list"
        | "nativeHistory.read"
        | "nativeHistory.import"
        | "nativeHistory.delete"
        | "nativeHistory.deleteMany"
        | "nativeHistory.continue" => {
            return native_history::handle_request(client, state, request).await;
        }
        "review.list" | "review.prepare" | "review.request" | "review.stop" | "review.findings"
        | "review.return" | "review.next" | "review.freshness" => {
            return review::handle_request(client, state, request).await;
        }
        "usage.stats" | "usage.today" | "usageStats.reset" => {
            return usage_stats::handle_request(client, request).await;
        }
        "agent.permissions.read" | "agent.permissions.change" | "agent.permissions.directory" => {
            return claude_permissions::handle_request(client, request).await;
        }
        "agent.permissions.check" => return codex_permissions::handle_check(client, request).await,
        "session.directories.read" | "session.directories.change" => {
            return session_directories::handle_request(client, state, request).await;
        }
        "session.memoryFiles.read"
        | "session.memoryFiles.readFile"
        | "session.memoryFiles.writeFile"
        | "session.memoryFiles.setAutoMemory"
        | "session.memoryFiles.deleteNote" => {
            return memory_files::handle_request(client, state, request).await;
        }
        // The desktop's tools changed while connected (the Windows tool's
        // switch): conversations started from now are offered what it says.
        "desktop.capabilities" => {
            let capabilities: synchord_protocol::DesktopClientCapabilities =
                match serde_json::from_value(request.params) {
                    Ok(capabilities) => capabilities,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            state.browser_tools.store(
                capabilities.browser_tools_v1,
                std::sync::atomic::Ordering::Relaxed,
            );
            state.windows_tools.store(
                capabilities.windows_tools_v1,
                std::sync::atomic::Ordering::Relaxed,
            );
            antigravity_server::browser::offer(capabilities.agent_browser_v1);
            client
                .respond_success(request.id, serde_json::json!({}))
                .await?;
        }
        "agentd.initialize" => {
            let params: synchord_protocol::AgentdInitializeParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            if !service_identity::initialize(client, state, request.id.clone(), &params).await? {
                return Ok(true);
            }
            if let Err(error) =
                native_history::configure_locations(state, params.native_history_locations)
            {
                client.respond_error(request.id, -32602, error).await?;
                return Ok(true);
            }
            state.browser_tools.store(
                params.client_capabilities.browser_tools_v1,
                std::sync::atomic::Ordering::Relaxed,
            );
            state.windows_tools.store(
                params.client_capabilities.windows_tools_v1,
                std::sync::atomic::Ordering::Relaxed,
            );
            antigravity_server::browser::offer(params.client_capabilities.agent_browser_v1);
            client.bind_service_scope(
                state.service.scope.clone(),
                params.require_service_scope == Some(true),
            )?;
            let response = AgentdInitializeResponse {
                protocol_version: synchord_protocol::PROTOCOL_VERSION,
                service: Some(state.service.clone()),
                capabilities: AgentdCapabilities {
                    bidirectional_rpc: true,
                    service_scope_v1: Some(state.service_scope_available),
                    usage_stats_reset: Some(true),
                    native_history_agents: native_history::agents(),
                    native_history: native_history::offers(state),
                    team_leads: team::AGENTS.to_vec(),
                },
            };
            client
                .respond_success(request.id, serde_json::to_value(response)?)
                .await?;
        }
        "system.probe" => {
            let params: PingParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let result = client
                .call("client.ping", serde_json::to_value(params)?)
                .await?;
            client.respond_success(request.id, result).await?;
        }
        "agent.startOptions" => return session_start::request(client, request).await,
        "agent.codexSandbox.readiness" | "agent.codexSandbox.setupStart" => {
            return Box::pin(codex_session::windows_sandbox::handle_request(
                client, request,
            ))
            .await;
        }
        "folder.list" => return folder_list::request(client, request).await,
        "agent.list" => {
            let params = match serde_json::from_value::<ListAgentsParams>(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let root = state.durable_store.lock().await.root().to_path_buf();
            let saved = params
                .cached
                .unwrap_or(false)
                .then(|| agent_registry::saved_discovery(&root))
                .flatten();
            let response = match saved {
                Some((agents, at)) => ListAgentsResponse {
                    agents,
                    cached_at_unix_ms: Some(at),
                },
                None => {
                    let agents = agent_registry::discover_agents().await;
                    agent_registry::save_discovery(&root, &agents);
                    ListAgentsResponse {
                        agents,
                        cached_at_unix_ms: None,
                    }
                }
            };
            client
                .respond_success(request.id, serde_json::to_value(response)?)
                .await?;
        }
        "agent.extensions"
        | "agent.extension.apply"
        | "agent.mcp.add"
        | "agent.plugins.catalog"
        | "agent.plugin.install"
        | "agent.plugin.options"
        | "agent.plugin.configure"
        | "agent.plugin.installFolder"
        | "agent.plugin.import"
        | "agent.plugin.marketplace"
        | "agent.plugins.reload" => {
            return agent_extensions::rpc::handle_request(
                client.clone(),
                Arc::clone(state),
                request,
            )
            .await;
        }
        "agent.health" => {
            let params = match serde_json::from_value::<CheckAgentsHealthParams>(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let root = state.durable_store.lock().await.root().to_path_buf();
            let response = CheckAgentsHealthResponse {
                agents: agent_health::check_agents_health(params.agents.as_deref(), root).await,
            };
            client
                .respond_success(request.id, serde_json::to_value(response)?)
                .await?;
        }
        "agent.useAllowanceReset" => {
            let params = match serde_json::from_value::<synchord_protocol::UseAllowanceResetParams>(
                request.params,
            ) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            match agent_health::use_allowance_reset(params.agent, params.reset_id).await {
                Ok(outcome) => {
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(synchord_protocol::UseAllowanceResetResponse {
                                outcome,
                            })?,
                        )
                        .await?
                }
                Err(message) => client.respond_error(request.id, -32000, message).await?,
            }
        }
        "agent.update.check" | "agent.update.status" => {
            let params: synchord_protocol::AgentUpdateParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let snapshot = if request.method == "agent.update.check" {
                let _lifecycle = state.session_lifecycle.lock().await;
                state.agent_updater.check(params.target).await
            } else {
                state.agent_updater.snapshot(params.target).await
            };
            client
                .respond_success(request.id, serde_json::to_value(snapshot)?)
                .await?;
        }
        "agent.update.apply" => {
            let params: synchord_protocol::ApplyAgentUpdateParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let _lifecycle = state.session_lifecycle.lock().await;
            let _terminal_lifecycle = state.terminal_lifecycle.lock().await;
            prune_inactive_terminals(state).await;
            let snapshot =
                match agent_update_blocker(state, agent_update::agent(params.target)).await {
                    Some(issue) => state.agent_updater.reject(params.target, issue).await,
                    None => {
                        state
                            .agent_updater
                            .apply(params.target, &params.check_id)
                            .await
                    }
                };
            client
                .respond_success(request.id, serde_json::to_value(snapshot)?)
                .await?;
        }
        "agent.update.rollback" => {
            let params: synchord_protocol::AgentUpdateParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let _lifecycle = state.session_lifecycle.lock().await;
            let _terminal_lifecycle = state.terminal_lifecycle.lock().await;
            prune_inactive_terminals(state).await;
            let snapshot =
                match agent_update_blocker(state, agent_update::agent(params.target)).await {
                    Some(issue) => state.agent_updater.reject(params.target, issue).await,
                    None => state.agent_updater.rollback(params.target).await,
                };
            client
                .respond_success(request.id, serde_json::to_value(snapshot)?)
                .await?;
        }
        "grok.update.check" | "grok.update.status" => {
            if let Err(error) =
                serde_json::from_value::<synchord_protocol::GrokUpdateParams>(request.params)
            {
                client
                    .respond_error(request.id, -32602, format!("invalid params: {error}"))
                    .await?;
                return Ok(true);
            }
            let snapshot = if request.method == "grok.update.check" {
                let _lifecycle = state.session_lifecycle.lock().await;
                state.grok_updater.check().await
            } else {
                state.grok_updater.snapshot().await
            };
            client
                .respond_success(request.id, serde_json::to_value(snapshot)?)
                .await?;
        }
        "grok.update.apply" => {
            let params: synchord_protocol::ApplyGrokUpdateParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let _lifecycle = state.session_lifecycle.lock().await;
            let _terminal_lifecycle = state.terminal_lifecycle.lock().await;
            prune_inactive_terminals(state).await;
            let snapshot =
                match agent_update_blocker(state, synchord_protocol::AgentKind::Grok).await {
                    Some(issue) => state.grok_updater.reject(issue).await,
                    None => state.grok_updater.apply(&params.check_id).await,
                };
            client
                .respond_success(request.id, serde_json::to_value(snapshot)?)
                .await?;
        }
        "agent.auth.start" => {
            let params: StartAgentAuthParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let _lifecycle = state.session_lifecycle.lock().await;
            let _terminal_lifecycle = state.terminal_lifecycle.lock().await;
            prune_inactive_sessions(state).await;
            prune_inactive_terminals(state).await;
            if (params.agent == synchord_protocol::AgentKind::Grok
                && state.grok_updater.installing().await)
                || state.agent_updater.installing(params.agent).await
            {
                client
                    .respond_error(
                        request.id,
                        -32017,
                        "This Agent is updating; wait before changing authentication",
                    )
                    .await?;
                return Ok(true);
            }
            let mut live = Vec::new();
            for (id, session) in session_handles(state).await {
                if session.agent().id == params.agent
                    && runtime_is_live(&session.snapshot().await.runtime)
                {
                    live.push(id);
                }
            }
            if (!live.is_empty() && params.close_live != Some(true))
                || state
                    .launching
                    .lock()
                    .await
                    .values()
                    .any(|agent| *agent == params.agent)
            {
                client.respond_error(request.id, -32015,
                    "close this Agent's live sessions before changing its authentication; wait for conversations still opening").await?;
                return Ok(true);
            }
            if state
                .auth_terminals
                .lock()
                .await
                .values()
                .any(|agent| *agent == params.agent)
            {
                client
                    .respond_error(
                        request.id,
                        -32016,
                        "an authentication terminal is already open for this Agent",
                    )
                    .await?;
                return Ok(true);
            }
            if state.terminals.lock().await.len() >= MAX_SERVICE_TERMINALS {
                client
                    .respond_error(
                        request.id,
                        -32016,
                        "terminal capacity is full; close an existing terminal before authenticating",
                    )
                    .await?;
                return Ok(true);
            }
            let prepared = match agent_auth::prepare(
                params.agent,
                params.action,
                params.cols,
                params.rows,
                params.paste_code == Some(true),
            )
            .await
            {
                Ok(prepared) => prepared,
                Err(error) => {
                    client.respond_error(request.id, -32014, error).await?;
                    return Ok(true);
                }
            };
            // All refusals above precede the first close. Both lifecycle locks
            // remain held: no launch, updater or terminal can enter between
            // preflight, releasing the Agent's account and starting its login.
            for id in live {
                close_session_terminals_locked(state, &id).await;
                conversation_titles::stop(&id);
                state
                    .idle_since
                    .lock()
                    .expect("idle lock poisoned")
                    .remove(&id);
                let session = state.sessions.lock().await.remove(&id);
                if let Some(session) = session {
                    session.close_and_wait().await;
                }
            }
            match prepared.start(params.cols, params.rows).await {
                Ok(started) => {
                    if params.paste_code == Some(true) {
                        started.terminal.prepare_plain_text_client();
                    }
                    let terminal_id = TerminalId::new();
                    state.terminals.lock().await.insert(
                        terminal_id.clone(),
                        ManagedTerminal {
                            terminal: started.terminal.clone(),
                            owner: None,
                        },
                    );
                    state
                        .auth_terminals
                        .lock()
                        .await
                        .insert(terminal_id.clone(), params.agent);
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(StartAgentAuthResponse {
                                terminal_id: terminal_id.clone(),
                                title: started.title,
                            })?,
                        )
                        .await?;
                    if let Err(error) = started
                        .terminal
                        .start_pumps(client.clone(), terminal_id.clone())
                    {
                        eprintln!("failed to start auth terminal {terminal_id}: {error}");
                        state.terminals.lock().await.remove(&terminal_id);
                        state.auth_terminals.lock().await.remove(&terminal_id);
                        let _ = started.terminal.close().await;
                    }
                }
                Err(error) => {
                    client.respond_error(request.id, -32014, error).await?;
                }
            }
        }
        "state.snapshot" => {
            if let Err(error) = serde_json::from_value::<GetDurableStateParams>(request.params) {
                client
                    .respond_error(request.id, -32602, format!("invalid params: {error}"))
                    .await?;
                return Ok(true);
            }
            let mut response = state.durable_store.lock().await.snapshot();
            let links = state.teams.links();
            for session in &mut response.sessions {
                session.team_lead = links.get(&session.session_id).cloned();
            }
            client
                .respond_success(request.id, serde_json::to_value(response)?)
                .await?;
        }
        "session.readToolImage" => {
            let params: ReadToolImageParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let result = {
                let store = state.durable_store.lock().await;
                if !store.contains_session(&params.session_id) {
                    client
                        .respond_error(request.id, -32004, "durable session not found")
                        .await?;
                    return Ok(true);
                }
                tool_images::ToolImageStore::new(store.root(), &params.session_id)
                    .read(&params.image_id)
            };
            match result {
                Ok(image) => {
                    client
                        .respond_success(request.id, serde_json::to_value(image)?)
                        .await?
                }
                Err(error) => {
                    client
                        .respond_error(
                            request.id,
                            -32022,
                            format!("cannot read tool image: {error}"),
                        )
                        .await?
                }
            }
        }
        "session.searchOccurrences" | "session.readSearchWindow" => {
            return conversation_search::request(client, state, request).await;
        }
        "session.export" => {
            return conversation_export::handle_request(client, state, request).await;
        }
        "session.changeDirectory" => {
            return Box::pin(conversation_directory::handle_request(
                client, state, request,
            ))
            .await;
        }
        "session.events" => {
            let params: ReadSessionEventsParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let looked_up = {
                let store = state.durable_store.lock().await;
                store
                    .session(&params.session_id)
                    .map(|stored| (store.root().to_path_buf(), stored.agent))
            };
            let Some((root, agent)) = looked_up else {
                client
                    .respond_error(request.id, -32004, "durable session not found")
                    .await?;
                return Ok(true);
            };
            match event_journal::EventJournal::read_passive_with_turn_limit(
                &root,
                &params.session_id,
                params.after_seq,
                params.latest_turns,
            ) {
                Ok((mut page, earlier_turns_omitted)) => {
                    // Openings journaled before classification still name the
                    // tool in the title. The file stays as stored.
                    if agent == synchord_protocol::AgentKind::Grok {
                        acp_session::fill_grok_journaled_kinds(&mut page.events);
                    }
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(ReadSessionEventsResponse {
                                events: page.events,
                                has_more: page.has_more,
                                snapshot_seq: page.snapshot_seq,
                                compacted_prefix_omitted: page.compacted_prefix_omitted,
                                snapshot: page.snapshot,
                                earlier_turns_omitted,
                            })?,
                        )
                        .await?;
                }
                Err(error) => {
                    client
                        .respond_error(request.id, -32021, error.to_string())
                        .await?;
                }
            }
        }
        "settings.update" => {
            let params: UpdateUserSettingsParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            match state
                .durable_store
                .lock()
                .await
                .update_settings(params.settings)
            {
                Ok(settings) => {
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(UpdateUserSettingsResponse { settings })?,
                        )
                        .await?;
                }
                Err(error) => {
                    client
                        .respond_error(request.id, -32020, error.to_string())
                        .await?;
                }
            }
        }
        "session.create" => {
            let params: CreateSessionParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            match create_session_with_access(state, client, params, None, false).await {
                Ok(response) => {
                    client
                        .respond_success(request.id, serde_json::to_value(response)?)
                        .await?;
                }
                Err(refusal) => client.respond_error_object(request.id, refusal.0).await?,
            }
        }
        "session.open" => {
            let result = match serde_json::from_value::<OpenSessionParams>(request.params) {
                Ok(params) => session_open::open(state, client, params, false).await,
                Err(error) => Err((-32602, format!("invalid params: {error}"))),
            };
            match result {
                Ok(response) => {
                    client
                        .respond_success(request.id, serde_json::to_value(response)?)
                        .await?
                }
                Err((code, message)) => client.respond_error(request.id, code, message).await?,
            }
        }
        "session.update" => {
            let params: UpdateDurableSessionParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            // Only `derived` is a client's to say of a title; with nothing
            // said it is the person's own.
            let derived = match params.title_source {
                None | Some(synchord_protocol::SessionTitleSource::User) => false,
                Some(synchord_protocol::SessionTitleSource::Derived) => true,
                Some(_) => {
                    client
                        .respond_error(
                            request.id,
                            -32602,
                            "invalid params: a client's title is the person's or derived",
                        )
                        .await?;
                    return Ok(true);
                }
            };
            // First words are Synchord's own stopgap, not a name for the
            // Agent's session: renaming that would make them the person's
            // there (Muse Code records a rename as `source: user`).
            let title = params.title.clone().filter(|_| !derived);
            // Filing rides the same call: it is applied after any title or
            // flag change, under the same lock, and never moves the folder
            // the conversation runs in.
            let (organization_project, organization_section, clear_section) = (
                params.project_id.clone(),
                params.section_id.clone(),
                params.clear_section,
            );
            let has_organization =
                organization_project.is_some() || organization_section.is_some() || clear_section;
            let updated = {
                let mut store = state.durable_store.lock().await;
                let base = match (derived, params.title) {
                    (true, Some(first_words))
                        if !first_words.is_empty()
                            && params.favorite.is_none()
                            && params.archived.is_none()
                            && !has_organization =>
                    {
                        store.derive_session_title(&params.session_id, first_words)
                    }
                    (true, _) => Err(persistence::DurableStoreError::Invalid(
                        "a derived title is sent alone and is not empty".to_owned(),
                    )),
                    (false, title) => {
                        // An organization-only call files without touching
                        // the record's activity time; anything else keeps
                        // the established update.
                        if !has_organization
                            || title.is_some()
                            || params.favorite.is_some()
                            || params.archived.is_some()
                        {
                            store.update_session(
                                &params.session_id,
                                title,
                                params.favorite,
                                params.archived,
                            )
                        } else {
                            store
                                .snapshot()
                                .sessions
                                .into_iter()
                                .find(|session| session.session_id == params.session_id)
                                .ok_or_else(|| {
                                    persistence::DurableStoreError::Invalid(
                                        "durable session not found".to_owned(),
                                    )
                                })
                        }
                    }
                };
                match (base, has_organization) {
                    (Ok(_), true) => store.update_session_organization(
                        &params.session_id,
                        organization_project,
                        organization_section,
                        clear_section,
                        None,
                    ),
                    (base, _) => base,
                }
            };
            match updated {
                Ok(mut session) => {
                    session.team_lead = state.teams.links().remove(&session.session_id);
                    client
                        .respond_success(request.id, serde_json::to_value(session)?)
                        .await?;
                    // A live conversation's Agent learns the name too, where it
                    // keeps one, so its own history reads the same. Synchord's
                    // title stands either way; a refusal is only logged.
                    let live = state.sessions.lock().await.get(&params.session_id).cloned();
                    if let (Some(live), Some(title)) = (live, title)
                        && !title.trim().is_empty()
                    {
                        tokio::spawn(async move {
                            if let Err(error) = live.rename_native(title.trim()).await {
                                eprintln!("agentd: {error}");
                            }
                        });
                    }
                }
                Err(error) => {
                    client
                        .respond_error(request.id, -32004, error.to_string())
                        .await?;
                }
            }
        }
        "session.focus" => {
            let params: synchord_protocol::FocusSessionParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            *state.focused.lock().expect("focus lock poisoned") = params.session_id;
            client
                .respond_success(request.id, serde_json::json!({}))
                .await?;
        }
        "session.close" => {
            let params: CloseSessionParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let closed = close_live_session(state, &params.session_id).await;
            client
                .respond_success(
                    request.id,
                    serde_json::to_value(CloseSessionResponse { closed })?,
                )
                .await?;
        }
        "project.add" => {
            let params: AddProjectParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            if !service_identity::project_request(
                client,
                state,
                request.id.clone(),
                params.environment.as_ref(),
            )
            .await?
            {
                return Ok(true);
            }
            // A project is a folder the Agents will work in; a typo or a
            // folder that has gone would only fail later, in a conversation.
            let is_folder = tokio::fs::metadata(params.workspace_path.as_str())
                .await
                .is_ok_and(|metadata| metadata.is_dir());
            if !is_folder {
                client
                    .respond_error(
                        request.id,
                        -32602,
                        format!("{} is not a folder", params.workspace_path.as_str()),
                    )
                    .await?;
                return Ok(true);
            }
            if let Err(reason) = project_details::validate_selection(
                &params.workspace_path,
                params.name.as_deref(),
                params.folders.as_deref(),
                params.worktree_setup.as_ref(),
            ) {
                client.respond_error(request.id, -32602, reason).await?;
                return Ok(true);
            }
            let mut store = state.durable_store.lock().await;
            match store.touch_project(&params.workspace_path).and_then(|id| {
                if params.name.is_some()
                    || params.folders.is_some()
                    || params.worktree_setup.is_some()
                {
                    store
                        .update_project(&id, params.name, params.folders, params.worktree_setup)
                        .map(Some)
                } else {
                    Ok(store.project(&params.workspace_path))
                }
            }) {
                Ok(Some(project)) => {
                    drop(store);
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(AddProjectResponse { project })?,
                        )
                        .await?;
                }
                Ok(None) => {
                    drop(store);
                    client
                        .respond_error(
                            request.id,
                            INTERNAL_ERROR,
                            "the project was not kept".to_owned(),
                        )
                        .await?;
                }
                Err(error) => {
                    drop(store);
                    client
                        .respond_error(request.id, INTERNAL_ERROR, error.to_string())
                        .await?;
                }
            }
        }
        "project.update" => {
            return project_details::handle_update(client, state, request).await;
        }
        "project.remove" => {
            let params: RemoveProjectParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let removed = state
                .durable_store
                .lock()
                .await
                .remove_project(&params.workspace_path);
            match removed {
                Ok(removed) => {
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(RemoveProjectResponse { removed })?,
                        )
                        .await?;
                }
                Err(error) => {
                    client
                        .respond_error(request.id, INVALID_REQUEST, error.to_string())
                        .await?;
                }
            }
        }
        "session.delete" => {
            let params: DeleteSessionParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            if let Some(reason) =
                relocation::refusal(state.durable_store.lock().await.root(), &params.session_id)
            {
                client.respond_error(request.id, -32046, reason).await?;
                return Ok(true);
            }
            // One being opened is started outside the lifecycle lock and
            // would be listed again when it is up: it is deleted once open.
            if state
                .launching
                .lock()
                .await
                .contains_key(&params.session_id)
            {
                client
                    .respond_error(request.id, -32002, OPENING_REFUSAL.to_owned())
                    .await?;
                return Ok(true);
            }
            let _lifecycle = state.session_lifecycle.lock().await;
            if let Some(reason) = state
                .durable_store
                .lock()
                .await
                .attached_refusal(&params.session_id)
            {
                client.respond_error(request.id, -32000, reason).await?;
                return Ok(true);
            }
            let attached = state
                .durable_store
                .lock()
                .await
                .session(&params.session_id)
                .is_some_and(|s| s.attached_to.is_some());
            if !state
                .durable_store
                .lock()
                .await
                .contains_session(&params.session_id)
            {
                match saved_sides::legacy::parent_of(state, &params.session_id).await {
                    Ok(Some(parent)) => {
                        match saved_sides::legacy::delete(state, &parent, &params.session_id).await
                        {
                            Ok(response) => {
                                client
                                    .respond_success(request.id, serde_json::to_value(response)?)
                                    .await?
                            }
                            Err((code, reason)) => {
                                client.respond_error(request.id, code, reason).await?
                            }
                        }
                        return Ok(true);
                    }
                    Err((code, reason)) => {
                        client.respond_error(request.id, code, reason).await?;
                        return Ok(true);
                    }
                    Ok(None) => {}
                }
            }
            if attached {
                match saved_sides::delete(state, &params.session_id).await {
                    Ok(response) => {
                        client
                            .respond_success(request.id, serde_json::to_value(response)?)
                            .await?
                    }
                    Err((code, reason)) => client.respond_error(request.id, code, reason).await?,
                }
                return Ok(true);
            }
            if let Some(reason) =
                relocation::refusal(state.durable_store.lock().await.root(), &params.session_id)
            {
                client.respond_error(request.id, -32046, reason).await?;
                return Ok(true);
            }
            if state.teams.record_exists(&params.session_id) {
                team::forget_lead(state, &params.session_id).await;
            }
            // The conversations opening now: their files are kept by the
            // sweep that follows the delete, and this one is not among them.
            let opening = state
                .launching
                .lock()
                .await
                .keys()
                .cloned()
                .collect::<Vec<_>>();
            if opening.contains(&params.session_id) {
                client
                    .respond_error(request.id, -32002, OPENING_REFUSAL.to_owned())
                    .await?;
                return Ok(true);
            }

            conversation_titles::stop(&params.session_id);
            if let Some(session) = state.sessions.lock().await.remove(&params.session_id) {
                session.close_and_wait().await;
            }
            close_session_terminals(state, &params.session_id).await;
            // A head's own worktree goes with it.
            team::forget_head(state, &params.session_id).await;
            let deleted = session_deletion::delete_saved(state, &params.session_id, &opening).await;
            match deleted {
                Ok(response) => {
                    client
                        .respond_success(request.id, serde_json::to_value(response)?)
                        .await?;
                }
                Err(error) => {
                    client
                        .respond_error(request.id, INTERNAL_ERROR, error.to_string())
                        .await?;
                }
            }
        }
        "turn.start" => {
            let params: StartTurnParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            match start_turn_with_mentions_and_action(
                state,
                &params.session_id,
                params.prompt,
                params.attachments,
                params.skill,
                params.mentions,
                TurnSource::User,
                params.model_for_turn.map(TurnStartAction::UseModel),
            )
            .await
            {
                Ok(turn_id) => {
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(StartTurnResponse { turn_id })?,
                        )
                        .await?;
                }
                Err(TurnStartRefusal { code, message }) => {
                    client.respond_error(request.id, code, message).await?;
                }
            }
        }
        "turn.readQueuedAttachments" => {
            return followups::read_queued(client, state, request).await;
        }
        "turn.enqueue" => {
            let params: EnqueuePromptParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let _lifecycle = state.session_lifecycle.lock().await;
            let skill = if let Some(reference) = params.skill {
                let session = state.sessions.lock().await.get(&params.session_id).cloned();
                let resolved = match session {
                    Some(session) => session.resolve_skill(Some(reference)).await,
                    None => Err("The selected skill requires its live conversation.".into()),
                };
                match resolved {
                    Ok(skill) => skill.map(|s| s.invocation()),
                    Err(error) => {
                        client.respond_error(request.id, -32602, error).await?;
                        return Ok(true);
                    }
                }
            } else {
                None
            };
            if skill.is_none()
                && let Some(refusal) =
                    queued_command_refusal(state, &params.session_id, &params.prompt).await
            {
                client.respond_error(request.id, -32602, refusal).await?;
                return Ok(true);
            }
            if !params.attachments.is_empty()
                && let Err(error) = followups::validate_queue(
                    state,
                    &params.session_id,
                    if skill.is_some() { "" } else { &params.prompt },
                    &params.attachments,
                )
                .await
            {
                client.respond_error(request.id, -32602, error).await?;
                return Ok(true);
            }
            if !params.mentions.is_empty()
                && let Err(error) = followups::validate_queued_mentions(
                    state,
                    &params.session_id,
                    &params.prompt,
                    skill.is_some(),
                    &params.mentions,
                )
                .await
            {
                client.respond_error(request.id, -32602, error).await?;
                return Ok(true);
            }
            let queued = state
                .durable_store
                .lock()
                .await
                .enqueue_prompt_with_attachments_and_mentions(
                    &params.session_id,
                    params.prompt,
                    skill,
                    params.attachments,
                    params.mentions,
                );
            match queued {
                Ok(queued) => {
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(PromptQueueResponse { queued })?,
                        )
                        .await?;
                }
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, error.to_string())
                        .await?;
                }
            }
        }
        "turn.unqueue" => {
            let params: UnqueuePromptParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let queued = state
                .durable_store
                .lock()
                .await
                .unqueue_prompt(&params.session_id, &params.queued_id);
            match queued {
                Ok(queued) => {
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(PromptQueueResponse { queued })?,
                        )
                        .await?;
                }
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, error.to_string())
                        .await?;
                }
            }
        }
        "turn.moveQueued" => {
            let params: MoveQueuedPromptParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let queued = state.durable_store.lock().await.move_queued_prompt(
                &params.session_id,
                &params.queued_id,
                params.direction == QueueMove::Up,
            );
            match queued {
                Ok(queued) => {
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(PromptQueueResponse { queued })?,
                        )
                        .await?;
                }
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, error.to_string())
                        .await?;
                }
            }
        }
        "turn.editQueued" => {
            let params: EditQueuedPromptParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            // A queued skill's text is its arguments, never a command.
            let (holds_skill, holds_mentions) = state
                .durable_store
                .lock()
                .await
                .snapshot()
                .sessions
                .iter()
                .find(|saved| saved.session_id == params.session_id)
                .and_then(|saved| {
                    saved
                        .queued_prompts
                        .iter()
                        .find(|queued| queued.id == params.queued_id)
                })
                .map_or((false, false), |queued| {
                    (queued.skill.is_some(), !queued.mentions.is_empty())
                });
            if !holds_skill
                && let Some(refusal) =
                    queued_command_refusal(state, &params.session_id, &params.prompt).await
            {
                client.respond_error(request.id, -32602, refusal).await?;
                return Ok(true);
            }
            if let Some(attachments) = &params.attachments
                && !attachments.is_empty()
                && let Err(error) = followups::validate_queue(
                    state,
                    &params.session_id,
                    if holds_skill { "" } else { &params.prompt },
                    attachments,
                )
                .await
            {
                client.respond_error(request.id, -32602, error).await?;
                return Ok(true);
            }
            if let Some(mentions) = &params.mentions {
                if !mentions.is_empty()
                    && let Err(error) = followups::validate_queued_mentions(
                        state,
                        &params.session_id,
                        &params.prompt,
                        holds_skill,
                        mentions,
                    )
                    .await
                {
                    client.respond_error(request.id, -32602, error).await?;
                    return Ok(true);
                }
            } else if holds_mentions
                && let Err(error) =
                    followups::validate_prompt_with_mentions(&params.prompt, holds_skill)
            {
                client.respond_error(request.id, -32602, error).await?;
                return Ok(true);
            }
            let queued = state
                .durable_store
                .lock()
                .await
                .edit_queued_prompt_with_attachments_and_mentions(
                    &params.session_id,
                    &params.queued_id,
                    params.prompt,
                    params.attachments,
                    params.mentions,
                );
            match queued {
                Ok(queued) => {
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(PromptQueueResponse { queued })?,
                        )
                        .await?;
                }
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, error.to_string())
                        .await?;
                }
            }
        }
        "turn.steerQueued" => {
            let params: SteerQueuedPromptParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            let Some(session) = session else {
                client
                    .respond_error(request.id, -32001, "session not found")
                    .await?;
                return Ok(true);
            };
            let taken = state
                .durable_store
                .lock()
                .await
                .take_queued_prompt(&params.session_id, &params.queued_id);
            let (taken, at, queued) = match taken {
                Ok(Some(taken)) => taken,
                // Already gone -- drained into a turn, or removed from another
                // window. Not a failure: the queue is simply what it is now.
                Ok(None) => {
                    let queued = state
                        .durable_store
                        .lock()
                        .await
                        .unqueue_prompt(&params.session_id, &params.queued_id)
                        .unwrap_or_default();
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(PromptQueueResponse { queued })?,
                        )
                        .await?;
                    return Ok(true);
                }
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, error.to_string())
                        .await?;
                    return Ok(true);
                }
            };
            match followups::steer_queued(
                state,
                &session,
                &params.session_id,
                &params.turn_id,
                &taken,
            )
            .await
            {
                Ok(true) => {
                    followups::release(state, &params.session_id, &taken).await;
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(PromptQueueResponse { queued })?,
                        )
                        .await?;
                }
                // Refused or failed: nothing was injected, so putting it back
                // where it was cannot duplicate it and does not reorder the
                // queue the user is looking at.
                other => {
                    let restored = state.durable_store.lock().await.restore_queued_prompt(
                        &params.session_id,
                        taken,
                        at,
                    );
                    let message = match other {
                        Ok(_) => "the Agent no longer has this turn active".to_owned(),
                        Err(error) => error,
                    };
                    let message = match restored {
                        Ok(_) => message,
                        Err(restore_error) => format!(
                            "{message} (the queued prompt could not be restored either: {restore_error})"
                        ),
                    };
                    client.respond_error(request.id, -32000, message).await?;
                }
            }
        }
        "turn.startNextQueued" => {
            let params: StartNextQueuedPromptParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            // Counted before the prompt leaves the queue, so a turn of
            // Synchord's cannot take its place in between.
            let _starting = TurnStarting::new(state, &params.session_id);
            let taken = state
                .durable_store
                .lock()
                .await
                .take_next_queued_prompt(&params.session_id);
            let (taken, queued) = match taken {
                Ok(Some((taken, queued))) => (taken, queued),
                // An empty queue is the ordinary answer, not a failure: the
                // Desktop asks after every turn and most turns queued nothing.
                Ok(None) => {
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(StartNextQueuedPromptResponse {
                                turn_id: None,
                                queued: Vec::new(),
                            })?,
                        )
                        .await?;
                    return Ok(true);
                }
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, error.to_string())
                        .await?;
                    return Ok(true);
                }
            };
            let bodies = followups::load(state, &params.session_id, &taken).await;
            let mentions = followups::load_mentions(state, &params.session_id, &taken).await;
            let started = match (bodies, mentions) {
                (Ok(bodies), Ok(mentions)) => {
                    start_turn_with_mentions_and_action(
                        state,
                        &params.session_id,
                        taken.prompt.clone(),
                        bodies,
                        taken.skill.as_ref().map(|s| s.reference.clone()),
                        mentions,
                        TurnSource::User,
                        None,
                    )
                    .await
                }
                (Err(message), _) | (_, Err(message)) => Err(TurnStartRefusal {
                    code: -32602,
                    message,
                }),
            };
            match started {
                Ok(turn_id) => {
                    followups::release(state, &params.session_id, &taken).await;
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(StartNextQueuedPromptResponse {
                                turn_id: Some(turn_id),
                                queued,
                            })?,
                        )
                        .await?;
                }
                Err(TurnStartRefusal { code, message }) => {
                    // No turn ran, so putting it back cannot duplicate it. The
                    // user keeps what they typed and sees why it did not go.
                    let restored = state.durable_store.lock().await.restore_queued_prompt(
                        &params.session_id,
                        taken,
                        0,
                    );
                    let message = match restored {
                        Ok(_) => message,
                        Err(restore_error) => format!(
                            "{message} (the queued prompt could not be restored either: {restore_error})"
                        ),
                    };
                    client.respond_error(request.id, code, message).await?;
                }
            }
        }
        "task.read" => {
            let params: synchord_protocol::ReadSessionTaskParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            match task_output::read(state, &params.session_id, &params.task_id).await {
                Ok(output) => {
                    client
                        .respond_success(request.id, serde_json::to_value(output)?)
                        .await?
                }
                Err(error) => client.respond_error(request.id, -32000, error).await?,
            }
        }
        "session.readToolOutput" => {
            let params: synchord_protocol::ReadToolOutputParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => match session
                    .read_tool_output(&params.tool_call_id, params.offset)
                    .await
                {
                    Ok(page) => {
                        client
                            .respond_success(request.id, serde_json::to_value(page)?)
                            .await?
                    }
                    Err(error) => client.respond_error(request.id, -32000, error).await?,
                },
                None => {
                    let result = {
                        let store = state.durable_store.lock().await;
                        store.contains_session(&params.session_id).then(|| {
                            tool_outputs::ToolOutputStore::new(store.root(), &params.session_id)
                                .read(&params.tool_call_id, params.offset)
                        })
                    };
                    match result {
                        Some(Ok(page)) => {
                            client
                                .respond_success(request.id, serde_json::to_value(page)?)
                                .await?
                        }
                        Some(Err(error)) => client.respond_error(request.id, -32000, error).await?,
                        None => {
                            client
                                .respond_error(request.id, -32001, "session not found")
                                .await?
                        }
                    }
                }
            }
        }
        "session.allowDeniedAction" => {
            let params: synchord_protocol::AllowDeniedActionParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => match session.allow_denied_action(&params.tool_call_id).await {
                    Ok(()) => {
                        client
                            .respond_success(request.id, serde_json::json!({}))
                            .await?
                    }
                    Err(error) => client.respond_error(request.id, -32000, error).await?,
                },
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?
                }
            }
        }
        "task.background" | "task.stop" | "task.pause" | "task.retry" | "task.resume"
        | "task.close" => {
            return Box::pin(task_control(client, state, request)).await;
        }
        "task.message" => {
            let params: synchord_protocol::MessageSessionTaskParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    match session.message_task(&params.task_id, &params.prompt).await {
                        Ok(accepted) => {
                            client
                                .respond_success(
                                    request.id,
                                    serde_json::to_value(
                                        synchord_protocol::SessionTaskControlResponse { accepted },
                                    )?,
                                )
                                .await?
                        }
                        Err(error) => client.respond_error(request.id, -32000, error).await?,
                    }
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?
                }
            }
        }
        "turn.cancel" => {
            let params: CancelTurnParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => match session.cancel_turn(&params.turn_id).await {
                    Ok(cancelled) => {
                        client
                            .respond_success(
                                request.id,
                                serde_json::to_value(CancelTurnResponse { cancelled })?,
                            )
                            .await?
                    }
                    Err(message) => client.respond_error(request.id, -32000, message).await?,
                },
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?;
                }
            }
        }
        "session.fork" => {
            let params: synchord_protocol::ForkSessionParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let source = params.session_id.clone();
            match fork_session(state, params).await {
                Ok(session) => {
                    // A fork reaches the folders its source was given.
                    let root = state.durable_store.lock().await.root().to_path_buf();
                    if let Err(error) =
                        session_directories::copy(&root, &source, &session.session_id)
                    {
                        eprintln!("agentd: the fork's folders were not copied: {error}");
                    }
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(synchord_protocol::ForkSessionResponse {
                                session,
                            })?,
                        )
                        .await?;
                }
                Err(message) => client.respond_error(request.id, -32000, message).await?,
            }
        }
        "session.setGoal" => {
            let params: synchord_protocol::SetSessionGoalParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            let Some(session) = session else {
                client
                    .respond_error(request.id, -32001, "session not found".to_owned())
                    .await?;
                return Ok(true);
            };
            match session.set_goal(params.action).await {
                Ok(goal) => {
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(synchord_protocol::SetSessionGoalResponse {
                                goal,
                            })?,
                        )
                        .await?;
                }
                Err(message) => client.respond_error(request.id, -32000, message).await?,
            }
        }
        "session.rewindFiles" => {
            let params: synchord_protocol::RewindFilesParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            let Some(session) = session else {
                client
                    .respond_error(request.id, -32001, "session not found".to_owned())
                    .await?;
                return Ok(true);
            };
            match session.rewind_files(&params.turn_id, params.dry_run).await {
                Ok(response) => {
                    client
                        .respond_success(request.id, serde_json::to_value(response)?)
                        .await?;
                }
                Err(message) => client.respond_error(request.id, -32000, message).await?,
            }
        }
        "session.rewindConversation" => {
            let params: synchord_protocol::RewindConversationParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            let Some(session) = session else {
                client
                    .respond_error(request.id, -32001, "session not found".to_owned())
                    .await?;
                return Ok(true);
            };
            // Muse Code goes back in a session of its own, which the
            // conversation moves onto. Boxed: opening an Agent is a large
            // future for this dispatcher to carry.
            let rewound = match &session {
                session::SessionHandle::MuseMsp(_) if !params.restore_files => {
                    Box::pin(muse_rewind::rewind(
                        state,
                        client,
                        &params.session_id,
                        &params.turn_id,
                    ))
                    .await
                }
                _ => {
                    session
                        .rewind_conversation(&params.turn_id, params.restore_files)
                        .await
                }
            };
            match rewound {
                Ok(response) => {
                    client
                        .respond_success(request.id, serde_json::to_value(response)?)
                        .await?;
                }
                Err(message) => client.respond_error(request.id, -32000, message).await?,
            }
        }
        "team.get" => {
            let params: synchord_protocol::ReadTeamParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            if !state
                .durable_store
                .lock()
                .await
                .contains_session(&params.session_id)
            {
                client
                    .respond_error(request.id, -32004, "durable session not found")
                    .await?;
                return Ok(true);
            }
            let team = team::team_snapshot(state, &params.session_id).await;
            client
                .respond_success(
                    request.id,
                    serde_json::to_value(synchord_protocol::TeamResponse { team })?,
                )
                .await?;
        }
        "team.configure" => {
            let params: synchord_protocol::ConfigureTeamParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            match team::configure(state, client, &params.session_id, params.settings).await {
                Ok(team) => {
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(synchord_protocol::TeamResponse { team })?,
                        )
                        .await?;
                }
                Err((code, message)) => client.respond_error(request.id, code, message).await?,
            }
        }
        "team.head" => {
            let params: synchord_protocol::ReadTeamHeadParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let root = state.durable_store.lock().await.root().to_path_buf();
            match team::head_detail(state, &root, &params.session_id, &params.head_session_id) {
                Ok(detail) => {
                    client
                        .respond_success(request.id, serde_json::to_value(detail)?)
                        .await?;
                }
                Err(message) => client.respond_error(request.id, -32602, message).await?,
            }
        }
        "team.stop" => {
            let params: synchord_protocol::StopTeamHeadsParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            match team::stop_heads(
                state,
                client,
                &params.session_id,
                params.head_session_id.as_ref(),
            )
            .await
            {
                Ok(stopped) => {
                    let team = team::team_snapshot(state, &params.session_id).await;
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(synchord_protocol::StopTeamHeadsResponse {
                                stopped,
                                team,
                            })?,
                        )
                        .await?;
                }
                Err(message) => client.respond_error(request.id, -32602, message).await?,
            }
        }
        "team.merge" => {
            let params: synchord_protocol::MergeTeamHeadParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let lead = params.session_id;
            match team::merge_kept_worktree(state, client, &lead, &params.head_session_id).await {
                Ok(merged) => {
                    let team = team::team_snapshot(state, &lead).await;
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(synchord_protocol::MergeTeamHeadResponse {
                                merged,
                                team,
                            })?,
                        )
                        .await?;
                }
                Err((code, message)) => client.respond_error(request.id, code, message).await?,
            }
        }
        "turn.steer" => {
            let params: SteerTurnParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let attachments = match followups::resolve(
                state,
                &params.session_id,
                params.attachments,
                &params.attachment_ids,
            )
            .await
            {
                Ok(attachments) => attachments,
                Err(error) => {
                    client.respond_error(request.id, -32602, error).await?;
                    return Ok(true);
                }
            };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => match followups::steer(
                    state,
                    &session,
                    SteerTurnParams {
                        attachments,
                        ..params
                    },
                )
                .await
                {
                    Ok(accepted) => {
                        client
                            .respond_success(
                                request.id,
                                serde_json::to_value(SteerTurnResponse { accepted })?,
                            )
                            .await?
                    }
                    Err(error) => client.respond_error(request.id, -32000, error).await?,
                },
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?
                }
            }
        }
        "session.setConfigOption" => {
            let params: SetSessionConfigOptionParams = match serde_json::from_value(request.params)
            {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            // An unattended run yields to a control change already in flight.
            let _changing = TurnStarting::new(state, &params.session_id);
            if state.schedules.owner(&params.session_id).is_some() {
                client.respond_error(request.id, -32021, "A scheduled run owns this conversation's temporary settings; stop it before changing them").await?;
                return Ok(true);
            }
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session)
                    if let Some(mode) = session.restart_mode(&params.config_id, &params.value) =>
                {
                    match restart_with_permission_mode(
                        state,
                        client,
                        &params.session_id,
                        mode,
                        false,
                    )
                    .await
                    {
                        Ok(config_options) => {
                            client
                                .respond_success(
                                    request.id,
                                    serde_json::to_value(SetSessionConfigOptionResponse {
                                        config_options,
                                    })?,
                                )
                                .await?;
                        }
                        Err((code, message)) => {
                            client.respond_error(request.id, code, message).await?;
                        }
                    }
                }
                Some(session) => match session
                    .set_config_option(params.config_id, params.value)
                    .await
                {
                    Ok(config_options) => {
                        client
                            .respond_success(
                                request.id,
                                serde_json::to_value(SetSessionConfigOptionResponse {
                                    config_options,
                                })?,
                            )
                            .await?;
                    }
                    Err(error) => {
                        client
                            .respond_error(request.id, -32002, error.to_string())
                            .await?;
                    }
                },
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?;
                }
            }
        }
        "session.quota" => {
            let params: synchord_protocol::ReadSessionQuotaParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    let response = synchord_protocol::ReadSessionQuotaResponse {
                        quota: session.quota(params.refresh).await,
                    };
                    client
                        .respond_success(request.id, serde_json::to_value(response)?)
                        .await?;
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?;
                }
            }
        }
        "session.skills" => {
            let params: synchord_protocol::SnapshotParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => match session.skills().await {
                    Ok(skills) => {
                        client
                            .respond_success(request.id, serde_json::to_value(skills)?)
                            .await?
                    }
                    Err(error) => client.respond_error(request.id, -32000, error).await?,
                },
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?
                }
            }
        }
        "session.snapshot" => {
            let params: SnapshotParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(session.snapshot().await)?,
                        )
                        .await?;
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?;
                }
            }
        }
        "workspace.listDirectory" => {
            let params: ListWorkspaceDirectoryParams = match serde_json::from_value(request.params)
            {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    let snapshot = session.snapshot().await;
                    match workspace::list_directory(
                        snapshot.workspace_path.as_str().into(),
                        params.directory,
                    )
                    .await
                    {
                        Ok(response) => {
                            client
                                .respond_success(request.id, serde_json::to_value(response)?)
                                .await?;
                        }
                        Err(error) => {
                            client
                                .respond_error(request.id, -32010, error.to_string())
                                .await?;
                        }
                    }
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?;
                }
            }
        }
        "workspace.readFile" => {
            let params: ReadWorkspaceFileParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    let snapshot = session.snapshot().await;
                    match workspace::read_file(
                        snapshot.workspace_path.as_str().into(),
                        params.path,
                        params.offset_bytes,
                        params.start_line,
                    )
                    .await
                    {
                        Ok(response) => {
                            client
                                .respond_success(request.id, serde_json::to_value(response)?)
                                .await?;
                        }
                        Err(error) => {
                            client
                                .respond_error(request.id, -32010, error.to_string())
                                .await?;
                        }
                    }
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?;
                }
            }
        }
        "workspace.searchFiles" => {
            let params: SearchWorkspaceFilesParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    let snapshot = session.snapshot().await;
                    match rpc_budget::run(
                        "workspace.searchFiles",
                        workspace::search_files(
                            snapshot.workspace_path.as_str().into(),
                            params.query,
                        ),
                    )
                    .await
                    {
                        Ok(response) => {
                            client
                                .respond_success(request.id, serde_json::to_value(response)?)
                                .await?;
                        }
                        Err(error) => {
                            client.respond_error(request.id, -32010, error).await?;
                        }
                    }
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?;
                }
            }
        }
        "workspace.suggestFiles" => {
            let params: synchord_protocol::SuggestWorkspaceFilesParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    let snapshot = session.snapshot().await;
                    match rpc_budget::run(
                        "workspace.suggestFiles",
                        workspace::suggest_files(
                            snapshot.workspace_path.as_str().into(),
                            params.query,
                        ),
                    )
                    .await
                    {
                        Ok(response) => {
                            client
                                .respond_success(request.id, serde_json::to_value(response)?)
                                .await?;
                        }
                        Err(error) => {
                            client.respond_error(request.id, -32010, error).await?;
                        }
                    }
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?;
                }
            }
        }
        "workspace.inspectPaths" => {
            let params: InspectWorkspacePathsParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    let snapshot = session.snapshot().await;
                    match workspace::inspect_paths(
                        snapshot.workspace_path.as_str().into(),
                        params.paths,
                    )
                    .await
                    {
                        Ok(response) => {
                            client
                                .respond_success(request.id, serde_json::to_value(response)?)
                                .await?;
                        }
                        Err(error) => {
                            client
                                .respond_error(request.id, -32010, error.to_string())
                                .await?;
                        }
                    }
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?;
                }
            }
        }
        "workspace.readImage" => {
            let params: ReadWorkspaceImageParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    let snapshot = session.snapshot().await;
                    match workspace::read_image(
                        snapshot.workspace_path.as_str().into(),
                        params.path,
                    )
                    .await
                    {
                        Ok(response) => {
                            client
                                .respond_success(request.id, serde_json::to_value(response)?)
                                .await?;
                        }
                        Err(error) => {
                            client
                                .respond_error(request.id, -32010, error.to_string())
                                .await?;
                        }
                    }
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?;
                }
            }
        }
        "workspace.previewFile" => {
            let params: synchord_protocol::PreviewWorkspaceFileParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    let snapshot = session.snapshot().await;
                    match workspace::preview_file(
                        snapshot.workspace_path.as_str().into(),
                        params.path,
                        params.sheet,
                    )
                    .await
                    {
                        Ok(response) => {
                            client
                                .respond_success(request.id, serde_json::to_value(response)?)
                                .await?;
                        }
                        Err(error) => {
                            client
                                .respond_error(request.id, -32010, error.to_string())
                                .await?;
                        }
                    }
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?;
                }
            }
        }
        "git.worktree.list" => {
            let params: ListManagedWorktreesParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let live = {
                // Listing is read-only, but take a coherent ownership snapshot so
                // concurrent close/open cannot change attribution mid-collection.
                let _lifecycle = state.session_lifecycle.lock().await;
                live_session_snapshots(state)
                    .await
                    .into_iter()
                    .map(|(id, snapshot)| (id, snapshot.workspace_path))
                    .collect::<Vec<_>>()
            };
            let root = state.durable_store.lock().await.root().to_path_buf();
            match rpc_budget::run("git.worktree.list", async {
                let listed = worktree::list(&root, &params.workspace_path, &live).await?;
                // For the start page's branch menu; unread, it offers none.
                let branches =
                    git::local_branches(std::path::Path::new(params.workspace_path.as_str()))
                        .await
                        .ok();
                Ok::<_, String>((listed, branches))
            })
            .await
            {
                Ok(((repository, worktrees), branches)) => {
                    let worktree_setup = project_details::worktree_setup_for_workspace(
                        &root,
                        params.workspace_path.as_str(),
                        repository.path.as_str(),
                    )
                    .ok()
                    .flatten();
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(ListManagedWorktreesResponse {
                                repository_path: repository.path,
                                repository_revision: repository.revision,
                                workspace_head: repository.head,
                                workspace_branch: repository.branch,
                                repository_dirty: repository.dirty,
                                staged_paths: repository.staged_paths,
                                unstaged_paths: repository.unstaged_paths,
                                untracked_paths: repository.untracked_paths,
                                worktreeinclude_rules: repository.worktreeinclude_rules,
                                worktreeinclude_paths: repository.worktreeinclude_paths,
                                worktreeinclude_error: repository.worktreeinclude_error,
                                worktree_setup,
                                worktrees,
                                branches,
                            })?,
                        )
                        .await?
                }
                Err(error) => git::ownership::respond(client, request.id, -32020, error).await?,
            }
        }
        "git.switchBranch" => {
            let params: SwitchWorkspaceBranchParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let _lifecycle = state.session_lifecycle.lock().await;
            let _mutation = state.git_mutation.lock().await;
            let at_work = live_session_snapshots(state)
                .await
                .into_iter()
                .filter(|(_, snapshot)| {
                    snapshot.runtime == synchord_protocol::SessionRuntimeState::Running
                })
                .map(|(_, snapshot)| snapshot.workspace_path)
                .collect::<Vec<_>>();
            let root = state.durable_store.lock().await.root().to_path_buf();
            match rpc_budget::run_with_hooks(
                "git.switchBranch",
                workspace_branch::switch(
                    &root,
                    &params.workspace_path,
                    &params.expected_repository_revision,
                    &params.branch,
                    &at_work,
                ),
            )
            .await
            {
                Ok(response) => {
                    client
                        .respond_success(request.id, serde_json::to_value(response)?)
                        .await?
                }
                Err(error) => git::ownership::respond(client, request.id, -32011, error).await?,
            }
        }
        "git.worktree.create" => {
            let params: CreateManagedWorktreeParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let root = state.durable_store.lock().await.root().to_path_buf();
            let registered = {
                let _lifecycle = state.session_lifecycle.lock().await;
                let _mutation = state.worktree_mutation.lock().await;
                let _git = state.git_mutation.lock().await;
                rpc_budget::run_with_hooks(
                    "git.worktree.create",
                    worktree::create_registered(
                        &root,
                        params.workspace_path,
                        &params.expected_repository_revision,
                        params.branch,
                        params.start_point,
                        params.source,
                        params.include_ignored_paths,
                    ),
                )
                .await
            };
            let response = match registered {
                Ok(worktree::CreatedManagedWorktree::Ready(response)) => Ok(*response),
                Ok(worktree::CreatedManagedWorktree::PendingSetup { carried, pending }) => {
                    let budget = rpc_budget::bounded_rpc_timeout() + pending.timeout_duration();
                    rpc_budget::run_with_timeout("git.worktree.create", budget, async {
                        let completed = pending.run().await;
                        let live = {
                            let _lifecycle = state.session_lifecycle.lock().await;
                            live_session_snapshots(state)
                                .await
                                .into_iter()
                                .map(|(id, snapshot)| (id, snapshot.workspace_path))
                                .collect::<Vec<_>>()
                        };
                        let _mutation = state.worktree_mutation.lock().await;
                        completed.into_create_response(&root, &live, carried).await
                    })
                    .await
                }
                Err(error) => Err(error),
            };
            match response {
                Ok(response) => {
                    client
                        .respond_success(request.id, serde_json::to_value(response)?)
                        .await?
                }
                Err(error) => git::ownership::respond(client, request.id, -32020, error).await?,
            }
        }
        "git.worktree.setup" => {
            let params: SetupManagedWorktreeParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let root = state.durable_store.lock().await.root().to_path_buf();
            let pending = {
                let _mutation = state.worktree_mutation.lock().await;
                rpc_budget::run(
                    "git.worktree.setup",
                    worktree::prepare_setup(&root, &params.id),
                )
                .await
            };
            let response = match pending {
                Ok(pending) => {
                    let budget = rpc_budget::bounded_rpc_timeout() + pending.timeout_duration();
                    rpc_budget::run_with_timeout("git.worktree.setup", budget, async {
                        let completed = pending.run().await;
                        let live = {
                            let _lifecycle = state.session_lifecycle.lock().await;
                            live_session_snapshots(state)
                                .await
                                .into_iter()
                                .map(|(id, snapshot)| (id, snapshot.workspace_path))
                                .collect::<Vec<_>>()
                        };
                        let _mutation = state.worktree_mutation.lock().await;
                        completed.into_setup_response(&root, &live).await
                    })
                    .await
                }
                Err(error) => Err(error),
            };
            match response {
                Ok(response) => {
                    client
                        .respond_success(request.id, serde_json::to_value(response)?)
                        .await?
                }
                Err(error) => git::ownership::respond(client, request.id, -32020, error).await?,
            }
        }
        "git.worktree.remove" => {
            let params: RemoveManagedWorktreeParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let _lifecycle = state.session_lifecycle.lock().await;
            let _mutation = state.worktree_mutation.lock().await;
            let live = live_session_snapshots(state)
                .await
                .into_iter()
                .map(|(id, snapshot)| (id, snapshot.workspace_path))
                .collect::<Vec<_>>();
            let root = state.durable_store.lock().await.root().to_path_buf();
            let folder = worktree::workspace_of(&root, &params.id).ok();
            match rpc_budget::run(
                "git.worktree.remove",
                worktree::remove(
                    &root,
                    &params.id,
                    &params.expected_revision,
                    params.delete_branch,
                    &live,
                ),
            )
            .await
            {
                Ok((removed, cleanup_error)) => {
                    if removed && let Some(folder) = &folder {
                        forget_worktree_project(state, folder).await;
                    }
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(RemoveManagedWorktreeResponse {
                                removed,
                                cleanup_error,
                            })?,
                        )
                        .await?
                }
                Err(error) => git::ownership::respond(client, request.id, -32020, error).await?,
            }
        }
        "git.worktree.planIntegration" => {
            let params: PlanManagedWorktreeIntegrationParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let _lifecycle = state.session_lifecycle.lock().await;
            let _mutation = state.worktree_mutation.lock().await;
            let live = live_session_snapshots(state)
                .await
                .into_iter()
                .map(|(id, snapshot)| (id, snapshot.workspace_path))
                .collect::<Vec<_>>();
            let root = state.durable_store.lock().await.root().to_path_buf();
            match rpc_budget::run(
                "git.worktree.planIntegration",
                worktree::plan_integration(&root, &params.id, &live),
            )
            .await
            {
                Ok(plan) => {
                    client
                        .respond_success(request.id, serde_json::to_value(plan)?)
                        .await?
                }
                Err(error) => git::ownership::respond(client, request.id, -32020, error).await?,
            }
        }
        "git.worktree.integrate" => {
            let params: IntegrateManagedWorktreeParams =
                match serde_json::from_value(request.params) {
                    Ok(params) => params,
                    Err(error) => {
                        client
                            .respond_error(request.id, -32602, format!("invalid params: {error}"))
                            .await?;
                        return Ok(true);
                    }
                };
            let _lifecycle = state.session_lifecycle.lock().await;
            let _mutation = state.worktree_mutation.lock().await;
            let _git = state.git_mutation.lock().await;
            let live = live_session_snapshots(state)
                .await
                .into_iter()
                .map(|(id, snapshot)| (id, snapshot.workspace_path))
                .collect::<Vec<_>>();
            let root = state.durable_store.lock().await.root().to_path_buf();
            let folder = worktree::workspace_of(&root, &params.id).ok();
            match rpc_budget::run_with_hooks(
                "git.worktree.integrate",
                worktree::integrate(
                    &root,
                    &params.id,
                    &params.expected_repository_revision,
                    &params.expected_worktree_revision,
                    params.remove_after_merge,
                    &live,
                ),
            )
            .await
            {
                Ok(response) => {
                    if response.removed
                        && let Some(folder) = &folder
                    {
                        forget_worktree_project(state, folder).await;
                    }
                    client
                        .respond_success(request.id, serde_json::to_value(response)?)
                        .await?
                }
                Err(error) => git::ownership::respond(client, request.id, -32020, error).await?,
            }
        }
        "git.status" => {
            let params: GetGitStatusParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let _mutation = state.git_mutation.lock().await;
            let root = state.durable_store.lock().await.root().to_path_buf();
            let extra_folders = session_directories::read(&root, &params.session_id);
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    let snapshot = session.snapshot().await;
                    match rpc_budget::run(
                        "git.status",
                        git::session_status(
                            snapshot.workspace_path,
                            extra_folders,
                            params.repository,
                        ),
                    )
                    .await
                    {
                        Ok(response) => {
                            client
                                .respond_success(request.id, serde_json::to_value(response)?)
                                .await?;
                        }
                        Err(error) => {
                            git::ownership::respond(client, request.id, -32011, error).await?;
                        }
                    }
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?;
                }
            }
        }
        "git.turnChanges" => {
            let params: GetTurnFileAttributionParams = match serde_json::from_value(request.params)
            {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let known = state
                .durable_store
                .lock()
                .await
                .session(&params.session_id)
                .is_some();
            if !known {
                client
                    .respond_error(request.id, -32001, "session not found")
                    .await?;
                return Ok(true);
            }
            let root = state.durable_store.lock().await.root().to_path_buf();
            match turn_attribution::read(&root, &params.session_id, &params.turn_id) {
                Ok(response) => {
                    client
                        .respond_success(request.id, serde_json::to_value(response)?)
                        .await?
                }
                Err(error) => client.respond_error(request.id, -32011, error).await?,
            }
        }
        "git.readDiff" => {
            let params: ReadGitDiffParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let root = state.durable_store.lock().await.root().to_path_buf();
            let extra_folders = session_directories::read(&root, &params.session_id);
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    let snapshot = session.snapshot().await;
                    match rpc_budget::run(
                        "git.readDiff",
                        git::session_read_diff(
                            snapshot.workspace_path,
                            extra_folders,
                            params.repository,
                            params.path,
                        ),
                    )
                    .await
                    {
                        Ok(response) => {
                            client
                                .respond_success(request.id, serde_json::to_value(response)?)
                                .await?;
                        }
                        Err(error) => {
                            git::ownership::respond(client, request.id, -32011, error).await?;
                        }
                    }
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?;
                }
            }
        }
        "git.history" => {
            let params: GetGitHistoryParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let root = state.durable_store.lock().await.root().to_path_buf();
            let extra_folders = session_directories::read(&root, &params.session_id);
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    let snapshot = session.snapshot().await;
                    match rpc_budget::run(
                        "git.history",
                        git::session_history(
                            snapshot.workspace_path,
                            extra_folders,
                            params.repository,
                        ),
                    )
                    .await
                    {
                        Ok(response) => {
                            client
                                .respond_success(request.id, serde_json::to_value(response)?)
                                .await?
                        }
                        Err(error) => {
                            git::ownership::respond(client, request.id, -32011, error).await?
                        }
                    }
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?
                }
            }
        }
        "git.mutate" => {
            let params: MutateGitParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let _lifecycle = state.session_lifecycle.lock().await;
            let _mutation = state.git_mutation.lock().await;
            if let Some(reason) =
                relocation::mutation_refusal(state, &params.session_id, params.repository.as_ref())
                    .await
            {
                client.respond_error(request.id, -32046, reason).await?;
                return Ok(true);
            }

            let root = state.durable_store.lock().await.root().to_path_buf();
            let extra_folders = session_directories::read(&root, &params.session_id);
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    let snapshot = session.snapshot().await;
                    if matches!(
                        params.kind,
                        GitMutationKind::RestoreWorktree
                            | GitMutationKind::RemoveUntracked
                            | GitMutationKind::SwitchBranch
                            | GitMutationKind::CreateBranch
                            | GitMutationKind::HardReset
                            | GitMutationKind::ForceCheckout
                            | GitMutationKind::RemoveUntrackedDir
                            | GitMutationKind::UndoDestructive
                    ) && snapshot.runtime == synchord_protocol::SessionRuntimeState::Running
                    {
                        client
                            .respond_error(
                                request.id,
                                -32011,
                                "cannot discard files or switch branches while a turn is running",
                            )
                            .await?;
                        return Ok(true);
                    }
                    match rpc_budget::run_with_hooks(
                        "git.mutate",
                        git::session_mutate(snapshot.workspace_path, extra_folders, params),
                    )
                    .await
                    {
                        Ok(response) => {
                            client
                                .respond_success(request.id, serde_json::to_value(response)?)
                                .await?
                        }
                        Err(error) => {
                            git::ownership::respond(client, request.id, -32011, error).await?
                        }
                    }
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?
                }
            }
        }
        "git.mutateHunk" => {
            let params: MutateGitHunkParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let _lifecycle = state.session_lifecycle.lock().await;
            let _mutation = state.git_mutation.lock().await;
            if let Some(reason) =
                relocation::mutation_refusal(state, &params.session_id, params.repository.as_ref())
                    .await
            {
                client.respond_error(request.id, -32046, reason).await?;
                return Ok(true);
            }

            let root = state.durable_store.lock().await.root().to_path_buf();
            let extra_folders = session_directories::read(&root, &params.session_id);
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    let snapshot = session.snapshot().await;
                    if params.action == Some(GitHunkAction::Discard)
                        && snapshot.runtime == synchord_protocol::SessionRuntimeState::Running
                    {
                        client
                            .respond_error(
                                request.id,
                                -32011,
                                "cannot discard hunks while a turn is running",
                            )
                            .await?;
                        return Ok(true);
                    }
                    match rpc_budget::run(
                        "git.mutateHunk",
                        git::session_mutate_hunk(snapshot.workspace_path, extra_folders, params),
                    )
                    .await
                    {
                        Ok(response) => {
                            client
                                .respond_success(request.id, serde_json::to_value(response)?)
                                .await?
                        }
                        Err(error) => {
                            git::ownership::respond(client, request.id, -32011, error).await?
                        }
                    }
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?
                }
            }
        }
        "git.discardHunk" => {
            let params: DiscardGitHunkParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let _lifecycle = state.session_lifecycle.lock().await;
            let _mutation = state.git_mutation.lock().await;
            if let Some(reason) =
                relocation::mutation_refusal(state, &params.session_id, params.repository.as_ref())
                    .await
            {
                client.respond_error(request.id, -32046, reason).await?;
                return Ok(true);
            }

            let root = state.durable_store.lock().await.root().to_path_buf();
            let extra_folders = session_directories::read(&root, &params.session_id);
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    let snapshot = session.snapshot().await;
                    if snapshot.runtime == synchord_protocol::SessionRuntimeState::Running {
                        client
                            .respond_error(
                                request.id,
                                -32011,
                                "cannot discard hunks while a turn is running",
                            )
                            .await?;
                        return Ok(true);
                    }
                    match rpc_budget::run(
                        "git.discardHunk",
                        git::session_discard_hunk(snapshot.workspace_path, extra_folders, params),
                    )
                    .await
                    {
                        Ok(response) => {
                            client
                                .respond_success(request.id, serde_json::to_value(response)?)
                                .await?
                        }
                        Err(error) => {
                            git::ownership::respond(client, request.id, -32011, error).await?
                        }
                    }
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?
                }
            }
        }
        "git.remoteStatus" => {
            let params: GetGitRemoteStatusParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let _mutation = state.git_mutation.lock().await;
            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    let snapshot = session.snapshot().await;
                    match rpc_budget::run(
                        "git.remoteStatus",
                        git::remote_status(
                            snapshot.workspace_path.as_str().into(),
                            params.remote,
                            params.base_branch,
                        ),
                    )
                    .await
                    {
                        Ok(response) => {
                            client
                                .respond_success(request.id, serde_json::to_value(response)?)
                                .await?
                        }
                        Err(error) => {
                            git::ownership::respond(client, request.id, -32011, error).await?
                        }
                    }
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?
                }
            }
        }
        "git.push" => {
            let params: PushGitParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let _lifecycle = state.session_lifecycle.lock().await;
            let _mutation = state.git_mutation.lock().await;
            if let Some(reason) =
                relocation::mutation_refusal(state, &params.session_id, None).await
            {
                client.respond_error(request.id, -32046, reason).await?;
                return Ok(true);
            }

            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    let snapshot = session.snapshot().await;
                    if snapshot.runtime == synchord_protocol::SessionRuntimeState::Running {
                        client
                            .respond_error(
                                request.id,
                                -32011,
                                "cannot push or create branches while a turn is running",
                            )
                            .await?;
                        return Ok(true);
                    }
                    match rpc_budget::run_with_hooks(
                        "git.push",
                        git::push(
                            snapshot.workspace_path.as_str().into(),
                            params.expected_revision,
                            params.remote,
                            params.branch,
                        ),
                    )
                    .await
                    {
                        Ok(response) => {
                            client
                                .respond_success(request.id, serde_json::to_value(response)?)
                                .await?
                        }
                        Err(error) => {
                            git::ownership::respond(client, request.id, -32011, error).await?
                        }
                    }
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?
                }
            }
        }
        "git.createPullRequest" => {
            let params: CreateGitPullRequestParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let _lifecycle = state.session_lifecycle.lock().await;
            let _mutation = state.git_mutation.lock().await;
            if let Some(reason) =
                relocation::mutation_refusal(state, &params.session_id, None).await
            {
                client.respond_error(request.id, -32046, reason).await?;
                return Ok(true);
            }

            let session = state.sessions.lock().await.get(&params.session_id).cloned();
            match session {
                Some(session) => {
                    let snapshot = session.snapshot().await;
                    if snapshot.runtime == synchord_protocol::SessionRuntimeState::Running {
                        client
                            .respond_error(
                                request.id,
                                -32011,
                                "cannot push or create a pull request while a turn is running",
                            )
                            .await?;
                        return Ok(true);
                    }
                    match rpc_budget::run(
                        "git.createPullRequest",
                        git::create_pull_request(snapshot.workspace_path.as_str().into(), params),
                    )
                    .await
                    {
                        Ok(response) => {
                            client
                                .respond_success(request.id, serde_json::to_value(response)?)
                                .await?
                        }
                        Err(error) => {
                            git::ownership::respond(client, request.id, -32011, error).await?
                        }
                    }
                }
                None => {
                    client
                        .respond_error(request.id, -32001, "session not found")
                        .await?
                }
            }
        }
        "terminal.closeWorkspace" => {
            let params: CloseWorkspaceTerminalsParams = match serde_json::from_value(request.params)
            {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let closed = close_workspace_terminals(state, &params.workspace_path).await;
            client
                .respond_success(
                    request.id,
                    serde_json::to_value(CloseWorkspaceTerminalsResponse { closed })?,
                )
                .await?;
        }
        "terminal.open" => {
            let params: OpenTerminalParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let _session_lifecycle = state.session_lifecycle.lock().await;
            let _terminal_lifecycle = state.terminal_lifecycle.lock().await;
            prune_inactive_terminals(state).await;
            let (total_terminals, session_terminals) = {
                let terminals = state.terminals.lock().await;
                (
                    terminals.len(),
                    terminals
                        .values()
                        .filter(|entry| entry.owner.as_ref() == Some(&params.owner))
                        .count(),
                )
            };
            if !terminal_capacity_available(total_terminals, session_terminals) {
                client
                    .respond_error(
                        request.id,
                        -32012,
                        "terminal capacity is limited to four per session and sixteen per service",
                    )
                    .await?;
                return Ok(true);
            }
            // A terminal needs a directory to open in, and each owner names
            // one. A session names its own workspace; a workspace names itself,
            // but only if `agentd` already knows it -- taking an arbitrary path
            // from the client would be a way to open a shell anywhere.
            let workspace = match &params.owner {
                TerminalOwner::Session { session_id } => {
                    let session = state.sessions.lock().await.get(session_id).cloned();
                    match session {
                        Some(session) => Some(session.snapshot().await.workspace_path),
                        // Shown from its record: where its Agent would
                        // work when it starts.
                        None => {
                            let stored = state
                                .durable_store
                                .lock()
                                .await
                                .session(session_id)
                                .cloned();
                            stored.map(|stored| team::launch_workspace(state, &stored))
                        }
                    }
                }
                TerminalOwner::Workspace { workspace_path } => state
                    .durable_store
                    .lock()
                    .await
                    .snapshot()
                    .projects
                    .into_iter()
                    .map(|project| project.workspace_path)
                    .find(|known| known == workspace_path),
            };
            if let Some(path) = &workspace {
                let root = state.durable_store.lock().await.root().to_path_buf();
                if let Some(reason) = relocation::workspace_refusal(&root, path)
                    .or_else(|| worktree::unavailable(&root, path))
                {
                    client.respond_error(request.id, -32046, reason).await?;
                    return Ok(true);
                }
            }
            match workspace {
                Some(workspace_path) => {
                    match terminal::WorkspaceTerminal::open(
                        workspace_path.as_str().into(),
                        params.cols,
                        params.rows,
                        params.profile,
                    )
                    .await
                    {
                        Ok((terminal, title)) => {
                            let terminal_id = TerminalId::new();
                            state.terminals.lock().await.insert(
                                terminal_id.clone(),
                                ManagedTerminal {
                                    terminal: terminal.clone(),
                                    owner: Some(params.owner.clone()),
                                },
                            );
                            client
                                .respond_success(
                                    request.id,
                                    serde_json::to_value(OpenTerminalResponse {
                                        terminal_id: terminal_id.clone(),
                                        title,
                                    })?,
                                )
                                .await?;
                            if let Err(error) =
                                terminal.start_pumps(client.clone(), terminal_id.clone())
                            {
                                eprintln!("failed to start terminal {terminal_id}: {error}");
                                state.terminals.lock().await.remove(&terminal_id);
                                let _ = terminal.close().await;
                            }
                        }
                        Err(error) => {
                            client
                                .respond_error(request.id, -32012, error.to_string())
                                .await?;
                        }
                    }
                }
                None => {
                    client
                        .respond_error(
                            request.id,
                            -32001,
                            match params.owner {
                                TerminalOwner::Session { .. } => "session not found",
                                TerminalOwner::Workspace { .. } => "workspace not found; Synchord opens a terminal only in a workspace it already knows",
                            },
                        )
                        .await?;
                }
            }
        }
        "terminal.write" => {
            let params: WriteTerminalParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let terminal = state
                .terminals
                .lock()
                .await
                .get(&params.terminal_id)
                .map(|entry| entry.terminal.clone());
            match terminal {
                Some(terminal) => match terminal.write(params.data).await {
                    Ok(written) => {
                        client
                            .respond_success(
                                request.id,
                                serde_json::to_value(WriteTerminalResponse { written })?,
                            )
                            .await?;
                    }
                    Err(error) => {
                        client
                            .respond_error(request.id, -32012, error.to_string())
                            .await?;
                    }
                },
                None => {
                    client
                        .respond_error(request.id, -32013, "terminal not found")
                        .await?;
                }
            }
        }
        "terminal.resize" => {
            let params: ResizeTerminalParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let terminal = state
                .terminals
                .lock()
                .await
                .get(&params.terminal_id)
                .map(|entry| entry.terminal.clone());
            match terminal {
                Some(terminal) => match terminal.resize(params.cols, params.rows).await {
                    Ok(resized) => {
                        client
                            .respond_success(
                                request.id,
                                serde_json::to_value(ResizeTerminalResponse { resized })?,
                            )
                            .await?;
                    }
                    Err(error) => {
                        client
                            .respond_error(request.id, -32012, error.to_string())
                            .await?;
                    }
                },
                None => {
                    client
                        .respond_error(request.id, -32013, "terminal not found")
                        .await?;
                }
            }
        }
        "terminal.close" => {
            let params: CloseTerminalParams = match serde_json::from_value(request.params) {
                Ok(params) => params,
                Err(error) => {
                    client
                        .respond_error(request.id, -32602, format!("invalid params: {error}"))
                        .await?;
                    return Ok(true);
                }
            };
            let _terminal_lifecycle = state.terminal_lifecycle.lock().await;
            let terminal = state
                .terminals
                .lock()
                .await
                .remove(&params.terminal_id)
                .map(|entry| entry.terminal);
            state
                .auth_terminals
                .lock()
                .await
                .remove(&params.terminal_id);
            match terminal {
                Some(terminal) => match terminal.close().await {
                    Ok(closed) => {
                        client
                            .respond_success(
                                request.id,
                                serde_json::to_value(CloseTerminalResponse { closed })?,
                            )
                            .await?;
                    }
                    Err(error) => {
                        client
                            .respond_error(request.id, -32012, error.to_string())
                            .await?;
                    }
                },
                None => {
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(CloseTerminalResponse { closed: false })?,
                        )
                        .await?;
                }
            }
        }
        _ => {
            client
                .respond_error(
                    request.id,
                    METHOD_NOT_FOUND,
                    format!("method not found: {}", request.method),
                )
                .await?;
        }
    }
    Ok(true)
}

#[cfg(test)]
mod workflow_tests {
    use super::*;

    #[test]
    fn version_line_is_parseable_by_the_desktop_host() {
        let line = agentd_version_line();
        assert_eq!(
            line,
            format!(
                "agentd {} protocol {}",
                env!("CARGO_PKG_VERSION"),
                synchord_protocol::PROTOCOL_VERSION
            )
        );
        assert!(is_version_flag(&[std::ffi::OsString::from("--version")]));
        assert!(is_version_flag(&[std::ffi::OsString::from("-V")]));
        assert!(!is_version_flag(&[std::ffi::OsString::from("--stdio")]));
    }

    #[test]
    fn detects_only_an_active_turn_in_the_same_workspace() {
        let target = SessionId::new();
        let peer = SessionId::new();
        let workspace = crate::test_paths::agent_path("workspace");
        let other = crate::test_paths::agent_path("other");
        assert!(has_active_workspace_peer(
            &target,
            &workspace,
            &[(peer.clone(), workspace.clone(), true)],
        ));
        assert!(!has_active_workspace_peer(
            &target,
            &workspace,
            &[(peer.clone(), workspace.clone(), false)],
        ));
        assert!(!has_active_workspace_peer(
            &target,
            &workspace,
            &[(peer, other, true)],
        ));

        // Runtime may be ProtocolError after a recoverable diagnostic while the
        // turn remains active. Admission therefore uses turn state, not runtime.
        assert!(has_active_workspace_peer(
            &target,
            &workspace,
            &[(SessionId::new(), workspace.clone(), true)],
        ));
    }

    #[test]
    fn every_non_exited_session_owns_process_capacity() {
        use synchord_protocol::SessionRuntimeState::*;
        assert!(runtime_is_live(&Starting));
        assert!(runtime_is_live(&Ready));
        assert!(runtime_is_live(&Running));
        assert!(!runtime_is_live(&Exited));
        assert!(runtime_is_live(&ProtocolError));
    }

    #[test]
    fn only_exited_sessions_may_be_reclaimed_from_the_registry() {
        use synchord_protocol::SessionRuntimeState::*;
        assert!(runtime_is_reclaimable(&Exited));
        assert!(!runtime_is_reclaimable(&Starting));
        assert!(!runtime_is_reclaimable(&Ready));
        assert!(!runtime_is_reclaimable(&Running));
        // A protocol error does not prove the child died. Reclaiming it would drop
        // the only handle while `monitor_child` still owns the process, orphaning a
        // live Agent past `session.close` and `agentd.shutdown`.
        assert!(!runtime_is_reclaimable(&ProtocolError));
    }

    #[test]
    fn a_protocol_error_keeps_process_ownership_without_becoming_reclaimable() {
        use synchord_protocol::SessionRuntimeState::ProtocolError;
        assert!(runtime_is_live(&ProtocolError));
        assert!(!runtime_is_reclaimable(&ProtocolError));
    }

    #[test]
    fn terminal_capacity_is_enforced_by_session_and_service() {
        assert!(terminal_capacity_available(0, 0));
        assert!(terminal_capacity_available(15, 3));
        assert!(!terminal_capacity_available(15, 4));
        assert!(!terminal_capacity_available(16, 0));
    }

    /// A terminal belongs to a session or to a workspace, never to both and
    /// never to neither. Two optional fields would have allowed all four
    /// combinations and left the handler to reject three of them; the tagged
    /// shape allows only the two that mean something.
    #[test]
    fn a_terminal_owner_is_one_of_two_things() {
        let session: TerminalOwner = serde_json::from_value(serde_json::json!({
            "type": "session", "session_id": "s-1"
        }))
        .expect("session owner parses");
        assert!(matches!(session, TerminalOwner::Session { .. }));

        let workspace: TerminalOwner = serde_json::from_value(serde_json::json!({
            "type": "workspace", "workspace_path": crate::test_paths::absolute("workspace")
        }))
        .expect("workspace owner parses");
        assert!(matches!(workspace, TerminalOwner::Workspace { .. }));

        // Neither, both, and an unknown kind are all refused at the boundary.
        for bad in [
            serde_json::json!({}),
            serde_json::json!({"session_id": "s-1"}),
            serde_json::json!({"type": "session"}),
            serde_json::json!({"type": "workspace"}),
            serde_json::json!({"type": "everything", "session_id": "s-1"}),
        ] {
            assert!(
                serde_json::from_value::<TerminalOwner>(bad.clone()).is_err(),
                "{bad} must not parse as a terminal owner"
            );
        }

        // Two owners of the same kind but different identity are different
        // owners, which is what the per-owner capacity count relies on.
        let other: TerminalOwner = serde_json::from_value(serde_json::json!({
            "type": "session", "session_id": "s-2"
        }))
        .expect("second session owner parses");
        assert_ne!(session, other);
        assert_ne!(session, workspace);
    }

    #[test]
    fn session_launch_timeout_is_bounded_and_overridable() {
        assert_eq!(
            parse_session_launch_timeout(None),
            DEFAULT_SESSION_LAUNCH_TIMEOUT
        );
        assert_eq!(
            parse_session_launch_timeout(Some("800")),
            Duration::from_millis(800)
        );
        assert_eq!(
            parse_session_launch_timeout(Some("1")),
            DEFAULT_SESSION_LAUNCH_TIMEOUT
        );
        assert_eq!(
            parse_session_launch_timeout(Some("not-a-number")),
            DEFAULT_SESSION_LAUNCH_TIMEOUT
        );
    }

    /// Ten minutes, as Droppy Code lets an idle thread's process go;
    /// tests shorten it, and a nonsense value leaves it alone.
    #[test]
    fn idle_release_is_ten_minutes_unless_overridden() {
        assert_eq!(parse_idle_release(None), Duration::from_secs(600));
        assert_eq!(parse_idle_release(Some("300")), Duration::from_millis(300));
        for nonsense in ["0", "99", "not-a-number", "86400001"] {
            assert_eq!(parse_idle_release(Some(nonsense)), DEFAULT_IDLE_RELEASE);
        }
    }
}
