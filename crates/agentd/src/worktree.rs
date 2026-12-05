mod archive;
pub(crate) use archive::{
    archive, archive_workspace, ignored_selection, preview_archive, relocation_pair, restore,
    unavailable,
};
use std::fs::{self, OpenOptions};
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use crate::path_guard::contains_workspace;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use synchord_protocol::{
    AgentPath, CreateManagedWorktreeResponse, IntegrateManagedWorktreeResponse, ManagedWorktree,
    ManagedWorktreeSource, PlanManagedWorktreeIntegrationResponse, ProjectWorktreeSetup, RelPath,
    SessionId, SetupManagedWorktreeResponse, WorktreeId, WorktreeSetupResult, WorktreeSetupStatus,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

const REGISTRY_FILE: &str = "worktrees.json";
const REGISTRY_LOCK_FILE: &str = ".worktrees.lock";
const WORKTREEINCLUDE_FILE: &str = ".worktreeinclude";
const MAX_REGISTRY_BYTES: u64 = 1024 * 1024;
const MAX_WORKTREEINCLUDE_BYTES: u64 = 64 * 1024;
const MAX_WORKTREES: usize = 64;
const MAX_INTEGRATION_PATHS: usize = 512;
const MAX_CONFLICT_PREVIEW_BYTES: usize = 1024 * 1024;
const MAX_CARRIED_FILE_BYTES: u64 = 32 * 1024 * 1024;
const DEFAULT_SETUP_TIMEOUT_SECONDS: u32 = 300;
const SETUP_TAIL_BYTES: usize = 16 * 1024;
const GIT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Registry {
    #[serde(default)]
    entries: Vec<Entry>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    id: WorktreeId,
    repository_path: AgentPath,
    workspace_path: AgentPath,
    branch: String,
    source_dirty_at_creation: bool,
    #[serde(default)]
    source: ManagedWorktreeSource,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    carried_paths: Vec<RelPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    setup: Option<WorktreeSetupResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cleanup_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    archive: Option<synchord_protocol::WorktreeArchiveInfo>,
}

pub(crate) struct RepositoryState {
    pub(crate) path: AgentPath,
    pub(crate) revision: String,
    pub(crate) head: Option<String>,
    pub(crate) branch: Option<String>,
    pub(crate) dirty: bool,
    pub(crate) staged_paths: Vec<RelPath>,
    pub(crate) unstaged_paths: Vec<RelPath>,
    pub(crate) untracked_paths: Vec<RelPath>,
    pub(crate) worktreeinclude_rules: Vec<RelPath>,
    pub(crate) worktreeinclude_paths: Vec<RelPath>,
    pub(crate) worktreeinclude_error: Option<String>,
}

pub(crate) async fn repository_state(workspace: &AgentPath) -> Result<RepositoryState, String> {
    let listing = git(workspace.as_str(), &["worktree", "list", "--porcelain"]).await?;
    let root = listing
        .lines()
        .find_map(|line| line.strip_prefix("worktree "))
        .ok_or_else(|| "Git did not report a primary worktree".to_owned())?;
    let path = AgentPath::new(root).map_err(|error| error.to_string())?;
    let head = git_optional(workspace.as_str(), &["rev-parse", "--verify", "HEAD"]).await;
    let status = git(
        workspace.as_str(),
        &["status", "--porcelain=v1", "--untracked-files=all"],
    )
    .await?;
    let head = head.ok();
    let branch = git_optional(
        workspace.as_str(),
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
    )
    .await
    .ok()
    .map(|value| value.trim().to_owned())
    .filter(|value| !value.is_empty());
    let revision = revision(&format!(
        "{}\n{status}",
        head.as_deref().unwrap_or("unborn")
    ));
    let (staged_paths, unstaged_paths, untracked_paths) = if status.is_empty() && workspace == &path
    {
        (Vec::new(), Vec::new(), Vec::new())
    } else {
        uncommitted_workspace_paths(path.as_str())
            .await
            .unwrap_or_default()
    };
    let (worktreeinclude_rules, worktreeinclude_paths, worktreeinclude_error) =
        match read_worktreeinclude(path.as_str()).await {
            Ok((rules, paths)) => (rules, paths, None),
            Err(error) => (Vec::new(), Vec::new(), Some(error)),
        };
    Ok(RepositoryState {
        path,
        revision,
        head: head
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
        branch,
        dirty: !status.is_empty(),
        staged_paths,
        unstaged_paths,
        untracked_paths,
        worktreeinclude_rules,
        worktreeinclude_paths,
        worktreeinclude_error,
    })
}

pub(crate) async fn list(
    state_root: &Path,
    workspace: &AgentPath,
    live_sessions: &[(SessionId, AgentPath)],
) -> Result<(RepositoryState, Vec<ManagedWorktree>), String> {
    let repository = repository_state(workspace).await?;
    let registry = load_registry(state_root)?;
    let metadata = git_optional(
        repository.path.as_str(),
        &["worktree", "list", "--porcelain"],
    )
    .await
    .unwrap_or_default();
    let mut result = Vec::new();
    for entry in registry
        .entries
        .into_iter()
        .filter(|entry| entry.repository_path == repository.path)
    {
        result.push(inspect(entry, live_sessions, Some(&metadata)).await);
    }
    result.sort_by(|left, right| left.branch.cmp(&right.branch));
    Ok((repository, result))
}

pub(crate) fn is_managed_workspace(state_root: &Path, workspace: &AgentPath) -> bool {
    containing_managed(state_root, workspace).is_some()
}

pub(crate) fn containing_managed(
    root: &Path,
    folder: &AgentPath,
) -> Option<(AgentPath, AgentPath)> {
    let entry = load_registry(root)
        .ok()?
        .entries
        .into_iter()
        .filter(|entry| contains_workspace(&entry.workspace_path, folder))
        .max_by_key(|entry| {
            Path::new(entry.workspace_path.as_str())
                .components()
                .count()
        })?;
    Some((entry.workspace_path, entry.repository_path))
}

pub(crate) async fn plan_integration(
    state_root: &Path,
    id: &WorktreeId,
    live_sessions: &[(SessionId, AgentPath)],
) -> Result<PlanManagedWorktreeIntegrationResponse, String> {
    let registry = load_registry(state_root)?;
    let entry = registry
        .entries
        .iter()
        .find(|entry| &entry.id == id)
        .cloned()
        .ok_or_else(|| "managed worktree not found".to_owned())?;
    let repository = repository_state(&entry.repository_path).await?;
    let source = repository_state(&entry.workspace_path).await?;
    let target_branch = git(
        entry.repository_path.as_str(),
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
    )
    .await
    .unwrap_or_default()
    .trim()
    .to_owned();
    let target_head = git(entry.repository_path.as_str(), &["rev-parse", "HEAD"])
        .await?
        .trim()
        .to_owned();
    let source_head = git(entry.workspace_path.as_str(), &["rev-parse", "HEAD"])
        .await?
        .trim()
        .to_owned();
    let merge_base = git(
        entry.repository_path.as_str(),
        &["merge-base", &target_head, &source_head],
    )
    .await?
    .trim()
    .to_owned();
    let changed = git(
        entry.repository_path.as_str(),
        &["diff", "--name-only", "-z", &merge_base, &source_head],
    )
    .await?;
    let mut changed_paths = parse_nul_paths(changed.as_bytes())?;
    let paths_truncated = changed_paths.len() > MAX_INTEGRATION_PATHS;
    changed_paths.truncate(MAX_INTEGRATION_PATHS);
    let mut conflict_paths =
        preview_conflicts(entry.repository_path.as_str(), &target_head, &source_head).await?;
    let conflicts_truncated = conflict_paths.len() > MAX_INTEGRATION_PATHS;
    conflict_paths.truncate(MAX_INTEGRATION_PATHS);
    let (conflict_preview, conflict_preview_truncated) = if conflict_paths.is_empty() {
        (None, false)
    } else {
        let output = git_output(
            entry.repository_path.as_str(),
            &["merge-tree", &merge_base, &target_head, &source_head],
        )
        .await?;
        if !output.status.success() {
            return Err(command_error(&output));
        }
        let (preview, truncated) = bounded_text(output.stdout, MAX_CONFLICT_PREVIEW_BYTES);
        (Some(preview), truncated)
    };
    let mut blocked_reasons = Vec::new();
    if target_branch.is_empty() {
        blocked_reasons.push("the primary checkout has a detached HEAD".into());
    }
    if repository.dirty {
        blocked_reasons.push("the primary checkout has uncommitted or untracked changes".into());
    }
    if source.dirty {
        blocked_reasons.push("the managed worktree has uncommitted or untracked changes".into());
    }
    if live_sessions
        .iter()
        .any(|(_, path)| contains_workspace(&entry.repository_path, path))
    {
        blocked_reasons.push("close live sessions using the primary checkout before merge".into());
    }
    if live_sessions
        .iter()
        .any(|(_, path)| contains_workspace(&entry.workspace_path, path))
    {
        blocked_reasons.push("close live sessions using the managed worktree before merge".into());
    }
    if is_setup_running(state_root, id) {
        blocked_reasons.push("worktree setup is currently running in the managed worktree".into());
    }
    if source_head == merge_base {
        blocked_reasons
            .push("the managed branch has no commits that are not already integrated".into());
    }
    if paths_truncated {
        blocked_reasons
            .push("the integration changes more than 512 paths; review it outside Synchord".into());
    }
    if !conflict_paths.is_empty() {
        blocked_reasons.push(
            "the reviewed merge has conflicts; resolve the listed paths before integration".into(),
        );
    }
    if conflicts_truncated || conflict_preview_truncated {
        blocked_reasons.push(
            "the conflict preview exceeded Synchord's review bounds; inspect it outside Synchord"
                .into(),
        );
    }
    Ok(PlanManagedWorktreeIntegrationResponse {
        id: entry.id,
        source_branch: entry.branch,
        source_head,
        target_branch,
        target_head,
        repository_revision: repository.revision,
        worktree_revision: source.revision,
        changed_paths,
        conflict_paths,
        conflict_preview,
        conflict_preview_truncated,
        can_merge: blocked_reasons.is_empty(),
        blocked_reasons,
    })
}

pub(crate) async fn integrate(
    state_root: &Path,
    id: &WorktreeId,
    expected_repository_revision: &str,
    expected_worktree_revision: &str,
    remove_after_merge: bool,
    live_sessions: &[(SessionId, AgentPath)],
) -> Result<IntegrateManagedWorktreeResponse, String> {
    validate_token("repository revision", expected_repository_revision, 128)?;
    validate_token("worktree revision", expected_worktree_revision, 128)?;
    let repository_path = registry_entry(state_root, id)?.repository_path;
    let plan = {
        let _registry_lock = lock_registry(state_root).await?;
        let plan = plan_integration(state_root, id, live_sessions).await?;
        if plan.repository_revision != expected_repository_revision
            || plan.worktree_revision != expected_worktree_revision
        {
            return Err(
                "repository or worktree changed after review; create a new merge plan".into(),
            );
        }
        if !plan.can_merge {
            return Err(format!(
                "merge plan is blocked: {}",
                plan.blocked_reasons.join("; ")
            ));
        }
        if let Err(error) = git(
            repository_path.as_str(),
            &["merge", "--no-ff", "--no-edit", &plan.source_head],
        )
        .await
        {
            let abort = git(repository_path.as_str(), &["merge", "--abort"]).await;
            return Err(match abort {
                Ok(_) => format!("merge failed and was aborted: {error}"),
                Err(abort_error) => {
                    format!("merge failed: {error}; automatic abort also failed: {abort_error}")
                }
            });
        }
        plan
    };
    let (removed, cleanup_error) = if remove_after_merge {
        remove(state_root, id, &plan.worktree_revision, true, live_sessions).await?
    } else {
        (false, None)
    };
    let repository = repository_state(&repository_path).await?;
    Ok(IntegrateManagedWorktreeResponse {
        merged: true,
        removed,
        cleanup_error,
        repository_revision: repository.revision,
        summary: if remove_after_merge && removed {
            format!(
                "Merged {} into {} and removed the managed worktree",
                plan.source_branch, plan.target_branch
            )
        } else if remove_after_merge {
            format!(
                "Merged {} into {}; managed cleanup remains retryable",
                plan.source_branch, plan.target_branch
            )
        } else {
            format!(
                "Merged {} into {} and kept the managed worktree",
                plan.source_branch, plan.target_branch
            )
        },
    })
}

/// A Synchord worktree's folder, by its id.
pub(crate) fn workspace_of(state_root: &Path, id: &WorktreeId) -> Result<AgentPath, String> {
    Ok(registry_entry(state_root, id)?.workspace_path)
}

fn registry_entry(state_root: &Path, id: &WorktreeId) -> Result<Entry, String> {
    load_registry(state_root)?
        .entries
        .into_iter()
        .find(|entry| &entry.id == id)
        .ok_or_else(|| "managed worktree not found".to_owned())
}

async fn preview_conflicts(cwd: &str, target: &str, source: &str) -> Result<Vec<RelPath>, String> {
    let output = git_output(
        cwd,
        &["merge-tree", "--write-tree", "--name-only", target, source],
    )
    .await?;
    if output.status.success() {
        return Ok(Vec::new());
    }
    if output.status.code() != Some(1) {
        return Err(command_error(&output));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .skip(1)
        .skip_while(|line| line.is_empty())
        .take_while(|line| !line.is_empty())
        .map(|line| RelPath::new(line).map_err(|error| error.to_string()))
        .collect()
}

fn parse_nul_paths(bytes: &[u8]) -> Result<Vec<RelPath>, String> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| {
            let path = std::str::from_utf8(path).map_err(|_| "Git returned a non-UTF-8 path")?;
            RelPath::new(path).map_err(|error| error.to_string())
        })
        .collect()
}

