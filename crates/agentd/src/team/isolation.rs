//! Heads in their own worktrees. A head's worktree is a detached
//! checkout of the lead's repository starting at a local baseline commit of
//! the lead's working tree, uncommitted work included and ignored files not;
//! what the head changed there is merged back into the lead's checkout
//! three-way, file by file, after pinning the lead's current checkout tree
//! under `refs/synchord/before-merge/`. Nothing here stages, commits or moves
//! a branch in the lead's checkout.
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use synchord_protocol::TeamHeadMerge;
use uuid::Uuid;

/// Where head worktrees live, under the state directory.
pub(super) const DIRECTORY: &str = "team-worktrees";
/// A snapshot hashes every changed file of a checkout; give it time.
const GIT_TIMEOUT: Duration = Duration::from_secs(120);
/// Git's own test for a binary file: a NUL in its first 8000 bytes.
const BINARY_PROBE: usize = 8000;
/// Commit message on the local detached baseline commit a member worktree starts from.
const START_COMMIT_MESSAGE: &str = "Synchord member worktree baseline\n\nSnapshot of the checkout when this member started, uncommitted files included. Local Synchord starting point only: do not push.";
/// Prefix of the backup ref written before a merge modifies files in the checkout.
pub(crate) const BEFORE_MERGE_REF_PREFIX: &str = "refs/synchord/before-merge/";

/// Merges into leads' checkouts, one at a time: two heads that changed one
/// file must not both read it before either writes.
static MERGING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HeadWorktree {
    /// The lead's repository checkout, where the head's changes return.
    pub(crate) repository: String,
    /// The worktree Synchord added for the head.
    pub(crate) path: String,
    /// Where the head works in it: the lead's workspace's place in the
    /// repository.
    pub(crate) workspace: String,
    /// The tree it started from: the lead's working tree at the time.
    pub(crate) base: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) setup: Option<synchord_protocol::WorktreeSetupResult>,
}

/// Why heads cannot have their own worktrees of `workspace`, if they cannot.
pub(super) async fn unavailable(workspace: &str) -> Option<String> {
    if git_text(workspace, &["rev-parse", "--show-toplevel"], None)
        .await
        .is_err()
    {
        return Some(
            "This workspace is not in a Git repository, so its members can only share it.".into(),
        );
    }
    if git_text(
        workspace,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        None,
    )
    .await
    .is_err()
    {
        return Some(
            "This repository has no commit yet, so its members can only share its checkout.".into(),
        );
    }
    None
}

/// Add a worktree at `directory` holding the lead's working tree as it is
/// now, for a head of the lead in `workspace`.
#[cfg(test)]
pub(crate) async fn add(workspace: &str, directory: &Path) -> Result<HeadWorktree, String> {
    add_from(workspace, directory, None).await
}

/// Add a head worktree and run the project's opt-in worktree setup command if
/// enabled. If setup fails or times out, the worktree is removed and the
/// failure is returned.
pub(crate) async fn add_with_setup(
    state_root: &Path,
    workspace: &str,
    directory: &Path,
) -> Result<HeadWorktree, String> {
    add_from_with_setup(state_root, workspace, directory, None)
        .await
        .map_err(|(_, error)| error)
}

/// Add a run/head worktree from `frozen` (if provided) and run the project's
/// opt-in worktree setup command if enabled. On setup failure, removes the
/// worktree and returns the captured `WorktreeSetupResult` alongside the error.
#[allow(clippy::result_large_err)]
pub(crate) async fn add_from_with_setup(
    state_root: &Path,
    workspace: &str,
    directory: &Path,
    frozen: Option<&str>,
) -> Result<HeadWorktree, (Option<synchord_protocol::WorktreeSetupResult>, String)> {
    let mut worktree = add_from(workspace, directory, frozen)
        .await
        .map_err(|error| (None, error))?;
    let setup_cfg = crate::project_details::worktree_setup_for_workspace(
        state_root,
        workspace,
        &worktree.repository,
    )
    .map_err(|error| (None, error))?;
    if let Some(cfg) = setup_cfg.filter(|cfg| cfg.enabled) {
        let result =
            crate::worktree::run_worktree_setup(&cfg, Path::new(&worktree.workspace)).await;
        if result.status != synchord_protocol::WorktreeSetupStatus::Passed {
            let message = crate::worktree::format_setup_failure(&result);
            let _ = remove(&worktree).await;
            return Err((Some(result), message));
        }
        worktree.setup = Some(result);
    }
    Ok(worktree)
}

/// Reuse one frozen checkout tree for all members of a competition.
pub(crate) async fn add_from(
    workspace: &str,
    directory: &Path,
    frozen: Option<&str>,
) -> Result<HeadWorktree, String> {
    if let Some(reason) = unavailable(workspace).await {
        return Err(reason);
    }
    let repository = git_text(workspace, &["rev-parse", "--show-toplevel"], None)
        .await?
        .trim_end_matches('\n')
        .to_owned();
    let (_, include_paths) = crate::worktree::read_worktreeinclude(&repository).await?;
    let prefix = git_text(workspace, &["rev-parse", "--show-prefix"], None)
        .await?
        .trim_end_matches('\n')
        .to_owned();
    let base = match frozen {
        Some(tree) => tree.to_owned(),
        None => snapshot(&repository).await?,
    };
    let start_commit = commit_worktree_base(&repository, &base).await?;
    if let Some(parent) = directory.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("Could not create the head's worktree folder: {error}"))?;
    }
    let path = directory.to_string_lossy().into_owned();
    git_text(
        &repository,
        &[
            "worktree",
            "add",
            "--detach",
            "--quiet",
            "--",
            &path,
            &start_commit,
        ],
        None,
    )
    .await
    .map_err(|error| format!("Git could not add the head's worktree: {error}"))?;
    // Git prints the prefix with `/`: joined part by part, the path keeps the
    // platform's separator, and an empty prefix adds none.
    let workspace = prefix
        .split('/')
        .filter(|part| !part.is_empty())
        .fold(directory.to_path_buf(), |path, part| path.join(part))
        .to_string_lossy()
        .into_owned();
    let worktree = HeadWorktree {
        repository,
        workspace,
        path,
        base,
        setup: None,
    };
    if !include_paths.is_empty()
        && let Err(error) = crate::worktree::copy_carried_files(
            &worktree.repository,
            &worktree.path,
            &include_paths,
        )
    {
        let _ = remove(&worktree).await;
        return Err(format!(
            "Could not copy .worktreeinclude files into the head's worktree: {error}"
        ));
    }
    Ok(worktree)
}

