use std::sync::{Mutex, MutexGuard};

use synchord_protocol::{
    GoalStatus, NoticeLevel, SessionConfigChangeBehavior, SessionEventKind, SessionRuntimeState,
    SessionSnapshot,
};

const RESTORE_REFUSAL: &str =
    "The conversation's model could not be restored. Reopen this conversation before continuing.";

pub(crate) fn validate(
    snapshot: &SessionSnapshot,
    agent: &str,
    prompt: &str,
    model: &str,
) -> Result<(), String> {
    if crate::session::slash_command_name(prompt).is_some()
        || crate::session::user_shell_command(prompt).is_some()
    {
        return Err("A one-turn model can only be selected for a new message.".into());
    }
    if snapshot.runtime != SessionRuntimeState::Ready {
        return Err(
            "Wait for the conversation to be ready before selecting a one-turn model.".into(),
        );
    }
    let option = snapshot
        .config_options
        .iter()
        .find(|option| option.id == "model")
        .ok_or_else(|| format!("{agent} does not offer a one-turn model in this conversation."))?;
    if option.change_behavior == SessionConfigChangeBehavior::NewSession {
        return Err(format!(
            "{agent} can only select a model when creating a new conversation."
        ));
    }
    if model.is_empty()
        || model.len() > 256
        || model.trim() != model
        || model.chars().any(char::is_control)
    {
        return Err("Choose a valid model for this turn.".into());
    }
    // Goal and task continuations can begin inside the host before the client
    // sees the previous turn end and can restore a standing model.
    if snapshot.transport != synchord_protocol::SessionTransport::AntigravityServer
        && (snapshot
            .goal
            .as_ref()
            .is_some_and(|g| g.status == GoalStatus::Active)
            || snapshot.tasks.as_ref().is_some_and(|tasks| {
                !tasks.live_background.is_empty()
                    || tasks.items.iter().any(|task| {
                        matches!(
                            task.status.as_deref(),
                            Some("running" | "queued" | "pending")
                        )
                    })
            }))
    {
        return Err(
            "Pause the active goal or wait for background tasks before selecting a one-turn model."
                .into(),
        );
    }
    Ok(())
}

pub(crate) fn selected(model: String) -> SessionEventKind {
    SessionEventKind::TurnModelSelected {
        model_for_turn: model,
    }
}

pub(crate) fn recover_on_open(saved: Option<&SessionSnapshot>) -> bool {
    saved
        .and_then(|snapshot| snapshot.turns.last())
        .is_some_and(|turn| turn.model_for_turn.is_some())
}

#[derive(Default)]
struct State {
    pending: bool,
    failed: bool,
    side_questions: usize,
    // A host may publish its temporary selection on a notification lane after
    // acknowledging the restore on the request lane. Keep ignoring this
    // model until the standing model is observed or another choice is made.
    temporary: Option<String>,
}

#[derive(Default)]
pub(crate) struct Restoration(Mutex<State>);

pub(crate) struct SideQuestion<'a>(&'a Restoration);

impl Drop for SideQuestion<'_> {
    fn drop(&mut self) {
        self.0.lock().side_questions -= 1;
    }
}

impl Restoration {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn check(&self) -> Result<(), String> {
        if self.lock().failed {
            return Err(RESTORE_REFUSAL.into());
        }
        Ok(())
    }

    pub(crate) fn begin(&self, model: &str) -> Result<(), String> {
        let mut state = self.lock();
        if state.side_questions != 0 {
            return Err(
                "Wait for the side question to finish before selecting a one-turn model.".into(),
            );
        }
        state.pending = true;
        state.temporary = Some(model.to_owned());
        Ok(())
    }

    /// Claude Code and Grok Build answer /btw on the parent's model.
    pub(crate) fn side_question(&self) -> Result<SideQuestion<'_>, String> {
        let mut state = self.lock();
        if state.failed {
            return Err(RESTORE_REFUSAL.into());
        }
        if state.pending {
            return Err(
                "Wait for the one-turn model to finish before asking a side question.".into(),
            );
        }
        state.side_questions += 1;
        Ok(SideQuestion(self))
    }

    pub(crate) fn pending(&self) -> bool {
        self.lock().pending
    }

    pub(crate) fn ignore_model(&self, reported: &str, standing: Option<&str>) -> bool {
        let mut state = self.lock();
        if state.pending || state.failed || state.temporary.as_deref() == Some(reported) {
            return true;
        }
        if Some(reported) == standing {
            state.temporary = None;
        }
        false
    }

    pub(crate) fn explicit_change(&self) {
        self.lock().temporary = None;
    }

    pub(crate) fn finish(
        &self,
        agent: &str,
        model: &str,
        result: Result<(), String>,
    ) -> Option<SessionEventKind> {
        let mut state = self.lock();
        if !state.pending {
            return None;
        }
        state.pending = false;
        result.err().map(|reason| {
            state.failed = true;
            SessionEventKind::Notice {
                level: NoticeLevel::Warning,
                text: format!(
                    "{agent} could not restore the conversation model to {model}. Reopen this conversation before continuing. {reason}"
                ),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_turn_model_and_native_side_question_preserve_their_distinct_models() {
        let restore = Restoration::default();
        let side = restore.side_question().unwrap();
        assert!(restore.begin("temporary-model").is_err());
        drop(side);
        restore.begin("temporary-model").unwrap();
        assert!(restore.side_question().is_err());
        assert!(restore.finish("Agent", "standing-model", Ok(())).is_none());
        assert!(restore.side_question().is_ok());
    }
}
