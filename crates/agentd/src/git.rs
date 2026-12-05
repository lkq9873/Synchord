use std::ffi::OsString;
pub(crate) mod own;
pub(crate) mod ownership;
pub(crate) mod path_limit;
pub(crate) mod repository_hooks;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use synchord_protocol::{
    AgentPath, CreateGitPullRequestParams, CreateGitPullRequestResponse, DiscardGitHunkParams,
    GetGitHistoryResponse, GetGitRemoteStatusResponse, GetGitStatusResponse, GitBranchSummary,
    GitChangeKind, GitCommitSummary, GitDiffHunk, GitDiffLayer, GitFileChange, GitHunkAction,
    GitMutationKind, GitPullRequestPreparation, GitPullRequestUnavailableReason, GitRemoteSummary,
    GitRepositoryStatus, GitUpstreamSummary, MutateGitHunkParams, MutateGitParams,
    MutateGitResponse, PushGitResponse, ReadGitDiffResponse, RelPath,
};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const MAX_STATUS_BYTES: usize = 4 * 1024 * 1024;
const MAX_DIFF_BYTES: usize = 1024 * 1024;
const MAX_HISTORY_BYTES: usize = 1024 * 1024;
const MAX_MUTATION_PATHS: usize = 128;
pub(crate) const GIT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub(crate) struct GitError(String);

impl GitError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for GitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for GitError {}

pub(crate) async fn status(workspace_root: PathBuf) -> Result<GetGitStatusResponse, GitError> {
    // The revision includes observed file paths. Windows canonicalization also
    // removes short-name/verbatim spellings, so the same files yield the same
    // revision when selected through Git's root or an AgentPath alias.
    #[cfg(windows)]
    let workspace_root = canonical_or_plain(&workspace_root);
    let target_repository = AgentPath::new(workspace_root.to_string_lossy().to_string()).ok();
    let inside = run_git(&workspace_root, &["rev-parse", "--is-inside-work-tree"]).await?;
    if !inside.status.success() || trim_utf8(&inside.stdout)? != "true" {
        let repositories = target_repository
            .as_ref()
            .map(|repo| GitRepositoryStatus {
                repository: repo.clone(),
                root_path: None,
                attached_folders: vec![repo.clone()],
                name: repository_display_name(repo),
                primary: true,
                is_repository: false,
                branch: None,
                head: None,
                revision: "not-a-repository".to_owned(),
                changes: Vec::new(),
            })
            .into_iter()
            .collect();
        return Ok(GetGitStatusResponse {
            repository: false,
            target_repository,
            branch: None,
            head: None,
            revision: "not-a-repository".to_owned(),
            changes: Vec::new(),
            repositories,
        });
    }
    let root_path = repository_root_path(&workspace_root).await;
    let prefix = workspace_prefix(&workspace_root).await?;

    let branch_output = run_git(
        &workspace_root,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
    )
    .await?;
    let branch = branch_output
        .status
        .success()
        .then(|| trim_utf8(&branch_output.stdout))
        .transpose()?
        .filter(|value| !value.is_empty());
    let head_output = run_git(&workspace_root, &["rev-parse", "--short", "HEAD"]).await?;
    let head = head_output
        .status
        .success()
        .then(|| trim_utf8(&head_output.stdout))
        .transpose()?
        .filter(|value| !value.is_empty());

    let status_output = run_git(
        &workspace_root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--",
            ".",
        ],
    )
    .await?;
    require_success("git status", &status_output)?;
    if status_output.stdout.len() > MAX_STATUS_BYTES {
        return Err(GitError::new("git status output exceeds 4 MiB"));
    }
    let mut changes = normalize_changes(parse_porcelain_v1_z(&status_output.stdout)?, &prefix)?;
    changes.extend(untracked_directory_roots(&workspace_root, &changes)?);
    changes.sort_by(|left, right| left.path.as_str().cmp(right.path.as_str()));

    let index_output = run_git(&workspace_root, &["rev-parse", "--git-path", "index"]).await?;
    require_success("git rev-parse --git-path index", &index_output)?;
    let index_path = PathBuf::from(trim_utf8(&index_output.stdout)?);
    let index_path = if index_path.is_absolute() {
        index_path
    } else {
        workspace_root.join(index_path)
    };
    // One `symlink_metadata` per reported change: an untracked build tree can make
    // that thousands of blocking syscalls, so it must not run on a runtime worker
    // that is also carrying live Agent streams and terminal output.
    let observation = {
        let workspace_root = workspace_root.clone();
        let changes = changes.clone();
        tokio::task::spawn_blocking(move || {
            filesystem_observation(&workspace_root, &index_path, &changes)
        })
        .await
        .map_err(|error| GitError::new(format!("git status observation failed: {error}")))?
    };
    let revision = status_revision(head.as_deref(), &changes, &observation);
    let repositories = target_repository
        .as_ref()
        .map(|repo| GitRepositoryStatus {
            repository: repo.clone(),
            root_path,
            attached_folders: vec![repo.clone()],
            name: repository_display_name(repo),
            primary: true,
            is_repository: true,
            branch: branch.clone(),
            head: head.clone(),
            revision: revision.clone(),
            changes: changes.clone(),
        })
        .into_iter()
        .collect();
    Ok(GetGitStatusResponse {
        repository: true,
        target_repository,
        branch,
        head,
        revision,
        changes,
        repositories,
    })
}

