//! Non-authoritative, checksum-bound turn starts beside immutable blocks.
//! A bad index is a cache miss; it never invalidates a snapshot head.
use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex};

use super::*;

const MAX_INDEX_BYTES: u64 = 2 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 1024;
const MAX_CACHE_STARTS: usize = 1024 * 1024;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Data {
    schema_version: u32,
    session_id: SessionId,
    segment: Segment,
    starts: Vec<u64>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct File {
    sha256: String,
    data: Data,
}

#[derive(Default)]
struct Cache {
    entries: BTreeMap<PathBuf, Data>,
    starts: usize,
}
static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| Mutex::new(Cache::default()));

fn path(root: &Path, id: &SessionId, segment: &Segment) -> PathBuf {
    directory(root, id).join(format!("{}.turns.json", segment.sha256))
}

fn valid(data: &Data, id: &SessionId, segment: &Segment) -> bool {
    data.schema_version == 1
        && data.session_id == *id
        && data.segment == *segment
        && data.starts.len() <= segment.count
        && data.starts.windows(2).all(|p| p[0] < p[1])
        && data.starts.iter().all(|seq| {
            segment
                .ranges
                .iter()
                .any(|r| r.first <= *seq && *seq <= r.last)
        })
}

fn cache(path: PathBuf, data: Data) {
    if data.starts.len() > MAX_CACHE_STARTS {
        return;
    }
    let mut cache = CACHE.lock().expect("turn index cache poisoned");
    if let Some(previous) = cache.entries.remove(&path) {
        cache.starts -= previous.starts.len();
    }
    if cache.entries.len() >= MAX_CACHE_ENTRIES
        || cache.starts + data.starts.len() > MAX_CACHE_STARTS
    {
        cache.entries.clear();
        cache.starts = 0;
    }
    cache.starts += data.starts.len();
    cache.entries.insert(path, data);
}

fn data(id: &SessionId, segment: &Segment, events: &[SessionEvent]) -> Data {
    Data {
        schema_version: 1,
        session_id: id.clone(),
        segment: segment.clone(),
        starts: events
            .iter()
            .filter(|e| matches!(e.event, SessionEventKind::TurnStarted { .. }))
            .map(|e| e.seq)
            .collect(),
    }
}

pub(super) fn remember(root: &Path, id: &SessionId, segment: &Segment, events: &[SessionEvent]) {
    let data = data(id, segment, events);
    if valid(&data, id, segment) {
        cache(path(root, id, segment), data);
    }
}

pub(super) fn load(root: &Path, id: &SessionId, segment: &Segment) -> Option<Vec<u64>> {
    let path = path(root, id, segment);
    if let Some(data) = CACHE
        .lock()
        .expect("turn index cache poisoned")
        .entries
        .get(&path)
        && valid(data, id, segment)
    {
        return Some(data.starts.clone());
    }
    let directory = directory(root, id);
    if !fs::symlink_metadata(directory).ok()?.file_type().is_dir() {
        return None;
    }
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.file_type().is_file() || metadata.len() > MAX_INDEX_BYTES {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    #[cfg(test)]
    super::super::read_metrics::index(bytes.len());
    let file: File = serde_json::from_slice(&bytes).ok()?;
    if !valid(&file.data, id, segment)
        || checksum(&serde_json::to_vec(&file.data).ok()?) != file.sha256
    {
        return None;
    }
    let starts = file.data.starts.clone();
    cache(path, file.data);
    Some(starts)
}

pub(super) fn store(
    root: &Path,
    id: &SessionId,
    segment: &Segment,
    events: &[SessionEvent],
) -> Result<(), SessionSnapshotError> {
    let data = data(id, segment, events);
    if !valid(&data, id, segment) {
        return Ok(());
    }
    let path = path(root, id, segment);
    let file = File {
        sha256: checksum(
            &serde_json::to_vec(&data).map_err(|e| SessionSnapshotError::Invalid(e.to_string()))?,
        ),
        data: data.clone(),
    };
    let bytes =
        serde_json::to_vec(&file).map_err(|e| SessionSnapshotError::Invalid(e.to_string()))?;
    cache(path.clone(), data);
    if bytes.len() as u64 > MAX_INDEX_BYTES {
        return Ok(());
    }
    if let Ok(meta) = fs::symlink_metadata(&path) {
        if !meta.file_type().is_file() {
            return Err(io::Error::other("turn index is not a regular file").into());
        }
        if fs::read(&path)? == bytes {
            return Ok(());
        }
    }
    let dir = create_directory(root, id)?;
    write_atomically(&dir, path, &bytes)
}

pub(super) fn evict(path: &Path) {
    let mut cache = CACHE.lock().expect("turn index cache poisoned");
    if let Some(previous) = cache.entries.remove(path) {
        cache.starts -= previous.starts.len();
    }
}

#[cfg(test)]
pub(super) fn clear(directory: &Path) {
    let mut cache = CACHE.lock().expect("turn index cache poisoned");
    cache.entries.retain(|path, _| !path.starts_with(directory));
    cache.starts = cache.entries.values().map(|data| data.starts.len()).sum();
}
