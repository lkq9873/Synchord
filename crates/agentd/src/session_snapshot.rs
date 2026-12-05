use std::fs::{self, OpenOptions};
// Only `sync_directory` opens a directory handle, and only on Unix.
#[cfg(unix)]
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use synchord_protocol::{SessionEvent, SessionId, SessionSnapshot};
use thiserror::Error;
use uuid::Uuid;

use crate::event_journal::encoded_session_id;

mod history_reader;
pub(crate) use history_reader::{HistorySelection, HistorySource};
mod migration_backup;
#[cfg(test)]
mod segmented_tests;
mod segments;
mod turn_window;
pub(crate) use turn_window::TurnWindow;
#[cfg(test)]
pub(crate) fn clear_turn_index_cache(root: &Path, id: &SessionId) {
    segments::clear_turn_index_cache(root, id);
}
#[cfg(test)]
pub(crate) fn rebuild_turn_indexes_for_verification(
    root: &Path,
    id: &SessionId,
) -> Result<(), SessionSnapshotError> {
    let value: serde_json::Value = serde_json::from_slice(&fs::read(snapshot_path(root, id))?)
        .map_err(|e| SessionSnapshotError::Invalid(e.to_string()))?;
    let file = decode_v2(value, id)?;
    let events = segments::all(root, id, &file.segments, &file.events)?;
    segments::maintain_turn_indexes(root, id, &file.segments, &events);
    Ok(())
}
#[cfg(test)]
pub(crate) mod read_metrics;

pub(crate) const SNAPSHOT_SCHEMA_VERSION: u32 = 2;
pub(crate) const SNAPSHOTS_DIRECTORY: &str = "snapshots";
/// A long working conversation has tens of thousands of events. At 16 MiB the
/// user's filled in a day and stopped being recorded; the journal
/// sheds what it holds twice before this is reached (`event_journal::compact`).
const MAX_SNAPSHOT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CORRUPT_BACKUPS: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DurableSnapshot {
    pub(crate) snapshot: SessionSnapshot,
    pub(crate) events: Vec<SessionEvent>,
}