pub(crate) async fn history(workspace_root: PathBuf) -> Result<GetGitHistoryResponse, GitError> {
    ensure_repository(&workspace_root).await?;
    let current = status(workspace_root.clone()).await?;
    let branches = local_branches(&workspace_root).await?;

    let log_output = run_git(
        &workspace_root,
        &["log", "-n", "50", "--format=%H%x09%h%x09%an%x09%aI%x09%s"],
    )
    .await?;
    let commits = if log_output.status.success() {
        if log_output.stdout.len() > MAX_HISTORY_BYTES {
            return Err(GitError::new("Git history output exceeds 1 MiB"));
        }
        trim_utf8(&log_output.stdout)?
            .lines()
            .filter_map(|line| {
                let mut fields = line.splitn(5, '\t');
                Some(GitCommitSummary {
                    id: fields.next()?.to_owned(),
                    short_id: fields.next()?.to_owned(),
                    author: fields.next()?.to_owned(),
                    authored_at: fields.next()?.to_owned(),
                    subject: fields.next()?.to_owned(),
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    Ok(GetGitHistoryResponse {
        repository: current.target_repository,
        revision: Some(current.revision),
        branches,
        commits,
    })
}

/// The local branches, each with the checkout that has it. Where Git cannot
/// say (`%(worktreepath)` came with Git 2.23), the checkouts are left unsaid.
pub(crate) async fn local_branches(
    workspace_root: &Path,
) -> Result<Vec<GitBranchSummary>, GitError> {
    const FIELDS: &str = "%(refname:short)%09%(objectname:short)%09%(HEAD)";
    let format = |checkouts: bool| {
        format!(
            "--format={FIELDS}{}",
            if checkouts { "%09%(worktreepath)" } else { "" }
        )
    };
    let read = |format: String| async move {
        run_git(
            workspace_root,
            &[
                "for-each-ref",
                "--count=256",
                "--sort=refname",
                &format,
                "refs/heads",
            ],
        )
        .await
    };
    let mut output = read(format(true)).await?;
    if !output.status.success() {
        output = read(format(false)).await?;
    }
    require_success("git for-each-ref", &output)?;
    if output.stdout.len() > MAX_HISTORY_BYTES {
        return Err(GitError::new("Git branch output exceeds 1 MiB"));
    }
    Ok(trim_utf8(&output.stdout)?
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(4, '\t');
            let name = fields.next()?.to_owned();
            let head = fields.next()?.to_owned();
            let current = fields.next().is_some_and(|value| value.trim() == "*");
            let checked_out_at = fields
                .next()
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .and_then(|path| AgentPath::new(path).ok());
            (!name.is_empty() && !head.is_empty()).then_some(GitBranchSummary {
                name,
                head,
                current,
                checked_out_at,
            })
        })
        .collect())
}

pub(crate) async fn changed_paths_between(
    workspace_root: PathBuf,
    before: &str,
    after: &str,
) -> Result<Vec<RelPath>, GitError> {
    if before.len() > 128 || after.len() > 128 {
        return Err(GitError::new("Git commit identifier is invalid"));
    }
    let prefix = workspace_prefix(&workspace_root).await?;
    let output = run_git(
        &workspace_root,
        &["diff", "--name-only", "-z", before, after, "--", "."],
    )
    .await?;
    require_success("git diff --name-only", &output)?;
    if output.stdout.len() > MAX_STATUS_BYTES {
        return Err(GitError::new("Git changed-path output exceeds 4 MiB"));
    }
    output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
        .map(|record| {
            let path = rel_path_from_bytes(record)?;
            strip_workspace_prefix(&path, &prefix)
        })
        .collect()
}

pub(crate) async fn mutate(
    workspace_root: PathBuf,
    expected_revision: String,
    kind: GitMutationKind,
    paths: Vec<RelPath>,
    message: Option<String>,
    branch: Option<String>,
) -> Result<MutateGitResponse, GitError> {
    if expected_revision.len() > 128 {
        return Err(GitError::new("Git revision token is invalid"));
    }
    if paths.len() > MAX_MUTATION_PATHS {
        return Err(GitError::new("Git mutation accepts at most 128 paths"));
    }
    let before = status(workspace_root.clone()).await?;
    if !before.repository || before.revision != expected_revision {
        return Err(GitError::new(
            "Git state changed since review; refresh Changes and review again",
        ));
    }
    let summary = match kind {
        GitMutationKind::Stage => {
            require_mutation_paths(&paths)?;
            let mut arguments = vec!["add", "--"];
            arguments.extend(paths.iter().map(RelPath::as_str));
            let output = run_git(&workspace_root, &arguments).await?;
            require_success("git add", &output)?;
            format!("Staged {} path(s)", paths.len())
        }
        GitMutationKind::Unstage => {
            require_mutation_paths(&paths)?;
            let head = run_git(&workspace_root, &["rev-parse", "--verify", "HEAD"]).await?;
            let mut arguments = if head.status.success() {
                vec!["restore", "--staged", "--"]
            } else {
                vec!["rm", "--cached", "-r", "--"]
            };
            arguments.extend(paths.iter().map(RelPath::as_str));
            let output = run_git(&workspace_root, &arguments).await?;
            require_success("git unstage", &output)?;
            format!("Unstaged {} path(s)", paths.len())
        }
        GitMutationKind::Commit => {
            if !paths.is_empty() {
                return Err(GitError::new("commit does not accept path selection"));
            }
            if branch.is_some() {
                return Err(GitError::new("commit does not accept a branch target"));
            }
            let message = message.ok_or_else(|| GitError::new("commit message is required"))?;
            let message = message.trim();
            if message.is_empty()
                || message.len() > 4096
                || message.chars().any(|character| character == '\0')
            {
                return Err(GitError::new(
                    "commit message must contain 1–4096 safe characters",
                ));
            }
            let staged = run_git(
                &workspace_root,
                &["diff", "--cached", "--quiet", "--exit-code"],
            )
            .await?;
            if staged.status.success() {
                return Err(GitError::new("there are no staged changes to commit"));
            }
            if staged.status.code() != Some(1) {
                return Err(command_error("git diff --cached", &staged));
            }
            let output = run_git(&workspace_root, &["commit", "-m", message]).await?;
            require_success("git commit", &output)?;
            "Created commit from reviewed staged changes".to_owned()
        }
        GitMutationKind::RestoreWorktree => {
            require_mutation_paths(&paths)?;
            if branch.is_some() {
                return Err(GitError::new("restore does not accept a branch target"));
            }
            require_restore_paths(&before.changes, &paths)?;
            let head = run_git(&workspace_root, &["rev-parse", "--verify", "HEAD"]).await?;
            if !head.status.success() {
                return Err(GitError::new(
                    "cannot discard working-tree changes before the first commit",
                ));
            }
            let mut arguments = vec!["restore", "--worktree", "--source=HEAD", "--"];
            arguments.extend(paths.iter().map(RelPath::as_str));
            let output = run_git(&workspace_root, &arguments).await?;
            require_success("git restore --worktree", &output)?;
            format!("Discarded working-tree changes for {} path(s)", paths.len())
        }
        GitMutationKind::RemoveUntracked => {
            require_mutation_paths(&paths)?;
            if branch.is_some() {
                return Err(GitError::new(
                    "untracked removal does not accept a branch target",
                ));
            }
            require_untracked_files(&workspace_root, &before.changes, &paths)?;
            let mut arguments = vec!["clean", "-f", "--"];
            arguments.extend(paths.iter().map(RelPath::as_str));
            let output = run_git(&workspace_root, &arguments).await?;
            require_success("git clean", &output)?;
            for path in &paths {
                if workspace_root.join(path.as_str()).exists() {
                    return Err(GitError::new(format!(
                        "untracked file {} still exists after clean",
                        path.as_str()
                    )));
                }
            }
            format!("Deleted {} untracked file(s)", paths.len())
        }
        GitMutationKind::CreateBranch => {
            if !paths.is_empty() {
                return Err(GitError::new(
                    "branch creation does not accept path selection",
                ));
            }
            if message.is_some() {
                return Err(GitError::new(
                    "branch creation does not accept a commit message",
                ));
            }
            let branch = branch.ok_or_else(|| GitError::new("branch name is required"))?;
            let branch = create_local_branch(&workspace_root, &branch).await?;
            format!("Created and switched to branch {branch}")
        }
        GitMutationKind::SwitchBranch => {
            if !paths.is_empty() {
                return Err(GitError::new(
                    "branch switch does not accept path selection",
                ));
            }
            let branch = branch.ok_or_else(|| GitError::new("branch name is required"))?;
            let branch = validate_local_branch_name(&branch)?;
            if before.changes.iter().any(|change| {
                change.kind == GitChangeKind::Conflicted || change.staged || {
                    change.unstaged && change.kind != GitChangeKind::Untracked
                }
            }) {
                return Err(GitError::new(
                    "switch requires a clean index and tracked working tree; commit, stash, or discard first",
                ));
            }
            let current = before.branch.as_deref().unwrap_or("");
            if current == branch {
                return Err(GitError::new("already on the requested branch"));
            }
            let verified = run_git(
                &workspace_root,
                &[
                    "show-ref",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{branch}"),
                ],
            )
            .await?;
            if !verified.status.success() {
                return Err(GitError::new(
                    "branch switch accepts only an existing local branch",
                ));
            }
            let output = run_git(&workspace_root, &["switch", "--", branch]).await?;
            require_success("git switch", &output)?;
            format!("Switched to branch {branch}")
        }
        GitMutationKind::HardReset => {
            if !paths.is_empty() || branch.is_some() {
                return Err(GitError::new(
                    "hard reset does not accept path or branch selection",
                ));
            }
            hard_reset(&workspace_root, &before).await?
        }
        GitMutationKind::ForceCheckout => {
            if !paths.is_empty() {
                return Err(GitError::new(
                    "force checkout does not accept path selection",
                ));
            }
            let branch = branch.ok_or_else(|| GitError::new("branch name is required"))?;
            force_checkout(&workspace_root, &before, &branch).await?
        }
        GitMutationKind::RemoveUntrackedDir => {
            if branch.is_some() {
                return Err(GitError::new(
                    "untracked directory removal does not accept a branch target",
                ));
            }
            require_mutation_paths(&paths)?;
            remove_untracked_directories(&workspace_root, &before.changes, &paths).await?
        }
        GitMutationKind::UndoDestructive => {
            if !paths.is_empty() || branch.is_some() {
                return Err(GitError::new(
                    "undo does not accept path or branch selection",
                ));
            }
            undo_destructive(&workspace_root, &before).await?
        }
    };
    let undo_available = matches!(
        kind,
        GitMutationKind::HardReset
            | GitMutationKind::ForceCheckout
            | GitMutationKind::RemoveUntrackedDir
    ) && restore_record_exists(&workspace_root).await;
    let status = status(workspace_root).await?;
    Ok(MutateGitResponse {
        repository: status.target_repository.clone(),
        status,
        summary,
        undo_available,
    })
}

fn require_restore_paths(changes: &[GitFileChange], paths: &[RelPath]) -> Result<(), GitError> {
    for path in paths {
        let Some(change) = changes.iter().find(|change| change.path == *path) else {
            return Err(GitError::new(format!(
                "{} is not a reviewed working-tree change",
                path.as_str()
            )));
        };
        if change.kind == GitChangeKind::Conflicted {
            return Err(GitError::new(format!(
                "{} is conflicted; Synchord does not discard conflicted paths",
                path.as_str()
            )));
        }
        if change.kind == GitChangeKind::Untracked || !change.unstaged {
            return Err(GitError::new(format!(
                "{} has no unstaged tracked change to discard",
                path.as_str()
            )));
        }
    }
    Ok(())
}

fn require_untracked_files(
    workspace_root: &Path,
    changes: &[GitFileChange],
    paths: &[RelPath],
) -> Result<(), GitError> {
    for path in paths {
        let Some(change) = changes.iter().find(|change| change.path == *path) else {
            return Err(GitError::new(format!(
                "{} is not a reviewed untracked file",
                path.as_str()
            )));
        };
        if change.kind != GitChangeKind::Untracked {
            return Err(GitError::new(format!("{} is not untracked", path.as_str())));
        }
        let metadata = std::fs::symlink_metadata(workspace_root.join(path.as_str()))
            .map_err(|error| GitError::new(format!("cannot inspect {}: {error}", path.as_str())))?;
        if crate::path_guard::is_redirect(&metadata) || !metadata.file_type().is_file() {
            return Err(GitError::new(format!(
                "{} is not a regular untracked file; select an untracked directory for recursive delete",
                path.as_str()
            )));
        }
    }
    Ok(())
}

const RESTORE_NAME: &str = "synchord-restore";
const TRASH_NAME: &str = "synchord-trash";
const MAX_TRASH_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
struct RestoreRecord {
    kind: String,
    after_head: String,
    stash: Option<String>,
    previous_branch: Option<String>,
    previous_head: Option<String>,
    trash_id: Option<String>,
    paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    patch: Option<String>,
}

fn untracked_directory_roots(
    workspace_root: &Path,
    changes: &[GitFileChange],
) -> Result<Vec<GitFileChange>, GitError> {
    let mut roots = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for change in changes
        .iter()
        .filter(|change| change.kind == GitChangeKind::Untracked)
    {
        let Some((root, _)) = change.path.as_str().split_once('/') else {
            continue;
        };
        if !seen.insert(root.to_owned()) {
            continue;
        }
        if changes
            .iter()
            .any(|existing| existing.path.as_str() == root)
        {
            continue;
        }
        let metadata = match std::fs::symlink_metadata(workspace_root.join(root)) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if crate::path_guard::is_redirect(&metadata) || !metadata.file_type().is_dir() {
            continue;
        }
        roots.push(GitFileChange {
            path: RelPath::new(root).map_err(|error| GitError::new(error.to_string()))?,
            old_path: None,
            kind: GitChangeKind::Untracked,
            staged: false,
            unstaged: true,
            status: "??".to_owned(),
        });
    }
    Ok(roots)
}

fn restore_path(git_dir: &Path) -> PathBuf {
    git_dir.join(RESTORE_NAME)
}

async fn restore_record_exists(workspace_root: &Path) -> bool {
    git_dir(workspace_root)
        .await
        .ok()
        .is_some_and(|git_dir| restore_path(&git_dir).is_file())
}

async fn git_dir(workspace_root: &Path) -> Result<PathBuf, GitError> {
    let output = run_git(workspace_root, &["rev-parse", "--absolute-git-dir"]).await?;
    require_success("git rev-parse --absolute-git-dir", &output)?;
    Ok(PathBuf::from(trim_utf8(&output.stdout)?))
}

fn write_restore(git_dir: &Path, record: &RestoreRecord) -> Result<(), GitError> {
    let encoded = serde_json::to_vec(record)
        .map_err(|error| GitError::new(format!("cannot encode restore record: {error}")))?;
    crate::atomic_file::write(&restore_path(git_dir), &encoded)
        .map_err(|error| GitError::new(format!("cannot write restore record: {error}")))?;
    // The record is one slot, so writing it makes every other trash directory
    // unreachable: nothing else ever reads that path again. Without this, a
    // second reviewed directory deletion left the first one's files under
    // `.git` for good, and the documented 32 MiB became per operation with no
    // ceiling across them.
    sweep_trash(git_dir, record.trash_id.as_deref());
    Ok(())
}

/// Remove every restore trash except the one the current record names.
fn sweep_trash(git_dir: &Path, keep: Option<&str>) {
    let Ok(entries) = std::fs::read_dir(git_dir.join(TRASH_NAME)) else {
        return;
    };
    for entry in entries.flatten() {
        if keep.is_some_and(|keep| entry.file_name() == *keep) {
            continue;
        }
        let _ = std::fs::remove_dir_all(entry.path());
    }
}

fn read_restore(git_dir: &Path) -> Result<RestoreRecord, GitError> {
    let bytes = std::fs::read(restore_path(git_dir))
        .map_err(|_| GitError::new("no destructive Git undo is available"))?;
    serde_json::from_slice(&bytes)
        .map_err(|_| GitError::new("destructive Git undo record is invalid"))
}

fn clear_restore(git_dir: &Path) {
    let _ = std::fs::remove_file(restore_path(git_dir));
    sweep_trash(git_dir, None);
}

fn tracked_dirty(changes: &[GitFileChange]) -> bool {
    changes
        .iter()
        .any(|change| change.kind != GitChangeKind::Untracked && (change.staged || change.unstaged))
}

/// The ref that keeps the undo record's commit alive.
///
/// `git stash create` writes a commit **no ref points at**, by design. An
/// unreachable object survives only until it is pruned, so `git gc --prune=now`
/// -- or an ordinary `gc` past the two-week grace -- would leave `undo`
/// reporting a stash-apply failure with the work already gone. Reproduced
/// against git 2.53.0: after a prune the object is gone and `git stash apply`
/// answers `is not a stash-like commit`.
///
/// A ref of Synchord's own rather than `git stash store`. Storing puts the
/// record on the user's stash stack -- it appears in their `git stash list` as
/// `stash@{0}` and their next `git stash pop` consumes it -- and Synchord does
/// not write to surfaces the user drives. Verified: with this ref the object
/// survives `reflog expire --expire=now --all` plus `gc --prune=now`, applies
/// cleanly, and `git stash list` stays empty.
const UNDO_REF: &str = "refs/synchord/undo";

async fn stash_create(workspace_root: &Path) -> Result<Option<String>, GitError> {
    let output = run_git(workspace_root, &["stash", "create"]).await?;
    if !output.status.success() {
        return Ok(None);
    }
    let sha = trim_utf8(&output.stdout)?;
    let Some(sha) = (!sha.is_empty()).then_some(sha) else {
        return Ok(None);
    };
    // Anchored before the record names it. A record pointing at an object that
    // was never anchored is the failure this exists to prevent, so the anchor
    // failing means no stash is recorded rather than one that may evaporate.
    let anchored = run_git(workspace_root, &["update-ref", UNDO_REF, &sha]).await?;
    if !anchored.status.success() {
        return Ok(None);
    }
    Ok(Some(sha))
}

/// Drop the anchor, so the object becomes collectable again.
///
/// Best effort: a repository that will not delete the ref leaves one reachable
/// commit behind, which costs space and loses nothing. Failing the operation
/// over it would be worse.
async fn release_undo_anchor(workspace_root: &Path) {
    let _ = run_git(workspace_root, &["update-ref", "-d", UNDO_REF]).await;
}

pub(crate) async fn current_head(workspace_root: &Path) -> Result<String, GitError> {
    let output = run_git(workspace_root, &["rev-parse", "HEAD"]).await?;
    require_success("git rev-parse HEAD", &output)?;
    trim_utf8(&output.stdout)
}

async fn hard_reset(
    workspace_root: &Path,
    before: &GetGitStatusResponse,
) -> Result<String, GitError> {
    if !tracked_dirty(&before.changes) {
        return Err(GitError::new(
            "hard reset requires discarded tracked changes",
        ));
    }
    let git_dir = git_dir(workspace_root).await?;
    let stash = stash_create(workspace_root).await?;
    let output = run_git(workspace_root, &["reset", "--hard", "HEAD"]).await?;
    require_success("git reset --hard HEAD", &output)?;
    let after_head = current_head(workspace_root).await?;
    write_restore(
        &git_dir,
        &RestoreRecord {
            kind: "hard_reset".to_owned(),
            after_head,
            stash,
            previous_branch: before.branch.clone(),
            previous_head: before.head.clone(),
            trash_id: None,
            paths: before
                .changes
                .iter()
                .filter(|change| change.kind != GitChangeKind::Untracked)
                .map(|change| change.path.as_str().to_owned())
                .collect(),
            patch: None,
        },
    )?;
    Ok("Reset the index and working tree to HEAD. Undo is available until the next destructive Git action.".to_owned())
}

async fn force_checkout(
    workspace_root: &Path,
    before: &GetGitStatusResponse,
    branch: &str,
) -> Result<String, GitError> {
    let branch = validate_local_branch_name(branch)?;
    if before.branch.as_deref() == Some(branch) {
        return Err(GitError::new("already on the requested branch"));
    }
    let verified = run_git(
        workspace_root,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .await?;
    if !verified.status.success() {
        return Err(GitError::new(
            "force checkout accepts only an existing local branch",
        ));
    }
    let git_dir = git_dir(workspace_root).await?;
    let stash = stash_create(workspace_root).await?;
    let previous_head = current_head(workspace_root).await.ok();
    let output = run_git(
        workspace_root,
        &["switch", "--discard-changes", "--", branch],
    )
    .await?;
    require_success("git switch --discard-changes", &output)?;
    let after_head = current_head(workspace_root).await?;
    write_restore(
        &git_dir,
        &RestoreRecord {
            kind: "force_checkout".to_owned(),
            after_head,
            stash,
            previous_branch: before.branch.clone(),
            previous_head,
            trash_id: None,
            paths: Vec::new(),
            patch: None,
        },
    )?;
    Ok(format!(
        "Force-switched to {branch}, discarding tracked working-tree changes. Undo is available until the next destructive Git action."
    ))
}

/// Bytes this directory would move into the restore trash, refusing as soon as
/// `budget` is passed.
///
/// The budget is the *remaining* allowance for the whole reviewed operation.
/// It used to be `MAX_TRASH_BYTES` afresh on every selected path, so a review
/// of 128 paths could move 128 times the documented bound.
fn directory_size(path: &Path, budget: u64) -> Result<u64, GitError> {
    let mut total = 0_u64;
    let mut pending = vec![path.to_path_buf()];
    while let Some(current) = pending.pop() {
        let entries = std::fs::read_dir(&current).map_err(|error| {
            GitError::new(format!("cannot inspect {}: {error}", current.display()))
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| GitError::new(format!("cannot inspect: {error}")))?;
            let metadata = std::fs::symlink_metadata(entry.path()).map_err(|error| {
                GitError::new(format!(
                    "cannot inspect {}: {error}",
                    entry.path().display()
                ))
            })?;
            if crate::path_guard::is_redirect(&metadata) {
                continue;
            }
            if metadata.is_dir() {
                pending.push(entry.path());
            } else {
                total = total.saturating_add(metadata.len());
                if total > budget {
                    return Err(GitError::new(
                        "the selected untracked directories exceed the 32 MiB restore bound",
                    ));
                }
            }
        }
    }
    Ok(total)
}

async fn remove_untracked_directories(
    workspace_root: &Path,
    changes: &[GitFileChange],
    paths: &[RelPath],
) -> Result<String, GitError> {
    let mut reviewed_bytes = 0_u64;
    for path in paths {
        let Some(change) = changes.iter().find(|change| change.path == *path) else {
            return Err(GitError::new(format!(
                "{} is not a reviewed untracked path",
                path.as_str()
            )));
        };
        if change.kind != GitChangeKind::Untracked {
            return Err(GitError::new(format!("{} is not untracked", path.as_str())));
        }
        let target = workspace_root.join(path.as_str());
        let metadata = std::fs::symlink_metadata(&target)
            .map_err(|error| GitError::new(format!("cannot inspect {}: {error}", path.as_str())))?;
        if crate::path_guard::is_redirect(&metadata) || !metadata.is_dir() {
            return Err(GitError::new(format!(
                "{} is not an untracked directory",
                path.as_str()
            )));
        }
        let tracked = run_git(workspace_root, &["ls-files", "--", path.as_str()]).await?;
        require_success("git ls-files", &tracked)?;
        if !trim_utf8(&tracked.stdout)?.is_empty() {
            return Err(GitError::new(format!(
                "{} contains tracked files",
                path.as_str()
            )));
        }
        reviewed_bytes = reviewed_bytes.saturating_add(directory_size(
            &target,
            MAX_TRASH_BYTES.saturating_sub(reviewed_bytes),
        )?);
    }
    let git_dir = git_dir(workspace_root).await?;
    let trash_id = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
    );
    let trash_root = git_dir.join(TRASH_NAME).join(&trash_id);
    std::fs::create_dir_all(&trash_root)
        .map_err(|error| GitError::new(format!("cannot create restore trash: {error}")))?;
    for path in paths {
        let source = workspace_root.join(path.as_str());
        let destination = trash_root.join(path.as_str());
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| GitError::new(format!("cannot create restore trash: {error}")))?;
        }
        std::fs::rename(&source, &destination).map_err(|error| {
            GitError::new(format!(
                "cannot move {} to restore trash: {error}",
                path.as_str()
            ))
        })?;
    }
    write_restore(
        &git_dir,
        &RestoreRecord {
            kind: "remove_untracked_dir".to_owned(),
            after_head: current_head(workspace_root)
                .await
                .unwrap_or_else(|_| "unborn".to_owned()),
            stash: None,
            previous_branch: None,
            previous_head: None,
            trash_id: Some(trash_id),
            paths: paths.iter().map(|path| path.as_str().to_owned()).collect(),
            patch: None,
        },
    )?;
    Ok(format!(
        "Moved {} untracked director(ies) to a restore trash under .git. Undo is available until the next destructive Git action.",
        paths.len()
    ))
}

async fn undo_destructive(
    workspace_root: &Path,
    before: &GetGitStatusResponse,
) -> Result<String, GitError> {
    let git_dir = git_dir(workspace_root).await?;
    let record = read_restore(&git_dir)?;
    if let Some(head) = before.head.as_deref()
        && !record.after_head.starts_with(head)
        && !head.starts_with(&record.after_head)
    {
        return Err(GitError::new(
            "Git HEAD changed since the destructive action; undo is no longer safe",
        ));
    }
    match record.kind.as_str() {
        "hard_reset" => {
            if let Some(stash) = &record.stash {
                let output = run_git(workspace_root, &["stash", "apply", "--quiet", stash]).await?;
                require_success("git stash apply", &output)?;
            }
        }
        "force_checkout" => {
            let Some(previous_branch) = record.previous_branch.as_deref() else {
                return Err(GitError::new(
                    "force checkout undo is missing the previous branch",
                ));
            };
            let output = run_git(
                workspace_root,
                &["switch", "--discard-changes", "--", previous_branch],
            )
            .await?;
            require_success("git switch undo", &output)?;
            if let Some(stash) = &record.stash {
                let output = run_git(workspace_root, &["stash", "apply", "--quiet", stash]).await?;
                require_success("git stash apply", &output)?;
            }
        }
        "remove_untracked_dir" => {
            let Some(trash_id) = &record.trash_id else {
                return Err(GitError::new("directory undo is missing restore trash"));
            };
            let trash_root = git_dir.join(TRASH_NAME).join(trash_id);
            for path in &record.paths {
                let destination = workspace_root.join(path);
                if destination.exists() {
                    return Err(GitError::new(format!(
                        "{path} already exists; refusing to overwrite during undo"
                    )));
                }
                let source = trash_root.join(path);
                if let Some(parent) = destination.parent() {
                    std::fs::create_dir_all(parent).map_err(|error| {
                        GitError::new(format!("cannot restore {path}: {error}"))
                    })?;
                }
                std::fs::rename(&source, &destination)
                    .map_err(|error| GitError::new(format!("cannot restore {path}: {error}")))?;
            }
            let _ = std::fs::remove_dir_all(trash_root);
        }
        "discard_hunk" => {
            let Some(patch) = record.patch.as_deref() else {
                return Err(GitError::new(
                    "hunk discard undo record is missing its patch",
                ));
            };
            apply_worktree_patch(workspace_root, patch.as_bytes(), false, true).await?;
            apply_worktree_patch(workspace_root, patch.as_bytes(), false, false).await?;
        }
        _ => return Err(GitError::new("unknown destructive Git undo record")),
    }
    // The record is spent, so the commit it anchored can be collected again.
    release_undo_anchor(workspace_root).await;
    clear_restore(&git_dir);
    Ok("Restored the previous Git working tree from the bounded undo record.".to_owned())
}

fn validate_local_branch_name(name: &str) -> Result<&str, GitError> {
    let name = name.trim();
    if name.is_empty() || name.len() > 128 {
        return Err(GitError::new("branch name must contain 1–128 characters"));
    }
    if name == "HEAD"
        || name.starts_with('-')
        || name.contains('\0')
        || name.contains("..")
        || name.contains('\\')
        || name.contains([' ', '\t', '\n', '\r', ':'])
    {
        return Err(GitError::new("branch name is not a safe local ref"));
    }
    Ok(name)
}

fn require_mutation_paths(paths: &[RelPath]) -> Result<(), GitError> {
    if paths.is_empty() {
        Err(GitError::new("select at least one path"))
    } else {
        Ok(())
    }
}

async fn ensure_repository(workspace_root: &Path) -> Result<(), GitError> {
    let inside = run_git(workspace_root, &["rev-parse", "--is-inside-work-tree"]).await?;
    if inside.status.success() && trim_utf8(&inside.stdout)? == "true" {
        Ok(())
    } else {
        Err(GitError::new("workspace is not inside a Git repository"))
    }
}

fn status_revision(head: Option<&str>, changes: &[GitFileChange], observation: &str) -> String {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in head
        .unwrap_or("unborn")
        .bytes()
        .chain(observation.bytes())
        .chain(changes.iter().flat_map(|change| {
            change
                .status
                .bytes()
                .chain(change.path.as_str().bytes())
                .chain(
                    change
                        .old_path
                        .as_ref()
                        .into_iter()
                        .flat_map(|path| path.as_str().bytes()),
                )
        }))
    {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn filesystem_observation(
    workspace_root: &Path,
    index_path: &Path,
    changes: &[GitFileChange],
) -> String {
    let mut result = String::new();
    for path in std::iter::once(index_path.to_path_buf()).chain(
        changes
            .iter()
            .map(|change| workspace_root.join(change.path.as_str())),
    ) {
        result.push_str(&path.to_string_lossy());
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) => {
                result.push(':');
                result.push_str(&metadata.len().to_string());
                result.push(':');
                let modified = metadata
                    .modified()
                    .ok()
                    .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
                    .map(|value| value.as_nanos())
                    .unwrap_or_default();
                result.push_str(&modified.to_string());
                result.push(':');
                result.push(if crate::path_guard::is_redirect(&metadata) {
                    'l'
                } else if metadata.is_dir() {
                    'd'
                } else {
                    'f'
                });
            }
            Err(_) => result.push_str(":missing"),
        }
        result.push('\n');
    }
    result
}

pub(crate) async fn read_diff(
    workspace_root: PathBuf,
    path: RelPath,
) -> Result<ReadGitDiffResponse, GitError> {
    let inside = run_git(&workspace_root, &["rev-parse", "--is-inside-work-tree"]).await?;
    if !inside.status.success() || trim_utf8(&inside.stdout)? != "true" {
        return Err(GitError::new("workspace is not inside a Git repository"));
    }
    let prefix = workspace_prefix(&workspace_root).await?;

    let path_status = run_git(
        &workspace_root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--",
            path.as_str(),
        ],
    )
    .await?;
    require_success("git status", &path_status)?;
    let changes = normalize_changes(parse_porcelain_v1_z(&path_status.stdout)?, &prefix)?;
    let untracked = changes
        .iter()
        .any(|change| change.path == path && change.kind == GitChangeKind::Untracked);

    let staged = if untracked {
        Vec::new()
    } else {
        let output = run_git(
            &workspace_root,
            &[
                "diff",
                "--cached",
                "--no-ext-diff",
                "--no-color",
                "--",
                path.as_str(),
            ],
        )
        .await?;
        require_success("git diff --cached", &output)?;
        output.stdout
    };
    let unstaged = if untracked {
        let output = run_git(
            &workspace_root,
            &[
                "diff",
                "--no-index",
                "--no-ext-diff",
                "--no-color",
                "--",
                "/dev/null",
                path.as_str(),
            ],
        )
        .await?;
        if !output.status.success() && output.status.code() != Some(1) {
            return Err(command_error("git diff", &output));
        }
        output.stdout
    } else {
        let output = run_git(
            &workspace_root,
            &["diff", "--no-ext-diff", "--no-color", "--", path.as_str()],
        )
        .await?;
        require_success("git diff", &output)?;
        output.stdout
    };

    let combined = [staged.as_slice(), unstaged.as_slice()].concat();
    let (patch, truncated) = bounded_utf8(combined, MAX_DIFF_BYTES)?;
    let mut hunks = Vec::new();
    if !truncated {
        let staged_patch = bounded_utf8(staged, MAX_DIFF_BYTES)?.0;
        let unstaged_patch = bounded_utf8(unstaged, MAX_DIFF_BYTES)?.0;
        hunks = parse_diff_hunks(&staged_patch, GitDiffLayer::Staged);
        hunks.extend(parse_diff_hunks(&unstaged_patch, GitDiffLayer::Unstaged));
    }
    let current = status(workspace_root).await?;
    Ok(ReadGitDiffResponse {
        repository: current.target_repository,
        path,
        revision: current.revision,
        patch,
        truncated,
        hunks,
    })
}

