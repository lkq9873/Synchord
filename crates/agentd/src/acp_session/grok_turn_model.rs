use super::*;

impl AcpSession {
    pub(super) async fn set_grok_model(
        &self,
        options: &[SessionConfigOption],
    ) -> Result<(), String> {
        let model =
            config_string_value(options, "model").ok_or("Grok session omitted its model")?;
        let effort = config_string_value(options, "reasoning_effort")
            .ok_or("Grok session omitted its reasoning effort")?;
        let window =
            config_string_value(options, "context_window").and_then(|value| value.parse().ok());
        timeout(
            Duration::from_secs(15),
            self.acp.call(
                "session/set_model",
                json!({
                    "sessionId": self.acp_session_id.as_ref(),
                    "modelId": model,
                    "_meta": grok_set_model_meta(effort, window)
                }),
            ),
        )
        .await
        .map_err(|_| "Grok session/set_model timed out".to_owned())?
        .map(|_| ())
        .map_err(|error| error.to_string())
    }

    pub(super) async fn restore_grok_model(&self, turn: &TurnId) {
        if !self.turn_model.pending() {
            return;
        }
        let options = self.snapshot.lock().await.config_options.clone();
        let model = config_string_value(&options, "model").unwrap_or("the previous selection");
        let result = self.set_grok_model(&options).await;
        if let Some(event) = self.turn_model.finish("Grok Build", model, result) {
            self.emit(Some(turn.clone()), event).await;
        }
    }
}
