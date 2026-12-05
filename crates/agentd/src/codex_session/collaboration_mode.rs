//! Codex retains Plan until Default is sent explicitly, even across turns.
//! Goals and inline review begin without turn/start, so their standing mode
//! must agree with the conversation before they are asked to do any work.
use super::*;

pub(super) fn collaboration_mode(mode: &str, model: &str, effort: &str) -> Value {
    json!({
        "mode": mode,
        "settings": {"model": model, "reasoning_effort": effort, "developer_instructions": null}
    })
}

impl CodexSession {
    pub(super) async fn restore_turn_model(&self, turn: &TurnId) {
        let mode = self.mode.lock().await.clone();
        let model = self.model.lock().await.clone();
        let result = self.apply_collaboration_mode(&mode).await;
        if let Some(event) = self.turn_model.finish("Codex", &model, result) {
            self.emit(Some(turn.clone()), event).await;
        }
    }

    pub(super) async fn apply_current_settings(&self) -> Result<(), String> {
        self.apply_current_permission().await?;
        let mode = self.mode.lock().await;
        self.apply_collaboration_mode(&mode).await
    }

    pub(super) async fn apply_collaboration_mode(&self, mode: &str) -> Result<(), String> {
        if !matches!(mode, "default" | "plan") {
            return Err(format!("unsupported Codex mode: {mode}"));
        }
        let model = self.model.lock().await.clone();
        let effort = self.effort.lock().await.clone();
        apply(&self.rpc, &self.native_thread_id, mode, &model, &effort).await
    }
}

pub(super) async fn apply(
    rpc: &RpcClient,
    thread: &str,
    mode: &str,
    model: &str,
    effort: &str,
) -> Result<(), String> {
    let response = timeout(
        Duration::from_secs(20),
        rpc.call(
            "thread/settings/update",
            json!({
                "threadId": thread,
                "collaborationMode": collaboration_mode(mode, model, effort)
            }),
        ),
    )
    .await
    .map_err(|_| "Codex mode update timed out; retry before continuing".to_owned())?
    .map_err(|error| format!("Codex refused the collaboration mode update: {error}"))?;
    if !response.is_object() {
        return Err(
            "Codex did not confirm the collaboration mode update; retry before continuing.".into(),
        );
    }
    Ok(())
}
