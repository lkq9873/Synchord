//! A kept side conversation, saved with its parent conversation.
//!
//! Claude Code's and Grok Build's `/btw` answers are Synchord's own record
//! (`side_questions`), and Muse Code's side is a second native session
//! (`muse_msp_session`); all three keep their transcripts under
//! `<state>/sides/history/<parent>/`, with the active pointer in the original
//! `<state>/sides/<parent>.json`, so a side survives its parent closing and
//! an `agentd` restart and reopens through the same `session.side.*`
//! methods. Closing a side unloads its current pointer and keeps its archive;
//! explicit side deletion removes the history. Parent deletion is refused
//! while saved sides remain. Codex uses its native attachment and own journal.
//!
//! The record is bounded as the live replay is: at most 512 events, and
//! the exchanges a follow-up is handed are capped with it. A record that
//! cannot be read is left alone. Listing and deletion report the failure;
//! the older current-side lookup treats it as unavailable.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use synchord_protocol::{SessionEvent, SessionId, SessionSnapshot, SideConversation};

use crate::event_journal::encoded_session_id;

pub(crate) const DIRECTORY: &str = "sides";
const SCHEMA_VERSION: u32 = 1;
/// The live replay's own bound (`side_questions`, Muse's side view).
const MAX_EVENTS: usize = 512;
/// Exchanges kept for follow-ups. Grok hands the newest ones that fit in
/// 24 KiB and Claude Code receives them as history; a hundred answered
/// exchanges is far past either's useful carry, and bounds the file with
/// the events' own 1 MiB.
const MAX_EXCHANGES: usize = 100;
const MAX_ANSWER_BYTES: usize = 256 * 1024;
const MAX_RECORD_BYTES: usize = 4 * 1024 * 1024;

/// One parent's kept side, as saved. The snapshot and events are the
/// side's own view (its `SessionSnapshot` and replay); `exchanges` are
/// the answered questions in order, which a follow-up is handed in the
/// Agent's own way. Muse Code's side also names its native session, so a
/// later host can resume that session instead of opening another.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SideRecord {
    pub(crate) schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) created_at_unix_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) updated_at_unix_ms: Option<u64>,
    pub(crate) parent_session_id: SessionId,
    pub(crate) side_session_id: SessionId,
    /// The Agent's stable id (`claude`, `grok`, `muse`): a record is only
    /// ever restored to the kind that wrote it.
    pub(crate) agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) native_id: Option<String>,
    pub(crate) snapshot: SessionSnapshot,
    pub(crate) events: Vec<SessionEvent>,
    pub(crate) omitted_through: u64,
    pub(crate) exchanges: Vec<(String, String)>,
}

impl SideRecord {
    pub(crate) fn new(
        parent_session_id: SessionId,
        agent: &str,
        native_id: Option<String>,
        snapshot: SessionSnapshot,
        events: Vec<SessionEvent>,
        omitted_through: u64,
        exchanges: Vec<(String, String)>,
    ) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            created_at_unix_ms: None,
            updated_at_unix_ms: None,
            side_session_id: snapshot.session_id.clone(),
            parent_session_id,
            agent: agent.to_owned(),
            native_id,
            snapshot,
            events,
            omitted_through,
            exchanges,
        }
    }

    /// The side as `session.side.read`/`current` present it, after `after`.
    pub(crate) fn view(&self, after: u64) -> SideConversation {
        SideConversation {
            retention: Some(synchord_protocol::SideConversationRetention::Saved),
            parent_session_id: self.parent_session_id.clone(),
            snapshot: self.snapshot.clone(),
            events: self
                .events
                .iter()
                .filter(|event| event.seq > after)
                .cloned()
                .collect(),
            events_omitted: self.omitted_through > after,
        }
    }

    /// Bounds the record as the live replay is bounded, oldest first out.
    fn bounded(mut self) -> Self {
        if self.events.len() > MAX_EVENTS {
            let excess = self.events.len() - MAX_EVENTS;
            for dropped in self.events.drain(..excess) {
                self.omitted_through = self.omitted_through.max(dropped.seq);
            }
        }
        if self.exchanges.len() > MAX_EXCHANGES {
            let excess = self.exchanges.len() - MAX_EXCHANGES;
            self.exchanges.drain(..excess);
        }
        for (_, answer) in &mut self.exchanges {
            if answer.len() > MAX_ANSWER_BYTES {
                let mut end = MAX_ANSWER_BYTES;
                while !answer.is_char_boundary(end) {
                    end -= 1;
                }
                answer.truncate(end);
            }
        }
        self
    }
}