#[derive(Debug, Error)]
pub(crate) enum SessionSnapshotError {
    #[error("cannot read or write the session snapshot: {0}")]
    Io(#[from] io::Error),
    #[error("session snapshot uses unsupported schema version {0}")]
    UnsupportedSchema(u32),
    #[error("session snapshot exceeds a capacity boundary: {0}")]
    Capacity(String),
    #[error("session snapshot is invalid: {0}")]
    Invalid(String),
    #[error("cannot read a referenced history segment: {0}")]
    History(String),
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SnapshotFileV1 {
    schema_version: u32,
    session_id: SessionId,
    seq: u64,
    snapshot: SessionSnapshot,
    #[serde(default)]
    events: Vec<SessionEvent>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SnapshotFileV2 {
    schema_version: u32,
    session_id: SessionId,
    seq: u64,
    snapshot: SessionSnapshot,
    #[serde(default)]
    segments: Vec<segments::Segment>,
    #[serde(default)]
    events: Vec<SessionEvent>,
}

pub(crate) struct SnapshotPage {
    pub(crate) record: DurableSnapshot,
    pub(crate) has_more: bool,
    pub(crate) compacted_prefix_omitted: bool,
    pub(crate) covered_ranges: Vec<(u64, u64)>,
}

fn decode_v2(
    value: serde_json::Value,
    session_id: &SessionId,
) -> Result<SnapshotFileV2, SessionSnapshotError> {
    let file: SnapshotFileV2 =
        serde_json::from_value(value).map_err(|e| SessionSnapshotError::Invalid(e.to_string()))?;
    if file.session_id != *session_id
        || file.snapshot.session_id != *session_id
        || file.seq != file.snapshot.seq
        || file.events.iter().any(|e| e.session_id != *session_id)
    {
        return Err(SessionSnapshotError::Invalid(
            "snapshot identity or sequence is inconsistent".into(),
        ));
    }
    segments::validate(&file.segments, file.seq, &file.events)?;
    Ok(file)
}

/// Current small projection plus the unsealed active prefix. Completed block
/// bodies are unnecessary for a session overview or pending-approval state.
pub(crate) fn read_passive_state(
    root: &Path,
    id: &SessionId,
) -> Result<Option<DurableSnapshot>, SessionSnapshotError> {
    let path = snapshot_path(root, id);
    let metadata = match fs::metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(metadata) => metadata,
    };
    if metadata.len() > MAX_SNAPSHOT_BYTES {
        return Err(SessionSnapshotError::Capacity(
            "snapshot head exceeds 64 MiB".into(),
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)
        .map_err(|e| SessionSnapshotError::Invalid(e.to_string()))?;
    if value
        .get("schemaVersion")
        .and_then(serde_json::Value::as_u64)
        == Some(SNAPSHOT_SCHEMA_VERSION as u64)
    {
        let file = decode_v2(value, id)?;
        return Ok(Some(DurableSnapshot {
            snapshot: file.snapshot,
            events: file.events,
        }));
    }
    inspect(&path, id).map(|(record, _)| Some(record))
}

enum HeadRead {
    V2 {
        bytes: Vec<u8>,
        file: Box<SnapshotFileV2>,
        pin: segments::SegmentPin,
    },
    Legacy {
        bytes: Vec<u8>,
        value: serde_json::Value,
    },
}

/// Read the snapshot head under the per-session pin lock and, for schema v2,
/// pin every referenced segment before releasing it so a concurrent checkpoint
/// cannot unlink a block this reader is about to open.
fn read_head_v2_pinned(
    root: &Path,
    id: &SessionId,
    path: &Path,
    record_metric: bool,
) -> Result<Option<HeadRead>, SessionSnapshotError> {
    let pins = segments::session_pins(root, id);
    let pinned = {
        let mut guard = pins.lock().expect("segment pin lock poisoned");
        let metadata = match fs::metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
            Ok(metadata) => metadata,
        };
        if metadata.len() > MAX_SNAPSHOT_BYTES {
            return Err(SessionSnapshotError::Capacity(
                "snapshot head exceeds 64 MiB".into(),
            ));
        }
        let bytes = fs::read(path)?;
        #[cfg(test)]
        if record_metric {
            read_metrics::head(bytes.len());
        }
        #[cfg(not(test))]
        let _ = record_metric;
        let value: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|e| SessionSnapshotError::Invalid(e.to_string()))?;
        if value
            .get("schemaVersion")
            .and_then(serde_json::Value::as_u64)
            == Some(SNAPSHOT_SCHEMA_VERSION as u64)
        {
            let file = decode_v2(value, id)?;
            let hashes = segments::pin_locked(&mut guard, &file.segments);
            (bytes, Some((file, hashes)), None)
        } else {
            (bytes, None, Some(value))
        }
    };
    match pinned {
        (bytes, Some((file, hashes)), _) => Ok(Some(HeadRead::V2 {
            bytes,
            file: Box::new(file),
            pin: segments::SegmentPin::from_pinned(pins, hashes),
        })),
        (bytes, None, Some(value)) => Ok(Some(HeadRead::Legacy { bytes, value })),
        (_, None, None) => unreachable!(),
    }
}

fn decode_legacy(
    value: serde_json::Value,
    session_id: &SessionId,
) -> Result<(DurableSnapshot, bool), SessionSnapshotError> {
    if let Some(version) = value
        .get("schemaVersion")
        .and_then(serde_json::Value::as_u64)
    {
        let version = u32::try_from(version).map_err(|_| {
            SessionSnapshotError::Invalid("snapshot schema version is out of range".to_owned())
        })?;
        if version != 1 {
            return Err(SessionSnapshotError::UnsupportedSchema(version));
        }
        let mut file: SnapshotFileV1 = serde_json::from_value(value)
            .map_err(|error| SessionSnapshotError::Invalid(error.to_string()))?;
        if file.session_id != *session_id || file.snapshot.session_id != *session_id {
            return Err(SessionSnapshotError::Invalid(
                "snapshot session ID does not match file identity".to_owned(),
            ));
        }
        if file.seq != file.snapshot.seq {
            return Err(SessionSnapshotError::Invalid(
                "snapshot sequence does not match the stored view".to_owned(),
            ));
        }
        if file.events.iter().any(|event| {
            event.session_id != file.session_id || event.seq == 0 || event.seq > file.seq
        }) {
            return Err(SessionSnapshotError::Invalid(
                "snapshot events are outside the covered prefix".to_owned(),
            ));
        }
        file.events.sort_by_key(|e| e.seq);
        file.events.dedup_by_key(|e| e.seq);
        return Ok((
            DurableSnapshot {
                snapshot: file.snapshot,
                events: file.events,
            },
            true,
        ));
    }
    let migrated: SnapshotFileV0 = serde_json::from_value(value)
        .map_err(|error| SessionSnapshotError::Invalid(error.to_string()))?;
    if migrated.session_id != *session_id {
        return Err(SessionSnapshotError::Invalid(
            "snapshot session ID does not match file identity".to_owned(),
        ));
    }
    Ok((
        DurableSnapshot {
            snapshot: SessionSnapshot::from(migrated),
            events: Vec::new(),
        },
        true,
    ))
}

/// Read only completed blocks intersecting this cursor's bounded replay page.
/// Legacy heads remain passive; their next active checkpoint migrates them.
pub(crate) fn read_passive_page(
    root: &Path,
    id: &SessionId,
    after: u64,
    max_items: usize,
    max_bytes: usize,
) -> Result<Option<SnapshotPage>, SessionSnapshotError> {
    let path = snapshot_path(root, id);
    let Some(head) = read_head_v2_pinned(root, id, &path, false)? else {
        return Ok(None);
    };
    let value = match head {
        HeadRead::V2 {
            file, pin: _pin, ..
        } => {
            let omitted = segments::omitted(&file.segments, &file.events, after, file.seq);
            let covered_ranges = segments::coverage(&file.segments, &file.events);
            let (events, has_more) = segments::page(
                root,
                id,
                &file.segments,
                &file.events,
                after,
                max_items,
                max_bytes,
            )?;
            return Ok(Some(SnapshotPage {
                record: DurableSnapshot {
                    snapshot: file.snapshot,
                    events,
                },
                has_more,
                compacted_prefix_omitted: omitted,
                covered_ranges,
            }));
        }
        HeadRead::Legacy { value, .. } => value,
    };
    let (mut record, _) = decode_legacy(value, id)?;
    record.events.sort_by_key(|e| e.seq);
    record.events.dedup_by_key(|e| e.seq);
    record.events.retain(|e| e.seq > after);
    let covered_ranges = record.events.iter().map(|e| (e.seq, e.seq)).collect();
    let omitted =
        record.snapshot.seq > after && record.events.len() as u64 != record.snapshot.seq - after;
    let mut size = 0;
    let mut count = 0;
    for event in &record.events {
        count += 1;
        size += serde_json::to_vec(event)
            .map_err(|e| SessionSnapshotError::Invalid(e.to_string()))?
            .len();
        if count > max_items || size > max_bytes {
            break;
        }
    }
    let has_more = count < record.events.len();
    record.events.truncate(count);
    Ok(Some(SnapshotPage {
        record,
        has_more,
        compacted_prefix_omitted: omitted,
        covered_ranges,
    }))
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SnapshotFileV0 {
    session_id: SessionId,
    workspace_root: synchord_protocol::WorkspaceRootId,
    workspace_path: synchord_protocol::AgentPath,
    #[serde(default)]
    transport: synchord_protocol::SessionTransport,
    seq: u64,
    runtime: synchord_protocol::SessionRuntimeState,
    config_options: Vec<synchord_protocol::SessionConfigOption>,
    commands: Vec<synchord_protocol::SessionCommand>,
    turns: Vec<synchord_protocol::TurnSnapshot>,
}

impl From<SnapshotFileV0> for SessionSnapshot {
    fn from(value: SnapshotFileV0) -> Self {
        Self {
            session_id: value.session_id,
            workspace_root: value.workspace_root,
            workspace_path: value.workspace_path,
            transport: value.transport,
            seq: value.seq,
            runtime: value.runtime,
            config_options: value.config_options,
            commands: value.commands,
            // Persisted snapshots predate this field. A reopened session shows no
            // reading until the next turn reports one, which is the honest
            // state rather than a stale number from another model.
            accepts_image_prompts: false,
            image_input_supported: None,
            file_input_media_types: Vec::new(),
            accepts_turn_steering: false,
            rewinds_conversation: false,
            rewinds_files_with_conversation: false,
            context_usage: None,
            tasks: None,
            goal: None,
            pending_plan: None,
            messages_closed: None,
            resident_sessions: None,
            turns: value.turns,
        }
    }
}

pub(crate) fn load(
    root: &Path,
    session_id: &SessionId,
) -> Result<Option<DurableSnapshot>, SessionSnapshotError> {
    let path = snapshot_path(root, session_id);
    match fs::metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(_) => {}
    }
    match inspect(&path, session_id) {
        Ok((record, migrated)) => {
            if migrated {
                replace(root, &record.snapshot, &record.events)?;
            } else {
                secure_file(&path)?;
            }
            Ok(Some(record))
        }
        Err(SessionSnapshotError::UnsupportedSchema(version)) => {
            Err(SessionSnapshotError::UnsupportedSchema(version))
        }
        // A missing/damaged block must not reset a valid head and permit a
        // later checkpoint to discard the rest of its completed history.
        Err(
            error @ (SessionSnapshotError::History(_)
            | SessionSnapshotError::Io(_)
            | SessionSnapshotError::Capacity(_)),
        ) => Err(error),
        Err(error) => {
            quarantine(&path)?;
            eprintln!(
                "agentd durability warning: reset corrupt session snapshot for {session_id}: {error}"
            );
            Ok(None)
        }
    }
}

/// Decode/migrate in memory only. Do not chmod, quarantine or replace a file
/// merely because a phone is looking at its history.
pub(crate) fn read_passive(
    root: &Path,
    session_id: &SessionId,
) -> Result<Option<DurableSnapshot>, SessionSnapshotError> {
    let path = snapshot_path(root, session_id);
    match fs::metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
        Ok(_) => inspect(&path, session_id).map(|(record, _)| Some(record)),
    }
}

pub(crate) fn stamp(
    root: &Path,
    id: &SessionId,
) -> io::Result<Option<(u64, std::time::SystemTime)>> {
    file_stamp(&snapshot_path(root, id))
}

pub(crate) fn file_stamp(path: &Path) -> io::Result<Option<(u64, std::time::SystemTime)>> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(Some((metadata.len(), metadata.modified()?))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn replace(
    root: &Path,
    snapshot: &SessionSnapshot,
    events: &[SessionEvent],
) -> Result<(), SessionSnapshotError> {
    let directory = root.join(SNAPSHOTS_DIRECTORY);
    fs::create_dir_all(&directory)?;
    secure_directory(&directory)?;
    for event in events {
        if event.session_id != snapshot.session_id {
            return Err(SessionSnapshotError::Invalid(
                "snapshot event session ID does not match snapshot identity".to_owned(),
            ));
        }
        if event.seq == 0 || event.seq > snapshot.seq {
            return Err(SessionSnapshotError::Invalid(
                "snapshot event sequence is outside the covered prefix".to_owned(),
            ));
        }
    }
    if events.windows(2).any(|pair| pair[0].seq >= pair[1].seq) {
        return Err(SessionSnapshotError::Invalid(
            "snapshot events are not strictly ordered".into(),
        ));
    }
    let (segments, inline_events) = segments::prepare(root, &snapshot.session_id, events)?;
    let file = SnapshotFileV2 {
        schema_version: SNAPSHOT_SCHEMA_VERSION,
        session_id: snapshot.session_id.clone(),
        seq: snapshot.seq,
        snapshot: snapshot.clone(),
        segments,
        events: inline_events,
    };
    if file.seq != snapshot.seq || file.session_id != snapshot.session_id {
        return Err(SessionSnapshotError::Invalid(
            "snapshot identity does not match its recorded sequence".to_owned(),
        ));
    }
    // Compact: indentation was an eighth of a file nobody reads by eye.
    let bytes = serde_json::to_vec(&file)
        .map_err(|error| SessionSnapshotError::Invalid(error.to_string()))?;
    if bytes.len() as u64 > MAX_SNAPSHOT_BYTES {
        return Err(SessionSnapshotError::Capacity(format!(
            "serialized snapshot is {} bytes; maximum is {MAX_SNAPSHOT_BYTES}",
            bytes.len()
        )));
    }
    // Every publishing path, including a direct checkpoint, must preserve
    // legacy bytes before the one-way schema change becomes visible.
    migration_backup::preserve(root, &snapshot.session_id)?;
    let pins = segments::session_pins(root, &snapshot.session_id);
    {
        let guard = pins.lock().expect("segment pin lock poisoned");
        write_atomically(
            &directory,
            snapshot_path(root, &snapshot.session_id),
            &bytes,
        )?;
        segments::remove_unreferenced(root, &snapshot.session_id, &file.segments, &guard);
    }
    // Derived metadata is optional and is written only after the authoritative
    // head/blocks and legacy backup have already been published successfully.
    segments::maintain_turn_indexes(root, &snapshot.session_id, &file.segments, events);
    Ok(())
}

pub(crate) fn remove(root: &Path, session_id: &SessionId) -> io::Result<()> {
    match fs::remove_file(snapshot_path(root, session_id)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
        Ok(()) => {}
    }
    segments::remove(root, session_id)
}

pub(crate) fn prune_except(
    root: &Path,
    retained_sessions: &[SessionId],
) -> Result<(), SessionSnapshotError> {
    let directory = root.join(SNAPSHOTS_DIRECTORY);
    if !directory.exists() {
        return Ok(());
    }
    let retained = retained_sessions
        .iter()
        .map(encoded_session_id)
        .collect::<Vec<_>>();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !retained.iter().any(|encoded| {
            name == format!("{encoded}.json")
                || name.starts_with(&format!("{encoded}.corrupt-"))
                || name.starts_with(&format!("{encoded}.next-"))
        }) {
            fs::remove_file(entry.path())?;
        }
    }
    segments::prune(root, &retained)?;
    Ok(())
}

fn inspect(
    path: &Path,
    session_id: &SessionId,
) -> Result<(DurableSnapshot, bool), SessionSnapshotError> {
    let root = path
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| SessionSnapshotError::Invalid("snapshot path has no store root".into()))?;
    let Some(head) = read_head_v2_pinned(root, session_id, path, true)? else {
        return Err(io::Error::from(io::ErrorKind::NotFound).into());
    };
    match head {
        HeadRead::V2 {
            file, pin: _pin, ..
        } => {
            let events = segments::all(root, session_id, &file.segments, &file.events)?;
            Ok((
                DurableSnapshot {
                    snapshot: file.snapshot,
                    events,
                },
                false,
            ))
        }
        HeadRead::Legacy { value, .. } => decode_legacy(value, session_id),
    }
}

