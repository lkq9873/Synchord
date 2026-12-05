//! A turn window keeps its selection separate from authoritative storage.
use super::*;
use synchord_protocol::SessionEventKind;

pub(crate) struct TurnWindow {
    pub(crate) snapshot: Option<SessionSnapshot>,
    pub(crate) starts: Vec<u64>,
    pub(crate) coverage: Vec<(u64, u64)>,
    source: Option<SnapshotFileV2>,
    _pin: Option<segments::SegmentPin>,
    full_events: Option<Vec<SessionEvent>>,
}

impl TurnWindow {
    pub(crate) fn read(root: &Path, id: &SessionId) -> Result<Self, SessionSnapshotError> {
        let path = snapshot_path(root, id);
        let Some(head) = read_head_v2_pinned(root, id, &path, true)? else {
            return Ok(Self {
                snapshot: None,
                starts: vec![],
                coverage: vec![],
                source: None,
                _pin: None,
                full_events: None,
            });
        };
        let (file, pin) = match head {
            HeadRead::V2 { file, pin, .. } => (*file, pin),
            HeadRead::Legacy { value, .. } => {
                let (record, _) = decode_legacy(value, id)?;
                let coverage = record.events.iter().map(|e| (e.seq, e.seq)).collect();
                return Ok(Self {
                    starts: starts(&record.events),
                    snapshot: Some(record.snapshot),
                    coverage,
                    source: None,
                    _pin: None,
                    full_events: Some(record.events),
                });
            }
        };
        let coverage = segments::coverage(&file.segments, &file.events);
        let (mut starts, full_events) =
            match segments::indexed_turn_starts(root, id, &file.segments) {
                Some(mut indexed) => {
                    indexed.extend(starts(&file.events));
                    (indexed, None)
                }
                None => {
                    // Rebuild only memory here. A preview never writes/chmods or
                    // quarantines storage; active checkpoints persist sidecars.
                    let events = segments::all(root, id, &file.segments, &file.events)?;
                    segments::remember_turn_indexes(root, id, &file.segments, &events);
                    (starts(&events), Some(events))
                }
            };
        starts.sort_unstable();
        starts.dedup();
        Ok(Self {
            snapshot: Some(file.snapshot.clone()),
            starts,
            coverage,
            source: Some(file),
            _pin: Some(pin),
            full_events,
        })
    }

    pub(crate) fn contains(&self, seq: u64) -> bool {
        let at = self.coverage.partition_point(|(_, last)| *last < seq);
        self.coverage
            .get(at)
            .is_some_and(|(first, _)| *first <= seq)
    }

    pub(crate) fn page(
        &self,
        root: &Path,
        id: &SessionId,
        after: u64,
        max_items: usize,
        max_bytes: usize,
    ) -> Result<(Vec<SessionEvent>, bool), SessionSnapshotError> {
        if let Some(file) = &self.source
            && self.full_events.is_none()
        {
            return segments::page(
                root,
                id,
                &file.segments,
                &file.events,
                after,
                max_items,
                max_bytes,
            );
        }
        let mut events = Vec::new();
        let mut bytes = 0;
        for event in self.full_events.iter().flatten().filter(|e| e.seq > after) {
            bytes += serde_json::to_vec(event)
                .map_err(|e| SessionSnapshotError::Invalid(e.to_string()))?
                .len();
            events.push(event.clone());
            if events.len() > max_items || bytes > max_bytes {
                return Ok((events, true));
            }
        }
        Ok((events, false))
    }
}

fn starts(events: &[SessionEvent]) -> Vec<u64> {
    events
        .iter()
        .filter(|e| matches!(e.event, SessionEventKind::TurnStarted { .. }))
        .map(|e| e.seq)
        .collect()
}
