//! Side conversations Synchord keeps itself, for Agents that answer one side
//! question at a time over the conversation so far and keep no side thread:
//! Grok Build's `/btw` (`_x.ai/btw`) and Claude Code's `/btw` (the
//! `side_question` control request). Codex forks a thread for its own
//! (`codex_session::side`).
//!
//! The transcript is kept with its parent conversation (`side_store`):
//! saved as each question settles, restored when the parent next opens,
//! and removed when the side is closed or its parent is deleted. Each
//! question after the first comes with the exchanges before it, which the
//! Agent is handed in its own way. Stopping a question stops the Agent
//! answering it where the Agent can, and stops waiting for it always; an
//! answer that comes anyway is dropped.

use std::collections::VecDeque;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;

use synchord_protocol::{
    RpcClient, SessionEvent, SessionEventKind, SessionId, SessionSnapshot, SideConversation,
    SideConversationEventNotification, TurnId, TurnStatus,
};
use tokio::sync::Mutex;
use tokio::task::AbortHandle;

use crate::session::slash_command_name;
use crate::tool_text::truncate_line;

const MAX_EVENTS: usize = 512;
const MAX_PROMPT_BYTES: usize = 64 * 1024;
const MAX_ANSWER_BYTES: usize = 256 * 1024;

/// The conversation a side is opened on, and how its Agent answers.
pub(crate) trait SideAsker: Clone + Send + Sync + 'static {
    fn side_questions(&self) -> &SideQuestions;
    fn side_desktop(&self) -> &RpcClient;
    /// The durable store's root, where the side is kept with its parent.
    fn side_store_root(&self) -> &Path;
    /// The Agent's stable id, as its side record names it.
    fn side_agent(&self) -> &'static str;
    /// Whether the conversation's process can still answer.
    fn side_live(&self) -> bool;
    fn side_parent(&self) -> impl Future<Output = SessionSnapshot> + Send;
    /// Asks `question` after the side's `earlier` exchanges, oldest first.
    /// `id` names the question to `cancel_side`.
    fn ask_side(
        &self,
        id: String,
        question: String,
        earlier: Vec<(String, String)>,
    ) -> impl Future<Output = Result<String, String>> + Send;
    /// Stops the Agent answering question `id`, where it can.
    fn cancel_side(&self, id: String) -> impl Future<Output = ()> + Send;
}

/// The side conversation open on one conversation, if any.
#[derive(Clone, Default)]
pub(crate) struct SideQuestions(Arc<Mutex<Option<Side>>>);

struct Side {
    parent: SessionId,
    snapshot: SessionSnapshot,
    events: VecDeque<SessionEvent>,
    omitted_through: u64,
    /// The questions answered so far, as asked, and their answers.
    exchanges: Vec<(String, String)>,
    running: Option<Running>,
}

struct Running {
    turn: TurnId,
    question: String,
    wait: AbortHandle,
}

impl Side {
    fn view(&self, after: u64) -> SideConversation {
        SideConversation {
            retention: None,
            parent_session_id: self.parent.clone(),
            snapshot: self.snapshot.clone(),
            events: self
                .events
                .iter()
                .filter(|event| event.seq > after)
                .cloned()
                .collect(),
            events_omitted: self.omitted_through > after,
        }
    }

    /// Records a side event and hands it to the desktop, apart from the
    /// conversation's own events.
    async fn emit(&mut self, desktop: &RpcClient, turn_id: Option<TurnId>, kind: SessionEventKind) {
        let event = SessionEvent {
            session_id: self.snapshot.session_id.clone(),
            seq: self.snapshot.seq + 1,
            turn_id,
            event: kind,
        };
        self.snapshot.apply_event(&event);
        let excess = self.snapshot.turns.len().saturating_sub(MAX_EVENTS);
        self.snapshot.turns.drain(..excess);
        self.events.push_back(event.clone());
        while self.events.len() > MAX_EVENTS {
            if let Some(dropped) = self.events.pop_front() {
                self.omitted_through = dropped.seq;
            }
        }
        let _ = desktop
            .notify(
                "session.sideEvent",
                serde_json::to_value(SideConversationEventNotification {
                    parent_session_id: self.parent.clone(),
                    event,
                })
                .expect("side event serializes"),
            )
            .await;
    }
}

