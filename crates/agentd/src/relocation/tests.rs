use super::*;
use synchord_protocol::{AgentPath, CreateManagedWorktreeResponse, WorktreeId};

async fn git(path: &Path, args: &[&str]) -> String {
    snapshot::text(path.to_str().unwrap(), args).await.unwrap()
}
async fn repo() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    git(d.path(), &["init"]).await;
    git(d.path(), &["config", "user.name", "Recovery Test"]).await;
    git(d.path(), &["config", "core.autocrlf", "false"]).await;
    git(d.path(), &["config", "user.email", "test@example.invalid"]).await;
    fs::write(d.path().join("a"), "base\n").unwrap();
    git(d.path(), &["add", "a"]).await;
    git(d.path(), &["commit", "-m", "base"]).await;
    d
}
async fn worktree(root: &Path, path: &Path) -> CreateManagedWorktreeResponse {
    let p = AgentPath::new(path.to_str().unwrap()).unwrap();
    let r = crate::worktree::repository_state(&p).await.unwrap();
    crate::worktree::create(
        root,
        p,
        &r.revision,
        "recovery-test".into(),
        None,
        None,
        None,
    )
    .await
    .unwrap()
}
#[tokio::test]
async fn snapshots_preserve_index_raw_files_and_recover_a_half_applied_transfer() {
    let r = repo().await;
    let state = tempfile::tempdir().unwrap();
    let w = worktree(state.path(), r.path()).await;
    let target = w.worktree.workspace_path.as_str();
    fs::write(r.path().join("a"), "staged\n").unwrap();
    git(r.path(), &["add", "a"]).await;
    fs::write(r.path().join("a"), "working\n").unwrap();
    fs::write(r.path().join("new"), "untracked\n").unwrap();
    let (id, source) = snapshot::save(state.path(), r.path().to_str().unwrap(), &[])
        .await
        .unwrap();
    let before = snapshot::capture(target, &[], None).await.unwrap();
    let mut after = source.clone();
    after.branch = before.branch.clone();
    // Simulate a crash after one atomic file write, before the index update.
    fs::write(Path::new(target).join("a"), "working\n").unwrap();
    snapshot::apply(state.path(), &id, target, &before, &after)
        .await
        .unwrap();
    assert_eq!(
        snapshot::text(target, &["show", ":a"]).await.unwrap(),
        "staged"
    );
    assert_eq!(
        fs::read_to_string(Path::new(target).join("a")).unwrap(),
        "working\n"
    );
    assert_eq!(
        fs::read_to_string(Path::new(target).join("new")).unwrap(),
        "untracked\n"
    );
    snapshot::apply(state.path(), &id, target, &before, &after)
        .await
        .unwrap();
    let clean = snapshot::clean(state.path(), &id, r.path().to_str().unwrap(), &source)
        .await
        .unwrap();
    snapshot::apply(
        state.path(),
        &id,
        r.path().to_str().unwrap(),
        &source,
        &clean,
    )
    .await
    .unwrap();
    assert_eq!(git(r.path(), &["status", "--porcelain"]).await, "");
    assert!(
        snapshot::folder(state.path(), &id)
            .unwrap()
            .join("history.bundle")
            .exists()
    );
    fs::write(Path::new(target).join("a"), "later edit\n").unwrap();
    assert!(
        snapshot::apply(state.path(), &id, target, &before, &after)
            .await
            .unwrap_err()
            .contains("outside")
    );
    assert_eq!(
        fs::read_to_string(Path::new(target).join("a")).unwrap(),
        "later edit\n"
    );
}
#[tokio::test]
async fn archive_restore_keeps_registry_identity_staged_separation_and_unpushed_commits() {
    let r = repo().await;
    let state = tempfile::tempdir().unwrap();
    let w = worktree(state.path(), r.path()).await;
    // The user's 8.3 temp spelling and Git's long spelling still name the
    // same primary/worktree pair on Windows; neither identity is rewritten.
    crate::worktree::relocation_pair(
        state.path(),
        &synchord_protocol::AgentPath::new(r.path().to_str().unwrap()).unwrap(),
        &w.worktree.workspace_path,
    )
    .await
    .unwrap();
    let target = w.worktree.workspace_path.as_str();
    fs::write(Path::new(target).join("commit"), "unpushed\n").unwrap();
    snapshot::text(target, &["add", "commit"]).await.unwrap();
    snapshot::text(target, &["commit", "-m", "unpushed"])
        .await
        .unwrap();
    fs::write(Path::new(target).join("a"), "staged\n").unwrap();
    snapshot::text(target, &["add", "a"]).await.unwrap();
    // Windows has no POSIX execute bit; the Git index mode must still survive.
    snapshot::text(target, &["update-index", "--chmod=+x", "a"])
        .await
        .unwrap();
    fs::write(Path::new(target).join("a"), "working\n").unwrap();
    fs::write(Path::new(target).join("loose"), "retained").unwrap();
    let p = PreviewWorktreeArchiveParams {
        id: w.worktree.id.clone(),
        include_ignored_paths: vec![],
        discard_ignored_paths: vec![],
    };
    let preview = crate::worktree::preview_archive(state.path(), &p, &[])
        .await
        .unwrap();
    let a = crate::worktree::archive(
        state.path(),
        &ArchiveWorktreeParams {
            preview: p,
            expected_revision: preview.revision.clone(),
        },
        &[],
    )
    .await
    .unwrap();
    assert!(a.archived);
    assert!(!Path::new(target).exists());
    let (_, listed) = crate::worktree::list(state.path(), &w.worktree.repository_path, &[])
        .await
        .unwrap();
    assert_eq!(listed[0].id, w.worktree.id);
    assert_eq!(listed[0].archive.as_ref().unwrap().phase, "archived");
    // The archive is its snapshot: kept, with its private ref, until restored.
    let saved = &listed[0].archive.as_ref().unwrap().snapshot_id;
    let recovery_refs = || git(r.path(), &["for-each-ref", "refs/synchord/recovery"]);
    assert!(snapshot::folder(state.path(), saved).unwrap().exists());
    assert!(recovery_refs().await.contains(saved.as_str()));
    let restored = crate::worktree::restore(
        state.path(),
        &RestoreWorktreeParams {
            id: w.worktree.id.clone(),
            expected_revision: preview.revision,
        },
        &[],
    )
    .await
    .unwrap();
    assert_eq!(restored.id, w.worktree.id);
    assert!(
        snapshot::text(target, &["ls-files", "--stage", "a"])
            .await
            .unwrap()
            .starts_with("100755 ")
    );
    assert!(restored.detached);
    assert_eq!(
        snapshot::text(target, &["show", ":a"]).await.unwrap(),
        "staged"
    );
    assert_eq!(
        fs::read_to_string(Path::new(target).join("a")).unwrap(),
        "working\n"
    );
    assert_eq!(
        fs::read_to_string(Path::new(target).join("loose")).unwrap(),
        "retained"
    );
    assert_eq!(
        fs::read_to_string(Path::new(target).join("commit")).unwrap(),
        "unpushed\n"
    );
    let (_, listed) = crate::worktree::list(state.path(), &w.worktree.repository_path, &[])
        .await
        .unwrap();
    assert!(listed[0].archive.is_none());
    // Restored, the snapshot and its ref are gone; the unpushed commit is the
    // restored worktree's own HEAD.
    assert!(
        !snapshot::folder(state.path(), &restored.snapshot_id)
            .unwrap()
            .exists()
    );
    assert_eq!(recovery_refs().await, "");
    assert_eq!(
        snapshot::text(target, &["log", "-1", "--format=%s"])
            .await
            .unwrap(),
        "unpushed"
    );
}
#[tokio::test]
async fn equal_status_different_bytes_is_stale_and_unselected_ignored_files_are_preserved() {
    let r = repo().await;
    let state = tempfile::tempdir().unwrap();
    let w = worktree(state.path(), r.path()).await;
    let target = w.worktree.workspace_path.as_str();
    fs::write(Path::new(target).join("a"), "one\n").unwrap();
    let a = snapshot::capture(target, &[], None).await.unwrap();
    fs::write(Path::new(target).join("a"), "two\n").unwrap();
    let b = snapshot::capture(target, &[], None).await.unwrap();
    assert_ne!(a.revision(), b.revision());
    fs::write(Path::new(target).join(".gitignore"), "private\n").unwrap();
    fs::write(Path::new(target).join("private"), "do not lose").unwrap();
    let p = PreviewWorktreeArchiveParams {
        id: w.worktree.id,
        include_ignored_paths: vec![],
        discard_ignored_paths: vec![],
    };
    let plan = crate::worktree::preview_archive(state.path(), &p, &[])
        .await
        .unwrap();
    let error = crate::worktree::archive(
        state.path(),
        &ArchiveWorktreeParams {
            preview: p,
            expected_revision: plan.revision,
        },
        &[],
    )
    .await
    .unwrap_err();
    assert!(error.contains("ignored files"));
    assert_eq!(
        fs::read_to_string(Path::new(target).join("private")).unwrap(),
        "do not lose"
    );
}
#[test]
fn a_move_record_is_acted_on_only_as_this_service_wrote_or_found_it() {
    let d = tempfile::tempdir().unwrap();
    let dir = operations(d.path());
    fs::create_dir_all(&dir).unwrap();
    let found = uuid::Uuid::new_v4().to_string();
    fs::write(dir.join(format!("{found}.json")), b"{}").unwrap();
    remember_on_open(d.path());
    // Found as the store opened: read (and refused only as unreadable).
    assert!(
        !read_known(d.path(), &found)
            .err()
            .unwrap()
            .contains("outside Synchord")
    );
    // Changed since, or put there since: not acted on.
    fs::write(dir.join(format!("{found}.json")), b"{ }").unwrap();
    assert_eq!(read_known(d.path(), &found).err().unwrap(), CHANGED);
    let planted = uuid::Uuid::new_v4().to_string();
    fs::write(dir.join(format!("{planted}.json")), b"{}").unwrap();
    assert_eq!(read_known(d.path(), &planted).err().unwrap(), CHANGED);
    // Opened again, the store takes what is there.
    remember_on_open(d.path());
    assert!(
        !read_known(d.path(), &planted)
            .err()
            .unwrap()
            .contains("outside Synchord")
    );
}

