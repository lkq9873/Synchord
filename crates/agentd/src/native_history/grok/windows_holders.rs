//! Find the Windows processes using this store's exact history files.

use super::{ExternalHolder, linked_subagent_records};
use crate::{path_guard::is_redirect, process_tree::ProcessTree};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Component, Path, PathBuf, Prefix},
    sync::{Mutex, Weak},
    time::{Duration, Instant},
};
use synchord_platform::Job;
use synchord_protocol::{NativeSessionSummary, native_path_identity};

const UNCHECKED: &str =
    "Synchord could not verify which processes have this Grok Build conversation open.";
pub(super) const CATALOG_UNCHECKED: &str =
    "Synchord could not check open files for some of these Grok Build conversations.";
const CATALOG_TIME: Duration = Duration::from_secs(3);
const MAX_ENTRIES_PER_CHECK: usize = 8192;

static OWN_JOBS: Mutex<Vec<Weak<Job>>> = Mutex::new(Vec::new());

/// Only conversation hosts have a registration. Terminal jobs are separate
/// even when both the terminal and the host descend from this service.
pub(crate) struct OwnHost(Weak<Job>);

impl OwnHost {
    pub(crate) fn register(process: &ProcessTree) -> Option<Self> {
        process.id()?;
        let job = process.job();
        OWN_JOBS
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(job.clone());
        Some(Self(job))
    }
}

impl Drop for OwnHost {
    fn drop(&mut self) {
        OWN_JOBS
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|job| !job.ptr_eq(&self.0));
    }
}

pub(super) fn unchecked(reason: impl std::fmt::Display) -> String {
    format!("{UNCHECKED} {reason}")
}

pub(super) fn holder(root: &Path, id: &str) -> Result<Option<ExternalHolder>, String> {
    let mut paths = session_directories(root, &HashSet::from([id])).map_err(unchecked)?;
    let directories = match paths.remove(id) {
        Some(directories) => directories,
        // A native subagent can only have a record under its parent.
        None => linked_subagent_records(root, id).map_err(unchecked)?,
    };
    if directories.is_empty() {
        return Err(unchecked(
            "Grok Build has no local directory for this history ID.",
        ));
    }
    holders_in_directories(&directories).map_err(unchecked)
}

pub(super) fn check_directories(directories: &[PathBuf]) -> Result<(), String> {
    if let Some(holder) = holders_in_directories(directories).map_err(unchecked)? {
        return Err(holder.said());
    }
    Ok(())
}

pub(super) fn mark_catalog(
    root: &Path,
    sessions: &mut [NativeSessionSummary],
    notes: &mut Vec<String>,
) {
    if sessions.is_empty() {
        return;
    }
    let ids = sessions
        .iter()
        .map(|row| row.identity.native_session_id.as_str())
        .collect();
    let started = Instant::now();
    let Ok(directories) = session_directories(root, &ids) else {
        notes.push(CATALOG_UNCHECKED.into());
        return;
    };
    let mut incomplete = false;
    for row in sessions {
        if started.elapsed() >= CATALOG_TIME {
            incomplete = true;
            break;
        }
        let Some(paths) = directories.get(&row.identity.native_session_id) else {
            incomplete = true;
            continue;
        };
        match holders_in_directories(paths) {
            Ok(holder) => row.busy = holder.is_some(),
            Err(_) => incomplete = true,
        }
    }
    if incomplete {
        notes.push(CATALOG_UNCHECKED.into());
    }
}

/// Use actual basenames in the store. This keeps an opaque CLI id from being
/// reinterpreted as a drive, DOS device name or alternate stream.
fn session_directories(
    root: &Path,
    ids: &HashSet<&str>,
) -> Result<HashMap<String, Vec<PathBuf>>, String> {
    let resolved = root.canonicalize().map_err(|error| {
        format!("The local Grok Build sessions directory is unavailable ({error}).")
    })?;
    local_directory(&resolved)?;
    let mut found = HashMap::<_, Vec<_>>::new();
    for bucket in fs::read_dir(resolved).map_err(|error| error.to_string())? {
        let bucket = bucket.map_err(|error| error.to_string())?.path();
        if !checked_metadata(&bucket)?.is_dir() {
            continue;
        }
        for entry in fs::read_dir(bucket).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let name = entry.file_name();
            if let Some(id) = name.to_str().filter(|id| ids.contains(id)) {
                found.entry(id.to_owned()).or_default().push(entry.path());
            }
        }
    }
    Ok(found)
}

fn checked_metadata(path: &Path) -> Result<fs::Metadata, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("Could not inspect {} ({error}).", path.display()))?;
    if is_redirect(&metadata) {
        return Err(format!("{} is a link or reparse point.", path.display()));
    }
    Ok(metadata)
}

fn local_directory(path: &Path) -> Result<(), String> {
    synchord_platform::require_local_directory(path).map_err(|error| {
        format!(
            "Could not verify {} is on a local Windows volume ({error}).",
            path.display()
        )
    })
}

fn holders_in_directories(directories: &[PathBuf]) -> Result<Option<ExternalHolder>, String> {
    for dir in directories {
        if !checked_metadata(dir)?.is_dir() {
            return Err(format!(
                "{} does not resolve to a session directory.",
                dir.display()
            ));
        }
        local_directory(dir)?;
    }
    let mut pending = directories.to_vec();
    let mut files = Vec::new();
    let mut visited = 0;
    while let Some(dir) = pending.pop() {
        let entries = fs::read_dir(&dir)
            .map_err(|error| format!("Could not inspect {} ({error}).", dir.display()))?;
        for entry in entries {
            let path = entry.map_err(|error| error.to_string())?.path();
            visited += 1;
            if visited > MAX_ENTRIES_PER_CHECK {
                return Err(
                    "The Grok Build history file check reached its inspection limit.".into(),
                );
            }
            let metadata = checked_metadata(&path)?;
            if metadata.is_dir() {
                pending.push(path);
            } else if metadata.is_file() {
                // Keep verbatim paths for enumeration, and hand conventional
                // drive paths to Restart Manager so it resolves the same file.
                let path = native_path_identity(&path);
                if !matches!(
                    path.components().next(),
                    Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_))
                ) {
                    return Err(format!(
                        "{} has no conventional local Windows path.",
                        path.display()
                    ));
                }
                files.push(path);
            } else {
                return Err(format!("{} is not a regular history file.", path.display()));
            }
        }
    }
    let pids = synchord_platform::file_users(&files)
        .map_err(|error| format!("Windows could not list open file holders ({error})."))?;
    let jobs: Vec<_> = OWN_JOBS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .iter()
        .filter_map(Weak::upgrade)
        .collect();
    let own = std::process::id();
    Ok(pids
        .into_iter()
        .find(|&pid| pid != own && !jobs.iter().any(|job| job.contains(pid).unwrap_or(false)))
        .map(|pid| ExternalHolder { pid }))
}