impl Side {
    fn record(&self, agent: &str) -> crate::side_store::SideRecord {
        crate::side_store::SideRecord::new(
            self.parent.clone(),
            agent,
            None,
            self.snapshot.clone(),
            self.events.iter().cloned().collect(),
            self.omitted_through,
            self.exchanges.clone(),
        )
    }

    fn restored(record: crate::side_store::SideRecord) -> Self {
        Self {
            parent: record.parent_session_id,
            snapshot: record.snapshot,
            events: record.events.into(),
            omitted_through: record.omitted_through,
            exchanges: record.exchanges,
            running: None,
        }
    }
}

/// Saves the side with its parent. A failed save is logged, never fatal:
/// the live side goes on, and its next settled question saves again.
fn persist<A: SideAsker>(asker: &A, side: &Side) {
    if let Err(error) =
        crate::side_store::save(asker.side_store_root(), &side.record(asker.side_agent()))
    {
        eprintln!("agentd: could not save a side conversation: {error}");
    }
}

/// Restores the parent's saved side into its empty slot, when it has one
/// of this Agent's. Returns whether a side is held afterwards.
async fn hydrate<A: SideAsker>(asker: &A) -> bool {
    let mut slot = asker.side_questions().0.lock().await;
    if slot.is_some() {
        return true;
    }
    let parent = asker.side_parent().await.session_id;
    let Some(record) = crate::side_store::load(asker.side_store_root(), &parent)
        .filter(|record| record.agent == asker.side_agent())
    else {
        return false;
    };
    *slot = Some(Side::restored(record));
    true
}

pub(crate) fn validate_question(prompt: &str) -> Result<(), String> {
    if prompt.trim().is_empty() || prompt.len() > MAX_PROMPT_BYTES {
        return Err("A side question must contain text and be at most 64 KiB.".to_owned());
    }
    if slash_command_name(prompt).is_some() {
        return Err(
            "Send a question in the side conversation; slash commands belong to the parent controls."
                .to_owned(),
        );
    }
    Ok(())
}

/// An answer as the side shows it: past 256 KiB, cut with a note.
pub(crate) fn bounded_answer(answer: &str) -> String {
    if answer.len() > MAX_ANSWER_BYTES {
        format!(
            "{}\n\n(The rest of the answer, past 256 KiB, is not shown.)",
            truncate_line(answer, MAX_ANSWER_BYTES)
        )
    } else {
        answer.to_owned()
    }
}

/// Why a side that is neither live nor saved cannot be read.
pub(crate) fn closed_message() -> String {
    "This side conversation has closed or was lost when agentd restarted.".to_owned()
}

fn owned<'a>(side: Option<&'a mut Side>, id: &SessionId) -> Result<&'a mut Side, String> {
    let side = side.ok_or_else(closed_message)?;
    if side.snapshot.session_id != *id {
        return Err(
            "The side conversation does not belong to this parent or has been replaced.".to_owned(),
        );
    }
    Ok(side)
}

/// The side open now, for a desktop that reloaded. A side saved with the
/// parent is restored as it is found, without asking the Agent anything.
pub(crate) async fn current<A: SideAsker>(asker: &A) -> Option<SideConversation> {
    if !asker.side_live() {
        return None;
    }
    hydrate(asker).await;
    asker
        .side_questions()
        .0
        .lock()
        .await
        .as_ref()
        .map(|side| side.view(0))
}

pub(crate) async fn open<A: SideAsker>(
    asker: &A,
    prompt: Option<String>,
) -> Result<(SideConversation, Option<TurnId>), String> {
    if let Some(prompt) = &prompt {
        validate_question(prompt)?;
    }
    if !asker.side_live() {
        return Err("The parent conversation is no longer running.".to_owned());
    }
    let parent = asker.side_parent().await;
    let mut slot = asker.side_questions().0.lock().await;
    if slot.is_none()
        && let Some(record) = crate::side_store::load(asker.side_store_root(), &parent.session_id)
            .filter(|record| record.agent == asker.side_agent())
    {
        *slot = Some(Side::restored(record));
    }
    if slot.is_some() {
        return Err(
            "This parent already has a side conversation; close it before opening another."
                .to_owned(),
        );
    }
    let side = slot.insert(Side {
        parent: parent.session_id.clone(),
        snapshot: SessionSnapshot {
            session_id: SessionId::new(),
            workspace_root: parent.workspace_root,
            workspace_path: parent.workspace_path,
            transport: parent.transport,
            seq: 0,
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
        },
        events: VecDeque::new(),
        omitted_through: 0,
        exchanges: Vec::new(),
        running: None,
    });
    persist(asker, side);
    let turn = match prompt {
        Some(prompt) => Some(begin(asker, side, prompt).await),
        None => None,
    };
    Ok((side.view(0), turn))
}

