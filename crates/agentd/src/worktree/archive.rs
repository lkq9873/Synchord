//! Registry identity survives removal; the payload is outside the checkout.
use super::*;
use crate::relocation::snapshot as snap;
use synchord_protocol::{
    ArchiveWorktreeParams, PreviewWorktreeArchiveParams, RestoreWorktreeParams,
    WorktreeArchiveInfo, WorktreeArchivePreview, WorktreeArchiveResult,
};

/// Ignored entries listed for a person to discard, folders ignored whole counting once.
const MAX_IGNORED_LISTED: usize = 200;

/// A path the snapshot leaves out, covered by an entry the person discards:
/// the entry itself, or a file under a folder entry.
fn discarded(path: &RelPath, discards: &[RelPath]) -> bool {
    discards.iter().any(|entry| {
        path.as_str() == entry.as_str()
            || path
                .as_str()
                .strip_prefix(entry.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// The ignored files a snapshot with `included` would not hold, and the
/// entries of Git's own listing -- a folder ignored whole is one -- that
/// contain them, for a person to choose to lose.
async fn left_out_ignored(
    workspace: &str,
    included: &[RelPath],
) -> Result<(Vec<RelPath>, Vec<RelPath>), String> {
    let files = git_nul_paths(
        workspace,
        &[
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
        ],
    )
    .await?
    .into_iter()
    .filter(|path| !included.contains(path))
    .collect::<Vec<_>>();
    let entries = git_nul_paths(
        workspace,
        &[
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ],
    )
    .await?
    .into_iter()
    .filter_map(|entry| RelPath::new(entry.as_str().trim_end_matches('/')).ok())
    .filter(|entry| {
        files
            .iter()
            .any(|file| discarded(file, std::slice::from_ref(entry)))
    })
    .collect::<Vec<_>>();
    // An untracked folder holding only ignored content is listed beside the
    // ignored folder inside it; the innermost names what is lost.
    let innermost = entries
        .iter()
        .filter(|entry| {
            !entries
                .iter()
                .any(|other| other != *entry && discarded(other, std::slice::from_ref(entry)))
        })
        .cloned()
        .collect();
    Ok((files, innermost))
}

pub(crate) async fn relocation_pair(
    root: &Path,
    source: &AgentPath,
    target: &AgentPath,
) -> Result<(), String> {
    for path in [source, target] {
        plain_workspace(path)?;
    }
    if crate::path_guard::same_directory(source, target) {
        return Err("source and destination are the same workspace".into());
    }
    let primary = repository_state(source).await?.path;
    if !crate::path_guard::same_directory(&repository_state(target).await?.path, &primary) {
        return Err("destination belongs to another Git repository".into());
    }
    let registry = load_registry(root)?;
    let managed = |p: &AgentPath| {
        registry.entries.iter().any(|e| {
            crate::path_guard::same_directory(&e.workspace_path, p)
                && crate::path_guard::same_directory(&e.repository_path, &primary)
                && e.archive.is_none()
                && !is_setup_running(root, &e.id)
        })
    };
    if !((crate::path_guard::same_directory(source, &primary) && managed(target))
        || (crate::path_guard::same_directory(target, &primary) && managed(source)))
    {
        return Err("move requires the primary checkout and one active Synchord-managed worktree; setup must be idle".into());
    }
    for path in [source, target] {
        canonical_workspace(path.as_str())?;
    }
    let listing = git(source.as_str(), &["worktree", "list", "--porcelain"]).await?;
    for path in [source, target] {
        let block = registered_worktree(&listing, path.as_str())
            .ok_or("workspace is not registered with Git")?;
        if block
            .lines()
            .any(|l| l == "locked" || l.starts_with("locked ") || l.starts_with("prunable"))
        {
            return Err("locked or prunable worktree cannot be relocated".into());
        }
    }
    Ok(())
}

/// `std::fs::canonicalize` on Windows prefixes `\\?\`. That spelling is the
/// same workspace. A symlink or a `..` component still differs.
fn canonical_workspace(path: &str) -> Result<(), String> {
    plain_workspace(&AgentPath::new(path).map_err(snap::err)?)?;
    let canonical = fs::canonicalize(path).map_err(snap::err)?;
    let Some(canonical) = canonical.to_str() else {
        return Err("move requires canonical workspace paths".into());
    };
    if same_workspace(canonical, path) {
        Ok(())
    } else {
        Err("move requires canonical workspace paths".into())
    }
}

/// Git's porcelain on Windows uses `C:/...` for a workspace stored as `C:\...`.
pub(super) fn registered_worktree<'a>(listing: &'a str, path: &str) -> Option<&'a str> {
    listing.split("\n\n").find(|block| {
        block.lines().next().is_some_and(|line| {
            line.strip_prefix("worktree ")
                .is_some_and(|listed| same_workspace(listed, path))
        })
    })
}

fn same_workspace(left: &str, right: &str) -> bool {
    #[cfg(windows)]
    {
        return crate::path_guard::same_location(left, right);
    }
    #[cfg(not(windows))]
    {
        synchord_protocol::native_path_identity(Path::new(left))
            == synchord_protocol::native_path_identity(Path::new(right))
    }
}

pub(crate) async fn ignored_selection(repo: &str, selected: &[RelPath]) -> Result<(), String> {
    if selected.is_empty() {
        return Ok(());
    }
    let (_, allowed) = read_worktreeinclude(repo).await?;
    if selected.iter().any(|p| !allowed.contains(p)) {
        return Err(
            "ignored paths must be explicitly selected from .worktreeinclude matches".into(),
        );
    }
    Ok(())
}
fn plain_workspace(path: &AgentPath) -> Result<(), String> {
    match fs::symlink_metadata(path.as_str()) {
        Ok(m) if crate::path_guard::is_redirect(&m) || !m.is_dir() => {
            Err("worktree root must be a plain directory, not a symlink or reparse point".into())
        }
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

pub(crate) async fn preview_archive(
    root: &Path,
    p: &PreviewWorktreeArchiveParams,
    live: &[(SessionId, AgentPath)],
) -> Result<WorktreeArchivePreview, String> {
    let entry = registry_entry(root, &p.id)?;
    if entry.archive.is_some() {
        return Err("this worktree already has an archive; resume archive or restore it".into());
    }
    plain_workspace(&entry.workspace_path)?;
    let canonical = fs::canonicalize(entry.workspace_path.as_str()).map_err(snap::err)?;
    let matches = match canonical.to_str() {
        Some(spelled) => same_workspace(spelled, entry.workspace_path.as_str()),
        None => false,
    };
    if !matches
        || !crate::path_guard::same_directory(
            &repository_state(&entry.workspace_path).await?.path,
            &entry.repository_path,
        )
    {
        return Err("archive workspace no longer belongs to its registered repository/root".into());
    }
    ignored_selection(entry.workspace_path.as_str(), &p.include_ignored_paths).await?;
    let s = snap::capture(
        entry.workspace_path.as_str(),
        &p.include_ignored_paths,
        None,
    )
    .await?;
    let mut blocked_reasons = vec![];
    if let Some(reason) = crate::relocation::workspace_refusal(root, &entry.workspace_path) {
        blocked_reasons.push(reason);
    }
    let (left_out, entries) =
        left_out_ignored(entry.workspace_path.as_str(), &p.include_ignored_paths).await?;
    if p.discard_ignored_paths
        .iter()
        .any(|path| !entries.contains(path))
    {
        return Err("discarded ignored paths must be ones the archive preview lists".into());
    }
    if left_out
        .iter()
        .any(|path| !discarded(path, &p.discard_ignored_paths))
    {
        blocked_reasons.push("ignored files are not in the snapshot; preserve them or explicitly select .worktreeinclude matches before archiving".into());
    }
    if live
        .iter()
        .any(|(_, p)| contains_workspace(&entry.workspace_path, p))
    {
        blocked_reasons
            .push("close every live conversation using this worktree before archiving".into());
    }
    let observed = inspect(entry.clone(), live, None).await;
    if observed.locked || observed.prunable {
        blocked_reasons.push("Git worktree is locked, missing or prunable".into());
    }
    if is_setup_running(root, &entry.id) {
        blocked_reasons.push("worktree setup is running".into());
    }
    if entry.workspace_path == entry.repository_path {
        blocked_reasons.push("the primary checkout cannot be archived".into());
    }
    Ok(WorktreeArchivePreview {
        id: entry.id,
        workspace_path: entry.workspace_path,
        revision: s.revision(),
        head: s.head.clone(),
        paths: s.paths(),
        included_ignored_paths: p.include_ignored_paths.clone(),
        blocked_reasons,
        ignored_paths_truncated: entries.len() > MAX_IGNORED_LISTED,
        ignored_paths: entries.into_iter().take(MAX_IGNORED_LISTED).collect(),
        discarded_ignored_paths: p.discard_ignored_paths.clone(),
    })
}
pub(crate) async fn archive(
    root: &Path,
    p: &ArchiveWorktreeParams,
    live: &[(SessionId, AgentPath)],
) -> Result<WorktreeArchiveResult, String> {
    let _lock = lock_registry(root).await?;
    let mut registry = load_registry(root)?;
    let i = registry
        .entries
        .iter()
        .position(|e| e.id == p.preview.id)
        .ok_or("managed worktree not found")?;
    let mut entry = registry.entries[i].clone();
    plain_workspace(&entry.workspace_path)?;
    if let Some(a) = &entry.archive {
        if a.revision != p.expected_revision {
            return Err("archive revision changed; refresh the worktree list".into());
        }
        if a.phase == "restoring" {
            return Err("restore is in progress; resume restore instead".into());
        }
    } else {
        let preview = preview_archive(root, &p.preview, live).await?;
        if preview.revision != p.expected_revision {
            return Err("worktree content changed after review".into());
        }
        if !preview.blocked_reasons.is_empty() {
            return Err(preview.blocked_reasons.join("; "));
        }
        let (id, s) = snap::save(
            root,
            entry.workspace_path.as_str(),
            &p.preview.include_ignored_paths,
        )
        .await?;
        if s.revision() != p.expected_revision {
            return Err(
                "worktree changed while saving; archive refused and snapshot retained".into(),
            );
        }
        entry.archive = Some(WorktreeArchiveInfo {
            snapshot_id: id,
            phase: "saved".into(),
            revision: s.revision(),
            discarded_ignored_paths: p.preview.discard_ignored_paths.clone(),
        });
        registry.entries[i] = entry.clone();
        save_registry(root, &registry)?;
    }
    let mut a = entry.archive.clone().unwrap();
    if live
        .iter()
        .any(|(_, p)| contains_workspace(&entry.workspace_path, p))
        || is_setup_running(root, &entry.id)
    {
        return Err("a live conversation or setup owns this worktree".into());
    }
    let quarantine = Path::new(entry.workspace_path.as_str())
        .parent()
        .ok_or("worktree has no parent")?
        .join(format!(".synchord-archive-{}", a.snapshot_id));
    let mut cleanup_owned = false;
    if Path::new(entry.workspace_path.as_str()).exists() {
        let saved = snap::read(root, &a.snapshot_id)?;
        if snap::capture(entry.workspace_path.as_str(), &saved.included, None)
            .await?
            .revision()
            != a.revision
        {
            return Err("worktree changed after its archive snapshot; removal refused".into());
        }
        // Ignored files neither included nor discarded by the person must
        // remain, rather than being silently deleted.
        let ignored = git_nul_paths(
            entry.workspace_path.as_str(),
            &[
                "ls-files",
                "-z",
                "--others",
                "--ignored",
                "--exclude-standard",
            ],
        )
        .await?;
        if ignored
            .iter()
            .any(|p| !saved.included.contains(p) && !discarded(p, &a.discarded_ignored_paths))
        {
            return Err("ignored files are not in the snapshot; preserve them or explicitly select .worktreeinclude matches before archiving".into());
        }
        if quarantine.exists() {
            return Err("archive quarantine already exists while the original path is present; neither was overwritten".into());
        }
        // Atomic on the same filesystem. A crash never leaves a half-deleted original path.
        fs::rename(entry.workspace_path.as_str(), &quarantine).map_err(snap::err)?;
        snap::sync_dir(quarantine.parent().unwrap())?;
        cleanup_owned = snap::capture(
            quarantine.to_str().ok_or("invalid archive path")?,
            &saved.included,
            None,
        )
        .await
        .is_ok_and(|s| s.revision() == a.revision);
    }
    let metadata = git(
        entry.repository_path.as_str(),
        &["worktree", "list", "--porcelain"],
    )
    .await?;
    if let Some(registered) = registered_worktree(&metadata, entry.workspace_path.as_str()) {
        let registered_path = registered
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("worktree "))
            .expect("validated Git registration");
        git(
            entry.repository_path.as_str(),
            &["worktree", "remove", "--force", registered_path],
        )
        .await?;
    }

    a.phase = "archived".into();
    entry.archive = Some(a.clone());
    registry.entries[i] = entry.clone();
    save_registry(root, &registry)?;
    if quarantine.exists() {
        if cleanup_owned {
            if let Err(e) = fs::remove_dir_all(&quarantine) {
                entry.cleanup_error = Some(format!(
                    "Archive saved; original directory cleanup incomplete at {}: {e}",
                    quarantine.display()
                ));
            }
        } else {
            entry.cleanup_error = Some(format!(
                "Archive recovered; prior directory retained at {} for inspection",
                quarantine.display()
            ));
        }
        registry.entries[i] = entry.clone();
        save_registry(root, &registry)?;
    }
    Ok(WorktreeArchiveResult {
        id: entry.id,
        snapshot_id: a.snapshot_id,
        workspace_path: entry.workspace_path,
        archived: true,
        detached: false,
    })
}
pub(crate) async fn restore(
    root: &Path,
    p: &RestoreWorktreeParams,
    live: &[(SessionId, AgentPath)],
) -> Result<WorktreeArchiveResult, String> {
    let _lock = lock_registry(root).await?;
    let mut registry = load_registry(root)?;
    let i = registry
        .entries
        .iter()
        .position(|e| e.id == p.id)
        .ok_or("managed worktree not found")?;
    let mut entry = registry.entries[i].clone();
    plain_workspace(&entry.workspace_path)?;
    let mut a = entry.archive.clone().ok_or("worktree is not archived")?;
    if p.expected_revision != a.revision {
        return Err("archive revision changed; refresh before restoring".into());
    }
    if a.phase == "saved" && Path::new(entry.workspace_path.as_str()).exists() {
        return Err("archive removal is pending; finish archiving before restoring".into());
    }
    if live
        .iter()
        .any(|(_, path)| contains_workspace(&entry.workspace_path, path))
    {
        return Err("a live conversation owns this workspace".into());
    }
    if let Some(reason) = crate::relocation::workspace_refusal(root, &entry.workspace_path) {
        return Err(reason);
    }
    let original = snap::read(root, &a.snapshot_id)?;
    snap::import_bundle(root, &a.snapshot_id, entry.repository_path.as_str()).await?;
    if a.phase != "restoring" && Path::new(entry.workspace_path.as_str()).exists() {
        return Err("archive restore path already exists; it will not be overwritten".into());
    }
    a.phase = "restoring".into();
    entry.archive = Some(a.clone());
    registry.entries[i] = entry.clone();
    save_registry(root, &registry)?;
    if !Path::new(entry.workspace_path.as_str()).exists() {
        let metadata = git(
            entry.repository_path.as_str(),
            &["worktree", "list", "--porcelain"],
        )
        .await?;
        if let Some(registered) = registered_worktree(&metadata, entry.workspace_path.as_str()) {
            let registered_path = registered
                .lines()
                .next()
                .and_then(|line| line.strip_prefix("worktree "))
                .expect("validated Git registration");
            git(
                entry.repository_path.as_str(),
                &["worktree", "remove", "--force", registered_path],
            )
            .await?;
        }

        git(
            entry.repository_path.as_str(),
            &[
                "worktree",
                "add",
                "--detach",
                entry.workspace_path.as_str(),
                &original.head,
            ],
        )
        .await?;
    }
    let metadata = git(
        entry.repository_path.as_str(),
        &["worktree", "list", "--porcelain"],
    )
    .await?;
    if registered_worktree(&metadata, entry.workspace_path.as_str()).is_none() {
        return Err("restore path is not the owned Git worktree".into());
    }
    let mut clean = snap::clean(
        root,
        &a.snapshot_id,
        entry.repository_path.as_str(),
        &original,
    )
    .await?;
    clean.branch = None;
    let mut target = original;
    target.branch = None;
    snap::apply(
        root,
        &a.snapshot_id,
        entry.workspace_path.as_str(),
        &clean,
        &target,
    )
    .await?;
    entry.archive = None;
    let quarantine = Path::new(entry.workspace_path.as_str())
        .parent()
        .ok_or("worktree has no parent")?
        .join(format!(".synchord-archive-{}", a.snapshot_id));
    entry.cleanup_error = quarantine.exists().then(|| {
        format!(
            "Restored snapshot; prior archive directory retained at {} for inspection",
            quarantine.display()
        )
    });
    registry.entries[i] = entry.clone();
    save_registry(root, &registry)?;
    // Restored: the worktree holds what the archive kept, its snapshot goes.
    if let Err(e) = snap::discard(root, &a.snapshot_id, entry.repository_path.as_str()).await {
        eprintln!(
            "could not remove a restored archive's snapshot {}: {e}",
            a.snapshot_id
        );
    }
    Ok(WorktreeArchiveResult {
        id: entry.id,
        snapshot_id: a.snapshot_id,
        workspace_path: entry.workspace_path,
        archived: false,
        detached: true,
    })
}

pub(crate) fn unavailable(root: &Path, path: &AgentPath) -> Option<String> {
    load_registry(root)
        .ok()?
        .entries
        .iter()
        .any(|entry| entry.archive.is_some() && contains_workspace(&entry.workspace_path, path))
        .then(|| {
            "This conversation's worktree is archived or being restored; restore its existing worktree identity before continuing".into()
        })
}

pub(crate) fn archive_workspace(root: &Path, id: &WorktreeId) -> Result<AgentPath, String> {
    Ok(registry_entry(root, id)?.workspace_path)
}

#[cfg(test)]
mod spelling_tests {
    use super::{registered_worktree, same_workspace};

    #[test]
    fn a_porcelain_block_matches_only_that_workspace() {
        let listing = "worktree /tmp/repo\nHEAD abc\n\nworktree /tmp/other\nHEAD def\n";
        assert!(registered_worktree(listing, "/tmp/repo").is_some());
        assert!(registered_worktree(listing, "/tmp/missing").is_none());
        assert!(same_workspace("/tmp/repo", "/tmp/repo"));
        assert!(!same_workspace("/tmp/repo", "/tmp/Repo"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_git_slashes_and_verbatim_prefix_are_the_same_workspace() {
        let listing = "worktree C:/Users/SAMPLE USER/repo with space\nHEAD abc\n";
        assert!(registered_worktree(listing, r"C:\Users\SAMPLE USER\repo with space").is_some());
        assert!(same_workspace(
            r"\\?\C:\Users\SAMPLE USER\repo with space",
            r"C:\Users\SAMPLE USER\repo with space"
        ));
        assert!(!same_workspace(r"C:\repo\..\other", r"C:\other"));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn an_archived_worktree_root_cannot_be_substituted_with_a_junction() {
        let repo = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let r = repo.path().to_str().unwrap();
        for args in [
            vec!["init", "--quiet"],
            vec!["config", "user.name", "Probe"],
            vec!["config", "user.email", "probe@example.invalid"],
        ] {
            super::git(r, &args).await.unwrap();
        }
        std::fs::write(repo.path().join("a"), "base").unwrap();
        super::git(r, &["add", "a"]).await.unwrap();
        super::git(r, &["commit", "-m", "base"]).await.unwrap();
        let workspace = synchord_protocol::AgentPath::new(r).unwrap();
        let before = super::repository_state(&workspace).await.unwrap();
        let created = crate::worktree::create(
            state.path(),
            workspace,
            &before.revision,
            "root-proof".into(),
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let old = created.worktree.workspace_path.as_str();
        std::fs::rename(old, state.path().join("retained-original")).unwrap();
        std::fs::write(outside.path().join("sentinel"), "outside").unwrap();
        crate::test_paths::directory_link(outside.path(), std::path::Path::new(old));
        assert!(
            super::canonical_workspace(old)
                .unwrap_err()
                .contains("reparse")
        );
        let error = super::preview_archive(
            state.path(),
            &synchord_protocol::PreviewWorktreeArchiveParams {
                id: created.worktree.id,
                include_ignored_paths: vec![],
                discard_ignored_paths: vec![],
            },
            &[],
        )
        .await
        .unwrap_err();
        assert!(error.contains("reparse"), "{error}");
        assert_eq!(
            std::fs::read_to_string(outside.path().join("sentinel")).unwrap(),
            "outside"
        );
        assert!(state.path().join("retained-original/a").exists());
    }
}