pub(crate) fn snapshot_path(root: &Path, session_id: &SessionId) -> PathBuf {
    root.join(SNAPSHOTS_DIRECTORY)
        .join(format!("{}.json", encoded_session_id(session_id)))
}

fn write_atomically(
    directory: &Path,
    destination: PathBuf,
    bytes: &[u8],
) -> Result<(), SessionSnapshotError> {
    debug_assert_eq!(destination.parent(), Some(directory));
    crate::atomic_file::write(&destination, bytes)?;
    Ok(())
}

fn quarantine(path: &Path) -> Result<(), SessionSnapshotError> {
    let directory = path
        .parent()
        .ok_or_else(|| SessionSnapshotError::Invalid("snapshot path has no parent".to_owned()))?;
    let backup = path.with_extension(format!("corrupt-{}", Uuid::new_v4()));
    fs::rename(path, &backup)?;
    sync_directory(directory)?;
    let prefix = format!(
        "{}.corrupt-",
        path.file_stem()
            .ok_or_else(|| SessionSnapshotError::Invalid("snapshot path has no stem".to_owned()))?
            .to_string_lossy()
    );
    let mut backups = fs::read_dir(directory)?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
        .collect::<Vec<_>>();
    backups.sort_by_key(|entry| entry.metadata().and_then(|meta| meta.modified()).ok());
    while backups.len() > MAX_CORRUPT_BACKUPS {
        fs::remove_file(backups.remove(0).path())?;
    }
    Ok(())
}