/// Remove a head's worktree, whatever it holds.
pub(crate) async fn remove(worktree: &HeadWorktree) -> Result<(), String> {
    if git_text(
        &worktree.repository,
        &["worktree", "remove", "--force", "--", &worktree.path],
        None,
    )
    .await
    .is_ok()
    {
        return Ok(());
    }
    // Git could not: remove the folder, and let Git forget it.
    let path = Path::new(&worktree.path);
    if path.exists() {
        std::fs::remove_dir_all(path)
            .map_err(|error| format!("Could not remove the head's worktree: {error}"))?;
    }
    let _ = git_text(&worktree.repository, &["worktree", "prune"], None).await;
    Ok(())
}

/// A long-lived run pins its frozen base tree until explicit discard, so
/// Git garbage collection cannot remove the three-way merge base. No commit,
/// branch or index is changed.
pub(crate) async fn keep_run_base(worktree: &HeadWorktree, run: &str) -> Result<(), String> {
    git_text(
        &worktree.repository,
        &[
            "update-ref",
            &format!("refs/synchord/runs/{run}"),
            &worktree.base,
        ],
        None,
    )
    .await
    .map(|_| ())
}

pub(crate) async fn forget_run_base(worktree: &HeadWorktree, run: &str) -> Result<(), String> {
    git_text(
        &worktree.repository,
        &["update-ref", "-d", &format!("refs/synchord/runs/{run}")],
        None,
    )
    .await
    .map(|_| ())
}

/// Reclaim only empty, unrecorded allocation folders. An absent record is not
/// evidence that a worktree is unwanted: the index may have been reset, or
/// this build may not be able to read its owner's record. Even a clean Git
/// worktree can hold unmerged commits. Never run Git or recurse into one here.
pub(super) async fn remove_orphans(root: &Path, known: &[String]) {
    let directory = root.join(DIRECTORY);
    if std::fs::symlink_metadata(&directory).is_ok_and(|m| crate::path_guard::is_redirect(&m)) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let text = path.to_string_lossy().into_owned();
        if known.contains(&text)
            || !std::fs::symlink_metadata(&path)
                .is_ok_and(|m| m.is_dir() && !crate::path_guard::is_redirect(&m))
        {
            continue;
        }
        // remove_dir is deliberately nonrecursive: an I/O failure or a file
        // arriving after inspection must leave the directory intact.
        let _ = std::fs::remove_dir(&path);
    }
}

/// Merge what the head changed in its worktree since it began into the
/// lead's checkout. `handle` names the head's side of a conflict.
pub(crate) async fn merge_back(
    worktree: &HeadWorktree,
    handle: &str,
) -> Result<TeamHeadMerge, String> {
    let _merging = MERGING.lock().await;
    let theirs = snapshot(&worktree.path).await?;
    let raw = git_bytes(
        &worktree.repository,
        &[
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            &worktree.base,
            &theirs,
        ],
        None,
    )
    .await?;
    // Where Git ignores the executable bit, so does the merge.
    let modes = git_text(
        &worktree.repository,
        &["config", "--bool", "core.fileMode"],
        None,
    )
    .await
    .map_or(true, |value| value.trim() != "false");
    let mut merged = TeamHeadMerge::default();
    let mut changes = parse_changes(&raw)?;
    let worktree_root = Path::new(&worktree.path);
    changes.retain(|change| {
        change.theirs.is_some()
            || !still_on_disk(
                worktree_root,
                &change.path,
                change.base.as_ref().is_some_and(Blob::submodule),
            )
    });
    crate::path_guard::distinct(changes.iter().map(|c| &c.path))?;
    for change in &changes {
        crate::path_guard::parents(Path::new(&worktree.repository), &change.path)?;
        #[cfg(windows)]
        if change.theirs.as_ref().is_some_and(Blob::link)
            || std::fs::symlink_metadata(Path::new(&worktree.repository).join(&change.path))
                .is_ok_and(|m| crate::path_guard::is_redirect(&m))
        {
            return Err(format!(
                "Windows team merge refuses a symbolic link or reparse point: {}; the member's worktree is kept",
                change.path
            ));
        }
    }
    for change in changes {
        let path = change.path.clone();
        match merge_path(
            worktree,
            &change,
            handle,
            modes,
            &mut merged.before_merge_ref,
        )
        .await?
        {
            Merged::Unchanged => {}
            Merged::Written => merged.changed.push(path),
            Merged::Conflict { written } => {
                if written {
                    merged.changed.push(path.clone());
                }
                merged.conflicts.push(path);
            }
            Merged::Unmerged => merged.unmerged.push(path),
        }
    }
    Ok(merged)
}

/// Create an unreferenced local commit from `base` with `HEAD` as parent so a
/// detached member worktree starts clean at the checkout's exact starting
/// state.
async fn commit_worktree_base(repository: &str, base: &str) -> Result<String, String> {
    git_text(
        repository,
        &[
            "-c",
            "user.name=Synchord",
            "-c",
            "user.email=synchord@local",
            "-c",
            "commit.gpgsign=false",
            "commit-tree",
            base,
            "-p",
            "HEAD",
            "-m",
            START_COMMIT_MESSAGE,
        ],
        None,
    )
    .await
    .map(|commit| commit.trim().to_owned())
    .map_err(|error| format!("Could not create the worktree's baseline commit: {error}"))
}

/// Pin the checkout's current working tree under `refs/synchord/before-merge/`
/// once, immediately before the merge modifies or deletes any file on disk.
async fn record_before_merge_ref(
    repository: &str,
    handle: &str,
    slot: &mut Option<String>,
) -> Result<(), String> {
    if slot.is_some() {
        return Ok(());
    }
    let tree = snapshot(repository).await?;
    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let safe_handle: String = handle
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .take(32)
        .collect();
    let label = if safe_handle.is_empty() {
        "member"
    } else {
        safe_handle.as_str()
    };
    let nonce = &Uuid::new_v4().simple().to_string()[..8];
    let ref_name = format!("{BEFORE_MERGE_REF_PREFIX}{unix_ms}-{label}-{nonce}");
    git_text(repository, &["update-ref", &ref_name, &tree], None)
        .await
        .map_err(|error| format!("Could not record the pre-merge checkout ref: {error}"))?;
    *slot = Some(ref_name);
    Ok(())
}

/// The tree of `checkout`'s working tree, untracked files included and
/// ignored ones not, written through a copy of its index so that neither its
/// index nor its files change.
async fn snapshot(checkout: &str) -> Result<String, String> {
    let index = git_text(checkout, &["rev-parse", "--git-path", "index"], None).await?;
    let index = Path::new(checkout).join(index.trim_end_matches('\n'));
    let temporary = std::env::temp_dir().join(format!("synchord-snapshot-{}", Uuid::new_v4()));
    // A copy keeps the index's file stamps, so only changed files are read.
    let copied = index.exists() && std::fs::copy(&index, &temporary).is_ok();
    let mut tree = written_tree(checkout, &temporary).await;
    if tree.is_err() && copied {
        // An index Git cannot read from elsewhere (a split index): start
        // from HEAD instead, reading every file.
        let _ = std::fs::remove_file(&temporary);
        tree = match git_text(checkout, &["read-tree", "HEAD"], Some(&temporary)).await {
            Ok(_) => written_tree(checkout, &temporary).await,
            Err(error) => Err(error),
        };
    }
    let _ = std::fs::remove_file(&temporary);
    let _ = std::fs::remove_file(temporary.with_extension("lock"));
    tree.map_err(|error| format!("Could not take a snapshot of {checkout}: {error}"))
}