pub(crate) async fn mutate_hunk(
    workspace_root: PathBuf,
    expected_revision: String,
    path: RelPath,
    layer: GitDiffLayer,
    hunk_id: String,
    action: Option<GitHunkAction>,
) -> Result<MutateGitResponse, GitError> {
    let resolved_action = action.unwrap_or(match layer {
        GitDiffLayer::Unstaged => GitHunkAction::Stage,
        GitDiffLayer::Staged => GitHunkAction::Unstage,
    });
    match (resolved_action, layer) {
        (GitHunkAction::Discard, GitDiffLayer::Unstaged) => {
            return discard_hunk(workspace_root, expected_revision, path, hunk_id).await;
        }
        (GitHunkAction::Discard, GitDiffLayer::Staged) => {
            return Err(GitError::new(
                "cannot discard a staged hunk; unstage it first or select an unstaged worktree hunk",
            ));
        }
        (GitHunkAction::Stage, GitDiffLayer::Staged) => {
            return Err(GitError::new("staging a hunk requires an unstaged hunk"));
        }
        (GitHunkAction::Unstage, GitDiffLayer::Unstaged) => {
            return Err(GitError::new("unstaging a hunk requires a staged hunk"));
        }
        (GitHunkAction::Stage, GitDiffLayer::Unstaged)
        | (GitHunkAction::Unstage, GitDiffLayer::Staged) => {}
    }
    if expected_revision.trim().is_empty()
        || expected_revision.len() > 128
        || hunk_id.trim().is_empty()
        || hunk_id.len() > 128
    {
        return Err(GitError::new("Git review token is invalid"));
    }
    let before = status(workspace_root.clone()).await?;
    if !before.repository || before.revision != expected_revision {
        return Err(GitError::new(
            "Git state changed since review; refresh Changes and review again",
        ));
    }
    let reviewed = read_diff(workspace_root.clone(), path).await?;
    let hunk = reviewed
        .hunks
        .iter()
        .find(|hunk| hunk.layer == layer && hunk.id == hunk_id)
        .ok_or_else(|| GitError::new("reviewed Git hunk is no longer available"))?;
    let reverse = layer == GitDiffLayer::Staged;
    apply_cached_patch(&workspace_root, hunk.patch.as_bytes(), reverse, true).await?;
    apply_cached_patch(&workspace_root, hunk.patch.as_bytes(), reverse, false).await?;
    let status = status(workspace_root).await?;
    let summary = if reverse {
        "Unstaged one reviewed hunk"
    } else {
        "Staged one reviewed hunk"
    }
    .to_owned();
    Ok(MutateGitResponse {
        repository: status.target_repository.clone(),
        status,
        summary,
        undo_available: false,
    })
}

pub(crate) async fn discard_hunk(
    workspace_root: PathBuf,
    expected_revision: String,
    path: RelPath,
    hunk_id: String,
) -> Result<MutateGitResponse, GitError> {
    if expected_revision.trim().is_empty()
        || expected_revision.len() > 128
        || hunk_id.trim().is_empty()
        || hunk_id.len() > 128
    {
        return Err(GitError::new("Git review token is invalid"));
    }
    let before = status(workspace_root.clone()).await?;
    if !before.repository || before.revision != expected_revision {
        return Err(GitError::new(
            "Git state changed since review; refresh Changes and review again",
        ));
    }
    require_restore_paths(&before.changes, std::slice::from_ref(&path))?;
    let reviewed = read_diff(workspace_root.clone(), path.clone()).await?;
    if reviewed.revision != expected_revision {
        return Err(GitError::new(
            "Git state changed since review; refresh Changes and review again",
        ));
    }
    let hunk = reviewed
        .hunks
        .iter()
        .find(|hunk| hunk.layer == GitDiffLayer::Unstaged && hunk.id == hunk_id)
        .ok_or_else(|| GitError::new("reviewed Git hunk is no longer available"))?;
    apply_worktree_patch(&workspace_root, hunk.patch.as_bytes(), true, true).await?;
    apply_worktree_patch(&workspace_root, hunk.patch.as_bytes(), true, false).await?;
    release_undo_anchor(&workspace_root).await;
    let git_dir = git_dir(&workspace_root).await?;
    let after_head = current_head(&workspace_root)
        .await
        .unwrap_or_else(|_| "unborn".to_owned());
    write_restore(
        &git_dir,
        &RestoreRecord {
            kind: "discard_hunk".to_owned(),
            after_head,
            stash: None,
            previous_branch: before.branch.clone(),
            previous_head: before.head.clone(),
            trash_id: None,
            paths: vec![path.as_str().to_owned()],
            patch: Some(hunk.patch.clone()),
        },
    )?;
    let undo_available = restore_record_exists(&workspace_root).await;
    let status = status(workspace_root).await?;
    Ok(MutateGitResponse {
        repository: status.target_repository.clone(),
        status,
        summary: format!(
            "Discarded one reviewed hunk in {}. Undo is available until the next destructive Git action.",
            path.as_str()
        ),
        undo_available,
    })
}

#[derive(Clone, Debug)]
pub(crate) struct ResolvedSessionRepository {
    pub repository: AgentPath,
    canonical_repository: PathBuf,
    pub root_path: Option<AgentPath>,
    canonical_root: Option<PathBuf>,
    pub attached_folders: Vec<AgentPath>,
    canonical_attached_folders: Vec<PathBuf>,
    pub name: String,
    pub primary: bool,
}

fn canonical_or_plain(path: &Path) -> PathBuf {
    synchord_protocol::native_path_identity(
        &std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
    )
}

fn repository_display_name(path: &AgentPath) -> String {
    Path::new(path.as_str())
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(path.as_str())
        .to_owned()
}

pub(crate) async fn repository_root_path(workspace_root: &Path) -> Option<AgentPath> {
    let output = run_git(workspace_root, &["rev-parse", "--show-toplevel"])
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = trim_utf8(&output.stdout).ok()?;
    if raw.is_empty() {
        return None;
    }
    AgentPath::new(raw).ok()
}

pub(crate) async fn resolve_session_repositories(
    primary_workspace: &AgentPath,
    extra_folders: &[String],
) -> Vec<ResolvedSessionRepository> {
    let mut resolved: Vec<ResolvedSessionRepository> = Vec::new();
    let candidates = std::iter::once((primary_workspace.clone(), true)).chain(
        extra_folders.iter().filter_map(|raw| {
            AgentPath::new(raw.clone())
                .ok()
                .map(|folder| (folder, false))
        }),
    );
    for (folder, is_primary) in candidates {
        let canonical_folder = canonical_or_plain(Path::new(folder.as_str()));
        let root_path = repository_root_path(Path::new(folder.as_str())).await;
        let canonical_root = root_path
            .as_ref()
            .map(|root| canonical_or_plain(Path::new(root.as_str())));

        if let Some(existing) = resolved.iter_mut().find(|entry| {
            entry.canonical_repository == canonical_folder
                || entry.canonical_attached_folders.contains(&canonical_folder)
                || (canonical_root.is_some()
                    && entry.canonical_root == canonical_root
                    && (canonical_folder.starts_with(&entry.canonical_repository)
                        || entry.canonical_repository.starts_with(&canonical_folder)))
        }) {
            if canonical_root.is_some()
                && existing.canonical_repository.starts_with(&canonical_folder)
                && canonical_folder != existing.canonical_repository
            {
                existing.repository = folder.clone();
                existing.canonical_repository = canonical_folder.clone();
                existing.name = repository_display_name(&folder);
            }
            if !existing.attached_folders.contains(&folder) {
                existing.attached_folders.push(folder);
            }
            if !existing
                .canonical_attached_folders
                .contains(&canonical_folder)
            {
                existing.canonical_attached_folders.push(canonical_folder);
            }
            existing.primary |= is_primary;
            continue;
        }

        resolved.push(ResolvedSessionRepository {
            name: repository_display_name(&folder),
            repository: folder.clone(),
            canonical_repository: canonical_folder.clone(),
            root_path,
            canonical_root,
            attached_folders: vec![folder],
            canonical_attached_folders: vec![canonical_folder],
            primary: is_primary,
        });
    }
    resolved
}

/// The repository a request names, or the primary one when it names none:
/// today's clients (the desktop's Changes and the phone) name none and act on
/// the conversation's own folder, as they did before projects had several
/// repositories. A response always says which repository it acted on.
pub(crate) fn select_session_repository<'a>(
    repositories: &'a [ResolvedSessionRepository],
    requested: Option<&AgentPath>,
) -> Result<&'a ResolvedSessionRepository, GitError> {
    match requested {
        None => repositories
            .iter()
            .find(|entry| entry.primary)
            .or_else(|| repositories.first())
            .ok_or_else(|| GitError::new("session has no workspace repository")),
        Some(target) => {
            let target_canonical = canonical_or_plain(Path::new(target.as_str()));
            if let Some(entry) = repositories.iter().find(|entry| {
                entry.repository == *target
                    || entry.canonical_repository == target_canonical
                    || entry.attached_folders.contains(target)
                    || entry.canonical_attached_folders.contains(&target_canonical)
            }) {
                return Ok(entry);
            }
            let root_matches = repositories
                .iter()
                .filter(|entry| {
                    entry.root_path.as_ref() == Some(target)
                        || entry.canonical_root.as_ref() == Some(&target_canonical)
                })
                .collect::<Vec<_>>();
            if root_matches.len() == 1 {
                return Ok(root_matches[0]);
            }
            Err(GitError::new(format!(
                "repository {} is not attached to this session",
                target.as_str()
            )))
        }
    }
}

pub(crate) async fn resolve_session_repository_path(
    primary_workspace: &AgentPath,
    extra_folders: &[String],
    requested: &AgentPath,
) -> Result<PathBuf, GitError> {
    let repositories = resolve_session_repositories(primary_workspace, extra_folders).await;
    let selected = select_session_repository(&repositories, Some(requested))?;
    Ok(selected.canonical_repository.clone())
}

pub(crate) async fn session_status(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    requested_repository: Option<AgentPath>,
) -> Result<GetGitStatusResponse, GitError> {
    let resolved = resolve_session_repositories(&primary_workspace, &extra_folders).await;
    let selected_entry =
        select_session_repository(&resolved, requested_repository.as_ref())?.clone();
    let mut repositories = Vec::with_capacity(resolved.len());
    let mut selected_status: Option<GitRepositoryStatus> = None;

    for entry in &resolved {
        let single = status(PathBuf::from(entry.repository.as_str())).await?;
        let repo_status = GitRepositoryStatus {
            repository: entry.repository.clone(),
            root_path: entry.root_path.clone(),
            attached_folders: entry.attached_folders.clone(),
            name: entry.name.clone(),
            primary: entry.primary,
            is_repository: single.repository,
            branch: single.branch,
            head: single.head,
            revision: single.revision,
            changes: single.changes,
        };
        if entry.repository == selected_entry.repository {
            selected_status = Some(repo_status.clone());
        }
        repositories.push(repo_status);
    }

    let selected = selected_status
        .ok_or_else(|| GitError::new("selected repository status is unavailable"))?;
    Ok(GetGitStatusResponse {
        repository: selected.is_repository,
        target_repository: Some(selected.repository),
        branch: selected.branch,
        head: selected.head,
        revision: selected.revision,
        changes: selected.changes,
        repositories,
    })
}

pub(crate) async fn session_read_diff(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    requested_repository: Option<AgentPath>,
    path: RelPath,
) -> Result<ReadGitDiffResponse, GitError> {
    let resolved = resolve_session_repositories(&primary_workspace, &extra_folders).await;
    let target = select_session_repository(&resolved, requested_repository.as_ref())?;
    let mut diff = read_diff(PathBuf::from(target.repository.as_str()), path).await?;
    diff.repository = Some(target.repository.clone());
    Ok(diff)
}

pub(crate) async fn session_history(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    requested_repository: Option<AgentPath>,
) -> Result<GetGitHistoryResponse, GitError> {
    let resolved = resolve_session_repositories(&primary_workspace, &extra_folders).await;
    let target = select_session_repository(&resolved, requested_repository.as_ref())?;
    let mut response = history(PathBuf::from(target.repository.as_str())).await?;
    response.repository = Some(target.repository.clone());
    Ok(response)
}

pub(crate) async fn session_mutate(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: MutateGitParams,
) -> Result<MutateGitResponse, GitError> {
    let resolved = resolve_session_repositories(&primary_workspace, &extra_folders).await;
    let target = select_session_repository(&resolved, params.repository.as_ref())?.clone();
    let mut response = mutate(
        PathBuf::from(target.repository.as_str()),
        params.expected_revision,
        params.kind,
        params.paths,
        params.message,
        params.branch,
    )
    .await?;
    response.repository = Some(target.repository.clone());
    response.status =
        session_status(primary_workspace, extra_folders, Some(target.repository)).await?;
    Ok(response)
}

pub(crate) async fn session_mutate_hunk(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: MutateGitHunkParams,
) -> Result<MutateGitResponse, GitError> {
    let resolved = resolve_session_repositories(&primary_workspace, &extra_folders).await;
    let target = select_session_repository(&resolved, params.repository.as_ref())?.clone();
    let mut response = mutate_hunk(
        PathBuf::from(target.repository.as_str()),
        params.expected_revision,
        params.path,
        params.layer,
        params.hunk_id,
        params.action,
    )
    .await?;
    response.repository = Some(target.repository.clone());
    response.status =
        session_status(primary_workspace, extra_folders, Some(target.repository)).await?;
    Ok(response)
}

pub(crate) async fn session_discard_hunk(
    primary_workspace: AgentPath,
    extra_folders: Vec<String>,
    params: DiscardGitHunkParams,
) -> Result<MutateGitResponse, GitError> {
    let resolved = resolve_session_repositories(&primary_workspace, &extra_folders).await;
    let target = select_session_repository(&resolved, params.repository.as_ref())?.clone();
    let mut response = discard_hunk(
        PathBuf::from(target.repository.as_str()),
        params.expected_revision,
        params.path,
        params.hunk_id,
    )
    .await?;
    response.repository = Some(target.repository.clone());
    response.status =
        session_status(primary_workspace, extra_folders, Some(target.repository)).await?;
    Ok(response)
}

pub(crate) fn parse_diff_hunks(patch: &str, layer: GitDiffLayer) -> Vec<GitDiffHunk> {
    let lines = patch.split_inclusive('\n').collect::<Vec<_>>();
    let Some(first_hunk) = lines.iter().position(|line| line.starts_with("@@ ")) else {
        return Vec::new();
    };
    let prefix = lines[..first_hunk].concat();
    let mut starts = lines
        .iter()
        .enumerate()
        .skip(first_hunk)
        .filter_map(|(index, line)| line.starts_with("@@ ").then_some(index))
        .collect::<Vec<_>>();
    starts.push(lines.len());
    starts
        .windows(2)
        .map(|range| {
            let body = lines[range[0]..range[1]].concat();
            let full_patch = format!("{prefix}{body}");
            let header = lines[range[0]].trim_end().to_owned();
            GitDiffHunk {
                id: diff_hunk_id(layer, &full_patch),
                layer,
                header,
                patch: full_patch,
            }
        })
        .collect()
}

fn diff_hunk_id(layer: GitDiffLayer, patch: &str) -> String {
    let mut hash = 0xcbf29ce484222325_u64;
    let layer_byte = if layer == GitDiffLayer::Staged {
        b's'
    } else {
        b'u'
    };
    for byte in std::iter::once(layer_byte).chain(patch.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

async fn apply_cached_patch(
    workspace_root: &Path,
    patch: &[u8],
    reverse: bool,
    check: bool,
) -> Result<(), GitError> {
    let mut arguments = vec!["apply", "--cached", "--recount"];
    if reverse {
        arguments.push("--reverse");
    }
    if check {
        arguments.push("--check");
    }
    let output = run_git_input(workspace_root, &arguments, patch).await?;
    require_success(
        if check {
            "git apply --check"
        } else {
            "git apply"
        },
        &output,
    )
}

async fn apply_worktree_patch(
    workspace_root: &Path,
    patch: &[u8],
    reverse: bool,
    check: bool,
) -> Result<(), GitError> {
    let mut arguments = vec!["apply", "--recount"];
    if reverse {
        arguments.push("--reverse");
    }
    if check {
        arguments.push("--check");
    }
    let output = run_git_input(workspace_root, &arguments, patch).await?;
    require_success(
        if check {
            "git apply --check"
        } else {
            "git apply"
        },
        &output,
    )
}

async fn run_git(workspace_root: &Path, arguments: &[&str]) -> Result<Output, GitError> {
    run_git_with_timeout(own::program(), workspace_root, arguments, GIT_TIMEOUT).await
}

async fn run_git_with_timeout(
    executable: OsString,
    workspace_root: &Path,
    arguments: &[&str],
    limit: Duration,
) -> Result<Output, GitError> {
    path_limit::preflight(workspace_root).map_err(GitError::new)?;
    let mut arguments_with_options = vec![
        "--literal-pathspecs",
        "--no-optional-locks",
        "-c",
        "status.relativePaths=true",
    ];
    arguments_with_options.extend_from_slice(arguments);
    let mut command = own::command_with(
        executable,
        workspace_root,
        &arguments_with_options,
        limit.min(own::SETTINGS_TIMEOUT),
        &[],
    )
    .await
    .map_err(GitError::new)?;
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let limit = own::limit(&arguments_with_options, limit);
    let output = tokio::time::timeout(limit, crate::process_tree::capture(&mut command))
        .await
        .map_err(|_| {
            GitError::new(format!(
                "git command timed out after {} seconds",
                limit.as_secs()
            ))
        })?
        .map_err(|error| GitError::new(format!("failed to run git: {error}")))?;
    if !output.status.success() {
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        if ownership::classify(diagnostic.trim()).is_some() {
            return Err(GitError::new(diagnostic.trim()));
        }
    }
    Ok(output)
}

async fn run_git_input(
    workspace_root: &Path,
    arguments: &[&str],
    input: &[u8],
) -> Result<Output, GitError> {
    path_limit::preflight(workspace_root).map_err(GitError::new)?;
    let mut arguments_with_options = vec!["--literal-pathspecs", "--no-optional-locks"];
    arguments_with_options.extend_from_slice(arguments);
    let mut command = own::command(workspace_root, &arguments_with_options)
        .await
        .map_err(GitError::new)?;
    let mut child = crate::process_tree::spawn_child(
        command
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "Never")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true),
    )
    .map_err(|error| GitError::new(format!("failed to run git: {error}")))?;
    child
        .stdin
        .take()
        .ok_or_else(|| GitError::new("failed to open git stdin"))?
        .write_all(input)
        .await
        .map_err(|error| GitError::new(format!("failed to write git patch: {error}")))?;
    tokio::time::timeout(GIT_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| GitError::new("git command timed out after 30 seconds"))?
        .map_err(|error| GitError::new(format!("failed to run git: {error}")))
}

