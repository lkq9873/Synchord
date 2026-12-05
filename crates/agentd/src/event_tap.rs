//! In-process listeners for the events a session emits, as they are emitted:
//! what the service itself follows while it happens, such as a block lead's
//! reply, whose members start as each entry of its hydra block streams in.
//! Every adapter emits through `EventJournal::emit`, which publishes here
//! after persisting, so a listener sees what the journal and the desktop see.
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};

use synchord_protocol::{SessionEvent, SessionId};
use tokio::sync::mpsc;

type Filter = fn(&SessionEvent) -> bool;
type Listeners =
    HashMap<SessionId, Vec<(u64, Option<Filter>, mpsc::UnboundedSender<SessionEvent>)>>;

static LISTENERS: LazyLock<Mutex<Listeners>> = LazyLock::new(|| Mutex::new(HashMap::new()));
/// How many listeners there are, so that emitting costs nothing without one.
static COUNT: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicU64 = AtomicU64::new(1);

/// A session's events from now on, in the order they are emitted, until
/// this is dropped.
pub(crate) struct Tap {
    session: SessionId,
    id: u64,
    receiver: mpsc::UnboundedReceiver<SessionEvent>,
}

impl Tap {
    /// The next event, or nothing once the tap is closed.
    pub(crate) async fn recv(&mut self) -> Option<SessionEvent> {
        self.receiver.recv().await
    }

    /// The next event already emitted, if there is one.
    pub(crate) fn try_recv(&mut self) -> Option<SessionEvent> {
        self.receiver.try_recv().ok()
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        let mut listeners = LISTENERS.lock().expect("event tap lock poisoned");
        if let Some(entries) = listeners.get_mut(&self.session) {
            let before = entries.len();
            entries.retain(|(id, _, _)| *id != self.id);
            COUNT.fetch_sub(before - entries.len(), Ordering::Relaxed);
            if entries.is_empty() {
                listeners.remove(&self.session);
            }
        }
    }
}

/// Listen to `session`'s events from now on.
pub(crate) fn tap(session: &SessionId) -> Tap {
    filtered(session, None)
}

pub(crate) fn filtered(session: &SessionId, filter: Option<Filter>) -> Tap {
    let (sender, receiver) = mpsc::unbounded_channel();
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    LISTENERS
        .lock()
        .expect("event tap lock poisoned")
        .entry(session.clone())
        .or_default()
        .push((id, filter, sender));
    COUNT.fetch_add(1, Ordering::Relaxed);
    Tap {
        session: session.clone(),
        id,
        receiver,
    }
}

/// Hand an emitted event to its session's listeners.
pub(crate) fn publish(event: &SessionEvent) {
    if COUNT.load(Ordering::Relaxed) == 0 {
        return;
    }
    if let Some(entries) = LISTENERS
        .lock()
        .expect("event tap lock poisoned")
        .get(&event.session_id)
    {
        for (_, filter, sender) in entries {
            if filter.is_none_or(|filter| filter(event)) {
                let _ = sender.send(event.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::SessionEventKind;

    fn event(session: &SessionId, seq: u64) -> SessionEvent {
        SessionEvent {
            session_id: session.clone(),
            seq,
            turn_id: None,
            event: SessionEventKind::AgentMessageChunk {
                text: format!("{seq}"),
            },
        }
    }

    #[tokio::test]
    async fn a_tap_hears_its_sessions_events_in_order_until_dropped() {
        let (session, other) = (SessionId::new(), SessionId::new());
        let mut tap = tap(&session);
        let mut second = super::tap(&session);
        publish(&event(&other, 1));
        publish(&event(&session, 1));
        publish(&event(&session, 2));
        assert_eq!(tap.recv().await.unwrap().seq, 1);
        assert_eq!(tap.recv().await.unwrap().seq, 2);
        assert_eq!(second.recv().await.unwrap().seq, 1);
        drop(tap);
        publish(&event(&session, 3));
        assert_eq!(second.recv().await.unwrap().seq, 2);
        assert_eq!(second.recv().await.unwrap().seq, 3);
        drop(second);
        assert!(!LISTENERS.lock().unwrap().contains_key(&session));
    }
}