async fn written_tree(checkout: &str, index: &Path) -> Result<String, String> {
    git_text(checkout, &["add", "--all"], Some(index)).await?;
    Ok(git_text(checkout, &["write-tree"], Some(index))
        .await?
        .trim()
        .to_owned())
}

/// One side of a path in a tree: its blob and mode, if it is there.
#[derive(Clone, Debug, PartialEq)]
struct Blob {
    id: String,
    mode: String,
}

impl Blob {
    fn executable(&self) -> bool {
        self.mode == "100755"
    }

    fn link(&self) -> bool {
        self.mode == "120000"
    }

    fn submodule(&self) -> bool {
        self.mode == "160000"
    }
}

#[derive(Debug)]
struct Change {
    path: String,
    base: Option<Blob>,
    theirs: Option<Blob>,
}

/// `git diff-tree -r -z` output: `:<mode> <mode> <id> <id> <status>` and the
/// path, each ended by NUL.
fn parse_changes(raw: &[u8]) -> Result<Vec<Change>, String> {
    let mut fields = raw
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty());
    let mut changes = Vec::new();
    while let Some(meta) = fields.next() {
        let meta = String::from_utf8_lossy(meta);
        let parts = meta.trim_start_matches(':').split(' ').collect::<Vec<_>>();
        let path = fields
            .next()
            .ok_or("Git's list of changes ended without a path")?;
        let path = String::from_utf8(path.to_vec()).map_err(|_| {
            format!(
                "The head changed a file whose name is not UTF-8 ({}); its worktree was kept.",
                String::from_utf8_lossy(path)
            )
        })?;
        let [old_mode, new_mode, old_id, new_id, ..] = parts.as_slice() else {
            return Err(format!(
                "Git reported a change Synchord cannot read: {meta}"
            ));
        };
        let blob = |mode: &str, id: &str| {
            (mode != "000000").then(|| Blob {
                id: id.to_owned(),
                mode: mode.to_owned(),
            })
        };
        changes.push(Change {
            base: blob(old_mode, old_id),
            theirs: blob(new_mode, new_id),
            path,
        });
    }
    Ok(changes)
}

/// A path in the lead's checkout as it is now.
#[derive(Debug, PartialEq)]
enum Ours {
    Absent,
    File {
        bytes: Vec<u8>,
        executable: bool,
    },
    Link(Vec<u8>),
    /// A folder, or anything else a file cannot simply replace.
    Other,
}

enum Merged {
    Unchanged,
    Written,
    Conflict { written: bool },
    Unmerged,
}

async fn merge_path(
    worktree: &HeadWorktree,
    change: &Change,
    handle: &str,
    modes: bool,
    before_merge_ref: &mut Option<String>,
) -> Result<Merged, String> {
    let target = Path::new(&worktree.repository).join(&change.path);
    if change.theirs.as_ref().is_some_and(Blob::submodule) {
        // An embedded repository's commit is not a file to write: its files
        // remain only in the member's worktree.
        return Ok(Merged::Unmerged);
    }
    if change.base.as_ref().is_some_and(Blob::submodule) && change.theirs.is_none() {
        return Ok(Merged::Conflict { written: false });
    }
    let ours = read_ours(&target, modes)?;
    let repository = worktree.repository.as_str();
    if same(repository, &change.path, &ours, change.base.as_ref(), modes).await? {
        // Untouched in the lead's checkout since the head began: the head's
        // version, or its deletion.
        return match &change.theirs {
            Some(theirs) => {
                record_before_merge_ref(repository, handle, before_merge_ref).await?;
                write_blob(repository, &change.path, theirs, &target).await?;
                Ok(Merged::Written)
            }
            None => {
                record_before_merge_ref(repository, handle, before_merge_ref).await?;
                remove_file(&target, Path::new(repository))?;
                Ok(Merged::Written)
            }
        };
    }
    if same(
        repository,
        &change.path,
        &ours,
        change.theirs.as_ref(),
        modes,
    )
    .await?
    {
        return Ok(Merged::Unchanged);
    }
    // Both sides changed it.
    match (&ours, &change.theirs) {
        // Deleted by the head, changed in the checkout: the change stays.
        (_, None) => Ok(Merged::Conflict { written: false }),
        // Deleted in the checkout, changed by the head: the change comes back.
        (Ours::Absent, Some(theirs)) => {
            record_before_merge_ref(repository, handle, before_merge_ref).await?;
            write_blob(repository, &change.path, theirs, &target).await?;
            Ok(Merged::Conflict { written: true })
        }
        (Ours::File { bytes, executable }, Some(theirs)) if !theirs.link() => {
            // The three sides as Git stores them. A checkout that converts
            // line endings (`core.autocrlf`, `eol` attributes) writes them
            // otherwise, and a file an Agent wrote with its own would differ
            // from the other sides on every line.
            let base = match &change.base {
                Some(base) if !base.link() => {
                    git_bytes(repository, &["cat-file", "blob", &base.id], None).await?
                }
                _ => Vec::new(),
            };
            let incoming = git_bytes(repository, &["cat-file", "blob", &theirs.id], None).await?;
            let ours = stored(repository, &change.path, bytes).await?;
            if [ours.as_slice(), &base, &incoming]
                .iter()
                .any(|content| binary(content))
            {
                let incoming = filtered_blob(repository, &change.path, &theirs.id).await?;
                let beside = target.with_file_name(format!(
                    "{}~{handle}",
                    target
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default()
                ));
                record_before_merge_ref(repository, handle, before_merge_ref).await?;
                write_file(&beside, &incoming, theirs.executable())?;
                return Ok(Merged::Conflict { written: true });
            }
            let (text, clean) = merge_text(&ours, &base, &incoming, handle).await?;
            let text = checked_out(repository, &change.path, &text).await?;
            // The head's change of the executable bit comes back when the
            // checkout kept the old one.
            let executable = match &change.base {
                Some(base) if modes && base.executable() == *executable => theirs.executable(),
                _ => *executable,
            };
            record_before_merge_ref(repository, handle, before_merge_ref).await?;
            write_file(&target, &text, executable)?;
            Ok(if clean {
                Merged::Written
            } else {
                Merged::Conflict { written: true }
            })
        }
        // Links, and a folder where a file was: the checkout's stays and the
        // head's version was written nowhere.
        _ => Ok(Merged::Unmerged),
    }
}