async fn workspace_prefix(workspace_root: &Path) -> Result<String, GitError> {
    let output = run_git(workspace_root, &["rev-parse", "--show-prefix"]).await?;
    require_success("git rev-parse --show-prefix", &output)?;
    trim_utf8(&output.stdout)
}

fn require_success(label: &str, output: &Output) -> Result<(), GitError> {
    if output.status.success() {
        Ok(())
    } else {
        Err(command_error(label, output))
    }
}

fn command_error(label: &str, output: &Output) -> GitError {
    let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    GitError::new(if message.is_empty() {
        format!("{label} exited with status {}", output.status)
    } else {
        format!("{label} failed: {message}")
    })
}

fn trim_utf8(bytes: &[u8]) -> Result<String, GitError> {
    std::str::from_utf8(bytes)
        .map(str::trim)
        .map(str::to_owned)
        .map_err(|_| GitError::new("git returned non-UTF-8 output"))
}

fn bounded_utf8(mut bytes: Vec<u8>, max_bytes: usize) -> Result<(String, bool), GitError> {
    let truncated = bytes.len() > max_bytes;
    bytes.truncate(max_bytes);
    let content = match std::str::from_utf8(&bytes) {
        Ok(content) => content.to_owned(),
        Err(error) if truncated && error.error_len().is_none() => {
            String::from_utf8(bytes[..error.valid_up_to()].to_vec())
                .map_err(|_| GitError::new("git diff is not valid UTF-8"))?
        }
        Err(_) => return Err(GitError::new("git diff is not valid UTF-8")),
    };
    Ok((content, truncated))
}

fn parse_porcelain_v1_z(bytes: &[u8]) -> Result<Vec<GitFileChange>, GitError> {
    let records: Vec<_> = bytes.split(|byte| *byte == 0).collect();
    let mut index = 0;
    let mut changes = Vec::new();
    while index < records.len() {
        let record = records[index];
        if record.is_empty() {
            index += 1;
            continue;
        }
        if record.len() < 4 || record[2] != b' ' {
            return Err(GitError::new("git returned malformed porcelain status"));
        }
        let status = std::str::from_utf8(&record[..2])
            .map_err(|_| GitError::new("git returned a non-UTF-8 status code"))?
            .to_owned();
        let path = rel_path_from_bytes(&record[3..])?;
        let renamed_or_copied = status.bytes().any(|byte| matches!(byte, b'R' | b'C'));
        let old_path = if renamed_or_copied {
            index += 1;
            let old = records
                .get(index)
                .ok_or_else(|| GitError::new("git omitted the original rename path"))?;
            Some(rel_path_from_bytes(old)?)
        } else {
            None
        };
        let x = status.as_bytes()[0];
        let y = status.as_bytes()[1];
        changes.push(GitFileChange {
            path,
            old_path,
            kind: change_kind(&status),
            staged: x != b' ' && x != b'?',
            unstaged: y != b' ' || status == "??",
            status,
        });
        index += 1;
    }
    Ok(changes)
}

fn normalize_changes(
    changes: Vec<GitFileChange>,
    workspace_prefix: &str,
) -> Result<Vec<GitFileChange>, GitError> {
    if workspace_prefix.is_empty() {
        return Ok(changes);
    }
    changes
        .into_iter()
        .map(|change| {
            let path = strip_workspace_prefix(&change.path, workspace_prefix)?;
            let old_path = change
                .old_path
                .as_ref()
                .and_then(|path| strip_workspace_prefix(path, workspace_prefix).ok());
            Ok(GitFileChange {
                path,
                old_path,
                ..change
            })
        })
        .collect()
}

fn strip_workspace_prefix(path: &RelPath, workspace_prefix: &str) -> Result<RelPath, GitError> {
    let relative = path
        .as_str()
        .strip_prefix(workspace_prefix)
        .ok_or_else(|| {
            GitError::new(format!(
                "Git returned path outside workspace: {}",
                path.as_str()
            ))
        })?;
    RelPath::new(relative)
        .map_err(|error| GitError::new(format!("invalid workspace-relative Git path: {error}")))
}

fn rel_path_from_bytes(bytes: &[u8]) -> Result<RelPath, GitError> {
    let value =
        std::str::from_utf8(bytes).map_err(|_| GitError::new("Git path is not valid UTF-8"))?;
    RelPath::new(value).map_err(|error| GitError::new(format!("invalid Git path: {error}")))
}

fn change_kind(status: &str) -> GitChangeKind {
    if matches!(status, "DD" | "AU" | "UD" | "UA" | "DU" | "AA" | "UU") {
        GitChangeKind::Conflicted
    } else if status == "??" {
        GitChangeKind::Untracked
    } else if status.contains('R') {
        GitChangeKind::Renamed
    } else if status.contains('C') {
        GitChangeKind::Copied
    } else if status.contains('D') {
        GitChangeKind::Deleted
    } else if status.contains('A') {
        GitChangeKind::Added
    } else if status.contains('M') || status.contains('T') {
        GitChangeKind::Modified
    } else {
        GitChangeKind::Other
    }
}

#[derive(Clone, Debug)]
struct DetailedCommit {
    summary: GitCommitSummary,
    body: String,
}

#[derive(Clone, Debug)]
pub(crate) struct GhAuthCheck {
    pub gh_available: bool,
    pub gh_authenticated: bool,
    pub reason: Option<GitPullRequestUnavailableReason>,
    pub detail: Option<String>,
}

struct InspectedRemoteState {
    revision: String,
    branch: Option<String>,
    head: Option<String>,
    dirty: bool,
    remotes: Vec<GitRemoteSummary>,
    selected_remote: Option<String>,
    upstream: Option<GitUpstreamSummary>,
    base_branch: Option<String>,
    needs_push: bool,
    outgoing_commits: Vec<GitCommitSummary>,
    pr_commits: Vec<DetailedCommit>,
}

pub(crate) async fn remote_status(
    workspace_root: PathBuf,
    remote: Option<String>,
    base_branch: Option<String>,
) -> Result<GetGitRemoteStatusResponse, GitError> {
    remote_status_with_gh(workspace_root, remote, base_branch, gh_executable()).await
}

pub(crate) async fn push(
    workspace_root: PathBuf,
    expected_revision: String,
    remote: String,
    branch: Option<String>,
) -> Result<PushGitResponse, GitError> {
    push_with_gh(
        workspace_root,
        expected_revision,
        remote,
        branch,
        gh_executable(),
    )
    .await
}

pub(crate) async fn create_pull_request(
    workspace_root: PathBuf,
    params: CreateGitPullRequestParams,
) -> Result<CreateGitPullRequestResponse, GitError> {
    create_pull_request_with_gh(workspace_root, params, gh_executable()).await
}

pub(crate) fn gh_executable() -> OsString {
    std::env::var_os("SYNCHORD_GH_PATH").unwrap_or_else(|| OsString::from("gh"))
}

async fn remote_status_with_gh(
    workspace_root: PathBuf,
    remote: Option<String>,
    base_branch: Option<String>,
    gh_executable: OsString,
) -> Result<GetGitRemoteStatusResponse, GitError> {
    let current = status(workspace_root.clone()).await?;
    if !current.repository {
        return Ok(GetGitRemoteStatusResponse {
            repository: false,
            revision: current.revision,
            branch: None,
            head: None,
            dirty: false,
            remotes: Vec::new(),
            selected_remote: None,
            upstream: None,
            base_branch: None,
            outgoing_commits: Vec::new(),
            pull_request: GitPullRequestPreparation {
                available: false,
                gh_available: false,
                gh_authenticated: false,
                unavailable_reason: Some(GitPullRequestUnavailableReason::NotARepository),
                unavailable_detail: Some("Workspace is not inside a Git repository".to_owned()),
                remote: None,
                head_branch: None,
                base_branch: None,
                needs_push: false,
                title: String::new(),
                body: String::new(),
                commits: Vec::new(),
            },
        });
    }
    let inspected = inspect_remote_state(
        &workspace_root,
        &current,
        remote.as_deref(),
        base_branch.as_deref(),
    )
    .await?;
    let gh_auth = check_gh_auth(&workspace_root, &gh_executable).await;
    let (title, body) = prepare_pull_request_text(&inspected.pr_commits);
    let pr_commit_summaries = inspected
        .pr_commits
        .iter()
        .map(|commit| commit.summary.clone())
        .collect::<Vec<_>>();
    let (available, unavailable_reason, unavailable_detail) =
        if inspected.remotes.is_empty() || inspected.selected_remote.is_none() {
            (
                false,
                Some(GitPullRequestUnavailableReason::NoRemote),
                Some("No Git remote is configured for this repository".to_owned()),
            )
        } else if !gh_auth.gh_available {
            (
                false,
                Some(
                    gh_auth
                        .reason
                        .unwrap_or(GitPullRequestUnavailableReason::GhNotInstalled),
                ),
                gh_auth
                    .detail
                    .or_else(|| Some("GitHub CLI (gh) is not installed".to_owned())),
            )
        } else if !gh_auth.gh_authenticated {
            (
                false,
                Some(
                    gh_auth
                        .reason
                        .unwrap_or(GitPullRequestUnavailableReason::GhNotAuthenticated),
                ),
                gh_auth
                    .detail
                    .or_else(|| Some("GitHub CLI (gh) is not signed in".to_owned())),
            )
        } else if inspected.branch.is_none() {
            (
                false,
                Some(GitPullRequestUnavailableReason::DetachedHead),
                Some("Create or switch to a branch before opening a pull request".to_owned()),
            )
        } else if inspected.base_branch.is_none() {
            (
                false,
                Some(GitPullRequestUnavailableReason::NoBaseBranch),
                Some("No target base branch was found on the selected remote".to_owned()),
            )
        } else if inspected.branch == inspected.base_branch {
            (
                false,
                Some(GitPullRequestUnavailableReason::OnBaseBranch),
                Some(format!(
                    "Create or switch to a feature branch before opening a pull request into {}",
                    inspected
                        .base_branch
                        .as_deref()
                        .unwrap_or("the base branch")
                )),
            )
        } else if pr_commit_summaries.is_empty() {
            (
                false,
                Some(GitPullRequestUnavailableReason::NoOutgoingCommits),
                Some(format!(
                    "There are no outgoing commits ahead of {}",
                    inspected
                        .base_branch
                        .as_deref()
                        .unwrap_or("the base branch")
                )),
            )
        } else {
            (true, None, None)
        };
    Ok(GetGitRemoteStatusResponse {
        repository: true,
        revision: inspected.revision,
        branch: inspected.branch.clone(),
        head: inspected.head,
        dirty: inspected.dirty,
        remotes: inspected.remotes,
        selected_remote: inspected.selected_remote.clone(),
        upstream: inspected.upstream,
        base_branch: inspected.base_branch.clone(),
        outgoing_commits: inspected.outgoing_commits,
        pull_request: GitPullRequestPreparation {
            available,
            gh_available: gh_auth.gh_available,
            gh_authenticated: gh_auth.gh_authenticated,
            unavailable_reason,
            unavailable_detail,
            remote: inspected.selected_remote,
            head_branch: inspected.branch,
            base_branch: inspected.base_branch,
            needs_push: inspected.needs_push,
            title,
            body,
            commits: pr_commit_summaries,
        },
    })
}

async fn push_with_gh(
    workspace_root: PathBuf,
    expected_revision: String,
    remote: String,
    branch: Option<String>,
    gh_executable: OsString,
) -> Result<PushGitResponse, GitError> {
    if expected_revision.trim().is_empty() || expected_revision.len() > 128 {
        return Err(GitError::new("Git revision token is invalid"));
    }
    let remote = validate_remote_name(&remote)?.to_owned();
    let requested_branch = match branch.as_deref() {
        Some(name) => Some(validate_local_branch_name(name)?.to_owned()),
        None => None,
    };
    let before = status(workspace_root.clone()).await?;
    if !before.repository {
        return Err(GitError::new(
            "Git state changed since review; refresh Changes and review again",
        ));
    }
    let before_remote = inspect_remote_state(&workspace_root, &before, Some(&remote), None).await?;
    if expected_revision != before_remote.revision && expected_revision != before.revision {
        return Err(GitError::new(
            "Git state changed since review; refresh Changes and review again",
        ));
    }
    let head_check = run_git(&workspace_root, &["rev-parse", "--verify", "HEAD"]).await?;
    if !head_check.status.success() {
        return Err(GitError::new("cannot push before the first commit"));
    }
    let active_branch = match requested_branch {
        Some(target) => {
            if before.branch.as_deref() != Some(target.as_str()) {
                create_local_branch(&workspace_root, &target).await?
            } else {
                target
            }
        }
        None => before.branch.clone().ok_or_else(|| {
            GitError::new("cannot push a detached HEAD; create or specify a branch name first")
        })?,
    };
    let existing_upstream =
        read_branch_upstream(&workspace_root, &active_branch, &before_remote.remotes).await?;
    let (upstream, set_upstream) = push_branch(
        &workspace_root,
        &remote,
        &active_branch,
        existing_upstream.as_ref(),
    )
    .await?;
    let status = status(workspace_root.clone()).await?;
    let remote_status =
        remote_status_with_gh(workspace_root, Some(remote.clone()), None, gh_executable).await?;
    let summary = if set_upstream {
        format!(
            "Pushed {active_branch} to {remote} and set upstream {}",
            upstream.as_deref().unwrap_or(&active_branch)
        )
    } else {
        format!("Pushed {active_branch} to {remote}")
    };
    Ok(PushGitResponse {
        status,
        remote_status,
        remote,
        branch: active_branch,
        upstream,
        set_upstream,
        summary,
    })
}

async fn create_pull_request_with_gh(
    workspace_root: PathBuf,
    params: CreateGitPullRequestParams,
    gh_executable: OsString,
) -> Result<CreateGitPullRequestResponse, GitError> {
    if params.expected_revision.trim().is_empty() || params.expected_revision.len() > 128 {
        return Err(GitError::new("Git revision token is invalid"));
    }
    let remote = validate_remote_name(&params.remote)?.to_owned();
    let requested_base = match params.base_branch.as_deref() {
        Some(name) => Some(validate_local_branch_name(name)?.to_owned()),
        None => None,
    };
    let requested_head = match params.head_branch.as_deref() {
        Some(name) => Some(validate_local_branch_name(name)?.to_owned()),
        None => None,
    };
    let before = status(workspace_root.clone()).await?;
    if !before.repository {
        return Err(GitError::new(
            "Git state changed since review; refresh Changes and review again",
        ));
    }
    let before_remote = inspect_remote_state(
        &workspace_root,
        &before,
        Some(&remote),
        requested_base.as_deref(),
    )
    .await?;
    if params.expected_revision != before_remote.revision
        && params.expected_revision != before.revision
    {
        return Err(GitError::new(
            "Git state changed since review; refresh Changes and review again",
        ));
    }
    let head_check = run_git(&workspace_root, &["rev-parse", "--verify", "HEAD"]).await?;
    if !head_check.status.success() {
        return Err(GitError::new(
            "cannot create a pull request before the first commit",
        ));
    }
    let gh_auth = check_gh_auth(&workspace_root, &gh_executable).await;
    if !gh_auth.gh_available {
        return Err(GitError::new(
            gh_auth
                .detail
                .unwrap_or_else(|| "GitHub CLI (gh) is not installed".to_owned()),
        ));
    }
    if !gh_auth.gh_authenticated {
        return Err(GitError::new(
            gh_auth
                .detail
                .unwrap_or_else(|| "GitHub CLI (gh) is not signed in".to_owned()),
        ));
    }
    let active_branch = match requested_head {
        Some(target) => {
            if before.branch.as_deref() != Some(target.as_str()) {
                create_local_branch(&workspace_root, &target).await?
            } else {
                target
            }
        }
        None => before.branch.clone().ok_or_else(|| {
            GitError::new(
                "cannot create a pull request from a detached HEAD; create or specify a branch first",
            )
        })?,
    };
    let base_branch = match requested_base {
        Some(base) => base,
        None => resolve_default_base_branch(&workspace_root, &remote, Some(&active_branch))
            .await?
            .ok_or_else(|| {
                GitError::new("cannot determine a target base branch for the pull request")
            })?,
    };
    if active_branch == base_branch {
        return Err(GitError::new(format!(
            "cannot create a pull request from {active_branch} into itself; create or switch to a feature branch first"
        )));
    }
    let base_ref = resolve_base_ref(&workspace_root, &remote, &base_branch)
        .await?
        .ok_or_else(|| {
            GitError::new(format!(
                "base branch {base_branch} was not found on remote {remote} or locally"
            ))
        })?;
    let pr_commits =
        read_commits_with_body(&workspace_root, Some(&format!("{base_ref}..HEAD"))).await?;
    if pr_commits.is_empty() {
        return Err(GitError::new(format!(
            "branch {active_branch} has no outgoing commits ahead of {base_branch}"
        )));
    }
    let (prepared_title, prepared_body) = prepare_pull_request_text(&pr_commits);
    let title = match params.title {
        Some(custom) => {
            let trimmed = custom.trim();
            if trimmed.is_empty() || trimmed.len() > 512 || trimmed.contains('\0') {
                return Err(GitError::new(
                    "pull request title must contain 1–512 safe characters",
                ));
            }
            trimmed.to_owned()
        }
        None => prepared_title,
    };
    let body = match params.body {
        Some(custom) => {
            if custom.len() > 65_536 || custom.contains('\0') {
                return Err(GitError::new(
                    "pull request body must contain at most 64 KiB of safe text",
                ));
            }
            custom
        }
        None => prepared_body,
    };

    let existing_upstream =
        read_branch_upstream(&workspace_root, &active_branch, &before_remote.remotes).await?;
    let head_sha = current_head(&workspace_root).await?;
    let remote_head_sha = rev_parse_optional(
        &workspace_root,
        &format!("refs/remotes/{remote}/{active_branch}"),
    )
    .await?;
    let already_pushed = existing_upstream
        .as_ref()
        .is_some_and(|upstream| upstream.remote == remote)
        && remote_head_sha.as_deref() == Some(head_sha.as_str());
    let (pushed, set_upstream) = if already_pushed {
        (false, false)
    } else {
        let (_, set_upstream) = push_branch(
            &workspace_root,
            &remote,
            &active_branch,
            existing_upstream.as_ref(),
        )
        .await?;
        (true, set_upstream)
    };

    let mut gh_args = vec![
        "pr",
        "create",
        "--title",
        &title,
        "--body",
        &body,
        "--base",
        &base_branch,
        "--head",
        &active_branch,
    ];
    if params.draft {
        gh_args.push("--draft");
    }
    let gh_output = run_gh_with_timeout(&gh_executable, &workspace_root, &gh_args, GIT_TIMEOUT)
        .await
        .map_err(|error| GitError::new(format!("failed to run gh pr create: {error}")))?;
    if !gh_output.status.success() {
        return Err(gh_command_error("gh pr create", &gh_output));
    }
    let stdout = trim_utf8(&gh_output.stdout)?;
    let (url, number) = parse_pull_request_output(&stdout);
    let status = status(workspace_root.clone()).await?;
    let remote_status = remote_status_with_gh(
        workspace_root,
        Some(remote.clone()),
        Some(base_branch.clone()),
        gh_executable,
    )
    .await?;
    let summary = match (&url, number) {
        (Some(link), Some(num)) => {
            format!("Created pull request #{num} ({active_branch} → {base_branch}): {link}")
        }
        (Some(link), None) => {
            format!("Created pull request ({active_branch} → {base_branch}): {link}")
        }
        _ => format!("Created pull request ({active_branch} → {base_branch})"),
    };
    Ok(CreateGitPullRequestResponse {
        status,
        remote_status,
        remote,
        head_branch: active_branch,
        base_branch,
        title,
        url,
        number,
        pushed,
        set_upstream,
        summary,
    })
}

