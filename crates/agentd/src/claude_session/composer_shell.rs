use super::*;

impl ClaudeSession {
    pub(super) async fn start_composer_shell(
        &self,
        prompt: String,
        command: String,
        origin: Option<synchord_protocol::TurnOrigin>,
    ) -> Result<TurnId, String> {
        if self.closing.load(Ordering::Relaxed) {
            return Err("Reopen this conversation before running a shell command.".into());
        }
        let id = self.begin_turn(prompt, Vec::new(), None, origin).await?;
        let cancel = self.event_journal.composer_shell.begin(&id);
        let session = self.clone();
        let turn = id.clone();
        tokio::spawn(async move {
            let snapshot = session.snapshot().await;
            let result = crate::composer_shell::Run {
                desktop: &session.desktop,
                snapshot: &snapshot,
                agent: session.agent.id,
                turn: &turn,
                command: &command,
                cancel,
            }
            .execute(|event| session.emit(Some(turn.clone()), event))
            .await;
            session.event_journal.composer_shell.recorded().await;
            session
                .finish_turn(&turn, result.status, result.reason.into())
                .await;
            session.event_journal.composer_shell.finish(&turn);
        });
        Ok(id)
    }
}
