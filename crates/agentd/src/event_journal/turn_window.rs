use super::*;

impl EventJournal {
    /// None takes exactly the historical read path. Some selects turns before
    /// applying its unchanged event/byte page limits; it is still read-only.
    pub(crate) fn read_passive_with_turn_limit(
        root: &Path,
        id: &SessionId,
        after: u64,
        latest: Option<u64>,
    ) -> Result<(ReplayPage, Option<u64>), EventJournalError> {
        let Some(latest) = latest else {
            return Self::read_passive(root, id, after).map(|p| (p, None));
        };
        let reader = Self::reader(root, id);
        let _files = reader
            .files
            .lock()
            .expect("event journal files lock poisoned");
        reader
            .turn_window(after, latest)
            .map(|(p, omitted)| (p, Some(omitted)))
    }

    fn turn_window(&self, after: u64, latest: u64) -> Result<(ReplayPage, u64), EventJournalError> {
        let source = session_snapshot::TurnWindow::read(&self.root, &self.session_id)?;
        let snapshot_seq = source.snapshot.as_ref().map_or(0, |s| s.seq);
        let tail = match fs::metadata(&self.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
            Ok(_) => {
                let (compacted, events) = self.iter_events_with_header()?;
                let last = events.last().map_or(compacted, |(_, e)| e.seq);
                if snapshot_seq > last || compacted > snapshot_seq {
                    return Err(EventJournalError::Invalid(
                        "snapshot and journal checkpoints are inconsistent".into(),
                    ));
                }
                events
            }
        };
        let mut starts = source
            .starts
            .iter()
            .copied()
            .filter(|seq| *seq > after)
            .collect::<Vec<_>>();
        // Snapshot wins overlap exactly as in historical replay, including a
        // journal event filling a hole in a legacy/partially compacted head.
        starts.extend(
            tail.iter()
                .filter(|(_, e)| {
                    e.seq > after
                        && !source.contains(e.seq)
                        && matches!(e.event, SessionEventKind::TurnStarted { .. })
                })
                .map(|(_, e)| e.seq),
        );
        starts.sort_unstable();
        starts.dedup();
        let total = starts.len() as u64;
        let omitted = total.saturating_sub(latest);
        let covered = source
            .coverage
            .iter()
            .filter(|(_, last)| *last > after)
            .map(|(first, last)| *last - (*first).max(after.saturating_add(1)) + 1)
            .sum::<u64>();
        let fills = tail
            .iter()
            .filter(|(_, e)| e.seq > after && e.seq <= snapshot_seq && !source.contains(e.seq))
            .count() as u64;
        // This notice describes pre-existing storage gaps after the caller's
        // cursor, never turns deliberately left out by the window.
        let compacted_prefix_omitted =
            snapshot_seq > after && covered + fills != snapshot_seq - after;
        let mut page = ReplayPage {
            events: vec![],
            has_more: false,
            snapshot_seq,
            compacted_prefix_omitted,
            snapshot: source.snapshot.clone(),
        };
        if latest == 0 {
            return Ok((page, total));
        }
        let window_after = if omitted == 0 {
            after
        } else {
            starts[omitted as usize] - 1
        };
        let (mut events, has_more) = source.page(
            &self.root,
            &self.session_id,
            window_after,
            MAX_REPLAY_EVENTS,
            MAX_REPLAY_BYTES,
        )?;
        events.extend(
            tail.into_iter()
                .map(|(_, e)| e)
                .filter(|e| e.seq > window_after),
        );
        events.sort_by_key(|e| e.seq);
        events.dedup_by_key(|e| e.seq);
        let mut bytes = 0usize;
        let mut count = 0;
        for event in &events {
            let size = serde_json::to_vec(event)
                .map_err(|e| EventJournalError::Invalid(e.to_string()))?
                .len();
            if count == MAX_REPLAY_EVENTS || bytes.saturating_add(size) > MAX_REPLAY_BYTES {
                break;
            }
            count += 1;
            bytes += size;
        }
        page.has_more = has_more || count < events.len();
        events.truncate(count);
        page.events = events;
        Ok((page, omitted))
    }
}
