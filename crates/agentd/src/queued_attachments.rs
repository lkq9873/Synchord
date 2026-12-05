//! Queue-owned bodies, outside the small durable index and event journals.
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use synchord_protocol::{QueuedAttachment, SessionId, TurnAttachment};
use uuid::Uuid;

pub(crate) const DIRECTORY: &str = "queued-attachments";
/// One stored attachment: an 8 MiB file as base64, with room for its JSON.
const MAX_FILE: u64 = 12 * 1024 * 1024;
const MAX_SESSION: u64 = 192 * 1024 * 1024;
const MAX_FILES: usize = 128;

/// Each queued body as this service wrote it, or found it when its store
/// opened: a SHA-256 by file. A queued message is sent later by itself, and
/// a body changed in between (the same name, kind and size, other content)
/// is not sent. Queued `@` mentions keep theirs here too.
static KNOWN: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<PathBuf, [u8; 32]>>> =
    std::sync::LazyLock::new(Default::default);

fn known() -> std::sync::MutexGuard<'static, std::collections::HashMap<PathBuf, [u8; 32]>> {
    KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    out.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref());
    out
}

pub(crate) fn remember(path: &Path, bytes: &[u8]) {
    known().insert(path.to_path_buf(), digest(bytes));
}

pub(crate) fn forget(path: &Path) {
    known().remove(path);
}

/// Whether `bytes` are the body this service knows at `path`; one it does
/// not know was not queued by it.
pub(crate) fn matches(path: &Path, bytes: &[u8]) -> bool {
    known().get(path) == Some(&digest(bytes))
}

pub(crate) struct Store(PathBuf);

impl Store {
    pub(crate) fn new(root: &Path, session: &SessionId) -> Self {
        Self(
            root.join(DIRECTORY)
                .join(crate::event_journal::encoded_session_id(session)),
        )
    }

