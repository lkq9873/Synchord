//! Claude Code and Grok Build take a turn their CLI writes into a
//! conversation Synchord holds without a word, and Synchord's next turn does
//! not read it; closing and opening the conversation before that send does. So
//! the conversation's own record is noted when Synchord opens it and after
//! each of its own turns, and a send that finds a turn written since then
//! opens the conversation again first.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use synchord_protocol::{AgentKind, SessionEvent, SessionEventKind, SessionId, TurnId};

use crate::session::SessionHandle;

/// A conversation's record as Synchord last knew it.
struct Mark {
    path: PathBuf,
    len: u64,
    /// Synchord's own turn is under way, or ended and not noted yet: what the
    /// record gains meanwhile is Synchord's.
    own_turn: bool,
}

static MARKS: LazyLock<Mutex<HashMap<SessionId, Mark>>> = LazyLock::new(Default::default);

/// How long after its turn ends the CLI may still be writing that turn.
const SETTLE: Duration = Duration::from_millis(1500);
/// The most of a record's new part read to find a turn in it.
const MAX_ADDED: u64 = 4 * 1024 * 1024;

fn shares_its_record(agent: AgentKind) -> bool {
    matches!(agent, AgentKind::Claude | AgentKind::Grok)
}

/// The file that grows with each turn of a Claude Code or Grok Build
/// conversation.
fn record(agent: AgentKind, native: &str) -> Option<PathBuf> {
    match agent {
        AgentKind::Claude => crate::native_history::claude::transcript_path(native),
        AgentKind::Grok => crate::native_history::grok::chat_history_path(native),
        _ => None,
    }
}

fn length(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .ok()
        .filter(|metadata| metadata.is_file())
        .map(|metadata| metadata.len())
}

/// Whether what a record gained holds a turn: any message of Grok Build's
/// history, or a user or assistant entry of Claude Code's transcript (its
/// titles, summaries and other bookkeeping are not a turn).
fn holds_turn(agent: AgentKind, added: &[u8]) -> bool {
    match agent {
        AgentKind::Grok => added.iter().any(|byte| !byte.is_ascii_whitespace()),
        _ => added.split(|byte| *byte == b'\n').any(|line| {
            serde_json::from_slice::<serde_json::Value>(line)
                .ok()
                .and_then(|entry| {
                    entry
                        .get("type")
                        .and_then(serde_json::Value::as_str)
                        .map(|kind| kind == "user" || kind == "assistant")
                })
                .unwrap_or(false)
        }),
    }
}

/// Whether `path` gained a turn after its first `len` bytes. A record that
/// shrank was written over, and is read again too.
fn gained_turn(agent: AgentKind, path: &Path, len: u64) -> bool {
    let Some(now) = length(path) else {
        return false;
    };
    if now < len {
        return true;
    }
    if now == len {
        return false;
    }
    let read = (|| {
        let mut file = std::fs::File::open(path).ok()?;
        file.seek(SeekFrom::Start(len)).ok()?;
        let mut added = Vec::new();
        file.take(MAX_ADDED).read_to_end(&mut added).ok()?;
        Some(added)
    })();
    read.is_some_and(|added| holds_turn(agent, &added))
}

