//! Catch up after a failed append without admitting sequence gaps or duplicates
//! in the journal. No unbounded queue of unsaved events is kept in memory.
use super::*;

impl EventJournal {
    pub(super) fn ensure_owner(&self, files: &Files) -> Result<(), EventJournalError> {
        if self.owner.is_none() || self.owner != files.owner {
            Err(EventJournalError::Superseded)
        } else {
            Ok(())
        }
    }

    pub(super) fn omitted_event(
        &self,
        seq: u64,
        turn_id: Option<TurnId>,
        text: String,
    ) -> SessionEvent {
        SessionEvent {
            session_id: self.session_id.clone(),
            seq,
            turn_id,
            event: SessionEventKind::Notice {
                level: synchord_protocol::NoticeLevel::Warning,
                text,
            },
        }
    }

    pub(super) fn persist_next(
        &self,
        snapshot: &SessionSnapshot,
        event: &SessionEvent,
    ) -> Result<bool, EventJournalError> {
        if event.session_id != self.session_id
            || snapshot.session_id != self.session_id
            || event.seq != snapshot.seq
        {
            return Err(EventJournalError::Invalid(
                "emitted event and snapshot identity or sequence differ".into(),
            ));
        }
        // An oversized vendor event gets an explicit bounded stand-in at the
        // same cursor. User prompts are refused earlier, before any Agent work.
        let bytes = serde_json::to_vec(&redact_for_persistence(event))
            .map_err(|error| EventJournalError::Invalid(error.to_string()))?
            .len()
            + 1;
        let omitted = (bytes > MAX_EVENT_BYTES).then(|| self.omitted_event(event.seq, event.turn_id.clone(),
            format!("Synchord could not save this event: it exceeds the 1 MiB record limit ({bytes} bytes). Later recording continues.")));
        let persisted = omitted.as_ref().unwrap_or(event);
        let recovering = self
            .state
            .lock()
            .expect("event journal lock poisoned")
            .recover_checkpoint;
        let result = if recovering {
            self.checkpoint(snapshot, Some(persisted))
        } else {
            match self.append(persisted) {
                Err(EventJournalError::Capacity(_)) => self
                    .coalesce_in_place()
                    .and_then(|()| self.append(persisted)),
                other => other,
            }
        };
        if result.is_err() && !matches!(result, Err(EventJournalError::Superseded)) {
            self.state
                .lock()
                .expect("event journal lock poisoned")
                .recover_checkpoint = true;
        }
        result?;
        Ok(omitted.is_some())
    }
}
