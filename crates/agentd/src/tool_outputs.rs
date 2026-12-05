//! Whole command outputs live outside the bounded transcript, owned by the
//! session and tool id. The RPC accepts neither a path nor a vendor reference.
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use synchord_protocol::{SessionId, ToolCallId, ToolOutputPage};

pub(crate) const DIRECTORY: &str = "tool-outputs";
const PAGE_BYTES: usize = 32 * 1024;
const MAX_SESSION_BYTES: u64 = 256 * 1024 * 1024;
const MAX_OUTPUTS: usize = 512;

#[derive(Clone)]
pub(crate) struct ToolOutputStore {
    directory: PathBuf,
}

impl ToolOutputStore {
    pub(crate) fn new(root: &Path, session: &SessionId) -> Self {
        Self {
            directory: root
                .join(DIRECTORY)
                .join(crate::event_journal::encoded_session_id(session)),
        }
    }

    fn path(&self, tool: &ToolCallId) -> PathBuf {
        self.directory
            .join(format!("{}.txt", URL_SAFE_NO_PAD.encode(tool.as_str())))
    }

    /// Replace an authoritative final output, including an empty string.
    pub(crate) fn replace(&self, tool: &ToolCallId, text: &str) -> io::Result<()> {
        self.write(tool, text.as_bytes(), false)
    }

    /// Append only to an output the adapter has already started tracking.
    pub(crate) fn append(&self, tool: &ToolCallId, text: &str) -> io::Result<()> {
        self.write(tool, text.as_bytes(), true)
    }

    fn write(&self, tool: &ToolCallId, bytes: &[u8], append: bool) -> io::Result<()> {
        let path = self.checked_path(tool, bytes.len() as u64, append)?;
        if !append {
            return crate::atomic_file::write(&path, bytes);
        }
        if bytes.is_empty() {
            return Ok(());
        }
        let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        crate::atomic_file::replace(&temporary, &path, |file| {
            // Stream the existing output rather than keeping up to 256 MiB
            // in memory. A crash never exposes a partial UTF-8 append.
            io::copy(&mut File::open(&path)?, file)?;
            crate::atomic_file::write_bytes(file, bytes, &path)
        })
    }