fn marks() -> std::sync::MutexGuard<'static, HashMap<SessionId, Mark>> {
    MARKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Notes the record as it is now; one that does not exist yet (a new
/// conversation before its first turn) is noted after that turn.
async fn note(id: SessionId, agent: AgentKind, native: String) {
    let found = tokio::task::spawn_blocking(move || {
        record(agent, &native).and_then(|path| length(&path).map(|len| (path, len)))
    })
    .await
    .ok()
    .flatten();
    match found {
        Some((path, len)) => {
            marks().insert(
                id,
                Mark {
                    path,
                    len,
                    own_turn: false,
                },
            );
        }
        None => {
            marks().remove(&id);
        }
    }
}

/// Synchord has just opened the conversation: what its record holds now is
/// what the opened conversation read.
pub(crate) async fn opened(id: &SessionId, session: &SessionHandle) {
    let agent = session.agent().id;
    if shares_its_record(agent) {
        note(id.clone(), agent, session.native_session_id()).await;
    }
}

/// Whether the conversation's record gained a turn Synchord did not write
/// since it was noted: then it is opened again before this send. Right after
/// Synchord's own turn, before that turn was noted, what it gained is
/// Synchord's own, and is noted instead.
pub(crate) async fn outside_turn(id: &SessionId, session: &SessionHandle) -> bool {
    let agent = session.agent().id;
    if !shares_its_record(agent) {
        return false;
    }
    let Some((path, len, own_turn)) = marks()
        .get(id)
        .map(|mark| (mark.path.clone(), mark.len, mark.own_turn))
    else {
        return false;
    };
    if own_turn {
        note(id.clone(), agent, session.native_session_id()).await;
        return false;
    }
    tokio::task::spawn_blocking(move || gained_turn(agent, &path, len))
        .await
        .unwrap_or(false)
}

/// Synchord's own turn, from just before it is sent until it ends: its
/// record is noted again then.
pub(crate) struct TurnWatch {
    id: SessionId,
    agent: AgentKind,
    native: String,
    tap: crate::event_tap::Tap,
}

fn ends_a_turn(event: &SessionEvent) -> bool {
    matches!(
        event.event,
        SessionEventKind::TurnCompleted { .. } | SessionEventKind::AgentExited { .. }
    )
}

/// Listens before the turn is sent, so that a turn ending at once is seen.
pub(crate) fn watch(id: &SessionId, session: &SessionHandle) -> Option<TurnWatch> {
    let agent = session.agent().id;
    shares_its_record(agent).then(|| TurnWatch {
        id: id.clone(),
        agent,
        native: session.native_session_id(),
        tap: crate::event_tap::filtered(id, Some(ends_a_turn)),
    })
}

impl TurnWatch {
    /// The turn was taken: the record is Synchord's until it ends.
    pub(crate) fn started(mut self, turn: TurnId) {
        if let Some(mark) = marks().get_mut(&self.id) {
            mark.own_turn = true;
        }
        tokio::spawn(async move {
            while let Some(event) = self.tap.recv().await {
                if matches!(event.event, SessionEventKind::AgentExited { .. }) {
                    // Closed: noted again when it is opened.
                    marks().remove(&self.id);
                    return;
                }
                if event.turn_id.as_ref().is_none_or(|ended| *ended == turn) {
                    break;
                }
            }
            tokio::time::sleep(SETTLE).await;
            note(self.id, self.agent, self.native).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(value: serde_json::Value) -> String {
        format!("{value}\n")
    }

    #[test]
    fn a_turn_is_a_message_and_not_the_bookkeeping_around_it() {
        let title = line(serde_json::json!({"type":"ai-title","aiTitle":"Named"}));
        let last = line(serde_json::json!({"type":"last-prompt","lastPrompt":"x"}));
        let asked = line(
            serde_json::json!({"type":"user","message":{"role":"user","content":"From the CLI"}}),
        );
        assert!(!holds_turn(AgentKind::Claude, title.as_bytes()));
        assert!(!holds_turn(
            AgentKind::Claude,
            format!("{title}{last}").as_bytes()
        ));
        assert!(holds_turn(
            AgentKind::Claude,
            format!("{title}{asked}").as_bytes()
        ));
        // A line still being written is not read as one.
        assert!(!holds_turn(AgentKind::Claude, &asked.as_bytes()[..20]));
        // Grok Build's history holds messages alone.
        assert!(holds_turn(AgentKind::Grok, b"{\"role\":\"user\"}\n"));
        assert!(!holds_turn(AgentKind::Grok, b"\n"));
    }

    #[test]
    fn a_record_gained_a_turn_only_past_its_mark() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("conversation.jsonl");
        let mine = line(serde_json::json!({"type":"assistant","message":{"content":[]}}));
        std::fs::write(&path, &mine).unwrap();
        let len = mine.len() as u64;
        assert!(!gained_turn(AgentKind::Claude, &path, len));
        let title = line(serde_json::json!({"type":"ai-title","aiTitle":"Named"}));
        std::fs::write(&path, format!("{mine}{title}")).unwrap();
        assert!(!gained_turn(AgentKind::Claude, &path, len));
        let cli = line(serde_json::json!({"type":"user","message":{"content":"From the CLI"}}));
        std::fs::write(&path, format!("{mine}{title}{cli}")).unwrap();
        assert!(gained_turn(AgentKind::Claude, &path, len));
        // Written over with less: read again.
        std::fs::write(&path, "").unwrap();
        assert!(gained_turn(AgentKind::Claude, &path, len));
        // Gone: nothing to read again from.
        std::fs::remove_file(&path).unwrap();
        assert!(!gained_turn(AgentKind::Claude, &path, len));
    }
}