/// The side named `id`, as seen after `after`.
pub(crate) async fn read<A: SideAsker>(
    asker: &A,
    id: &SessionId,
    after: u64,
) -> Result<SideConversation, String> {
    hydrate(asker).await;
    let mut slot = asker.side_questions().0.lock().await;
    Ok(owned(slot.as_mut(), id)?.view(after))
}

pub(crate) async fn ask<A: SideAsker>(
    asker: &A,
    id: &SessionId,
    prompt: String,
) -> Result<TurnId, String> {
    validate_question(&prompt)?;
    if !asker.side_live() {
        return Err("This side conversation has closed.".to_owned());
    }
    hydrate(asker).await;
    let mut slot = asker.side_questions().0.lock().await;
    let side = owned(slot.as_mut(), id)?;
    if side.running.is_some() {
        return Err("Wait for the answer, or stop it, before asking again.".to_owned());
    }
    Ok(begin(asker, side, prompt).await)
}

/// Begins a question's turn and waits for the answer off the caller; the
/// side's lock is held until the wait can find its turn.
async fn begin<A: SideAsker>(asker: &A, side: &mut Side, prompt: String) -> TurnId {
    let turn_id = TurnId::new();
    side.emit(
        asker.side_desktop(),
        Some(turn_id.clone()),
        SessionEventKind::TurnStarted {
            prompt: prompt.clone(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            skill: None,
            origin: None,
        },
    )
    .await;
    let question = SessionId::new().to_string();
    let earlier = side.exchanges.clone();
    let side_id = side.snapshot.session_id.clone();
    let answering = turn_id.clone();
    let owner = asker.clone();
    let asked = question.clone();
    let wait = tokio::spawn(async move {
        let answer = owner.ask_side(asked, prompt.clone(), earlier).await;
        let mut slot = owner.side_questions().0.lock().await;
        let Some(side) = slot
            .as_mut()
            .filter(|side| side.snapshot.session_id == side_id)
        else {
            return;
        };
        if side.running.as_ref().map(|running| &running.turn) != Some(&answering) {
            return;
        }
        side.running = None;
        let desktop = owner.side_desktop();
        let status = match answer {
            Ok(answer) => {
                let shown = bounded_answer(&answer);
                side.exchanges.push((prompt, answer));
                if !shown.is_empty() {
                    side.emit(
                        desktop,
                        Some(answering.clone()),
                        SessionEventKind::AgentMessageChunk { text: shown },
                    )
                    .await;
                }
                (TurnStatus::Completed, "end_turn")
            }
            Err(error) => {
                side.emit(
                    desktop,
                    Some(answering.clone()),
                    SessionEventKind::ProtocolError { message: error },
                )
                .await;
                (TurnStatus::Failed, "error")
            }
        };
        side.emit(
            desktop,
            Some(answering.clone()),
            SessionEventKind::TurnCompleted {
                status: status.0,
                stop_reason: status.1.to_owned(),
            },
        )
        .await;
        persist(&owner, side);
    });
    side.running = Some(Running {
        turn: turn_id.clone(),
        question,
        wait: wait.abort_handle(),
    });
    turn_id
}

/// Stops the side's question: the Agent stops answering it where it can,
/// and the side stops waiting for it.
pub(crate) async fn cancel<A: SideAsker>(
    asker: &A,
    id: &SessionId,
    turn_id: &TurnId,
) -> Result<bool, String> {
    let mut slot = asker.side_questions().0.lock().await;
    let side = owned(slot.as_mut(), id)?;
    if side.running.as_ref().map(|running| &running.turn) != Some(turn_id) {
        return Ok(false);
    }
    let Some(running) = side.running.take() else {
        return Ok(false);
    };
    running.wait.abort();
    side.emit(
        asker.side_desktop(),
        Some(turn_id.clone()),
        SessionEventKind::TurnCompleted {
            status: TurnStatus::Cancelled,
            stop_reason: "cancelled".to_owned(),
        },
    )
    .await;
    persist(asker, side);
    drop(slot);
    asker.cancel_side(running.question).await;
    Ok(true)
}

/// Closes the side for good: its saved record goes with it, as it does
/// when its parent is deleted.
pub(crate) async fn close<A: SideAsker>(asker: &A, id: &SessionId) -> Result<bool, String> {
    hydrate(asker).await;
    let mut slot = asker.side_questions().0.lock().await;
    let Some(side) = slot.as_ref() else {
        // A side saved while its parent was closed closes from its record.
        let parent = asker.side_parent().await.session_id;
        let saved = crate::side_store::load(asker.side_store_root(), &parent)
            .filter(|record| record.agent == asker.side_agent());
        return match saved {
            Some(record) if record.side_session_id == *id => {
                crate::side_store::remove(asker.side_store_root(), &parent)
                    .map_err(|error| error.to_string())?;
                Ok(true)
            }
            Some(_) => Err(
                "The side conversation does not belong to this parent or has been replaced."
                    .to_owned(),
            ),
            None => Ok(false),
        };
    };
    if side.snapshot.session_id != *id {
        return Err(
            "The side conversation does not belong to this parent or has been replaced.".to_owned(),
        );
    }
    let parent = side.parent.clone();
    let running = slot.take().and_then(|side| side.running);
    drop(slot);
    if let Err(error) = crate::side_store::remove(asker.side_store_root(), &parent) {
        eprintln!("agentd: could not remove a closed side conversation: {error}");
    }
    if let Some(running) = running {
        running.wait.abort();
        asker.cancel_side(running.question).await;
    }
    Ok(true)
}

/// The parent is closing: the side is saved with it and reopens when the
/// parent does. A question still being answered settles as cancelled,
/// since its process is going with the parent.
pub(crate) async fn end<A: SideAsker>(asker: &A) {
    let taken = asker.side_questions().0.lock().await.take();
    let Some(mut side) = taken else {
        return;
    };
    if let Some(running) = side.running.take() {
        running.wait.abort();
        side.emit(
            asker.side_desktop(),
            Some(running.turn.clone()),
            SessionEventKind::TurnCompleted {
                status: TurnStatus::Cancelled,
                stop_reason: "cancelled".to_owned(),
            },
        )
        .await;
        persist(asker, &side);
        asker.cancel_side(running.question).await;
    } else {
        persist(asker, &side);
    }
}

/// The process the side asked is gone: a question waiting fails in the
/// saved record, and the live view ends. The `AgentExited` itself is not
/// saved: the side reopens with its parent's next process.
pub(crate) async fn process_ended<A: SideAsker>(asker: &A, exit_code: Option<i32>) {
    let desktop = asker.side_desktop().clone();
    let Some(mut side) = asker.side_questions().0.lock().await.take() else {
        return;
    };
    if let Some(running) = side.running.take() {
        running.wait.abort();
        side.emit(
            &desktop,
            Some(running.turn),
            SessionEventKind::TurnCompleted {
                status: TurnStatus::Failed,
                stop_reason: "agent_exited".to_owned(),
            },
        )
        .await;
    }
    persist(asker, &side);
    side.emit(&desktop, None, SessionEventKind::AgentExited { exit_code })
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_questions_are_questions() {
        for prompt in ["/btw x", " /side x", "/goal x", " "] {
            assert!(validate_question(prompt).is_err(), "{prompt}");
        }
        assert!(validate_question(&"x".repeat(MAX_PROMPT_BYTES + 1)).is_err());
        assert!(validate_question("What does /btw do?").is_ok());
    }

    #[test]
    fn a_long_answer_is_cut_with_a_note() {
        assert_eq!(bounded_answer("short"), "short");
        let long = bounded_answer(&"x".repeat(MAX_ANSWER_BYTES + 10));
        assert!(long.ends_with("(The rest of the answer, past 256 KiB, is not shown.)"));
        assert!(long.len() < MAX_ANSWER_BYTES + 100);
    }
}