    fn checked_path(
        &self,
        tool: &ToolCallId,
        added_bytes: u64,
        append: bool,
    ) -> io::Result<PathBuf> {
        private_directory(self.directory.parent().expect("outputs parent"))?;
        private_directory(&self.directory)?;
        let path = self.path(tool);
        let previous = match regular_file(&path) {
            Ok(metadata) => metadata.len(),
            Err(error) if !append && error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error),
        };
        let mut total = 0u64;
        let mut count = 0;
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                count += 1;
                total = total.saturating_add(entry.metadata()?.len());
            }
        }
        if (!path.exists() && count >= MAX_OUTPUTS)
            || total
                .saturating_sub(if append { 0 } else { previous })
                .saturating_add(added_bytes)
                > MAX_SESSION_BYTES
        {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "session output storage limit reached",
            ));
        }
        Ok(path)
    }

    pub(crate) fn remove(&self, tool: &ToolCallId) {
        let _ = fs::remove_file(self.path(tool));
    }

    pub(crate) fn copy_named(&self, other: &Self, events: &[synchord_protocol::SessionEvent]) {
        let mut copied = std::collections::HashSet::new();
        for event in events {
            if let synchord_protocol::SessionEventKind::ToolCall {
                tool_call_id,
                detail:
                    Some(synchord_protocol::ToolDetail::Command {
                        output: Some(output),
                        ..
                    }),
                ..
            } = &event.event
                && output.output_readable
                && copied.insert(tool_call_id.clone())
                && let Err(error) = other.copy_file(tool_call_id, &self.path(tool_call_id))
            {
                eprintln!("Cannot copy a fork's tool output: {error}");
            }
        }
    }

    /// Copy only a verified vendor output file, before the CLI can retire it.
    pub(crate) fn copy_file(&self, tool: &ToolCallId, source: &Path) -> io::Result<()> {
        let length = regular_file(source)?.len();
        let path = self.checked_path(tool, length, false)?;
        let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        crate::atomic_file::replace(&temporary, &path, |file| {
            // Publish the observed source prefix in one pass. Do not expose
            // empty/intermediate copies or recopy every preceding page.
            let mut source = File::open(source)?;
            let copied = io::copy(&mut source.by_ref().take(length / 2), file)?;
            #[cfg(test)]
            crate::state_crash_tests::checkpoint("half_written", &path);
            let copied = copied + io::copy(&mut source.take(length - copied), file)?;
            if copied != length {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "tool output shrank during copying",
                ));
            }
            Ok(())
        })
    }

    pub(crate) fn read(&self, tool: &ToolCallId, offset: u64) -> Result<ToolOutputPage, String> {
        self.read_page(tool, offset)
            .map_err(|error| format!("Cannot read this tool's whole output: {error}"))
    }

    fn read_page(&self, tool: &ToolCallId, offset: u64) -> io::Result<ToolOutputPage> {
        directory(self.directory.parent().expect("outputs parent"))?;
        directory(&self.directory)?;
        let path = self.path(tool);
        let length = regular_file(&path)?.len();
        if offset > length {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "output offset is past the end",
            ));
        }
        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut bytes = Vec::with_capacity(PAGE_BYTES + 4);
        file.take(PAGE_BYTES as u64 + 4).read_to_end(&mut bytes)?;
        // A page ends at a UTF-8 boundary; the next offset always advances by
        // source bytes. An arbitrary mid-character cursor is refused.
        let valid = match std::str::from_utf8(&bytes) {
            Ok(text) => text,
            Err(error) if error.valid_up_to() > 0 && error.error_len().is_none() => {
                std::str::from_utf8(&bytes[..error.valid_up_to()]).expect("valid prefix")
            }
            Err(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "output is not UTF-8 or offset splits a character",
                ));
            }
        };
        let mut size = PAGE_BYTES.min(valid.len());
        while !valid.is_char_boundary(size) {
            size -= 1;
        }
        let text = &valid[..size];
        let next_offset = offset + size as u64;
        Ok(ToolOutputPage {
            text: text.to_owned(),
            next_offset,
            end: next_offset == length,
        })
    }
}

fn regular_file(path: &Path) -> io::Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || crate::path_guard::is_redirect(&metadata) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "output must be a regular file",
        ));
    }
    Ok(metadata)
}

fn directory(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || crate::path_guard::is_redirect(&metadata) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "output directory must not be a symlink",
        ));
    }
    Ok(())
}