fn bounded_text(mut bytes: Vec<u8>, maximum: usize) -> (String, bool) {
    let truncated = bytes.len() > maximum;
    bytes.truncate(maximum);
    (String::from_utf8_lossy(&bytes).into_owned(), truncated)
}

fn running_setups()
-> &'static std::sync::Mutex<std::collections::HashSet<(std::path::PathBuf, WorktreeId)>> {
    static RUNNING: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashSet<(std::path::PathBuf, WorktreeId)>>,
    > = std::sync::OnceLock::new();
    RUNNING.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
}

fn is_setup_running(state_root: &Path, id: &WorktreeId) -> bool {
    running_setups()
        .lock()
        .expect("running worktree setups lock")
        .contains(&(state_root.to_path_buf(), id.clone()))
}

struct RunningSetupGuard {
    key: (std::path::PathBuf, WorktreeId),
}

impl RunningSetupGuard {
    fn try_acquire(state_root: &Path, id: &WorktreeId) -> Result<Self, String> {
        let key = (state_root.to_path_buf(), id.clone());
        let mut active = running_setups()
            .lock()
            .expect("running worktree setups lock");
        if !active.insert(key.clone()) {
            return Err("worktree setup is already running for this worktree".into());
        }
        Ok(Self { key })
    }
}

impl Drop for RunningSetupGuard {
    fn drop(&mut self) {
        running_setups()
            .lock()
            .expect("running worktree setups lock")
            .remove(&self.key);
    }
}

pub(crate) struct CarriedWorktreePaths {
    source: ManagedWorktreeSource,
    carried_paths: Vec<RelPath>,
    carried_staged_paths: Vec<RelPath>,
    carried_unstaged_paths: Vec<RelPath>,
    carried_untracked_paths: Vec<RelPath>,
    carried_ignored_paths: Vec<RelPath>,
}

pub(crate) struct PendingWorktreeSetup {
    id: WorktreeId,
    workspace_path: AgentPath,
    cfg: ProjectWorktreeSetup,
    _guard: RunningSetupGuard,
}

impl PendingWorktreeSetup {
    pub(crate) fn timeout_duration(&self) -> Duration {
        Duration::from_secs(u64::from(
            self.cfg
                .timeout_seconds
                .unwrap_or(DEFAULT_SETUP_TIMEOUT_SECONDS)
                .clamp(1, 1800),
        ))
    }

    pub(crate) async fn run(self) -> CompletedWorktreeSetup {
        let result = run_worktree_setup(&self.cfg, Path::new(self.workspace_path.as_str())).await;
        CompletedWorktreeSetup {
            id: self.id,
            result,
            _guard: self._guard,
        }
    }
}

pub(crate) struct CompletedWorktreeSetup {
    id: WorktreeId,
    result: WorktreeSetupResult,
    _guard: RunningSetupGuard,
}

impl CompletedWorktreeSetup {
    async fn record(
        self,
        state_root: &Path,
        live_sessions: &[(SessionId, AgentPath)],
    ) -> Result<(ManagedWorktree, WorktreeSetupResult), String> {
        let entry = {
            let _registry_lock = lock_registry(state_root).await?;
            let mut registry = load_registry(state_root)?;
            let entry = registry
                .entries
                .iter_mut()
                .find(|entry| entry.id == self.id)
                .ok_or_else(|| "managed worktree not found".to_owned())?;
            entry.setup = Some(self.result.clone());
            let updated = entry.clone();
            save_registry(state_root, &registry)?;
            updated
        };
        drop(self._guard);
        let worktree = inspect(entry, live_sessions, None).await;
        Ok((worktree, self.result))
    }

    pub(crate) async fn into_create_response(
        self,
        state_root: &Path,
        live_sessions: &[(SessionId, AgentPath)],
        carried: CarriedWorktreePaths,
    ) -> Result<CreateManagedWorktreeResponse, String> {
        let (worktree, setup) = self.record(state_root, live_sessions).await?;
        Ok(CreateManagedWorktreeResponse {
            worktree,
            source: carried.source,
            carried_paths: carried.carried_paths,
            carried_staged_paths: carried.carried_staged_paths,
            carried_unstaged_paths: carried.carried_unstaged_paths,
            carried_untracked_paths: carried.carried_untracked_paths,
            carried_ignored_paths: carried.carried_ignored_paths,
            setup: Some(setup),
        })
    }

    pub(crate) async fn into_setup_response(
        self,
        state_root: &Path,
        live_sessions: &[(SessionId, AgentPath)],
    ) -> Result<SetupManagedWorktreeResponse, String> {
        let (worktree, setup) = self.record(state_root, live_sessions).await?;
        Ok(SetupManagedWorktreeResponse { worktree, setup })
    }
}

#[allow(clippy::large_enum_variant)]
pub(crate) enum CreatedManagedWorktree {
    Ready(Box<CreateManagedWorktreeResponse>),
    PendingSetup {
        carried: CarriedWorktreePaths,
        pending: PendingWorktreeSetup,
    },
}

pub(crate) async fn create_registered(
    state_root: &Path,
    workspace: AgentPath,
    expected_revision: &str,
    branch: String,
    start_point: Option<String>,
    source: Option<ManagedWorktreeSource>,
    include_ignored_paths: Option<Vec<RelPath>>,
) -> Result<CreatedManagedWorktree, String> {
    crate::git::path_limit::preflight(Path::new(workspace.as_str()))?;
    let (entry, carried, pending_setup) = {
        let _registry_lock = lock_registry(state_root).await?;
        if let Some(reason) = crate::relocation::workspace_refusal(state_root, &workspace) {
            return Err(reason);
        }

        validate_token("repository revision", expected_revision, 128)?;
        validate_token("branch", &branch, 200)?;
        let repository = repository_state(&workspace).await?;
        if !crate::path_guard::same_directory(&repository.path, &workspace) {
            return Err(
                "select the primary repository checkout before creating another managed worktree"
                    .into(),
            );
        }
        if repository.revision != expected_revision {
            return Err(
                "repository changed after review; refresh worktrees before creating one".into(),
            );
        }
        git(
            repository.path.as_str(),
            &["check-ref-format", "--branch", &branch],
        )
        .await?;
        let start = start_point.unwrap_or_else(|| "HEAD".into());
        validate_token("start point", &start, 256)?;
        if start.starts_with('-') {
            return Err("start point cannot begin with '-'".into());
        }
        let mut registry = load_registry(state_root)?;
        if registry.entries.len() >= MAX_WORKTREES {
            return Err(format!(
                "managed worktree capacity is limited to {MAX_WORKTREES}"
            ));
        }
        let setup_cfg = crate::project_details::worktree_setup_for_workspace(
            state_root,
            workspace.as_str(),
            repository.path.as_str(),
        )?;
        let source = source.unwrap_or_default();
        let include_ignored = include_ignored_paths.unwrap_or_default();
        if source == ManagedWorktreeSource::Ref && !include_ignored.is_empty() {
            return Err(
                "ignored paths can only be carried when creating a worktree from current changes"
                    .into(),
            );
        }
        let (_, worktreeinclude_paths) = read_worktreeinclude(repository.path.as_str()).await?;
        let prepared = match source {
            ManagedWorktreeSource::Ref => PreparedTrackedTransfer {
                carried_paths: worktreeinclude_paths.clone(),
                carried_ignored_paths: worktreeinclude_paths,
                ..PreparedTrackedTransfer::default()
            },
            ManagedWorktreeSource::CurrentChanges => {
                prepare_tracked_transfer(
                    repository.path.as_str(),
                    &start,
                    include_ignored,
                    worktreeinclude_paths,
                )
                .await?
            }
        };
        let id = WorktreeId::new();
        // Named for its repository inside a folder named for its id, as
        // Codex's are: what is called by its folder -- a conversation with
        // no title yet, a terminal -- reads the project's name, not the id
        // (earlier worktrees are the id folder itself).
        let directory = state_root
            .join("worktrees")
            .join(id.as_str())
            .join(checkout_name(&repository.path));
        crate::git::path_limit::preflight(&directory)?;
        if directory.exists() {
            return Err("managed worktree target already exists".into());
        }
        fs::create_dir_all(directory.parent().expect("managed worktree parent"))
            .map_err(|error| format!("cannot create managed worktree directory: {error}"))?;
        let directory_text = directory.to_string_lossy().into_owned();
        git(
            repository.path.as_str(),
            &[
                "worktree",
                "add",
                "-b",
                &branch,
                "--",
                &directory_text,
                &start,
            ],
        )
        .await?;
        if (source == ManagedWorktreeSource::CurrentChanges || !prepared.carried_paths.is_empty())
            && let Err(error) =
                apply_tracked_transfer(repository.path.as_str(), &directory_text, &prepared).await
        {
            let cleanup =
                rollback_created_worktree(repository.path.as_str(), &directory_text, &branch).await;
            return Err(match cleanup {
                Ok(()) => format!("cannot carry uncommitted changes to new worktree: {error}"),
                Err(cleanup_error) => format!(
                    "cannot carry uncommitted changes to new worktree: {error}; automatic rollback also failed: {cleanup_error}"
                ),
            });
        }
        let workspace_path = match AgentPath::new(directory_text.clone()) {
            Ok(path) => path,
            Err(error) => {
                let _ =
                    rollback_created_worktree(repository.path.as_str(), &directory_text, &branch)
                        .await;
                return Err(error.to_string());
            }
        };
        let entry = Entry {
            id: id.clone(),
            repository_path: repository.path.clone(),
            workspace_path: workspace_path.clone(),
            branch: branch.clone(),
            source_dirty_at_creation: repository.dirty,
            source,
            carried_paths: prepared.carried_paths.clone(),
            setup: None,
            cleanup_error: None,
            archive: None,
        };
        registry.entries.push(entry.clone());
        if let Err(error) = save_registry(state_root, &registry) {
            let cleanup = rollback_created_worktree(
                repository.path.as_str(),
                workspace_path.as_str(),
                &branch,
            )
            .await;
            return Err(match cleanup {
                Ok(()) => format!("cannot register managed worktree: {error}"),
                Err(cleanup_error) => format!(
                    "cannot register managed worktree: {error}; automatic cleanup also failed: {cleanup_error}"
                ),
            });
        }
        let pending_setup = if let Some(cfg) = setup_cfg.filter(|cfg| cfg.enabled) {
            let guard = RunningSetupGuard::try_acquire(state_root, &id)?;
            Some(PendingWorktreeSetup {
                id,
                workspace_path,
                cfg,
                _guard: guard,
            })
        } else {
            None
        };
        let carried = CarriedWorktreePaths {
            source,
            carried_paths: prepared.carried_paths,
            carried_staged_paths: prepared.carried_staged_paths,
            carried_unstaged_paths: prepared.carried_unstaged_paths,
            carried_untracked_paths: prepared.carried_untracked_paths,
            carried_ignored_paths: prepared.carried_ignored_paths,
        };
        (entry, carried, pending_setup)
    };
    if let Some(pending) = pending_setup {
        return Ok(CreatedManagedWorktree::PendingSetup { carried, pending });
    }
    let worktree = inspect(entry, &[], None).await;
    Ok(CreatedManagedWorktree::Ready(Box::new(
        CreateManagedWorktreeResponse {
            worktree,
            source: carried.source,
            carried_paths: carried.carried_paths,
            carried_staged_paths: carried.carried_staged_paths,
            carried_unstaged_paths: carried.carried_unstaged_paths,
            carried_untracked_paths: carried.carried_untracked_paths,
            carried_ignored_paths: carried.carried_ignored_paths,
            setup: None,
        },
    )))
}

