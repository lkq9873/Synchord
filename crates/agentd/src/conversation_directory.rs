//! Change where a conversation runs and where it is listed, retaining its
//! Synchord and native identities. This operation leaves workspace files alone.
mod claude_turns;

pub(crate) use claude_turns::checkpoint_workspace as claude_checkpoint_workspace;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::json;
use synchord_protocol::{
    AgentKind, AgentPath, ChangeConversationDirectoryParams, ChangeConversationDirectoryResponse,
    GoalStatus, RpcClient, RpcRequest, SessionCommand, SessionCommandAction, SessionConfigValue,
    SessionId, SessionRuntimeState, SessionSnapshot, TerminalOwner, TurnStatus,
};

use crate::persistence::StoredSessionIdentity;
use crate::persistence::conversation_directory::{DirectoryChange, PROJECT_REQUIRED};
use crate::session::SessionHandle;
use crate::{RelaunchIdentity, ServerState, TurnStarting, relocation};

pub(crate) const DIRECTORY: &str = "directory-bindings";
const NO_PROJECT: i32 = -32055;
const NO_DIRECTORY: &str = "Choose an existing folder on the service running this conversation.";
const QUEUED: &str = "Remove or send the queued messages before changing directories.";

type Refusal = (i32, String);

#[derive(Clone, Serialize, Deserialize)]
struct Binding {
    source: AgentPath,
    target: AgentPath,
    native_session_id: String,
    #[serde(default)]
    empty_claude: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claude_turn_workspaces: Option<claude_turns::TurnWorkspaces>,
}

fn name(id: &SessionId) -> String {
    format!("{}.json", crate::event_journal::encoded_session_id(id))
}

fn path(root: &Path, id: &SessionId) -> PathBuf {
    root.join(DIRECTORY).join(name(id))
}

/// The bindings this service wrote, or found when its store opened, by
/// state directory and file; one found unreadable is kept as its error. A
/// binding names the folders Grok Build's saved conversation is moved
/// between and the folder each Claude Code turn's files are put back in, so
/// one that appears or changes while the service runs (another program, or
/// an Agent that can write the state directory) moves and restores nothing.
type Known = std::collections::HashMap<PathBuf, Result<Binding, String>>;
static KNOWN: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<PathBuf, Known>>> =
    std::sync::LazyLock::new(Default::default);

/// This service's bindings for `root`, read from disk the first time.
fn known<T>(root: &Path, use_bindings: impl FnOnce(&mut Known) -> T) -> T {
    let mut known = KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    use_bindings(
        known
            .entry(root.to_path_buf())
            .or_insert_with(|| read_all(root)),
    )
}

fn read_all(root: &Path) -> Known {
    let Ok(entries) = std::fs::read_dir(root.join(DIRECTORY)) else {
        return Known::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| {
            let binding = std::fs::read(entry.path())
                .map_err(|error| error.to_string())
                .and_then(|bytes| {
                    serde_json::from_slice::<Binding>(&bytes).map_err(|error| error.to_string())
                });
            (entry.path(), binding)
        })
        .collect()
}

/// Read afresh when a store opens `root`; kept as read, and as this service
/// writes them, while it runs.
pub(crate) fn remember_on_open(root: &Path) {
    let bindings = read_all(root);
    KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(root.to_path_buf(), bindings);
}

/// The binding kept for `id`: none, or the reason the one found when the
/// store opened could not be read.
fn binding(root: &Path, id: &SessionId) -> Result<Option<Binding>, String> {
    known(root, |bindings| {
        bindings.get(&path(root, id)).cloned().transpose()
    })
}

fn save(root: &Path, id: &SessionId, binding: &Binding) -> Result<(), String> {
    relocation::snapshot::save_json(&root.join(DIRECTORY), &name(id), binding)?;
    known(root, |bindings| {
        bindings.insert(path(root, id), Ok(binding.clone()))
    });
    Ok(())
}

pub(crate) fn was_changed(root: &Path, id: &SessionId) -> bool {
    known(root, |bindings| bindings.contains_key(&path(root, id)))
}

pub(crate) fn can_reuse_empty_claude(root: &Path, id: &SessionId, native_id: &str) -> bool {
    binding(root, id)
        .ok()
        .flatten()
        .is_some_and(|binding| binding.empty_claude && binding.native_session_id == native_id)
        && crate::native_history::claude::transcript_path(native_id).is_none()
}

