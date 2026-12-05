//! What every editor of an Agent's settings files shares: one change to a
//! file at a time, and a local settings file kept out of the repository.
//!
//! Each change reads the whole file, changes one thing and writes it back.
//! Requests run as tasks of their own, so two arriving together each read
//! the file before the other wrote it and the later write dropped the
//! earlier's change: twelve keys written to Claude Code's settings at once
//! lost four to eleven of them a round, every request answering success
//! (review round 19). `editing` makes such changes to one file one after
//! another within this service; a change Claude Code or Grok Build makes to
//! the file itself is not ordered by it.
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, PoisonError, Weak},
    time::Duration,
};

/// Claude Code's local settings, from the folder they apply to.
pub(crate) const CLAUDE_LOCAL: &str = ".claude/settings.local.json";
const GIT_LIMIT: Duration = Duration::from_secs(5);

static EDITS: LazyLock<Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// `edit` run while no other change to the file at `path` is: its reading,
/// changing and writing back are one step for every other editor here.
pub(crate) fn editing<T>(path: &Path, edit: impl FnOnce() -> T) -> T {
    let file = {
        let mut files = EDITS.lock().unwrap_or_else(PoisonError::into_inner);
        files.retain(|_, file| file.strong_count() > 0);
        let key = identity(path);
        match files.get(&key).and_then(Weak::upgrade) {
            Some(file) => file,
            None => {
                let file = Arc::new(Mutex::new(()));
                files.insert(key, Arc::downgrade(&file));
                file
            }
        }
    };
    let _one_at_a_time = file.lock().unwrap_or_else(PoisonError::into_inner);
    edit()
}

/// One name for a file however it was reached: through its folder's links,
/// or through its own when it is one, as a linked instruction file is
/// written through to the file it names.
fn identity(path: &Path) -> PathBuf {
    if let Ok(path) = fs::canonicalize(path) {
        return path;
    }
    match (path.parent(), path.file_name()) {
        (Some(folder), Some(name)) => fs::canonicalize(folder)
            .map(|folder| folder.join(name))
            .unwrap_or_else(|_| path.to_path_buf()),
        _ => path.to_path_buf(),
    }
}

pub(crate) async fn git(workspace: &Path, args: &[&str]) -> Option<(i32, String)> {
    let mut command =
        crate::git::own::command_with(crate::git::own::program(), workspace, args, GIT_LIMIT, &[])
            .await
            .ok()?;
    let output = tokio::time::timeout(
        GIT_LIMIT,
        crate::process_tree::capture(command.stdin(std::process::Stdio::null())),
    )
    .await
    .ok()?
    .ok()?;
    Some((
        output.status.code()?,
        String::from_utf8_lossy(&output.stdout).trim().to_owned(),
    ))
}

/// Whether Git keeps the local settings out of the workspace's repository;
/// nothing outside one.
pub(crate) async fn ignored_by_git(workspace: &Path) -> Option<bool> {
    match git(workspace, &["check-ignore", "-q", "--", CLAUDE_LOCAL]).await? {
        (0, _) => Some(true),
        (1, _) => Some(false),
        _ => None,
    }
}

/// The local settings of `workspace`, just created, kept out of its
/// repository as Claude Code keeps the local settings it creates -- here
/// only for this checkout, in `info/exclude`. Nothing when Git already
/// ignores them or the folder is in no repository.
pub(crate) async fn keep_local_out_of_git(workspace: &Path) {
    if ignored_by_git(workspace).await == Some(false) {
        keep_out_of_git(workspace).await;
    }
}

async fn keep_out_of_git(workspace: &Path) {
    let Some((0, exclude)) = git(workspace, &["rev-parse", "--git-path", "info/exclude"]).await
    else {
        return;
    };
    let exclude = workspace.join(exclude);
    // Its patterns are the person's, in whatever bytes they wrote them: read
    // as text, a file with one byte that is not UTF-8 was taken for empty and
    // replaced by this one line. One that cannot be read is left alone.
    let mut bytes = match fs::read(&exclude) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(_) => return,
    };
    if !bytes.is_empty() && !bytes.ends_with(b"\n") {
        bytes.push(b'\n');
    }
    // Its patterns are anchored at the repository's root, so a workspace in
    // a folder of it names the file from there.
    let prefix = match git(workspace, &["rev-parse", "--show-prefix"]).await {
        Some((0, prefix)) if !prefix.is_empty() && !prefix.ends_with('/') => format!("{prefix}/"),
        Some((0, prefix)) => prefix,
        _ => String::new(),
    };
    bytes.extend_from_slice(format!("/{prefix}{CLAUDE_LOCAL}").as_bytes());
    bytes.push(b'\n');
    if let Some(folder) = exclude.parent() {
        let _ = fs::create_dir_all(folder);
    }
    let _ = crate::claude_settings::replace_file(&exclude, &bytes);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn changes_to_one_file_wait_for_each_other_and_to_others_do_not() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("settings.json");
        fs::write(&file, "{}").unwrap();
        let inside = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..8)
            .map(|index| {
                let (inside, most) = (inside.clone(), most.clone());
                // The same file by two names: through `.` and directly.
                let path = if index % 2 == 0 {
                    file.clone()
                } else {
                    root.path().join(".").join("settings.json")
                };
                std::thread::spawn(move || {
                    editing(&path, || {
                        let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
                        most.fetch_max(now, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(20));
                        inside.fetch_sub(1, Ordering::SeqCst);
                    })
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(most.load(Ordering::SeqCst), 1);

        // Another file is changed meanwhile.
        let other = root.path().join("other.json");
        editing(&file, || editing(&other, || ()));
        // A file not there yet is one file too, before and after it is.
        let fresh = root.path().join("fresh.json");
        let before = identity(&fresh);
        fs::write(&fresh, "{}").unwrap();
        assert_eq!(identity(&fresh), before);
    }
}
