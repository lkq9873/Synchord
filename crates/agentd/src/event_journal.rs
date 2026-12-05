use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use synchord_protocol::{
    RpcClient, SessionEvent, SessionEventKind, SessionEventNotification, SessionId,
    SessionSnapshot, TurnId,
};
use thiserror::Error;
use uuid::Uuid;

use crate::session_snapshot::{self, SessionSnapshotError};
mod history_reader;
mod recovery;
#[cfg(test)]
mod recovery_tests;
pub(crate) use history_reader::PassiveHistory;
#[cfg(test)]
mod recording_tests;
#[cfg(test)]
mod review_17_tests;
#[cfg(test)]
mod review_18_tests;
mod turn_window;
#[cfg(test)]
mod turn_window_tests;

const JOURNAL_SCHEMA_VERSION: u32 = 1;
pub(crate) const EVENTS_DIRECTORY: &str = "events";
const MAX_JOURNAL_BYTES: u64 = 16 * 1024 * 1024;
pub(crate) const MAX_EVENT_BYTES: usize = 1024 * 1024;
const MAX_REPLAY_EVENTS: usize = 1024;
const MAX_REPLAY_BYTES: usize = 4 * 1024 * 1024;
const MAX_CORRUPT_BACKUPS: usize = 3;
/// What the conversation says, once, when an event could not be saved.
const UNSAVED_NOTICE: &str = "Synchord could not save some recent conversation details. Later recording will resume when storage is available; omitted details will be marked in the saved history";
const DETAIL_CHECKPOINT_BYTES: u64 = 512 * 1024;

#[derive(Debug, Error)]
pub(crate) enum EventJournalError {
    #[error("{0}")]
    Search(String),
    #[error("session event journal is owned by a newer session")]
    Superseded,
    #[error("cannot read or write the session event journal: {0}")]
    Io(#[from] io::Error),
    #[error("session event journal uses unsupported schema version {0}")]
    UnsupportedSchema(u32),
    #[error("session event journal exceeds a capacity boundary: {0}")]
    Capacity(String),
    #[error("session event journal is invalid: {0}")]
    Invalid(String),
}

impl From<SessionSnapshotError> for EventJournalError {
    fn from(error: SessionSnapshotError) -> Self {
        match error {
            SessionSnapshotError::Io(error) => Self::Io(error),
            SessionSnapshotError::UnsupportedSchema(version) => Self::UnsupportedSchema(version),
            SessionSnapshotError::Capacity(reason) => Self::Capacity(reason),
            SessionSnapshotError::Invalid(reason) => Self::Invalid(reason),
            SessionSnapshotError::History(reason) => Self::Invalid(format!(
                "referenced history segment is unavailable: {reason}"
            )),
        }
    }
}

#[derive(Clone)]
pub(crate) struct EventJournal {
    pub(crate) composer_shell: Arc<crate::composer_shell::ShellState>,
    side_parent: Option<SessionId>,
    root: PathBuf,
    context: crate::session_context::Tracker,
    path: PathBuf,
    session_id: SessionId,
    state: Arc<Mutex<JournalState>>,
    turn_clock: Arc<Mutex<Option<TurnClock>>>,
    file_diffs: Arc<Mutex<Option<crate::file_diffs::ReportedDiffs>>>,
    /// The session's journal files, shared with every journal this process
    /// opens for the same session (see `files_lock`).
    files: Arc<Mutex<Files>>,
    owner: Option<Uuid>,
}

/// One lock per session's journal files, shared by every `EventJournal` this
/// process opens for that session. `session.events` opens a journal of its own
/// to read while the live session appends and compacts. Unshared, a read could
/// take the snapshot record from before a compaction and the journal from
/// after it, missing the turn that had just ended; and opening could meet a
/// line still being appended and quarantine the live journal as corrupt.
#[derive(Default)]
struct Files {
    owner: Option<Uuid>,
}

fn files_lock(root: &Path, session_id: &SessionId) -> Arc<Mutex<Files>> {
    type Key = (PathBuf, SessionId);
    type Locks = HashMap<Key, Weak<Mutex<Files>>>;
    static LOCKS: LazyLock<Mutex<Locks>> = LazyLock::new(|| Mutex::new(HashMap::new()));
    let mut locks = LOCKS.lock().expect("journal lock registry poisoned");
    let key = (root.to_path_buf(), session_id.clone());
    if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
        return lock;
    }
    locks.retain(|_, lock| lock.strong_count() > 0);
    let lock = Arc::new(Mutex::new(Files::default()));
    locks.insert(key, Arc::downgrade(&lock));
    lock
}

struct TurnClock {
    turn_id: TurnId,
    started_at_unix_ms: u64,
    started: Instant,
}

struct JournalState {
    bytes: u64,
    last_seq: u64,
    compacted_through: u64,
    snapshot_seq: u64,
    /// Said once in the conversation: an event could not be saved.
    warned_unsaved: bool,
    /// An append failed after the live view had already advanced. The next
    /// successful write checkpoints that view instead of reusing a stale seq.
    recover_checkpoint: bool,
}

