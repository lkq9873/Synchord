//! Native proposed-plan decision. The todo list (`turn/plan/updated`) is unrelated.
use super::side::Events;
use super::*;
use synchord_protocol::PendingSessionPlan;

const MAX_PLAN_BYTES: usize = 512 * 1024;

#[derive(serde::Deserialize)]
struct NativePlanTurn {
    id: String,
    status: String,
    items: Vec<Value>,
}

impl CodexSession {
    pub(super) async fn proposed_plan(&self, turn: &TurnId, text: Option<&str>) {
        // The newest completed item supersedes earlier proposals even when it
        // cannot be offered for execution (blank, malformed or too large).
        self.proposed_plan.lock().await.take();
        if matches!(
            self.event_journal,
            Events::Temporary(_) | Events::Attached { .. }
        ) || *self.mode.lock().await != "plan"
        {
            return;
        }
        let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
            return;
        };
        if text.len() > MAX_PLAN_BYTES {
            self.notice(NoticeLevel::Warning, "The proposed plan is too large to retain a decision safely; continue in this conversation.".into()).await;
            return;
        }
        *self.proposed_plan.lock().await = Some(PendingSessionPlan {
            plan_id: uuid::Uuid::new_v4().to_string(),
            turn_id: turn.clone(),
            markdown: text.to_owned(),
        });
    }

    /// Clear the earlier proposal before sending a steer. Notifications for a
    /// replacement plan can precede the steer response and must survive it.
    pub(super) async fn steer_with_plan_boundary(&self, params: Value) -> Result<(), String> {
        let previous = self.proposed_plan.lock().await.take();
        match self.rpc.call("turn/steer", params).await {
            Ok(_) => Ok(()),
            Err(error) => {
                if let Some(plan) = previous {
                    let current = self.current_turn.lock().await;
                    let mut staged = self.proposed_plan.lock().await;
                    if staged.is_none() {
                        if current
                            .as_ref()
                            .is_some_and(|turn| turn.synchord_id == plan.turn_id)
                        {
                            *staged = Some(plan);
                        } else if current.is_none() {
                            let snapshot = self.snapshot().await;
                            if snapshot.runtime == synchord_protocol::SessionRuntimeState::Ready
                                && snapshot.pending_plan.is_none()
                                && snapshot.turns.last().is_some_and(|turn| {
                                    turn.turn_id == plan.turn_id
                                        && turn.status == TurnStatus::Completed
                                })
                            {
                                drop(staged);
                                self.emit(
                                    Some(plan.turn_id.clone()),
                                    SessionEventKind::PlanDecisionChanged { plan: Some(plan) },
                                )
                                .await;
                            }
                        }
                    }
                }
                Err(error.to_string())
            }
        }
    }

    pub(super) async fn plan_turn_finished(&self, turn: &TurnId, status: &TurnStatus) {
        let proposed = self.proposed_plan.lock().await.take();
        if let Some(plan) = proposed
            && plan.turn_id == *turn
            && *status == TurnStatus::Completed
            && *self.mode.lock().await == "plan"
        {
            self.emit(
                Some(turn.clone()),
                SessionEventKind::PlanDecisionChanged { plan: Some(plan) },
            )
            .await;
        }
    }

    pub(crate) async fn pending_plan(&self, id: &str) -> Result<PendingSessionPlan, String> {
        if self.closing.load(Ordering::Relaxed) || !self.hold.host().running() {
            return Err("The Codex conversation is no longer running; reopen it before deciding on its plan.".into());
        }
        // Completion holds this slot through publication of the pending plan.
        if self.current_turn.lock().await.is_some() {
            return Err("Wait for the current turn to finish before deciding on a plan.".into());
        }
        let snapshot = self.snapshot.lock().await;
        if snapshot.runtime != synchord_protocol::SessionRuntimeState::Ready {
            return Err("The conversation is not ready for a plan decision; reopen it or wait for it to settle.".into());
        }
        snapshot
            .pending_plan
            .clone()
            .filter(|p| p.plan_id == id)
            .ok_or_else(|| {
                "This plan is no longer awaiting a decision; refresh the conversation.".into()
            })
    }

    /// A saved local choice must not execute a different plan after another
    /// native client used or rewound the thread while Synchord was closed.
    pub(crate) async fn verify_native_plan(&self, plan: &PendingSessionPlan) -> Result<(), String> {
        let result = timeout(Duration::from_secs(10), self.rpc.call("thread/turns/list", json!({
            "threadId":self.native_thread_id.as_ref(), "limit":1, "sortDirection":"desc", "itemsView":"full"
        }))).await.map_err(|_| "Codex could not confirm the current native plan: history read timed out. No implementation turn was submitted.".to_owned())?
            .map_err(|e| format!("Codex could not confirm the current native plan: {e}. No implementation turn was submitted."))?;
        let invalid = || {
            "Codex returned invalid plan history; no implementation turn was submitted.".to_owned()
        };
        let turns: Vec<NativePlanTurn> =
            serde_json::from_value(result.get("data").cloned().ok_or_else(invalid)?)
                .map_err(|_| invalid())?;
        if turns.len() > 1
            || turns.iter().any(|turn| {
                turn.id.is_empty()
                    || !matches!(
                        turn.status.as_str(),
                        "completed" | "failed" | "interrupted" | "inProgress"
                    )
                    || turn.items.iter().any(|item| {
                        item.get("type").and_then(Value::as_str).is_none()
                            || (item["type"] == "plan"
                                && item.get("text").and_then(Value::as_str).is_none())
                    })
            })
        {
            return Err(invalid());
        }
        let current = turns.first().is_some_and(|turn| {
            let own = turn.id == plan.turn_id.as_str()
                || turn.items.iter().any(|item| {
                    item["type"] == "userMessage"
                        && item.get("clientId").and_then(Value::as_str)
                            == Some(plan.turn_id.as_str())
                });
            own && turn.status == "completed"
                && turn
                    .items
                    .iter()
                    .rev()
                    .find(|item| item["type"] == "plan")
                    .and_then(|item| item.get("text"))
                    .and_then(Value::as_str)
                    .is_some_and(|text| text.trim() == plan.markdown.trim())
        });
        if !current {
            // A persisted read can lag live completion. Do not erase the
            // person's choice or claim a definite native change from a mismatch.
            return Err("Codex could not confirm that this saved plan is still current; the native history differs or has not synchronized. No implementation turn was submitted. Refresh or ask for a new plan.".into());
        }
        Ok(())
    }

    pub(crate) async fn discard_unused_plan_thread(&self) -> Result<(), String> {
        if !self.snapshot().await.turns.is_empty() || self.current_turn.lock().await.is_some() {
            return Err("it has a submitted turn; inspect it before retrying".into());
        }
        let result = timeout(
            Duration::from_secs(10),
            self.rpc.call(
                "thread/delete",
                json!({"threadId":self.native_thread_id.as_ref()}),
            ),
        )
        .await
        .map_err(|_| "native cleanup was not confirmed".to_owned())?
        .map_err(|e| format!("native cleanup failed: {e}"))?;
        if !result.is_object() {
            return Err("native cleanup acknowledgement was invalid".into());
        }
        self.close().await;
        Ok(())
    }

    pub(crate) async fn dismiss_plan(&self) {
        if self.snapshot.lock().await.pending_plan.is_some() {
            self.emit(None, SessionEventKind::PlanDecisionChanged { plan: None })
                .await;
        }
    }

    /// Native TUI's original-thread path uses this exact prompt and Default.
    /// Fresh path prepares untrusted context natively, then uses its returned prompt.
    pub(crate) async fn prepare_plan(
        &self,
        plan: &PendingSessionPlan,
        fresh: bool,
    ) -> Result<String, String> {
        self.set_config_option("mode".into(), SessionConfigValue::String("default".into()))
            .await
            .map_err(|e| e.to_string())?;
        if !fresh {
            return Ok("Implement the plan.".into());
        }
        let result = timeout(
            Duration::from_secs(20),
            self.rpc.call(
                "thread/prepareApprovedPlan",
                json!({"threadId":self.native_thread_id.as_ref(),"markdown":plan.markdown}),
            ),
        )
        .await
        .map_err(|_| {
            "Codex approved-plan preparation timed out; no implementation turn was submitted."
                .to_owned()
        })?
        .map_err(|e| format!("Codex could not prepare the plan in the fresh conversation: {e}"))?;
        result.get("prompt").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_owned)
            .ok_or_else(|| "Codex did not return the prepared plan's first prompt; no implementation turn was submitted.".into())
    }
}
