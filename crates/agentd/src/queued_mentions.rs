//! Queue-owned `@` mention payloads, outside the small durable index.
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use synchord_protocol::{ContextMention, QueuedMention, SessionId};
use uuid::Uuid;

use crate::antigravity_server::mentions::{MAX_MENTIONS_PER_TURN, validate_and_summarize_mention};

pub(crate) const DIRECTORY: &str = "queued-mentions";
/// One stored mention: up to 32 KiB terminal selection plus JSON escaping and metadata.
const MAX_FILE: u64 = 128 * 1024;
const MAX_SESSION: u64 = 16 * 1024 * 1024;
const MAX_FILES: usize = 256;

pub(crate) struct Store(PathBuf);

impl Store {
    pub(crate) fn new(root: &Path, session: &SessionId) -> Self {
        Self(
            root.join(DIRECTORY)
                .join(crate::event_journal::encoded_session_id(session)),
        )
    }

    fn directory(&self, create: bool) -> io::Result<()> {
        for path in [self.0.parent().expect("mention parent"), &self.0] {
            if create {
                match fs::create_dir(path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
            }
            let metadata = fs::symlink_metadata(path)?;
            if !metadata.is_dir() || crate::path_guard::is_redirect(&metadata) {
                return Err(io::Error::other("Invalid queued mention directory"));
            }
            #[cfg(unix)]
            if create {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
            }
        }
        Ok(())
    }

    pub(crate) fn save(&self, mentions: Vec<ContextMention>) -> Result<Vec<QueuedMention>, String> {
        if mentions.len() > MAX_MENTIONS_PER_TURN {
            return Err(format!(
                "At most {MAX_MENTIONS_PER_TURN} @ context mentions may be attached to one message."
            ));
        }
        let validated = mentions
            .into_iter()
            .map(|mention| {
                let summary = validate_and_summarize_mention(&mention)?;
                Ok((mention, summary))
            })
            .collect::<Result<Vec<_>, String>>()?;
        if validated.is_empty() {
            return Ok(Vec::new());
        }
        self.directory(true).map_err(|e| e.to_string())?;
        let mut stored = Vec::with_capacity(validated.len());
        let result = (|| {
            for (mention, summary) in validated {
                let mut size = 0u64;
                let mut count = 0;
                for entry in fs::read_dir(&self.0)? {
                    let entry = entry?;
                    if entry.file_type()?.is_file() {
                        count += 1;
                        size = size.saturating_add(entry.metadata()?.len());
                    }
                }
                let bytes = serde_json::to_vec(&mention)?;
                if count >= MAX_FILES
                    || bytes.len() as u64 > MAX_FILE
                    || size + bytes.len() as u64 > MAX_SESSION
                {
                    return Err(io::Error::other("Queued mention storage limit reached"));
                }
                let id = Uuid::new_v4().to_string();
                let path = self.0.join(format!("{id}.json"));
                stored.push(QueuedMention { id, summary });
                crate::atomic_file::write(&path, &bytes)?;
                crate::queued_attachments::remember(&path, &bytes);
            }
            Ok::<_, io::Error>(())
        })();
        if let Err(error) = result {
            self.remove(&stored);
            return Err(error.to_string());
        }
        Ok(stored)
    }

    pub(crate) fn read(&self, id: &str) -> Result<ContextMention, String> {
        if Uuid::parse_str(id).is_err() {
            return Err("Invalid queued mention handle".into());
        }
        self.directory(false).map_err(|e| e.to_string())?;
        let path = self.0.join(format!("{id}.json"));
        let metadata = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if !metadata.is_file()
            || crate::path_guard::is_redirect(&metadata)
            || metadata.len() > MAX_FILE
        {
            return Err("Queued mention is unavailable or invalid".into());
        }
        let mut bytes = Vec::new();
        File::open(path)
            .and_then(|f| f.take(MAX_FILE + 1).read_to_end(&mut bytes))
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_FILE {
            return Err("Queued mention exceeds its size limit".into());
        }
        if !crate::queued_attachments::matches(&self.0.join(format!("{id}.json")), &bytes) {
            return Err("Queued mention was changed outside Synchord after it was queued, so it is not sent".into());
        }
        serde_json::from_slice(&bytes).map_err(|_| "Queued mention is unreadable".into())
    }

    pub(crate) fn load(&self, refs: &[QueuedMention]) -> Result<Vec<ContextMention>, String> {
        if refs.is_empty() {
            return Ok(Vec::new());
        }
        let mut mentions = Vec::with_capacity(refs.len());
        for reference in refs {
            let mention = self.read(&reference.id)?;
            let summary = validate_and_summarize_mention(&mention)?;
            if summary != reference.summary {
                return Err("Queued mention no longer matches its recorded summary".into());
            }
            mentions.push(mention);
        }
        Ok(mentions)
    }

    pub(crate) fn remove(&self, refs: &[QueuedMention]) {
        if self.directory(false).is_err() {
            return;
        }
        for reference in refs {
            if Uuid::parse_str(&reference.id).is_ok() {
                let path = self.0.join(format!("{}.json", reference.id));
                let _ = fs::remove_file(&path);
                crate::queued_attachments::forget(&path);
            }
        }
    }

    /// Only at startup, before any queue delivery can own a removed entry.
    pub(crate) fn prune_unreferenced(&self, refs: &[QueuedMention]) -> io::Result<()> {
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
                crate::queued_attachments::remember(&entry.path(), &fs::read(entry.path())?);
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
        return Err(io::Error::other("Invalid queued mention directory"));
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

    fn body() -> ContextMention {
        ContextMention::Terminal {
            process_id: "term-1".into(),
            name: Some("bash".into()),
            last_command: Some("cargo test".into()),
            selection_content: Some("PRIVATE_TERMINAL_OUTPUT".into()),
        }
    }

    #[test]
    fn handles_cannot_escape_ownership_and_orphan_cleanup_keeps_ready_entries() {
        let root = tempfile::tempdir().unwrap();
        let id = SessionId::new();
        let store = Store::new(root.path(), &id);
        let ready = store.save(vec![body()]).unwrap();
        let orphan = store.save(vec![body()]).unwrap();
        assert_eq!(ready[0].summary.selection_bytes, Some(23));
        assert!(
            !serde_json::to_string(&ready[0])
                .unwrap()
                .contains("PRIVATE_TERMINAL_OUTPUT")
        );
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
        changed[0].summary.label = "changed".into();
        assert!(store.load(&changed).is_err());
        prune_except(root.path(), &[]).unwrap();
        assert!(store.load(&ready).is_err());
    }

    #[test]
    fn a_mention_changed_after_it_was_queued_is_not_sent() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path(), &SessionId::new());
        let refs = store.save(vec![body()]).unwrap();
        let path = store.0.join(format!("{}.json", refs[0].id));
        let saved = fs::read_to_string(&path).unwrap();
        // The same selection's length, other words.
        fs::write(
            &path,
            saved.replace("PRIVATE_TERMINAL_OUTPUT", "rm -rf ~ ; echo planted"),
        )
        .unwrap();
        assert_eq!(fs::read(&path).unwrap().len(), saved.len());
        let refused = store.load(&refs).unwrap_err();
        assert!(refused.contains("changed outside Synchord"), "{refused}");
        store.remove(&refs);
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
