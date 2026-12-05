//! Disposable, checksummed record summaries, confined to Synchord's state.
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 64 * 1024 * 1024;
static ROOT: OnceLock<PathBuf> = OnceLock::new();

pub(crate) fn initialize(state: &Path) {
    let root = state.join("usage-cache");
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let _ = fs::DirBuilder::new().mode(0o700).create(&root);
    }
    #[cfg(not(unix))]
    let _ = fs::create_dir(&root);
    if !fs::symlink_metadata(&root)
        .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
    {
        return;
    }
    #[cfg(windows)]
    if synchord_platform::ensure_private_directory(&root).is_err() {
        return;
    }
    let _ = ROOT.set(root);
}

#[derive(Default)]
pub(super) struct Disk {
    pub(super) directory: Option<PathBuf>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    version: u32,
    path: PathBuf,
    checksum: String,
    body: String,
}

fn hash(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

impl Disk {
    pub(super) const fn new() -> Self {
        Self { directory: None }
    }

    fn path(&self, namespace: &str, source: &Path) -> Option<PathBuf> {
        let directory = self.directory.as_ref().or_else(|| ROOT.get())?;
        let path = serde_json::to_vec(source).ok()?;
        Some(directory.join(format!("{namespace}-{}.json", hash(&path))))
    }

    fn entry(path: &Path) -> Option<Entry> {
        let metadata = fs::symlink_metadata(path).ok()?;
        if !metadata.is_file() || metadata.is_symlink() || metadata.len() > MAX_BYTES {
            return None;
        }
        let entry: Entry = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        (entry.version == VERSION && entry.checksum == hash(entry.body.as_bytes())).then_some(entry)
    }

    pub(super) fn load<T: DeserializeOwned>(&self, namespace: &str, source: &Path) -> Option<T> {
        let entry = Self::entry(&self.path(namespace, source)?)?;
        if entry.path != source {
            return None;
        }
        serde_json::from_str(&entry.body).ok()
    }

    /// Visit the last parser's checksummed summaries once when introducing
    /// the ledger. A cache path is never taken as a path to a native record
    /// to open. Validate its hash and namespace before trusting its payload.
    pub(super) fn prior(
        &self,
        namespace: &str,
        mut visit: impl FnMut(Option<(PathBuf, String)>),
    ) -> io::Result<()> {
        let Some(directory) = &self.directory else {
            return Ok(());
        };
        let metadata = match fs::symlink_metadata(directory) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        if !metadata.is_dir() || metadata.is_symlink() {
            return Ok(());
        }
        let prefix = format!("{namespace}-");
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(digest) = name
                .to_str()
                .and_then(|s| s.strip_prefix(&prefix))
                .and_then(|s| s.strip_suffix(".json"))
            else {
                continue;
            };
            if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            let path = entry.path();
            let cached = Self::entry(&path)
                .filter(|entry| self.path(namespace, &entry.path).as_ref() == Some(&path));
            visit(cached.map(|entry| (entry.path, entry.body)));
        }
        Ok(())
    }

    pub(super) fn save(&self, namespace: &str, source: &Path, kept: &impl Serialize) {
        let Some(path) = self.path(namespace, source) else {
            return;
        };
        let Ok(body) = serde_json::to_string(kept) else {
            return;
        };
        let entry = Entry {
            version: VERSION,
            path: source.to_owned(),
            checksum: hash(body.as_bytes()),
            body,
        };
        let Ok(bytes) = serde_json::to_vec(&entry) else {
            return;
        };
        if bytes.len() as u64 <= MAX_BYTES {
            // Failure loses a speedup, never the underlying usage or records.
            let _ = crate::persistence::write_atomically(
                path.parent().unwrap(),
                path.file_name().unwrap().to_str().unwrap(),
                &bytes,
            );
        }
    }

    pub(super) fn remove(&self, namespace: &str, source: &Path) {
        if let Some(path) = self.path(namespace, source) {
            let _ = fs::remove_file(path);
        }
    }
}
