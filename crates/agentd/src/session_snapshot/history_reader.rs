//! A stable head with a bounded block visitor. No migration or index rebuild.
use super::*;

pub(crate) struct HistorySource {
    pub(crate) fingerprint: String,
    pub(crate) snapshot: Option<SessionSnapshot>,
    pub(crate) coverage: Vec<(u64, u64)>,
    segmented: Option<SnapshotFileV2>,
    _pin: Option<segments::SegmentPin>,
    legacy: Vec<SessionEvent>,
}

impl HistorySource {
    pub(crate) fn read(root: &Path, id: &SessionId) -> Result<Self, SessionSnapshotError> {
        let path = snapshot_path(root, id);
        let Some(head) = read_head_v2_pinned(root, id, &path, true)? else {
            return Ok(Self {
                fingerprint: segments::checksum(b"absent snapshot"),
                snapshot: None,
                coverage: vec![],
                segmented: None,
                _pin: None,
                legacy: vec![],
            });
        };
        match head {
            HeadRead::V2 { bytes, file, pin } => Ok(Self {
                fingerprint: segments::checksum(&bytes),
                snapshot: Some(file.snapshot.clone()),
                coverage: segments::coverage(&file.segments, &file.events),
                segmented: Some(*file),
                _pin: Some(pin),
                legacy: vec![],
            }),
            HeadRead::Legacy { bytes, value } => {
                let (record, _) = decode_legacy(value, id)?;
                Ok(Self {
                    fingerprint: segments::checksum(&bytes),
                    coverage: record.events.iter().map(|e| (e.seq, e.seq)).collect(),
                    snapshot: Some(record.snapshot),
                    legacy: record.events,
                    segmented: None,
                    _pin: None,
                })
            }
        }
    }

    pub(crate) fn contains(&self, seq: u64) -> bool {
        let at = self.coverage.partition_point(|(_, end)| *end < seq);
        self.coverage
            .get(at)
            .is_some_and(|(first, _)| *first <= seq)
    }

    /// False means the visitor stopped early. Only intersecting bodies open.
    pub(crate) fn visit(
        &self,
        root: &Path,
        id: &SessionId,
        selection: &HistorySelection<'_>,
        visit: &mut impl FnMut(&SessionEvent) -> bool,
    ) -> Result<bool, SessionSnapshotError> {
        if let Some(file) = &self.segmented {
            segments::visit(root, id, &file.segments, &file.events, selection, visit)
        } else {
            for e in self.legacy.iter().filter(|e| selection.includes(e.seq)) {
                if !visit(e) {
                    return Ok(false);
                }
            }
            Ok(true)
        }
    }
}

/// Numbered context plus exact text events for matches spanning distant chunks.
pub(crate) struct HistorySelection<'a> {
    pub(crate) first: u64,
    pub(crate) last: u64,
    pub(crate) extra: &'a [u64],
}
impl HistorySelection<'_> {
    pub(crate) fn includes(&self, seq: u64) -> bool {
        (seq >= self.first && seq <= self.last) || self.extra.binary_search(&seq).is_ok()
    }
    pub(crate) fn intersects(&self, first: u64, last: u64) -> bool {
        (last >= self.first && first <= self.last)
            || self
                .extra
                .get(self.extra.partition_point(|seq| *seq < first))
                .is_some_and(|seq| *seq <= last)
    }
}