    fn directory(&self, create: bool) -> io::Result<()> {
        for path in [self.0.parent().expect("attachment parent"), &self.0] {
            if create {
                match fs::create_dir(path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
            }
            let metadata = fs::symlink_metadata(path)?;
            if !metadata.is_dir() || crate::path_guard::is_redirect(&metadata) {
                return Err(io::Error::other("Invalid queued attachment directory"));
            }
            #[cfg(unix)]
            if create {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
            }
        }
        Ok(())
    }

    pub(crate) fn save(
        &self,
        attachments: Vec<TurnAttachment>,
    ) -> Result<Vec<QueuedAttachment>, String> {
        let prepared = crate::attachments::PreparedTurn::with_skill("".into(), attachments, None)?;
        self.directory(true).map_err(|e| e.to_string())?;
        let summaries = prepared.summaries();
        let mut stored = Vec::new();
        let result = (|| {
            for (attachment, summary) in prepared.attachments.into_iter().zip(summaries) {
                let mut size = 0u64;
                let mut count = 0;
                for entry in fs::read_dir(&self.0)? {
                    let entry = entry?;
                    if entry.file_type()?.is_file() {
                        count += 1;
                        size = size.saturating_add(entry.metadata()?.len());
                    }
                }
                let bytes = serde_json::to_vec(&attachment)?;
                if count >= MAX_FILES
                    || bytes.len() as u64 > MAX_FILE
                    || size + bytes.len() as u64 > MAX_SESSION
                {
                    return Err(io::Error::other("Queued attachment storage limit reached"));
                }
                let id = Uuid::new_v4().to_string();
                let path = self.0.join(format!("{id}.json"));
                stored.push(QueuedAttachment { id, summary });
                crate::atomic_file::write(&path, &bytes)?;
                remember(&path, &bytes);
            }
            Ok::<_, io::Error>(())
        })();
        if let Err(error) = result {
            self.remove(&stored);
            return Err(error.to_string());
        }
        Ok(stored)
    }

    pub(crate) fn read(&self, id: &str) -> Result<TurnAttachment, String> {
        if Uuid::parse_str(id).is_err() {
            return Err("Invalid queued attachment handle".into());
        }
        self.directory(false).map_err(|e| e.to_string())?;
        let path = self.0.join(format!("{id}.json"));
        let metadata = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if !metadata.is_file()
            || crate::path_guard::is_redirect(&metadata)
            || metadata.len() > MAX_FILE
        {
            return Err("Queued attachment is unavailable or invalid".into());
        }
        let mut bytes = Vec::new();
        File::open(path)
            .and_then(|f| f.take(MAX_FILE + 1).read_to_end(&mut bytes))
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_FILE {
            return Err("Queued attachment exceeds its size limit".into());
        }
        if !matches(&self.0.join(format!("{id}.json")), &bytes) {
            return Err("Queued attachment was changed outside Synchord after it was queued, so it is not sent".into());
        }
        serde_json::from_slice(&bytes).map_err(|_| "Queued attachment is unreadable".into())
    }

    pub(crate) fn load(&self, refs: &[QueuedAttachment]) -> Result<Vec<TurnAttachment>, String> {
        let attachments = refs
            .iter()
            .map(|r| self.read(&r.id))
            .collect::<Result<Vec<_>, _>>()?;
        if !attachments.is_empty() {
            let prepared =
                crate::attachments::PreparedTurn::with_skill("".into(), attachments.clone(), None)?;
            if prepared.summaries() != refs.iter().map(|r| r.summary.clone()).collect::<Vec<_>>() {
                return Err("Queued attachment no longer matches its recorded summary".into());
            }
        }
        Ok(attachments)
    }

    pub(crate) fn remove(&self, refs: &[QueuedAttachment]) {
        if self.directory(false).is_err() {
            return;
        }
        for reference in refs {
            if Uuid::parse_str(&reference.id).is_ok() {
                let path = self.0.join(format!("{}.json", reference.id));
                let _ = fs::remove_file(&path);
                forget(&path);
            }
        }
    }

    /// Only at startup, before any queue delivery can own a removed entry.
    pub(crate) fn prune_unreferenced(&self, refs: &[QueuedAttachment]) -> io::Result<()> {
        if !self.0.exists() {
            return Ok(());
        }
        self.directory(false)?;
        for entry in fs::read_dir(&self.0)? {
            let entry = entry?;
            let name = entry.file_name();
            if !refs
                .iter()
                .any(|r| name == format!("{}.json", r.id).as_str())
                && !entry.file_type()?.is_dir()
            {
                fs::remove_file(entry.path())?;
            } else if entry.file_type()?.is_file() && entry.metadata()?.len() <= MAX_FILE {
                // What the queue holds as this service opens it is what it sends.
                remember(&entry.path(), &fs::read(entry.path())?);
            }
        }
        Ok(())
    }
}

pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> io::Result<()> {
    let parent = root.join(DIRECTORY);
    if !parent.exists() {
        return Ok(());
    }
    if fs::symlink_metadata(&parent)?.file_type().is_symlink() {
        return Err(io::Error::other("Invalid queued attachment directory"));
    }
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        if !retained
            .iter()
            .any(|id| entry.file_name() == crate::event_journal::encoded_session_id(id).as_str())
        {
            if entry.file_type()?.is_dir() {
                fs::remove_dir_all(entry.path())?;
            } else {
                fs::remove_file(entry.path())?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body() -> TurnAttachment {
        TurnAttachment::Text {
            name: "note.txt".into(),
            media_type: "text/plain".into(),
            text: "private".into(),
        }
    }

    #[test]
    fn handles_cannot_escape_ownership_and_orphan_cleanup_keeps_ready_entries() {
        let root = tempfile::tempdir().unwrap();
        let id = SessionId::new();
        let store = Store::new(root.path(), &id);
        let ready = store.save(vec![body()]).unwrap();
        let orphan = store.save(vec![body()]).unwrap();
        assert!(
            Store::new(root.path(), &SessionId::new())
                .load(&ready)
                .is_err()
        );
        assert!(store.read("../../other").is_err());
        store.prune_unreferenced(&ready).unwrap();
        assert!(store.load(&orphan).is_err());
        assert_eq!(store.load(&ready).unwrap(), vec![body()]);
        let mut changed = ready.clone();
        changed[0].summary.name = "changed".into();
        assert!(store.load(&changed).is_err());
        prune_except(root.path(), &[]).unwrap();
        assert!(store.load(&ready).is_err());
    }

    #[test]
    fn a_body_changed_after_it_was_queued_is_not_sent_and_one_found_at_opening_is() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path(), &SessionId::new());
        let refs = store.save(vec![body()]).unwrap();
        let path = store.0.join(format!("{}.json", refs[0].id));
        let same_length = TurnAttachment::Text {
            name: "note.txt".into(),
            media_type: "text/plain".into(),
            text: "planted".into(),
        };
        let planted = serde_json::to_vec(&same_length).unwrap();
        assert_eq!(planted.len() as u64, fs::metadata(&path).unwrap().len());
        fs::write(&path, &planted).unwrap();
        // Its name, kind and size still match the queue's summary.
        let refused = store.load(&refs).unwrap_err();
        assert!(refused.contains("changed outside Synchord"), "{refused}");
        // As the service opens its store again, the queue holds what it finds.
        store.prune_unreferenced(&refs).unwrap();
        assert_eq!(store.load(&refs).unwrap(), vec![same_length]);
        // A body nobody queued is not sent either.
        let other = Store::new(root.path(), &SessionId::new());
        let refs = other.save(vec![body()]).unwrap();
        forget(&other.0.join(format!("{}.json", refs[0].id)));
        assert!(other.load(&refs).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn linked_directories_and_files_are_never_followed() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let store = Store::new(root.path(), &SessionId::new());
        let refs = store.save(vec![body()]).unwrap();
        let path = store.0.join(format!("{}.json", refs[0].id));
        let target = elsewhere.path().join("private.json");
        fs::write(&target, serde_json::to_vec(&body()).unwrap()).unwrap();
        fs::remove_file(&path).unwrap();
        symlink(&target, &path).unwrap();
        assert!(store.load(&refs).is_err());
        store.remove(&refs);
        assert!(target.exists());
        fs::remove_dir(&store.0).unwrap();
        symlink(elsewhere.path(), &store.0).unwrap();
        assert!(store.save(vec![body()]).is_err());
        assert!(store.prune_unreferenced(&[]).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_queue_storage_refuses_a_junction_without_writing_its_target() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let store = Store::new(root.path(), &SessionId::new());
        let refs = store.save(vec![body()]).unwrap();
        store.remove(&refs);
        fs::remove_dir(&store.0).unwrap();
        crate::test_paths::directory_link(outside.path(), &store.0);
        assert!(store.save(vec![body()]).is_err());
        assert!(store.prune_unreferenced(&[]).is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}
