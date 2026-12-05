//! One write-ahead transaction for all five Agents. Native identities never change.
mod native;
pub(crate) mod snapshot;
#[cfg(test)]
mod tests;
use crate::{ServerState, persistence::StoredSessionIdentity};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use snapshot::{Result, Snapshot, err};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use synchord_protocol::*;

#[derive(Clone, Deserialize, Serialize)]
struct Transaction {
    status: SessionMoveOperation,
    identity: StoredSessionIdentity,
    source: Snapshot,
    target: Snapshot,
    source_clean: Snapshot,
    destination: Snapshot,
}
fn operations(root: &Path) -> PathBuf {
    root.join("workspace-moves")
}
/// Each pending move's record as this service wrote it, or found it when
/// its store opened: a SHA-256 by state root and operation. Recovering a
/// move writes the record's snapshot into the record's folders, so a record
/// changed or put there while the service runs is not acted on.
type Known = std::collections::HashMap<PathBuf, std::collections::HashMap<String, [u8; 32]>>;
static KNOWN: std::sync::LazyLock<std::sync::Mutex<Known>> =
    std::sync::LazyLock::new(Default::default);
const CHANGED: &str = "This workspace move's record was changed outside Synchord while it ran, so it is not acted on; restart Synchord to read it again, then check it before recovering it";

fn known() -> std::sync::MutexGuard<'static, Known> {
    KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    out.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref());
    out
}

/// Read afresh when a store opens `root`: the pending moves on disk now.
pub(crate) fn remember_on_open(root: &Path) {
    let mut found = std::collections::HashMap::new();
    if let Ok(files) = fs::read_dir(operations(root)) {
        for file in files.flatten() {
            let path = file.path();
            if path.extension().is_some_and(|e| e == "json")
                && let Some(id) = path.file_stem().and_then(|s| s.to_str())
                && let Ok(bytes) = fs::read(&path)
            {
                found.insert(id.to_owned(), digest(&bytes));
            }
        }
    }
    known().insert(root.to_path_buf(), found);
}