struct JournalScan {
    compacted_through: u64,
    events: Vec<(usize, SessionEvent)>,
    complete_bytes: u64,
    file_bytes: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JournalHeader {
    schema_version: u32,
    session_id: SessionId,
    #[serde(default)]
    compacted_through: u64,
}

pub(crate) struct ReplayPage {
    pub(crate) events: Vec<SessionEvent>,
    pub(crate) has_more: bool,
    pub(crate) snapshot_seq: u64,
    pub(crate) compacted_prefix_omitted: bool,
    pub(crate) snapshot: Option<SessionSnapshot>,
}

enum HistoryRead {
    All,
    Page,
    State,
}

pub(crate) fn prune_except(
    root: &Path,
    retained_sessions: &[SessionId],
) -> Result<(), EventJournalError> {
    let directory = root.join(EVENTS_DIRECTORY);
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
            name == format!("{encoded}.jsonl")
                || name.starts_with(&format!("{encoded}.corrupt-"))
                || name.starts_with(&format!("{encoded}.next-"))
        }) {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

impl EventJournal {
    pub(crate) fn tool_outputs(&self) -> crate::tool_outputs::ToolOutputStore {
        crate::tool_outputs::ToolOutputStore::new(&self.root, &self.session_id)
    }

    pub(crate) fn tool_images(&self) -> crate::tool_images::ToolImageStore {
        crate::tool_images::ToolImageStore::new(&self.root, &self.session_id)
    }

    pub(crate) fn open(root: &Path, session_id: SessionId) -> Result<Self, EventJournalError> {
        Self::open_impl(root, session_id, false)
    }

    /// A stored identity must already have a record. Creating an empty header
    /// when both files are gone would falsely make it a never-used session.
    pub(crate) fn open_existing(
        root: &Path,
        session_id: SessionId,
    ) -> Result<Self, EventJournalError> {
        Self::open_impl(root, session_id, true)
    }

    fn open_impl(
        root: &Path,
        session_id: SessionId,
        existing: bool,
    ) -> Result<Self, EventJournalError> {
        let directory = root.join(EVENTS_DIRECTORY);
        fs::create_dir_all(&directory)?;
        secure_directory(&directory)?;
        let files = files_lock(root, &session_id);
        let mut files_guard = files.lock().expect("event journal files lock poisoned");
        let owner = Uuid::new_v4();
        // Only the owning open cleans staging files. Passive readers must
        // leave them alone, including while a live writer is replacing one.
        let prefix = format!("{}.next-", encoded_session_id(&session_id));
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if entry.file_type()?.is_file()
                && name
                    .strip_prefix(&prefix)
                    .and_then(|s| s.strip_suffix(".jsonl"))
                    .is_some_and(|s| !s.is_empty())
            {
                fs::remove_file(entry.path())?;
            }
        }
        let snapshot = session_snapshot::load(root, &session_id)?;
        let snapshot_seq = snapshot.as_ref().map(|item| item.snapshot.seq).unwrap_or(0);
        let path = journal_path(&directory, &session_id);
        if existing && snapshot.is_none() {
            match fs::metadata(&path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Err(EventJournalError::Invalid(
                        "neither the saved snapshot nor the event journal was found".into(),
                    ));
                }
                Err(error) => return Err(error.into()),
                Ok(_) => {}
            }
        }
        let journal = Self {
            side_parent: None,
            context: crate::session_context::Tracker::new(root, &session_id),
            root: root.to_path_buf(),
            path,
            files: files.clone(),
            owner: Some(owner),
            session_id,
            turn_clock: Arc::new(Mutex::new(None)),
            file_diffs: Arc::default(),
            composer_shell: Arc::default(),
            state: Arc::new(Mutex::new(JournalState {
                bytes: 0,
                last_seq: 0,
                compacted_through: 0,
                snapshot_seq,
                warned_unsaved: false,
                recover_checkpoint: false,
            })),
        };
        // Revoke the old writer before repair/replacement can change files.
        // Even a rename followed by a failed directory sync must not let it
        // resume writing from its stale in-memory sequence.
        files_guard.owner = Some(owner);
        if !journal.path.exists() {
            journal.initialize(snapshot_seq)?;
            return Ok(journal);
        }
        match journal.inspect() {
            Ok(mut state) => {
                if state.compacted_through > snapshot_seq {
                    return Err(EventJournalError::Invalid(
                        "recorded history is missing its checkpoint".into(),
                    ));
                }
                if snapshot_seq > state.last_seq {
                    // A recovery checkpoint can commit before its journal
                    // rewrite. The validated head is authoritative; discarding
                    // it here would lose the recovered state after a crash.
                    journal.replace_journal(&mut state, snapshot_seq, &[])?;
                }
                state.snapshot_seq = snapshot_seq;
                *journal.state.lock().expect("event journal lock poisoned") = state;
                secure_file(&journal.path)?;
            }
            Err(EventJournalError::UnsupportedSchema(version)) => {
                return Err(EventJournalError::UnsupportedSchema(version));
            }
            // An inaccessible file or a failed repair is not evidence of
            // corruption. Leave the original in place and allow a retry.
            Err(error @ EventJournalError::Io(_)) => return Err(error),
            // Reopening a stored identity is not permission to discard its
            // unreadable journal, especially when no checkpoint survives.
            Err(error) if existing => return Err(error),
            Err(error) => {
                journal.quarantine()?;
                eprintln!(
                    "agentd durability warning: reset corrupt event journal for {}: {error}",
                    journal.session_id
                );
                journal.initialize(snapshot_seq)?;
            }
        }
        Ok(journal)
    }

    /// Configure before launching the adapter: each journal event also reaches
    /// the side panel with exactly the same identity and sequence.
    pub(crate) fn with_side_parent(mut self, parent: SessionId) -> Self {
        self.side_parent = Some(parent);
        self
    }

    pub(crate) fn context(&self) -> &crate::session_context::Tracker {
        &self.context
    }

    /// Called under the session's delivery lock so timing, event order and
    /// persistence are shared by every transport. Replay never starts clocks.
    pub(crate) async fn emit(
        &self,
        snapshot: &tokio::sync::Mutex<SessionSnapshot>,
        desktop: &RpcClient,
        turn_id: Option<TurnId>,
        mut kind: SessionEventKind,
    ) {
        if self
            .ensure_owner(
                &self
                    .files
                    .lock()
                    .expect("event journal files lock poisoned"),
            )
            .is_err()
        {
            return;
        }
        if let SessionEventKind::ConfigOptionsChanged { config_options } = &mut kind {
            crate::agent_registry::order_effort_scale(config_options);
        }
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let timing = self.measure_turn(
            turn_id.as_ref(),
            &kind,
            Instant::now(),
            wall.as_millis() as u64,
        );
        let diff = self
            .file_diffs
            .lock()
            .expect("file diffs lock poisoned")
            .as_mut()
            .and_then(|diffs| diffs.observe(turn_id.as_ref(), &kind));
        let kinds = if matches!(kind, SessionEventKind::TurnStarted { .. }) {
            vec![Some(kind), timing, diff]
        } else {
            vec![timing, Some(kind), diff]
        };
        let mut kinds: std::collections::VecDeque<_> = kinds.into_iter().flatten().collect();
        while let Some(kind) = kinds.pop_front() {
            let (event, snapshot) = {
                let mut snapshot = snapshot.lock().await;
                let event = SessionEvent {
                    session_id: snapshot.session_id.clone(),
                    seq: snapshot.seq + 1,
                    turn_id: turn_id.clone(),
                    event: kind,
                };
                snapshot.apply_event(&event);
                (event, snapshot.clone())
            };
            if let Err(error) = self.persist_emitted(&snapshot, &event) {
                if matches!(error, EventJournalError::Superseded) {
                    return;
                }
                eprintln!("failed to persist session event: {error}");
                // A conversation that is no longer saved looks as before until
                // it is reopened without its last hours (theirs had stopped at a full journal, unseen). Say so once.
                let mut state = self.state.lock().expect("event journal lock poisoned");
                if !state.warned_unsaved {
                    state.warned_unsaved = true;
                    kinds.push_back(SessionEventKind::Notice {
                        level: synchord_protocol::NoticeLevel::Warning,
                        text: UNSAVED_NOTICE.to_owned(),
                    });
                }
            }
            crate::event_tap::publish(&event);
            // A rewind can take out the commands whose results wait for the
            // next message, or the message that carried them: read again.
            if matches!(event.event, SessionEventKind::ConversationRewound { .. }) {
                self.composer_shell.recorded().await;
            }
            if let Some(parent_session_id) = &self.side_parent {
                let _ = desktop
                    .notify(
                        "session.sideEvent",
                        serde_json::to_value(
                            synchord_protocol::SideConversationEventNotification {
                                parent_session_id: parent_session_id.clone(),
                                event: event.clone(),
                            },
                        )
                        .expect("side event serializes"),
                    )
                    .await;
            }
            if let Err(error) = desktop
                .notify(
                    "session.event",
                    serde_json::to_value(SessionEventNotification { event })
                        .expect("session events serialize"),
                )
                .await
            {
                eprintln!("failed to deliver session event: {error}");
            }
        }
    }

    /// Fold one completed file-change tool into the turn diff without
    /// journaling that tool. The caller emits the returned event.
    pub(crate) fn preview_reported_diff(
        &self,
        turn_id: &TurnId,
        kind: &SessionEventKind,
    ) -> Option<SessionEventKind> {
        self.file_diffs
            .lock()
            .expect("file diffs lock poisoned")
            .as_mut()
            .and_then(|diffs| diffs.observe(Some(turn_id), kind))
    }

    /// Opt in for adapters whose turn evidence consists of tool patches.
    /// Codex keeps its authoritative native aggregated turn diff.
    pub(crate) fn with_file_diffs(self) -> Self {
        *self.file_diffs.lock().expect("file diffs lock poisoned") =
            Some(crate::file_diffs::ReportedDiffs::default());
        self
    }

    fn measure_turn(
        &self,
        turn_id: Option<&TurnId>,
        kind: &SessionEventKind,
        now: Instant,
        wall_ms: u64,
    ) -> Option<SessionEventKind> {
        let mut clock = self.turn_clock.lock().expect("turn clock lock poisoned");
        if matches!(kind, SessionEventKind::AgentExited { .. }) {
            *clock = None;
            return None;
        }
        let turn_id = turn_id?;
        match kind {
            SessionEventKind::TurnStarted { .. } => {
                if clock
                    .as_ref()
                    .is_some_and(|clock| &clock.turn_id == turn_id)
                {
                    return None;
                }
                *clock = Some(TurnClock {
                    turn_id: turn_id.clone(),
                    started_at_unix_ms: wall_ms,
                    started: now,
                });
                Some(SessionEventKind::TurnTiming {
                    started_at_unix_ms: wall_ms,
                    elapsed_ms: None,
                })
            }
            SessionEventKind::TurnCompleted { .. }
                if clock
                    .as_ref()
                    .is_some_and(|clock| &clock.turn_id == turn_id) =>
            {
                let clock = clock.take().expect("matching turn clock");
                Some(SessionEventKind::TurnTiming {
                    started_at_unix_ms: clock.started_at_unix_ms,
                    elapsed_ms: Some(now.duration_since(clock.started).as_millis() as u64),
                })
            }
            _ => None,
        }
    }

    pub(crate) fn persist_emitted(
        &self,
        snapshot: &SessionSnapshot,
        event: &SessionEvent,
    ) -> Result<(), EventJournalError> {
        // A changed setting is kept before the event that shows it is saved.
        if matches!(event.event, SessionEventKind::ConfigOptionsChanged { .. }) {
            let files = self
                .files
                .lock()
                .expect("event journal files lock poisoned");
            self.ensure_owner(&files)?;
            crate::session_settings::keep(&self.root, &self.session_id, &snapshot.config_options)?;
        }
        let omitted = self.persist_next(snapshot, event)?;
        // A notice is not otherwise checkpointed, and replaying one does not
        // rebuild `messages_closed`. Once that reason is on the snapshot, the
        // file has to carry it or a cold open loses it.
        // Model changes also carry snapshot-only input capabilities. Save
        // those even before the first turn; a configuration event alone
        // cannot reconstruct them for a passive reader after close/crash.
        if snapshot.messages_closed.is_some()
            || matches!(
                event.event,
                SessionEventKind::TurnCompleted { .. }
                    | SessionEventKind::AgentExited { .. }
                    | SessionEventKind::ConfigOptionsChanged { .. }
            )
            || (matches!(
                event.event,
                SessionEventKind::ToolCall {
                    detail: Some(synchord_protocol::ToolDetail::Command { .. }),
                    ..
                } | SessionEventKind::TurnDiffUpdated { diff: Some(_) }
                    | SessionEventKind::TasksChanged { .. }
                    | SessionEventKind::CommandsChanged { .. }
            ) && self
                .state
                .lock()
                .expect("event journal lock poisoned")
                .bytes
                >= DETAIL_CHECKPOINT_BYTES)
        {
            self.compact(snapshot)?;
        }
        if omitted {
            return Err(EventJournalError::Capacity(
                "event exceeded 1 MiB and was saved as an omission notice".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn append(&self, event: &SessionEvent) -> Result<(), EventJournalError> {
        if event.session_id != self.session_id {
            return Err(EventJournalError::Invalid(
                "event session ID does not match journal identity".to_owned(),
            ));
        }
        let persisted_event = redact_for_persistence(event);
        let mut line = serde_json::to_vec(&persisted_event)
            .map_err(|error| EventJournalError::Invalid(error.to_string()))?;
        line.push(b'\n');
        if line.len() > MAX_EVENT_BYTES {
            return Err(EventJournalError::Capacity(format!(
                "serialized event is {} bytes; maximum is {MAX_EVENT_BYTES}",
                line.len()
            )));
        }
        let _files = self
            .files
            .lock()
            .expect("event journal files lock poisoned");
        self.ensure_owner(&_files)?;
        let mut state = self.state.lock().expect("event journal lock poisoned");
        let expected = state.last_seq.saturating_add(1);
        if event.seq != expected {
            return Err(EventJournalError::Invalid(format!(
                "event sequence is {}; expected {expected}",
                event.seq
            )));
        }
        if state.bytes.saturating_add(line.len() as u64) > MAX_JOURNAL_BYTES {
            return Err(EventJournalError::Capacity(format!(
                "journal would exceed {MAX_JOURNAL_BYTES} bytes"
            )));
        }
        let mut file = OpenOptions::new().append(true).open(&self.path)?;
        if let Err(error) = file.write_all(&line).and_then(|()| file.sync_data()) {
            state.recover_checkpoint = true;
            let _ = file.set_len(state.bytes).and_then(|()| file.sync_data());
            return Err(error.into());
        }
        state.bytes += line.len() as u64;
        state.last_seq = event.seq;
        Ok(())
    }

    /// `snapshot` is this service's own view of the conversation: a live
    /// one, or a saved one put back to the settings kept for it
    /// (`session_settings::settle`). Its settings are kept as the
    /// conversation's.
    pub(crate) fn compact(&self, snapshot: &SessionSnapshot) -> Result<(), EventJournalError> {
        self.checkpoint(snapshot, None)
    }

    fn checkpoint(
        &self,
        snapshot: &SessionSnapshot,
        recovery: Option<&SessionEvent>,
    ) -> Result<(), EventJournalError> {
        if snapshot.session_id != self.session_id {
            return Err(EventJournalError::Invalid(
                "snapshot session ID does not match journal identity".to_owned(),
            ));
        }
        let _files = self
            .files
            .lock()
            .expect("event journal files lock poisoned");
        self.ensure_owner(&_files)?;
        let mut state = self.state.lock().expect("event journal lock poisoned");
        if snapshot.seq == 0 {
            return Ok(());
        }
        if snapshot.seq > state.last_seq && recovery.is_none() {
            return Err(EventJournalError::Invalid(format!(
                "snapshot sequence {} is ahead of journal sequence {}",
                snapshot.seq, state.last_seq
            )));
        }
        if snapshot.seq < state.compacted_through {
            return Err(EventJournalError::Invalid(format!(
                "snapshot sequence {} predates compacted prefix {}",
                snapshot.seq, state.compacted_through
            )));
        }
        // A failed append may have left a partial line (or a complete but
        // unsynced one). Retry only from the last acknowledged prefix.
        if recovery.is_some() && state.recover_checkpoint {
            self.repair_incomplete_tail(state.bytes)?;
        }
        let durable = session_snapshot::load(&self.root, &self.session_id)?;
        if durable.as_ref().map_or(0, |r| r.snapshot.seq) < state.compacted_through {
            return Err(EventJournalError::Invalid(
                "recorded history is missing its checkpoint; refusing to overwrite it".into(),
            ));
        }
        let mut covered = durable.map(|record| record.events).unwrap_or_default();
        covered.retain(|event| event.seq <= snapshot.seq);
        for event in self.read_events_from_file(state.compacted_through)? {
            if event.seq <= snapshot.seq {
                covered.push(event);
            }
        }
        if let Some(event) = recovery {
            if event.seq > state.last_seq.saturating_add(1) {
                covered.push(self.omitted_event(
                    event.seq - 1,
                    None,
                    format!(
                        "Synchord could not save events {}–{}. Later recording has resumed.",
                        state.last_seq + 1,
                        event.seq - 1
                    ),
                ));
            }
            covered.push(event.clone());
        }
        covered.sort_by_key(|event| event.seq);
        covered.dedup_by_key(|event| event.seq);
        coalesce_replacing_details(&mut covered);
        crate::session_settings::keep(&self.root, &self.session_id, &snapshot.config_options)?;
        loop {
            match session_snapshot::replace(&self.root, snapshot, &covered) {
                // Larger than a snapshot may be even so: the oldest evidence
                // gives way, a part at a time, rather than the recording.
                Err(SessionSnapshotError::Capacity(reason)) => {
                    if !shed_oldest_details(&mut covered) {
                        return Err(EventJournalError::Capacity(reason));
                    }
                    eprintln!(
                        "session {} is at its record's limit; its oldest tool details were dropped",
                        self.session_id
                    );
                }
                other => {
                    other?;
                    break;
                }
            }
        }
        state.snapshot_seq = snapshot.seq;
        if state.compacted_through == snapshot.seq {
            return Ok(());
        }
        let tail = self.read_events_from_file(snapshot.seq)?;
        self.replace_journal(&mut state, snapshot.seq, &tail)?;
        state.recover_checkpoint = false;
        Ok(())
    }

    /// Rewrite the journal's own tail without what it holds twice over: the
    /// same shedding a checkpoint does, for a journal that filled before one.
    fn coalesce_in_place(&self) -> Result<(), EventJournalError> {
        let _files = self
            .files
            .lock()
            .expect("event journal files lock poisoned");
        self.ensure_owner(&_files)?;
        let mut state = self.state.lock().expect("event journal lock poisoned");
        let mut tail = self.read_events_from_file(state.compacted_through)?;
        coalesce_replacing_details(&mut tail);
        let through = state.compacted_through;
        self.replace_journal(&mut state, through, &tail)
    }

    /// The durable state directory this journal lives in.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    /// The open journal's next sequence, including any compacted prefix whose
    /// last event may no longer be present in a projected snapshot.
    pub(crate) fn next_seq(&self) -> Result<u64, EventJournalError> {
        self.state
            .lock()
            .expect("event journal lock poisoned")
            .last_seq
            .checked_add(1)
            .ok_or_else(|| EventJournalError::Capacity("session event sequence exhausted".into()))
    }

    /// Read without initializing, migrating or repairing any on-disk state.
    pub(crate) fn read_passive(
        root: &Path,
        id: &SessionId,
        after: u64,
    ) -> Result<ReplayPage, EventJournalError> {
        Self::reader(root, id).read_after(after)
    }

    pub(crate) fn read_passive_all(
        root: &Path,
        id: &SessionId,
    ) -> Result<ReplayPage, EventJournalError> {
        let journal = Self::reader(root, id);
        let _files = journal
            .files
            .lock()
            .expect("event journal files lock poisoned");
        journal.all_after(0)
    }

    pub(crate) fn read_passive_state(
        root: &Path,
        id: &SessionId,
    ) -> Result<ReplayPage, EventJournalError> {
        let journal = Self::reader(root, id);
        let _files = journal
            .files
            .lock()
            .expect("event journal files lock poisoned");
        journal.replay_after(0, HistoryRead::State)
    }

    pub(crate) fn stamp(root: &Path, id: &SessionId) -> io::Result<Option<(u64, SystemTime)>> {
        session_snapshot::file_stamp(&journal_path(&root.join(EVENTS_DIRECTORY), id))
    }

    fn reader(root: &Path, id: &SessionId) -> Self {
        Self {
            side_parent: None,
            context: crate::session_context::Tracker::new(root, id),
            root: root.to_path_buf(),
            path: journal_path(&root.join(EVENTS_DIRECTORY), id),
            session_id: id.clone(),
            files: files_lock(root, id),
            owner: None,
            turn_clock: Arc::new(Mutex::new(None)),
            file_diffs: Arc::default(),
            composer_shell: Arc::default(),
            state: Arc::new(Mutex::new(JournalState {
                bytes: 0,
                last_seq: 0,
                compacted_through: 0,
                snapshot_seq: 0,
                warned_unsaved: false,
                recover_checkpoint: false,
            })),
        }
    }

    pub(crate) fn read_after(&self, after_seq: u64) -> Result<ReplayPage, EventJournalError> {
        let _files = self
            .files
            .lock()
            .expect("event journal files lock poisoned");
        let mut page = self.replay_after(after_seq, HistoryRead::Page)?;
        let mut response_bytes: usize = 0;
        let mut count = 0;
        for event in &page.events {
            let size = serde_json::to_vec(event)
                .map_err(|e| EventJournalError::Invalid(e.to_string()))?
                .len();
            if count == MAX_REPLAY_EVENTS || response_bytes.saturating_add(size) > MAX_REPLAY_BYTES
            {
                break;
            }
            count += 1;
            response_bytes += size;
        }
        page.has_more |= count < page.events.len();
        page.events.truncate(count);
        Ok(page)
    }

    fn all_after(&self, after_seq: u64) -> Result<ReplayPage, EventJournalError> {
        self.replay_after(after_seq, HistoryRead::All)
    }

    fn replay_after(
        &self,
        after_seq: u64,
        mode: HistoryRead,
    ) -> Result<ReplayPage, EventJournalError> {
        let (record, has_more, coverage, prefix_omitted) = match mode {
            HistoryRead::Page => {
                match session_snapshot::read_passive_page(
                    &self.root,
                    &self.session_id,
                    after_seq,
                    MAX_REPLAY_EVENTS,
                    MAX_REPLAY_BYTES,
                )? {
                    Some(page) => (
                        Some(page.record),
                        page.has_more,
                        Some(page.covered_ranges),
                        Some(page.compacted_prefix_omitted),
                    ),
                    None => (None, false, None, None),
                }
            }
            HistoryRead::All => (
                session_snapshot::read_passive(&self.root, &self.session_id)?,
                false,
                None,
                None,
            ),
            HistoryRead::State => (
                session_snapshot::read_passive_state(&self.root, &self.session_id)?,
                false,
                None,
                None,
            ),
        };
        let snapshot_seq = record.as_ref().map_or(0, |item| item.snapshot.seq);
        let mut events = record
            .as_ref()
            .map(|item| item.events.clone())
            .unwrap_or_default();
        let mut journal_fills_gaps = 0u64;
        let journal_exists = match fs::metadata(&self.path) {
            Ok(_) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
        if journal_exists {
            let tail = self.iter_events()?;
            // A reader reports inconsistent storage; recovery belongs to the
            // normal open path and must never happen from a passive request.
            let file = File::open(&self.path)?;
            let header = BufReader::new(file)
                .lines()
                .next()
                .transpose()?
                .unwrap_or_default();
            let compacted = self.validate_header(&header)?;
            let head = tail.last().map_or(compacted, |(_, event)| event.seq);
            if snapshot_seq > head || compacted > snapshot_seq {
                return Err(EventJournalError::Invalid(
                    "snapshot and journal checkpoints are inconsistent".into(),
                ));
            }
            if let Some(ranges) = &coverage {
                for (_, event) in &tail {
                    if event.seq > after_seq && event.seq <= snapshot_seq {
                        let at = ranges.partition_point(|(_, last)| *last < event.seq);
                        if ranges.get(at).is_none_or(|(first, _)| *first > event.seq) {
                            journal_fills_gaps += 1;
                        }
                    }
                }
            }
            events.extend(tail.into_iter().map(|(_, event)| event));
        }
        events.sort_by_key(|event| event.seq);
        events.dedup_by_key(|event| event.seq);
        events.retain(|event| event.seq > after_seq);
        let compacted_prefix_omitted = if journal_fills_gaps == 0
            && let Some(omitted) = prefix_omitted
        {
            omitted
        } else {
            coverage
                .map(|ranges| {
                    let count = ranges
                        .iter()
                        .filter(|(_, last)| *last > after_seq)
                        .map(|(first, last)| *last - (*first).max(after_seq.saturating_add(1)) + 1)
                        .sum::<u64>();
                    snapshot_seq > after_seq
                        && count + journal_fills_gaps != snapshot_seq - after_seq
                })
                .unwrap_or_else(|| {
                    snapshot_seq > after_seq
                        && events
                            .iter()
                            .filter(|event| event.seq <= snapshot_seq)
                            .count() as u64
                            != snapshot_seq - after_seq
                })
        };
        Ok(ReplayPage {
            events,
            has_more,
            snapshot_seq,
            compacted_prefix_omitted,
            snapshot: record.map(|item| item.snapshot),
        })
    }

    fn initialize(&self, compacted_through: u64) -> Result<(), EventJournalError> {
        let mut line = serde_json::to_vec(&JournalHeader {
            schema_version: JOURNAL_SCHEMA_VERSION,
            session_id: self.session_id.clone(),
            compacted_through,
        })
        .map_err(|error| EventJournalError::Invalid(error.to_string()))?;
        line.push(b'\n');
        let temporary = self.path.with_file_name(format!(
            "{}.next-{}.jsonl",
            encoded_session_id(&self.session_id),
            Uuid::new_v4()
        ));
        crate::atomic_file::replace(&temporary, &self.path, |file| file.write_all(&line))?;
        secure_file(&self.path)?;
        *self.state.lock().expect("event journal lock poisoned") = JournalState {
            bytes: line.len() as u64,
            last_seq: compacted_through,
            compacted_through,
            snapshot_seq: compacted_through,
            warned_unsaved: false,
            recover_checkpoint: false,
        };
        Ok(())
    }

    fn inspect(&self) -> Result<JournalState, EventJournalError> {
        if !self.path.exists() {
            return Ok(JournalState {
                bytes: 0,
                last_seq: 0,
                compacted_through: 0,
                snapshot_seq: 0,
                warned_unsaved: false,
                recover_checkpoint: false,
            });
        }
        let scan = self.scan_journal()?;
        if scan.complete_bytes != scan.file_bytes {
            self.repair_incomplete_tail(scan.complete_bytes)?;
        }
        Ok(JournalState {
            bytes: scan.complete_bytes,
            last_seq: scan
                .events
                .last()
                .map_or(scan.compacted_through, |(_, event)| event.seq),
            compacted_through: scan.compacted_through,
            snapshot_seq: 0,
            warned_unsaved: false,
            recover_checkpoint: false,
        })
    }

    /// A newline commits one append. Preserve the exact complete prefix in a
    /// separate file, so a second crash during repair cannot damage it either.
    /// The caller holds the per-session files lock and the state directory's
    /// owner lock; passive readers never call this repair.
    fn repair_incomplete_tail(&self, complete_bytes: u64) -> Result<(), EventJournalError> {
        let directory = self
            .path
            .parent()
            .ok_or_else(|| EventJournalError::Invalid("journal path has no parent".to_owned()))?;
        let encoded = encoded_session_id(&self.session_id);
        let temporary_path = directory.join(format!("{encoded}.next-{}.jsonl", Uuid::new_v4()));
        crate::atomic_file::replace(&temporary_path, &self.path, |target| {
            let mut source = File::open(&self.path)?.take(complete_bytes);
            if io::copy(&mut source, target)? != complete_bytes {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "journal prefix changed during recovery",
                ));
            }
            Ok(())
        })?;
        Ok(())
    }

    fn validate_header(&self, line: &str) -> Result<u64, EventJournalError> {
        let header: JournalHeader = serde_json::from_str(line)
            .map_err(|error| EventJournalError::Invalid(error.to_string()))?;
        if header.schema_version != JOURNAL_SCHEMA_VERSION {
            return Err(EventJournalError::UnsupportedSchema(header.schema_version));
        }
        if header.session_id != self.session_id {
            return Err(EventJournalError::Invalid(
                "journal header session ID does not match file identity".to_owned(),
            ));
        }
        Ok(header.compacted_through)
    }

    fn read_events_from_file(
        &self,
        after_seq: u64,
    ) -> Result<Vec<SessionEvent>, EventJournalError> {
        Ok(self
            .iter_events()?
            .into_iter()
            .filter_map(|(_, event)| (event.seq > after_seq).then_some(event))
            .collect())
    }

    fn iter_events(&self) -> Result<Vec<(usize, SessionEvent)>, EventJournalError> {
        self.iter_events_with_header().map(|(_, events)| events)
    }

    fn iter_events_with_header(
        &self,
    ) -> Result<(u64, Vec<(usize, SessionEvent)>), EventJournalError> {
        let scan = self.scan_journal()?;
        #[cfg(test)]
        session_snapshot::read_metrics::journal(scan.file_bytes as usize);
        Ok((scan.compacted_through, scan.events))
    }

    /// Validate every complete line. An unterminated last line is an append
    /// interrupted before its newline, even when its JSON happens to parse.
    /// Reads ignore that tail; only the owning open repairs it on disk.
    fn scan_journal(&self) -> Result<JournalScan, EventJournalError> {
        let file_bytes = fs::metadata(&self.path)?.len();
        if file_bytes > MAX_JOURNAL_BYTES {
            return Err(EventJournalError::Capacity(
                "stored journal exceeds the capacity boundary".into(),
            ));
        }
        let file = File::open(&self.path)?;
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        let header_bytes = reader.read_until(b'\n', &mut line)?;
        if header_bytes == 0 || line.last() != Some(&b'\n') {
            return Err(EventJournalError::Invalid(
                "missing complete journal header".into(),
            ));
        }
        line.pop();
        let header = std::str::from_utf8(&line)
            .map_err(|error| EventJournalError::Invalid(error.to_string()))?;
        let compacted = self.validate_header(header)?;
        let mut seq = compacted;
        let mut events = Vec::new();
        let mut complete_bytes = header_bytes as u64;
        loop {
            line.clear();
            let bytes = reader.read_until(b'\n', &mut line)?;
            if bytes == 0 {
                break;
            }
            let complete = line.last() == Some(&b'\n');
            if complete {
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
            }
            if line.len() > MAX_EVENT_BYTES {
                return Err(EventJournalError::Capacity(
                    "stored event exceeds the per-event boundary".into(),
                ));
            }
            if !complete {
                break;
            }
            let event: SessionEvent = serde_json::from_slice(&line)
                .map_err(|e| EventJournalError::Invalid(e.to_string()))?;
            if event.session_id != self.session_id || Some(event.seq) != seq.checked_add(1) {
                return Err(EventJournalError::Invalid(
                    "stored event identity or sequence is inconsistent".into(),
                ));
            }
            seq = event.seq;
            events.push((line.len(), event));
            complete_bytes += bytes as u64;
        }
        Ok(JournalScan {
            compacted_through: compacted,
            events,
            complete_bytes,
            file_bytes,
        })
    }

    fn replace_journal(
        &self,
        state: &mut JournalState,
        compacted_through: u64,
        tail: &[SessionEvent],
    ) -> Result<(), EventJournalError> {
        let directory = self
            .path
            .parent()
            .ok_or_else(|| EventJournalError::Invalid("journal path has no parent".to_owned()))?;
        let encoded = encoded_session_id(&self.session_id);
        let temporary_path = directory.join(format!("{encoded}.next-{}.jsonl", Uuid::new_v4()));
        let mut bytes = serde_json::to_vec(&JournalHeader {
            schema_version: JOURNAL_SCHEMA_VERSION,
            session_id: self.session_id.clone(),
            compacted_through,
        })
        .map_err(|error| EventJournalError::Invalid(error.to_string()))?;
        bytes.push(b'\n');
        for event in tail {
            serde_json::to_writer(&mut bytes, event)
                .map_err(|error| EventJournalError::Invalid(error.to_string()))?;
            bytes.push(b'\n');
        }
        if bytes.len() as u64 > MAX_JOURNAL_BYTES {
            return Err(EventJournalError::Capacity(format!(
                "compacted journal would exceed {MAX_JOURNAL_BYTES} bytes"
            )));
        }
        crate::atomic_file::replace(&temporary_path, &self.path, |file| file.write_all(&bytes))?;
        secure_file(&self.path)?;
        state.bytes = bytes.len() as u64;
        state.compacted_through = compacted_through;
        state.last_seq = tail
            .last()
            .map(|event| event.seq)
            .unwrap_or(compacted_through);
        Ok(())
    }

    fn quarantine(&self) -> Result<(), EventJournalError> {
        let backup = self
            .path
            .with_extension(format!("corrupt-{}", uuid::Uuid::new_v4()));
        fs::rename(&self.path, backup)?;
        let directory = self.path.parent().expect("journal path has parent");
        let prefix = format!(
            "{}.corrupt-",
            self.path.file_stem().unwrap().to_string_lossy()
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
}

fn redact_for_persistence(event: &SessionEvent) -> SessionEvent {
    let mut persisted = event.clone();
    if let SessionEventKind::Unknown { payload, .. } = &mut persisted.event {
        *payload = serde_json::Value::Null;
    }
    persisted
}

/// Command details and aggregated turn diffs replace their previous values.
/// Keep the latest payload and
/// every sequence/status record: replay cursors stay contiguous, while a long
/// streaming command occupies one bounded output in the durable snapshot.
/// How many of the latest task lists, command lists and settings a
/// checkpoint leaves whole. The newest says how things stand; a few before it
/// show how it came to, for a reader of the recent record.
const WHOLE_STATES_KEPT: usize = 8;

/// Keep the latest of what is recorded whole each time it changes, and leave
/// the earlier ones as their place in the sequence: a command's detail and a
/// turn's diff, per call and per turn; the conversation's tasks, commands,
/// settings and resident roster, of which the last says how things stand (the
/// last few are left). A day's work repeated them into most of a 16 MiB
/// record -- 300 task lists were 10 MiB of the user's Codex conversation, 397
/// command lists 6 MiB of their Grok Build one -- and a record
/// at its limit stopped recording.
fn coalesce_replacing_details(events: &mut [SessionEvent]) {
    let mut latest = std::collections::HashSet::new();
    let mut latest_diff = std::collections::HashSet::new();
    let (mut tasks_kept, mut commands_kept, mut options_kept, mut roster_kept) = (0, 0, 0, 0);
    // Whether this one is beyond those left whole, counting it.
    let superseded = |kept: &mut usize| {
        *kept += 1;
        *kept > WHOLE_STATES_KEPT
    };
    for event in events.iter_mut().rev() {
        match &mut event.event {
            SessionEventKind::TasksChanged { tasks } if superseded(&mut tasks_kept) => {
                tasks.items.clear();
                tasks.live_background.clear();
                tasks.last_message = None;
            }
            SessionEventKind::CommandsChanged { commands } if superseded(&mut commands_kept) => {
                commands.clear();
            }
            SessionEventKind::ConfigOptionsChanged { config_options }
                if superseded(&mut options_kept) =>
            {
                config_options.clear();
            }
            SessionEventKind::ResidentSessions { sessions } if superseded(&mut roster_kept) => {
                sessions.clear();
            }
            _ => {}
        }
        if let SessionEventKind::TurnDiffUpdated { diff } = &mut event.event
            && diff.is_some()
            && !latest_diff.insert(event.turn_id.clone())
        {
            *diff = None;
        }
        if let SessionEventKind::ToolCall {
            tool_call_id,
            detail,
            ..
        } = &mut event.event
            && matches!(detail, Some(synchord_protocol::ToolDetail::Command { .. }))
            && !latest.insert((event.turn_id.clone(), tool_call_id.clone()))
        {
            *detail = None;
        }
    }
}

/// Drop the detail of the oldest quarter of the tool calls that still have
/// one, and any diff among them. False once nothing is left to drop. The last
/// resort of a record at its limit: the words and the order stay.
fn shed_oldest_details(events: &mut [SessionEvent]) -> bool {
    let heavy = |event: &SessionEvent| {
        matches!(
            event.event,
            SessionEventKind::ToolCall {
                detail: Some(_),
                ..
            } | SessionEventKind::TurnDiffUpdated { diff: Some(_) }
        )
    };
    let total = events.iter().filter(|event| heavy(event)).count();
    if total == 0 {
        return false;
    }
    let mut left = total.div_ceil(4);
    for event in events.iter_mut() {
        if left == 0 {
            break;
        }
        match &mut event.event {
            SessionEventKind::ToolCall { detail, .. } if detail.is_some() => *detail = None,
            SessionEventKind::TurnDiffUpdated { diff } if diff.is_some() => *diff = None,
            _ => continue,
        }
        left -= 1;
    }
    true
}

/// One turn's events as far as they are written, for a reader that is not the
/// session's writer. Nothing is opened for writing, repaired or quarantined: a
/// line still being appended, or any line that does not parse, is skipped.
///
/// The journal is read before the compacted prefix: compaction writes the
/// prefix first and the shortened journal second, so whichever journal this
/// reads, the prefix read after it covers what that journal lacks.
pub(crate) fn read_turn(
    root: &Path,
    session_id: &SessionId,
    turn_id: &TurnId,
) -> Vec<SessionEvent> {
    read_session(root, session_id)
        .into_iter()
        .filter(|event| event.turn_id.as_ref() == Some(turn_id))
        .collect()
}

/// Every event of a conversation as far as it is written, in order, read as
/// `read_turn` reads one turn's.
pub(crate) fn read_session(root: &Path, session_id: &SessionId) -> Vec<SessionEvent> {
    let mut events = std::collections::BTreeMap::new();
    if let Ok(file) = File::open(journal_path(&root.join(EVENTS_DIRECTORY), session_id)) {
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        // The first line is the header, not an event.
        let _ = reader.read_until(b'\n', &mut line);
        loop {
            line.clear();
            let Ok(count) = reader.read_until(b'\n', &mut line) else {
                break;
            };
            if count == 0 || line.last() != Some(&b'\n') {
                break;
            }
            line.pop();
            if line.len() > MAX_EVENT_BYTES {
                continue;
            }
            if let Ok(event) = serde_json::from_slice::<SessionEvent>(&line)
                && &event.session_id == session_id
            {
                events.entry(event.seq).or_insert(event);
            }
        }
    }
    if let Ok(Some(record)) = session_snapshot::read_passive(root, session_id) {
        for event in record.events {
            events.entry(event.seq).or_insert(event);
        }
    }
    events.into_values().collect()
}

pub(crate) fn journal_path(directory: &Path, session_id: &SessionId) -> PathBuf {
    let encoded = encoded_session_id(session_id);
    directory.join(format!("{encoded}.jsonl"))
}

pub(crate) fn encoded_session_id(session_id: &SessionId) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(session_id.as_str())
}

/// Events of the newest `turns` turns, from that turn's `turn_started`, in
/// their existing order. A record with no turns is returned whole. More turns
/// than exist returns the whole record and zero omitted. Zero returns nothing.
/// The caller filters `seq > afterSeq` first; the omitted count is inside
/// that filtered list. Events before the cutoff `turn_started` are dropped
/// and are not turns.
///
/// `session.events` does not call this. A completed-history block records
/// sequence ranges, not how many turns it holds, so choosing only the blocks
/// that cover the last N turns and still reporting how many turns were left
/// out needs a count the head does not have. Adding that field to a schema 2
/// descriptor would make an agentd that denies unknown fields quarantine the
/// snapshot. `snapshot.turns` is not that count.
#[cfg(test)]
fn latest_turn_window(mut events: Vec<SessionEvent>, turns: u64) -> (Vec<SessionEvent>, u64) {
    let mut starts = Vec::new();
    for (index, event) in events.iter().enumerate() {
        if matches!(event.event, SessionEventKind::TurnStarted { .. }) {
            starts.push(index);
        }
    }
    let total = starts.len() as u64;
    if turns == 0 {
        return (Vec::new(), total);
    }
    if turns >= total {
        return (events, 0);
    }
    let omitted = total - turns;
    let start = starts[omitted as usize];
    (events.split_off(start), omitted)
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
    use synchord_protocol::{SessionEventKind, TurnId};

    use super::*;

    #[test]
    fn turn_clocks_measure_elapsed_time_without_resetting_or_using_wall_clock_jumps() {
        use std::time::Duration;
        use synchord_protocol::TurnStatus;
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let turn = TurnId::new();
        let start = SessionEventKind::TurnStarted {
            skill: None,
            prompt: "inspect".into(),
            attachments: vec![],
            mentions: Vec::new(),
            origin: None,
        };
        let now = Instant::now();
        assert_eq!(
            journal.measure_turn(Some(&turn), &start, now, 1000),
            Some(SessionEventKind::TurnTiming {
                started_at_unix_ms: 1000,
                elapsed_ms: None
            })
        );
        assert_eq!(
            journal
                .clone()
                .measure_turn(Some(&turn), &start, now + Duration::from_secs(5), 6000),
            None
        );
        let complete = SessionEventKind::TurnCompleted {
            status: TurnStatus::Cancelled,
            stop_reason: "cancelled".into(),
        };
        assert_eq!(
            journal.measure_turn(Some(&TurnId::new()), &complete, now, 0),
            None
        );
        let timing = journal.measure_turn(
            Some(&turn),
            &complete,
            now + Duration::from_millis(578_000),
            50,
        );
        assert_eq!(
            timing,
            Some(SessionEventKind::TurnTiming {
                started_at_unix_ms: 1000,
                elapsed_ms: Some(578_000)
            })
        );
        assert_eq!(journal.measure_turn(Some(&turn), &complete, now, 0), None);

        // A recovered process must not count downtime as work on an old turn.
        journal.measure_turn(Some(&turn), &start, now, 1000);
        let reopened = EventJournal::open(root.path(), session_id).unwrap();
        assert_eq!(
            reopened.measure_turn(
                Some(&turn),
                &complete,
                now + Duration::from_secs(99),
                100000
            ),
            None
        );
        journal.measure_turn(
            None,
            &SessionEventKind::AgentExited { exit_code: Some(1) },
            now,
            0,
        );
        assert_eq!(journal.measure_turn(Some(&turn), &complete, now, 0), None);
    }

    pub(super) fn event(session_id: &SessionId, seq: u64) -> SessionEvent {
        SessionEvent {
            session_id: session_id.clone(),
            seq,
            turn_id: Some(TurnId::new()),
            event: SessionEventKind::AgentMessageChunk {
                text: format!("chunk {seq}"),
            },
        }
    }

    #[test]
    fn passive_pages_and_overviews_do_not_decode_unrelated_completed_blocks() {
        let root = tempfile::tempdir().unwrap();
        let id = SessionId::new();
        let journal = EventJournal::open(root.path(), id.clone()).unwrap();
        let mut events = Vec::new();
        for i in 0..3 {
            let turn_id = Some(TurnId::parse(format!("native-{i}")).unwrap());
            let mut kinds = vec![
                SessionEventKind::TurnStarted {
                    prompt: format!("prompt-{i}"),
                    attachments: vec![],
                    mentions: Vec::new(),
                    skill: None,
                    origin: None,
                },
                SessionEventKind::AgentMessageChunk {
                    text: format!("answer-{i}"),
                },
            ];
            if i != 2 {
                kinds.push(SessionEventKind::TurnCompleted {
                    status: synchord_protocol::TurnStatus::Completed,
                    stop_reason: "end_turn".into(),
                });
            } else {
                kinds.push(SessionEventKind::ApprovalRequested {
                    approval_id: synchord_protocol::ApprovalId::new(),
                    title: "active approval".into(),
                    options: vec![],
                    detail: None,
                });
            }
            for event in kinds {
                let event = SessionEvent {
                    session_id: id.clone(),
                    turn_id: turn_id.clone(),
                    seq: events.len() as u64 + 1,
                    event,
                };
                journal.append(&event).unwrap();
                events.push(event);
            }
        }
        journal.compact(&apply_all(&id, &events)).unwrap();
        let head: serde_json::Value = serde_json::from_slice(
            &fs::read(
                root.path()
                    .join("snapshots")
                    .join(format!("{}.json", encoded_session_id(&id))),
            )
            .unwrap(),
        )
        .unwrap();
        let old = root
            .path()
            .join("snapshots")
            .join(format!("{}.segments", encoded_session_id(&id)))
            .join(format!(
                "{}.json",
                head["segments"][0]["sha256"].as_str().unwrap()
            ));
        fs::write(old, b"damaged old block").unwrap();
        let page = EventJournal::read_passive(root.path(), &id, 3).unwrap();
        assert_eq!(page.events, events[3..]);
        assert!(!page.compacted_prefix_omitted);
        let state = EventJournal::read_passive_state(root.path(), &id).unwrap();
        assert_eq!(state.events, events[6..]);
        assert!(
            matches!(&state.events.last().unwrap().event, SessionEventKind::ApprovalRequested { title, .. } if title == "active approval")
        );
        assert_eq!(
            state.snapshot.unwrap().runtime,
            synchord_protocol::SessionRuntimeState::Running
        );
        assert!(EventJournal::read_passive(root.path(), &id, 0).is_err());
        assert!(EventJournal::open(root.path(), id.clone()).is_err());
        assert_eq!(
            EventJournal::read_passive(root.path(), &id, 6)
                .unwrap()
                .events,
            events[6..]
        );
    }

    #[test]
    fn replay_cursors_page_a_sealed_turn_and_then_merge_the_mutable_journal() {
        let root = tempfile::tempdir().unwrap();
        let id = SessionId::new();
        let journal = EventJournal::open(root.path(), id.clone()).unwrap();
        let turn = TurnId::parse("native-original").unwrap();
        let mut events = Vec::new();
        for seq in 1..=1201 {
            let event = SessionEvent {
                session_id: id.clone(),
                turn_id: Some(turn.clone()),
                seq,
                event: match seq {
                    1 => SessionEventKind::TurnStarted {
                        prompt: "original prompt".into(),
                        skill: None,
                        attachments: vec![],
                        mentions: Vec::new(),
                        origin: None,
                    },
                    1201 => SessionEventKind::TurnCompleted {
                        status: synchord_protocol::TurnStatus::Completed,
                        stop_reason: "end_turn".into(),
                    },
                    _ => SessionEventKind::AgentMessageChunk {
                        text: format!("chunk {seq}"),
                    },
                },
            };
            journal.append(&event).unwrap();
            events.push(event);
        }
        journal.compact(&apply_all(&id, &events)).unwrap();
        for seq in 1202..=1203 {
            let e = event(&id, seq);
            journal.append(&e).unwrap();
            events.push(e);
        }
        let first = EventJournal::read_passive(root.path(), &id, 0).unwrap();
        assert_eq!(first.events, events[..MAX_REPLAY_EVENTS]);
        assert!(first.has_more && !first.compacted_prefix_omitted);
        let next =
            EventJournal::read_passive(root.path(), &id, first.events.last().unwrap().seq).unwrap();
        assert_eq!(next.events, events[MAX_REPLAY_EVENTS..]);
        assert!(!next.has_more && !next.compacted_prefix_omitted);
        assert_eq!(
            EventJournal::read_passive_all(root.path(), &id)
                .unwrap()
                .events,
            events
        );
    }

    #[test]
    fn persists_and_pages_events_across_reopen() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        journal.append(&event(&session_id, 1)).unwrap();
        journal.append(&event(&session_id, 2)).unwrap();

        let reopened = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let page = reopened.read_after(1).unwrap();
        assert_eq!(page.events.len(), 1);
        assert_eq!(page.events[0].seq, 2);
        assert!(matches!(
            &page.events[0].event,
            SessionEventKind::AgentMessageChunk { text } if text == "chunk 2"
        ));
        assert!(!page.has_more);
        reopened.append(&event(&session_id, 3)).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_sharing_denial_keeps_the_journal_and_retries_after_release() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        let id = SessionId::new();
        let journal = EventJournal::open(root.path(), id.clone()).unwrap();
        journal.append(&event(&id, 1)).unwrap();
        let path = journal.path.clone();
        drop(journal);
        let before = fs::read(&path).unwrap();
        let held = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert!(matches!(
            EventJournal::read_passive_state(root.path(), &id),
            Err(EventJournalError::Io(_))
        ));
        assert!(matches!(
            EventJournal::open(root.path(), id.clone()),
            Err(EventJournalError::Io(_))
        ));
        drop(held);
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(
            EventJournal::read_passive_state(root.path(), &id)
                .unwrap()
                .events
                .len(),
            1
        );
        let reopened = EventJournal::open(root.path(), id.clone()).unwrap();
        reopened.append(&event(&id, 2)).unwrap();
        assert_eq!(reopened.read_after(0).unwrap().events.len(), 2);
    }

    #[test]
    fn interrupted_append_keeps_the_complete_prefix_for_passive_read_and_reopen() {
        for tail in ["partial_json", "partial_utf8", "complete_json"] {
            let root = tempfile::tempdir().unwrap();
            let id = SessionId::new();
            let journal = EventJournal::open(root.path(), id.clone()).unwrap();
            let first = event(&id, 1);
            let second = event(&id, 2);
            journal.append(&first).unwrap();
            journal.append(&second).unwrap();
            let committed = fs::read(&journal.path).unwrap();
            let third = event(&id, 3);
            let serialized = serde_json::to_vec(&third).unwrap();
            let unfinished = match tail {
                "partial_json" => &serialized[..serialized.len() / 2],
                "partial_utf8" => b"{\"text\":\"\xe4\xb8".as_slice(),
                _ => serialized.as_slice(),
            };
            OpenOptions::new()
                .append(true)
                .open(&journal.path)
                .unwrap()
                .write_all(unfinished)
                .unwrap();
            let interrupted = fs::read(&journal.path).unwrap();

            // The sidebar and history readers do not mutate a record while
            // showing its complete events, even before a session is opened.
            let passive = EventJournal::read_passive_all(root.path(), &id).unwrap();
            assert_eq!(passive.events, vec![first.clone(), second.clone()]);
            assert_eq!(
                read_session(root.path(), &id),
                vec![first.clone(), second.clone()]
            );
            assert_eq!(fs::read(&journal.path).unwrap(), interrupted);

            // An earlier crash during repair may have left its own partial
            // temporary file. It is never promoted in place of the prefix.
            let leftover = journal
                .path
                .with_file_name(format!("{}.next-abandoned.jsonl", encoded_session_id(&id)));
            fs::write(&leftover, b"partial repair").unwrap();
            let reopened = EventJournal::open(root.path(), id.clone()).unwrap();
            assert_eq!(fs::read(&journal.path).unwrap(), committed);
            assert!(!leftover.exists());
            assert_eq!(reopened.read_after(0).unwrap().events, vec![first, second]);
            reopened.append(&third).unwrap();
            let again = EventJournal::open(root.path(), id).unwrap();
            assert_eq!(again.read_after(2).unwrap().events, vec![third]);
            assert!(
                !fs::read_dir(root.path().join(EVENTS_DIRECTORY))
                    .unwrap()
                    .filter_map(Result::ok)
                    .any(|entry| entry.file_name().to_string_lossy().contains(".corrupt-"))
            );
        }
    }

    #[test]
    fn malformed_complete_tail_is_not_mistaken_for_an_interrupted_append() {
        let root = tempfile::tempdir().unwrap();
        let id = SessionId::new();
        let journal = EventJournal::open(root.path(), id.clone()).unwrap();
        journal.append(&event(&id, 1)).unwrap();
        OpenOptions::new()
            .append(true)
            .open(&journal.path)
            .unwrap()
            .write_all(b"{\"broken\":\n")
            .unwrap();

        assert!(EventJournal::read_passive_all(root.path(), &id).is_err());
        EventJournal::open(root.path(), id).unwrap();
        assert!(
            fs::read_dir(root.path().join(EVENTS_DIRECTORY))
                .unwrap()
                .filter_map(Result::ok)
                .any(|entry| entry.file_name().to_string_lossy().contains(".corrupt-"))
        );
    }

    #[test]
    fn owning_open_cleans_only_this_sessions_regular_staging_files_in_events() {
        let root = tempfile::tempdir().unwrap();
        let id = SessionId::new();
        let journal = EventJournal::open(root.path(), id.clone()).unwrap();
        journal.append(&event(&id, 1)).unwrap();
        let directory = root.path().join(EVENTS_DIRECTORY);
        let prefix = format!("{}.next-", encoded_session_id(&id));
        let stale = directory.join(format!("{prefix}abandoned.jsonl"));
        fs::write(&stale, b"half a repair").unwrap();
        let kept = [
            directory.join(format!("{prefix}.jsonl")),
            directory.join(format!("{prefix}other.json")),
            directory.join(format!("{}x.next-other.jsonl", encoded_session_id(&id))),
            root.path().join(format!("{prefix}outside.jsonl")),
        ];
        for path in &kept {
            fs::write(path, b"keep").unwrap();
        }
        let subdirectory = directory.join(format!("{prefix}directory.jsonl"));
        fs::create_dir(&subdirectory).unwrap();
        let nested = subdirectory.join(format!("{prefix}nested.jsonl"));
        fs::write(&nested, b"keep").unwrap();
        #[cfg(unix)]
        let link = directory.join(format!("{prefix}link.jsonl"));
        #[cfg(unix)]
        std::os::unix::fs::symlink(&kept[3], &link).unwrap();
        EventJournal::read_passive_all(root.path(), &id).unwrap();
        assert!(stale.exists());
        EventJournal::open(root.path(), id).unwrap();
        assert!(!stale.exists());
        assert!(subdirectory.is_dir());
        for path in kept.into_iter().chain([nested]) {
            assert_eq!(fs::read(path).unwrap(), b"keep");
        }
        #[cfg(unix)]
        assert!(fs::symlink_metadata(link).unwrap().file_type().is_symlink());
    }

    #[test]
    fn corrupt_data_is_quarantined_and_reset() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        fs::write(&journal.path, b"not json\n").unwrap();

        let recovered = EventJournal::open(root.path(), session_id.clone()).unwrap();
        assert!(recovered.read_after(0).unwrap().events.is_empty());
        assert_eq!(
            fs::read_dir(root.path().join(EVENTS_DIRECTORY))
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
    fn rejects_sequence_gaps_and_oversized_events() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        assert!(matches!(
            journal.append(&event(&session_id, 2)),
            Err(EventJournalError::Invalid(_))
        ));
        let oversized = SessionEvent {
            session_id,
            seq: 1,
            turn_id: None,
            event: SessionEventKind::AgentMessageChunk {
                text: "x".repeat(MAX_EVENT_BYTES),
            },
        };
        assert!(matches!(
            journal.append(&oversized),
            Err(EventJournalError::Capacity(_))
        ));
        journal
            .state
            .lock()
            .expect("event journal lock poisoned")
            .bytes = MAX_JOURNAL_BYTES;
        assert!(matches!(
            journal.append(&event(&journal.session_id, 1)),
            Err(EventJournalError::Capacity(_))
        ));
    }

    /// Settings with a long catalog, said whole at every change.
    fn settings(session_id: &SessionId, seq: u64, bytes: usize) -> SessionEvent {
        use synchord_protocol::{
            SessionConfigChangeBehavior, SessionConfigChoice, SessionConfigOption,
            SessionConfigValue,
        };
        SessionEvent {
            session_id: session_id.clone(),
            seq,
            turn_id: None,
            event: SessionEventKind::ConfigOptionsChanged {
                config_options: vec![SessionConfigOption {
                    id: "model".into(),
                    name: "Model".into(),
                    description: None,
                    category: None,
                    current_value: SessionConfigValue::String(format!("model-{seq}")),
                    choices: vec![SessionConfigChoice {
                        value: "model".into(),
                        name: "x".repeat(bytes),
                        description: None,
                    }],
                    change_behavior: SessionConfigChangeBehavior::Live,
                }],
            },
        }
    }

    fn tasks(session_id: &SessionId, seq: u64, description: &str) -> SessionEvent {
        SessionEvent {
            session_id: session_id.clone(),
            seq,
            turn_id: None,
            event: SessionEventKind::TasksChanged {
                tasks: serde_json::from_value(serde_json::json!({
                    "items": [{"id": "task", "description": description, "ambient": false}],
                    "liveBackground": [{"id": "task", "description": description, "ambient": false}],
                    "observing": true,
                    "lastMessage": description,
                }))
                .unwrap(),
            },
        }
    }

    fn commands(session_id: &SessionId, seq: u64, description: &str) -> SessionEvent {
        SessionEvent {
            session_id: session_id.clone(),
            seq,
            turn_id: None,
            event: SessionEventKind::CommandsChanged {
                commands: serde_json::from_value(serde_json::json!([{
                    "name": "agents", "description": description, "aliases": [],
                    "action": {"type": "show_subagents"},
                }]))
                .unwrap(),
            },
        }
    }

    /// A Codex conversation whose record reached its limit: its journal then
    /// filled between two checkpoints, and nothing
    /// more was recorded -- reopened, the conversation stopped two hours
    /// earlier while its Agent worked on. A full journal sheds what it holds
    /// twice over and takes the event; the sequence stays whole.
    #[test]
    fn a_full_journal_sheds_what_it_repeats_and_keeps_recording() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let mut snapshot = view(&session_id, 0);
        // No checkpoint is taken on settings: 48 of them at 400 KiB are more
        // than the journal may hold.
        for seq in 1..=48 {
            let event = settings(&session_id, seq, 400 * 1024);
            snapshot.apply_event(&event);
            journal.persist_emitted(&snapshot, &event).unwrap();
        }
        assert!(fs::metadata(&journal.path).unwrap().len() < MAX_JOURNAL_BYTES);
        let reopened = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let (mut after, mut read) = (0, Vec::new());
        loop {
            let page = reopened.read_after(after).unwrap();
            after = page.events.last().map_or(after, |event| event.seq);
            read.extend(page.events);
            if !page.has_more {
                break;
            }
        }
        assert_eq!(
            read.iter().map(|event| event.seq).collect::<Vec<_>>(),
            (1..=48).collect::<Vec<_>>()
        );
        let mut reconstructed = view(&session_id, 0);
        reconstructed.apply_events(&read);
        assert_eq!(reconstructed, snapshot);
    }

    /// What says how things stand, whole each time -- the tasks, the commands,
    /// the settings -- is kept for its last few: 300 task lists were 10 MiB of
    /// the 16 the user's Codex conversation could hold, 397 command lists
    /// 6 MiB of their Grok Build one.
    #[test]
    fn checkpoints_keep_the_latest_tasks_commands_and_settings_whole() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        const ROUNDS: u64 = WHOLE_STATES_KEPT as u64 + 2;
        let mut events = Vec::new();
        for round in 0..ROUNDS {
            events.push(tasks(&session_id, round * 3 + 1, &format!("round {round}")));
            events.push(commands(
                &session_id,
                round * 3 + 2,
                &format!("round {round}"),
            ));
            events.push(settings(&session_id, round * 3 + 3, 8));
        }
        events.push(event(&session_id, ROUNDS * 3 + 1));
        for event in &events {
            journal.append(event).unwrap();
        }
        let expected = apply_all(&session_id, &events);
        journal.compact(&expected).unwrap();
        let record = session_snapshot::load(root.path(), &session_id)
            .unwrap()
            .expect("checkpoint");
        let said: Vec<usize> = record
            .events
            .iter()
            .map(|event| match &event.event {
                SessionEventKind::TasksChanged { tasks } => {
                    tasks.items.len() + tasks.live_background.len()
                }
                SessionEventKind::CommandsChanged { commands } => commands.len(),
                SessionEventKind::ConfigOptionsChanged { config_options } => config_options.len(),
                _ => 9,
            })
            .collect();
        // Each keeps its place; the two oldest rounds say nothing any more.
        let mut kept = vec![0; 6];
        kept.extend((0..WHOLE_STATES_KEPT).flat_map(|_| [2, 1, 1]));
        kept.push(9);
        assert_eq!(said, kept);
        let page = EventJournal::open(root.path(), session_id.clone())
            .unwrap()
            .read_after(0)
            .unwrap();
        let mut replayed = view(&session_id, 0);
        replayed.apply_events(&page.events);
        assert_eq!(replayed, expected);
        assert_eq!(page.snapshot.expect("durable snapshot"), expected);
    }

    #[test]
    fn an_old_roster_is_cleared_once_newer_ones_are_kept() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let mut events = Vec::new();
        for seq in 1..=(WHOLE_STATES_KEPT as u64 + 1) {
            events.push(SessionEvent {
                session_id: session_id.clone(),
                seq,
                turn_id: None,
                event: SessionEventKind::ResidentSessions {
                    sessions: vec![synchord_protocol::ResidentSession {
                        id: format!("session-{seq}"),
                        title: None,
                        cwd: None,
                        worktree: false,
                        model: None,
                        reasoning_effort: None,
                        activity: None,
                        resident: true,
                        changed_at_unix_ms: None,
                        origin: None,
                    }],
                },
            });
        }
        for event in &events {
            journal.append(event).unwrap();
        }
        journal.compact(&apply_all(&session_id, &events)).unwrap();
        let record = session_snapshot::load(root.path(), &session_id)
            .unwrap()
            .expect("checkpoint");
        let counts: Vec<usize> = record
            .events
            .iter()
            .map(|event| match &event.event {
                SessionEventKind::ResidentSessions { sessions } => sessions.len(),
                other => panic!("roster event, got {other:?}"),
            })
            .collect();
        let mut expected = vec![0];
        expected.extend(std::iter::repeat_n(1, WHOLE_STATES_KEPT));
        assert_eq!(counts, expected);
        let latest = record.snapshot.resident_sessions.expect("roster");
        assert_eq!(latest.len(), 1);
        assert_eq!(latest[0].id, format!("session-{}", WHOLE_STATES_KEPT + 1));
    }

    /// The last resort of a record at its limit: the oldest evidence goes, a
    /// quarter at a time, and the words and their order stay.
    #[test]
    fn a_record_at_its_limit_gives_up_its_oldest_tool_details_first() {
        use synchord_protocol::{ToolCallId, ToolCallStatus, ToolDetail, ToolText};
        let session_id = SessionId::new();
        let tool = |seq: u64| SessionEvent {
            session_id: session_id.clone(),
            seq,
            turn_id: Some(TurnId::new()),
            event: SessionEventKind::ToolCall {
                tool_call_id: ToolCallId::parse(format!("call-{seq}")).unwrap(),
                title: "check".into(),
                status: ToolCallStatus::Completed,
                kind: None,
                detail: Some(ToolDetail::Command {
                    command: "check".into(),
                    cwd: None,
                    output: Some(ToolText {
                        text: "output".into(),
                        output_readable: false,
                        omitted_bytes: None,
                    }),
                    exit_code: None,
                    duration_ms: None,
                    description: None,
                    git_operation: None,
                }),
            },
        };
        let mut events: Vec<SessionEvent> = (1..=8)
            .map(|seq| {
                if seq == 4 {
                    event(&session_id, seq)
                } else {
                    tool(seq)
                }
            })
            .collect();
        let detailed = |events: &[SessionEvent]| -> Vec<u64> {
            events
                .iter()
                .filter(|event| {
                    matches!(
                        event.event,
                        SessionEventKind::ToolCall {
                            detail: Some(_),
                            ..
                        }
                    )
                })
                .map(|event| event.seq)
                .collect()
        };
        assert!(shed_oldest_details(&mut events));
        assert_eq!(detailed(&events), [3, 5, 6, 7, 8]);
        assert_eq!(events.len(), 8);
        while shed_oldest_details(&mut events) {}
        assert!(detailed(&events).is_empty());
        assert!(matches!(
            events[3].event,
            SessionEventKind::AgentMessageChunk { .. }
        ));
    }

    #[test]
    fn preserves_unsupported_newer_schema() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        fs::write(
            &journal.path,
            format!("{{\"schemaVersion\":99,\"sessionId\":\"{session_id}\"}}\n"),
        )
        .unwrap();
        assert!(matches!(
            EventJournal::open(root.path(), session_id),
            Err(EventJournalError::UnsupportedSchema(99))
        ));
        assert!(journal.path.exists());
    }

    #[test]
    fn retention_removes_journals_without_a_retained_identity() {
        let root = tempfile::tempdir().unwrap();
        let retained = SessionId::new();
        let expired = SessionId::new();
        let retained_journal = EventJournal::open(root.path(), retained.clone()).unwrap();
        let expired_journal = EventJournal::open(root.path(), expired).unwrap();

        prune_except(root.path(), &[retained]).unwrap();

        assert!(retained_journal.path.exists());
        assert!(!expired_journal.path.exists());
    }

    #[test]
    fn strips_opaque_vendor_payloads_before_persistence() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        journal
            .append(&SessionEvent {
                session_id,
                seq: 1,
                turn_id: None,
                event: SessionEventKind::Unknown {
                    name: "vendor/account/updated".to_owned(),
                    payload: serde_json::json!({"accessToken": "must-not-persist"}),
                },
            })
            .unwrap();

        let page = journal.read_after(0).unwrap();
        assert!(matches!(
            &page.events[0].event,
            SessionEventKind::Unknown { payload, .. } if payload.is_null()
        ));
        assert!(
            !fs::read_to_string(journal.path)
                .unwrap()
                .contains("must-not-persist")
        );
    }

    #[test]
    fn replay_pages_and_corrupt_backup_retention_are_bounded() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let mut bytes = fs::read(&journal.path).unwrap();
        for seq in 1..=MAX_REPLAY_EVENTS as u64 + 1 {
            serde_json::to_writer(&mut bytes, &event(&session_id, seq)).unwrap();
            bytes.push(b'\n');
        }
        fs::write(&journal.path, bytes).unwrap();
        let reopened = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let page = reopened.read_after(0).unwrap();
        assert_eq!(page.events.len(), MAX_REPLAY_EVENTS);
        assert!(page.has_more);

        for _ in 0..5 {
            fs::write(&journal.path, b"broken\n").unwrap();
            EventJournal::open(root.path(), session_id.clone()).unwrap();
        }
        let corrupt_count = fs::read_dir(root.path().join(EVENTS_DIRECTORY))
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
    fn creates_user_only_journal_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(root.path(), SessionId::new()).unwrap();
        assert_eq!(
            fs::metadata(root.path().join(EVENTS_DIRECTORY))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(journal.path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    pub(super) fn view(session_id: &SessionId, seq: u64) -> SessionSnapshot {
        SessionSnapshot {
            session_id: session_id.clone(),
            workspace_root: synchord_protocol::WorkspaceRootId::parse("root-1").unwrap(),
            workspace_path: crate::test_paths::agent_path("workspace"),
            transport: synchord_protocol::SessionTransport::Native,
            seq,
            runtime: synchord_protocol::SessionRuntimeState::Ready,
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
            pending_plan: None,
            messages_closed: None,
            resident_sessions: None,
            turns: Vec::new(),
        }
    }

    #[test]
    fn image_input_capability_changes_are_saved_before_any_turn_completes() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let mut snapshot = view(&session_id, 0);
        snapshot.accepts_image_prompts = true;
        for (index, declared) in [Some(true), Some(false), None].into_iter().enumerate() {
            snapshot.image_input_supported = declared;
            let event = settings(&session_id, index as u64 + 1, 8);
            snapshot.apply_event(&event);
            journal.persist_emitted(&snapshot, &event).unwrap();
            let persisted = EventJournal::read_passive_state(root.path(), &session_id)
                .unwrap()
                .snapshot
                .unwrap();
            assert_eq!(persisted.image_input_supported, declared);
            assert_eq!(persisted.config_options, snapshot.config_options);
            assert!(persisted.turns.is_empty());
        }
    }

    pub(super) fn apply_all(session_id: &SessionId, events: &[SessionEvent]) -> SessionSnapshot {
        let mut snapshot = view(session_id, 0);
        snapshot.apply_events(events);
        snapshot
    }

    /// `session.events` uses a passive reader while the live one appends
    /// and compacts. Every read is whole: no gap where a compaction fell
    /// between reading the snapshot record and the journal, and no line still
    /// being written taken for corruption, which quarantined the live journal.
    #[test]
    fn a_passive_journal_reader_meets_no_half_done_write() {
        use std::sync::atomic::{AtomicBool, Ordering};
        const EVENTS: u64 = 48;
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let done = Arc::new(AtomicBool::new(false));
        let writer = {
            let (journal, session_id, done) = (journal.clone(), session_id.clone(), done.clone());
            std::thread::spawn(move || {
                let mut events = Vec::new();
                for seq in 1..=EVENTS {
                    // Large enough that a write is not seen whole at once.
                    let mut event = event(&session_id, seq);
                    event.event = SessionEventKind::AgentMessageChunk {
                        text: "x".repeat(48 * 1024),
                    };
                    journal.append(&event).unwrap();
                    events.push(event);
                    if seq % 8 == 0 {
                        journal.compact(&apply_all(&session_id, &events)).unwrap();
                    }
                }
                done.store(true, Ordering::SeqCst);
            })
        };
        let read_all = || {
            let reader = EventJournal::reader(root.path(), &session_id);
            let (mut seqs, mut after) = (Vec::new(), 0);
            loop {
                let page = reader.read_after(after).unwrap();
                seqs.extend(page.events.iter().map(|event| event.seq));
                after = seqs.last().copied().unwrap_or(after);
                if !page.has_more {
                    return seqs;
                }
            }
        };
        while !done.load(Ordering::SeqCst) {
            let seqs = read_all();
            assert_eq!(seqs, (1..=seqs.len() as u64).collect::<Vec<_>>());
        }
        writer.join().unwrap();
        assert_eq!(read_all(), (1..=EVENTS).collect::<Vec<_>>());
        let quarantined = fs::read_dir(root.path().join(EVENTS_DIRECTORY))
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().contains(".corrupt-"));
        assert!(!quarantined, "the live journal was taken for corrupt");
    }

    #[test]
    fn compact_then_reconstructs_from_snapshot_and_journal_tail() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let mut events = Vec::new();
        for seq in 1..=6 {
            let event = event(&session_id, seq);
            journal.append(&event).unwrap();
            events.push(event);
        }
        let expected = apply_all(&session_id, &events);
        let at_four = apply_all(&session_id, &events[..4]);
        journal.compact(&at_four).unwrap();

        let reopened = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let page = reopened.read_after(0).unwrap();
        assert_eq!(page.snapshot_seq, 4);
        assert!(!page.compacted_prefix_omitted);
        assert_eq!(
            page.events
                .iter()
                .map(|event| event.seq)
                .collect::<Vec<_>>(),
            vec![1, 2, 3, 4, 5, 6]
        );
        let mut reconstructed = page.snapshot.expect("durable snapshot");
        reconstructed.apply_events(
            &page
                .events
                .iter()
                .filter(|event| event.seq > 4)
                .cloned()
                .collect::<Vec<_>>(),
        );
        assert_eq!(reconstructed, expected);

        let after_prefix = reopened.read_after(4).unwrap();
        assert!(!after_prefix.compacted_prefix_omitted);
        assert_eq!(after_prefix.events.len(), 2);
        reopened.append(&event(&session_id, 7)).unwrap();
        assert_eq!(reopened.read_after(6).unwrap().events[0].seq, 7);
    }

    #[test]
    fn streaming_commands_checkpoint_without_repeating_output_or_losing_cursors() {
        use synchord_protocol::{
            ToolCallId, ToolCallStatus, ToolDetail, ToolKind, ToolText, TurnStatus,
        };
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let turn_id = TurnId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let mut snapshot = view(&session_id, 0);
        for seq in 1..=180 {
            let event = SessionEvent {
                session_id: session_id.clone(),
                seq,
                turn_id: Some(turn_id.clone()),
                event: SessionEventKind::ToolCall {
                    tool_call_id: ToolCallId::parse("command").unwrap(),
                    title: "check".into(),
                    status: ToolCallStatus::InProgress,
                    kind: Some(ToolKind::Execute),
                    detail: Some(ToolDetail::Command {
                        command: "check".into(),
                        cwd: None,
                        output: Some(ToolText {
                            text: format!("{} END {seq}", "x".repeat(16_000)),
                            output_readable: false,
                            omitted_bytes: Some(seq * 16_000),
                        }),
                        exit_code: None,
                        duration_ms: None,
                        description: None,
                        git_operation: None,
                    }),
                },
            };
            snapshot.apply_event(&event);
            journal.persist_emitted(&snapshot, &event).unwrap();
        }
        assert!(
            session_snapshot::load(root.path(), &session_id)
                .unwrap()
                .is_some(),
            "checkpoint during the running command"
        );
        let done = SessionEvent {
            session_id: session_id.clone(),
            seq: 181,
            turn_id: Some(turn_id),
            event: SessionEventKind::TurnCompleted {
                status: TurnStatus::Cancelled,
                stop_reason: "cancelled".into(),
            },
        };
        snapshot.apply_event(&done);
        journal.persist_emitted(&snapshot, &done).unwrap();
        let reopened = EventJournal::open(root.path(), session_id).unwrap();
        let page = reopened.read_after(0).unwrap();
        assert!(!page.compacted_prefix_omitted);
        assert_eq!(
            page.events
                .iter()
                .map(|event| event.seq)
                .collect::<Vec<_>>(),
            (1..=181).collect::<Vec<_>>()
        );
        let details: Vec<_> = page
            .events
            .iter()
            .filter_map(|event| match &event.event {
                SessionEventKind::ToolCall {
                    detail: Some(detail),
                    ..
                } => Some(detail),
                _ => None,
            })
            .collect();
        assert_eq!(details.len(), 1);
        assert!(
            matches!(details[0], ToolDetail::Command { output: Some(output), .. } if output.text.ends_with("END 180"))
        );
        let record = session_snapshot::load(root.path(), &reopened.session_id)
            .unwrap()
            .unwrap();
        assert!(serde_json::to_vec(&record.events).unwrap().len() < 100_000);
        assert_eq!(reopened.read_after(179).unwrap().events.len(), 2);
    }

    #[test]
    fn turn_diff_checkpoints_keep_the_latest_value_per_turn_and_all_replay_cursors() {
        use synchord_protocol::{ToolText, TurnId};
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let mut snapshot = view(&session_id, 0);
        let first = TurnId::new();
        let second = TurnId::new();
        for seq in 1..=24 {
            let event = SessionEvent {
                session_id: session_id.clone(),
                seq,
                turn_id: Some(if seq < 23 {
                    first.clone()
                } else {
                    second.clone()
                }),
                event: SessionEventKind::TurnDiffUpdated {
                    diff: Some(ToolText {
                        text: if seq == 24 {
                            String::new()
                        } else {
                            format!("{} FINAL {seq}", "x".repeat(100_000))
                        },
                        output_readable: false,
                        omitted_bytes: None,
                    }),
                },
            };
            snapshot.apply_event(&event);
            journal.persist_emitted(&snapshot, &event).unwrap();
        }
        assert!(
            session_snapshot::load(root.path(), &session_id)
                .unwrap()
                .is_some(),
            "checkpoint while the turn runs"
        );
        journal.compact(&snapshot).unwrap();
        let reopened = EventJournal::open(root.path(), session_id).unwrap();
        let page = reopened.read_after(0).unwrap();
        assert_eq!(
            page.events
                .iter()
                .map(|event| event.seq)
                .collect::<Vec<_>>(),
            (1..=24).collect::<Vec<_>>()
        );
        let diffs: Vec<_> = page
            .events
            .iter()
            .filter_map(|event| match &event.event {
                SessionEventKind::TurnDiffUpdated { diff: Some(diff) } => {
                    Some((event.turn_id.clone(), diff.text.clone()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(diffs.len(), 2);
        assert_eq!(diffs[0].0, Some(first));
        assert!(diffs[0].1.ends_with("FINAL 22"));
        assert_eq!(diffs[1], (Some(second), String::new()));
        assert!(serde_json::to_vec(&page.events).unwrap().len() < 120_000);
        assert_eq!(reopened.read_after(23).unwrap().events.len(), 1);
    }

    #[test]
    fn snapshot_without_journal_rewrite_still_reconstructs_the_new_view() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let mut events = Vec::new();
        for seq in 1..=5 {
            let item = event(&session_id, seq);
            journal.append(&item).unwrap();
            events.push(item);
        }
        let expected = apply_all(&session_id, &events);
        let at_three = apply_all(&session_id, &events[..3]);
        session_snapshot::replace(root.path(), &at_three, &[]).unwrap();

        let reopened = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let page = reopened.read_after(0).unwrap();
        assert_eq!(page.snapshot_seq, 3);
        assert!(!page.compacted_prefix_omitted);
        assert_eq!(
            page.events
                .iter()
                .map(|event| event.seq)
                .collect::<Vec<_>>(),
            vec![1, 2, 3, 4, 5]
        );
        let mut reconstructed = page.snapshot.unwrap();
        reconstructed.apply_events(&page.events);
        assert_eq!(reconstructed, expected);
        let stored = fs::read_to_string(&journal.path).unwrap();
        assert!(stored.contains("\"seq\":1"));
        assert!(stored.contains("\"seq\":5"));
    }

    #[test]
    fn leftover_journal_temp_files_do_not_create_sequence_gaps() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        journal.append(&event(&session_id, 1)).unwrap();
        journal.append(&event(&session_id, 2)).unwrap();
        let at_two = apply_all(&session_id, &[event(&session_id, 1), event(&session_id, 2)]);
        journal.compact(&at_two).unwrap();
        let encoded = encoded_session_id(&session_id);
        fs::write(
            root.path()
                .join(EVENTS_DIRECTORY)
                .join(format!("{encoded}.next-truncated.jsonl")),
            b"{\"schemaVersion\":1}\n{\"seq\":99}\n",
        )
        .unwrap();

        let reopened = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let page = reopened.read_after(0).unwrap();
        assert_eq!(page.snapshot_seq, 2);
        assert!(!page.compacted_prefix_omitted);
        assert_eq!(
            page.events
                .iter()
                .map(|event| event.seq)
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        reopened.append(&event(&session_id, 3)).unwrap();
        assert_eq!(reopened.read_after(2).unwrap().events[0].seq, 3);
    }

    #[test]
    fn missing_journal_keeps_a_valid_snapshot_without_inventing_a_gap() {
        let root = tempfile::tempdir().unwrap();
        let session_id = SessionId::new();
        let snapshot = view(&session_id, 8);
        session_snapshot::replace(root.path(), &snapshot, &[]).unwrap();
        let journal = EventJournal::open(root.path(), session_id.clone()).unwrap();
        let page = journal.read_after(0).unwrap();
        assert_eq!(page.snapshot_seq, 8);
        assert!(page.compacted_prefix_omitted);
        assert!(page.events.is_empty());
        assert_eq!(page.snapshot.as_ref().unwrap().seq, 8);
        journal.append(&event(&session_id, 9)).unwrap();
        assert_eq!(journal.read_after(8).unwrap().events[0].seq, 9);
    }

    pub(super) fn record(session_id: &SessionId, seq: u64, kind: SessionEventKind) -> SessionEvent {
        SessionEvent {
            session_id: session_id.clone(),
            seq,
            turn_id: Some(TurnId::new()),
            event: kind,
        }
    }

    pub(super) fn three_turns(session_id: &SessionId) -> Vec<SessionEvent> {
        vec![
            record(
                session_id,
                1,
                SessionEventKind::AgentMessageChunk {
                    text: "before any turn".into(),
                },
            ),
            record(
                session_id,
                2,
                SessionEventKind::TurnStarted {
                    skill: None,
                    prompt: "one".into(),
                    attachments: vec![],
                    mentions: Vec::new(),
                    origin: None,
                },
            ),
            record(
                session_id,
                3,
                SessionEventKind::AgentMessageChunk {
                    text: "body one".into(),
                },
            ),
            record(
                session_id,
                4,
                SessionEventKind::TurnStarted {
                    skill: None,
                    prompt: "two".into(),
                    attachments: vec![],
                    mentions: Vec::new(),
                    origin: None,
                },
            ),
            record(
                session_id,
                5,
                SessionEventKind::AgentMessageChunk {
                    text: "body two".into(),
                },
            ),
            record(
                session_id,
                6,
                SessionEventKind::TurnStarted {
                    skill: None,
                    prompt: "three".into(),
                    attachments: vec![],
                    mentions: Vec::new(),
                    origin: None,
                },
            ),
            record(
                session_id,
                7,
                SessionEventKind::AgentMessageChunk {
                    text: "body three".into(),
                },
            ),
        ]
    }

    #[test]
    fn the_newest_turns_start_at_turn_started_and_keep_their_order() {
        let session_id = SessionId::new();
        let events = three_turns(&session_id);
        let (window, omitted) = latest_turn_window(events.clone(), 2);
        assert_eq!(omitted, 1);
        assert_eq!(
            window.iter().map(|event| event.seq).collect::<Vec<_>>(),
            vec![4, 5, 6, 7]
        );
        assert!(matches!(
            &window[0].event,
            SessionEventKind::TurnStarted { prompt, .. } if prompt == "two"
        ));

        let (none, omitted) = latest_turn_window(events.clone(), 0);
        assert!(none.is_empty());
        assert_eq!(omitted, 3);

        let (all, omitted) = latest_turn_window(events, 30);
        assert_eq!(omitted, 0);
        assert_eq!(
            all.iter().map(|event| event.seq).collect::<Vec<_>>(),
            vec![1, 2, 3, 4, 5, 6, 7]
        );
    }

    #[test]
    fn the_window_counts_only_turns_after_the_sequence_cursor() {
        let session_id = SessionId::new();
        let filtered = three_turns(&session_id)
            .into_iter()
            .filter(|event| event.seq > 3)
            .collect();
        let (window, omitted) = latest_turn_window(filtered, 1);
        assert_eq!(omitted, 1);
        assert_eq!(
            window.iter().map(|event| event.seq).collect::<Vec<_>>(),
            vec![6, 7]
        );
        assert!(matches!(
            &window[0].event,
            SessionEventKind::TurnStarted { prompt, .. } if prompt == "three"
        ));
    }

    #[test]
    fn a_record_with_no_turns_is_returned_whole() {
        let session_id = SessionId::new();
        let events = vec![record(
            &session_id,
            1,
            SessionEventKind::AgentMessageChunk {
                text: "no turn".into(),
            },
        )];
        let (window, omitted) = latest_turn_window(events, 1);
        assert_eq!(omitted, 0);
        assert_eq!(window[0].seq, 1);
        let (empty, omitted) = latest_turn_window(Vec::new(), 30);
        assert!(empty.is_empty());
        assert_eq!(omitted, 0);
    }

    #[test]
    fn an_absent_tail_field_does_not_change_the_events_json() {
        use synchord_protocol::{ReadSessionEventsParams, ReadSessionEventsResponse};

        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct HistoricalParams {
            session_id: SessionId,
            after_seq: u64,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct HistoricalResponse {
            events: Vec<SessionEvent>,
            has_more: bool,
            snapshot_seq: u64,
            compacted_prefix_omitted: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            snapshot: Option<SessionSnapshot>,
        }

        let session_id = SessionId::new();
        let events = three_turns(&session_id);
        let historical_params = serde_json::to_vec(&HistoricalParams {
            session_id: session_id.clone(),
            after_seq: 0,
        })
        .unwrap();
        let params = serde_json::to_vec(&ReadSessionEventsParams {
            session_id: session_id.clone(),
            after_seq: 0,
            latest_turns: None,
        })
        .unwrap();
        assert_eq!(params, historical_params);
        let parsed: ReadSessionEventsParams = serde_json::from_slice(&historical_params).unwrap();
        assert!(parsed.latest_turns.is_none());
        let mut asked: serde_json::Value = serde_json::from_slice(&historical_params).unwrap();
        asked["latestTurns"] = serde_json::json!(2);
        let parsed: ReadSessionEventsParams = serde_json::from_value(asked).unwrap();
        assert_eq!(parsed.latest_turns, Some(2));

        let historical = serde_json::to_vec(&HistoricalResponse {
            events: events.clone(),
            has_more: false,
            snapshot_seq: 7,
            compacted_prefix_omitted: false,
            snapshot: None,
        })
        .unwrap();
        let current = serde_json::to_vec(&ReadSessionEventsResponse {
            events,
            has_more: false,
            snapshot_seq: 7,
            compacted_prefix_omitted: false,
            snapshot: None,
            earlier_turns_omitted: None,
        })
        .unwrap();
        assert_eq!(current, historical);
        assert!(
            !std::str::from_utf8(&current)
                .unwrap()
                .contains("earlierTurns")
        );

        let told = serde_json::to_vec(&ReadSessionEventsResponse {
            events: Vec::new(),
            has_more: false,
            snapshot_seq: 0,
            compacted_prefix_omitted: false,
            snapshot: None,
            earlier_turns_omitted: Some(0),
        })
        .unwrap();
        assert!(
            std::str::from_utf8(&told)
                .unwrap()
                .contains("\"earlierTurnsOmitted\":0")
        );
    }
}