/// Whether a path absent from the member's snapshot is still present on disk
/// in the member's worktree, as when a newly added ignore rule hides an
/// untracked file without deleting it.
fn still_on_disk(worktree_root: &Path, path: &str, was_submodule: bool) -> bool {
    std::fs::symlink_metadata(worktree_root.join(path)).is_ok_and(|metadata| {
        if was_submodule {
            metadata.is_dir()
        } else {
            !metadata.is_dir()
        }
    })
}

/// The checkout's version of a path; `modes` is whether its executable bit
/// counts.
fn read_ours(target: &Path, modes: bool) -> Result<Ours, String> {
    let metadata = match std::fs::symlink_metadata(target) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Ours::Absent),
        Err(error) => return Err(format!("Could not read {}: {error}", target.display())),
    };
    if metadata.file_type().is_symlink() {
        let link = std::fs::read_link(target)
            .map_err(|error| format!("Could not read {}: {error}", target.display()))?;
        return Ok(Ours::Link(link.to_string_lossy().into_owned().into_bytes()));
    }
    if !metadata.is_file() {
        return Ok(Ours::Other);
    }
    let bytes = std::fs::read(target)
        .map_err(|error| format!("Could not read {}: {error}", target.display()))?;
    Ok(Ours::File {
        bytes,
        executable: modes && executable(&metadata),
    })
}

/// Whether the checkout's version of `path` is `blob`, as Git would store it
/// (its filters applied), or both are absent.
async fn same(
    repository: &str,
    path: &str,
    ours: &Ours,
    blob: Option<&Blob>,
    modes: bool,
) -> Result<bool, String> {
    Ok(match (ours, blob) {
        (Ours::Absent, None) => true,
        (Ours::File { bytes, executable }, Some(blob)) if !blob.link() => {
            (*executable == blob.executable() || !modes || !cfg!(unix))
                && hash(repository, path, bytes).await? == blob.id
        }
        (Ours::Link(target), Some(blob)) if blob.link() => {
            git_bytes(repository, &["cat-file", "blob", &blob.id], None).await? == *target
        }
        _ => false,
    })
}

async fn hash(repository: &str, path: &str, bytes: &[u8]) -> Result<String, String> {
    let file = scratch_file(bytes)?;
    let hashed = git_text(
        repository,
        &[
            "hash-object",
            &format!("--path={path}"),
            "--",
            &file.path.to_string_lossy(),
        ],
        None,
    )
    .await;
    Ok(hashed?.trim().to_owned())
}

/// `bytes` as Git would store them at `path`, its clean filters applied. The
/// blob is written to the repository's objects; nothing refers to it.
async fn stored(repository: &str, path: &str, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let file = scratch_file(bytes)?;
    let id = git_text(
        repository,
        &[
            "hash-object",
            "-w",
            &format!("--path={path}"),
            "--",
            &file.path.to_string_lossy(),
        ],
        None,
    )
    .await?;
    git_bytes(repository, &["cat-file", "blob", id.trim()], None).await
}

/// Stored `bytes` as Git would check them out at `path`.
async fn checked_out(repository: &str, path: &str, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let file = scratch_file(bytes)?;
    let id = git_text(
        repository,
        &[
            "hash-object",
            "-w",
            "--no-filters",
            "--",
            &file.path.to_string_lossy(),
        ],
        None,
    )
    .await?;
    filtered_blob(repository, path, id.trim()).await
}

/// A blob as it would be checked out at `path`, its filters applied.
async fn filtered_blob(repository: &str, path: &str, id: &str) -> Result<Vec<u8>, String> {
    git_bytes(
        repository,
        &["cat-file", "--filters", &format!("--path={path}"), id],
        None,
    )
    .await
}

async fn write_blob(
    repository: &str,
    path: &str,
    blob: &Blob,
    target: &Path,
) -> Result<(), String> {
    if blob.link() {
        let link = git_bytes(repository, &["cat-file", "blob", &blob.id], None).await?;
        return write_link(target, &link);
    }
    let bytes = filtered_blob(repository, path, &blob.id).await?;
    write_file(target, &bytes, blob.executable())
}

/// Three-way merge of text with `git merge-file`: the merged text, and
/// whether it merged without conflicts.
async fn merge_text(
    ours: &[u8],
    base: &[u8],
    theirs: &[u8],
    handle: &str,
) -> Result<(Vec<u8>, bool), String> {
    let files = [
        scratch_file(ours)?,
        scratch_file(base)?,
        scratch_file(theirs)?,
    ];
    let [ours, base, theirs] = files
        .each_ref()
        .map(|file| file.path.to_string_lossy().into_owned());
    let theirs_label = format!("head {handle}");
    let output = git_output(
        ".",
        &[
            "merge-file",
            "-p",
            "-L",
            "your checkout",
            "-L",
            "when the head began",
            "-L",
            &theirs_label,
            "--",
            &ours,
            &base,
            &theirs,
        ],
        None,
    )
    .await?;
    // The exit status counts conflicts; a negative one (255) is an error.
    match output.status.code() {
        Some(0) => Ok((output.stdout, true)),
        Some(1..=127) => Ok((output.stdout, false)),
        _ => Err(format!("Git could not merge a file: {}", stderr(&output))),
    }
}

fn binary(bytes: &[u8]) -> bool {
    bytes.iter().take(BINARY_PROBE).any(|byte| *byte == 0)
}

fn write_file(target: &Path, bytes: &[u8], executable: bool) -> Result<(), String> {
    let parent = target.parent().ok_or("A merged file has no folder")?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("Could not create {}: {error}", parent.display()))?;
    if std::fs::symlink_metadata(target).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        std::fs::remove_file(target)
            .map_err(|error| format!("Could not replace {}: {error}", target.display()))?;
    }
    // Written beside and moved over, so no one reads half a file.
    let temporary = parent.join(format!(".synchord-merge-{}", Uuid::new_v4()));
    std::fs::write(&temporary, bytes)
        .map_err(|error| format!("Could not write {}: {error}", target.display()))?;
    set_executable(&temporary, executable, target)?;
    std::fs::rename(&temporary, target).map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        format!("Could not write {}: {error}", target.display())
    })
}

#[cfg(unix)]
fn write_link(target: &Path, link: &[u8]) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let parent = target.parent().ok_or("A merged link has no folder")?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("Could not create {}: {error}", parent.display()))?;
    if std::fs::symlink_metadata(target).is_ok() {
        std::fs::remove_file(target)
            .map_err(|error| format!("Could not replace {}: {error}", target.display()))?;
    }
    std::os::unix::fs::symlink(std::ffi::OsStr::from_bytes(link), target)
        .map_err(|error| format!("Could not link {}: {error}", target.display()))
}

#[cfg(not(unix))]
fn write_link(target: &Path, link: &[u8]) -> Result<(), String> {
    // As Git does without symbolic links: a file holding the target.
    write_file(target, link, false)
}

