//! Taking a Muse Code conversation back to before one of its messages. Muse
//! Code goes back in a new session of its own, a branch
//! (`muse_msp_session::rewind`), so the conversation moves onto it: its host
//! is closed and opened again on the branch, the branch becomes its native
//! session, and its record keeps the turns and marks them rewound. Until
//! then nothing has changed, and where the branch cannot be opened the
//! conversation goes on in the session it was in.
//!
//! The sessions it has moved between are kept beside the conversation, for
//! two things. The sessions it has left are still Muse Code's, and are its
//! own in History rather than conversations beside it. And a service that
//! ends after the branch is its session and before its record says so marks
//! the turns when the conversation is opened next.
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use serde::{Deserialize, Serialize};
use synchord_protocol::{
    AgentKind, RewindConversationResponse, RpcClient, SessionConfigValue, SessionEvent,
    SessionEventKind, SessionId, SessionRuntimeState, TurnId, TurnStatus,
};

use crate::session::{ForkTurn, SessionHandle};
use crate::{RelaunchIdentity, ServerState, TurnStarting};

pub(crate) const DIRECTORY: &str = "muse-rewinds";
const SCHEMA_VERSION: u32 = 1;
const MAX_RECORD_BYTES: u64 = 256 * 1024;
/// Far more than anyone goes back in one conversation; the oldest go first.
const MAX_STEPS: usize = 512;

const WAIT: &str = "Wait for the turn to end before rewinding.";
const BACKGROUND: &str = "Stop this conversation's background work before rewinding.";
const SIDE: &str = "Wait for the side conversation's answer before rewinding.";

/// One time the conversation went back: the session it left, the branch it
/// moved to, and the message it went back to before.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Step {
    from: String,
    to: String,
    to_before: TurnId,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    schema_version: u32,
    session_id: SessionId,
    /// Oldest first.
    steps: Vec<Step>,
}

fn path(root: &Path, session: &SessionId) -> PathBuf {
    root.join(DIRECTORY).join(format!(
        "{}.json",
        crate::event_journal::encoded_session_id(session)
    ))
}

/// The records this service wrote, or found when its store opened, by state
/// directory and conversation. One that appears or changes while the
/// service runs (another program, or an Agent that can write the state
/// directory) marks no turn rewound and claims no session.
type Known = HashMap<SessionId, Vec<Step>>;
static KNOWN: LazyLock<Mutex<HashMap<PathBuf, Known>>> = LazyLock::new(Default::default);

/// This service's records for `root`, read from disk the first time.
fn known<T>(root: &Path, use_records: impl FnOnce(&mut Known) -> T) -> T {
    let mut known = KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    use_records(
        known
            .entry(root.to_path_buf())
            .or_insert_with(|| read_all(root)),
    )
}

fn read_all(root: &Path) -> Known {
    let Ok(entries) = fs::read_dir(root.join(DIRECTORY)) else {
        return Known::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let mut bytes = Vec::new();
            fs::File::open(entry.path())
                .ok()?
                .take(MAX_RECORD_BYTES + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            if bytes.len() as u64 > MAX_RECORD_BYTES {
                return None;
            }
            let record: Record = serde_json::from_slice(&bytes).ok()?;
            (record.schema_version == SCHEMA_VERSION
                && path(root, &record.session_id) == entry.path())
            .then_some((record.session_id, record.steps))
        })
        .collect()
}

/// Read afresh when a store opens `root`; kept as read, and as this service
/// writes them, while it runs.
pub(crate) fn remember_on_open(root: &Path) {
    let records = read_all(root);
    KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(root.to_path_buf(), records);
}