async fn create_local_branch(workspace_root: &Path, branch: &str) -> Result<String, GitError> {
    let branch = validate_local_branch_name(branch)?;
    if ref_exists(workspace_root, &format!("refs/heads/{branch}")).await? {
        return Err(GitError::new(format!(
            "local branch {branch} already exists; switch to it and review first"
        )));
    }
    let output = run_git(workspace_root, &["switch", "-c", branch]).await?;
    require_success("git switch -c", &output)?;
    Ok(branch.to_owned())
}

async fn push_branch(
    workspace_root: &Path,
    remote: &str,
    branch: &str,
    existing_upstream: Option<&GitUpstreamSummary>,
) -> Result<(Option<String>, bool), GitError> {
    let (refspec, set_upstream, upstream_label) = match existing_upstream {
        Some(upstream) if upstream.remote == remote => (
            format!("refs/heads/{branch}:refs/heads/{}", upstream.branch),
            false,
            Some(upstream.ref_name.clone()),
        ),
        Some(upstream) => (
            format!("refs/heads/{branch}:refs/heads/{branch}"),
            false,
            Some(upstream.ref_name.clone()),
        ),
        None => (
            format!("refs/heads/{branch}:refs/heads/{branch}"),
            true,
            Some(format!("{remote}/{branch}")),
        ),
    };
    let mut arguments = vec!["push", "--porcelain"];
    if set_upstream {
        arguments.push("--set-upstream");
    }
    arguments.push("--");
    arguments.push(remote);
    arguments.push(&refspec);
    let output = run_git(workspace_root, &arguments).await?;
    require_success("git push", &output)?;
    Ok((upstream_label, set_upstream))
}

async fn inspect_remote_state(
    workspace_root: &Path,
    current: &GetGitStatusResponse,
    requested_remote: Option<&str>,
    requested_base_branch: Option<&str>,
) -> Result<InspectedRemoteState, GitError> {
    let remotes = list_remotes(workspace_root).await?;
    if let Some(requested) = requested_remote {
        let requested = validate_remote_name(requested)?;
        if !remotes.iter().any(|remote| remote.name == requested) {
            return Err(GitError::new(format!(
                "remote {requested} is not configured in this repository"
            )));
        }
    }
    let upstream = match current.branch.as_deref() {
        Some(branch) => read_branch_upstream(workspace_root, branch, &remotes).await?,
        None => None,
    };
    let selected_remote = if let Some(requested) = requested_remote {
        Some(validate_remote_name(requested)?.to_owned())
    } else if let Some(upstream) = &upstream
        && remotes.iter().any(|remote| remote.name == upstream.remote)
    {
        Some(upstream.remote.clone())
    } else if remotes.iter().any(|remote| remote.name == "origin") {
        Some("origin".to_owned())
    } else {
        remotes.first().map(|remote| remote.name.clone())
    };
    let base_branch = match (selected_remote.as_deref(), requested_base_branch) {
        (Some(remote), Some(requested)) => {
            let requested = validate_local_branch_name(requested)?;
            if resolve_base_ref(workspace_root, remote, requested)
                .await?
                .is_none()
            {
                return Err(GitError::new(format!(
                    "base branch {requested} was not found on remote {remote} or locally"
                )));
            }
            Some(requested.to_owned())
        }
        (Some(remote), None) => {
            resolve_default_base_branch(workspace_root, remote, current.branch.as_deref()).await?
        }
        (None, Some(_)) => {
            return Err(GitError::new(
                "cannot select a base branch when no Git remote is configured",
            ));
        }
        (None, None) => None,
    };
    let remote_refs = match selected_remote.as_deref() {
        Some(remote) => list_remote_refs(workspace_root, remote).await?,
        None => Vec::new(),
    };
    let mut needs_push = false;
    let mut outgoing_commits = Vec::new();
    let mut pr_commits = Vec::new();
    if let (Some(remote), Some(_)) = (selected_remote.as_deref(), current.head.as_deref()) {
        let remote_branch_ref = if let Some(upstream) = &upstream
            && upstream.remote == remote
        {
            let candidate = format!("refs/remotes/{remote}/{}", upstream.branch);
            ref_exists(workspace_root, &candidate)
                .await?
                .then_some(candidate)
        } else if let Some(branch) = current.branch.as_deref() {
            let candidate = format!("refs/remotes/{remote}/{branch}");
            ref_exists(workspace_root, &candidate)
                .await?
                .then_some(candidate)
        } else {
            None
        };
        let head_sha = current_head(workspace_root).await?;
        let remote_branch_sha = match &remote_branch_ref {
            Some(ref_path) => rev_parse_optional(workspace_root, ref_path).await?,
            None => None,
        };
        needs_push = upstream
            .as_ref()
            .is_none_or(|configured| configured.remote != remote)
            || remote_branch_sha.as_deref() != Some(head_sha.as_str());
        let base_ref = match base_branch.as_deref() {
            Some(base) => resolve_base_ref(workspace_root, remote, base).await?,
            None => None,
        };
        let unpushed = if let Some(ref_path) = &remote_branch_ref {
            read_commits_with_body(workspace_root, Some(&format!("{ref_path}..HEAD"))).await?
        } else if let Some(base_ref_path) = &base_ref {
            read_commits_with_body(workspace_root, Some(&format!("{base_ref_path}..HEAD"))).await?
        } else {
            read_commits_with_body(workspace_root, None).await?
        };
        pr_commits = if let Some(base_ref_path) = &base_ref {
            if current.branch.as_deref() != base_branch.as_deref() {
                read_commits_with_body(workspace_root, Some(&format!("{base_ref_path}..HEAD")))
                    .await?
            } else {
                unpushed.clone()
            }
        } else {
            unpushed.clone()
        };
        let visible_outgoing = if !unpushed.is_empty() {
            &unpushed
        } else {
            &pr_commits
        };
        outgoing_commits = visible_outgoing
            .iter()
            .map(|commit| commit.summary.clone())
            .collect();
    }
    let revision = remote_status_revision(
        current,
        &remotes,
        selected_remote.as_deref(),
        upstream.as_ref(),
        &remote_refs,
    );
    Ok(InspectedRemoteState {
        revision,
        branch: current.branch.clone(),
        head: current.head.clone(),
        dirty: !current.changes.is_empty(),
        remotes,
        selected_remote,
        upstream,
        base_branch,
        needs_push,
        outgoing_commits,
        pr_commits,
    })
}

fn remote_status_revision(
    current: &GetGitStatusResponse,
    remotes: &[GitRemoteSummary],
    selected_remote: Option<&str>,
    upstream: Option<&GitUpstreamSummary>,
    remote_refs: &[(String, String)],
) -> String {
    let mut hash = 0xcbf29ce484222325_u64;
    let mut feed = |value: &str| {
        for byte in value.bytes().chain(std::iter::once(0xff)) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    };
    feed("remote-v1");
    feed(&current.revision);
    feed(current.branch.as_deref().unwrap_or("detached"));
    feed(current.head.as_deref().unwrap_or("unborn"));
    feed(selected_remote.unwrap_or("no-remote"));
    for remote in remotes {
        feed(&remote.name);
        feed(remote.fetch_url.as_deref().unwrap_or(""));
        feed(remote.push_url.as_deref().unwrap_or(""));
    }
    if let Some(upstream) = upstream {
        feed(&upstream.remote);
        feed(&upstream.branch);
        feed(&upstream.ref_name);
        feed(upstream.head.as_deref().unwrap_or(""));
        feed(&upstream.ahead.to_string());
        feed(&upstream.behind.to_string());
    }
    for (name, sha) in remote_refs {
        feed(name);
        feed(sha);
    }
    format!("{hash:016x}")
}

pub(crate) async fn list_remotes(workspace_root: &Path) -> Result<Vec<GitRemoteSummary>, GitError> {
    let names_output = run_git(workspace_root, &["remote"]).await?;
    require_success("git remote", &names_output)?;
    let names = trim_utf8(&names_output.stdout)?
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(32)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let verbose_output = run_git(workspace_root, &["remote", "-v"]).await?;
    require_success("git remote -v", &verbose_output)?;
    let verbose = trim_utf8(&verbose_output.stdout)?;
    let mut remotes = names
        .into_iter()
        .map(|name| GitRemoteSummary {
            name,
            fetch_url: None,
            push_url: None,
        })
        .collect::<Vec<_>>();
    for line in verbose.lines() {
        let Some((name, rest)) = line.split_once('\t') else {
            continue;
        };
        let Some(entry) = remotes.iter_mut().find(|remote| remote.name == name.trim()) else {
            continue;
        };
        if let Some(url) = rest.strip_suffix(" (fetch)") {
            entry.fetch_url = Some(sanitize_remote_url(url.trim()));
        } else if let Some(url) = rest.strip_suffix(" (push)") {
            entry.push_url = Some(sanitize_remote_url(url.trim()));
        }
    }
    Ok(remotes)
}

async fn list_remote_refs(
    workspace_root: &Path,
    remote: &str,
) -> Result<Vec<(String, String)>, GitError> {
    let output = run_git(
        workspace_root,
        &[
            "for-each-ref",
            "--count=256",
            "--sort=refname",
            "--format=%(refname)%09%(objectname)",
            &format!("refs/remotes/{remote}"),
        ],
    )
    .await?;
    require_success("git for-each-ref", &output)?;
    Ok(trim_utf8(&output.stdout)?
        .lines()
        .filter_map(|line| {
            let (name, sha) = line.split_once('\t')?;
            Some((name.trim().to_owned(), sha.trim().to_owned()))
        })
        .collect())
}

pub(crate) async fn read_branch_upstream(
    workspace_root: &Path,
    branch: &str,
    remotes: &[GitRemoteSummary],
) -> Result<Option<GitUpstreamSummary>, GitError> {
    let output = run_git(
        workspace_root,
        &[
            "for-each-ref",
            "--format=%(upstream)",
            &format!("refs/heads/{branch}"),
        ],
    )
    .await?;
    if !output.status.success() {
        return Ok(None);
    }
    let full_ref = trim_utf8(&output.stdout)?;
    let Some(short_ref) = full_ref.strip_prefix("refs/remotes/") else {
        return Ok(None);
    };
    let mut matched: Option<(&str, &str)> = None;
    for remote in remotes {
        if let Some(rest) = short_ref.strip_prefix(&format!("{}/", remote.name))
            && !rest.is_empty()
            && matched.is_none_or(|(previous, _)| remote.name.len() > previous.len())
        {
            matched = Some((remote.name.as_str(), rest));
        }
    }
    let (remote_name, remote_branch) = match matched {
        Some((remote_name, remote_branch)) => (remote_name.to_owned(), remote_branch.to_owned()),
        None => {
            let Some((remote_name, remote_branch)) = short_ref.split_once('/') else {
                return Ok(None);
            };
            (remote_name.to_owned(), remote_branch.to_owned())
        }
    };
    let head_output = run_git(workspace_root, &["rev-parse", "--short", &full_ref]).await?;
    let head = head_output
        .status
        .success()
        .then(|| trim_utf8(&head_output.stdout))
        .transpose()?
        .filter(|value| !value.is_empty());
    let (ahead, behind) = if head.is_some() {
        let counts_output = run_git(
            workspace_root,
            &[
                "rev-list",
                "--left-right",
                "--count",
                &format!("{full_ref}...HEAD"),
            ],
        )
        .await?;
        if counts_output.status.success() {
            let raw = trim_utf8(&counts_output.stdout)?;
            let mut parts = raw.split_whitespace();
            let behind = parts
                .next()
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(0);
            let ahead = parts
                .next()
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(0);
            (ahead, behind)
        } else {
            (0, 0)
        }
    } else {
        (0, 0)
    };
    Ok(Some(GitUpstreamSummary {
        remote: remote_name,
        branch: remote_branch,
        ref_name: short_ref.to_owned(),
        head,
        ahead,
        behind,
    }))
}

async fn resolve_default_base_branch(
    workspace_root: &Path,
    remote: &str,
    current_branch: Option<&str>,
) -> Result<Option<String>, GitError> {
    let remote_head = run_git(
        workspace_root,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            &format!("refs/remotes/{remote}/HEAD"),
        ],
    )
    .await?;
    if remote_head.status.success() {
        let symbolic = trim_utf8(&remote_head.stdout)?;
        if let Some(branch) = symbolic.strip_prefix(&format!("{remote}/"))
            && !branch.is_empty()
            && branch != "HEAD"
        {
            return Ok(Some(branch.to_owned()));
        }
    }
    for candidate in ["main", "master", "trunk", "develop"] {
        if ref_exists(
            workspace_root,
            &format!("refs/remotes/{remote}/{candidate}"),
        )
        .await?
        {
            return Ok(Some(candidate.to_owned()));
        }
    }
    let refs_output = run_git(
        workspace_root,
        &[
            "for-each-ref",
            "--count=32",
            "--sort=refname",
            "--format=%(refname:short)",
            &format!("refs/remotes/{remote}"),
        ],
    )
    .await?;
    if refs_output.status.success() {
        let prefix = format!("{remote}/");
        let mut fallback = None;
        for line in trim_utf8(&refs_output.stdout)?.lines() {
            let Some(branch) = line.trim().strip_prefix(&prefix) else {
                continue;
            };
            if branch.is_empty() || branch == "HEAD" {
                continue;
            }
            if Some(branch) != current_branch {
                return Ok(Some(branch.to_owned()));
            }
            if fallback.is_none() {
                fallback = Some(branch.to_owned());
            }
        }
        if fallback.is_some() {
            return Ok(fallback);
        }
    }
    for candidate in ["main", "master"] {
        if ref_exists(workspace_root, &format!("refs/heads/{candidate}")).await? {
            return Ok(Some(candidate.to_owned()));
        }
    }
    Ok(None)
}

async fn resolve_base_ref(
    workspace_root: &Path,
    remote: &str,
    base_branch: &str,
) -> Result<Option<String>, GitError> {
    let remote_ref = format!("refs/remotes/{remote}/{base_branch}");
    if ref_exists(workspace_root, &remote_ref).await? {
        return Ok(Some(remote_ref));
    }
    let local_ref = format!("refs/heads/{base_branch}");
    if ref_exists(workspace_root, &local_ref).await? {
        return Ok(Some(local_ref));
    }
    Ok(None)
}

async fn ref_exists(workspace_root: &Path, full_ref: &str) -> Result<bool, GitError> {
    let output = run_git(
        workspace_root,
        &["show-ref", "--verify", "--quiet", full_ref],
    )
    .await?;
    Ok(output.status.success())
}

async fn rev_parse_optional(workspace_root: &Path, rev: &str) -> Result<Option<String>, GitError> {
    let output = run_git(workspace_root, &["rev-parse", "--verify", "--quiet", rev]).await?;
    if !output.status.success() {
        return Ok(None);
    }
    let sha = trim_utf8(&output.stdout)?;
    Ok((!sha.is_empty()).then_some(sha))
}

async fn read_commits_with_body(
    workspace_root: &Path,
    range: Option<&str>,
) -> Result<Vec<DetailedCommit>, GitError> {
    let mut args = vec![
        "log",
        "-n",
        "50",
        "--format=%H%x1f%h%x1f%an%x1f%aI%x1f%s%x1f%b%x1e",
    ];
    if let Some(range) = range {
        args.push(range);
    }
    let output = run_git(workspace_root, &args).await?;
    if !output.status.success() {
        return Ok(Vec::new());
    }
    if output.stdout.len() > MAX_HISTORY_BYTES {
        return Err(GitError::new("Git outgoing commit output exceeds 1 MiB"));
    }
    let raw = std::str::from_utf8(&output.stdout)
        .map_err(|_| GitError::new("git returned non-UTF-8 commit output"))?;
    Ok(raw
        .split('\x1e')
        .filter_map(|record| {
            let record = record.trim_matches(['\r', '\n']);
            if record.is_empty() {
                return None;
            }
            let mut fields = record.splitn(6, '\x1f');
            let id = fields.next()?.trim().to_owned();
            let short_id = fields.next()?.trim().to_owned();
            let author = fields.next()?.trim().to_owned();
            let authored_at = fields.next()?.trim().to_owned();
            let subject = fields.next()?.trim().to_owned();
            let body = fields.next().unwrap_or("").trim().to_owned();
            if id.is_empty() || short_id.is_empty() {
                return None;
            }
            Some(DetailedCommit {
                summary: GitCommitSummary {
                    id,
                    short_id,
                    author,
                    authored_at,
                    subject,
                },
                body,
            })
        })
        .collect())
}

fn prepare_pull_request_text(commits: &[DetailedCommit]) -> (String, String) {
    let Some(latest) = commits.first() else {
        return (String::new(), String::new());
    };
    let title = latest.summary.subject.clone();
    if commits.len() == 1 {
        let body = if !latest.body.is_empty() {
            latest.body.clone()
        } else {
            format!("- {} {}", latest.summary.short_id, latest.summary.subject)
        };
        return (title, body);
    }
    let mut lines = Vec::new();
    for commit in commits.iter().rev() {
        lines.push(format!(
            "- {} {}",
            commit.summary.short_id, commit.summary.subject
        ));
        if !commit.body.is_empty() {
            for line in commit.body.lines() {
                let trimmed = line.trim_end();
                if !trimmed.is_empty() {
                    lines.push(format!("  {trimmed}"));
                }
            }
        }
    }
    (title, lines.join("\n"))
}

