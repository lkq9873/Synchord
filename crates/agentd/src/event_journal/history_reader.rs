//! One coherent capture, reused for metadata/search without hydrating the
//! complete transcript. Journal and legacy heads retain their existing caps.
use super::*;

pub(crate) struct PassiveHistory<'a> {
    root: &'a Path,
    id: &'a SessionId,
    source: session_snapshot::HistorySource,
    tail: Vec<SessionEvent>,
    pub(crate) revision: String,
    pub(crate) last_seq: u64,
    pub(crate) first_seq: u64,
    pub(crate) compacted_prefix_omitted: bool,
}

impl EventJournal {
    pub(crate) fn with_passive_history<T>(
        root: &Path,
        id: &SessionId,
        read: impl FnOnce(&PassiveHistory<'_>) -> Result<T, EventJournalError>,
    ) -> Result<T, EventJournalError> {
        let reader = Self::reader(root, id);
        let _files = reader
            .files
            .lock()
            .expect("event journal files lock poisoned");
        let source = session_snapshot::HistorySource::read(root, id)?;
        let snapshot_seq = source.snapshot.as_ref().map_or(0, |s| s.seq);
        let (last_seq, tail) = match fs::metadata(&reader.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => (snapshot_seq, vec![]),
            Err(e) => return Err(e.into()),
            Ok(_) => {
                let (compacted, events) = reader.iter_events_with_header()?;
                let last = events.last().map_or(compacted, |(_, e)| e.seq);
                if snapshot_seq > last || compacted > snapshot_seq {
                    return Err(EventJournalError::Invalid(
                        "snapshot and journal checkpoints are inconsistent".into(),
                    ));
                }
                (last, events.into_iter().map(|(_, e)| e).collect::<Vec<_>>())
            }
        };
        let covered = source.coverage.iter().map(|(a, b)| b - a + 1).sum::<u64>();
        let fills = tail.iter().filter(|e| !source.contains(e.seq)).count() as u64;
        let revision = revision_for(id, &source.fingerprint, last_seq, &tail)?;
        let first_seq = source
            .coverage
            .first()
            .map(|(first, _)| *first)
            .into_iter()
            .chain(tail.first().map(|e| e.seq))
            .min()
            .unwrap_or(0);
        // Head/manifest and tail are owned by this capture, and `source` pins
        // its referenced blocks against checkpoint cleanup until it is dropped.
        // Scanning must not block a live Agent from appending. Whole-session
        // deletion remains an explicit read error.
        drop(_files);
        read(&PassiveHistory {
            root,
            id,
            source,
            tail,
            revision,
            last_seq,
            first_seq,
            compacted_prefix_omitted: last_seq > covered + fills,
        })
    }
}

fn revision_for(
    id: &SessionId,
    head: &str,
    through: u64,
    tail: &[SessionEvent],
) -> Result<String, EventJournalError> {
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    digest.update(id.as_str().as_bytes());
    digest.update(&through.to_le_bytes());
    digest.update(head.as_bytes());
    for event in tail.iter().take_while(|e| e.seq <= through) {
        digest.update(
            &serde_json::to_vec(event).map_err(|e| EventJournalError::Invalid(e.to_string()))?,
        );
    }
    Ok(digest
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

impl PassiveHistory<'_> {
    /// A frozen search can survive append-only streaming, but never an old
    /// answer's revision/retraction, a rewind or a replaced snapshot head.
    pub(crate) fn keeps_revision(
        &self,
        through: u64,
        revision: &str,
    ) -> Result<bool, EventJournalError> {
        if through > self.last_seq
            || self
                .source
                .snapshot
                .as_ref()
                .is_some_and(|s| s.seq > through)
            || self.tail.iter().any(|e| {
                e.seq > through
                    && matches!(
                        e.event,
                        SessionEventKind::AgentMessageSnapshot { .. }
                            | SessionEventKind::TurnRetracted { .. }
                    )
            })
        {
            return Ok(false);
        }
        if through == self.last_seq {
            return Ok(self.revision == revision);
        }
        Ok(revision_for(self.id, &self.source.fingerprint, through, &self.tail)? == revision)
    }

    /// Merge the bounded journal into ordered blocks; snapshot wins overlap,
    /// journal fills uncovered holes. All bodies stay scoped to this session.
    pub(crate) fn visit(
        &self,
        first: u64,
        last: u64,
        visit: impl FnMut(&SessionEvent) -> bool,
    ) -> Result<(), EventJournalError> {
        self.visit_with_matches(first, last, &[], visit)
    }

    pub(crate) fn visit_with_matches(
        &self,
        first: u64,
        last: u64,
        extra: &[u64],
        mut visit: impl FnMut(&SessionEvent) -> bool,
    ) -> Result<(), EventJournalError> {
        let selection = session_snapshot::HistorySelection { first, last, extra };
        let mut tail = self
            .tail
            .iter()
            .filter(|e| selection.includes(e.seq))
            .peekable();
        let complete = self
            .source
            .visit(self.root, self.id, &selection, &mut |snapshot| {
                while tail.peek().is_some_and(|e| e.seq < snapshot.seq) {
                    if !visit(tail.next().expect("peeked journal event")) {
                        return false;
                    }
                }
                if tail.peek().is_some_and(|e| e.seq == snapshot.seq) {
                    tail.next();
                }
                visit(snapshot)
            })?;
        if complete {
            for event in tail {
                if !visit(event) {
                    break;
                }
            }
        }
        Ok(())
    }
}
