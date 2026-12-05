//! Keep import provenance outside state.json. Older schema-v1 services deny
//! unknown identity fields and would quarantine that entire index otherwise.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use synchord_protocol::{NativeSessionIdentity, SessionId};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    schema_version: u32,
    session_id: SessionId,
    identity: NativeSessionIdentity,
}

pub(crate) const DIRECTORY: &str = "native-origins";

fn path(root: &Path, session: &SessionId) -> PathBuf {
    root.join(DIRECTORY).join(format!(
        "{}.json",
        crate::event_journal::encoded_session_id(session)
    ))
}

pub(crate) fn is_absent(root: &Path, session: &SessionId) -> bool {
    let record = path(root, session);
    [record.with_extension("removed"), record]
        .iter()
        .all(|path| {
            fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        })
}

pub(crate) fn read(root: &Path, session: &SessionId) -> Option<NativeSessionIdentity> {
    let mut bytes = Vec::new();
    fs::File::open(path(root, session))
        .ok()?
        .take(8193)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 8192 {
        return None;
    }
    let record: Record = serde_json::from_slice(&bytes).ok()?;
    if record.schema_version != 1 || record.session_id != *session {
        return None;
    }
    super::validate_identity(&record.identity).ok()?;
    Some(record.identity)
}

/// Called only for a fresh identity, before the index commits it. A crash can
/// leave an orphan sidecar, but never a visible half-imported conversation.
pub(crate) fn create(
    root: &Path,
    session: &SessionId,
    identity: &NativeSessionIdentity,
) -> io::Result<()> {
    let target = path(root, session);
    fs::create_dir_all(target.parent().expect("origin directory"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            target.parent().expect("origin directory"),
            fs::Permissions::from_mode(0o700),
        )?;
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
            identity: identity.clone(),
        })?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        #[cfg(unix)]
        fs::File::open(target.parent().expect("origin directory"))?.sync_all()?;
        Ok(())
    })();
    drop(file);
    if result.is_err() {
        let _ = fs::remove_file(target);
    }
    result
}

pub(crate) fn remove(root: &Path, session: &SessionId) {
    let _ = fs::remove_file(path(root, session));
    let _ = fs::remove_file(path(root, session).with_extension(CUTOFF));
}

/// The original's own last-change mark when this copy was made (its
/// `updatedAt`), kept beside the origin so that an older service, which
/// denies unknown fields in it, still reads the origin.
const CUTOFF: &str = "cutoff";

pub(crate) fn record_cutoff(root: &Path, session: &SessionId, mark: &str) -> io::Result<()> {
    if mark.is_empty() || mark.len() > 256 {
        return Ok(());
    }
    let target = path(root, session).with_extension(CUTOFF);
    fs::create_dir_all(target.parent().expect("origin directory"))?;
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&target)?;
    file.write_all(mark.as_bytes())?;
    file.sync_all()
}

pub(crate) fn cutoff(root: &Path, session: &SessionId) -> Option<String> {
    let mut bytes = Vec::new();
    fs::File::open(path(root, session).with_extension(CUTOFF))
        .ok()?
        .take(257)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= 256)
        .then(|| String::from_utf8(bytes).ok())
        .flatten()
        .filter(|mark| !mark.is_empty())
}

/// Persist intent before the native write. A crash or ambiguous native error
/// must not allow replacement of a saved conversation with a fresh identity.
pub(crate) fn mark_removed(root: &Path, session: &SessionId) -> io::Result<()> {
    mark(root, session, REMOVED).map(|_| ())
}

const REMOVED: &[u8] =
    b"Native history removal requested; preserve the saved conversation as read-only.\n";
const PURGED: &[u8] = b"Claude Code purge of this conversation's folder requested; preserve the saved conversation as read-only.\n";

/// The same mark, for a purge of Claude Code's local data of the folder the
/// conversation runs in. An older service reads it as a removal: read-only
/// all the same. Whether this call made it, so a purge that did not happen
/// takes back only its own.
pub(crate) fn mark_purged(root: &Path, session: &SessionId) -> io::Result<bool> {
    mark(root, session, PURGED)
}

/// Take back a purge mark this service made, when the native record is
/// still there after all.
pub(crate) fn unmark_purged(root: &Path, session: &SessionId) -> io::Result<()> {
    let target = path(root, session).with_extension("removed");
    if note(&target).as_deref() == Some(PURGED) {
        fs::remove_file(target)?;
    }
    Ok(())
}

fn mark(root: &Path, session: &SessionId, text: &[u8]) -> io::Result<bool> {
    let target = path(root, session).with_extension("removed");
    fs::create_dir_all(target.parent().expect("origin directory"))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = match options.open(&target) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(error) => return Err(error),
    };
    file.write_all(text)?;
    file.sync_all()?;
    #[cfg(unix)]
    fs::File::open(target.parent().expect("origin directory"))?.sync_all()?;
    Ok(true)
}

fn note(path: &Path) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(1024)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

pub(crate) fn removed_reason(root: &Path, session: &SessionId) -> Option<String> {
    let target = path(root, session).with_extension("removed");
    fs::symlink_metadata(&target).ok()?;
    if note(&target).as_deref() == Some(PURGED) {
        return Some(PURGED_REASON.into());
    }
    Some("Removal of this conversation's native history was requested. Its saved Synchord record is read-only; it cannot be resumed or replaced. If removal failed, retry deletion from the server history.".into())
}

pub(crate) const PURGED_REASON: &str = "Claude Code's local data for this conversation's folder was purged, and its native record of this conversation with it. Its saved Synchord record is read-only; it cannot be resumed or replaced.";

pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> io::Result<()> {
    let directory = root.join(DIRECTORY);
    if !directory.exists() {
        return Ok(());
    }
    let keep = retained
        .iter()
        .flat_map(|id| {
            [
                path(root, id),
                path(root, id).with_extension("removed"),
                path(root, id).with_extension(CUTOFF),
            ]
        })
        .collect::<std::collections::HashSet<_>>();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && entry
                .path()
                .extension()
                .is_some_and(|ext| ext == "json" || ext == "removed" || ext == CUTOFF)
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
    fn a_purge_mark_reads_as_such_and_only_it_is_taken_back() {
        let root = tempfile::tempdir().unwrap();
        let purged = SessionId::new();
        let removed = SessionId::new();
        assert!(mark_purged(root.path(), &purged).unwrap());
        assert!(!mark_purged(root.path(), &purged).unwrap(), "made once");
        assert_eq!(
            removed_reason(root.path(), &purged).as_deref(),
            Some(PURGED_REASON)
        );
        assert!(!is_absent(root.path(), &purged));
        mark_removed(root.path(), &removed).unwrap();
        assert!(!mark_purged(root.path(), &removed).unwrap());
        unmark_purged(root.path(), &removed).unwrap();
        assert!(
            removed_reason(root.path(), &removed).is_some_and(|reason| reason != PURGED_REASON),
            "a removal's mark is not a purge's to take back"
        );
        unmark_purged(root.path(), &purged).unwrap();
        assert!(removed_reason(root.path(), &purged).is_none());
    }
}