pub(crate) async fn check_gh_auth(workspace_root: &Path, gh_executable: &OsString) -> GhAuthCheck {
    match run_gh_with_timeout(
        gh_executable,
        workspace_root,
        &["auth", "status"],
        GIT_TIMEOUT,
    )
    .await
    {
        Ok(output) if output.status.success() => GhAuthCheck {
            gh_available: true,
            gh_authenticated: true,
            reason: None,
            detail: None,
        },
        Ok(output) => {
            let stderr = redact_secrets(String::from_utf8_lossy(&output.stderr).trim());
            let detail = if stderr.is_empty() {
                "GitHub CLI (gh) is not signed in".to_owned()
            } else {
                format!("GitHub CLI (gh) is not signed in: {stderr}")
            };
            GhAuthCheck {
                gh_available: true,
                gh_authenticated: false,
                reason: Some(GitPullRequestUnavailableReason::GhNotAuthenticated),
                detail: Some(detail),
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => GhAuthCheck {
            gh_available: false,
            gh_authenticated: false,
            reason: Some(GitPullRequestUnavailableReason::GhNotInstalled),
            detail: Some("GitHub CLI (gh) is not installed on this host".to_owned()),
        },
        Err(error) => GhAuthCheck {
            gh_available: false,
            gh_authenticated: false,
            reason: Some(GitPullRequestUnavailableReason::GhCheckFailed),
            detail: Some(format!(
                "GitHub CLI (gh) check failed: {}",
                redact_secrets(&error.to_string())
            )),
        },
    }
}

pub(crate) async fn run_gh_with_timeout(
    executable: &OsString,
    workspace_root: &Path,
    arguments: &[&str],
    limit: Duration,
) -> Result<Output, std::io::Error> {
    // gh runs git itself; the settings Synchord's own git runs with reach
    // it through the environment.
    let git_settings = own::environment(workspace_root)
        .await
        .map_err(std::io::Error::other)?;
    for attempt in 0..20 {
        let mut command = Command::new(executable);
        command
            .current_dir(workspace_root)
            .args(arguments)
            .envs(git_settings.iter().map(|(key, value)| (key, value)))
            .env("GH_PROMPT_DISABLED", "1")
            .env("NO_COLOR", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "Never")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        match tokio::time::timeout(limit, crate::process_tree::capture(&mut command)).await {
            Ok(Ok(output)) => return Ok(output),
            Ok(Err(error))
                if attempt < 19
                    && (error.raw_os_error() == Some(26)
                        || error.to_string().contains("Text file busy")) =>
            {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Ok(Err(error)) => return Err(error),
            Err(_) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "gh command timed out after 30 seconds",
                ));
            }
        }
    }
    Err(std::io::Error::other("failed to launch gh"))
}

pub(crate) fn gh_command_error(label: &str, output: &Output) -> GitError {
    let stderr = redact_secrets(String::from_utf8_lossy(&output.stderr).trim());
    let stdout = redact_secrets(String::from_utf8_lossy(&output.stdout).trim());
    let detail = if !stderr.is_empty() { stderr } else { stdout };
    GitError::new(if detail.is_empty() {
        format!("{label} exited with status {}", output.status)
    } else {
        format!("{label} failed: {detail}")
    })
}

pub(crate) fn validate_remote_name(name: &str) -> Result<&str, GitError> {
    let name = name.trim();
    if name.is_empty() || name.len() > 128 {
        return Err(GitError::new("remote name must contain 1–128 characters"));
    }
    if name.starts_with('-')
        || name.contains('\0')
        || name.contains("..")
        || name.contains('\\')
        || name.contains([' ', '\t', '\n', '\r', ':'])
    {
        return Err(GitError::new(
            "remote name is not a safe Git remote identifier",
        ));
    }
    Ok(name)
}

fn sanitize_remote_url(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return trimmed.to_owned();
    };
    let slash_index = rest.find('/').unwrap_or(rest.len());
    let authority = &rest[..slash_index];
    let path = &rest[slash_index..];
    if let Some((_, host)) = authority.rsplit_once('@') {
        format!("{scheme}://{host}{path}")
    } else {
        trimmed.to_owned()
    }
}

pub(crate) fn redact_secrets(text: &str) -> String {
    let mut sanitized = Vec::new();
    for token in text.split_whitespace() {
        let cleaned = token.trim_matches(|ch: char| {
            matches!(ch, ',' | ';' | ':' | '(' | ')' | '[' | ']' | '"' | '\'')
        });
        if cleaned.starts_with("ghp_")
            || cleaned.starts_with("gho_")
            || cleaned.starts_with("ghu_")
            || cleaned.starts_with("ghs_")
            || cleaned.starts_with("ghr_")
            || cleaned.starts_with("github_pat_")
        {
            sanitized.push("[redacted-token]".to_owned());
        } else if token.contains("://") && token.contains('@') {
            sanitized.push(sanitize_remote_url(token));
        } else {
            sanitized.push(token.to_owned());
        }
    }
    sanitized.join(" ")
}

fn parse_pull_request_output(stdout: &str) -> (Option<String>, Option<u64>) {
    for line in stdout.lines().rev() {
        for word in line.split_whitespace().rev() {
            let trimmed =
                word.trim_matches(|ch: char| matches!(ch, '<' | '>' | '(' | ')' | '"' | '\''));
            if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
                let number = extract_pull_request_number(trimmed);
                return (Some(trimmed.to_owned()), number);
            }
        }
    }
    (None, None)
}

