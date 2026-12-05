//! A Claude Code fork that its CLI has not written yet.
//!
//! `--resume <source> --fork-session --session-id <fork>` writes the forked
//! transcript only when the first message is sent (Claude Code 2.1.280), so until then the new conversation relaunches with
//! those flags. The record stays outside state.json for the same reason as
//! import provenance: older schema-v1 services deny unknown identity fields.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use synchord_protocol::SessionId;

/// Where a pending fork starts: the source's native conversation, and the
/// chain entry to keep through when the fork is cut before its end.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingFork {
    pub(crate) source_native_session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) resume_at: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    schema_version: u32,
    session_id: SessionId,
    fork: PendingFork,
}

pub(crate) const DIRECTORY: &str = "pending-forks";

fn path(root: &Path, session: &SessionId) -> PathBuf {
    root.join(DIRECTORY).join(format!(
        "{}.json",
        crate::event_journal::encoded_session_id(session)
    ))
}

/// The records this service wrote, or found when its store opened, by state
/// directory and file; one found unreadable is kept as its error. A record
/// names the native conversation a new Claude Code process continues from,
/// so one that appears or changes while the service runs (another program,
/// or an Agent that can write the state directory) starts nothing.
type Known = std::collections::HashMap<PathBuf, Result<PendingFork, String>>;
static KNOWN: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<PathBuf, Known>>> =
    std::sync::LazyLock::new(Default::default);

/// This service's records for `root`, read from disk the first time.
fn known<T>(root: &Path, use_records: impl FnOnce(&mut Known) -> T) -> T {
    let mut known = KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    use_records(
        known
            .entry(root.to_path_buf())
            .or_insert_with(|| read_all(root)),
    )
}

/// What `root` holds now, each record in the file named for its conversation.
fn read_all(root: &Path) -> Known {
    let Ok(entries) = fs::read_dir(root.join(DIRECTORY)) else {
        return Known::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .map(|entry| {
            let record = read_file(&entry.path()).and_then(|record| {
                if record.schema_version != 1 || path(root, &record.session_id) != entry.path() {
                    return Err("invalid pending fork record".to_owned());
                }
                Ok(record.fork)
            });
            (entry.path(), record)
        })
        .collect()
}

fn read_file(file: &Path) -> Result<Record, String> {
    let file = fs::File::open(file).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(8193)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > 8192 {
        return Err("pending fork record exceeds 8192 bytes".into());
    }
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

/// Read afresh when a store opens `root`; kept as read, and as this service
/// writes them, while it runs.
pub(crate) fn remember_on_open(root: &Path) {
    let records = read_all(root);
    KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(root.to_path_buf(), records);
}

pub(crate) fn read_checked(
    root: &Path,
    session: &SessionId,
) -> Result<Option<PendingFork>, String> {
    known(root, |records| {
        records.get(&path(root, session)).cloned().transpose()
    })
}

pub(crate) fn read(root: &Path, session: &SessionId) -> Option<PendingFork> {
    read_checked(root, session).ok().flatten()
}

/// Called for a fresh conversation, before the index commits it.
pub(crate) fn create(root: &Path, session: &SessionId, fork: &PendingFork) -> io::Result<()> {
    let target = path(root, session);
    let directory = target.parent().expect("pending fork directory");
    fs::create_dir_all(directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&target)?;
    let result = (|| {
        let bytes = serde_json::to_vec(&Record {
            schema_version: 1,
            session_id: session.clone(),
            fork: fork.clone(),
        })?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        #[cfg(unix)]
        fs::File::open(directory)?.sync_all()?;
        Ok(())
    })();
    drop(file);
    if result.is_err() {
        let _ = fs::remove_file(&target);
    } else {
        known(root, |records| records.insert(target, Ok(fork.clone())));
    }
    result
}

pub(crate) fn remove(root: &Path, session: &SessionId) {
    let target = path(root, session);
    let _ = fs::remove_file(&target);
    known(root, |records| records.remove(&target));
}

pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> io::Result<()> {
    let keep = retained
        .iter()
        .map(|id| path(root, id))
        .collect::<std::collections::HashSet<_>>();
    known(root, |records| {
        records.retain(|file, _| keep.contains(file))
    });
    let directory = root.join(DIRECTORY);
    if !directory.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && entry.path().extension().is_some_and(|ext| ext == "json")
            && !keep.contains(&entry.path())
        {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pending_fork_round_trips_and_is_pruned_with_its_conversation() {
        let root = tempfile::tempdir().unwrap();
        let kept = SessionId::new();
        let dropped = SessionId::new();
        let fork = PendingFork {
            source_native_session_id: "source".into(),
            resume_at: Some("entry".into()),
        };
        create(root.path(), &kept, &fork).unwrap();
        create(root.path(), &dropped, &fork).unwrap();
        assert!(
            create(root.path(), &kept, &fork).is_err(),
            "never overwritten"
        );
        assert_eq!(read(root.path(), &kept), Some(fork));
        prune_except(root.path(), std::slice::from_ref(&kept)).unwrap();
        assert!(read(root.path(), &kept).is_some());
        assert!(read(root.path(), &dropped).is_none());
        remove(root.path(), &kept);
        assert!(read(root.path(), &kept).is_none());
        assert_eq!(read_checked(root.path(), &kept), Ok(None));

        // Corrupt or mismatched records surface as errors to read_checked.
        let bad = SessionId::new();
        fs::write(path(root.path(), &bad), b"{not json").unwrap();
        let wrong = SessionId::new();
        let mismatched = serde_json::to_vec(&Record {
            schema_version: 1,
            session_id: kept.clone(),
            fork: PendingFork {
                source_native_session_id: "source".into(),
                resume_at: None,
            },
        })
        .unwrap();
        fs::write(path(root.path(), &wrong), mismatched).unwrap();
        // As a store that opens now finds them.
        remember_on_open(root.path());
        assert!(read_checked(root.path(), &bad).is_err());
        assert!(read(root.path(), &bad).is_none());
        assert!(read_checked(root.path(), &wrong).is_err());
    }

    #[test]
    fn a_record_written_beside_the_service_starts_nothing_until_it_opens_again() {
        let root = tempfile::tempdir().unwrap();
        let (mine, other) = (SessionId::new(), SessionId::new());
        let fork = |source: &str| PendingFork {
            source_native_session_id: source.into(),
            resume_at: None,
        };
        let record = |session: &SessionId, source: &str| {
            serde_json::to_vec(&Record {
                schema_version: 1,
                session_id: session.clone(),
                fork: fork(source),
            })
            .unwrap()
        };
        create(root.path(), &mine, &fork("source")).unwrap();
        // Rewritten to another conversation, and one planted beside it.
        fs::write(path(root.path(), &mine), record(&mine, "planted")).unwrap();
        fs::write(path(root.path(), &other), record(&other, "planted")).unwrap();
        assert_eq!(read(root.path(), &mine), Some(fork("source")));
        assert_eq!(read_checked(root.path(), &other), Ok(None));
        // Its own removal still takes the record, written over or not.
        remove(root.path(), &mine);
        assert!(read(root.path(), &mine).is_none() && !path(root.path(), &mine).exists());
        // A store that opens now reads what is there.
        remember_on_open(root.path());
        assert_eq!(read(root.path(), &other), Some(fork("planted")));
    }
}