fn sync_directory(directory: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        File::open(directory)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

#[cfg(unix)]
fn secure_directory(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn secure_directory(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn secure_file(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn secure_file(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use synchord_protocol::{
        SessionConfigOption, SessionConfigValue, SessionRuntimeState, WorkspaceRootId,
    };

    use super::*;

    pub(super) fn view(session_id: &SessionId, seq: u64) -> SessionSnapshot {
        SessionSnapshot {
            session_id: session_id.clone(),
            workspace_root: WorkspaceRootId::parse("root-1").unwrap(),
            workspace_path: crate::test_paths::agent_path("workspace"),
            transport: synchord_protocol::SessionTransport::Native,
            seq,
            runtime: SessionRuntimeState::Ready,
            config_options: vec![SessionConfigOption {
                id: "model".to_owned(),
                name: "Model".to_owned(),
                description: None,
                category: Some("model".to_owned()),
                current_value: SessionConfigValue::String("grok-4.5".to_owned()),
                choices: Vec::new(),
                change_behavior: synchord_protocol::SessionConfigChangeBehavior::Live,
            }],
            commands: Vec::new(),
            accepts_image_prompts: false,
            image_input_supported: None,
            file_input_media_types: Vec::new(),
            accepts_turn_steering: false,
            rewinds_conversation: false,
            rewinds_files_with_conversation: false,
            context_usage: None,
            tasks: None,
            goal: None,
            pending_plan: None,
            messages_closed: None,
            resident_sessions: None,
            turns: Vec::new(),
        }
    }

    #[test]
    fn persists_and_reloads_a_versioned_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let snapshot = view(&session_id, 7);
        replace(root.path(), &snapshot, &[]).unwrap();
        let loaded = load(root.path(), &session_id).unwrap().unwrap();
        assert_eq!(loaded.snapshot, snapshot);
        assert!(loaded.events.is_empty());
        let stored = fs::read_to_string(snapshot_path(root.path(), &session_id)).unwrap();
        assert!(stored.contains("\"schemaVersion\":2"));
        assert!(!stored.contains("accessToken"));
        assert!(!stored.contains("cookie"));
    }

    #[test]
    fn image_input_capability_survives_persistence_including_an_explicit_false() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let mut snapshot = view(&session_id, 0);
        snapshot.accepts_image_prompts = true;
        for declared in [Some(true), Some(false), None] {
            snapshot.image_input_supported = declared;
            replace(root.path(), &snapshot, &[]).unwrap();
            let loaded = load(root.path(), &session_id).unwrap().unwrap();
            assert_eq!(loaded.snapshot.image_input_supported, declared);
            assert!(loaded.snapshot.accepts_image_prompts);
        }
    }

    #[test]
    fn migrates_unversioned_v0_snapshots() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let snapshot = view(&session_id, 3);
        let directory = root.path().join(SNAPSHOTS_DIRECTORY);
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            snapshot_path(root.path(), &session_id),
            serde_json::to_vec(&snapshot).unwrap(),
        )
        .unwrap();
        let loaded = load(root.path(), &session_id).unwrap().unwrap();
        assert_eq!(loaded.snapshot, snapshot);
        assert!(loaded.events.is_empty());
        let migrated: serde_json::Value =
            serde_json::from_slice(&fs::read(snapshot_path(root.path(), &session_id)).unwrap())
                .unwrap();
        assert_eq!(migrated["schemaVersion"], SNAPSHOT_SCHEMA_VERSION);
        assert_eq!(migrated["seq"], 3);
    }

    #[test]
    fn corrupt_data_is_quarantined_and_treated_as_missing() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        replace(root.path(), &view(&session_id, 1), &[]).unwrap();
        fs::write(snapshot_path(root.path(), &session_id), b"{ not json").unwrap();
        assert!(load(root.path(), &session_id).unwrap().is_none());
        assert_eq!(
            fs::read_dir(root.path().join(SNAPSHOTS_DIRECTORY))
                .unwrap()
                .filter_map(Result::ok)
                .filter(|entry| entry
                    .path()
                    .extension()
                    .is_some_and(|ext| ext.to_string_lossy().starts_with("corrupt-")))
                .count(),
            1
        );
    }

    #[test]
    fn preserves_unsupported_newer_schema() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let directory = root.path().join(SNAPSHOTS_DIRECTORY);
        fs::create_dir_all(&directory).unwrap();
        let path = snapshot_path(root.path(), &session_id);
        fs::write(
            &path,
            format!("{{\"schemaVersion\":99,\"sessionId\":\"{session_id}\",\"seq\":1}}"),
        )
        .unwrap();
        assert!(matches!(
            load(root.path(), &session_id),
            Err(SessionSnapshotError::UnsupportedSchema(99))
        ));
        assert!(path.exists());
    }

    #[test]
    fn leftover_temporary_files_do_not_replace_a_valid_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let snapshot = view(&session_id, 4);
        replace(root.path(), &snapshot, &[]).unwrap();
        let encoded = encoded_session_id(&session_id);
        fs::write(
            root.path()
                .join(SNAPSHOTS_DIRECTORY)
                .join(format!("{encoded}.next-truncated.json")),
            b"{ truncated",
        )
        .unwrap();
        let loaded = load(root.path(), &session_id).unwrap().unwrap();
        assert_eq!(loaded.snapshot, snapshot);
        assert!(loaded.events.is_empty());
    }

    #[test]
    fn truncated_destination_is_quarantined() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        replace(root.path(), &view(&session_id, 2), &[]).unwrap();
        fs::write(
            snapshot_path(root.path(), &session_id),
            b"{\"schemaVersion\":1",
        )
        .unwrap();
        assert!(load(root.path(), &session_id).unwrap().is_none());
    }

    #[test]
    fn rejects_oversized_and_credential_shaped_documents() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let mut snapshot = view(&session_id, 1);
        snapshot.commands = vec![synchord_protocol::SessionCommand {
            name: "x".repeat(MAX_SNAPSHOT_BYTES as usize),
            description: "oversize".to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: synchord_protocol::SessionCommandAction::Prompt,
        }];
        assert!(matches!(
            replace(root.path(), &snapshot, &[]),
            Err(SessionSnapshotError::Capacity(_))
        ));
        assert!(
            serde_json::from_value::<SnapshotFileV1>(serde_json::json!({
                "schemaVersion": 1,
                "sessionId": session_id,
                "seq": 1,
                "snapshot": view(&session_id, 1),
                "accessToken": "must-not-be-accepted"
            }))
            .is_err()
        );
    }

    #[test]
    fn retention_removes_snapshots_without_a_retained_identity() {
        let root = tempfile::tempdir().unwrap();
        let retained = SessionId::new();
        let expired = SessionId::new();
        replace(root.path(), &view(&retained, 1), &[]).unwrap();
        replace(root.path(), &view(&expired, 1), &[]).unwrap();
        prune_except(root.path(), std::slice::from_ref(&retained)).unwrap();
        assert!(load(root.path(), &retained).unwrap().is_some());
        assert!(load(root.path(), &expired).unwrap().is_none());
        assert!(!snapshot_path(root.path(), &expired).exists());
    }

    #[test]
    fn corrupt_backup_retention_is_bounded() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        for _ in 0..(MAX_CORRUPT_BACKUPS + 2) {
            replace(root.path(), &view(&session_id, 1), &[]).unwrap();
            fs::write(snapshot_path(root.path(), &session_id), b"broken").unwrap();
            load(root.path(), &session_id).unwrap();
        }
        let corrupt_count = fs::read_dir(root.path().join(SNAPSHOTS_DIRECTORY))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|ext| ext.to_string_lossy().starts_with("corrupt-"))
            })
            .count();
        assert_eq!(corrupt_count, MAX_CORRUPT_BACKUPS);
    }

    #[cfg(unix)]
    #[test]
    fn creates_user_only_snapshot_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        replace(root.path(), &view(&session_id, 1), &[]).unwrap();
        assert_eq!(
            fs::metadata(root.path().join(SNAPSHOTS_DIRECTORY))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(snapshot_path(root.path(), &session_id))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}

#[cfg(test)]
#[test]
fn snapshot_replacement_survives_process_kills() {
    crate::state_crash_tests::file(|root, generation| {
        let id = SessionId::parse("00000000-0000-4000-8000-000000000001").unwrap();
        let mut snapshot = tests::view(&id, 1);
        snapshot.config_options[0].description = Some(generation.repeat(16 * 1024));
        replace(root, &snapshot, &[]).unwrap();
        assert_eq!(read_passive(root, &id).unwrap().unwrap().snapshot, snapshot);
        snapshot_path(root, &id)
    });
}
