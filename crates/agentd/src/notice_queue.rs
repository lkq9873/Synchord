//! Notices an Agent sends about a conversation besides its reply,
//! shown once per turn: one that arrives while no turn runs -- many come as
//! the Agent starts -- waits to open the conversation's next turn.
use std::collections::HashSet;

use synchord_protocol::{NoticeLevel, TurnId};

/// Notices waiting for a turn to show in, at most.
const PENDING_KEPT: usize = 8;

#[derive(Default)]
pub(crate) struct NoticeQueue {
    pending: Vec<(NoticeLevel, String)>,
    shown_in: Option<TurnId>,
    shown: HashSet<String>,
}

impl NoticeQueue {
    /// Whether `text` is new to `turn`; remembers it.
    pub(crate) fn first_in(&mut self, turn: &TurnId, text: &str) -> bool {
        if self.shown_in.as_ref() != Some(turn) {
            self.shown_in = Some(turn.clone());
            self.shown.clear();
        }
        self.shown.insert(text.to_owned())
    }

    /// Keep a notice for the next turn; one already waiting is not kept twice.
    pub(crate) fn wait(&mut self, level: NoticeLevel, text: String) {
        if self.pending.iter().any(|(_, waiting)| *waiting == text) {
            return;
        }
        self.pending.push((level, text));
        let excess = self.pending.len().saturating_sub(PENDING_KEPT);
        self.pending.drain(..excess);
    }

    /// What waited for `turn`, now shown in it.
    pub(crate) fn take_pending(&mut self, turn: &TurnId) -> Vec<(NoticeLevel, String)> {
        let pending = std::mem::take(&mut self.pending);
        pending
            .into_iter()
            .filter(|(_, text)| self.first_in(turn, text))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notice_is_shown_once_per_turn_and_waits_for_one() {
        let mut notices = NoticeQueue::default();
        let first = TurnId::parse("t1").unwrap();
        assert!(notices.first_in(&first, "a"));
        assert!(!notices.first_in(&first, "a"));
        let second = TurnId::parse("t2").unwrap();
        assert!(notices.first_in(&second, "a"));
        notices.wait(NoticeLevel::Warning, "a".to_owned());
        notices.wait(NoticeLevel::Info, "b".to_owned());
        notices.wait(NoticeLevel::Info, "b".to_owned());
        assert_eq!(
            notices.take_pending(&second),
            [(NoticeLevel::Info, "b".to_owned())]
        );
        assert!(notices.take_pending(&second).is_empty());
        for n in 0..20 {
            notices.wait(NoticeLevel::Info, n.to_string());
        }
        assert_eq!(
            notices.take_pending(&TurnId::parse("t3").unwrap()).len(),
            PENDING_KEPT
        );
    }
}