#[test]
fn operation_ids_do_not_escape_the_recovery_directory() {
    let d = tempfile::tempdir().unwrap();
    assert!(read(d.path(), "../../state").is_err());
    assert!(snapshot::folder(d.path(), "../x").is_err());
    let _ = WorktreeId::new();
}

#[cfg(windows)]
#[tokio::test]
async fn windows_half_applied_executable_tree_retries_without_losing_the_git_mode() {
    let r = repo().await;
    let state = tempfile::tempdir().unwrap();
    let repo = r.path().to_str().unwrap();
    git(r.path(), &["update-index", "--chmod=+x", "a"]).await;
    git(r.path(), &["commit", "-m", "executable in Git"]).await;
    let base = fs::read(r.path().join("a")).unwrap();
    fs::write(r.path().join("a"), "pending edit\n").unwrap();
    let (id, before) = snapshot::save(state.path(), repo, &[]).await.unwrap();
    let after = snapshot::clean(state.path(), &id, repo, &before)
        .await
        .unwrap();
    assert_eq!(after.files["a"].as_ref().unwrap().mode, "100755");
    // A previous process wrote the clean bytes, but did not finish recovery.
    // Windows observes this regular file as 100644, not as a POSIX executable.
    fs::write(r.path().join("a"), &base).unwrap();
    for _ in 0..2 {
        snapshot::apply(state.path(), &id, repo, &before, &after)
            .await
            .unwrap();
    }
    assert_eq!(fs::read(r.path().join("a")).unwrap(), base);
    assert!(
        git(r.path(), &["ls-files", "--stage", "a"])
            .await
            .starts_with("100755 ")
    );
}