fn path(root: &Path, parent: &SessionId) -> PathBuf {
    root.join(DIRECTORY)
        .join(format!("{}.json", encoded_session_id(parent)))
}

/// Saves the parent's side, replacing the record it had. A failure is the
/// caller's to surface or log: the live side goes on either way, unsaved.
pub(crate) fn save(root: &Path, record: &SideRecord) -> std::io::Result<()> {
    let mut record = record.clone().bounded();
    let previous = read_record(
        &archive_path(root, &record.parent_session_id, &record.side_session_id),
        &record.parent_session_id,
    )
    .ok()
    .or_else(|| {
        load(root, &record.parent_session_id)
            .filter(|r| r.side_session_id == record.side_session_id)
    });
    let now = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(u64::MAX);
    record.created_at_unix_ms = match &previous {
        Some(old) => old.created_at_unix_ms.or(record.created_at_unix_ms),
        None => record.created_at_unix_ms.or(Some(now)),
    };
    record.updated_at_unix_ms = Some(now);
    if record.schema_version != SCHEMA_VERSION
        || record.snapshot.session_id != record.side_session_id
        || record
            .events
            .iter()
            .any(|event| event.session_id != record.side_session_id)
    {
        return Err(std::io::Error::other(
            "side record identity is inconsistent",
        ));
    }
    let bytes =
        serde_json::to_vec(&record).map_err(|error| std::io::Error::other(error.to_string()))?;
    if bytes.len() > MAX_RECORD_BYTES {
        return Err(std::io::Error::other("side record exceeds its bound"));
    }
    let archive = archive_path(root, &record.parent_session_id, &record.side_session_id);
    fs::create_dir_all(archive.parent().expect("side archive parent"))?;
    crate::atomic_file::write(&archive, &bytes)?;
    let destination = path(root, &record.parent_session_id);
    if let Some(directory) = destination.parent() {
        fs::create_dir_all(directory)?;
    }
    crate::atomic_file::write(&destination, &bytes)
}

/// The parent's saved side, if it has one that reads whole. A damaged or
/// foreign record reads as none and is left in place for the next save.
pub(crate) fn load(root: &Path, parent: &SessionId) -> Option<SideRecord> {
    let current = read_record(&path(root, parent), parent).ok()?;
    // The archive is committed first. If replacing the current pointer failed,
    // restoring it must still use the newest complete transcript.
    if let Ok(archive) = read_record(
        &archive_path(root, parent, &current.side_session_id),
        parent,
    ) && newer(&archive, &current)
    {
        return Some(archive);
    }
    Some(current)
}

fn newer(left: &SideRecord, right: &SideRecord) -> bool {
    (left.snapshot.seq, left.updated_at_unix_ms) > (right.snapshot.seq, right.updated_at_unix_ms)
}