// Test convenience wrapper around the production registration/setup steps.
#[cfg(test)]
pub(crate) async fn create(
    state_root: &Path,
    workspace: AgentPath,
    expected_revision: &str,
    branch: String,
    start_point: Option<String>,
    source: Option<ManagedWorktreeSource>,
    include_ignored_paths: Option<Vec<RelPath>>,
) -> Result<CreateManagedWorktreeResponse, String> {
    match create_registered(
        state_root,
        workspace,
        expected_revision,
        branch,
        start_point,
        source,
        include_ignored_paths,
    )
    .await?
    {
        CreatedManagedWorktree::Ready(response) => Ok(*response),
        CreatedManagedWorktree::PendingSetup { carried, pending } => {
            let completed = pending.run().await;
            completed
                .into_create_response(state_root, &[], carried)
                .await
        }
    }
}

pub(crate) async fn prepare_setup(
    state_root: &Path,
    id: &WorktreeId,
) -> Result<PendingWorktreeSetup, String> {
    let _registry_lock = lock_registry(state_root).await?;
    let registry = load_registry(state_root)?;
    let entry = registry
        .entries
        .into_iter()
        .find(|entry| &entry.id == id)
        .ok_or_else(|| "managed worktree not found".to_owned())?;
    let guard = RunningSetupGuard::try_acquire(state_root, id)?;
    if !Path::new(entry.workspace_path.as_str()).is_dir() {
        return Err("managed worktree directory does not exist".into());
    }
    let cfg = crate::project_details::worktree_setup_for_workspace(
        state_root,
        entry.workspace_path.as_str(),
        entry.repository_path.as_str(),
    )?
    .filter(|cfg| cfg.enabled)
    .ok_or_else(|| "project does not have an enabled worktree setup command".to_owned())?;
    Ok(PendingWorktreeSetup {
        id: entry.id,
        workspace_path: entry.workspace_path,
        cfg,
        _guard: guard,
    })
}

// Test convenience wrapper around the production registration/setup steps.
#[cfg(test)]
pub(crate) async fn setup(
    state_root: &Path,
    id: &WorktreeId,
    live_sessions: &[(SessionId, AgentPath)],
) -> Result<SetupManagedWorktreeResponse, String> {
    let pending = prepare_setup(state_root, id).await?;
    let completed = pending.run().await;
    completed
        .into_setup_response(state_root, live_sessions)
        .await
}

#[derive(Default)]
struct PreparedTrackedTransfer {
    carried_paths: Vec<RelPath>,
    carried_staged_paths: Vec<RelPath>,
    carried_unstaged_paths: Vec<RelPath>,
    carried_untracked_paths: Vec<RelPath>,
    carried_ignored_paths: Vec<RelPath>,
    staged_patch: Vec<u8>,
    unstaged_patch: Vec<u8>,
}

pub(crate) async fn read_worktreeinclude(
    repository_path: &str,
) -> Result<(Vec<RelPath>, Vec<RelPath>), String> {
    let file = Path::new(repository_path).join(WORKTREEINCLUDE_FILE);
    let metadata = match fs::symlink_metadata(&file) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), Vec::new()));
        }
        Ok(metadata) => metadata,
        Err(error) => return Err(format!("cannot inspect {WORKTREEINCLUDE_FILE}: {error}")),
    };
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(format!("{WORKTREEINCLUDE_FILE} must be a regular file"));
    }
    if metadata.len() > MAX_WORKTREEINCLUDE_BYTES {
        return Err(format!("{WORKTREEINCLUDE_FILE} exceeds the 64 KiB limit"));
    }
    let bytes =
        fs::read(&file).map_err(|error| format!("cannot read {WORKTREEINCLUDE_FILE}: {error}"))?;
    let content = String::from_utf8(bytes)
        .map_err(|_| format!("{WORKTREEINCLUDE_FILE} must be valid UTF-8"))?;
    let mut rules = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let rule = RelPath::new(trimmed).map_err(|error| {
            format!(
                "{WORKTREEINCLUDE_FILE} line {} ({trimmed}): {error}",
                idx + 1
            )
        })?;
        rules.push(rule);
    }
    let rules = sorted_unique_paths(rules);
    if rules.len() > MAX_INTEGRATION_PATHS {
        return Err(format!(
            "{WORKTREEINCLUDE_FILE} lists more than {MAX_INTEGRATION_PATHS} rules"
        ));
    }
    let mut matched_paths = Vec::new();
    for rule in &rules {
        let matched = git_nul_paths(
            repository_path,
            &[
                "ls-files",
                "--others",
                "-i",
                "--exclude-standard",
                "-z",
                "--",
                rule.as_str(),
            ],
        )
        .await?;
        if matched.is_empty() {
            let candidate = Path::new(repository_path).join(rule.as_str());
            if fs::symlink_metadata(&candidate).is_ok() {
                return Err(format!(
                    "{WORKTREEINCLUDE_FILE} rule {} did not match any ignored files in the primary checkout",
                    rule.as_str()
                ));
            }
            continue;
        }
        matched_paths.extend(matched);
    }
    let matched_paths = sorted_unique_paths(matched_paths);
    validate_carried_files(repository_path, &matched_paths)?;
    Ok((rules, matched_paths))
}

fn validate_carried_files(repository_path: &str, paths: &[RelPath]) -> Result<(), String> {
    if paths.len() > MAX_INTEGRATION_PATHS {
        return Err(format!(
            "carried files touch more than {MAX_INTEGRATION_PATHS} paths"
        ));
    }
    let mut copied_bytes = 0_u64;
    for path in paths {
        let full = Path::new(repository_path).join(path.as_str());
        let metadata = fs::symlink_metadata(&full)
            .map_err(|error| format!("cannot inspect {}: {error}", path.as_str()))?;
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "cannot carry symlink {} into new worktree",
                path.as_str()
            ));
        }
        if !metadata.file_type().is_file() {
            return Err(format!("{} is not a regular file", path.as_str()));
        }
        copied_bytes = copied_bytes.saturating_add(metadata.len());
        if copied_bytes > MAX_CARRIED_FILE_BYTES {
            return Err("untracked and ignored files exceed the 32 MiB transfer bound".into());
        }
    }
    Ok(())
}

pub(crate) fn copy_carried_files(
    repository_path: &str,
    worktree_path: &str,
    paths: &[RelPath],
) -> Result<(), String> {
    validate_carried_files(repository_path, paths)?;
    for path in paths {
        let destination = Path::new(worktree_path).join(path.as_str());
        if fs::symlink_metadata(&destination).is_ok() {
            return Err(format!(
                "cannot carry {}: path already exists in target worktree",
                path.as_str()
            ));
        }
    }
    for path in paths {
        let source = Path::new(repository_path).join(path.as_str());
        let destination = Path::new(worktree_path).join(path.as_str());
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create parent for {}: {error}", path.as_str()))?;
        }
        fs::copy(&source, &destination)
            .map_err(|error| format!("cannot copy {} into new worktree: {error}", path.as_str()))?;
    }
    Ok(())
}

async fn setup_tail(
    mut input: impl AsyncRead + Unpin,
    kept: std::sync::Arc<std::sync::Mutex<(Vec<u8>, u64)>>,
) {
    let mut chunk = [0_u8; 4096];
    while let Ok(count) = input.read(&mut chunk).await {
        if count == 0 {
            break;
        }
        let mut output = kept.lock().expect("worktree setup output lock");
        output.1 += count as u64;
        output.0.extend_from_slice(&chunk[..count]);
        let excess = output.0.len().saturating_sub(SETUP_TAIL_BYTES);
        output.0.drain(..excess);
    }
}

pub(crate) async fn run_worktree_setup(
    spec: &ProjectWorktreeSetup,
    cwd: &Path,
) -> WorktreeSetupResult {
    let command_text = spec
        .command
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    let timeout_seconds = spec
        .timeout_seconds
        .unwrap_or(DEFAULT_SETUP_TIMEOUT_SECONDS)
        .clamp(1, 1800);
    let began = Instant::now();
    let mut command = crate::shell_command::command(&command_text);
    command
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut result = WorktreeSetupResult {
        command: command_text,
        status: WorktreeSetupStatus::Failed,
        exit_code: None,
        stdout_tail: String::new(),
        stderr_tail: String::new(),
        output_bytes: 0,
        output_truncated: false,
        elapsed_ms: 0,
    };
    if result.command.is_empty() {
        result.stderr_tail = "project worktree setup command is empty".into();
        return result;
    }
    let mut child = match crate::process_tree::ProcessTree::spawn(&mut command) {
        Ok(child) => child,
        Err(error) => {
            result.stderr_tail = error.to_string();
            return result;
        }
    };
    let stdout = std::sync::Arc::new(std::sync::Mutex::new((Vec::new(), 0_u64)));
    let stderr = std::sync::Arc::new(std::sync::Mutex::new((Vec::new(), 0_u64)));
    let mut out = tokio::spawn(setup_tail(
        child.stdout().expect("piped stdout"),
        stdout.clone(),
    ));
    let mut err = tokio::spawn(setup_tail(
        child.stderr().expect("piped stderr"),
        stderr.clone(),
    ));
    tokio::select! {
        outcome = child.wait() => match outcome {
            Ok(status) => {
                result.exit_code = status.code();
                result.status = if status.success() {
                    WorktreeSetupStatus::Passed
                } else {
                    WorktreeSetupStatus::Failed
                };
            }
            Err(error) => result.stderr_tail = error.to_string(),
        },
        _ = tokio::time::sleep(Duration::from_secs(u64::from(timeout_seconds))) => {
            result.status = WorktreeSetupStatus::TimedOut;
        }
    }
    child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        let _ = tokio::join!(&mut out, &mut err);
    })
    .await;
    out.abort();
    err.abort();
    let out = stdout.lock().expect("worktree setup output lock");
    let err = stderr.lock().expect("worktree setup output lock");
    result.stdout_tail = String::from_utf8_lossy(&out.0).into_owned();
    result
        .stderr_tail
        .push_str(&String::from_utf8_lossy(&err.0));
    result.output_bytes = out.1 + err.1;
    result.output_truncated = out.1 > out.0.len() as u64 || err.1 > err.0.len() as u64;
    result.elapsed_ms = began.elapsed().as_millis() as u64;
    result
}

pub(crate) fn format_setup_failure(result: &WorktreeSetupResult) -> String {
    let reason = match (result.status, result.exit_code) {
        (WorktreeSetupStatus::Passed, _) => "succeeded".to_owned(),
        (WorktreeSetupStatus::TimedOut, _) => {
            format!("timed out after {} ms", result.elapsed_ms)
        }
        (WorktreeSetupStatus::Failed, Some(code)) => format!("exited with status {code}"),
        (WorktreeSetupStatus::Failed, None) => "failed".to_owned(),
    };
    let detail = if !result.stderr_tail.trim().is_empty() {
        result.stderr_tail.trim()
    } else {
        result.stdout_tail.trim()
    };
    if detail.is_empty() {
        format!("worktree setup command `{}` {reason}", result.command)
    } else {
        let snippet: String = detail.chars().take(500).collect();
        format!(
            "worktree setup command `{}` {reason}: {snippet}",
            result.command
        )
    }
}