#[tokio::test]
async fn an_interrupted_archive_restore_accepts_only_saved_file_versions() {
    let r = repo().await;
    let state = tempfile::tempdir().unwrap();
    let w = worktree(state.path(), r.path()).await;
    let target = w.worktree.workspace_path.as_str();
    fs::write(Path::new(target).join("a"), "saved working\n").unwrap();
    fs::write(Path::new(target).join("extra"), "new\n").unwrap();
    let p = PreviewWorktreeArchiveParams {
        id: w.worktree.id.clone(),
        include_ignored_paths: vec![],
        discard_ignored_paths: vec![],
    };
    let plan = crate::worktree::preview_archive(state.path(), &p, &[])
        .await
        .unwrap();
    let archived = crate::worktree::archive(
        state.path(),
        &ArchiveWorktreeParams {
            preview: p,
            expected_revision: plan.revision.clone(),
        },
        &[],
    )
    .await
    .unwrap();
    // Simulate a process crash after worktree creation and one file replacement.
    let registry = state.path().join("worktrees.json");
    let mut value: serde_json::Value =
        serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
    value["entries"][0]["archive"]["phase"] = serde_json::json!("restoring");
    fs::write(&registry, serde_json::to_vec(&value).unwrap()).unwrap();
    // As a service that starts again reads it.
    crate::worktree::remember_on_open(state.path());
    git(
        r.path(),
        &["worktree", "add", "--detach", target, &plan.head],
    )
    .await;
    fs::write(Path::new(target).join("a"), "saved working\n").unwrap();
    let result = crate::worktree::restore(
        state.path(),
        &RestoreWorktreeParams {
            id: w.worktree.id,
            expected_revision: plan.revision,
        },
        &[],
    )
    .await
    .unwrap();
    assert_eq!(result.snapshot_id, archived.snapshot_id);
    assert_eq!(
        fs::read_to_string(Path::new(target).join("extra")).unwrap(),
        "new\n"
    );
}
#[cfg(unix)]
#[tokio::test]
async fn raw_symlinks_modes_deletions_and_empty_working_files_are_recoverable() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let r = repo().await;
    let state = tempfile::tempdir().unwrap();
    let w = worktree(state.path(), r.path()).await;
    let target = w.worktree.workspace_path.as_str();
    fs::write(r.path().join("executable"), "#!/bin/sh\n").unwrap();
    fs::set_permissions(
        r.path().join("executable"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    symlink("a", r.path().join("link")).unwrap();
    fs::remove_file(r.path().join("a")).unwrap();
    let (id, source) = snapshot::save(state.path(), r.path().to_str().unwrap(), &[])
        .await
        .unwrap();
    let before = snapshot::capture(target, &[], None).await.unwrap();
    let mut after = source.clone();
    after.branch = before.branch.clone();
    snapshot::apply(state.path(), &id, target, &before, &after)
        .await
        .unwrap();
    assert!(!Path::new(target).join("a").exists());
    assert_eq!(
        fs::read_link(Path::new(target).join("link")).unwrap(),
        Path::new("a")
    );
    assert_ne!(
        fs::metadata(Path::new(target).join("executable"))
            .unwrap()
            .permissions()
            .mode()
            & 0o111,
        0
    );
    // An archive can also contain an index whose tracked files are all deleted.
    fs::remove_file(r.path().join("executable")).unwrap();
    fs::remove_file(r.path().join("link")).unwrap();
    git(r.path(), &["add", "-u"]).await;
    let (_, empty) = snapshot::save(state.path(), r.path().to_str().unwrap(), &[])
        .await
        .unwrap();
    assert_eq!(
        empty.files.get("a"),
        Some(&None),
        "staged deletions remain visible in the saved/reviewed path set"
    );
}

#[tokio::test]
async fn archive_crash_after_atomic_rename_recovers_before_or_after_metadata_cleanup() {
    for finish_archive in [false, true] {
        let r = repo().await;
        let state = tempfile::tempdir().unwrap();
        let w = worktree(state.path(), r.path()).await;
        let target = w.worktree.workspace_path.as_str();
        fs::write(Path::new(target).join("loose"), "recover me\n").unwrap();
        let (snapshot_id, s) = snapshot::save(state.path(), target, &[]).await.unwrap();
        let registry = state.path().join("worktrees.json");
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
        value["entries"][0]["archive"] =
            serde_json::json!({"snapshotId":snapshot_id,"phase":"saved","revision":s.revision()});
        fs::write(&registry, serde_json::to_vec(&value).unwrap()).unwrap();
        crate::worktree::remember_on_open(state.path());
        let quarantine = Path::new(target)
            .parent()
            .unwrap()
            .join(format!(".synchord-archive-{snapshot_id}"));
        fs::rename(target, &quarantine).unwrap();
        if finish_archive {
            crate::worktree::archive(
                state.path(),
                &ArchiveWorktreeParams {
                    preview: PreviewWorktreeArchiveParams {
                        id: w.worktree.id.clone(),
                        include_ignored_paths: vec![],
                        discard_ignored_paths: vec![],
                    },
                    expected_revision: s.revision(),
                },
                &[],
            )
            .await
            .unwrap();
        }
        let result = crate::worktree::restore(
            state.path(),
            &RestoreWorktreeParams {
                id: w.worktree.id,
                expected_revision: s.revision(),
            },
            &[],
        )
        .await
        .unwrap();
        assert!(!result.archived);
        assert_eq!(
            fs::read_to_string(Path::new(target).join("loose")).unwrap(),
            "recover me\n"
        );
    }
}

#[tokio::test]
async fn an_archive_discards_only_the_ignored_files_the_person_chose_and_restore_leaves_them_out() {
    let r = repo().await;
    let state = tempfile::tempdir().unwrap();
    let w = worktree(state.path(), r.path()).await;
    let target = Path::new(w.worktree.workspace_path.as_str()).to_path_buf();
    fs::write(target.join(".gitignore"), "__pycache__/\n*.log\n").unwrap();
    fs::write(target.join("a"), "edited\n").unwrap();
    for cache in ["__pycache__", "app/__pycache__"] {
        fs::create_dir_all(target.join(cache)).unwrap();
        fs::write(target.join(cache).join("slug.cpython-312.pyc"), "cache").unwrap();
    }
    fs::write(target.join("run.log"), "a log").unwrap();
    let ask = |discard: Vec<&str>| PreviewWorktreeArchiveParams {
        id: w.worktree.id.clone(),
        include_ignored_paths: vec![],
        discard_ignored_paths: discard
            .into_iter()
            .map(|p| RelPath::new(p).unwrap())
            .collect(),
    };
    // A folder ignored whole is one entry; the preview names each.
    let first = crate::worktree::preview_archive(state.path(), &ask(vec![]), &[])
        .await
        .unwrap();
    let mut listed = first
        .ignored_paths
        .iter()
        .map(|p| p.as_str().to_owned())
        .collect::<Vec<_>>();
    listed.sort();
    assert_eq!(listed, ["__pycache__", "app/__pycache__", "run.log"]);
    assert!(
        first
            .blocked_reasons
            .iter()
            .any(|r| r.contains("ignored files"))
    );
    // Discarding some keeps the archive refused; an entry it did not list is refused outright.
    let partly = crate::worktree::preview_archive(
        state.path(),
        &ask(vec!["__pycache__", "app/__pycache__"]),
        &[],
    )
    .await
    .unwrap();
    assert!(
        partly
            .blocked_reasons
            .iter()
            .any(|r| r.contains("ignored files"))
    );
    assert!(
        crate::worktree::preview_archive(state.path(), &ask(vec!["a"]), &[])
            .await
            .unwrap_err()
            .contains("archive preview lists")
    );
    let all = ask(vec!["__pycache__", "app/__pycache__", "run.log"]);
    let plan = crate::worktree::preview_archive(state.path(), &all, &[])
        .await
        .unwrap();
    assert!(
        plan.blocked_reasons.is_empty(),
        "{:?}",
        plan.blocked_reasons
    );
    let archived = crate::worktree::archive(
        state.path(),
        &ArchiveWorktreeParams {
            preview: all,
            expected_revision: plan.revision,
        },
        &[],
    )
    .await
    .unwrap();
    assert!(archived.archived);
    assert!(!target.exists());
    let listing = crate::worktree::list(
        state.path(),
        &AgentPath::new(r.path().to_str().unwrap()).unwrap(),
        &[],
    )
    .await
    .unwrap()
    .1;
    let info = listing
        .iter()
        .find(|e| e.id == w.worktree.id)
        .unwrap()
        .archive
        .clone()
        .unwrap();
    assert_eq!(info.discarded_ignored_paths.len(), 3);
    crate::worktree::restore(
        state.path(),
        &RestoreWorktreeParams {
            id: w.worktree.id.clone(),
            expected_revision: info.revision,
        },
        &[],
    )
    .await
    .unwrap();
    assert_eq!(fs::read_to_string(target.join("a")).unwrap(), "edited\n");
    assert!(target.join(".gitignore").exists());
    assert!(
        !target.join("__pycache__").exists()
            && !target.join("app/__pycache__").exists()
            && !target.join("run.log").exists()
    );
}

#[tokio::test]
async fn a_redirected_recovery_parent_refuses_before_any_target_or_temp_is_changed() {
    let source = repo().await;
    let target = repo().await;
    let state = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir_all(source.path().join("z/nested")).unwrap();
    fs::write(source.path().join("a"), "new a").unwrap();
    fs::write(source.path().join("z/nested/file"), "new z").unwrap();
    let (id, mut after) = snapshot::save(state.path(), source.path().to_str().unwrap(), &[])
        .await
        .unwrap();
    let before = snapshot::capture(target.path().to_str().unwrap(), &[], None)
        .await
        .unwrap();
    after.head = before.head.clone();
    after.branch = before.branch.clone();
    after.index = before.index.clone();
    crate::test_paths::directory_link(outside.path(), &target.path().join("z"));
    // The old cleanup ran before checking the current workspace. It must not
    // traverse the redirected parent even to remove a claimed stale temp.
    let file = after.files["z/nested/file"].as_ref().unwrap();
    fs::create_dir_all(outside.path().join("nested")).unwrap();
    let temp = outside
        .path()
        .join("nested")
        .join(format!(".synchord-{id}-{}", file.digest));
    fs::write(&temp, "outside sentinel").unwrap();
    let error = snapshot::apply(
        state.path(),
        &id,
        target.path().to_str().unwrap(),
        &before,
        &after,
    )
    .await
    .unwrap_err();
    assert!(error.contains("parent"), "{error}");
    assert_eq!(
        fs::read_to_string(target.path().join("a")).unwrap(),
        "base\n"
    );
    assert_eq!(fs::read_to_string(temp).unwrap(), "outside sentinel");
    assert!(!outside.path().join("nested/file").exists());
    assert_eq!(
        git(
            target.path(),
            &["status", "--porcelain", "--untracked-files=no"]
        )
        .await,
        ""
    );
    // The pending recovery can be retried once the person removes the redirect.
    #[cfg(unix)]
    fs::remove_file(target.path().join("z")).unwrap();
    #[cfg(windows)]
    fs::remove_dir(target.path().join("z")).unwrap();
    snapshot::apply(
        state.path(),
        &id,
        target.path().to_str().unwrap(),
        &before,
        &after,
    )
    .await
    .unwrap();
    assert_eq!(
        fs::read_to_string(target.path().join("a")).unwrap(),
        "new a"
    );
    assert_eq!(
        fs::read_to_string(target.path().join("z/nested/file")).unwrap(),
        "new z"
    );
    assert_eq!(
        fs::read_to_string(
            outside
                .path()
                .join("nested")
                .join(format!(".synchord-{id}-{}", file.digest))
        )
        .unwrap(),
        "outside sentinel"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn windows_unsafe_manifest_names_modes_and_aliases_refuse_before_mutation() {
    let target = repo().await;
    let state = tempfile::tempdir().unwrap();
    let (id, before) = snapshot::save(state.path(), target.path().to_str().unwrap(), &[])
        .await
        .unwrap();
    for name in [
        "a:stream",
        ".git/config",
        "dir\\.git\\config",
        "name.",
        "name ",
        "NUL.txt",
        "COM¹",
        "GIT~1/config",
    ] {
        let mut after = before.clone();
        after.files.insert(name.into(), before.files["a"].clone());
        assert!(
            snapshot::apply(
                state.path(),
                &id,
                target.path().to_str().unwrap(),
                &before,
                &after
            )
            .await
            .is_err(),
            "{name}"
        );
        assert_eq!(
            fs::read_to_string(target.path().join("a")).unwrap(),
            "base\n"
        );
    }
    let mut after = before.clone();
    after.files.insert("A".into(), before.files["a"].clone());
    let error = snapshot::apply(
        state.path(),
        &id,
        target.path().to_str().unwrap(),
        &before,
        &after,
    )
    .await
    .unwrap_err();
    assert!(error.contains("alias"), "{error}");
    after = before.clone();
    after.files.get_mut("a").unwrap().as_mut().unwrap().mode = "120000".into();
    let error = snapshot::apply(
        state.path(),
        &id,
        target.path().to_str().unwrap(),
        &before,
        &after,
    )
    .await
    .unwrap_err();
    assert!(error.contains("symbolic links"), "{error}");
    assert_eq!(
        fs::read_to_string(target.path().join("a")).unwrap(),
        "base\n"
    );
    assert_eq!(git(target.path(), &["status", "--porcelain"]).await, "");
}