pub(crate) fn copy(
    root: &Path,
    source: &StoredSessionIdentity,
    fork: &SessionSnapshot,
    native_id: &str,
) -> std::io::Result<()> {
    if was_changed(root, &source.session_id)
        || (source.agent == AgentKind::Claude && relocation::was_moved(root, &source.session_id))
    {
        let binding = Binding {
            source: source.workspace_path.clone(),
            target: source.workspace_path.clone(),
            native_session_id: native_id.to_owned(),
            empty_claude: false,
            claude_turn_workspaces: (source.agent == AgentKind::Claude)
                .then(|| claude_turns::before_change(root, &source.session_id, fork)),
        };
        save(root, &fork.session_id, &binding).map_err(std::io::Error::other)?;
    }
    Ok(())
}

pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> std::io::Result<()> {
    let files = match std::fs::read_dir(root.join(DIRECTORY)) {
        Ok(files) => files,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let keep: std::collections::HashSet<_> = retained.iter().map(|id| path(root, id)).collect();
    known(root, |bindings| {
        bindings.retain(|file, _| keep.contains(file))
    });
    for file in files {
        let file = file?;
        if file.file_type()?.is_file() && !keep.contains(&file.path()) {
            std::fs::remove_file(file.path())?;
        }
    }
    Ok(())
}

/// The index decides which end of a change to recover after process loss.
/// Grok Build keeps its owned transcript under a cwd-keyed directory.
pub(crate) fn rebind_grok(
    root: &Path,
    id: &SessionId,
    native_id: &str,
    desired: &AgentPath,
) -> Result<(), String> {
    let Some(binding) = binding(root, id)
        .map_err(|error| format!("Could not read Grok Build's directory binding: {error}"))?
    else {
        return Ok(());
    };
    if binding.native_session_id != native_id || binding.source == binding.target {
        return Ok(());
    }
    let from = if *desired == binding.target {
        &binding.source
    } else if *desired == binding.source {
        &binding.target
    } else {
        // An independent Git relocation may have moved from either end.
        return Ok(());
    };
    crate::acp_session::relocate_native(native_id, from.as_str(), desired.as_str(), true)
}

pub(crate) fn project_snapshot(
    root: &Path,
    stored: &StoredSessionIdentity,
    view: &mut SessionSnapshot,
) {
    if was_changed(root, &stored.session_id) {
        view.workspace_path = stored.workspace_path.clone();
        view.workspace_root = stored.workspace_root.clone();
    }
}

pub(crate) fn commands(mut commands: Vec<SessionCommand>, can_change: bool) -> Vec<SessionCommand> {
    commands.retain(|item| !matches!(item.name.as_str(), "cd" | "pwd"));
    if can_change {
        commands.push(SessionCommand {
            name: "cd".into(),
            description: "Change this conversation's working directory".into(),
            input_hint: Some("<path>".into()),
            aliases: Vec::new(),
            action: SessionCommandAction::ChangeDirectory,
        });
    }
    commands.push(SessionCommand {
        name: "pwd".into(),
        description: "Show this conversation's working directory".into(),
        input_hint: None,
        aliases: Vec::new(),
        action: SessionCommandAction::ShowWorkingDirectory,
    });
    commands
}

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> crate::RequestOutcome {
    let result = match serde_json::from_value(request.params) {
        Ok(params) => change_directory(state, client, params).await,
        Err(error) => Err((-32602, format!("invalid params: {error}"))),
    };
    match result {
        Ok(result) => {
            let result = serde_json::to_value(result)?;
            client.respond_success(request.id, result).await?;
        }
        Err((code, reason)) => client.respond_error(request.id, code, reason).await?,
    }
    Ok(true)
}

fn refused(reason: impl Into<String>) -> Refusal {
    (-32046, reason.into())
}

async fn existing_path(current: &AgentPath, requested: &str) -> Result<AgentPath, Refusal> {
    let raw = Path::new(requested);
    if requested.trim().is_empty() || requested.contains('\0') {
        return Err((-32602, NO_DIRECTORY.into()));
    }
    let path = Path::new(current.as_str()).join(raw);
    let canonical = tokio::fs::canonicalize(path)
        .await
        .map_err(|_| (-32602, NO_DIRECTORY.into()))?;
    if !tokio::fs::metadata(&canonical)
        .await
        .is_ok_and(|m| m.is_dir())
    {
        return Err((-32602, NO_DIRECTORY.into()));
    }
    let identity = synchord_protocol::native_path_identity(&canonical);
    identity
        .to_str()
        .and_then(|p| AgentPath::new(p).ok())
        .ok_or_else(|| (-32602, NO_DIRECTORY.into()))
}

async fn change_directory(
    state: &Arc<ServerState>,
    client: &RpcClient,
    params: ChangeConversationDirectoryParams,
) -> Result<ChangeConversationDirectoryResponse, Refusal> {
    let id = &params.session_id;
    let _lifecycle = state.session_lifecycle.lock().await;
    let (root, stored) = {
        let store = state.durable_store.lock().await;
        let stored = store
            .session(id)
            .cloned()
            .ok_or_else(|| (-32004, "durable session not found".into()))?;
        if stored.attached_to.is_some() || !store.saved_sides(id).is_empty() {
            return Err(refused(
                "A conversation with a saved attached side cannot change directories.",
            ));
        }
        (store.root().to_owned(), stored)
    };
    if stored.agent == AgentKind::Antigravity {
        return Err(refused(
            "Antigravity cannot replace the original working directory of an existing conversation.",
        ));
    }
    if let Some(reason) =
        crate::session::retired_transport_reason(stored.agent, stored.effective_transport())
            .or_else(|| relocation::refusal(&root, id))
    {
        return Err(refused(reason));
    }
    let live = state.sessions.lock().await.get(id).cloned();
    let view = match &live {
        Some(live) => live.snapshot().await,
        None => {
            let page = crate::event_journal::EventJournal::read_passive_state(&root, id).map_err(
                |error| refused(format!("Could not check the saved conversation: {error}")),
            )?;
            let (mut view, _, _) =
                crate::passive_sessions::recorded_view(&stored, None, Some(page));
            project_snapshot(&root, &stored, &mut view);
            // It reopens below in the mode this view shows.
            crate::session_settings::settle(&root, id, &mut view);
            view
        }
    };
    check_idle(state, &root, &stored, live.as_ref(), &view).await?;
    let path = existing_path(&view.workspace_path, &params.path).await?;
    if let Some(reason) = relocation::workspace_refusal(&root, &path)
        .or_else(|| crate::worktree::unavailable(&root, &path))
    {
        return Err(refused(reason));
    }
    crate::git::path_limit::preflight(Path::new(path.as_str())).map_err(refused)?;
    let mut change = state
        .durable_store
        .lock()
        .await
        .plan_directory_change(&stored, path, params.add_project == Some(true))
        .map_err(|error| match error {
            crate::persistence::DurableStoreError::Invalid(reason)
                if reason == PROJECT_REQUIRED =>
            {
                (NO_PROJECT, reason)
            }
            error => refused(format!(
                "Could not choose the conversation's project: {error}"
            )),
        })?;
    let destination = &change.destination;
    let path_changed = destination.workspace_path != stored.workspace_path;
    let binding_changed = path_changed
        || destination.workspace_root != stored.workspace_root
        || destination.projectless != stored.projectless;
    if binding_changed {
        if stored.agent == AgentKind::Muse {
            crate::muse_msp_session::check_directory_change()
                .await
                .map_err(refused)?;
        }
        if path_changed && stored.agent == AgentKind::Grok {
            crate::acp_session::relocate_native(
                &stored.native_session_id,
                stored.workspace_path.as_str(),
                destination.workspace_path.as_str(),
                false,
            ).map_err(|reason| refused(format!("Grok Build could not verify its saved conversation for this directory change: {reason}")))?;
        }
        let binding = Binding {
            source: stored.workspace_path.clone(),
            target: destination.workspace_path.clone(),
            native_session_id: stored.native_session_id.clone(),
            empty_claude: stored.agent == AgentKind::Claude
                && view.turns.is_empty()
                && crate::native_history::claude::transcript_path(&stored.native_session_id)
                    .is_none(),
            claude_turn_workspaces: (stored.agent == AgentKind::Claude)
                .then(|| claude_turns::before_change(&root, id, &view)),
        };
        // This entry precedes changes to native state. On the next reopen, the
        // index's old or new path can reassert the right side of the operation.
        save(&root, id, &binding)
            .map_err(|error| refused(format!("Could not save the directory binding: {error}")))?;
    }
    if let Some(SessionHandle::Codex(codex)) = &live
        && view.runtime == SessionRuntimeState::Ready
    {
        if path_changed
            && let Err(error) = codex
                .change_working_directory(&destination.workspace_path)
                .await
        {
            if error.needs_reopen {
                close_live(state, id, live.as_ref()).await;
                signal_released(state, id).await;
            }
            return Err(refused(error.message));
        }
        if let Err(error) = commit(state, &stored, &change).await {
            if path_changed
                && let Err(restore) = codex.change_working_directory(&stored.workspace_path).await
            {
                close_live(state, id, live.as_ref()).await;
                signal_released(state, id).await;
                return Err(refused(format!(
                    "{}. Codex could not restore the previous directory. Reopen this conversation to continue. {}",
                    error.1, restore.message
                )));
            }
            return Err(error);
        }
        codex
            .record_working_directory(&destination.workspace_root, &destination.workspace_path)
            .await;
    } else if binding_changed {
        rebind_by_reopening(state, client, &stored, &mut change, live.as_ref(), view).await?;
    } else {
        commit(state, &stored, &change).await?;
    }
    let listing = state
        .durable_store
        .lock()
        .await
        .session(id)
        .and_then(StoredSessionIdentity::listing_project);
    let destination = &change.destination;
    let changed = ChangeConversationDirectoryResponse {
        session_id: id.clone(),
        workspace_path: destination.workspace_path.clone(),
        workspace_root: destination.workspace_root.clone(),
        project_id: listing.unwrap_or_else(|| destination.workspace_root.clone()),
        project_added: change.project_added,
        projectless: destination.projectless.then_some(true),
    };
    if let Ok(params) = serde_json::to_value(&changed) {
        let _ = state.desktop.notify("state.changed", params).await;
    }
    Ok(changed)
}

async fn check_idle(
    state: &ServerState,
    root: &Path,
    stored: &StoredSessionIdentity,
    live: Option<&SessionHandle>,
    view: &SessionSnapshot,
) -> Result<(), Refusal> {
    let id = &stored.session_id;
    if TurnStarting::count(state, id) > 0
        || state.launching.lock().await.contains_key(id)
        || matches!(
            view.runtime,
            SessionRuntimeState::Starting | SessionRuntimeState::Running
        )
        || view
            .turns
            .iter()
            .any(|turn| turn.status == TurnStatus::Running)
    {
        return Err(refused(
            "Wait for the conversation to finish its current work before changing directories.",
        ));
    }
    if stored.has_queued_prompts() {
        return Err(refused(QUEUED));
    }
    if state.terminals.lock().await.values().any(|terminal| {
        matches!(terminal.owner.as_ref(), Some(TerminalOwner::Session { session_id }) if session_id == id)
            && terminal.terminal.is_active()
    }) {
        return Err(refused("Close this conversation's terminals before changing directories."));
    }
    if view.tasks.as_ref().is_some_and(|tasks| {
        tasks.observing && tasks.live_background.iter().any(|task| !task.ambient)
    }) {
        return Err(refused(
            "Stop this conversation's background work before changing directories.",
        ));
    }
    if state.teams.working(id) {
        return Err(refused(
            "Wait for the team members to finish before changing directories.",
        ));
    }
    if state.teams.lead_of(id).is_some()
        || state.schedules.owner(id).is_some()
        || state.runs.owns_active(id)
        || crate::runs::readonly::contains(root, id)
    {
        return Err(refused(
            "A team, scheduled run, or collaboration run owns this conversation's workspace.",
        ));
    }
    if view
        .goal
        .as_ref()
        .is_some_and(|goal| goal.status == GoalStatus::Active)
    {
        return Err(refused(
            "Pause or clear the active goal before changing directories.",
        ));
    }
    if view.messages_closed.is_some() {
        return Err(refused(
            "This conversation's native history no longer accepts continuation.",
        ));
    }
    let open_side = match live {
        Some(SessionHandle::Codex(session)) => session.has_side().await,
        Some(SessionHandle::Claude(session)) => {
            crate::side_questions::current(session).await.is_some()
        }
        Some(SessionHandle::Acp(session)) => {
            crate::side_questions::current(session).await.is_some()
        }
        Some(SessionHandle::MuseMsp(session)) => session.side_ids().await.is_some(),
        _ => false,
    };
    if open_side {
        return Err(refused(
            "Close the side conversation before changing directories.",
        ));
    }
    Ok(())
}

async fn commit(
    state: &ServerState,
    stored: &StoredSessionIdentity,
    change: &DirectoryChange,
) -> Result<(), Refusal> {
    state
        .durable_store
        .lock()
        .await
        .commit_directory_change(stored, change)
        .map_err(|error| {
            refused(format!(
                "Could not save the conversation's new directory: {error}"
            ))
        })
}

async fn close_live(state: &ServerState, id: &SessionId, live: Option<&SessionHandle>) {
    if let Some(live) = live {
        state.sessions.lock().await.remove(id);
        crate::conversation_titles::stop(id);
        live.close_and_wait().await;
    }
}

async fn signal_released(state: &ServerState, id: &SessionId) {
    let _ = state
        .desktop
        .notify("session.released", json!({"sessionId":id}))
        .await;
}

async fn rebind_by_reopening(
    state: &Arc<ServerState>,
    client: &RpcClient,
    stored: &StoredSessionIdentity,
    change: &mut DirectoryChange,
    live: Option<&SessionHandle>,
    mut view: SessionSnapshot,
) -> Result<(), Refusal> {
    let id = &stored.session_id;
    close_live(state, id, live).await;
    if let Some(live) = live {
        view = live.snapshot().await;
    }
    let permission = view
        .config_options
        .iter()
        .find_map(|option| match &option.current_value {
            SessionConfigValue::String(mode) if option.id == "permission_mode" => {
                Some(mode.clone())
            }
            _ => None,
        });
    // Codex does not persist threads before their first turn. A closed empty
    // conversation can change directories even if its original thread is gone.
    let identity = if stored.agent == AgentKind::Codex {
        RelaunchIdentity::ResumeOrReplaceUnused
    } else {
        RelaunchIdentity::Resume
    };
    let opened = crate::relaunch(
        state,
        client,
        &change.destination,
        &view,
        permission.clone(),
        true,
        identity,
    )
    .await;
    let failed = match opened {
        Ok(session) => {
            let native_id = session.native_session_id();
            let replaced = native_id != stored.native_session_id;
            change.destination.native_session_id = native_id;
            match commit(state, stored, change).await {
                Ok(()) => {
                    if live.is_some() {
                        if replaced
                            && let Some(thread) = session.team_tool_thread()
                            && let Err(error) = state.teams.set_tool_thread(id, thread)
                        {
                            eprintln!(
                                "agentd: could not record the Codex thread's team tool: {error}"
                            );
                        }
                        state.sessions.lock().await.insert(id.clone(), session);
                        crate::conversation_titles::watch(state, id, view.turns.is_empty());
                    } else {
                        session.close_and_wait().await;
                    }
                    return Ok(());
                }
                Err(error) => {
                    session.close_and_wait().await;
                    error
                }
            }
        }
        Err(error) => refused(format!(
            "Could not resume the same conversation in the new directory: {}",
            crate::session::replacement_offer_detail(&error).unwrap_or(&error)
        )),
    };
    if live.is_none() {
        // The next open will recover the native binding from the unchanged index.
        return Err(failed);
    }
    match crate::relaunch(
        state,
        client,
        stored,
        &view,
        permission,
        true,
        RelaunchIdentity::Resume,
    )
    .await
    {
        Ok(session) => {
            state.sessions.lock().await.insert(id.clone(), session);
            crate::conversation_titles::watch(state, id, view.turns.is_empty());
            Err(failed)
        }
        Err(_) => {
            signal_released(state, id).await;
            Err(refused(format!(
                "{} Reopen this conversation to continue in its previous directory.",
                failed.1
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_paths::agent_path;

    #[test]
    fn a_binding_written_beside_the_service_is_not_used_until_it_opens_again() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let (mine, other) = (SessionId::new(), SessionId::new());
        let bound = |native: &str, target: &str| Binding {
            source: agent_path("from"),
            target: agent_path(target),
            native_session_id: native.to_owned(),
            empty_claude: true,
            claude_turn_workspaces: None,
        };
        let plant = |id: &SessionId, binding: &Binding| {
            std::fs::write(path(root, id), serde_json::to_vec(binding).unwrap()).unwrap();
        };
        let kept = |id: &SessionId| binding(root, id).unwrap().map(|kept| kept.target);
        remember_on_open(root);
        save(root, &mine, &bound("native", "to")).unwrap();
        // Rewritten to another folder, and one planted for a conversation
        // that never changed directories.
        plant(&mine, &bound("native", "planted"));
        plant(&other, &bound("native", "planted"));
        assert_eq!(kept(&mine), Some(agent_path("to")));
        assert_eq!(kept(&other), None);
        assert!(was_changed(root, &mine) && !was_changed(root, &other));
        // The service's next binding is the conversation's.
        save(root, &mine, &bound("native", "next")).unwrap();
        assert_eq!(kept(&mine), Some(agent_path("next")));
        // A store that opens now reads what is there, unreadable or not.
        std::fs::write(path(root, &mine), b"{not json").unwrap();
        remember_on_open(root);
        assert_eq!(kept(&other), Some(agent_path("planted")));
        assert!(binding(root, &mine).is_err() && was_changed(root, &mine));
        prune_except(root, std::slice::from_ref(&other)).unwrap();
        assert!(!was_changed(root, &mine) && was_changed(root, &other));
    }
}