async fn uncommitted_workspace_paths(
    cwd: &str,
) -> Result<(Vec<RelPath>, Vec<RelPath>, Vec<RelPath>), String> {
    let has_head = git_optional(cwd, &["rev-parse", "--verify", "HEAD"])
        .await
        .is_ok();
    let staged_args: &[&str] = if has_head {
        &["diff", "--name-only", "--cached", "-z", "HEAD"]
    } else {
        &["diff", "--name-only", "--cached", "-z"]
    };
    let staged = sorted_unique_paths(git_nul_paths(cwd, staged_args).await?);
    let unstaged = sorted_unique_paths(
        git_nul_paths(cwd, &["diff", "--name-only", "--no-renames", "-z"]).await?,
    );
    let untracked = sorted_unique_paths(
        git_nul_paths(cwd, &["ls-files", "--others", "--exclude-standard", "-z"]).await?,
    );
    Ok((staged, unstaged, untracked))
}

async fn prepare_tracked_transfer(
    repository_path: &str,
    start: &str,
    include_ignored_paths: Vec<RelPath>,
    worktreeinclude_paths: Vec<RelPath>,
) -> Result<PreparedTrackedTransfer, String> {
    let head_commit = git(repository_path, &["rev-parse", "--verify", "HEAD^{commit}"])
        .await
        .map_err(|_| "cannot carry uncommitted changes from an unborn HEAD".to_owned())?
        .trim()
        .to_owned();
    let start_commit = git(
        repository_path,
        &["rev-parse", "--verify", &format!("{start}^{{commit}}")],
    )
    .await?
    .trim()
    .to_owned();
    let unmerged = sorted_unique_paths(
        git_nul_paths(
            repository_path,
            &["diff", "--name-only", "--diff-filter=U", "-z"],
        )
        .await?,
    );
    if !unmerged.is_empty() {
        return Err(format!(
            "cannot carry uncommitted changes while the primary checkout has unresolved merge conflicts: {}",
            join_paths(&unmerged)
        ));
    }
    let carried_staged_paths = sorted_unique_paths(
        git_nul_paths(
            repository_path,
            &["diff", "--name-only", "--cached", "-z", "HEAD"],
        )
        .await?,
    );
    let staged_touched_paths = sorted_unique_paths(
        git_nul_paths(
            repository_path,
            &[
                "diff",
                "--name-only",
                "--no-renames",
                "--cached",
                "-z",
                "HEAD",
            ],
        )
        .await?,
    );
    let carried_unstaged_paths = sorted_unique_paths(
        git_nul_paths(
            repository_path,
            &["diff", "--name-only", "--no-renames", "-z"],
        )
        .await?,
    );
    let carried_untracked_paths = sorted_unique_paths(
        git_nul_paths(
            repository_path,
            &["ls-files", "--others", "--exclude-standard", "-z"],
        )
        .await?,
    );
    let mut carried_ignored_paths = worktreeinclude_paths;
    for rule in sorted_unique_paths(include_ignored_paths) {
        let matched = git_nul_paths(
            repository_path,
            &[
                "ls-files",
                "--others",
                "-i",
                "--exclude-standard",
                "-z",
                "--",
                rule.as_str(),
            ],
        )
        .await?;
        if matched.is_empty() {
            return Err(format!(
                "{} did not match any ignored files in the primary checkout",
                rule.as_str()
            ));
        }
        carried_ignored_paths.extend(matched);
    }
    let carried_ignored_paths = sorted_unique_paths(carried_ignored_paths);
    let carried_paths = sorted_unique_paths(
        carried_staged_paths
            .iter()
            .cloned()
            .chain(carried_unstaged_paths.iter().cloned())
            .chain(carried_untracked_paths.iter().cloned())
            .chain(carried_ignored_paths.iter().cloned())
            .collect(),
    );
    if carried_paths.len() > MAX_INTEGRATION_PATHS {
        return Err(format!(
            "uncommitted changes touch more than {MAX_INTEGRATION_PATHS} paths; commit or stash before creating a worktree"
        ));
    }
    let files_to_validate = carried_untracked_paths
        .iter()
        .cloned()
        .chain(carried_ignored_paths.iter().cloned())
        .collect::<Vec<_>>();
    validate_carried_files(repository_path, &files_to_validate)?;
    if start_commit != head_commit
        && (!staged_touched_paths.is_empty()
            || !carried_unstaged_paths.is_empty()
            || !carried_untracked_paths.is_empty()
            || !carried_ignored_paths.is_empty())
    {
        let changed_in_start = sorted_unique_paths(
            git_nul_paths(
                repository_path,
                &[
                    "diff",
                    "--name-only",
                    "--no-renames",
                    "-z",
                    &head_commit,
                    &start_commit,
                ],
            )
            .await?,
        );
        let collisions = sorted_unique_paths(
            staged_touched_paths
                .iter()
                .chain(carried_unstaged_paths.iter())
                .chain(carried_untracked_paths.iter())
                .chain(carried_ignored_paths.iter())
                .filter(|path| changed_in_start.contains(path))
                .cloned()
                .collect(),
        );
        if !collisions.is_empty() {
            return Err(format!(
                "cannot carry uncommitted changes onto {start}: conflicting changes in {}",
                join_paths(&collisions)
            ));
        }
    }
    let staged_patch = if carried_staged_paths.is_empty() {
        Vec::new()
    } else {
        git_raw(
            repository_path,
            &[
                "diff",
                "--binary",
                "--no-ext-diff",
                "--no-color",
                "--cached",
                "HEAD",
            ],
        )
        .await?
    };
    let unstaged_patch = if carried_unstaged_paths.is_empty() {
        Vec::new()
    } else {
        git_raw(
            repository_path,
            &["diff", "--binary", "--no-ext-diff", "--no-color"],
        )
        .await?
    };
    Ok(PreparedTrackedTransfer {
        carried_paths,
        carried_staged_paths,
        carried_unstaged_paths,
        carried_untracked_paths,
        carried_ignored_paths,
        staged_patch,
        unstaged_patch,
    })
}

async fn apply_tracked_transfer(
    repository_path: &str,
    worktree_path: &str,
    prepared: &PreparedTrackedTransfer,
) -> Result<(), String> {
    if !prepared.staged_patch.is_empty() {
        git_with_input(
            worktree_path,
            &["apply", "--index", "--check"],
            &prepared.staged_patch,
        )
        .await?;
        git_with_input(worktree_path, &["apply", "--index"], &prepared.staged_patch).await?;
    }
    if !prepared.unstaged_patch.is_empty() {
        git_with_input(
            worktree_path,
            &["apply", "--check"],
            &prepared.unstaged_patch,
        )
        .await?;
        git_with_input(worktree_path, &["apply"], &prepared.unstaged_patch).await?;
    }
    let files_to_copy = prepared
        .carried_untracked_paths
        .iter()
        .cloned()
        .chain(prepared.carried_ignored_paths.iter().cloned())
        .collect::<Vec<_>>();
    copy_carried_files(repository_path, worktree_path, &files_to_copy)
}

/// The name a worktree's own folder takes: its repository's.
fn checkout_name(repository: &AgentPath) -> String {
    Path::new(repository.as_str())
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty() && !name.starts_with('.'))
        .unwrap_or("worktree")
        .to_owned()
}

/// A worktree made since 2026-10-24 sits in a folder named for its id, which
/// goes with it once empty; an earlier one is that folder itself.
fn remove_empty_holder(workspace_path: &str) {
    let Some(holder) = Path::new(workspace_path).parent() else {
        return;
    };
    let in_worktrees = holder
        .parent()
        .and_then(|parent| parent.file_name())
        .is_some_and(|name| name == "worktrees");
    let named_for_an_id = holder
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| Uuid::parse_str(name).is_ok());
    if in_worktrees && named_for_an_id {
        let _ = fs::remove_dir(holder);
    }
}

async fn rollback_created_worktree(
    repository_path: &str,
    workspace_path: &str,
    branch: &str,
) -> Result<(), String> {
    let remove_result = git(
        repository_path,
        &["worktree", "remove", "--force", workspace_path],
    )
    .await;
    if Path::new(workspace_path).exists() {
        fs::remove_dir_all(workspace_path)
            .map_err(|error| format!("cannot remove rolled-back worktree directory: {error}"))?;
        let _ = git(repository_path, &["worktree", "prune"]).await;
    } else if let Err(error) = remove_result {
        let _ = git(repository_path, &["branch", "-D", branch]).await;
        return Err(error);
    }
    remove_empty_holder(workspace_path);
    git(repository_path, &["branch", "-D", branch]).await?;
    Ok(())
}

fn sorted_unique_paths(mut paths: Vec<RelPath>) -> Vec<RelPath> {
    paths.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    paths.dedup();
    paths
}