#[cfg(unix)]
fn executable(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_: &std::fs::Metadata) -> bool {
    false
}

/// Give `file` the permissions `target` has, with the executable bits as
/// asked.
#[cfg(unix)]
fn set_executable(file: &Path, executable: bool, target: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(target)
        .map(|metadata| metadata.permissions().mode())
        .unwrap_or(0o644);
    let readable = (mode & 0o444) >> 2;
    let mode = if executable {
        mode | readable
    } else {
        mode & !0o111
    };
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(mode & 0o7777))
        .map_err(|error| format!("Could not set {}'s permissions: {error}", target.display()))
}

#[cfg(not(unix))]
fn set_executable(_: &Path, _: bool, _: &Path) -> Result<(), String> {
    Ok(())
}

/// Delete a file, and the folders it leaves empty, up to the repository.
fn remove_file(target: &Path, repository: &Path) -> Result<(), String> {
    match std::fs::remove_file(target) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("Could not delete {}: {error}", target.display())),
    }
    let mut folder = target.parent();
    while let Some(current) = folder {
        if current == repository || !current.starts_with(repository) {
            break;
        }
        if std::fs::remove_dir(current).is_err() {
            break;
        }
        folder = current.parent();
    }
    Ok(())
}

/// A file Synchord writes for Git to read, deleted when dropped.
struct Scratch {
    path: PathBuf,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn scratch_file(bytes: &[u8]) -> Result<Scratch, String> {
    let path = std::env::temp_dir().join(format!("synchord-merge-{}", Uuid::new_v4()));
    std::fs::write(&path, bytes)
        .map_err(|error| format!("Could not write a merge file: {error}"))?;
    Ok(Scratch { path })
}

async fn git_text(cwd: &str, args: &[&str], index: Option<&Path>) -> Result<String, String> {
    git_bytes(cwd, args, index)
        .await
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

async fn git_bytes(cwd: &str, args: &[&str], index: Option<&Path>) -> Result<Vec<u8>, String> {
    let output = git_output(cwd, args, index).await?;
    if !output.status.success() {
        return Err(stderr(&output));
    }
    Ok(output.stdout)
}

async fn git_output(cwd: &str, args: &[&str], index: Option<&Path>) -> Result<Output, String> {
    crate::git::path_limit::preflight(Path::new(cwd))?;
    let mut arguments = vec!["--literal-pathspecs", "--no-optional-locks"];
    arguments.extend_from_slice(args);
    let mut command = crate::git::own::command(Path::new(cwd), &arguments).await?;
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let limit = crate::git::own::limit(&arguments, GIT_TIMEOUT);
    tokio::time::timeout(limit, crate::process_tree::capture(&mut command))
        .await
        .map_err(|_| "Git did not finish in time".to_owned())?
        .map_err(|error| format!("Could not start Git: {error}"))
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr)
        .trim()
        .chars()
        .take(1000)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(cwd: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    const LINES: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\n";

    /// A repository with a commit, and uncommitted work in its checkout:
    /// a staged edit, a deletion, an untracked file and an ignored one.
    fn repository() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path();
        git(repo, &["init", "--quiet", "--initial-branch=main"]);
        // Files as written, on every platform: Git for Windows converts line
        // endings by default (see the test that turns it on).
        git(repo, &["config", "core.autocrlf", "false"]);
        write(&repo.join("a.txt"), LINES);
        write(&repo.join("gone.txt"), "going\n");
        write(&repo.join("src/lib.txt"), "library\n");
        write(&repo.join("image.bin"), "\0binary\0");
        write(&repo.join(".gitignore"), "*.log\n");
        git(repo, &["add", "--all"]);
        git(repo, &["commit", "--quiet", "-m", "start"]);
        write(&repo.join("a.txt"), &LINES.replace("one", "ONE"));
        git(repo, &["add", "a.txt"]);
        std::fs::remove_file(repo.join("gone.txt")).unwrap();
        write(&repo.join("new.txt"), "untracked\n");
        write(&repo.join("debug.log"), "ignored\n");
        root
    }

    fn state(repo: &Path) -> (String, String) {
        (
            git(repo, &["status", "--porcelain", "--untracked-files=all"]),
            git(repo, &["diff", "--cached", "--name-status"]),
        )
    }

    #[tokio::test]
    async fn a_head_worktree_starts_as_the_leads_working_tree_without_touching_it() {
        let root = repository();
        let repo = root.path();
        let before = state(repo);
        let place = tempfile::tempdir().unwrap();
        let directory = place.path().join("team-worktrees").join("h1");
        let worktree = add(&repo.join("src").to_string_lossy(), &directory)
            .await
            .unwrap();
        assert_eq!(worktree.workspace, directory.join("src").to_string_lossy());
        assert_eq!(read(&directory.join("a.txt")), LINES.replace("one", "ONE"));
        assert!(!directory.join("gone.txt").exists());
        assert_eq!(read(&directory.join("new.txt")), "untracked\n");
        assert!(!directory.join("debug.log").exists());
        // It starts clean at a local baseline commit above HEAD.
        assert_eq!(
            git(
                &directory,
                &["status", "--porcelain", "--untracked-files=all"]
            ),
            ""
        );
        assert_eq!(
            git(&directory, &["rev-parse", "HEAD^"]),
            git(repo, &["rev-parse", "HEAD"])
        );
        let message = git(&directory, &["log", "-1", "--format=%B", "HEAD"]);
        assert!(message.contains("Synchord"), "{message}");
        assert!(message.contains("do not push"), "{message}");
        // The lead's index and files are as they were.
        assert_eq!(state(repo), before);
        assert_eq!(read(&repo.join("debug.log")), "ignored\n");
        remove(&worktree).await.unwrap();
        assert!(!directory.exists());
        assert_eq!(
            git(repo, &["worktree", "list", "--porcelain"])
                .lines()
                .filter(|line| line.starts_with("worktree "))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn a_heads_changes_come_back_three_way_without_staging_anything() {
        let root = repository();
        let repo = root.path();
        let place = tempfile::tempdir().unwrap();
        let directory = place.path().join("h1");
        let worktree = add(&repo.to_string_lossy(), &directory).await.unwrap();

        // The head: an edit far from the lead's, one on the lead's line, a new
        // file, a deletion, a changed binary, and a file the lead leaves be.
        write(
            &directory.join("a.txt"),
            &LINES
                .replace("one", "ONE")
                .replace("six", "SIX by the head")
                .replace("three", "3 by the head"),
        );
        write(&directory.join("src/lib.txt"), "library, improved\n");
        write(&directory.join("src/deep/added.txt"), "added by the head\n");
        std::fs::remove_file(directory.join("new.txt")).unwrap();
        write(&directory.join("image.bin"), "\0head\0");
        write(
            &directory.join("notes.log"),
            "ignored in the worktree too\n",
        );
        // Meanwhile the lead: its own edit of line three, and the binary.
        write(
            &repo.join("a.txt"),
            &LINES
                .replace("one", "ONE")
                .replace("three", "3 by the lead"),
        );
        write(&repo.join("image.bin"), "\0lead\0");
        let before = git(repo, &["diff", "--cached", "--name-status"]);

        let merged = merge_back(&worktree, "h1").await.unwrap();
        let mut changed = merged.changed.clone();
        changed.sort();
        assert_eq!(
            changed,
            [
                "a.txt",
                "image.bin",
                "new.txt",
                "src/deep/added.txt",
                "src/lib.txt"
            ]
        );
        let mut conflicts = merged.conflicts.clone();
        conflicts.sort();
        assert_eq!(conflicts, ["a.txt", "image.bin"]);
        let a = read(&repo.join("a.txt"));
        assert!(a.contains("SIX by the head"), "{a}");
        assert!(
            a.contains(
                "<<<<<<< your checkout\n3 by the lead\n=======\n3 by the head\n>>>>>>> head h1\n"
            ),
            "{a}"
        );
        assert_eq!(read(&repo.join("src/lib.txt")), "library, improved\n");
        assert_eq!(
            read(&repo.join("src/deep/added.txt")),
            "added by the head\n"
        );
        assert!(!repo.join("new.txt").exists());
        assert_eq!(read(&repo.join("image.bin")), "\0lead\0");
        assert_eq!(read(&repo.join("image.bin~h1")), "\0head\0");
        assert!(!repo.join("notes.log").exists());
        // Nothing staged, nothing committed.
        assert_eq!(git(repo, &["diff", "--cached", "--name-status"]), before);
        assert_eq!(git(repo, &["rev-list", "--count", "HEAD"]).trim(), "1");
        remove(&worktree).await.unwrap();
    }

    /// A checkout that converts line endings, as Git for Windows does by
    /// default: the lead's file and the head's, both written with `\n`, are
    /// merged line by line, not taken for a conflict on every line, and the
    /// result is written as Git would check it out.
    #[tokio::test]
    async fn line_endings_a_checkout_converts_do_not_make_conflicts() {
        let root = repository();
        let repo = root.path();
        git(repo, &["config", "core.autocrlf", "true"]);
        let place = tempfile::tempdir().unwrap();
        let directory = place.path().join("h5");
        let worktree = add(&repo.to_string_lossy(), &directory).await.unwrap();
        assert!(
            read(&directory.join("a.txt")).contains("\r\n"),
            "checked out converted"
        );
        write(
            &directory.join("a.txt"),
            &LINES.replace("one", "ONE").replace("six", "SIX"),
        );
        write(
            &repo.join("a.txt"),
            &LINES.replace("one", "ONE").replace("two", "TWO"),
        );
        let merged = merge_back(&worktree, "h5").await.unwrap();
        assert_eq!(merged.changed, ["a.txt"]);
        assert!(merged.conflicts.is_empty(), "{merged:?}");
        assert_eq!(
            read(&repo.join("a.txt")),
            LINES
                .replace("one", "ONE")
                .replace("two", "TWO")
                .replace("six", "SIX")
                .replace('\n', "\r\n")
        );
        remove(&worktree).await.unwrap();
    }

    #[tokio::test]
    async fn a_merge_keeps_what_one_side_deleted_and_the_other_changed() {
        let root = repository();
        let repo = root.path();
        let place = tempfile::tempdir().unwrap();
        let directory = place.path().join("h2");
        let worktree = add(&repo.to_string_lossy(), &directory).await.unwrap();
        // The head deletes what the lead changes, and changes what the lead
        // deletes.
        std::fs::remove_file(directory.join("src/lib.txt")).unwrap();
        write(
            &directory.join("new.txt"),
            "untracked, edited by the head\n",
        );
        write(&repo.join("src/lib.txt"), "library, edited by the lead\n");
        std::fs::remove_file(repo.join("new.txt")).unwrap();
        let merged = merge_back(&worktree, "h2").await.unwrap();
        let mut conflicts = merged.conflicts.clone();
        conflicts.sort();
        assert_eq!(conflicts, ["new.txt", "src/lib.txt"]);
        assert_eq!(
            read(&repo.join("src/lib.txt")),
            "library, edited by the lead\n"
        );
        assert_eq!(
            read(&repo.join("new.txt")),
            "untracked, edited by the head\n"
        );
        // Nothing the head left alone is reported.
        let place = tempfile::tempdir().unwrap();
        let quiet = add(&repo.to_string_lossy(), &place.path().join("h3"))
            .await
            .unwrap();
        assert_eq!(
            merge_back(&quiet, "h3").await.unwrap(),
            TeamHeadMerge::default()
        );
        remove(&worktree).await.unwrap();
        remove(&quiet).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_heads_executable_bit_comes_back() {
        use std::os::unix::fs::PermissionsExt;
        let root = repository();
        let repo = root.path();
        let place = tempfile::tempdir().unwrap();
        let directory = place.path().join("h4");
        let worktree = add(&repo.to_string_lossy(), &directory).await.unwrap();
        let script = directory.join("src/lib.txt");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let merged = merge_back(&worktree, "h4").await.unwrap();
        assert_eq!(merged.changed, ["src/lib.txt"]);
        let mode = std::fs::metadata(repo.join("src/lib.txt"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111);
        remove(&worktree).await.unwrap();
    }

    #[tokio::test]
    async fn only_a_repository_with_a_commit_can_give_heads_worktrees() {
        let plain = tempfile::tempdir().unwrap();
        assert!(
            unavailable(&plain.path().to_string_lossy())
                .await
                .unwrap()
                .contains("not in a Git repository")
        );
        git(plain.path(), &["init", "--quiet"]);
        assert!(
            unavailable(&plain.path().to_string_lossy())
                .await
                .unwrap()
                .contains("no commit yet")
        );
        let root = repository();
        assert_eq!(unavailable(&root.path().to_string_lossy()).await, None);
    }

    #[tokio::test]
    async fn unrecorded_worktrees_are_kept_and_only_empty_allocations_removed() {
        let root = repository();
        let repo = root.path();
        let state = tempfile::tempdir().unwrap();
        let folder = state.path().join(DIRECTORY);
        let kept = add(&repo.to_string_lossy(), &folder.join("kept"))
            .await
            .unwrap();
        let stray = add(&repo.to_string_lossy(), &folder.join("stray"))
            .await
            .unwrap();
        std::fs::create_dir_all(folder.join("empty")).unwrap();
        remove_orphans(state.path(), std::slice::from_ref(&kept.path)).await;
        assert!(Path::new(&kept.path).is_dir());
        assert!(Path::new(&stray.path).exists());
        assert!(!folder.join("empty").exists());
        // Git spells paths its own way (`/`, and Windows' long names), so its
        // listing is read by the folders' names.
        let listed = git(repo, &["worktree", "list", "--porcelain"]);
        let listed_as = |name: &str| {
            listed
                .lines()
                .filter_map(|line| line.strip_prefix("worktree "))
                .any(|path| Path::new(path).ends_with(Path::new(DIRECTORY).join(name)))
        };
        assert!(listed_as("kept"), "{listed}");
        assert!(listed_as("stray"), "{listed}");
        // The repository itself is never taken for a stray.
        assert!(repo.join("a.txt").exists());
    }

    #[tokio::test]
    async fn redirected_allocation_roots_and_entries_are_never_swept() {
        let state = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(outside.path().join("empty-but-not-ours")).unwrap();
        crate::test_paths::directory_link(outside.path(), &state.path().join(DIRECTORY));
        remove_orphans(state.path(), &[]).await;
        assert!(outside.path().join("empty-but-not-ours").is_dir());
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir(state.path().join(DIRECTORY)).unwrap();
        crate::test_paths::directory_link(
            outside.path(),
            &state.path().join(DIRECTORY).join("redirect"),
        );
        remove_orphans(state.path(), &[]).await;
        assert!(state.path().join(DIRECTORY).join("redirect").exists());
        assert!(outside.path().join("empty-but-not-ours").is_dir());
    }

    #[tokio::test]
    async fn a_merge_refuses_every_redirected_parent_before_changing_any_lead_file() {
        let root = repository();
        let state = tempfile::tempdir().unwrap();
        let worktree = add(&root.path().to_string_lossy(), &state.path().join("head"))
            .await
            .unwrap();
        write(&Path::new(&worktree.path).join("a.txt"), "new a");
        write(
            &Path::new(&worktree.path).join("src/lib.txt"),
            "new library",
        );
        let outside = tempfile::tempdir().unwrap();
        write(&outside.path().join("lib.txt"), "outside");
        std::fs::remove_dir_all(root.path().join("src")).unwrap();
        crate::test_paths::directory_link(outside.path(), &root.path().join("src"));
        let original = read(&root.path().join("a.txt"));
        let error = merge_back(&worktree, "h1").await.unwrap_err();
        assert!(error.contains("parent"), "{error}");
        assert_eq!(read(&root.path().join("a.txt")), original);
        assert_eq!(read(&outside.path().join("lib.txt")), "outside");
        assert!(Path::new(&worktree.path).join("src/lib.txt").exists());
        remove(&worktree).await.unwrap();
    }

    #[tokio::test]
    async fn head_worktree_honors_worktreeinclude_and_opt_in_project_setup() {
        let command = |unix: &str, windows: &str| {
            if cfg!(windows) {
                format!("powershell.exe -NoLogo -NoProfile -Command \"{windows}\"")
            } else {
                unix.to_owned()
            }
        };
        let setup_timeout = if cfg!(windows) { 120 } else { 10 };
        let root = repository();
        let repo = root.path();
        write(&repo.join(".gitignore"), ".env.local\n.secret\n");
        write(&repo.join(".env.local"), "PORT=4100\n");
        write(&repo.join(".secret"), "do-not-carry\n");
        write(&repo.join(".worktreeinclude"), ".env.local\n");

        let state = tempfile::tempdir().unwrap();
        let workspace = repo.to_string_lossy().into_owned();
        let project_id = synchord_protocol::WorkspaceRootId::new();
        let project_path = synchord_protocol::AgentPath::new(workspace.clone()).unwrap();

        // Disabled project setup does not execute the command, while .worktreeinclude
        // still carries the explicitly listed ignored file.
        crate::project_details::update(
            state.path(),
            &project_id,
            &project_path,
            None,
            None,
            Some(synchord_protocol::ProjectWorktreeSetup {
                enabled: false,
                command: Some(command(
                    "printf 'ran' > .setup-ran",
                    "[IO.File]::WriteAllText('.setup-ran','ran')",
                )),
                timeout_seconds: Some(setup_timeout),
            }),
        )
        .unwrap();
        let folder = state.path().join(DIRECTORY);
        let h1 = add_with_setup(state.path(), &workspace, &folder.join("h1"))
            .await
            .unwrap();
        assert!(h1.setup.is_none());
        assert_eq!(read(&Path::new(&h1.path).join(".env.local")), "PORT=4100\n");
        assert!(!Path::new(&h1.path).join(".secret").exists());
        assert!(!Path::new(&h1.path).join(".setup-ran").exists());
        remove(&h1).await.unwrap();

        // Enabled passing setup runs in the new worktree and records output.
        crate::project_details::update(
            state.path(),
            &project_id,
            &project_path,
            None,
            None,
            Some(synchord_protocol::ProjectWorktreeSetup {
                enabled: true,
                command: Some(command(
                    "printf 'ready-head' && printf 'ok' > .setup-ok",
                    "[Console]::Write('ready-head'); [IO.File]::WriteAllText('.setup-ok','ok')",
                )),
                timeout_seconds: Some(setup_timeout),
            }),
        )
        .unwrap();
        let h2 = add_with_setup(state.path(), &workspace, &folder.join("h2"))
            .await
            .unwrap();
        let setup = h2.setup.as_ref().expect("setup result");
        assert_eq!(setup.status, synchord_protocol::WorktreeSetupStatus::Passed);
        assert_eq!(setup.exit_code, Some(0));
        assert!(setup.stdout_tail.contains("ready-head"));
        assert_eq!(read(&Path::new(&h2.path).join(".setup-ok")), "ok");
        remove(&h2).await.unwrap();

        // Enabled failing setup removes the worktree and reports the failure truthfully.
        crate::project_details::update(
            state.path(),
            &project_id,
            &project_path,
            None,
            None,
            Some(synchord_protocol::ProjectWorktreeSetup {
                enabled: true,
                command: Some(command(
                    "echo 'head-setup-broken' >&2; exit 9",
                    "[Console]::Error.Write('head-setup-broken'); exit 9",
                )),
                timeout_seconds: Some(setup_timeout),
            }),
        )
        .unwrap();
        let failed = add_from_with_setup(state.path(), &workspace, &folder.join("h3"), None)
            .await
            .expect_err("failing setup must fail worktree creation");
        let failed_setup = failed.0.expect("captured setup failure");
        assert_eq!(
            failed_setup.status,
            synchord_protocol::WorktreeSetupStatus::Failed
        );
        assert_eq!(failed_setup.exit_code, Some(9));
        assert!(failed_setup.stderr_tail.contains("head-setup-broken"));
        assert!(failed.1.contains("exited with status 9"), "{}", failed.1);
        assert!(failed.1.contains("head-setup-broken"), "{}", failed.1);
        assert!(!folder.join("h3").exists());
    }

    /// A head that adds an ignore rule has deleted
    /// nothing: the lead's untracked files the rule matches are still in the
    /// head's worktree, only no longer in its snapshot. The merge reads them
    /// as deleted by the head and deletes them from the lead's checkout.
    #[tokio::test]
    async fn review15_an_ignore_rule_the_head_adds_deletes_none_of_the_leads_untracked_files() {
        let root = repository();
        let repo = root.path();
        // The person's untracked work, not ignored yet: local settings and notes.
        write(&repo.join(".env"), "TOKEN=the-persons\n");
        write(&repo.join("notes/todo.md"), "the person's notes\n");
        let place = tempfile::tempdir().unwrap();
        let directory = place.path().join("h1");
        let worktree = add(&repo.to_string_lossy(), &directory).await.unwrap();
        // They came along, as every untracked file does.
        assert_eq!(read(&directory.join(".env")), "TOKEN=the-persons\n");
        assert_eq!(
            read(&directory.join("notes/todo.md")),
            "the person's notes\n"
        );
        // The head ignores them, as an Agent tidying a repository does, and
        // touches nothing else.
        write(&directory.join(".gitignore"), "*.log\n.env\nnotes/\n");
        assert!(directory.join(".env").exists());
        assert!(directory.join("notes/todo.md").exists());
        let merged = merge_back(&worktree, "h1").await.unwrap();
        assert_eq!(read(&repo.join(".gitignore")), "*.log\n.env\nnotes/\n");
        assert!(
            repo.join(".env").exists(),
            "the person's .env was deleted from their checkout: {merged:?}"
        );
        assert!(
            repo.join("notes/todo.md").exists(),
            "the person's notes were deleted from their checkout: {merged:?}"
        );
        assert_eq!(merged.changed, [".gitignore"]);
        assert!(merged.conflicts.is_empty());
        // Even if the head also removes newly ignored paths from its index,
        // keeping them on disk still leaves the lead's untracked files intact.
        git(
            &directory,
            &["rm", "--cached", "-r", "--quiet", ".env", "notes"],
        );
        let merged_again = merge_back(&worktree, "h1").await.unwrap();
        assert!(repo.join(".env").exists());
        assert!(repo.join("notes/todo.md").exists());
        assert!(merged_again.changed.is_empty());
        remove(&worktree).await.unwrap();
    }

    /// The lead's uncommitted work is uncommitted in the
    /// head's worktree too, so any command that puts the worktree back at its
    /// commit (`git stash`, `git restore .`, `git reset --hard`) removes it
    /// there, and the merge then removes it from the lead's checkout, where
    /// nothing else holds it. Here the head stashes to look at the baseline
    /// and is stopped before taking the stash back, as when its time runs out
    /// (`heads.rs`: a head out of time is cancelled and merged).
    #[tokio::test]
    async fn review15_a_head_back_at_its_commit_does_not_undo_the_leads_uncommitted_work() {
        let root = repository();
        let repo = root.path();
        // An unstaged edit too: the fixture's staged one is still in the index.
        write(&repo.join("src/lib.txt"), "library, edited by the person\n");
        let place = tempfile::tempdir().unwrap();
        let directory = place.path().join("h1");
        let worktree = add(&repo.to_string_lossy(), &directory).await.unwrap();
        git(&directory, &["stash", "--include-untracked", "--quiet"]);
        write(&directory.join("src/lib.txt"), "temporary head edit\n");
        git(&directory, &["restore", "."]);
        git(&directory, &["reset", "--hard", "--quiet"]);
        let merged = merge_back(&worktree, "h1").await.unwrap();
        assert_eq!(merged, TeamHeadMerge::default());
        assert_eq!(
            read(&repo.join("src/lib.txt")),
            "library, edited by the person\n",
            "the person's unstaged edit was undone in their checkout: {merged:?}"
        );
        assert!(
            repo.join("new.txt").exists(),
            "the person's untracked file was deleted from their checkout: {merged:?}"
        );
        assert_eq!(read(&repo.join("a.txt")), LINES.replace("one", "ONE"));
        assert!(!repo.join("gone.txt").exists());

        // When a merge writes files, it first pins the person's checkout tree
        // under refs/synchord/before-merge/ and records that ref name.
        write(
            &directory.join("src/lib.txt"),
            "library, finished by head\n",
        );
        let written = merge_back(&worktree, "h1").await.unwrap();
        let backup_ref = written
            .before_merge_ref
            .as_deref()
            .expect("pre-merge ref recorded");
        assert!(
            backup_ref.starts_with("refs/synchord/before-merge/"),
            "{backup_ref}"
        );
        assert_eq!(
            git(repo, &["show", &format!("{backup_ref}:src/lib.txt")]),
            "library, edited by the person\n"
        );
        assert_eq!(
            git(repo, &["show", &format!("{backup_ref}:new.txt")]),
            "untracked\n"
        );
        remove(&worktree).await.unwrap();
    }

    /// A repository inside the head's worktree (a
    /// dependency it cloned, a project it scaffolded and committed) is one
    /// submodule entry in its snapshot. The merge answers with a conflict on
    /// that path and writes nothing, yet it succeeds, so a team removes the
    /// worktree (`heads.rs`: `merged.is_some()`), the only place those files
    /// are. A merge that leaves the head's side nowhere must not read as one
    /// whose worktree can go.
    #[tokio::test]
    async fn review15_a_repository_the_head_made_is_not_dropped_by_a_merge_that_succeeds() {
        let root = repository();
        let repo = root.path();
        let place = tempfile::tempdir().unwrap();
        let directory = place.path().join("h1");
        let worktree = add(&repo.to_string_lossy(), &directory).await.unwrap();
        let nested = directory.join("vendor/tool");
        write(&nested.join("tool.txt"), "the head's work\n");
        git(&nested, &["init", "--quiet", "--initial-branch=main"]);
        git(&nested, &["add", "--all"]);
        git(&nested, &["commit", "--quiet", "-m", "tool"]);
        let merged = merge_back(&worktree, "h1").await.unwrap();
        assert!(merged.changed.is_empty(), "{merged:?}");
        assert!(merged.conflicts.is_empty(), "{merged:?}");
        assert_eq!(merged.unmerged, ["vendor/tool"]);
        assert!(merged.keeps_worktree());
        assert!(merged.before_merge_ref.is_none());

        // When the head also writes an ordinary file beside the nested
        // repository, `changed` lists only what was written and `unmerged`
        // keeps the worktree alive.
        write(&directory.join("notes.txt"), "written into checkout\n");
        let partial = merge_back(&worktree, "h1").await.unwrap();
        assert_eq!(partial.changed, ["notes.txt"]);
        assert!(partial.conflicts.is_empty());
        assert_eq!(partial.unmerged, ["vendor/tool"]);
        assert!(partial.keeps_worktree());
        assert_eq!(read(&repo.join("notes.txt")), "written into checkout\n");
        assert!(directory.join("vendor/tool/tool.txt").exists());
        remove(&worktree).await.unwrap();
    }
}
