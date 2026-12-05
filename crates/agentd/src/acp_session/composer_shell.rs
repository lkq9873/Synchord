use super::*;

impl AcpSession {
    pub(super) async fn run_composer_shell(
        &self,
        turn: TurnId,
        command: String,
        cancel: Arc<tokio::sync::Notify>,
    ) {
        let snapshot = self.snapshot().await;
        let result = crate::composer_shell::Run {
            desktop: &self.desktop,
            snapshot: &snapshot,
            agent: self.agent.id,
            turn: &turn,
            command: &command,
            cancel,
        }
        .execute(|event| self.emit(Some(turn.clone()), event))
        .await;
        self.event_journal.composer_shell.recorded().await;
        let mut current = self.current_turn.lock().await;
        if current.as_ref() == Some(&turn) {
            self.emit(
                Some(turn.clone()),
                SessionEventKind::TurnCompleted {
                    status: result.status,
                    stop_reason: result.reason.into(),
                },
            )
            .await;
            current.take();
        }
        self.event_journal.composer_shell.finish(&turn);
    }
}
