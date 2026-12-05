//! Immutable completed-history blocks, addressed by their bytes' SHA-256.
//! The snapshot head is published only after every referenced block is synced.
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, Weak};

use super::*;
use synchord_protocol::SessionEventKind;
mod turn_index;

const TARGET_BYTES: usize = 2 * 1024 * 1024;
const MAX_SEGMENT_BYTES: u64 = 8 * 1024 * 1024;

/// Per-session coordination between snapshot-head publication (with unreferenced
/// block cleanup) and readers that capture a head and read its blocks after
/// releasing the journal's files lock.
#[derive(Default)]
pub(super) struct SessionPins {
    counts: HashMap<String, usize>,
}

impl SessionPins {
    fn is_pinned(&self, sha256: &str) -> bool {
        self.counts.get(sha256).copied().unwrap_or(0) > 0
    }
}

pub(super) struct SegmentPin {
    pins: Arc<Mutex<SessionPins>>,
    hashes: Vec<String>,
}

impl SegmentPin {
    pub(super) fn from_pinned(pins: Arc<Mutex<SessionPins>>, hashes: Vec<String>) -> Self {
        Self { pins, hashes }
    }
}

impl Drop for SegmentPin {
    fn drop(&mut self) {
        if self.hashes.is_empty() {
            return;
        }
        let mut guard = self.pins.lock().expect("segment pin lock poisoned");
        for hash in &self.hashes {
            if let Some(count) = guard.counts.get_mut(hash) {
                *count -= 1;
                if *count == 0 {
                    guard.counts.remove(hash);
                }
            }
        }
    }
}

pub(super) fn session_pins(root: &Path, id: &SessionId) -> Arc<Mutex<SessionPins>> {
    type Locks = HashMap<PathBuf, Weak<Mutex<SessionPins>>>;
    static LOCKS: LazyLock<Mutex<Locks>> = LazyLock::new(|| Mutex::new(HashMap::new()));
    let mut locks = LOCKS.lock().expect("segment pin registry poisoned");
    let key = directory(root, id);
    if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
        return lock;
    }
    locks.retain(|_, lock| lock.strong_count() > 0);
    let lock = Arc::new(Mutex::new(SessionPins::default()));
    locks.insert(key, Arc::downgrade(&lock));
    lock
}

