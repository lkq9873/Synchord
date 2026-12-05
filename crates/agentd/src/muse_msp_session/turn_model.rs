use super::*;

impl MuseMspSession {
    pub(super) async fn set_native_model(&self, model: &str) -> Result<(), String> {
        timeout(
            Duration::from_secs(15),
            self.msp.call(
                "session/setModel",
                json!({
                    "commandId": command_id(),
                    "sessionId": self.msp_session_id.as_ref(),
                    "model": {"modelId": wire_model(model, self.contributor)},
                }),
            ),
        )
        .await
        .map_err(|_| "Muse Code session/setModel timed out".to_owned())?
        .map(|_| ())
        .map_err(|error| error.to_string())
    }

    pub(super) async fn prepare_turn_model(&self, model: &str) -> Result<(), String> {
        if self.contributor != model.ends_with(CONTRIBUTOR) {
            return Err(
                "Muse Code can only change contributor mode when creating a new conversation."
                    .into(),
            );
        }
        let standing = self
            .model
            .lock()
            .await
            .clone()
            .ok_or("Muse Code did not report a conversation model to restore.")?;
        if standing == model {
            return Ok(());
        }
        let snapshot = self.snapshot.lock().await;
        if !snapshot.config_options.iter().any(|option| {
            option.id == "model" && option.choices.iter().any(|choice| choice.value == model)
        }) {
            return Err(format!("Unknown Muse Code model: {model}"));
        }
        drop(snapshot);
        if let Some(effort) = self.reasoning_effort.lock().await.clone() {
            let provider = self.provider.lock().await.clone();
            validate_reasoning_effort(
                &effort,
                Some(model),
                self.reported_efforts(provider.as_deref(), model).as_deref(),
            )?;
        }
        self.turn_model.begin(model)?;
        if let Err(error) = self.set_native_model(model).await {
            self.restore_turn_model(None).await;
            return Err(format!(
                "Muse Code could not select {model} for this turn: {error}"
            ));
        }
        Ok(())
    }

    pub(super) async fn restore_turn_model(&self, turn: Option<&TurnId>) {
        if !self.turn_model.pending() {
            return;
        }
        let model = self
            .model
            .lock()
            .await
            .clone()
            .expect("temporary selection requires a standing model");
        let result = self.set_native_model(&model).await;
        if let Some(event) = self.turn_model.finish("Muse Code", &model, result) {
            self.emit(turn.cloned(), event).await;
        }
    }

    pub(super) async fn refuse_queued_override(&self, turn: &TurnId) -> Result<TurnId, String> {
        let removed = timeout(
            Duration::from_secs(5),
            self.msp.call(
                "turn/unqueue",
                json!({
                    "commandId": command_id(),
                    "sessionId": self.msp_session_id.as_ref(),
                    "turnId": turn.as_str(),
                }),
            ),
        )
        .await
        .is_ok_and(|result| result.is_ok());
        self.restore_turn_model(None).await;
        if removed {
            Err("Muse Code became busy before the one-turn model could be used. Send the message when the conversation is idle.".into())
        } else {
            Err("Muse Code became busy and did not confirm removing the queued message. Inspect the conversation before sending it again.".into())
        }
    }
}