fn add(root: &Path, session: &SessionId, step: Step) -> Result<(), String> {
    let mut steps = known(root, |records| {
        records.get(session).cloned().unwrap_or_default()
    });
    steps.push(step);
    let extra = steps.len().saturating_sub(MAX_STEPS);
    steps.drain(..extra);
    let record = Record {
        schema_version: SCHEMA_VERSION,
        session_id: session.clone(),
        steps,
    };
    let file = path(root, session);
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("The rewind record has no name")?;
    crate::relocation::snapshot::save_json(&root.join(DIRECTORY), name, &record)?;
    known(root, |records| {
        records.insert(session.clone(), record.steps)
    });
    Ok(())
}

pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> io::Result<()> {
    let files = match fs::read_dir(root.join(DIRECTORY)) {
        Ok(files) => files,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let keep: std::collections::HashSet<_> = retained.iter().map(|id| path(root, id)).collect();
    known(root, |records| {
        records.retain(|id, _| retained.contains(id))
    });
    for file in files {
        let file = file?.path();
        if !keep.contains(&file) {
            match fs::remove_file(&file) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
    }
    Ok(())
}

/// Whether this conversation moved from or to the native session `native`
/// when it went back.
pub(crate) fn moved_between(root: &Path, session: &SessionId, native: &str) -> bool {
    known(root, |records| {
        records.get(session).is_some_and(|steps| {
            steps
                .iter()
                .any(|step| step.from == native || step.to == native)
        })
    })
}

/// The conversation that went back to or from the native session `native`.
pub(crate) fn owner(root: &Path, native: &str) -> Option<SessionId> {
    known(root, |records| {
        records
            .iter()
            .find(|(_, steps)| {
                steps
                    .iter()
                    .any(|step| step.from == native || step.to == native)
            })
            .map(|(id, _)| id.clone())
    })
}

/// The message the conversation went back to before, where its native
/// session is that branch and its record still holds the message: the
/// service ended between the two.
pub(crate) fn unrecorded(
    root: &Path,
    session: &SessionId,
    native: &str,
    events: &[SessionEvent],
) -> Option<TurnId> {
    let last = known(root, |records| records.get(session)?.last().cloned())?;
    (last.to == native
        && crate::session::held_turns(events)
            .iter()
            .any(|turn| turn.id == last.to_before))
    .then_some(last.to_before)
}

/// `session.rewindConversation` for a Muse Code conversation.
pub(crate) async fn rewind(
    state: &Arc<ServerState>,
    client: &RpcClient,
    id: &SessionId,
    to_before: &TurnId,
) -> Result<RewindConversationResponse, String> {
    let lifecycle = state.session_lifecycle.lock().await;
    let Some(SessionHandle::MuseMsp(live)) = state.sessions.lock().await.get(id).cloned() else {
        return Err("session not found".into());
    };
    let view = live.snapshot().await;
    if view.runtime != SessionRuntimeState::Ready
        || TurnStarting::count(state, id) > 0
        || view
            .turns
            .iter()
            .any(|turn| turn.status == TurnStatus::Running)
    {
        return Err(WAIT.into());
    }
    if view.tasks.as_ref().is_some_and(|tasks| {
        tasks.observing && tasks.live_background.iter().any(|task| !task.ambient)
    }) {
        return Err(BACKGROUND.into());
    }
    if live.side_current_turn().await.is_some() {
        return Err(SIDE.into());
    }
    let (root, stored) = {
        let store = state.durable_store.lock().await;
        (
            store.root().to_path_buf(),
            store
                .session(id)
                .cloned()
                .ok_or("durable session not found")?,
        )
    };
    let events = crate::event_journal::EventJournal::read_passive_all(&root, id)
        .map_err(|error| error.to_string())?
        .events;
    let prompt = events
        .iter()
        .find_map(|event| match &event.event {
            SessionEventKind::TurnStarted { prompt, .. }
                if event.turn_id.as_ref() == Some(to_before) =>
            {
                Some(prompt.clone())
            }
            _ => None,
        })
        .ok_or("That message is not part of this conversation.")?;
    let held = crate::session::held_turns(&events);
    let turns: Vec<&ForkTurn> = held.iter().collect();
    let at = turns
        .iter()
        .position(|turn| &turn.id == to_before)
        .ok_or("That message was taken out of the conversation by an earlier rewind.")?;
    let commands = crate::muse_msp_session::kept_a_command(&events, &turns[..at]);
    let branch = live.branch_before(&turns, at).await?;
    add(
        &root,
        id,
        Step {
            from: stored.native_session_id.clone(),
            to: branch.clone(),
            to_before: to_before.clone(),
        },
    )?;
    let name = live.given_name().await;

    crate::reserve_session_launch(state, id.clone(), stored.agent)
        .await
        .map_err(|(_, message)| message)?;
    state.sessions.lock().await.remove(id);
    crate::conversation_titles::stop(id);
    live.close_and_wait().await;
    // Closing can journal events of its own.
    let view = live.snapshot().await;
    drop(lifecycle);
    let mode = view
        .config_options
        .iter()
        .find(|option| option.id == "permission_mode")
        .and_then(|option| match &option.current_value {
            SessionConfigValue::String(mode) => Some(mode.clone()),
            _ => None,
        });
    let mut moved = stored.clone();
    moved.native_session_id = branch.clone();
    let opened = match crate::relaunch(
        state,
        client,
        &moved,
        &view,
        mode.clone(),
        true,
        RelaunchIdentity::Resume,
    )
    .await
    {
        Ok(session) => match save_native(state, &moved, &session).await {
            Ok(()) => Ok(session),
            Err(error) => {
                session.close_and_wait().await;
                Err(error)
            }
        },
        Err(error) => Err(error),
    };
    let (session, outcome) = match opened {
        Ok(session) => (Some(session), Ok(())),
        Err(error) => {
            let back = crate::relaunch(
                state,
                client,
                &stored,
                &view,
                mode,
                true,
                RelaunchIdentity::Resume,
            )
            .await
            .ok();
            let error = crate::session::replacement_offer_detail(&error).unwrap_or(&error);
            let said = if back.is_some() {
                format!(
                    "Muse Code could not open the branch it went back to, so the conversation continues where it was: {error}"
                )
            } else {
                format!(
                    "Muse Code could not open the branch it went back to. Reopen this conversation to continue where it was: {error}"
                )
            };
            (back, Err(said))
        }
    };

    let _lifecycle = state.session_lifecycle.lock().await;
    crate::release_session_launch(state, id).await;
    if let Some(session) = session {
        if outcome.is_ok()
            && let SessionHandle::MuseMsp(session) = &session
        {
            session.record_rewind(to_before, commands).await;
            if let Some(name) = name
                && let Err(error) = session.rename_native(&name).await
            {
                eprintln!("agentd: {error}");
            }
        }
        state.sessions.lock().await.insert(id.clone(), session);
        crate::conversation_titles::watch(state, id, view.turns.is_empty());
    } else {
        let released = synchord_protocol::SessionReleasedNotification {
            session_id: id.clone(),
        };
        if let Ok(params) = serde_json::to_value(released) {
            let _ = client.notify("session.released", params).await;
        }
    }
    outcome.map(|()| RewindConversationResponse {
        prefill: Some(prompt).filter(|prompt| !prompt.trim().is_empty()),
        restored_files: Vec::new(),
    })
}

/// The branch is the conversation's native session from here.
async fn save_native(
    state: &ServerState,
    moved: &crate::persistence::StoredSessionIdentity,
    session: &SessionHandle,
) -> Result<(), String> {
    debug_assert_eq!(moved.agent, AgentKind::Muse);
    let mut store = state.durable_store.lock().await;
    if moved.projectless {
        store.record_projectless_session(
            moved.session_id.clone(),
            moved.workspace_root.clone(),
            moved.workspace_path.clone(),
            &session.agent(),
            session.native_session_id(),
            session.transport(),
        )
    } else {
        store.record_session(
            moved.session_id.clone(),
            moved.workspace_root.clone(),
            moved.workspace_path.clone(),
            &session.agent(),
            session.native_session_id(),
            session.transport(),
        )
    }
    .map_err(|error| format!("failed to persist session identity: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(from: &str, to: &str, to_before: &str) -> Step {
        Step {
            from: from.to_owned(),
            to: to.to_owned(),
            to_before: TurnId::parse(to_before).unwrap(),
        }
    }

    fn started(session: &SessionId, seq: u64, turn: &str) -> SessionEvent {
        SessionEvent {
            session_id: session.clone(),
            seq,
            turn_id: Some(TurnId::parse(turn).unwrap()),
            event: SessionEventKind::TurnStarted {
                prompt: turn.to_owned(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                skill: None,
                origin: None,
            },
        }
    }

    #[test]
    fn the_sessions_a_conversation_moved_between_are_its_own_and_go_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (mine, other) = (SessionId::new(), SessionId::new());
        remember_on_open(root);
        assert_eq!(owner(root, "first"), None);
        add(root, &mine, step("first", "second", "turn-3")).unwrap();
        add(root, &mine, step("second", "third", "turn-2")).unwrap();
        add(root, &other, step("another", "its-branch", "turn-1")).unwrap();
        for native in ["first", "second", "third"] {
            assert!(moved_between(root, &mine, native));
            assert!(!moved_between(root, &other, native));
            assert_eq!(owner(root, native), Some(mine.clone()));
        }
        // Written beside the service, it claims nothing until the store opens again.
        let planted = SessionId::new();
        let record = Record {
            schema_version: SCHEMA_VERSION,
            session_id: planted.clone(),
            steps: vec![step("planted", "branch", "turn-1")],
        };
        fs::write(path(root, &planted), serde_json::to_vec(&record).unwrap()).unwrap();
        assert_eq!(owner(root, "planted"), None);
        remember_on_open(root);
        assert_eq!(owner(root, "planted"), Some(planted));
        assert_eq!(owner(root, "third"), Some(mine.clone()));

        prune_except(root, std::slice::from_ref(&other)).unwrap();
        assert_eq!(owner(root, "third"), None);
        assert!(!path(root, &mine).exists() && path(root, &other).exists());
        assert_eq!(owner(root, "another"), Some(other));
    }

    #[test]
    fn a_rewind_the_record_does_not_have_is_found_only_on_its_branch() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let session = SessionId::new();
        remember_on_open(root);
        let mut events = vec![
            started(&session, 1, "turn-1"),
            started(&session, 2, "turn-2"),
            started(&session, 3, "turn-3"),
        ];
        assert_eq!(unrecorded(root, &session, "first", &events), None);
        add(root, &session, step("first", "second", "turn-2")).unwrap();
        // It never moved: its session is still the first.
        assert_eq!(unrecorded(root, &session, "first", &events), None);
        let turn = TurnId::parse("turn-2").unwrap();
        assert_eq!(
            unrecorded(root, &session, "second", &events),
            Some(turn.clone())
        );
        events.push(SessionEvent {
            session_id: session.clone(),
            seq: 4,
            turn_id: None,
            event: SessionEventKind::ConversationRewound { to_before: turn },
        });
        assert_eq!(unrecorded(root, &session, "second", &events), None);
    }

    #[test]
    fn only_the_latest_steps_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let session = SessionId::new();
        remember_on_open(root);
        known(root, |records| {
            records.insert(
                session.clone(),
                (0..MAX_STEPS)
                    .map(|at| step(&format!("s{at}"), &format!("s{}", at + 1), "turn-1"))
                    .collect(),
            )
        });
        add(root, &session, step("last", "branch", "turn-1")).unwrap();
        assert!(!moved_between(root, &session, "s0"));
        assert!(moved_between(root, &session, "s1"));
        assert!(moved_between(root, &session, "branch"));
        assert!(fs::metadata(path(root, &session)).unwrap().len() < MAX_RECORD_BYTES);
        let written = read_all(root);
        assert_eq!(written[&session].len(), MAX_STEPS);
    }
}