fn extract_pull_request_number(url: &str) -> Option<u64> {
    for marker in ["/pull/", "/pulls/"] {
        if let Some((_, tail)) = url.rsplit_once(marker) {
            let digits = tail
                .chars()
                .take_while(|ch| ch.is_ascii_digit())
                .collect::<String>();
            if let Ok(number) = digits.parse::<u64>() {
                return Some(number);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command as StdCommand;

    #[test]
    fn parses_porcelain_status_and_rename_records() {
        let changes = parse_porcelain_v1_z(
            b" M src/main.rs\0?? new file.txt\0R  renamed.rs\0old.rs\0UU conflict.rs\0",
        )
        .unwrap();

        assert_eq!(changes.len(), 4);
        assert_eq!(changes[0].kind, GitChangeKind::Modified);
        assert!(!changes[0].staged);
        assert!(changes[0].unstaged);
        assert_eq!(changes[1].kind, GitChangeKind::Untracked);
        assert_eq!(changes[1].path.as_str(), "new file.txt");
        assert_eq!(changes[2].kind, GitChangeKind::Renamed);
        assert_eq!(changes[2].old_path.as_ref().unwrap().as_str(), "old.rs");
        assert_eq!(changes[3].kind, GitChangeKind::Conflicted);
    }

    #[test]
    fn truncates_diff_on_a_utf8_boundary() {
        let (content, truncated) = bounded_utf8("héllo".as_bytes().to_vec(), 2).unwrap();
        assert_eq!(content, "h");
        assert!(truncated);
    }

    #[test]
    fn revision_changes_with_status_and_paths() {
        let clean = status_revision(Some("abc123"), &[], "clean");
        let dirty = status_revision(
            Some("abc123"),
            &[GitFileChange {
                path: RelPath::new("src/main.rs").unwrap(),
                old_path: None,
                kind: GitChangeKind::Modified,
                staged: false,
                unstaged: true,
                status: " M".to_owned(),
            }],
            "dirty",
        );
        assert_ne!(clean, dirty);
        assert_eq!(
            dirty,
            status_revision(
                Some("abc123"),
                &[GitFileChange {
                    path: RelPath::new("src/main.rs").unwrap(),
                    old_path: None,
                    kind: GitChangeKind::Modified,
                    staged: false,
                    unstaged: true,
                    status: " M".to_owned(),
                }],
                "dirty"
            )
        );
        assert_ne!(
            dirty,
            status_revision(
                Some("abc123"),
                &[GitFileChange {
                    path: RelPath::new("src/main.rs").unwrap(),
                    old_path: None,
                    kind: GitChangeKind::Modified,
                    staged: false,
                    unstaged: true,
                    status: " M".to_owned(),
                }],
                "same path, later file metadata"
            )
        );
    }

    #[tokio::test]
    async fn hunk_mutation_revalidates_and_only_changes_the_reviewed_hunk() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let git = |arguments: &[&str]| {
            let output = StdCommand::new("git")
                .arg("-C")
                .arg(root)
                .args(arguments)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Synchord Test"]);
        git(&["config", "user.email", "synchord@example.invalid"]);
        // Git rewrites line endings on checkout wherever `core.autocrlf` is on,
        // which it is by default on Windows. These tests compare file contents
        // byte for byte, so the repository is told not to: the assertion is
        // about what Synchord wrote, not about what Git decided to store.
        git(&["config", "core.autocrlf", "false"]);
        let original = (1..=30)
            .map(|line| format!("line {line}\n"))
            .collect::<String>();
        fs::write(root.join("review.txt"), &original).unwrap();
        git(&["add", "--", "review.txt"]);
        git(&["commit", "-q", "-m", "initial"]);
        let changed = original
            .replace("line 2\n", "line two\n")
            .replace("line 28\n", "line twenty-eight\n");
        fs::write(root.join("review.txt"), changed).unwrap();

        let path = RelPath::new("review.txt").unwrap();
        let reviewed = read_diff(root.to_path_buf(), path.clone()).await.unwrap();
        let hunks = reviewed
            .hunks
            .iter()
            .filter(|hunk| hunk.layer == GitDiffLayer::Unstaged)
            .collect::<Vec<_>>();
        assert_eq!(hunks.len(), 2);
        let result = mutate_hunk(
            root.to_path_buf(),
            reviewed.revision,
            path.clone(),
            GitDiffLayer::Unstaged,
            hunks[0].id.clone(),
            None,
        )
        .await
        .unwrap();
        assert!(result.status.changes[0].staged);
        assert!(result.status.changes[0].unstaged);

        let after_stage = read_diff(root.to_path_buf(), path.clone()).await.unwrap();
        assert_eq!(
            after_stage
                .hunks
                .iter()
                .filter(|hunk| hunk.layer == GitDiffLayer::Staged)
                .count(),
            1
        );
        assert_eq!(
            after_stage
                .hunks
                .iter()
                .filter(|hunk| hunk.layer == GitDiffLayer::Unstaged)
                .count(),
            1
        );
        let staged = after_stage
            .hunks
            .iter()
            .find(|hunk| hunk.layer == GitDiffLayer::Staged)
            .unwrap();
        let unstaged = mutate_hunk(
            root.to_path_buf(),
            after_stage.revision,
            path,
            GitDiffLayer::Staged,
            staged.id.clone(),
            None,
        )
        .await
        .unwrap();
        assert!(!unstaged.status.changes[0].staged);
        assert!(unstaged.status.changes[0].unstaged);
    }

    #[tokio::test]
    async fn committed_change_paths_are_reported_between_reviewed_heads() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let git_output = |arguments: &[&str]| {
            StdCommand::new("git")
                .arg("-C")
                .arg(root)
                .args(arguments)
                .output()
                .unwrap()
        };
        assert!(git_output(&["init", "-q"]).status.success());
        assert!(
            git_output(&["config", "user.name", "Synchord Test"])
                .status
                .success()
        );
        assert!(
            git_output(&["config", "user.email", "synchord@example.invalid"])
                .status
                .success()
        );
        assert!(
            git_output(&["config", "core.autocrlf", "false"])
                .status
                .success()
        );
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), "one\n").unwrap();
        assert!(git_output(&["add", "--", "src/lib.rs"]).status.success());
        assert!(
            git_output(&["commit", "-q", "-m", "initial"])
                .status
                .success()
        );
        let before = trim_utf8(&git_output(&["rev-parse", "HEAD"]).stdout).unwrap();
        fs::write(root.join("src/lib.rs"), "two\n").unwrap();
        assert!(git_output(&["commit", "-qam", "change"]).status.success());
        let after = trim_utf8(&git_output(&["rev-parse", "HEAD"]).stdout).unwrap();

        let paths = changed_paths_between(root.to_path_buf(), &before, &after)
            .await
            .unwrap();
        assert_eq!(paths, vec![RelPath::new("src/lib.rs").unwrap()]);
    }

    #[tokio::test]
    async fn mutation_revalidates_then_stages_unstages_and_commits() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let git = |arguments: &[&str]| {
            let output = StdCommand::new("git")
                .arg("-C")
                .arg(root)
                .args(arguments)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Synchord Test"]);
        git(&["config", "user.email", "synchord@example.invalid"]);
        // Git rewrites line endings on checkout wherever `core.autocrlf` is on,
        // which it is by default on Windows. These tests compare file contents
        // byte for byte, so the repository is told not to: the assertion is
        // about what Synchord wrote, not about what Git decided to store.
        git(&["config", "core.autocrlf", "false"]);
        fs::write(root.join("review.txt"), "one\n").unwrap();
        git(&["add", "--", "review.txt"]);
        git(&["commit", "-q", "-m", "initial"]);
        fs::write(root.join("review.txt"), "two\n").unwrap();

        let reviewed = status(root.to_path_buf()).await.unwrap();
        let path = RelPath::new("review.txt").unwrap();
        let stale = mutate(
            root.to_path_buf(),
            "stale".to_owned(),
            GitMutationKind::Stage,
            vec![path.clone()],
            None,
            None,
        )
        .await;
        assert!(stale.unwrap_err().to_string().contains("state changed"));
        fs::write(root.join("review.txt"), "six\n").unwrap();
        let changed_after_review = mutate(
            root.to_path_buf(),
            reviewed.revision,
            GitMutationKind::Stage,
            vec![path.clone()],
            None,
            None,
        )
        .await;
        assert!(
            changed_after_review
                .unwrap_err()
                .to_string()
                .contains("state changed")
        );
        let initial = status(root.to_path_buf()).await.unwrap();
        let staged = mutate(
            root.to_path_buf(),
            initial.revision,
            GitMutationKind::Stage,
            vec![path.clone()],
            None,
            None,
        )
        .await
        .unwrap();
        assert!(staged.status.changes[0].staged);
        let unstaged = mutate(
            root.to_path_buf(),
            staged.status.revision,
            GitMutationKind::Unstage,
            vec![path.clone()],
            None,
            None,
        )
        .await
        .unwrap();
        assert!(unstaged.status.changes[0].unstaged);
        let restaged = mutate(
            root.to_path_buf(),
            unstaged.status.revision,
            GitMutationKind::Stage,
            vec![path],
            None,
            None,
        )
        .await
        .unwrap();
        let committed = mutate(
            root.to_path_buf(),
            restaged.status.revision,
            GitMutationKind::Commit,
            vec![],
            Some("reviewed change".to_owned()),
            None,
        )
        .await
        .unwrap();
        assert!(committed.status.changes.is_empty());
        assert_eq!(
            history(root.to_path_buf()).await.unwrap().commits[0].subject,
            "reviewed change"
        );
    }

    // The point of this test is a file *named* `:(glob)*`, which Windows
    // cannot create: `:` is not a legal filename character there. The hardening
    // it checks is real everywhere, but only Unix can stage the situation.
    #[cfg(unix)]
    #[tokio::test]
    async fn mutation_treats_git_pathspec_magic_as_literal_file_names() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let git = |arguments: &[&str]| {
            let output = StdCommand::new("git")
                .arg("-C")
                .arg(root)
                .args(arguments)
                .output()
                .unwrap();
            assert!(output.status.success());
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Synchord Test"]);
        git(&["config", "user.email", "synchord@example.invalid"]);
        // Git rewrites line endings on checkout wherever `core.autocrlf` is on,
        // which it is by default on Windows. These tests compare file contents
        // byte for byte, so the repository is told not to: the assertion is
        // about what Synchord wrote, not about what Git decided to store.
        git(&["config", "core.autocrlf", "false"]);
        fs::write(root.join("base.txt"), "base\n").unwrap();
        git(&["add", "--", "base.txt"]);
        git(&["commit", "-q", "-m", "initial"]);
        fs::write(root.join("*"), "literal star\n").unwrap();
        fs::write(root.join("other.txt"), "must remain untracked\n").unwrap();

        let before = status(root.to_path_buf()).await.unwrap();
        let after = mutate(
            root.to_path_buf(),
            before.revision,
            GitMutationKind::Stage,
            vec![RelPath::new("*").unwrap()],
            None,
            None,
        )
        .await
        .unwrap();

        assert!(
            after
                .status
                .changes
                .iter()
                .any(|change| change.path.as_str() == "*" && change.staged)
        );
        assert!(
            after
                .status
                .changes
                .iter()
                .any(|change| change.path.as_str() == "other.txt" && !change.staged)
        );
    }

    #[tokio::test]
    async fn mutation_discards_worktree_deletes_untracked_and_switches_clean_branch() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let git = |arguments: &[&str]| {
            let output = StdCommand::new("git")
                .arg("-C")
                .arg(root)
                .args(arguments)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Synchord Test"]);
        git(&["config", "user.email", "synchord@example.invalid"]);
        // Git rewrites line endings on checkout wherever `core.autocrlf` is on,
        // which it is by default on Windows. These tests compare file contents
        // byte for byte, so the repository is told not to: the assertion is
        // about what Synchord wrote, not about what Git decided to store.
        git(&["config", "core.autocrlf", "false"]);
        fs::write(root.join("tracked.txt"), "one\n").unwrap();
        git(&["add", "--", "tracked.txt"]);
        git(&["commit", "-q", "-m", "initial"]);
        let primary = status(root.to_path_buf())
            .await
            .unwrap()
            .branch
            .expect("initialized repository has a branch");
        git(&["switch", "-c", "feature"]);
        fs::write(root.join("tracked.txt"), "feature\n").unwrap();
        git(&["commit", "-qam", "feature change"]);
        git(&["switch", "--", &primary]);
        fs::write(root.join("tracked.txt"), "dirty\n").unwrap();
        fs::write(root.join("scratch.txt"), "temp\n").unwrap();
        fs::write(root.join("keep.txt"), "keep\n").unwrap();

        let dirty = status(root.to_path_buf()).await.unwrap();
        let switch_while_dirty = mutate(
            root.to_path_buf(),
            dirty.revision.clone(),
            GitMutationKind::SwitchBranch,
            vec![],
            None,
            Some("feature".to_owned()),
        )
        .await;
        assert!(
            switch_while_dirty
                .unwrap_err()
                .to_string()
                .contains("clean index")
        );

        let tracked = RelPath::new("tracked.txt").unwrap();
        let restored = mutate(
            root.to_path_buf(),
            dirty.revision,
            GitMutationKind::RestoreWorktree,
            vec![tracked.clone()],
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            fs::read_to_string(root.join("tracked.txt")).unwrap(),
            "one\n"
        );
        assert!(
            restored
                .status
                .changes
                .iter()
                .all(|change| change.path.as_str() != "tracked.txt")
        );

        let refuse_tracked = mutate(
            root.to_path_buf(),
            restored.status.revision.clone(),
            GitMutationKind::RemoveUntracked,
            vec![tracked.clone()],
            None,
            None,
        )
        .await;
        assert!(
            refuse_tracked
                .unwrap_err()
                .to_string()
                .contains("not a reviewed untracked file")
        );

        let removed = mutate(
            root.to_path_buf(),
            restored.status.revision,
            GitMutationKind::RemoveUntracked,
            vec![RelPath::new("scratch.txt").unwrap()],
            None,
            None,
        )
        .await
        .unwrap();
        assert!(!root.join("scratch.txt").exists());
        assert!(root.join("keep.txt").exists());

        let switched = mutate(
            root.to_path_buf(),
            removed.status.revision,
            GitMutationKind::SwitchBranch,
            vec![],
            None,
            Some("feature".to_owned()),
        )
        .await
        .unwrap();
        assert_eq!(switched.status.branch.as_deref(), Some("feature"));
        assert_eq!(
            fs::read_to_string(root.join("tracked.txt")).unwrap(),
            "feature\n"
        );
    }

    #[test]
    fn the_restore_bound_covers_the_whole_reviewed_operation() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::create_dir_all(root.join("a")).unwrap();
        fs::write(root.join("a/one.txt"), vec![b'x'; 64]).unwrap();

        // The budget is what remains for the operation, not a fresh allowance
        // per selected path.
        assert_eq!(directory_size(&root.join("a"), 64).unwrap(), 64);
        assert!(
            directory_size(&root.join("a"), 63)
                .unwrap_err()
                .to_string()
                .contains("32 MiB restore bound")
        );
        // Symlinks are still skipped rather than followed and counted.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("a/one.txt"), root.join("a/link")).unwrap();
            assert_eq!(directory_size(&root.join("a"), 64).unwrap(), 64);
        }
        #[cfg(windows)]
        {
            let outside = tempfile::tempdir().unwrap();
            fs::write(outside.path().join("keep.txt"), "outside\n").unwrap();
            crate::test_paths::directory_link(outside.path(), &root.join("a/link"));
            assert_eq!(directory_size(&root.join("a"), 64).unwrap(), 64);
            assert_eq!(
                fs::read_to_string(outside.path().join("keep.txt")).unwrap(),
                "outside\n"
            );
        }
    }

    #[test]
    fn a_new_restore_record_sweeps_the_trash_it_orphans() {
        let directory = tempfile::tempdir().unwrap();
        let git_dir = directory.path();
        let trash = |id: &str| git_dir.join(TRASH_NAME).join(id);
        for id in ["first", "second"] {
            fs::create_dir_all(trash(id)).unwrap();
            fs::write(trash(id).join("kept.txt"), "bytes\n").unwrap();
        }

        // The record names one of them, so only the other is unreachable.
        write_restore(
            git_dir,
            &RestoreRecord {
                kind: "remove_untracked_dir".to_owned(),
                after_head: "abc".to_owned(),
                stash: None,
                previous_branch: None,
                previous_head: None,
                trash_id: Some("second".to_owned()),
                patch: None,
                paths: vec!["scratch".to_owned()],
            },
        )
        .unwrap();
        assert!(
            !trash("first").exists(),
            "the orphaned trash is still on disk"
        );
        assert!(
            trash("second").exists(),
            "the trash this record restores from is gone"
        );

        // A record with no trash of its own orphans every one of them, and so
        // does clearing the slot after a successful undo.
        write_restore(
            git_dir,
            &RestoreRecord {
                kind: "hard_reset".to_owned(),
                after_head: "def".to_owned(),
                stash: None,
                previous_branch: None,
                previous_head: None,
                trash_id: None,
                patch: None,
                paths: Vec::new(),
            },
        )
        .unwrap();
        assert!(!trash("second").exists());

        fs::create_dir_all(trash("third")).unwrap();
        clear_restore(git_dir);
        assert!(!trash("third").exists());
        assert!(!restore_path(git_dir).exists());
    }

    /// A-08, reproduced and then closed.
    ///
    /// `git stash create` writes a commit no ref points at. The audit recorded
    /// the consequence as a suspicion with no reproduction; this is it. Against
    /// git 2.53.0 an unanchored stash does not survive
    /// `reflog expire --expire=now --all` plus `gc --prune=now`, and
    /// `git stash apply` then answers `is not a stash-like commit` -- the undo
    /// reports a failure with the work already gone.
    ///
    /// The test prunes for real rather than asserting the ref exists, because
    /// the ref existing is the mechanism and surviving a prune is the promise.
    #[tokio::test]
    async fn a_hard_reset_undo_survives_an_aggressive_prune() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let git = |arguments: &[&str]| {
            StdCommand::new("git")
                .arg("-C")
                .arg(root)
                .args(arguments)
                .output()
                .unwrap()
        };
        let must = |arguments: &[&str]| {
            let output = git(arguments);
            assert!(
                output.status.success(),
                "git {arguments:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        must(&["init", "-q", "-b", "main"]);
        must(&["config", "user.name", "Synchord Test"]);
        must(&["config", "user.email", "synchord@example.invalid"]);
        // Git rewrites line endings on checkout wherever `core.autocrlf` is on,
        // which it is by default on Windows. These tests compare file contents
        // byte for byte, so the repository is told not to.
        must(&["config", "core.autocrlf", "false"]);
        fs::write(root.join("tracked.txt"), "committed\n").unwrap();
        must(&["add", "--", "tracked.txt"]);
        must(&["commit", "-q", "-m", "initial"]);
        fs::write(root.join("tracked.txt"), "work the undo must return\n").unwrap();

        let reviewed = status(root.to_path_buf()).await.unwrap();
        let reset = mutate(
            root.to_path_buf(),
            reviewed.revision,
            GitMutationKind::HardReset,
            vec![],
            None,
            None,
        )
        .await
        .expect("hard reset");
        assert!(reset.undo_available);
        assert_eq!(
            fs::read_to_string(root.join("tracked.txt")).unwrap(),
            "committed\n"
        );

        // Everything git offers for removing unreachable objects.
        must(&["reflog", "expire", "--expire=now", "--all"]);
        must(&["gc", "--prune=now", "-q"]);

        mutate(
            root.to_path_buf(),
            reset.status.revision,
            GitMutationKind::UndoDestructive,
            vec![],
            None,
            None,
        )
        .await
        .expect("undo after prune");
        assert_eq!(
            fs::read_to_string(root.join("tracked.txt")).unwrap(),
            "work the undo must return\n",
            "the discarded work did not come back, which is what an unanchored stash loses"
        );

        // The anchor is dropped once the record is spent, so the commit is
        // collectable again rather than pinned for the life of the repository.
        let refs = git(&["for-each-ref", "refs/synchord"]);
        assert!(
            String::from_utf8_lossy(&refs.stdout).trim().is_empty(),
            "the undo anchor outlived the record it was for"
        );
    }

    /// Synchord does not write to surfaces the user drives. `git stash store`
    /// would have worked and would have put the record on their stash stack.
    #[tokio::test]
    async fn the_undo_record_stays_off_the_user_stash_stack() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let git = |arguments: &[&str]| {
            StdCommand::new("git")
                .arg("-C")
                .arg(root)
                .args(arguments)
                .output()
                .unwrap()
        };
        for arguments in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Synchord Test"][..],
            &["config", "user.email", "synchord@example.invalid"][..],
            // Off by default on Windows; these tests compare bytes.
            &["config", "core.autocrlf", "false"][..],
        ] {
            assert!(git(arguments).status.success());
        }
        fs::write(root.join("tracked.txt"), "committed\n").unwrap();
        assert!(git(&["add", "--", "tracked.txt"]).status.success());
        assert!(git(&["commit", "-q", "-m", "initial"]).status.success());
        fs::write(root.join("tracked.txt"), "wip\n").unwrap();

        let reviewed = status(root.to_path_buf()).await.unwrap();
        mutate(
            root.to_path_buf(),
            reviewed.revision,
            GitMutationKind::HardReset,
            vec![],
            None,
            None,
        )
        .await
        .expect("hard reset");

        let listed = git(&["stash", "list"]);
        assert!(
            String::from_utf8_lossy(&listed.stdout).trim().is_empty(),
            "the undo record appeared in the user's stash stack"
        );
    }

    #[tokio::test]
    async fn destructive_git_has_previewable_undo() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let git = |arguments: &[&str]| {
            let output = StdCommand::new("git")
                .arg("-C")
                .arg(root)
                .args(arguments)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "Synchord Test"]);
        git(&["config", "user.email", "synchord@example.invalid"]);
        // Git rewrites line endings on checkout wherever `core.autocrlf` is on,
        // which it is by default on Windows. These tests compare file contents
        // byte for byte, so the repository is told not to: the assertion is
        // about what Synchord wrote, not about what Git decided to store.
        git(&["config", "core.autocrlf", "false"]);
        fs::write(root.join("tracked.txt"), "one\n").unwrap();
        git(&["add", "--", "tracked.txt"]);
        git(&["commit", "-q", "-m", "initial"]);
        git(&["switch", "-c", "feature"]);
        git(&["switch", "--", "main"]);
        let primary = "main".to_owned();
        fs::write(root.join("tracked.txt"), "dirty\n").unwrap();
        fs::create_dir_all(root.join("scratch_dir")).unwrap();
        fs::write(root.join("scratch_dir/file.txt"), "gone?\n").unwrap();

        let reviewed = status(root.to_path_buf()).await.unwrap();
        assert!(
            reviewed
                .changes
                .iter()
                .any(|change| change.path.as_str() == "scratch_dir")
        );
        let reset = mutate(
            root.to_path_buf(),
            reviewed.revision,
            GitMutationKind::HardReset,
            vec![],
            None,
            None,
        )
        .await
        .unwrap();
        assert!(reset.undo_available);
        assert_eq!(
            fs::read_to_string(root.join("tracked.txt")).unwrap(),
            "one\n"
        );
        let undone = mutate(
            root.to_path_buf(),
            reset.status.revision,
            GitMutationKind::UndoDestructive,
            vec![],
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            fs::read_to_string(root.join("tracked.txt")).unwrap(),
            "dirty\n"
        );
        assert!(!undone.undo_available);

        let dirty = status(root.to_path_buf()).await.unwrap();
        let forced = mutate(
            root.to_path_buf(),
            dirty.revision,
            GitMutationKind::ForceCheckout,
            vec![],
            None,
            Some("feature".to_owned()),
        )
        .await
        .unwrap();
        assert_eq!(forced.status.branch.as_deref(), Some("feature"));
        let restored_branch = mutate(
            root.to_path_buf(),
            forced.status.revision,
            GitMutationKind::UndoDestructive,
            vec![],
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            restored_branch.status.branch.as_deref(),
            Some(primary.as_str())
        );

        let with_dir = status(root.to_path_buf()).await.unwrap();
        let removed = mutate(
            root.to_path_buf(),
            with_dir.revision,
            GitMutationKind::RemoveUntrackedDir,
            vec![RelPath::new("scratch_dir").unwrap()],
            None,
            None,
        )
        .await
        .unwrap();
        assert!(!root.join("scratch_dir").exists());
        assert!(removed.undo_available);
        let restored_dir = mutate(
            root.to_path_buf(),
            removed.status.revision,
            GitMutationKind::UndoDestructive,
            vec![],
            None,
            None,
        )
        .await
        .unwrap();
        assert!(root.join("scratch_dir/file.txt").exists());
        assert!(!restored_dir.undo_available);
    }

    #[test]
    fn normalizes_repository_paths_for_a_subdirectory_workspace() {
        let changes = parse_porcelain_v1_z(
            b" M apps/desktop/src/App.tsx\0R  apps/desktop/new.ts\0outside/old.ts\0",
        )
        .unwrap();

        let normalized = normalize_changes(changes, "apps/desktop/").unwrap();

        assert_eq!(normalized[0].path.as_str(), "src/App.tsx");
        assert_eq!(normalized[1].path.as_str(), "new.ts");
        assert!(normalized[1].old_path.is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timed_out_git_process_is_terminated() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let script = directory.path().join("slow-git");
        let pid_file = directory.path().join("pid");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s' \"$$\" > '{}'\nexec sleep 30\n",
                pid_file.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();

        // A script written just now can still be open for writing in a
        // process another test is starting, until that one execs; running it
        // meanwhile fails with ETXTBSY. Try again then.
        let mut error = None;
        for _ in 0..20 {
            let failed = run_git_with_timeout(
                script.clone().into_os_string(),
                directory.path(),
                &["status"],
                Duration::from_millis(100),
            )
            .await
            .unwrap_err();
            let busy = failed.to_string().contains("Text file busy");
            error = Some(failed);
            if !busy {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let error = error.unwrap().to_string();
        assert!(error.contains("timed out"), "{error}");

        let pid = fs::read_to_string(pid_file).unwrap();
        for _ in 0..20 {
            if !Path::new("/proc").join(pid.trim()).exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("timed-out Git process {pid} was not terminated");
    }

    fn write_fake_gh(
        directory: &Path,
        name: &str,
        authenticated: bool,
        log_path: &Path,
    ) -> OsString {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let script_path = directory.join(name);
            let script = if authenticated {
                format!(
                    "#!/bin/sh\nif [ \"$1\" = \"auth\" ] && [ \"$2\" = \"status\" ]; then\n  printf 'Logged in to github.com\\n'\n  exit 0\nfi\nif [ \"$1\" = \"pr\" ] && [ \"$2\" = \"create\" ]; then\n  for arg in \"$@\"; do\n    printf '%s\\n' \"$arg\" >> '{}'\n  done\n  printf 'https://github.com/example/synchord/pull/108\\n'\n  exit 0\nfi\nexit 1\n",
                    log_path.display()
                )
            } else {
                "#!/bin/sh\nif [ \"$1\" = \"auth\" ] && [ \"$2\" = \"status\" ]; then\n  printf 'You are not logged into any GitHub hosts. token ghp_secret123456\\n' >&2\n  exit 1\nfi\nexit 1\n".to_owned()
            };
            fs::write(&script_path, script).unwrap();
            fs::set_permissions(&script_path, fs::Permissions::from_mode(0o700)).unwrap();
            script_path.into_os_string()
        }
        #[cfg(windows)]
        {
            let script_path = directory.join(format!("{name}.cmd"));
            let script = if authenticated {
                format!(
                    "@echo off\r\nif \"%~1\"==\"auth\" if \"%~2\"==\"status\" (\r\n  echo Logged in to github.com\r\n  exit /b 0\r\n)\r\nif \"%~1\"==\"pr\" if \"%~2\"==\"create\" (\r\n  :loop\r\n  if \"%~1\"==\"\" goto done\r\n  echo %~1>>\"{}\"\r\n  shift\r\n  goto loop\r\n  :done\r\n  echo https://github.com/example/synchord/pull/108\r\n  exit /b 0\r\n)\r\nexit /b 1\r\n",
                    log_path.display()
                )
            } else {
                "@echo off\r\nif \"%~1\"==\"auth\" if \"%~2\"==\"status\" (\r\n  echo You are not logged into any GitHub hosts. token ghp_secret123456 1>&2\r\n  exit /b 1\r\n)\r\nexit /b 1\r\n".to_owned()
            };
            fs::write(&script_path, script).unwrap();
            script_path.into_os_string()
        }
    }

    #[test]
    fn sanitizes_remote_urls_redacts_tokens_and_parses_pr_output() {
        assert_eq!(
            sanitize_remote_url("https://x-access-token:ghp_secret123@github.com/org/repo.git"),
            "https://github.com/org/repo.git"
        );
        assert_eq!(
            sanitize_remote_url("git@github.com:org/repo.git"),
            "git@github.com:org/repo.git"
        );
        let redacted = redact_secrets(
            "auth failed with ghp_1234567890abcdef and https://user:pass@github.com/org/repo.git",
        );
        assert!(!redacted.contains("ghp_1234567890abcdef"));
        assert!(!redacted.contains("user:pass"));
        assert!(redacted.contains("[redacted-token]"));
        assert!(redacted.contains("https://github.com/org/repo.git"));

        let (url, number) = parse_pull_request_output(
            "Creating pull request for feature into main in org/repo\n\nhttps://github.com/org/repo/pull/42\n",
        );
        assert_eq!(url.as_deref(), Some("https://github.com/org/repo/pull/42"));
        assert_eq!(number, Some(42));
    }

    #[tokio::test]
    async fn remote_status_and_push_validate_revision_and_remote_against_local_bare_repo() {
        let directory = tempfile::tempdir().unwrap();
        let bare_origin = directory.path().join("origin.git");
        let bare_secondary = directory.path().join("secondary.git");
        let work = directory.path().join("work");
        fs::create_dir_all(&work).unwrap();

        let run_in = |cwd: &Path, arguments: &[&str]| {
            let output = StdCommand::new("git")
                .arg("-C")
                .arg(cwd)
                .args(arguments)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };

        run_in(
            directory.path(),
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                bare_origin.to_str().unwrap(),
            ],
        );
        run_in(
            directory.path(),
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                bare_secondary.to_str().unwrap(),
            ],
        );
        run_in(&work, &["init", "-q", "-b", "main"]);
        run_in(&work, &["config", "user.name", "Synchord Test"]);
        run_in(&work, &["config", "user.email", "synchord@example.invalid"]);
        run_in(&work, &["config", "core.autocrlf", "false"]);

        let missing_gh = directory.path().join("missing-gh").into_os_string();
        let no_remote = remote_status_with_gh(work.clone(), None, None, missing_gh.clone())
            .await
            .unwrap();
        assert!(no_remote.repository);
        assert!(no_remote.remotes.is_empty());
        assert_eq!(
            no_remote.pull_request.unavailable_reason,
            Some(GitPullRequestUnavailableReason::NoRemote)
        );

        run_in(
            &work,
            &["remote", "add", "origin", bare_origin.to_str().unwrap()],
        );
        run_in(
            &work,
            &[
                "remote",
                "add",
                "secondary",
                bare_secondary.to_str().unwrap(),
            ],
        );
        fs::write(work.join("README.md"), "hello\n").unwrap();
        run_in(&work, &["add", "--", "README.md"]);
        run_in(&work, &["commit", "-q", "-m", "Initial commit"]);

        let initial_remote = remote_status_with_gh(work.clone(), None, None, missing_gh.clone())
            .await
            .unwrap();
        assert_eq!(initial_remote.selected_remote.as_deref(), Some("origin"));
        assert!(initial_remote.upstream.is_none());

        let initial_push = push_with_gh(
            work.clone(),
            initial_remote.revision.clone(),
            "origin".to_owned(),
            None,
            missing_gh.clone(),
        )
        .await
        .unwrap();
        assert!(initial_push.set_upstream);
        assert_eq!(initial_push.upstream.as_deref(), Some("origin/main"));
        assert_eq!(
            initial_push.remote_status.upstream.as_ref().map(|u| (
                u.remote.as_str(),
                u.branch.as_str(),
                u.ahead,
                u.behind
            )),
            Some(("origin", "main", 0, 0))
        );

        let before_branch = status(work.clone()).await.unwrap();
        let created_branch = mutate(
            work.clone(),
            before_branch.revision,
            GitMutationKind::CreateBranch,
            vec![],
            None,
            Some("feature/finish".to_owned()),
        )
        .await
        .unwrap();
        assert_eq!(
            created_branch.status.branch.as_deref(),
            Some("feature/finish")
        );

        fs::write(work.join("README.md"), "hello\nworld\n").unwrap();
        run_in(&work, &["add", "--", "README.md"]);
        run_in(
            &work,
            &[
                "commit",
                "-q",
                "-m",
                "Add world line",
                "-m",
                "Explains the first feature commit.",
            ],
        );
        fs::write(work.join("README.md"), "hello\nworld\nagain\n").unwrap();
        run_in(&work, &["add", "--", "README.md"]);
        run_in(&work, &["commit", "-q", "-m", "Add second line"]);

        let feature_remote = remote_status_with_gh(work.clone(), None, None, missing_gh.clone())
            .await
            .unwrap();
        assert_eq!(feature_remote.selected_remote.as_deref(), Some("origin"));
        assert_eq!(feature_remote.base_branch.as_deref(), Some("main"));
        assert_eq!(feature_remote.outgoing_commits.len(), 2);
        assert!(feature_remote.pull_request.needs_push);
        assert_eq!(feature_remote.pull_request.title, "Add second line");
        assert!(feature_remote.pull_request.body.contains("Add world line"));
        assert!(
            feature_remote
                .pull_request
                .body
                .contains("Explains the first feature commit.")
        );
        assert!(!feature_remote.pull_request.available);
        assert_eq!(
            feature_remote.pull_request.unavailable_reason,
            Some(GitPullRequestUnavailableReason::GhNotInstalled)
        );

        let wrong_revision = push_with_gh(
            work.clone(),
            "stale-revision".to_owned(),
            "origin".to_owned(),
            None,
            missing_gh.clone(),
        )
        .await
        .unwrap_err();
        assert!(wrong_revision.to_string().contains("Git state changed"));

        let wrong_remote = push_with_gh(
            work.clone(),
            feature_remote.revision.clone(),
            "secondary".to_owned(),
            None,
            missing_gh.clone(),
        )
        .await
        .unwrap_err();
        assert!(wrong_remote.to_string().contains("Git state changed"));

        let pushed_feature = push_with_gh(
            work.clone(),
            feature_remote.revision,
            "origin".to_owned(),
            None,
            missing_gh,
        )
        .await
        .unwrap();
        assert!(pushed_feature.set_upstream);
        assert_eq!(
            pushed_feature.upstream.as_deref(),
            Some("origin/feature/finish")
        );
        assert!(!pushed_feature.remote_status.pull_request.needs_push);
        assert_eq!(pushed_feature.remote_status.pull_request.commits.len(), 2);
    }

    #[tokio::test]
    async fn create_pull_request_checks_gh_auth_pushes_and_invokes_gh() {
        let directory = tempfile::tempdir().unwrap();
        let bare_origin = directory.path().join("origin.git");
        let work = directory.path().join("work");
        let gh_log = directory.path().join("gh-args.txt");
        fs::create_dir_all(&work).unwrap();

        let run_in = |cwd: &Path, arguments: &[&str]| {
            let output = StdCommand::new("git")
                .arg("-C")
                .arg(cwd)
                .args(arguments)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };

        run_in(
            directory.path(),
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                bare_origin.to_str().unwrap(),
            ],
        );
        run_in(&work, &["init", "-q", "-b", "main"]);
        run_in(&work, &["config", "user.name", "Synchord Test"]);
        run_in(&work, &["config", "user.email", "synchord@example.invalid"]);
        run_in(&work, &["config", "core.autocrlf", "false"]);
        run_in(
            &work,
            &["remote", "add", "origin", bare_origin.to_str().unwrap()],
        );

        fs::write(work.join("lib.rs"), "pub fn base() {}\n").unwrap();
        run_in(&work, &["add", "--", "lib.rs"]);
        run_in(&work, &["commit", "-q", "-m", "Base commit"]);
        run_in(&work, &["push", "-q", "-u", "origin", "main"]);

        run_in(&work, &["switch", "-q", "-c", "feature/pr"]);
        fs::write(
            work.join("lib.rs"),
            "pub fn base() {}\npub fn feature() {}\n",
        )
        .unwrap();
        run_in(&work, &["add", "--", "lib.rs"]);
        run_in(&work, &["commit", "-q", "-m", "Implement feature"]);

        let unauthed_gh = write_fake_gh(directory.path(), "gh-unauthed", false, &gh_log);
        let unauthed_status = remote_status_with_gh(work.clone(), None, None, unauthed_gh.clone())
            .await
            .unwrap();
        assert!(unauthed_status.pull_request.gh_available);
        assert!(!unauthed_status.pull_request.gh_authenticated);
        assert!(!unauthed_status.pull_request.available);
        assert_eq!(
            unauthed_status.pull_request.unavailable_reason,
            Some(GitPullRequestUnavailableReason::GhNotAuthenticated)
        );
        assert!(
            !unauthed_status
                .pull_request
                .unavailable_detail
                .as_deref()
                .unwrap_or_default()
                .contains("ghp_secret123456")
        );

        let refused = create_pull_request_with_gh(
            work.clone(),
            CreateGitPullRequestParams {
                session_id: synchord_protocol::SessionId::new(),
                expected_revision: unauthed_status.revision,
                remote: "origin".to_owned(),
                head_branch: None,
                base_branch: Some("main".to_owned()),
                title: None,
                body: None,
                draft: false,
            },
            unauthed_gh,
        )
        .await
        .unwrap_err();
        assert!(refused.to_string().contains("not signed in"));

        let authed_gh = write_fake_gh(directory.path(), "gh-authed", true, &gh_log);
        let authed_status = remote_status_with_gh(work.clone(), None, None, authed_gh.clone())
            .await
            .unwrap();
        assert!(authed_status.pull_request.available);
        assert!(authed_status.pull_request.needs_push);
        assert_eq!(authed_status.pull_request.title, "Implement feature");

        let created = create_pull_request_with_gh(
            work.clone(),
            CreateGitPullRequestParams {
                session_id: synchord_protocol::SessionId::new(),
                expected_revision: authed_status.revision,
                remote: "origin".to_owned(),
                head_branch: None,
                base_branch: Some("main".to_owned()),
                title: None,
                body: Some("Ready for review".to_owned()),
                draft: true,
            },
            authed_gh,
        )
        .await
        .unwrap();
        assert!(created.pushed);
        assert!(created.set_upstream);
        assert_eq!(created.head_branch, "feature/pr");
        assert_eq!(created.base_branch, "main");
        assert_eq!(created.title, "Implement feature");
        assert_eq!(
            created.url.as_deref(),
            Some("https://github.com/example/synchord/pull/108")
        );
        assert_eq!(created.number, Some(108));
        assert!(!created.remote_status.pull_request.needs_push);

        let raw_log = fs::read_to_string(&gh_log).unwrap();
        let logged_args = raw_log.lines().map(str::trim).collect::<Vec<_>>();
        assert_eq!(
            logged_args,
            vec![
                "pr",
                "create",
                "--title",
                "Implement feature",
                "--body",
                "Ready for review",
                "--base",
                "main",
                "--head",
                "feature/pr",
                "--draft",
            ]
        );
    }

    #[tokio::test]
    async fn discard_hunk_revalidates_preserves_other_changes_and_records_recoverable_undo() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let git = |arguments: &[&str]| {
            let output = StdCommand::new("git")
                .arg("-C")
                .arg(root)
                .args(arguments)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "Synchord Test"]);
        git(&["config", "user.email", "synchord@example.invalid"]);
        git(&["config", "core.autocrlf", "false"]);

        let original = (1..=30)
            .map(|line| format!("line {line}\n"))
            .collect::<String>();
        fs::create_dir_all(root.join("nested")).unwrap();
        fs::write(root.join("nested/review.txt"), &original).unwrap();
        git(&["add", "--", "nested/review.txt"]);
        git(&["commit", "-q", "-m", "initial"]);

        let staged_version = original.replace("line 2\n", "line two (staged)\n");
        fs::write(root.join("nested/review.txt"), &staged_version).unwrap();
        git(&["add", "--", "nested/review.txt"]);

        let working_version = staged_version
            .replace("line 15\n", "line fifteen (unstaged 1)\n")
            .replace("line 28\n", "line twenty-eight (unstaged 2)\n");
        fs::write(root.join("nested/review.txt"), &working_version).unwrap();

        let nested_workspace = root.join("nested");
        let path = RelPath::new("review.txt").unwrap();
        let reviewed = read_diff(nested_workspace.clone(), path.clone())
            .await
            .unwrap();
        let staged_hunks = reviewed
            .hunks
            .iter()
            .filter(|hunk| hunk.layer == GitDiffLayer::Staged)
            .collect::<Vec<_>>();
        let unstaged_hunks = reviewed
            .hunks
            .iter()
            .filter(|hunk| hunk.layer == GitDiffLayer::Unstaged)
            .collect::<Vec<_>>();
        assert_eq!(staged_hunks.len(), 1);
        assert_eq!(unstaged_hunks.len(), 2);

        let staged_discard_err = mutate_hunk(
            nested_workspace.clone(),
            reviewed.revision.clone(),
            path.clone(),
            GitDiffLayer::Staged,
            staged_hunks[0].id.clone(),
            Some(GitHunkAction::Discard),
        )
        .await
        .unwrap_err();
        assert!(
            staged_discard_err
                .to_string()
                .contains("cannot discard a staged hunk")
        );

        let stale_err = discard_hunk(
            nested_workspace.clone(),
            "stale-revision".to_owned(),
            path.clone(),
            unstaged_hunks[0].id.clone(),
        )
        .await
        .unwrap_err();
        assert!(stale_err.to_string().contains("Git state changed"));

        let discarded = discard_hunk(
            nested_workspace.clone(),
            reviewed.revision,
            path.clone(),
            unstaged_hunks[0].id.clone(),
        )
        .await
        .unwrap();
        assert!(discarded.undo_available);
        assert!(discarded.status.changes[0].staged);
        assert!(discarded.status.changes[0].unstaged);

        let expected_after_discard =
            staged_version.replace("line 28\n", "line twenty-eight (unstaged 2)\n");
        assert_eq!(
            fs::read_to_string(root.join("nested/review.txt")).unwrap(),
            expected_after_discard
        );

        let diff_after_discard = read_diff(nested_workspace.clone(), path.clone())
            .await
            .unwrap();
        assert_eq!(
            diff_after_discard
                .hunks
                .iter()
                .filter(|hunk| hunk.layer == GitDiffLayer::Staged)
                .count(),
            1
        );
        assert_eq!(
            diff_after_discard
                .hunks
                .iter()
                .filter(|hunk| hunk.layer == GitDiffLayer::Unstaged)
                .count(),
            1
        );

        let undone = mutate(
            nested_workspace.clone(),
            discarded.status.revision,
            GitMutationKind::UndoDestructive,
            vec![],
            None,
            None,
        )
        .await
        .unwrap();
        assert!(!undone.undo_available);
        assert_eq!(
            fs::read_to_string(root.join("nested/review.txt")).unwrap(),
            working_version
        );
        let diff_after_undo = read_diff(nested_workspace, path).await.unwrap();
        assert_eq!(
            diff_after_undo
                .hunks
                .iter()
                .filter(|hunk| hunk.layer == GitDiffLayer::Staged)
                .count(),
            1
        );
        assert_eq!(
            diff_after_undo
                .hunks
                .iter()
                .filter(|hunk| hunk.layer == GitDiffLayer::Unstaged)
                .count(),
            2
        );
    }

    #[tokio::test]
    async fn multi_repository_project_resolves_folders_and_defaults_mutations_to_the_primary() {
        let directory = tempfile::tempdir().unwrap();
        let repo_a = directory.path().join("repo-a");
        let repo_a_sub = repo_a.join("packages/ui");
        let repo_b = directory.path().join("repo-b");
        let repo_unattached = directory.path().join("repo-unattached");
        fs::create_dir_all(&repo_a_sub).unwrap();
        fs::create_dir_all(&repo_b).unwrap();
        fs::create_dir_all(&repo_unattached).unwrap();

        let init_repo = |root: &Path, branch: &str, file: &str, content: &str| {
            let run = |arguments: &[&str]| {
                let output = StdCommand::new("git")
                    .arg("-C")
                    .arg(root)
                    .args(arguments)
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            };
            run(&["init", "-q", "-b", branch]);
            run(&["config", "user.name", "Synchord Test"]);
            run(&["config", "user.email", "synchord@example.invalid"]);
            run(&["config", "core.autocrlf", "false"]);
            fs::write(root.join(file), content).unwrap();
            run(&["add", "--", file]);
            run(&["commit", "-q", "-m", &format!("initial {branch}")]);
        };

        init_repo(&repo_a, "main", "a.txt", "alpha 1\n");
        init_repo(&repo_b, "develop", "b.txt", "beta 1\nbeta 2\n");
        init_repo(&repo_unattached, "main", "u.txt", "unattached\n");

        fs::write(repo_a.join("a.txt"), "alpha 1\nalpha 2\n").unwrap();
        fs::write(repo_b.join("b.txt"), "beta 1 changed\nbeta 2\n").unwrap();

        let primary = AgentPath::new(repo_a.to_string_lossy().to_string()).unwrap();
        let sub_path = AgentPath::new(repo_a_sub.to_string_lossy().to_string()).unwrap();
        let secondary = AgentPath::new(repo_b.to_string_lossy().to_string()).unwrap();
        let unattached = AgentPath::new(repo_unattached.to_string_lossy().to_string()).unwrap();
        let extra_folders = vec![sub_path.as_str().to_owned(), secondary.as_str().to_owned()];

        let overview = session_status(primary.clone(), extra_folders.clone(), None)
            .await
            .unwrap();
        assert!(overview.repository);
        assert_eq!(overview.target_repository.as_ref(), Some(&primary));
        assert_eq!(overview.branch.as_deref(), Some("main"));
        assert_eq!(overview.repositories.len(), 2);
        assert_eq!(overview.repositories[0].repository, primary);
        assert!(overview.repositories[0].primary);
        assert_eq!(
            overview.repositories[0].attached_folders,
            vec![primary.clone(), sub_path.clone()]
        );
        assert_eq!(overview.repositories[1].repository, secondary);
        assert!(!overview.repositories[1].primary);
        assert_eq!(overview.repositories[1].branch.as_deref(), Some("develop"));
        assert_ne!(
            overview.repositories[0].revision,
            overview.repositories[1].revision
        );

        let status_b = session_status(
            primary.clone(),
            extra_folders.clone(),
            Some(secondary.clone()),
        )
        .await
        .unwrap();
        assert_eq!(status_b.target_repository.as_ref(), Some(&secondary));
        assert_eq!(status_b.branch.as_deref(), Some("develop"));
        assert_eq!(status_b.changes.len(), 1);
        assert_eq!(status_b.changes[0].path.as_str(), "b.txt");

        let diff_b = session_read_diff(
            primary.clone(),
            extra_folders.clone(),
            Some(secondary.clone()),
            RelPath::new("b.txt").unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(diff_b.repository.as_ref(), Some(&secondary));
        assert_eq!(diff_b.revision, status_b.revision);
        assert!(diff_b.patch.contains("+beta 1 changed"));

        let history_b = session_history(
            primary.clone(),
            extra_folders.clone(),
            Some(secondary.clone()),
        )
        .await
        .unwrap();
        assert_eq!(history_b.repository.as_ref(), Some(&secondary));
        assert_eq!(
            history_b.revision.as_deref(),
            Some(status_b.revision.as_str())
        );
        assert_eq!(history_b.commits[0].subject, "initial develop");

        let session_id = synchord_protocol::SessionId::new();
        // Naming no repository acts on the primary one, as today's clients
        // expect: the secondary's revision is stale for it.
        let unnamed_target = session_mutate(
            primary.clone(),
            extra_folders.clone(),
            MutateGitParams {
                session_id: session_id.clone(),
                repository: None,
                expected_revision: status_b.revision.clone(),
                kind: GitMutationKind::Stage,
                paths: vec![RelPath::new("b.txt").unwrap()],
                message: None,
                branch: None,
            },
        )
        .await
        .unwrap_err();
        assert!(unnamed_target.to_string().contains("Git state changed"));

        let unattached_err = session_mutate(
            primary.clone(),
            extra_folders.clone(),
            MutateGitParams {
                session_id: session_id.clone(),
                repository: Some(unattached),
                expected_revision: status_b.revision.clone(),
                kind: GitMutationKind::Stage,
                paths: vec![RelPath::new("u.txt").unwrap()],
                message: None,
                branch: None,
            },
        )
        .await
        .unwrap_err();
        assert!(
            unattached_err
                .to_string()
                .contains("is not attached to this session")
        );

        let cross_repo_revision_err = session_mutate(
            primary.clone(),
            extra_folders.clone(),
            MutateGitParams {
                session_id: session_id.clone(),
                repository: Some(secondary.clone()),
                expected_revision: overview.revision.clone(),
                kind: GitMutationKind::Stage,
                paths: vec![RelPath::new("b.txt").unwrap()],
                message: None,
                branch: None,
            },
        )
        .await
        .unwrap_err();
        assert!(
            cross_repo_revision_err
                .to_string()
                .contains("Git state changed")
        );

        let staged_b = session_mutate_hunk(
            primary.clone(),
            extra_folders.clone(),
            MutateGitHunkParams {
                session_id: session_id.clone(),
                repository: Some(secondary.clone()),
                expected_revision: diff_b.revision.clone(),
                path: RelPath::new("b.txt").unwrap(),
                layer: GitDiffLayer::Unstaged,
                hunk_id: diff_b.hunks[0].id.clone(),
                action: Some(GitHunkAction::Stage),
            },
        )
        .await
        .unwrap();
        assert_eq!(staged_b.repository.as_ref(), Some(&secondary));
        assert_eq!(staged_b.status.target_repository.as_ref(), Some(&secondary));
        assert!(staged_b.status.changes[0].staged);
        assert!(!staged_b.status.repositories[0].changes[0].staged);

        let committed_b = session_mutate(
            primary.clone(),
            extra_folders.clone(),
            MutateGitParams {
                session_id,
                repository: Some(secondary.clone()),
                expected_revision: staged_b.status.revision.clone(),
                kind: GitMutationKind::Commit,
                paths: vec![],
                message: Some("commit in repo-b".to_owned()),
                branch: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(committed_b.repository.as_ref(), Some(&secondary));
        assert!(committed_b.status.changes.is_empty());
        assert_eq!(committed_b.status.repositories[0].changes.len(), 1);
    }
}

#[cfg(test)]
#[test]
fn undo_replacement_survives_process_kills() {
    crate::state_crash_tests::file(|root, generation| {
        let record = RestoreRecord {
            kind: "discard_hunk".into(),
            after_head: "fixture-head".into(),
            stash: None,
            previous_branch: None,
            previous_head: None,
            trash_id: None,
            paths: vec!["test.txt".into()],
            patch: Some(generation.repeat(16 * 1024)),
        };
        write_restore(root, &record).unwrap();
        restore_path(root)
    });
}