fn archive_directory(root: &Path, parent: &SessionId) -> PathBuf {
    root.join(DIRECTORY)
        .join("history")
        .join(encoded_session_id(parent))
}
fn archive_path(root: &Path, parent: &SessionId, side: &SessionId) -> PathBuf {
    archive_directory(root, parent).join(format!("{}.json", encoded_session_id(side)))
}
fn read_record(file: &Path, parent: &SessionId) -> std::io::Result<SideRecord> {
    if fs::metadata(file)?.len() > MAX_RECORD_BYTES as u64 {
        return Err(std::io::Error::other("saved side exceeds its bound"));
    }
    let record: SideRecord =
        serde_json::from_slice(&fs::read(file)?).map_err(std::io::Error::other)?;
    if record.schema_version != SCHEMA_VERSION
        || record.parent_session_id != *parent
        || record.snapshot.session_id != record.side_session_id
        || record
            .events
            .iter()
            .any(|e| e.session_id != record.side_session_id)
    {
        return Err(std::io::Error::other("saved side identity is inconsistent"));
    }
    Ok(record)
}

/// Includes the old single-file format, without rewriting it during a read.
/// A damaged record is an error, never evidence that a parent has no children.
pub(crate) fn saved(root: &Path, parent: &SessionId) -> std::io::Result<Vec<SideRecord>> {
    let mut records = std::collections::BTreeMap::new();
    let current = path(root, parent);
    match read_record(&current, parent) {
        Ok(record) => {
            records.insert(record.side_session_id.to_string(), record);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    match fs::read_dir(archive_directory(root, parent)) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry?;
                if !entry.file_type()?.is_file() {
                    return Err(std::io::Error::other(
                        "unexpected entry in saved-side history",
                    ));
                }
                let record = read_record(&entry.path(), parent)?;
                records
                    .entry(record.side_session_id.to_string())
                    .and_modify(|old| {
                        if newer(&record, old) {
                            *old = record.clone();
                        }
                    })
                    .or_insert(record);
                if records.len() > 512 {
                    return Err(std::io::Error::other(
                        "saved side listing exceeds 512 records",
                    ));
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    Ok(records.into_values().collect())
}
pub(crate) fn find(
    root: &Path,
    parent: &SessionId,
    side: &SessionId,
) -> std::io::Result<Option<SideRecord>> {
    Ok(saved(root, parent)?
        .into_iter()
        .find(|r| r.side_session_id == *side))
}

/// Explicitly selects a kept identity for the existing adapters' restore path.
pub(crate) fn select(
    root: &Path,
    parent: &SessionId,
    side: &SessionId,
) -> std::io::Result<SideRecord> {
    let record =
        find(root, parent, side)?.ok_or_else(|| std::io::Error::other("saved side not found"))?;
    if let Some(current) = load(root, parent)
        && current.side_session_id != *side
    {
        return Err(std::io::Error::other(
            "Close the current side before reopening another saved side",
        ));
    }
    save(root, &record)?;
    Ok(record)
}

pub(crate) fn remove_side(
    root: &Path,
    parent: &SessionId,
    side: &SessionId,
) -> std::io::Result<bool> {
    if find(root, parent, side)?.is_none() {
        return Ok(false);
    }
    if load(root, parent).is_some_and(|r| r.side_session_id == *side) {
        remove(root, parent)?;
    }
    match fs::remove_file(archive_path(root, parent, side)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    Ok(true)
}

/// Closing unloads the current pointer only. Saved history is explicit-delete.
/// Absence is success.
pub(crate) fn remove(root: &Path, parent: &SessionId) -> std::io::Result<()> {
    match fs::remove_file(path(root, parent)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Keeps only the named parents' records, as a parent deletion's sweep
/// keeps only its remaining conversations' files.
pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> std::io::Result<()> {
    let directory = root.join(DIRECTORY);
    if !directory.exists() {
        return Ok(());
    }
    let kept = retained
        .iter()
        .map(|id| format!("{}.json", encoded_session_id(id)))
        .collect::<Vec<_>>();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        if !kept.iter().any(|keep| keep == &name.to_string_lossy()) {
            fs::remove_file(entry.path())?;
        }
    }
    let history = root.join(DIRECTORY).join("history");
    if history.exists() {
        for entry in fs::read_dir(&history)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            if !retained
                .iter()
                .any(|id| encoded_session_id(id) == entry.file_name().to_string_lossy())
            {
                fs::remove_dir_all(entry.path())?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::{
        SessionEventKind, SessionRuntimeState, TurnId, TurnStatus, WorkspaceRootId,
    };

    fn record(parent: &SessionId, question: &str, answer: &str) -> SideRecord {
        let side = SessionId::new();
        let turn = TurnId::new();
        let mut snapshot = SessionSnapshot {
            session_id: side.clone(),
            workspace_root: WorkspaceRootId::new(),
            // An absolute path on the platform the tests run on: Windows'
            // agentd takes `C:\...` alone (the native Windows suite).
            workspace_path: synchord_protocol::AgentPath::new(if cfg!(windows) {
                r"C:\ws"
            } else {
                "/tmp/ws"
            })
            .unwrap(),
            transport: Default::default(),
            seq: 0,
            runtime: SessionRuntimeState::Ready,
            config_options: Vec::new(),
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
            messages_closed: None,
            resident_sessions: None,
            pending_plan: None,
            turns: Vec::new(),
        };
        let mut events = Vec::new();
        for kind in [
            SessionEventKind::TurnStarted {
                prompt: question.to_owned(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                skill: None,
                origin: None,
            },
            SessionEventKind::AgentMessageChunk {
                text: answer.to_owned(),
            },
            SessionEventKind::TurnCompleted {
                status: TurnStatus::Completed,
                stop_reason: "end_turn".to_owned(),
            },
        ] {
            let event = SessionEvent {
                session_id: side.clone(),
                seq: snapshot.seq + 1,
                turn_id: Some(turn.clone()),
                event: kind,
            };
            snapshot.apply_event(&event);
            events.push(event);
        }
        SideRecord::new(
            parent.clone(),
            "claude",
            None,
            snapshot,
            events,
            0,
            vec![(question.to_owned(), answer.to_owned())],
        )
    }

    #[test]
    fn a_saved_side_loads_whole_and_only_for_its_parent() {
        let root = tempfile::tempdir().unwrap();
        let parent = SessionId::new();
        let saved = record(&parent, "What is X?", "X is a parser.");
        save(root.path(), &saved).unwrap();
        let loaded = load(root.path(), &parent).unwrap();
        assert_eq!(loaded.side_session_id, saved.side_session_id);
        assert_eq!(loaded.exchanges, saved.exchanges);
        assert_eq!(loaded.view(0).events.len(), 3);
        assert!(loaded.view(2).events.len() == 1 && !loaded.view(2).events_omitted);
        assert!(load(root.path(), &SessionId::new()).is_none());

        // A record naming another parent, or holding another side's
        // events, is not restored to anyone.
        let mut foreign = saved.clone();
        foreign.parent_session_id = SessionId::new();
        let bytes = serde_json::to_vec(&foreign).unwrap();
        fs::write(path(root.path(), &parent), bytes).unwrap();
        assert!(load(root.path(), &parent).is_none());
    }

    #[test]
    fn removal_and_the_sweep_take_only_the_named_parents() {
        let root = tempfile::tempdir().unwrap();
        let (kept, gone) = (SessionId::new(), SessionId::new());
        save(root.path(), &record(&kept, "q", "a")).unwrap();
        save(root.path(), &record(&gone, "q", "a")).unwrap();
        prune_except(root.path(), std::slice::from_ref(&kept)).unwrap();
        assert!(load(root.path(), &kept).is_some());
        assert!(load(root.path(), &gone).is_none());
        remove(root.path(), &kept).unwrap();
        remove(root.path(), &kept).unwrap();
        assert!(load(root.path(), &kept).is_none());
    }

    #[test]
    fn a_damaged_record_reads_as_no_side() {
        let root = tempfile::tempdir().unwrap();
        let parent = SessionId::new();
        let directory = root.path().join(DIRECTORY);
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join(format!("{}.json", encoded_session_id(&parent))),
            b"{\"schemaVersion\":1,",
        )
        .unwrap();
        assert!(load(root.path(), &parent).is_none());
        assert!(saved(root.path(), &parent).is_err());
    }

    #[test]
    fn closed_sides_keep_separate_histories_and_delete_only_the_selected_identity() {
        let root = tempfile::tempdir().unwrap();
        let parent = SessionId::new();
        let first = record(&parent, "first", "answer one");
        let second = record(&parent, "second", "answer two");
        save(root.path(), &first).unwrap();
        let created = load(root.path(), &parent).unwrap().created_at_unix_ms;
        remove(root.path(), &parent).unwrap();
        save(root.path(), &second).unwrap();
        assert!(select(root.path(), &parent, &first.side_session_id).is_err());
        remove(root.path(), &parent).unwrap();
        assert_eq!(saved(root.path(), &parent).unwrap().len(), 2);
        let reopened = select(root.path(), &parent, &first.side_session_id).unwrap();
        assert_eq!(reopened.exchanges, first.exchanges);
        assert_eq!(
            load(root.path(), &parent).unwrap().created_at_unix_ms,
            created
        );
        assert!(remove_side(root.path(), &parent, &second.side_session_id).unwrap());
        assert_eq!(
            load(root.path(), &parent).unwrap().side_session_id,
            first.side_session_id
        );
        assert_eq!(saved(root.path(), &parent).unwrap().len(), 1);
        assert!(remove_side(root.path(), &parent, &first.side_session_id).unwrap());
        assert!(saved(root.path(), &parent).unwrap().is_empty());
    }

    #[test]
    fn legacy_records_migrate_without_inventing_their_creation_time() {
        let root = tempfile::tempdir().unwrap();
        let parent = SessionId::new();
        let old = record(&parent, "old question", "old answer");
        fs::create_dir_all(root.path().join(DIRECTORY)).unwrap();
        fs::write(
            path(root.path(), &parent),
            serde_json::to_vec(&old).unwrap(),
        )
        .unwrap();
        let listed = saved(root.path(), &parent).unwrap();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].created_at_unix_ms.is_none());
        assert!(!archive_directory(root.path(), &parent).exists());
        select(root.path(), &parent, &old.side_session_id).unwrap();
        remove(root.path(), &parent).unwrap();
        let migrated = saved(root.path(), &parent).unwrap();
        assert_eq!(migrated[0].exchanges, old.exchanges);
        assert!(migrated[0].created_at_unix_ms.is_none());
        assert!(migrated[0].updated_at_unix_ms.is_some());
    }

    #[test]
    fn bounding_an_answer_preserves_utf8() {
        let parent = SessionId::new();
        let saved = record(&parent, "q", &"旁".repeat(MAX_ANSWER_BYTES)).bounded();
        assert!(saved.exchanges[0].1.len() <= MAX_ANSWER_BYTES);
        assert!(saved.exchanges[0].1.ends_with('旁'));
    }

    #[test]
    fn a_stale_current_pointer_cannot_replace_the_newer_archive() {
        let root = tempfile::tempdir().unwrap();
        let parent = SessionId::new();
        let old = record(&parent, "old question", "old answer");
        save(root.path(), &old).unwrap();
        let mut latest = old.clone();
        latest.snapshot.seq += 1;
        latest
            .exchanges
            .push(("follow-up".into(), "new answer".into()));
        fs::write(
            archive_path(root.path(), &parent, &old.side_session_id),
            serde_json::to_vec(&latest).unwrap(),
        )
        .unwrap();
        assert_eq!(
            load(root.path(), &parent).unwrap().exchanges,
            latest.exchanges
        );
        assert_eq!(
            saved(root.path(), &parent).unwrap()[0].exchanges,
            latest.exchanges
        );
        select(root.path(), &parent, &old.side_session_id).unwrap();
        assert_eq!(
            load(root.path(), &parent).unwrap().exchanges,
            latest.exchanges
        );
    }
}