fn save(root: &Path, tx: &Transaction) -> Result<()> {
    let name = format!("{}.json", tx.status.operation_id);
    if tx.status.requires_recovery {
        // The bytes `save_json` writes: the same value serialized the same way.
        let bytes = serde_json::to_vec(tx).map_err(err)?;
        snapshot::save_json(&operations(root), &name, tx)?;
        known()
            .entry(root.to_path_buf())
            .or_default()
            .insert(tx.status.operation_id.clone(), digest(&bytes));
        return Ok(());
    }
    if let Some(moves) = known().get_mut(root) {
        moves.remove(&tx.status.operation_id);
    }
    // Completed moves keep a small receipt; turn admission scans pending transactions only.
    snapshot::save_json(&operations(root).join("completed"), &name, &tx.status)?;
    let active = operations(root).join(name);
    if active.exists() {
        fs::remove_file(active).map_err(err)?;
        snapshot::sync_dir(&operations(root))?;
    }
    Ok(())
}
fn completed(root: &Path, id: &str) -> Result<Option<SessionMoveOperation>> {
    uuid::Uuid::parse_str(id).map_err(|_| "invalid move operation ID")?;
    if operations(root).join(format!("{id}.json")).exists() {
        return Ok(None);
    }
    let path = operations(root)
        .join("completed")
        .join(format!("{id}.json"));
    if !path.exists() {
        return Ok(None);
    }
    let status: SessionMoveOperation =
        serde_json::from_slice(&fs::read(path).map_err(err)?).map_err(err)?;
    if status.operation_id != id || status.requires_recovery {
        return Err("completed move receipt is inconsistent".into());
    }
    Ok(Some(status))
}
fn listed(root: &Path) -> Result<Vec<SessionMoveOperation>> {
    let mut result = all(root)?.into_iter().map(|t| t.status).collect::<Vec<_>>();
    let dir = operations(root).join("completed");
    if dir.exists() {
        for file in fs::read_dir(dir).map_err(err)? {
            let file = file.map_err(err)?;
            if file.path().extension().is_some_and(|e| e == "json") {
                let id = file
                    .path()
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .ok_or("invalid move receipt")?
                    .to_owned();
                if let Some(status) = completed(root, &id)? {
                    result.push(status);
                }
            }
        }
    }
    Ok(result)
}
fn read(root: &Path, id: &str) -> Result<Transaction> {
    uuid::Uuid::parse_str(id).map_err(|_| "invalid move operation ID")?;
    serde_json::from_slice(&fs::read(operations(root).join(format!("{id}.json"))).map_err(err)?)
        .map_err(err)
}
/// [`read`], for acting on: the record as this service wrote it or found
/// it. A state root no store opened in this process is read as it is.
fn read_known(root: &Path, id: &str) -> Result<Transaction> {
    uuid::Uuid::parse_str(id).map_err(|_| "invalid move operation ID")?;
    let bytes = fs::read(operations(root).join(format!("{id}.json"))).map_err(err)?;
    let seen = digest(&bytes);
    match known().entry(root.to_path_buf()) {
        std::collections::hash_map::Entry::Occupied(moves) => {
            if moves.get().get(id) != Some(&seen) {
                return Err(CHANGED.into());
            }
        }
        std::collections::hash_map::Entry::Vacant(first) => {
            first.insert([(id.to_owned(), seen)].into());
        }
    }
    serde_json::from_slice(&bytes).map_err(err)
}
fn all(root: &Path) -> Result<Vec<Transaction>> {
    let dir = operations(root);
    if !dir.exists() {
        return Ok(vec![]);
    }
    let mut result = vec![];
    for file in fs::read_dir(dir).map_err(err)? {
        let file = file.map_err(err)?;
        if file.path().extension().is_some_and(|e| e == "json") {
            result.push(read(
                root,
                file.path()
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .ok_or("invalid move record")?,
            )?);
        }
    }
    Ok(result)
}
pub(crate) fn refusal(root: &Path, id: &SessionId) -> Option<String> {
    match all(root) {
        Ok(txs)=>txs.into_iter().find(|t|t.status.session_id==*id && t.status.requires_recovery).map(|t|format!("Workspace move {} is pending ({}); recover it before opening or continuing this conversation",t.status.operation_id,t.status.phase)),
        Err(e)=>Some(format!("Workspace move recovery record could not be read: {e}")),
    }
}
pub(crate) fn workspace_refusal(root: &Path, path: &AgentPath) -> Option<String> {
    match all(root) {
        Ok(txs) => txs
            .into_iter()
            .find(|t| {
                t.status.requires_recovery
                    && [&t.status.source_path, &t.status.target_path]
                        .into_iter()
                        .any(|folder| crate::path_guard::contains_workspace(folder, path))
            })
            .map(|t| {
                format!(
                    "Workspace move {} is pending; recover it before using this workspace",
                    t.status.operation_id
                )
            }),
        Err(e) => Some(format!("Workspace recovery record could not be read: {e}")),
    }
}
pub(crate) fn was_moved(root: &Path, id: &SessionId) -> bool {
    root.join("workspace-bindings")
        .join(format!(
            "{}.json",
            crate::event_journal::encoded_session_id(id)
        ))
        .exists()
}
fn stored_view(root: &Path, stored: &StoredSessionIdentity) -> Result<SessionSnapshot> {
    let durable = crate::session_snapshot::load(root, &stored.session_id).map_err(err)?;
    let replay = crate::event_journal::EventJournal::read_passive_state(root, &stored.session_id)
        .map_err(err)?;
    Ok(crate::passive_sessions::recorded_view(stored, durable, Some(replay)).0)
}
async fn view(state: &Arc<ServerState>, stored: &StoredSessionIdentity) -> Result<SessionSnapshot> {
    if let Some(live) = state.sessions.lock().await.get(&stored.session_id).cloned() {
        Ok(live.snapshot().await)
    } else {
        stored_view(state.durable_store.lock().await.root(), stored)
    }
}
fn busy_owned(
    state: &ServerState,
    root: &Path,
    s: &StoredSessionIdentity,
    v: &SessionSnapshot,
) -> Option<String> {
    if state.schedules.owner(&s.session_id).is_some() {
        return Some("a scheduled run owns this conversation; stop it first".into());
    }
    if state.runs.owns_active(&s.session_id) {
        return Some("an active collaboration run owns this conversation; stop it first".into());
    }
    if state.teams.working(&s.session_id) || state.teams.lead_of(&s.session_id).is_some() {
        return Some(
            "a delegation team owns this conversation; finish/stop the team before moving".into(),
        );
    }
    if crate::runs::readonly::contains(root, &s.session_id) {
        return Some("read-only evaluators cannot be moved".into());
    }
    if v.goal
        .as_ref()
        .is_some_and(|g| matches!(g.status, GoalStatus::Active))
    {
        return Some("an active native goal must be paused or cleared before moving".into());
    }
    if v.tasks
        .as_ref()
        .is_some_and(|t| t.observing && t.live_background.iter().any(|b| !b.ambient))
    {
        return Some("native background work must be stopped before moving".into());
    }
    if s.projectless {
        return Some(
            "projectless conversations are not Git checkout/worktree conversations".into(),
        );
    }
    if v.messages_closed.is_some() {
        return Some("this conversation's native history no longer accepts continuation".into());
    }
    None
}
async fn preview(
    state: &Arc<ServerState>,
    p: &PreviewSessionMoveParams,
) -> Result<(
    SessionMovePreview,
    Snapshot,
    Snapshot,
    StoredSessionIdentity,
)> {
    let store = state.durable_store.lock().await;
    let root = store.root().to_path_buf();
    let stored = store
        .session(&p.session_id)
        .cloned()
        .ok_or("conversation not found")?;
    drop(store);
    if let Some(reason) = refusal(&root, &p.session_id)
        .or_else(|| workspace_refusal(&root, &stored.workspace_path))
        .or_else(|| workspace_refusal(&root, &p.target_path))
    {
        return Err(reason);
    }
    crate::worktree::relocation_pair(&root, &stored.workspace_path, &p.target_path).await?;
    crate::worktree::ignored_selection(stored.workspace_path.as_str(), &p.include_ignored_paths)
        .await?;
    let source = snapshot::capture(
        stored.workspace_path.as_str(),
        &p.include_ignored_paths,
        None,
    )
    .await?;
    let target = snapshot::capture(p.target_path.as_str(), &[], None).await?;
    native::preflight(&stored, &p.target_path, &root).await?;
    let current = view(state, &stored).await?;
    let mut blocked_reasons = vec![];
    if let Some(reason) =
        crate::session::retired_transport_reason(stored.agent, stored.effective_transport())
    {
        blocked_reasons.push(reason);
    }

    if let Some(reason) = busy_owned(state, &root, &stored, &current) {
        blocked_reasons.push(reason);
    }
    if state.launching.lock().await.contains_key(&p.session_id) {
        blocked_reasons.push("conversation is opening; wait before moving".into());
    }
    if !snapshot::text(
        p.target_path.as_str(),
        &["status", "--porcelain=v1", "--untracked-files=all"],
    )
    .await?
    .is_empty()
    {
        blocked_reasons.push("destination has staged, unstaged or untracked changes".into());
    }
    let uses_workspace = |path: &AgentPath| {
        [&stored.workspace_path, &p.target_path]
            .into_iter()
            .any(|folder| crate::path_guard::contains_workspace(folder, path))
    };
    for (id, snap) in crate::live_session_snapshots(state).await {
        if id != p.session_id && uses_workspace(&snap.workspace_path) {
            blocked_reasons.push(format!(
                "close the other live conversation {id} using these workspaces"
            ));
        }
    }
    for (path, file) in &source.files {
        if file.is_some()
            && target.files.get(path).is_none_or(Option::is_none)
            && fs::symlink_metadata(Path::new(p.target_path.as_str()).join(path)).is_ok()
        {
            blocked_reasons.push(format!(
                "destination path already exists outside the transfer: {path}"
            ));
        }
    }
    let launching = state
        .launching
        .lock()
        .await
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    for id in launching {
        let store = state.durable_store.lock().await;
        if store
            .session(&id)
            .is_some_and(|s| uses_workspace(&s.workspace_path))
        {
            blocked_reasons.push(format!(
                "conversation {id} is opening in one of these workspaces"
            ));
        }
    }
    for other in state.durable_store.lock().await.snapshot().sessions {
        if other.session_id != stored.session_id
            && uses_workspace(&other.workspace_path)
            && (state.schedules.owner(&other.session_id).is_some()
                || state.runs.owns_active(&other.session_id))
        {
            blocked_reasons.push(format!(
                "another scheduled/collaboration run owns workspace conversation {}",
                other.session_id
            ));
        }
    }
    // The paths whose working file the move changes in the destination; the
    // snapshots hold every file, most of them the same on both sides.
    let changed_paths = source
        .files
        .keys()
        .chain(target.files.keys())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter(|p| {
            source.files.get(*p).and_then(Option::as_ref)
                != target.files.get(*p).and_then(Option::as_ref)
        })
        .map(|p| RelPath::new(p).expect("validated"))
        .collect();
    // Binding and contents both participate; equal status letters with changed bytes are stale.
    let revision = snapshot::hash(&serde_json::to_vec(&(&stored, &source, &target)).map_err(err)?);
    Ok((
        SessionMovePreview {
            session_id: p.session_id.clone(),
            source_path: stored.workspace_path.clone(),
            target_path: p.target_path.clone(),
            revision,
            source_head: source.head.clone(),
            target_head: target.head.clone(),
            target_branch: target.branch.clone(),
            detaches_target: source.head != target.head,
            changed_paths,
            included_ignored_paths: p.include_ignored_paths.clone(),
            requires_interrupt: current.runtime == SessionRuntimeState::Running,
            blocked_reasons,
        },
        source,
        target,
        stored,
    ))
}
async fn prepare(state: &Arc<ServerState>, p: MoveSessionParams) -> Result<Transaction> {
    let (plan, source, target, stored) = preview(state, &p.preview).await?;
    if plan.revision != p.expected_revision {
        return Err(
            "workspace or conversation identity changed after review; preview the move again"
                .into(),
        );
    }
    if !plan.blocked_reasons.is_empty() {
        return Err(plan.blocked_reasons.join("; "));
    }
    if plan.requires_interrupt && !p.interrupt {
        return Err("running turn requires explicit interrupt: true".into());
    }
    let root = state.durable_store.lock().await.root().to_path_buf();
    let live = {
        state
            .sessions
            .lock()
            .await
            .get(&p.preview.session_id)
            .cloned()
    };
    if let Some(live) = live {
        let v = live.snapshot().await;
        if let Some(turn) = v
            .turns
            .iter()
            .rev()
            .find(|t| t.status == TurnStatus::Running)
        {
            live.cancel_turn(&turn.turn_id)
                .await
                .map_err(|e| format!("could not interrupt the running turn: {e}"))?;
        }
        crate::conversation_titles::stop(&p.preview.session_id);
        live.close_and_wait().await;
        state.sessions.lock().await.remove(&p.preview.session_id);
    }
    crate::close_session_terminals(state, &p.preview.session_id).await;
    crate::close_workspace_terminals(state, &plan.source_path).await;
    crate::close_workspace_terminals(state, &plan.target_path).await;
    let (source_id, saved) = snapshot::save(
        &root,
        plan.source_path.as_str(),
        &p.preview.include_ignored_paths,
    )
    .await?;
    let (target_id, saved_target) = snapshot::save(&root, plan.target_path.as_str(), &[]).await?;
    if source.revision() != saved.revision() || target.revision() != saved_target.revision() {
        return Err("files changed while interrupting/saving the move; preview again; owned snapshots retained".into());
    }
    let clean = snapshot::clean(&root, &source_id, plan.source_path.as_str(), &source).await?;
    let mut destination = source.clone();
    destination.branch = if source.head == target.head {
        target.branch.clone()
    } else {
        None
    };
    let tx = Transaction {
        status: SessionMoveOperation {
            operation_id: uuid::Uuid::new_v4().to_string(),
            session_id: stored.session_id.clone(),
            source_path: plan.source_path,
            target_path: plan.target_path,
            phase: "prepared".into(),
            source_snapshot_id: source_id,
            target_snapshot_id: target_id,
            interrupted: plan.requires_interrupt,
            approvals_invalidated: true,
            terminals_closed: true,
            requires_recovery: true,
            error: None,
            released: false,
        },
        identity: stored,
        source,
        target,
        source_clean: clean,
        destination,
    };
    save(&root, &tx)?;
    Ok(tx)
}
async fn apply(
    state: &Arc<ServerState>,
    client: &RpcClient,
    root: &Path,
    tx: &mut Transaction,
) -> Result<()> {
    let sid = &tx.status.session_id;
    let current = state
        .durable_store
        .lock()
        .await
        .session(sid)
        .cloned()
        .ok_or("conversation no longer exists")?;
    if current.native_session_id != tx.identity.native_session_id
        || current.agent != tx.identity.agent
        || current.effective_transport() != tx.identity.effective_transport()
        || ![&tx.status.source_path, &tx.status.target_path].contains(&&current.workspace_path)
    {
        return Err("conversation identity changed outside the move; recovery refused".into());
    }
    // Recovery carries on from where the move stopped. Once the files are
    // across (binding, committed) they are never transferred again: an edit
    // made since in either folder is the person's, and a vendor refusing the
    // resume is retried by the resume alone.
    if tx.status.requires_recovery && matches!(tx.status.phase.as_str(), "prepared" | "applying") {
        tx.status.phase = "applying".into();
        save(root, tx)?;
        let _ = client
            .notify(
                "session.move.changed",
                serde_json::to_value(&tx.status).map_err(err)?,
            )
            .await;
        snapshot::apply(
            root,
            &tx.status.source_snapshot_id,
            tx.status.target_path.as_str(),
            &tx.target,
            &tx.destination,
        )
        .await?;
        snapshot::apply(
            root,
            &tx.status.source_snapshot_id,
            tx.status.source_path.as_str(),
            &tx.source,
            &tx.source_clean,
        )
        .await?;
        tx.status.phase = "binding".into();
        save(root, tx)?;
        let _ = client
            .notify(
                "session.move.changed",
                serde_json::to_value(&tx.status).map_err(err)?,
            )
            .await;
    }
    if tx.status.phase == "binding" {
        native::bind(
            &tx.identity,
            &tx.status.source_path,
            &tx.status.target_path,
            root,
        )
        .await?;
        snapshot::save_json(
            &root.join("workspace-bindings"),
            &format!("{}.json", crate::event_journal::encoded_session_id(sid)),
            &tx.status.target_path,
        )?;
        state
            .durable_store
            .lock()
            .await
            .relocate_session(sid, &tx.status.source_path, &tx.status.target_path)
            .map_err(err)?;
        let stored = state
            .durable_store
            .lock()
            .await
            .session(sid)
            .cloned()
            .ok_or("conversation disappeared")?;
        let mut v = stored_view(root, &stored)?;
        // Saved again below as this conversation's, so with its kept settings.
        crate::session_settings::settle(root, sid, &mut v);
        v.workspace_path = stored.workspace_path.clone();
        v.workspace_root = stored.workspace_root;
        v.runtime = SessionRuntimeState::Ready;
        v.resident_sessions = None;
        crate::event_journal::EventJournal::open_existing(root, sid.clone())
            .map_err(err)?
            .compact(&v)
            .map_err(err)?;
        tx.status.phase = "committed".into();
        save(root, tx)?;
        let _ = client
            .notify(
                "session.move.changed",
                serde_json::to_value(&tx.status).map_err(err)?,
            )
            .await;
    }
    // Strict resume is performed after releasing lifecycle locks by the caller.
    Ok(())
}
static MOVING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
async fn execute(
    state: &Arc<ServerState>,
    client: &RpcClient,
    params: Option<MoveSessionParams>,
    recover: Option<String>,
) -> Result<SessionMoveOperation> {
    let _moving = MOVING.lock().await;
    let mut tx;
    let root = state.durable_store.lock().await.root().to_path_buf();
    {
        let _lifecycle = state.session_lifecycle.lock().await;
        let _worktree = state.worktree_mutation.lock().await;
        let _git = state.git_mutation.lock().await;
        if params.is_none()
            && let Some(status) = completed(
                &root,
                recover.as_deref().ok_or("missing recovery operation ID")?,
            )?
        {
            return Ok(status);
        }
        tx = match params {
            Some(p) => prepare(state, p).await?,
            None => read_known(
                &root,
                recover.as_deref().ok_or("missing recovery operation ID")?,
            )?,
        };
        if !tx.status.requires_recovery {
            return Ok(tx.status);
        }
        if let Err(e) = apply(state, client, &root, &mut tx).await {
            tx.status.error = Some(e);
            save(&root, &tx)?;
            return Ok(tx.status);
        }
    }
    let opened = crate::session_open::open_relocated(
        state,
        client,
        OpenSessionParams {
            session_id: tx.status.session_id.clone(),
            allow_replacement: false,
            defer_start: false,
        },
    )
    .await;
    match opened {
        Ok(r) if r.native_resumed && r.unavailable_reason.is_none() => {
            tx.status.phase = "completed".into();
            tx.status.requires_recovery = false;
            tx.status.error = None;
        }
        Ok(_) => {
            tx.status.error =
                Some("native conversation was not resumed; no replacement was accepted".into())
        }
        Err((_, e)) => {
            tx.status.error = Some(format!("workspace moved; strict native resume failed: {e}"))
        }
    }
    save(&root, &tx)?;
    if !tx.status.requires_recovery {
        // Done: the receipt stays, the two snapshots that guarded it go.
        for (id, repo) in [
            (&tx.status.source_snapshot_id, &tx.status.source_path),
            (&tx.status.target_snapshot_id, &tx.status.target_path),
        ] {
            if let Err(e) = snapshot::discard(&root, id, repo.as_str()).await {
                eprintln!("could not remove a finished move's snapshot {id}: {e}");
            }
        }
    }
    let _ = client
        .notify(
            "session.move.changed",
            serde_json::to_value(&tx.status).map_err(err)?,
        )
        .await;
    Ok(tx.status)
}
/// The person's way out of a move that cannot be finished: the transaction
/// ends where it stood. Nothing on disk changes -- the files stay where they
/// are, both snapshots stay for inspection -- and the conversation is not
/// reopened or replaced; it keeps the folder its record names.
async fn release(
    state: &Arc<ServerState>,
    client: &RpcClient,
    id: &str,
) -> Result<SessionMoveOperation> {
    let _moving = MOVING.lock().await;
    let root = state.durable_store.lock().await.root().to_path_buf();
    let _lifecycle = state.session_lifecycle.lock().await;
    if let Some(status) = completed(&root, id)? {
        return Ok(status);
    }
    let mut tx = read_known(&root, id)?;
    if !tx.status.requires_recovery {
        return Ok(tx.status);
    }
    tx.status.requires_recovery = false;
    tx.status.released = true;
    save(&root, &tx)?;
    let _ = client
        .notify(
            "session.move.changed",
            serde_json::to_value(&tx.status).map_err(err)?,
        )
        .await;
    Ok(tx.status)
}
fn parse<T: DeserializeOwned>(p: Value) -> std::result::Result<T, (i32, String)> {
    serde_json::from_value(p).map_err(|e| (-32602, e.to_string()))
}
fn value(v: impl Serialize) -> std::result::Result<Value, (i32, String)> {
    serde_json::to_value(v).map_err(|e| (-32046, e.to_string()))
}
fn fail(e: String) -> (i32, String) {
    (-32046, e)
}
pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> crate::RequestOutcome {
    let answer = answer(state, client, &request.method, request.params).await;
    match answer {
        Ok(v) => client.respond_success(request.id, v).await?,
        Err((c, e)) => client.respond_error(request.id, c, e).await?,
    };
    Ok(true)
}
async fn answer(
    state: &Arc<ServerState>,
    client: &RpcClient,
    method: &str,
    params: Value,
) -> std::result::Result<Value, (i32, String)> {
    match method {
        "session.move.preview" => {
            let p = parse(params)?;
            let _l = state.session_lifecycle.lock().await;
            value(preview(state, &p).await.map_err(fail)?.0)
        }
        "session.move" => value(
            execute(state, client, Some(parse(params)?), None)
                .await
                .map_err(fail)?,
        ),
        "session.move.recover" => {
            let p: RecoverSessionMoveParams = parse(params)?;
            value(
                execute(state, client, None, Some(p.operation_id))
                    .await
                    .map_err(fail)?,
            )
        }
        "session.move.release" => {
            let p: ReleaseSessionMoveParams = parse(params)?;
            value(
                release(state, client, &p.operation_id)
                    .await
                    .map_err(fail)?,
            )
        }
        "session.move.list" => {
            value(listed(state.durable_store.lock().await.root()).map_err(fail)?)
        }
        "git.worktree.archivePreview" | "git.worktree.archive" | "git.worktree.restore" => {
            let _l = state.session_lifecycle.lock().await;
            let _w = state.worktree_mutation.lock().await;
            let _g = state.git_mutation.lock().await;
            let root = state.durable_store.lock().await.root().to_path_buf();
            let mut live = crate::live_session_snapshots(state)
                .await
                .into_iter()
                .map(|(id, s)| (id, s.workspace_path))
                .collect::<Vec<_>>();
            let launching = state
                .launching
                .lock()
                .await
                .keys()
                .cloned()
                .collect::<Vec<_>>();
            for stored in state.durable_store.lock().await.snapshot().sessions {
                if launching.contains(&stored.session_id)
                    || state.schedules.owner(&stored.session_id).is_some()
                    || state.runs.owns_active(&stored.session_id)
                {
                    live.push((stored.session_id, stored.workspace_path));
                }
            }
            match method {
                "git.worktree.archivePreview" => value(
                    crate::worktree::preview_archive(&root, &parse(params)?, &live)
                        .await
                        .map_err(fail)?,
                ),
                "git.worktree.archive" => {
                    let p: ArchiveWorktreeParams = parse(params)?;
                    let path =
                        crate::worktree::archive_workspace(&root, &p.preview.id).map_err(fail)?;
                    crate::close_workspace_terminals(state, &path).await;
                    let archived = crate::worktree::archive(&root, &p, &live)
                        .await
                        .map_err(fail)?;
                    if archived.archived {
                        crate::forget_worktree_project(state, &path).await;
                    }
                    value(archived)
                }
                _ => value(
                    crate::worktree::restore(&root, &parse(params)?, &live)
                        .await
                        .map_err(fail)?,
                ),
            }
        }
        _ => Err((-32601, "unknown relocation method".into())),
    }
}

/// Called after lifecycle admission by mutation/terminal endpoints.
pub(crate) async fn mutation_refusal(
    state: &ServerState,
    id: &SessionId,
    repository: Option<&AgentPath>,
) -> Option<String> {
    let store = state.durable_store.lock().await;
    refusal(store.root(), id).or_else(|| {
        repository
            .or_else(|| store.session(id).map(|s| &s.workspace_path))
            .and_then(|path| workspace_refusal(store.root(), path))
    })
}