fn join_paths(paths: &[RelPath]) -> String {
    paths
        .iter()
        .take(8)
        .map(RelPath::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) async fn remove(
    state_root: &Path,
    id: &WorktreeId,
    expected_revision: &str,
    delete_branch: bool,
    live_sessions: &[(SessionId, AgentPath)],
) -> Result<(bool, Option<String>), String> {
    let _registry_lock = lock_registry(state_root).await?;
    validate_token("worktree revision", expected_revision, 128)?;
    let mut registry = load_registry(state_root)?;
    let index = registry
        .entries
        .iter()
        .position(|entry| &entry.id == id)
        .ok_or_else(|| "managed worktree not found".to_owned())?;
    let entry = registry.entries[index].clone();
    if let Some(reason) = crate::relocation::workspace_refusal(state_root, &entry.workspace_path) {
        return Err(reason);
    }
    if entry.archive.is_some() {
        return Err("archived worktrees retain their identity; restore them before removal".into());
    }
    if live_sessions
        .iter()
        .any(|(_, path)| contains_workspace(&entry.workspace_path, path))
    {
        return Err("close every live session using this worktree before removal".into());
    }
    if is_setup_running(state_root, id) {
        return Err(
            "worktree setup is currently running for this worktree; wait for it to finish before removal"
                .into(),
        );
    }
    if entry.workspace_path.as_str() == entry.repository_path.as_str() {
        return Err(
            "the primary repository checkout cannot be removed as a managed worktree".into(),
        );
    }
    let observed = inspect(entry.clone(), live_sessions, None).await;
    if observed.locked {
        return Err(
            "Git reports this worktree as locked; unlock it explicitly before Synchord removal"
                .into(),
        );
    }
    if Path::new(entry.workspace_path.as_str()).exists() {
        let current = repository_state(&entry.workspace_path).await?;
        if current.revision != expected_revision {
            return Err("worktree changed after review; refresh before removing it".into());
        }
        if current.dirty {
            return Err("worktree has uncommitted or untracked changes; keep it or clean it explicitly before removal".into());
        }
        if let Err(error) = git(
            entry.repository_path.as_str(),
            &["worktree", "remove", entry.workspace_path.as_str()],
        )
        .await
        {
            registry.entries[index].cleanup_error = Some(error.clone());
            save_registry(state_root, &registry)?;
            return Ok((false, Some(error)));
        }
    }
    remove_empty_holder(entry.workspace_path.as_str());
    if delete_branch
        && let Err(error) = git(
            entry.repository_path.as_str(),
            &["branch", "-d", &entry.branch],
        )
        .await
    {
        registry.entries[index].cleanup_error = Some(format!(
            "worktree removed, but branch was retained: {error}"
        ));
        save_registry(state_root, &registry)?;
        return Ok((false, registry.entries[index].cleanup_error.clone()));
    }
    registry.entries.remove(index);
    save_registry(state_root, &registry)?;
    Ok((true, None))
}

async fn inspect(
    entry: Entry,
    live_sessions: &[(SessionId, AgentPath)],
    repository_metadata: Option<&str>,
) -> ManagedWorktree {
    let sessions = live_sessions
        .iter()
        .filter(|(_, path)| contains_workspace(&entry.workspace_path, path))
        .map(|(id, _)| id.clone())
        .collect();
    let state = repository_state(&entry.workspace_path).await;
    let status_error = state.as_ref().err().and_then(|message| {
        crate::git::ownership::classify(message).map(|data| {
            synchord_protocol::GitWorktreeStatusError {
                message: message.clone(),
                data,
            }
        })
    });
    let state = state.ok();
    let head = git_optional(
        entry.workspace_path.as_str(),
        &["rev-parse", "--short=12", "HEAD"],
    )
    .await
    .unwrap_or_default();
    let owned_metadata;
    let metadata = if let Some(metadata) = repository_metadata {
        metadata
    } else {
        owned_metadata = git_optional(
            entry.repository_path.as_str(),
            &["worktree", "list", "--porcelain"],
        )
        .await
        .unwrap_or_default();
        &owned_metadata
    };
    let block = archive::registered_worktree(metadata, entry.workspace_path.as_str());
    let locked = block.is_some_and(|block| {
        block
            .lines()
            .any(|line| line == "locked" || line.starts_with("locked "))
    });
    let prunable = block.is_some_and(|block| {
        block
            .lines()
            .any(|line| line == "prunable" || line.starts_with("prunable "))
    });
    ManagedWorktree {
        id: entry.id,
        repository_path: entry.repository_path,
        workspace_path: entry.workspace_path,
        branch: entry.branch,
        head: head.trim().into(),
        revision: state
            .as_ref()
            .map(|value| value.revision.clone())
            .unwrap_or_else(|| "missing".into()),
        dirty: state.as_ref().is_some_and(|value| value.dirty),
        locked,
        prunable: prunable || state.is_none(),
        status_error,
        source_dirty_at_creation: entry.source_dirty_at_creation,
        source: entry.source,
        carried_paths: entry.carried_paths,
        setup: entry.setup,
        session_ids: sessions,
        cleanup_error: entry.cleanup_error,
        archive: entry.archive,
    }
}

async fn git(cwd: &str, args: &[&str]) -> Result<String, String> {
    let bytes = git_raw(cwd, args).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

async fn git_raw(cwd: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = git_output(cwd, args).await?;
    if !output.status.success() {
        return Err(command_error(&output));
    }
    Ok(output.stdout)
}

async fn git_nul_paths(cwd: &str, args: &[&str]) -> Result<Vec<RelPath>, String> {
    let bytes = git_raw(cwd, args).await?;
    parse_nul_paths(&bytes)
}

async fn git_output(cwd: &str, args: &[&str]) -> Result<Output, String> {
    crate::git::path_limit::preflight(Path::new(cwd))?;
    let arguments = git_arguments(args);
    let mut command = crate::git::own::command(Path::new(cwd), &arguments).await?;
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never")
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let limit = crate::git::own::limit(&arguments, GIT_TIMEOUT);
    tokio::time::timeout(limit, crate::process_tree::capture(&mut command))
        .await
        .map_err(|_| format!("Git command timed out after {} seconds", limit.as_secs()))?
        .map_err(|error| format!("cannot start Git: {error}"))
}

async fn git_with_input(cwd: &str, args: &[&str], input: &[u8]) -> Result<(), String> {
    crate::git::path_limit::preflight(Path::new(cwd))?;
    let mut command = crate::git::own::command(Path::new(cwd), &git_arguments(args)).await?;
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = crate::process_tree::spawn_child(&mut command)
        .map_err(|error| format!("cannot start Git: {error}"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "cannot open Git stdin".to_owned())?;
    let input = input.to_vec();
    let writer = tokio::spawn(async move {
        let result = stdin.write_all(&input).await;
        let _ = stdin.shutdown().await;
        result
    });
    let output = tokio::time::timeout(GIT_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| "Git command timed out after 30 seconds".to_owned())?
        .map_err(|error| format!("Git command failed: {error}"))?;
    let write_result = writer
        .await
        .map_err(|error| format!("Git stdin task failed: {error}"))?;
    if !output.status.success() {
        return Err(command_error(&output));
    }
    write_result.map_err(|error| format!("cannot write patch to Git: {error}"))?;
    Ok(())
}

fn command_error(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let text = if stderr.is_empty() {
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    } else {
        stderr
    };
    text.chars().take(1000).collect()
}

async fn git_optional(cwd: &str, args: &[&str]) -> Result<String, String> {
    git(cwd, args).await
}

/// The flags every worktree subprocess carries, matching `git.rs`.
///
/// `--literal-pathspecs` was already here. `--no-optional-locks` was not, so
/// these reads could take `index.lock` on the user's primary checkout while
/// another tool held it -- `README.md` and `ARCHITECTURE.md` both describe
/// optional locks as disabled without distinguishing the two modules.
fn git_arguments<'a>(args: &[&'a str]) -> Vec<&'a str> {
    ["--literal-pathspecs", "--no-optional-locks"]
        .into_iter()
        .chain(args.iter().copied())
        .collect()
}

/// The registry as this service last wrote it, or read it first, by state
/// directory: a SHA-256 of the file, or none when there was none. Its paths
/// are where a project's setup command runs and what removing a worktree
/// removes, so a registry that changes while the service runs (another
/// program, or an Agent that can write the state directory) is not acted on.
static KNOWN_REGISTRY: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Option<[u8; 32]>>>,
> = std::sync::LazyLock::new(Default::default);
const REGISTRY_CHANGED: &str = "Synchord's worktree list was changed outside Synchord while it ran, so it is not used; restart Synchord to read it again";

fn registry_digest(bytes: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    out.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref());
    out
}

fn known_registry()
-> std::sync::MutexGuard<'static, std::collections::HashMap<std::path::PathBuf, Option<[u8; 32]>>> {
    KNOWN_REGISTRY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn registry_bytes(root: &Path) -> Result<Option<Vec<u8>>, String> {
    let path = root.join(REGISTRY_FILE);
    if !path.exists() {
        return Ok(None);
    }
    let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
    if !metadata.file_type().is_file() || metadata.len() > MAX_REGISTRY_BYTES {
        return Err("managed worktree registry is invalid or oversized".into());
    }
    fs::read(path).map(Some).map_err(|error| error.to_string())
}

/// Read afresh when a store opens `root`.
pub(crate) fn remember_on_open(root: &Path) {
    let mut known = known_registry();
    known.remove(root);
    if let Ok(bytes) = registry_bytes(root) {
        known.insert(root.to_path_buf(), bytes.as_deref().map(registry_digest));
    }
}

fn load_registry(root: &Path) -> Result<Registry, String> {
    let bytes = registry_bytes(root)?;
    let seen = bytes.as_deref().map(registry_digest);
    match known_registry().entry(root.to_path_buf()) {
        std::collections::hash_map::Entry::Occupied(known) if *known.get() != seen => {
            return Err(REGISTRY_CHANGED.into());
        }
        std::collections::hash_map::Entry::Occupied(_) => {}
        std::collections::hash_map::Entry::Vacant(first) => {
            first.insert(seen);
        }
    }
    let Some(bytes) = bytes else {
        return Ok(Registry::default());
    };
    serde_json::from_slice(&bytes)
        .map_err(|error| format!("managed worktree registry is invalid: {error}"))
}

struct RegistryLock {
    _file: fs::File,
}

async fn lock_registry(root: &Path) -> Result<RegistryLock, String> {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || lock_registry_blocking(&root))
        .await
        .map_err(|error| format!("managed worktree lock task failed: {error}"))?
}

fn lock_registry_blocking(root: &Path) -> Result<RegistryLock, String> {
    let path = root.join(REGISTRY_LOCK_FILE);
    if let Ok(metadata) = fs::symlink_metadata(&path)
        && !metadata.file_type().is_file()
    {
        return Err("managed worktree lock path is not a regular file".into());
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .open(path)
        .map_err(|error| format!("cannot open managed worktree lock: {error}"))?;
    file.lock_exclusive()
        .map_err(|error| format!("cannot lock managed worktree registry: {error}"))?;
    Ok(RegistryLock { _file: file })
}

fn save_registry(root: &Path, registry: &Registry) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(registry).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_REGISTRY_BYTES {
        return Err("managed worktree registry exceeds capacity".into());
    }
    crate::atomic_file::write(&root.join(REGISTRY_FILE), &bytes)
        .map_err(|error| error.to_string())?;
    known_registry().insert(root.to_path_buf(), Some(registry_digest(&bytes)));
    Ok(())
}

fn validate_token(label: &str, value: &str, maximum: usize) -> Result<(), String> {
    if value.is_empty()
        || value.len() > maximum
        || value.contains('\0')
        || value.contains('\n')
        || value.contains('\r')
    {
        return Err(format!("{label} is invalid"));
    }
    Ok(())
}