fn private_directory(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    directory(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> io::Result<()> {
    let root = root.join(DIRECTORY);
    match directory(&root) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let retained: Vec<_> = retained
        .iter()
        .map(crate::event_journal::encoded_session_id)
        .collect();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && !retained.iter().any(|id| entry.file_name() == id.as_str())
        {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_reassemble_unicode_after_reopening_and_sessions_are_isolated() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new();
        let tool = ToolCallId::parse("command").unwrap();
        let output = format!("BEGIN{}END", "日志🌱\n".repeat(20_000));
        let store = ToolOutputStore::new(root.path(), &session);
        store.replace(&tool, &output).unwrap();
        let store = ToolOutputStore::new(root.path(), &session);
        let mut offset = 0;
        let mut text = String::new();
        loop {
            let page = store.read(&tool, offset).unwrap();
            text.push_str(&page.text);
            assert!(page.next_offset > offset);
            offset = page.next_offset;
            if page.end {
                break;
            }
        }
        assert_eq!(text, output);
        assert_eq!(offset, output.len() as u64);
        assert!(store.read(&tool, 7).is_err());
        assert!(store.read(&tool, offset + 1).is_err());
        assert!(
            ToolOutputStore::new(root.path(), &SessionId::new())
                .read(&tool, 0)
                .is_err()
        );
        store.replace(&tool, "").unwrap();
        assert!(store.read(&tool, 0).unwrap().end);
        prune_except(root.path(), &[]).unwrap();
        assert!(store.read(&tool, 0).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn output_symlinks_are_refused_and_files_are_private() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir().unwrap();
        let store = ToolOutputStore::new(root.path(), &SessionId::new());
        let tool = ToolCallId::parse("command").unwrap();
        store.replace(&tool, "output").unwrap();
        assert_eq!(
            fs::metadata(store.path(&tool))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        fs::remove_file(store.path(&tool)).unwrap();
        symlink(root.path().join("outside"), store.path(&tool)).unwrap();
        assert!(store.replace(&tool, "must not write").is_err());
        assert!(store.read(&tool, 0).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_output_storage_never_follows_a_junction() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let store = ToolOutputStore::new(root.path(), &SessionId::new());
        let tool = ToolCallId::parse("command").unwrap();
        store.replace(&tool, "original").unwrap();
        fs::remove_file(store.path(&tool)).unwrap();
        fs::remove_dir(&store.directory).unwrap();
        fs::write(outside.path().join("sentinel"), "outside").unwrap();
        crate::test_paths::directory_link(outside.path(), &store.directory);
        assert!(store.replace(&tool, "bad").is_err());
        assert!(store.read(&tool, 0).is_err());
        assert_eq!(
            fs::read_to_string(outside.path().join("sentinel")).unwrap(),
            "outside"
        );
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
    }
}

#[cfg(test)]
#[test]
fn output_replacement_survives_process_kills() {
    crate::state_crash_tests::file(|root, generation| {
        let session = serde_json::from_str("\"00000000-0000-4000-8000-000000000001\"").unwrap();
        let tool = serde_json::from_str("\"output-crash-fixture\"").unwrap();
        let store = ToolOutputStore::new(root, &session);
        store.replace(&tool, &generation.repeat(16 * 1024)).unwrap();
        store.path(&tool)
    });
}

#[cfg(test)]
#[test]
fn output_appends_survive_process_kills() {
    let current = std::thread::current();
    let test = current.name().unwrap();
    let session = serde_json::from_str("\"00000000-0000-4000-8000-000000000001\"").unwrap();
    let tool = serde_json::from_str("\"output-crash-fixture\"").unwrap();
    let extra = "追加\n".repeat(16 * 1024);
    if let Some(root) = crate::state_crash_tests::child_root(test) {
        ToolOutputStore::new(&root, &session)
            .append(&tool, &extra)
            .unwrap();
        panic!("append never reached checkpoint");
    }
    let _serial = crate::state_crash_tests::serial();
    let root = tempfile::tempdir().unwrap();
    let store = ToolOutputStore::new(root.path(), &session);
    let before = "旧输出\n".repeat(16 * 1024);
    let after = before.clone() + &extra;
    for _ in 0..4 {
        for phase in ["half_written", "before_replace", "after_replace"] {
            store.replace(&tool, &before).unwrap();
            crate::state_crash_tests::kill_at(root.path(), &store.path(&tool), phase, test);
            assert_eq!(
                &fs::read_to_string(store.path(&tool)).unwrap(),
                if phase == "after_replace" {
                    &after
                } else {
                    &before
                }
            );
        }
    }
    eprintln!("output append: 12 kills, 8 old / 4 new");
}

#[cfg(test)]
#[test]
fn output_copies_survive_process_kills() {
    crate::state_crash_tests::file(|root, generation| {
        let session = SessionId::parse("00000000-0000-4000-8000-000000000001").unwrap();
        let tool = ToolCallId::parse("output-copy-crash-fixture").unwrap();
        let store = ToolOutputStore::new(root, &session);
        let source = root.join("vendor-output.txt");
        fs::write(&source, generation.repeat(16 * 1024)).unwrap();
        store.copy_file(&tool, &source).unwrap();
        store.path(&tool)
    });
}