pub(super) fn pin_locked(pins: &mut SessionPins, segments: &[Segment]) -> Vec<String> {
    let mut hashes = Vec::with_capacity(segments.len());
    for segment in segments {
        *pins.counts.entry(segment.sha256.clone()).or_insert(0) += 1;
        hashes.push(segment.sha256.clone());
    }
    hashes
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SequenceRange {
    first: u64,
    last: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Segment {
    sha256: String,
    bytes: u64,
    count: usize,
    first_seq: u64,
    last_seq: u64,
    ranges: Vec<SequenceRange>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Block {
    schema_version: u32,
    session_id: SessionId,
    events: Vec<SessionEvent>,
}

pub(super) fn checksum(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(super) fn directory(root: &Path, id: &SessionId) -> PathBuf {
    root.join(SNAPSHOTS_DIRECTORY)
        .join(format!("{}.segments", encoded_session_id(id)))
}

pub(super) fn create_directory(root: &Path, id: &SessionId) -> io::Result<PathBuf> {
    let dir = directory(root, id);
    fs::create_dir_all(&dir)?;
    let metadata = fs::symlink_metadata(&dir)?;
    if !metadata.is_dir() || crate::path_guard::is_redirect(&metadata) {
        return Err(io::Error::other(
            "history segment directory is not a directory",
        ));
    }
    secure_directory(&dir)?;
    Ok(dir)
}

fn ranges(events: &[SessionEvent]) -> Vec<SequenceRange> {
    let mut result: Vec<SequenceRange> = Vec::new();
    for event in events {
        if let Some(last) = result.last_mut()
            && last.last.checked_add(1) == Some(event.seq)
        {
            last.last = event.seq;
        } else {
            result.push(SequenceRange {
                first: event.seq,
                last: event.seq,
            });
        }
    }
    result
}

fn regular(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || crate::path_guard::is_redirect(&metadata) {
        return Err(io::Error::other("history segment must be a regular file"));
    }
    Ok(())
}

pub(super) fn validate(
    segments: &[Segment],
    seq: u64,
    tail: &[SessionEvent],
) -> Result<(), SessionSnapshotError> {
    let mut last = 0;
    for segment in segments {
        if !is_sha256(&segment.sha256)
            || segment.bytes == 0
            || segment.bytes > MAX_SEGMENT_BYTES
            || segment.count == 0
            || segment.first_seq <= last
            || segment.last_seq < segment.first_seq
            || segment.last_seq > seq
        {
            return Err(SessionSnapshotError::Invalid(
                "invalid history segment descriptor".into(),
            ));
        }
        let mut count = 0u64;
        let mut end = 0;
        for range in &segment.ranges {
            if range.first <= end || range.last < range.first || range.last > segment.last_seq {
                return Err(SessionSnapshotError::Invalid(
                    "invalid segment coverage range".into(),
                ));
            }
            count = count
                .checked_add(range.last - range.first + 1)
                .ok_or_else(|| SessionSnapshotError::Invalid("segment coverage overflow".into()))?;
            end = range.last;
        }
        if segment.ranges.first().map(|r| r.first) != Some(segment.first_seq)
            || end != segment.last_seq
            || count != segment.count as u64
        {
            return Err(SessionSnapshotError::Invalid(
                "segment coverage disagrees with its descriptor".into(),
            ));
        }
        last = segment.last_seq;
    }
    for event in tail {
        if event.seq <= last || event.seq > seq {
            return Err(SessionSnapshotError::Invalid(
                "snapshot tail is not ordered after its segments".into(),
            ));
        }
        last = event.seq;
    }
    Ok(())
}

pub(super) fn prepare(
    root: &Path,
    id: &SessionId,
    events: &[SessionEvent],
) -> Result<(Vec<Segment>, Vec<SessionEvent>), SessionSnapshotError> {
    let end = events
        .iter()
        .rposition(|e| {
            matches!(
                e.event,
                SessionEventKind::TurnCompleted { .. } | SessionEventKind::AgentExited { .. }
            )
        })
        .map_or(0, |i| i + 1);
    if end == 0 {
        return Ok((Vec::new(), events.to_vec()));
    }
    let dir = create_directory(root, id)?;
    let mut segments = Vec::new();
    let mut start = 0;
    while start < end {
        let mut bytes = 0;
        let mut stop = start;
        while stop < end {
            let size = serde_json::to_vec(&events[stop])
                .map_err(|e| SessionSnapshotError::Invalid(e.to_string()))?
                .len()
                + 1;
            if stop > start && bytes + size > TARGET_BYTES {
                break;
            }
            bytes += size;
            stop += 1;
            if matches!(
                events[stop - 1].event,
                SessionEventKind::TurnCompleted { .. } | SessionEventKind::AgentExited { .. }
            ) {
                break;
            }
        }
        let block = Block {
            schema_version: 1,
            session_id: id.clone(),
            events: events[start..stop].to_vec(),
        };
        let data =
            serde_json::to_vec(&block).map_err(|e| SessionSnapshotError::Invalid(e.to_string()))?;
        if data.len() as u64 > MAX_SEGMENT_BYTES {
            return Err(SessionSnapshotError::Capacity(
                "individual history segment exceeds 8 MiB".into(),
            ));
        }
        let hash = checksum(&data);
        let path = dir.join(format!("{hash}.json"));
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                regular(&path)?;
                if fs::metadata(&path)?.len() != data.len() as u64
                    || checksum(&fs::read(&path)?) != hash
                {
                    return Err(SessionSnapshotError::Invalid(
                        "existing immutable history segment was changed".into(),
                    ));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => write_atomically(&dir, path, &data)?,
            Err(e) => return Err(e.into()),
        }
        segments.push(Segment {
            sha256: hash,
            bytes: data.len() as u64,
            count: block.events.len(),
            first_seq: block.events[0].seq,
            last_seq: block.events.last().expect("nonempty segment").seq,
            ranges: ranges(&block.events),
        });
        start = stop;
    }
    sync_directory(&root.join(SNAPSHOTS_DIRECTORY))?;
    Ok((segments, events[end..].to_vec()))
}

fn read(
    root: &Path,
    id: &SessionId,
    segment: &Segment,
) -> Result<Vec<SessionEvent>, SessionSnapshotError> {
    let dir = directory(root, id);
    let metadata = fs::symlink_metadata(&dir)?;
    if !metadata.is_dir() || crate::path_guard::is_redirect(&metadata) {
        return Err(io::Error::other("history segment directory is not a directory").into());
    }
    let path = dir.join(format!("{}.json", segment.sha256));
    regular(&path)?;
    if fs::metadata(&path)?.len() != segment.bytes {
        return Err(SessionSnapshotError::Invalid(
            "history segment size changed".into(),
        ));
    }
    let data = fs::read(&path)?;
    #[cfg(test)]
    super::read_metrics::block(&segment.sha256, data.len());
    if checksum(&data) != segment.sha256 {
        return Err(SessionSnapshotError::Invalid(
            "history segment checksum mismatch".into(),
        ));
    }
    let block: Block =
        serde_json::from_slice(&data).map_err(|e| SessionSnapshotError::Invalid(e.to_string()))?;
    if block.schema_version != 1
        || block.session_id != *id
        || block.events.len() != segment.count
        || block.events.first().map(|e| e.seq) != Some(segment.first_seq)
        || block.events.last().map(|e| e.seq) != Some(segment.last_seq)
        || ranges(&block.events) != segment.ranges
        || block.events.iter().any(|e| e.session_id != *id)
        || block
            .events
            .windows(2)
            .any(|pair| pair[0].seq >= pair[1].seq)
    {
        return Err(SessionSnapshotError::Invalid(
            "history segment contents disagree with its descriptor".into(),
        ));
    }
    Ok(block.events)
}

pub(super) fn indexed_turn_starts(
    root: &Path,
    id: &SessionId,
    segments: &[Segment],
) -> Option<Vec<u64>> {
    let mut starts = Vec::new();
    for segment in segments {
        starts.extend(turn_index::load(root, id, segment)?);
    }
    Some(starts)
}

pub(super) fn remember_turn_indexes(
    root: &Path,
    id: &SessionId,
    segments: &[Segment],
    events: &[SessionEvent],
) {
    for segment in segments {
        let first = events.partition_point(|e| e.seq < segment.first_seq);
        let last = events.partition_point(|e| e.seq <= segment.last_seq);
        turn_index::remember(root, id, segment, &events[first..last]);
    }
}

pub(super) fn maintain_turn_indexes(
    root: &Path,
    id: &SessionId,
    segments: &[Segment],
    events: &[SessionEvent],
) {
    for segment in segments {
        let first = events.partition_point(|e| e.seq < segment.first_seq);
        let last = events.partition_point(|e| e.seq <= segment.last_seq);
        // An unavailable/full/read-only index store never fails a checkpoint.
        let _ = turn_index::store(root, id, segment, &events[first..last]);
    }
}

#[cfg(test)]
pub(crate) fn clear_turn_index_cache(root: &Path, id: &SessionId) {
    turn_index::clear(&directory(root, id));
}

pub(super) fn all(
    root: &Path,
    id: &SessionId,
    segments: &[Segment],
    tail: &[SessionEvent],
) -> Result<Vec<SessionEvent>, SessionSnapshotError> {
    let mut events = Vec::new();
    for segment in segments {
        events.extend(
            read(root, id, segment).map_err(|e| SessionSnapshotError::History(e.to_string()))?,
        );
    }
    events.extend_from_slice(tail);
    Ok(events)
}

pub(super) fn page(
    root: &Path,
    id: &SessionId,
    segments: &[Segment],
    tail: &[SessionEvent],
    after: u64,
    max_items: usize,
    max_bytes: usize,
) -> Result<(Vec<SessionEvent>, bool), SessionSnapshotError> {
    let mut events = Vec::new();
    let mut bytes = 0;
    let mut push = |event: SessionEvent| -> Result<bool, SessionSnapshotError> {
        if event.seq <= after {
            return Ok(false);
        }
        let size = serde_json::to_vec(&event)
            .map_err(|e| SessionSnapshotError::Invalid(e.to_string()))?
            .len();
        // A single lookahead event makes hasMore exact without decoding the
        // rest of the completed history. EventJournal applies the wire limit.
        events.push(event);
        bytes += size;
        Ok(events.len() > max_items || bytes > max_bytes)
    };
    for segment in segments.iter().filter(|s| s.last_seq > after) {
        for event in
            read(root, id, segment).map_err(|e| SessionSnapshotError::History(e.to_string()))?
        {
            if push(event)? {
                return Ok((events, true));
            }
        }
    }
    for event in tail {
        if push(event.clone())? {
            return Ok((events, true));
        }
    }
    Ok((events, false))
}

pub(super) fn omitted(segments: &[Segment], tail: &[SessionEvent], after: u64, seq: u64) -> bool {
    if after >= seq {
        return false;
    }
    let covered = segments
        .iter()
        .flat_map(|s| &s.ranges)
        .filter(|r| r.last > after)
        .map(|r| r.last - r.first.max(after.saturating_add(1)) + 1)
        .sum::<u64>()
        + tail.iter().filter(|e| e.seq > after).count() as u64;
    covered != seq - after
}

pub(super) fn coverage(segments: &[Segment], tail: &[SessionEvent]) -> Vec<(u64, u64)> {
    segments
        .iter()
        .flat_map(|s| &s.ranges)
        .map(|r| (r.first, r.last))
        .chain(ranges(tail).into_iter().map(|r| (r.first, r.last)))
        .collect()
}

enum CorruptBackupBlocks {
    Keep(HashSet<String>),
    PreserveDirectory,
}

/// Extract block hashes referenced by a single quarantined `.corrupt-*` head.
/// Returns `None` when the backup cannot be safely read or decoded so callers
/// preserve the whole segment directory rather than guessing which blocks it
/// referenced.
fn corrupt_head_segments(path: &Path) -> Option<Vec<String>> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file()
        || crate::path_guard::is_redirect(&metadata)
        || metadata.len() > MAX_SNAPSHOT_BYTES
    {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    if bytes.len() as u64 > MAX_SNAPSHOT_BYTES {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    match value.get("schemaVersion") {
        Some(version) => match version.as_u64() {
            Some(v) if v == SNAPSHOT_SCHEMA_VERSION as u64 => {
                let file: SnapshotFileV2 = serde_json::from_value(value).ok()?;
                let mut hashes = Vec::with_capacity(file.segments.len());
                for segment in file.segments {
                    if !is_sha256(&segment.sha256) {
                        return None;
                    }
                    hashes.push(segment.sha256);
                }
                Some(hashes)
            }
            Some(1) => {
                let _: SnapshotFileV1 = serde_json::from_value(value).ok()?;
                Some(Vec::new())
            }
            _ => None,
        },
        None => {
            let _: SnapshotFileV0 = serde_json::from_value(value).ok()?;
            Some(Vec::new())
        }
    }
}

fn corrupt_backup_retained(root: &Path, id: &SessionId) -> CorruptBackupBlocks {
    let snapshots_dir = root.join(SNAPSHOTS_DIRECTORY);
    let Ok(metadata) = fs::symlink_metadata(&snapshots_dir) else {
        return CorruptBackupBlocks::PreserveDirectory;
    };
    if !metadata.is_dir() || crate::path_guard::is_redirect(&metadata) {
        return CorruptBackupBlocks::PreserveDirectory;
    }
    let Ok(entries) = fs::read_dir(&snapshots_dir) else {
        return CorruptBackupBlocks::PreserveDirectory;
    };
    let prefix = format!("{}.corrupt-", encoded_session_id(id));
    let mut retained = HashSet::new();
    for entry in entries {
        let Ok(entry) = entry else {
            return CorruptBackupBlocks::PreserveDirectory;
        };
        if !entry.file_name().to_string_lossy().starts_with(&prefix) {
            continue;
        }
        let Some(hashes) = corrupt_head_segments(&entry.path()) else {
            return CorruptBackupBlocks::PreserveDirectory;
        };
        retained.extend(hashes);
    }
    CorruptBackupBlocks::Keep(retained)
}

/// Delete block files and turn-index sidecars that the newly published head
/// no longer references, skipping any still pinned by an active reader or
/// named by a decodable `.corrupt-*` backup head (and skipping the whole
/// directory when any `.corrupt-*` backup cannot be decoded).
/// Best-effort: never fails an already-published checkpoint, and never touches
/// non-regular files, symlinks, or migration backup directories.
pub(super) fn remove_unreferenced(
    root: &Path,
    id: &SessionId,
    segments: &[Segment],
    pins: &SessionPins,
) {
    let dir = directory(root, id);
    let Ok(metadata) = fs::symlink_metadata(&dir) else {
        return;
    };
    if !metadata.is_dir() || crate::path_guard::is_redirect(&metadata) {
        return;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    let retained: HashSet<&str> = segments.iter().map(|s| s.sha256.as_str()).collect();
    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let (hash, is_turn_index) = if let Some(stem) = name.strip_suffix(".turns.json")
            && is_sha256(stem)
        {
            (stem.to_owned(), true)
        } else if let Some(stem) = name.strip_suffix(".json")
            && is_sha256(stem)
        {
            (stem.to_owned(), false)
        } else {
            continue;
        };
        if retained.contains(hash.as_str()) || pins.is_pinned(&hash) {
            continue;
        }
        candidates.push((entry.path(), hash, is_turn_index));
    }
    if candidates.is_empty() {
        return;
    }
    let corrupt_retained = match corrupt_backup_retained(root, id) {
        CorruptBackupBlocks::Keep(hashes) => hashes,
        CorruptBackupBlocks::PreserveDirectory => return,
    };
    let mut removed = false;
    for (path, hash, is_turn_index) in candidates {
        if corrupt_retained.contains(&hash) {
            continue;
        }
        match fs::remove_file(&path) {
            Ok(()) => {
                removed = true;
                if is_turn_index {
                    turn_index::evict(&path);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if is_turn_index {
                    turn_index::evict(&path);
                }
            }
            Err(_) => {}
        }
    }
    if removed {
        let _ = sync_directory(&dir);
    }
}

pub(super) fn remove(root: &Path, id: &SessionId) -> io::Result<()> {
    let dir = directory(root, id);
    match fs::symlink_metadata(&dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(meta) if meta.file_type().is_dir() => fs::remove_dir_all(dir),
        Ok(_) => Err(io::Error::other(
            "history segment directory is not a directory",
        )),
    }
}

pub(super) fn prune(root: &Path, retained: &[String]) -> io::Result<()> {
    let directory = root.join(SNAPSHOTS_DIRECTORY);
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type()?.is_dir()
            && let Some(id) = name.strip_suffix(".segments")
            && !retained.iter().any(|r| r == id)
        {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

/// Visit only selected immutable blocks, releasing each before the next.
/// Returning false stops before opening any later block.
pub(super) fn visit(
    root: &Path,
    id: &SessionId,
    segments: &[Segment],
    tail: &[SessionEvent],
    selection: &HistorySelection<'_>,
    visitor: &mut impl FnMut(&SessionEvent) -> bool,
) -> Result<bool, SessionSnapshotError> {
    for segment in segments
        .iter()
        .filter(|s| selection.intersects(s.first_seq, s.last_seq))
    {
        let events =
            read(root, id, segment).map_err(|e| SessionSnapshotError::History(e.to_string()))?;
        for event in events.iter().filter(|e| selection.includes(e.seq)) {
            if !visitor(event) {
                return Ok(false);
            }
        }
    }
    for event in tail.iter().filter(|e| selection.includes(e.seq)) {
        if !visitor(event) {
            return Ok(false);
        }
    }
    Ok(true)
}