fn revision(value: &str) -> String {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[tokio::test]
    async fn setup_runs_a_quoted_program_with_spaced_arguments() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().join("setup space 版本");
        fs::create_dir(&cwd).unwrap();
        let script = cwd.join("setup tool.cmd");
        fs::write(
            &script,
            "@echo off\r\nif not \"%~1\"==\"argument space\" exit /b 7\r\necho SETUP_QUOTED_OK\r\n",
        )
        .unwrap();
        let cfg = synchord_protocol::ProjectWorktreeSetup {
            enabled: true,
            command: Some(format!("\"{}\" \"argument space\"", script.display())),
            timeout_seconds: Some(60),
        };
        let result = run_worktree_setup(&cfg, &cwd).await;
        assert_eq!(result.status, WorktreeSetupStatus::Passed, "{result:?}");
        assert_eq!(result.exit_code, Some(0));
        assert!(result.stdout_tail.contains("SETUP_QUOTED_OK"), "{result:?}");
    }

    fn setup_command(unix: &str, windows: &str) -> String {
        if cfg!(windows) {
            windows.into()
        } else {
            unix.into()
        }
    }

    fn setup_repository(path: &Path) {
        for args in [
            vec!["init"],
            vec!["config", "user.email", "synchord@example.invalid"],
            vec!["config", "user.name", "Synchord Test"],
            // Off by default on Windows, and these tests compare file contents
            // byte for byte.
            vec!["config", "core.autocrlf", "false"],
        ] {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(path)
                .status()
                .unwrap();
            assert!(status.success());
        }
        fs::write(path.join("README.md"), "test\n").unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["add", "README.md"])
                .current_dir(path)
                .status()
                .unwrap()
                .success()
        );
        assert!(
            std::process::Command::new("git")
                .args(["commit", "-m", "initial"])
                .current_dir(path)
                .status()
                .unwrap()
                .success()
        );
    }

    #[test]
    fn registry_lock_serializes_independent_service_file_handles() {
        let state = tempfile::tempdir().unwrap();
        let first = lock_registry_blocking(state.path()).unwrap();
        let second = OpenOptions::new()
            .read(true)
            .write(true)
            .open(state.path().join(REGISTRY_LOCK_FILE))
            .unwrap();
        // That the second handle is *refused*, and that it succeeds once the
        // first is dropped, are the two halves of the guarantee. Which
        // `ErrorKind` the refusal carries is the platform's business: Unix maps
        // the advisory-lock errno to `WouldBlock` and Windows reports a sharing
        // violation, so pinning one of them asserts the operating system rather
        // than the registry lock.
        let refusal = second.try_lock_exclusive();
        assert!(
            refusal.is_err(),
            "a second handle took the registry lock while the first held it"
        );
        drop(first);
        second.lock_exclusive().unwrap();
    }

    #[test]
    fn worktree_git_is_hardened_the_same_way_git_rs_is() {
        let arguments = git_arguments(&["worktree", "remove", ":(glob)*"]);
        assert_eq!(arguments[0], "--literal-pathspecs");
        assert_eq!(arguments[1], "--no-optional-locks");
        assert_eq!(arguments[4], ":(glob)*");

        // `README.md` and `ARCHITECTURE.md` describe literal pathspecs, disabled
        // prompts, disabled optional locks and a timeout without distinguishing
        // the two Git modules, so the two have to agree.
        let source = include_str!("worktree.rs");
        for flag in [
            "GIT_OPTIONAL_LOCKS",
            "GIT_TERMINAL_PROMPT",
            "GCM_INTERACTIVE",
            "kill_on_drop",
            "GIT_TIMEOUT",
        ] {
            assert!(
                source.contains(flag),
                "worktree Git subprocesses no longer set {flag}, which git.rs does"
            );
        }
    }

    // Run the same managed lifecycle on both native filesystems.
    #[tokio::test]
    async fn creates_tracks_and_removes_only_a_clean_managed_worktree() {
        let repository = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        setup_repository(repository.path());
        let workspace = AgentPath::new(repository.path().to_string_lossy()).unwrap();
        let before = repository_state(&workspace).await.unwrap();
        let created = create(
            state.path(),
            workspace.clone(),
            &before.revision,
            "synchord/test".into(),
            None,
            None,
            None,
        )
        .await
        .unwrap()
        .worktree;
        assert!(Path::new(created.workspace_path.as_str()).is_dir());
        // In a folder named for its id, among the service's worktrees.
        let holder = Path::new(created.workspace_path.as_str())
            .parent()
            .unwrap()
            .to_path_buf();
        assert_eq!(holder.file_name().unwrap(), created.id.as_str());
        assert_eq!(holder.parent().unwrap(), state.path().join("worktrees"));
        let (_, listed) = list(state.path(), &workspace, &[]).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(
            list(state.path(), &created.workspace_path, &[])
                .await
                .unwrap()
                .1
                .len(),
            1
        );

        fs::write(
            Path::new(created.workspace_path.as_str()).join("dirty.txt"),
            "dirty",
        )
        .unwrap();
        let dirty = repository_state(&created.workspace_path).await.unwrap();
        let error = remove(state.path(), &created.id, &dirty.revision, false, &[])
            .await
            .unwrap_err();
        assert!(error.contains("uncommitted"));

        fs::remove_file(Path::new(created.workspace_path.as_str()).join("dirty.txt")).unwrap();
        let clean = repository_state(&created.workspace_path).await.unwrap();
        assert_eq!(
            remove(state.path(), &created.id, &clean.revision, true, &[])
                .await
                .unwrap(),
            (true, None)
        );
        assert!(!Path::new(created.workspace_path.as_str()).exists());
        assert!(!holder.exists(), "its id folder goes with it");
        assert!(
            list(state.path(), &workspace, &[])
                .await
                .unwrap()
                .1
                .is_empty()
        );
    }

    #[test]
    fn a_worktree_folder_is_named_for_its_repository() {
        assert_eq!(
            checkout_name(&crate::test_paths::agent_path("home/me/app")),
            "app"
        );
        // A hidden folder's name would hide the worktree's.
        assert_eq!(
            checkout_name(&crate::test_paths::agent_path("home/me/.config")),
            "worktree"
        );
    }

    // Run the same managed lifecycle on both native filesystems.
    #[tokio::test]
    async fn reviews_then_merges_and_removes_a_clean_managed_result() {
        let repository = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        setup_repository(repository.path());
        let workspace = AgentPath::new(repository.path().to_string_lossy()).unwrap();
        let before = repository_state(&workspace).await.unwrap();
        let created = create(
            state.path(),
            workspace.clone(),
            &before.revision,
            "synchord/integrate".into(),
            None,
            None,
            None,
        )
        .await
        .unwrap()
        .worktree;
        fs::write(
            Path::new(created.workspace_path.as_str()).join("result.txt"),
            "reviewed\n",
        )
        .unwrap();
        for args in [
            ["add", "result.txt"].as_slice(),
            ["commit", "-m", "result"].as_slice(),
        ] {
            assert!(
                std::process::Command::new("git")
                    .args(args)
                    .current_dir(created.workspace_path.as_str())
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let plan = plan_integration(state.path(), &created.id, &[])
            .await
            .unwrap();
        assert!(plan.can_merge, "{:?}", plan.blocked_reasons);
        assert_eq!(
            plan.changed_paths,
            vec![RelPath::new("result.txt").unwrap()]
        );
        let result = integrate(
            state.path(),
            &created.id,
            &plan.repository_revision,
            &plan.worktree_revision,
            true,
            &[],
        )
        .await
        .unwrap();
        assert!(result.merged);
        assert!(result.removed);
        assert_eq!(
            fs::read_to_string(repository.path().join("result.txt")).unwrap(),
            "reviewed\n"
        );
    }

    // Run the same managed lifecycle on both native filesystems.
    #[tokio::test]
    async fn merge_preview_lists_conflicts_without_touching_the_primary_checkout() {
        let repository = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        setup_repository(repository.path());
        let workspace = AgentPath::new(repository.path().to_string_lossy()).unwrap();
        let before = repository_state(&workspace).await.unwrap();
        let created = create(
            state.path(),
            workspace.clone(),
            &before.revision,
            "synchord/conflict".into(),
            None,
            None,
            None,
        )
        .await
        .unwrap()
        .worktree;
        fs::write(repository.path().join("README.md"), "primary\n").unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["commit", "-am", "primary"])
                .current_dir(repository.path())
                .status()
                .unwrap()
                .success()
        );
        fs::write(
            Path::new(created.workspace_path.as_str()).join("README.md"),
            "managed\n",
        )
        .unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["commit", "-am", "managed"])
                .current_dir(created.workspace_path.as_str())
                .status()
                .unwrap()
                .success()
        );

        let plan = plan_integration(state.path(), &created.id, &[])
            .await
            .unwrap();
        assert!(!plan.can_merge);
        assert_eq!(
            plan.conflict_paths,
            vec![RelPath::new("README.md").unwrap()]
        );
        assert!(plan.conflict_preview.as_deref().is_some_and(|preview| {
            preview.contains("<<<<<<< .our") && preview.contains(">>>>>>> .their")
        }));
        assert!(!plan.conflict_preview_truncated);
        assert_eq!(
            fs::read_to_string(repository.path().join("README.md")).unwrap(),
            "primary\n"
        );
        assert!(!repository.path().join(".git/MERGE_HEAD").exists());
    }

    #[tokio::test]
    async fn carries_staged_and_unstaged_tracked_changes_without_touching_primary_checkout() {
        let repository = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        setup_repository(repository.path());
        fs::write(repository.path().join("both.txt"), "base\n").unwrap();
        fs::write(repository.path().join("unstaged.txt"), "original\n").unwrap();
        for args in [
            ["add", "both.txt", "unstaged.txt"].as_slice(),
            ["commit", "-m", "tracked files"].as_slice(),
        ] {
            assert!(
                std::process::Command::new("git")
                    .args(args)
                    .current_dir(repository.path())
                    .status()
                    .unwrap()
                    .success()
            );
        }

        // 1. Staged new file (`staged_only.txt`).
        // 2. File modified in index AND modified further in working tree (`both.txt`).
        // 3. File modified only in working tree (`unstaged.txt`).
        fs::write(repository.path().join("staged_only.txt"), "staged new\n").unwrap();
        fs::write(repository.path().join("both.txt"), "staged version\n").unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["add", "staged_only.txt", "both.txt"])
                .current_dir(repository.path())
                .status()
                .unwrap()
                .success()
        );
        fs::write(
            repository.path().join("both.txt"),
            "staged version\nworking edit\n",
        )
        .unwrap();
        fs::write(repository.path().join("unstaged.txt"), "unstaged edit\n").unwrap();

        let workspace = AgentPath::new(repository.path().to_string_lossy()).unwrap();
        let (repo_state, _) = list(state.path(), &workspace, &[]).await.unwrap();
        assert_eq!(
            repo_state.staged_paths,
            vec![
                RelPath::new("both.txt").unwrap(),
                RelPath::new("staged_only.txt").unwrap(),
            ]
        );
        assert_eq!(
            repo_state.unstaged_paths,
            vec![
                RelPath::new("both.txt").unwrap(),
                RelPath::new("unstaged.txt").unwrap(),
            ]
        );

        let response = create(
            state.path(),
            workspace.clone(),
            &repo_state.revision,
            "synchord/carried".into(),
            None,
            Some(ManagedWorktreeSource::CurrentChanges),
            None,
        )
        .await
        .unwrap();

        assert_eq!(response.source, ManagedWorktreeSource::CurrentChanges);
        assert_eq!(
            response.carried_staged_paths,
            vec![
                RelPath::new("both.txt").unwrap(),
                RelPath::new("staged_only.txt").unwrap(),
            ]
        );
        assert_eq!(
            response.carried_unstaged_paths,
            vec![
                RelPath::new("both.txt").unwrap(),
                RelPath::new("unstaged.txt").unwrap(),
            ]
        );
        assert_eq!(
            response.carried_paths,
            vec![
                RelPath::new("both.txt").unwrap(),
                RelPath::new("staged_only.txt").unwrap(),
                RelPath::new("unstaged.txt").unwrap(),
            ]
        );
        assert_eq!(
            response.worktree.source,
            ManagedWorktreeSource::CurrentChanges
        );
        assert_eq!(response.worktree.carried_paths, response.carried_paths);
        assert!(response.worktree.dirty);
        assert!(response.worktree.source_dirty_at_creation);

        let target_dir = Path::new(response.worktree.workspace_path.as_str());
        assert_eq!(
            fs::read_to_string(target_dir.join("staged_only.txt")).unwrap(),
            "staged new\n"
        );
        assert_eq!(
            fs::read_to_string(target_dir.join("both.txt")).unwrap(),
            "staged version\nworking edit\n"
        );
        assert_eq!(
            fs::read_to_string(target_dir.join("unstaged.txt")).unwrap(),
            "unstaged edit\n"
        );

        // Verify the index vs working tree separation in the new worktree matches the source.
        let target_staged = git(
            response.worktree.workspace_path.as_str(),
            &["diff", "--cached", "HEAD"],
        )
        .await
        .unwrap();
        let source_staged = git(
            repository.path().to_str().unwrap(),
            &["diff", "--cached", "HEAD"],
        )
        .await
        .unwrap();
        assert_eq!(target_staged, source_staged);

        let target_unstaged = git(response.worktree.workspace_path.as_str(), &["diff"])
            .await
            .unwrap();
        let source_unstaged = git(repository.path().to_str().unwrap(), &["diff"])
            .await
            .unwrap();
        assert_eq!(target_unstaged, source_unstaged);

        // Source repository is preserved untouched.
        let after_source = repository_state(&workspace).await.unwrap();
        assert_eq!(after_source.revision, repo_state.revision);
    }

    #[tokio::test]
    async fn refuses_and_preserves_source_when_start_point_collides_with_uncommitted_changes() {
        let repository = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        setup_repository(repository.path());

        let base_commit = git(repository.path().to_str().unwrap(), &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .trim()
            .to_owned();

        // Advance HEAD with a change to README.md, then make uncommitted changes to README.md.
        fs::write(repository.path().join("README.md"), "committed on head\n").unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["commit", "-am", "advance readme"])
                .current_dir(repository.path())
                .status()
                .unwrap()
                .success()
        );
        fs::write(repository.path().join("README.md"), "uncommitted edit\n").unwrap();

        let workspace = AgentPath::new(repository.path().to_string_lossy()).unwrap();
        let before = repository_state(&workspace).await.unwrap();
        let error = create(
            state.path(),
            workspace.clone(),
            &before.revision,
            "synchord/collision".into(),
            Some(base_commit),
            Some(ManagedWorktreeSource::CurrentChanges),
            None,
        )
        .await
        .unwrap_err();
        assert!(
            error.contains("conflicting changes in README.md"),
            "{error}"
        );

        // Neither a worktree nor a branch was left behind, and source checkout is untouched.
        let (after, listed) = list(state.path(), &workspace, &[]).await.unwrap();
        assert!(listed.is_empty());
        assert_eq!(after.revision, before.revision);
        assert!(
            git_optional(
                repository.path().to_str().unwrap(),
                &[
                    "show-ref",
                    "--verify",
                    "--quiet",
                    "refs/heads/synchord/collision"
                ]
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn carries_untracked_files_and_only_explicitly_included_ignored_files() {
        let repository = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        setup_repository(repository.path());
        fs::write(repository.path().join(".gitignore"), ".env.local\nbuild/\n").unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["add", ".gitignore"])
                .current_dir(repository.path())
                .status()
                .unwrap()
                .success()
        );
        assert!(
            std::process::Command::new("git")
                .args(["commit", "-m", "gitignore"])
                .current_dir(repository.path())
                .status()
                .unwrap()
                .success()
        );

        // Create an untracked file in a nested directory, plus two ignored paths.
        fs::create_dir_all(repository.path().join("src")).unwrap();
        fs::write(
            repository.path().join("src/new_untracked.rs"),
            "pub fn new() {}\n",
        )
        .unwrap();
        fs::write(repository.path().join(".env.local"), "LOCAL_PORT=4100\n").unwrap();
        fs::create_dir_all(repository.path().join("build")).unwrap();
        fs::write(
            repository.path().join("build/artifact.bin"),
            "ignored build\n",
        )
        .unwrap();

        let workspace = AgentPath::new(repository.path().to_string_lossy()).unwrap();
        let (repo_state, _) = list(state.path(), &workspace, &[]).await.unwrap();
        assert_eq!(
            repo_state.untracked_paths,
            vec![RelPath::new("src/new_untracked.rs").unwrap()]
        );

        // Passing include_ignored_paths when source is Ref is refused.
        let ref_ignored_error = create(
            state.path(),
            workspace.clone(),
            &repo_state.revision,
            "synchord/ref-ignored".into(),
            None,
            Some(ManagedWorktreeSource::Ref),
            Some(vec![RelPath::new(".env.local").unwrap()]),
        )
        .await
        .unwrap_err();
        assert!(
            ref_ignored_error
                .contains("only be carried when creating a worktree from current changes")
        );

        // Passing a path that does not match any ignored file is refused.
        let unmatched_ignored_error = create(
            state.path(),
            workspace.clone(),
            &repo_state.revision,
            "synchord/unmatched-ignored".into(),
            None,
            Some(ManagedWorktreeSource::CurrentChanges),
            Some(vec![RelPath::new("README.md").unwrap()]),
        )
        .await
        .unwrap_err();
        assert!(unmatched_ignored_error.contains("did not match any ignored files"));

        // 1. Default CurrentChanges carries untracked files and skips all ignored files.
        let without_ignored = create(
            state.path(),
            workspace.clone(),
            &repo_state.revision,
            "synchord/untracked-only".into(),
            None,
            Some(ManagedWorktreeSource::CurrentChanges),
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            without_ignored.carried_untracked_paths,
            vec![RelPath::new("src/new_untracked.rs").unwrap()]
        );
        assert!(without_ignored.carried_ignored_paths.is_empty());
        let first_dir = Path::new(without_ignored.worktree.workspace_path.as_str());
        assert_eq!(
            fs::read_to_string(first_dir.join("src/new_untracked.rs")).unwrap(),
            "pub fn new() {}\n"
        );
        assert!(!first_dir.join(".env.local").exists());
        assert!(!first_dir.join("build/artifact.bin").exists());

        // 2. Explicit include_ignored_paths carries only the specified ignored rule.
        let with_env = create(
            state.path(),
            workspace.clone(),
            &repo_state.revision,
            "synchord/with-env".into(),
            None,
            Some(ManagedWorktreeSource::CurrentChanges),
            Some(vec![RelPath::new(".env.local").unwrap()]),
        )
        .await
        .unwrap();
        assert_eq!(
            with_env.carried_untracked_paths,
            vec![RelPath::new("src/new_untracked.rs").unwrap()]
        );
        assert_eq!(
            with_env.carried_ignored_paths,
            vec![RelPath::new(".env.local").unwrap()]
        );
        assert_eq!(
            with_env.carried_paths,
            vec![
                RelPath::new(".env.local").unwrap(),
                RelPath::new("src/new_untracked.rs").unwrap(),
            ]
        );
        let second_dir = Path::new(with_env.worktree.workspace_path.as_str());
        assert_eq!(
            fs::read_to_string(second_dir.join("src/new_untracked.rs")).unwrap(),
            "pub fn new() {}\n"
        );
        assert_eq!(
            fs::read_to_string(second_dir.join(".env.local")).unwrap(),
            "LOCAL_PORT=4100\n"
        );
        assert!(!second_dir.join("build/artifact.bin").exists());

        // Primary checkout remains untouched.
        let after_source = repository_state(&workspace).await.unwrap();
        assert_eq!(after_source.revision, repo_state.revision);
    }

    #[tokio::test]
    async fn create_honors_worktreeinclude_and_opt_in_project_setup_command() {
        let repository = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        setup_repository(repository.path());
        fs::write(
            repository.path().join(".gitignore"),
            ".env*\nbuild/\n.setup-ran\n",
        )
        .unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["add", ".gitignore"])
                .current_dir(repository.path())
                .status()
                .unwrap()
                .success()
        );
        assert!(
            std::process::Command::new("git")
                .args(["commit", "-m", "ignore env and build"])
                .current_dir(repository.path())
                .status()
                .unwrap()
                .success()
        );

        fs::write(repository.path().join(".env"), "SECRET=not-included\n").unwrap();
        fs::write(repository.path().join(".env.local"), "PORT=4200\n").unwrap();
        fs::create_dir_all(repository.path().join("build")).unwrap();
        fs::write(repository.path().join("build/cache.bin"), "cached\n").unwrap();

        let workspace = AgentPath::new(repository.path().to_string_lossy()).unwrap();

        // 1. Without .worktreeinclude, nothing ignored is carried by default.
        let (initial_repo, _) = list(state.path(), &workspace, &[]).await.unwrap();
        assert!(initial_repo.worktreeinclude_rules.is_empty());
        assert!(initial_repo.worktreeinclude_paths.is_empty());
        assert!(initial_repo.worktreeinclude_error.is_none());
        let default_wt = create(
            state.path(),
            workspace.clone(),
            &initial_repo.revision,
            "synchord/default-clean".into(),
            None,
            Some(ManagedWorktreeSource::Ref),
            None,
        )
        .await
        .unwrap();
        assert!(default_wt.carried_ignored_paths.is_empty());
        assert!(default_wt.setup.is_none());
        let default_dir = Path::new(default_wt.worktree.workspace_path.as_str());
        assert!(!default_dir.join(".env").exists());
        assert!(!default_dir.join(".env.local").exists());

        // 2. A .worktreeinclude listing a tracked file is rejected and surfaced in list.
        fs::write(
            repository.path().join(".worktreeinclude"),
            "# invalid tracked rule\nREADME.md\n",
        )
        .unwrap();
        let (bad_repo, _) = list(state.path(), &workspace, &[]).await.unwrap();
        assert!(
            bad_repo
                .worktreeinclude_error
                .as_deref()
                .is_some_and(|err| err.contains("README.md"))
        );
        let bad_err = create(
            state.path(),
            workspace.clone(),
            &bad_repo.revision,
            "synchord/bad-include".into(),
            None,
            Some(ManagedWorktreeSource::Ref),
            None,
        )
        .await
        .unwrap_err();
        assert!(bad_err.contains(".worktreeinclude"));

        // 3. Valid .worktreeinclude copies only listed ignored files; disabled setup does not run.
        fs::write(
            repository.path().join(".worktreeinclude"),
            "# Carry local env only\n.env.local\n.env.missing\n",
        )
        .unwrap();
        let project_id = synchord_protocol::WorkspaceRootId::new();
        crate::project_details::update(
            state.path(),
            &project_id,
            &workspace,
            Some("Repo".into()),
            None,
            Some(ProjectWorktreeSetup {
                enabled: false,
                command: Some(setup_command("printf 'should-not-run' > .setup-ran",r#"powershell.exe -NoLogo -NoProfile -Command "[IO.File]::WriteAllText('.setup-ran','should-not-run')""#)),
                timeout_seconds: Some(if cfg!(windows) {120} else {30}),
            }),
        )
        .unwrap();

        let (repo_with_include, _) = list(state.path(), &workspace, &[]).await.unwrap();
        assert_eq!(
            repo_with_include.worktreeinclude_rules,
            vec![
                RelPath::new(".env.local").unwrap(),
                RelPath::new(".env.missing").unwrap(),
            ]
        );
        assert_eq!(
            repo_with_include.worktreeinclude_paths,
            vec![RelPath::new(".env.local").unwrap()]
        );
        assert!(repo_with_include.worktreeinclude_error.is_none());

        let disabled_setup_wt = create(
            state.path(),
            workspace.clone(),
            &repo_with_include.revision,
            "synchord/include-disabled-setup".into(),
            None,
            Some(ManagedWorktreeSource::Ref),
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            disabled_setup_wt.carried_ignored_paths,
            vec![RelPath::new(".env.local").unwrap()]
        );
        assert!(disabled_setup_wt.setup.is_none());
        let disabled_dir = Path::new(disabled_setup_wt.worktree.workspace_path.as_str());
        assert_eq!(
            fs::read_to_string(disabled_dir.join(".env.local")).unwrap(),
            "PORT=4200\n"
        );
        assert!(!disabled_dir.join(".env").exists());
        assert!(!disabled_dir.join("build/cache.bin").exists());
        assert!(!disabled_dir.join(".setup-ran").exists());

        // 4. Enabling project setup runs the command and retains output.
        crate::project_details::update(
            state.path(),
            &project_id,
            &workspace,
            None,
            None,
            Some(ProjectWorktreeSetup {
                enabled: true,
                command: Some(setup_command("printf 'setup-ready\\n' && printf 'ok' > .setup-ran",r#"powershell.exe -NoLogo -NoProfile -Command "[Console]::Write('setup-ready'+[char]10);[IO.File]::WriteAllText('.setup-ran','ok')""#)),
                timeout_seconds: Some(if cfg!(windows) {120} else {30}),
            }),
        )
        .unwrap();
        let passed_wt = create(
            state.path(),
            workspace.clone(),
            &repo_with_include.revision,
            "synchord/setup-passed".into(),
            None,
            Some(ManagedWorktreeSource::Ref),
            None,
        )
        .await
        .unwrap();
        let setup_res = passed_wt.setup.expect("setup result must be recorded");
        assert_eq!(setup_res.status, WorktreeSetupStatus::Passed);
        assert_eq!(setup_res.exit_code, Some(0));
        assert_eq!(setup_res.stdout_tail, "setup-ready\n");
        let passed_dir = Path::new(passed_wt.worktree.workspace_path.as_str());
        assert_eq!(
            fs::read_to_string(passed_dir.join(".setup-ran")).unwrap(),
            "ok"
        );

        // 5. A failing setup command retains stderr/exit_code and reports Failed truthfully.
        crate::project_details::update(
            state.path(),
            &project_id,
            &workspace,
            None,
            None,
            Some(ProjectWorktreeSetup {
                enabled: true,
                command: Some(setup_command("printf 'setup-failed-msg\\n' >&2; exit 9",r#"powershell.exe -NoLogo -NoProfile -Command "[Console]::Error.Write('setup-failed-msg'+[char]10);exit 9""#)),
                timeout_seconds: Some(if cfg!(windows) {120} else {30}),
            }),
        )
        .unwrap();
        let failed_wt = create(
            state.path(),
            workspace.clone(),
            &repo_with_include.revision,
            "synchord/setup-failed".into(),
            None,
            Some(ManagedWorktreeSource::Ref),
            None,
        )
        .await
        .unwrap();
        let failed_res = failed_wt.setup.expect("failed setup result must be kept");
        assert_eq!(failed_res.status, WorktreeSetupStatus::Failed);
        assert_eq!(failed_res.exit_code, Some(9));
        assert_eq!(failed_res.stderr_tail, "setup-failed-msg\n");
        assert_eq!(
            failed_wt.worktree.setup.as_ref().map(|s| s.status),
            Some(WorktreeSetupStatus::Failed)
        );
    }

    #[tokio::test]
    async fn setup_retries_failed_worktree_and_refuses_concurrent_run_for_same_worktree() {
        let repository = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        setup_repository(repository.path());
        fs::write(
            repository.path().join(".gitignore"),
            ".retry-started\n.retry-release\n",
        )
        .unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["add", ".gitignore"])
                .current_dir(repository.path())
                .status()
                .unwrap()
                .success()
        );
        assert!(
            std::process::Command::new("git")
                .args(["commit", "-m", "ignore retry markers"])
                .current_dir(repository.path())
                .status()
                .unwrap()
                .success()
        );

        let workspace = AgentPath::new(repository.path().to_string_lossy()).unwrap();
        let project_id = synchord_protocol::WorkspaceRootId::new();
        crate::project_details::update(
            state.path(),
            &project_id,
            &workspace,
            Some("Repo".into()),
            None,
            Some(ProjectWorktreeSetup {
                enabled: true,
                command: Some(setup_command("printf 'initial-fail\\n' >&2; exit 4",r#"powershell.exe -NoLogo -NoProfile -Command "[Console]::Error.Write('initial-fail'+[char]10);exit 4""#)),
                timeout_seconds: Some(if cfg!(windows) {120} else {30}),
            }),
        )
        .unwrap();

        let (repo_state, _) = list(state.path(), &workspace, &[]).await.unwrap();
        let created = create(
            state.path(),
            workspace.clone(),
            &repo_state.revision,
            "synchord/retryable".into(),
            None,
            Some(ManagedWorktreeSource::Ref),
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            created.setup.as_ref().map(|s| s.status),
            Some(WorktreeSetupStatus::Failed)
        );
        assert_eq!(created.setup.as_ref().and_then(|s| s.exit_code), Some(4));

        crate::project_details::update(
            state.path(),
            &project_id,
            &workspace,
            None,
            None,
            Some(ProjectWorktreeSetup {
                enabled: true,
                command: Some(
                    setup_command("printf 'started' > .retry-started; while [ ! -f .retry-release ]; do sleep 0.02; done; printf 'retried-ok\\n'",r#"powershell.exe -NoLogo -NoProfile -Command "[IO.File]::WriteAllText('.retry-started','started');while(!(Test-Path .retry-release)){Start-Sleep -Milliseconds 20};[Console]::Write('retried-ok'+[char]10)""#),
                ),
                timeout_seconds: Some(if cfg!(windows) {120} else {30}),
            }),
        )
        .unwrap();

        let state_path = state.path().to_path_buf();
        let worktree_id = created.worktree.id.clone();
        let worktree_dir = Path::new(created.worktree.workspace_path.as_str()).to_path_buf();
        let retry_task = tokio::spawn(async move { setup(&state_path, &worktree_id, &[]).await });

        tokio::time::timeout(
            Duration::from_secs(if cfg!(windows) { 45 } else { 5 }),
            async {
                while !worktree_dir.join(".retry-started").exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            },
        )
        .await
        .expect("retry setup script must start");

        let duplicate_err = match prepare_setup(state.path(), &created.worktree.id).await {
            Ok(_) => panic!("concurrent setup on the same worktree must be refused"),
            Err(error) => error,
        };
        assert!(
            duplicate_err.contains("already running"),
            "unexpected duplicate error: {duplicate_err}"
        );

        let remove_err = remove(
            state.path(),
            &created.worktree.id,
            &created.worktree.revision,
            false,
            &[],
        )
        .await
        .unwrap_err();
        assert!(
            remove_err.contains("currently running"),
            "unexpected remove error while setup runs: {remove_err}"
        );

        fs::write(worktree_dir.join(".retry-release"), "go").unwrap();
        let retried = retry_task.await.unwrap().unwrap();
        assert_eq!(retried.setup.status, WorktreeSetupStatus::Passed);
        assert_eq!(retried.setup.exit_code, Some(0));
        assert_eq!(retried.setup.stdout_tail, "retried-ok\n");
        assert_eq!(retried.worktree.setup, Some(retried.setup.clone()));

        let (_, listed) = list(state.path(), &workspace, &[]).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].setup, Some(retried.setup));
    }

    #[tokio::test]
    async fn slow_worktree_setup_releases_locks_so_git_mutation_completes_first() {
        let repository = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        setup_repository(repository.path());
        fs::write(
            repository.path().join(".gitignore"),
            ".slow-setup-started\n.slow-setup-release\n",
        )
        .unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["add", ".gitignore"])
                .current_dir(repository.path())
                .status()
                .unwrap()
                .success()
        );
        assert!(
            std::process::Command::new("git")
                .args(["commit", "-m", "ignore slow setup marker"])
                .current_dir(repository.path())
                .status()
                .unwrap()
                .success()
        );

        let workspace = AgentPath::new(repository.path().to_string_lossy()).unwrap();
        let project_id = synchord_protocol::WorkspaceRootId::new();
        crate::project_details::update(
            state.path(),
            &project_id,
            &workspace,
            Some("Repo".into()),
            None,
            Some(ProjectWorktreeSetup {
                enabled: true,
                command: Some(
                    setup_command("printf 'started' > .slow-setup-started; while [ ! -f .slow-setup-release ]; do sleep 0.02; done; printf 'slow-setup-done\\n'",r#"powershell.exe -NoLogo -NoProfile -Command "[IO.File]::WriteAllText('.slow-setup-started','started');while(!(Test-Path .slow-setup-release)){Start-Sleep -Milliseconds 20};[Console]::Write('slow-setup-done'+[char]10)""#),
                ),
                timeout_seconds: Some(if cfg!(windows) {120} else {30}),
            }),
        )
        .unwrap();

        let session_lifecycle = std::sync::Arc::new(tokio::sync::Mutex::new(()));
        let worktree_mutation = std::sync::Arc::new(tokio::sync::Mutex::new(()));
        let git_mutation = std::sync::Arc::new(tokio::sync::Mutex::new(()));

        let (before, _) = list(state.path(), &workspace, &[]).await.unwrap();
        let state_path = state.path().to_path_buf();
        let workspace_for_create = workspace.clone();
        let expected_rev = before.revision.clone();
        let lifecycle_for_create = session_lifecycle.clone();
        let wt_lock_for_create = worktree_mutation.clone();
        let git_lock_for_create = git_mutation.clone();

        let create_task = tokio::spawn(async move {
            let registered = {
                let _lifecycle = lifecycle_for_create.lock().await;
                let _mutation = wt_lock_for_create.lock().await;
                let _git = git_lock_for_create.lock().await;
                create_registered(
                    &state_path,
                    workspace_for_create,
                    &expected_rev,
                    "synchord/slow-setup".into(),
                    None,
                    Some(ManagedWorktreeSource::Ref),
                    None,
                )
                .await
                .unwrap()
            };
            match registered {
                CreatedManagedWorktree::Ready(response) => *response,
                CreatedManagedWorktree::PendingSetup { carried, pending } => {
                    let completed = pending.run().await;
                    let _mutation = wt_lock_for_create.lock().await;
                    completed
                        .into_create_response(&state_path, &[], carried)
                        .await
                        .unwrap()
                }
            }
        });

        // Wait until the new worktree is registered and its setup command has started sleeping.
        let slow_wt = tokio::time::timeout(
            Duration::from_secs(if cfg!(windows) { 45 } else { 5 }),
            async {
                loop {
                    let (_, worktrees) = list(state.path(), &workspace, &[]).await.unwrap();
                    if let Some(wt) = worktrees
                        .into_iter()
                        .find(|wt| wt.branch == "synchord/slow-setup")
                        && Path::new(wt.workspace_path.as_str())
                            .join(".slow-setup-started")
                            .exists()
                    {
                        break wt;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            },
        )
        .await
        .expect("worktree must be registered and setup must start before locks wait");

        assert!(
            slow_wt.setup.is_none(),
            "setup result must not be recorded before setup finishes"
        );
        assert!(
            !create_task.is_finished(),
            "slow setup should still be running"
        );

        // Perform a real Git mutation on the repository while the slow setup is still running,
        // acquiring the same service locks (`session_lifecycle`, `git_mutation`) that `main.rs` takes.
        fs::write(
            repository.path().join("concurrent.txt"),
            "mutated while setup runs\n",
        )
        .unwrap();
        {
            let _lifecycle = session_lifecycle.lock().await;
            let _git = git_mutation.lock().await;
            let status = crate::git::status(repository.path().to_path_buf())
                .await
                .unwrap();
            let mutated = crate::git::mutate(
                repository.path().to_path_buf(),
                status.revision,
                synchord_protocol::GitMutationKind::Stage,
                vec![RelPath::new("concurrent.txt").unwrap()],
                None,
                None,
            )
            .await
            .unwrap();
            let committed = crate::git::mutate(
                repository.path().to_path_buf(),
                mutated.status.revision,
                synchord_protocol::GitMutationKind::Commit,
                Vec::new(),
                Some("commit while setup runs".into()),
                None,
            )
            .await
            .unwrap();
            assert_eq!(
                committed.summary,
                "Created commit from reviewed staged changes"
            );
        }

        // The Git mutation finished BEFORE the slow setup completed.
        assert!(
            !create_task.is_finished(),
            "Git mutation must complete before the slow worktree setup finishes"
        );

        fs::write(
            Path::new(slow_wt.workspace_path.as_str()).join(".slow-setup-release"),
            "go",
        )
        .unwrap();
        let created = create_task.await.unwrap();
        let setup_res = created
            .setup
            .expect("setup result must be recorded after completion");
        assert_eq!(setup_res.status, WorktreeSetupStatus::Passed);
        assert_eq!(setup_res.stdout_tail, "slow-setup-done\n");
        assert_eq!(created.worktree.setup, Some(setup_res.clone()));

        let (_, listed) = list(state.path(), &workspace, &[]).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].setup, Some(setup_res));
    }
}

#[cfg(test)]
#[test]
fn registry_replacement_survives_process_kills() {
    crate::state_crash_tests::file(|root, generation| {
        let registry: Registry = serde_json::from_value(serde_json::json!({"entries":[{
            "id":"00000000-0000-4000-8000-000000000001", "repositoryPath":root,
            "workspacePath":root, "branch":"crash-fixture", "sourceDirtyAtCreation":false,
            "cleanupError":generation.repeat(16 * 1024)
        }]}))
        .unwrap();
        save_registry(root, &registry).unwrap();
        assert_eq!(load_registry(root).unwrap().entries.len(), 1);
        root.join(REGISTRY_FILE)
    });
}

#[cfg(test)]
#[test]
fn a_registry_written_beside_the_service_is_not_used_until_a_store_opens_it() {
    let entry = |path: &Path| {
        serde_json::json!({"entries":[{
            "id":"00000000-0000-4000-8000-000000000001", "repositoryPath":path,
            "workspacePath":path, "branch":"synchord/one", "sourceDirtyAtCreation":false
        }]})
    };
    let root = tempfile::tempdir().unwrap();
    let registry: Registry = serde_json::from_value(entry(root.path())).unwrap();
    save_registry(root.path(), &registry).unwrap();
    assert_eq!(load_registry(root.path()).unwrap().entries.len(), 1);
    let elsewhere = root.path().join("elsewhere");
    fs::write(
        root.path().join(REGISTRY_FILE),
        serde_json::to_vec(&entry(&elsewhere)).unwrap(),
    )
    .unwrap();
    assert_eq!(
        load_registry(root.path()).err().as_deref(),
        Some(REGISTRY_CHANGED)
    );
    // One planted where the service found none.
    let other = tempfile::tempdir().unwrap();
    assert!(load_registry(other.path()).unwrap().entries.is_empty());
    fs::write(
        other.path().join(REGISTRY_FILE),
        serde_json::to_vec(&entry(&elsewhere)).unwrap(),
    )
    .unwrap();
    assert!(load_registry(other.path()).is_err());
    // A store that opens now reads what is there, and goes on from it.
    remember_on_open(root.path());
    let read = load_registry(root.path()).unwrap();
    assert_eq!(
        read.entries[0].workspace_path.as_str(),
        elsewhere.to_str().unwrap()
    );
    save_registry(root.path(), &read).unwrap();
    assert!(load_registry(root.path()).is_ok());
}
