use super::*;
use synchord_protocol::{
    CompactSessionResponse, ContextCompaction, ContextCost, ContextTokens, ContextUsageGroup,
    SessionContextReading,
};
impl CodexSession {
    fn context_tracker(&self) -> Result<&crate::session_context::Tracker, String> {
        match &self.event_journal {
            side::Events::Durable(j) | side::Events::Attached { journal: j, .. } => Ok(j.context()),
            _ => Err("Temporary side conversations have no durable context reader.".into()),
        }
    }
    pub(crate) async fn read_context(&self) -> Result<SessionContextReading, String> {
        let tracker = self.context_tracker()?;
        let snapshot = self.snapshot().await;
        let (usage, config) = tokio::join!(
            self.rpc.call(
                "account/usage/read",
                json!({"threadId":self.native_thread_id.as_ref()})
            ),
            self.rpc.call(
                "config/read",
                json!({"cwd":snapshot.workspace_path.as_str(),"includeLayers":false})
            )
        );
        let latest = self.latest_usage.lock().await.clone();
        Ok(tracker
            .update(&self.desktop, &snapshot, |r| {
                if let Some(latest) = latest {
                    parse_usage(r, &latest);
                }
                if let Ok(config) = config {
                    r.auto_compact_tokens = config
                        .pointer("/config/model_auto_compact_token_limit")
                        .and_then(Value::as_u64);
                }
                match usage {
                    Ok(v) => {
                        r.notes
                            .retain(|n| !n.starts_with("Conversation usage unavailable:"));
                        parse_account(r, &v, self.native_thread_id.as_ref());
                    }
                    Err(e) => {
                        let note = format!("Conversation usage unavailable: {e}");
                        r.notes
                            .retain(|n| !n.starts_with("Conversation usage unavailable:"));
                        r.notes.push(note);
                    }
                }
            })
            .await)
    }
    pub(super) async fn observe_context(&self, v: &Value) {
        if let Ok(tracker) = self.context_tracker() {
            tracker
                .update(&self.desktop, &self.snapshot().await, |r| parse_usage(r, v))
                .await;
        }
    }
    pub(super) async fn context_turn_settled(&self, id: &TurnId, status: TurnStatus, reason: &str) {
        if let Ok(tracker) = self.context_tracker() {
            let old = tracker.reading().await;
            if old
                .compaction
                .as_ref()
                .is_some_and(|c| c.id.as_deref() == Some(id.as_str()))
            {
                tracker
                    .update(&self.desktop, &self.snapshot().await, |r| {
                        if let Some(c) = &mut r.compaction
                            && c.state == "running"
                        {
                            c.state = match status {
                                TurnStatus::Cancelled => "cancelled",
                                TurnStatus::Failed => "failed",
                                _ => "unknown",
                            }
                            .into();
                            c.reason = Some(reason.into());
                        }
                    })
                    .await;
            }
        }
    }
    pub(crate) async fn compact_context(&self) -> Result<CompactSessionResponse, String> {
        let turn = self
            .begin_turn("/compact".into(), vec![], None, None)
            .await?;
        let snapshot = self.snapshot().await;
        if let Ok(tracker) = self.context_tracker() {
            tracker
                .update(&self.desktop, &snapshot, |r| {
                    r.compaction = Some(ContextCompaction {
                        id: Some(turn.to_string()),
                        state: "running".into(),
                        trigger: Some("manual".into()),
                        ..Default::default()
                    })
                })
                .await;
        }
        if let Err(error) = self
            .rpc
            .call(
                "thread/compact/start",
                json!({"threadId":self.native_thread_id.as_ref()}),
            )
            .await
        {
            let reason = error.to_string();
            self.finish_turn(&turn, TurnStatus::Failed, reason.clone())
                .await;
            if let Ok(tracker) = self.context_tracker() {
                tracker
                    .update(&self.desktop, &self.snapshot().await, |r| {
                        if let Some(c) = &mut r.compaction {
                            c.state = "failed".into();
                            c.reason = Some(reason.clone());
                        }
                    })
                    .await;
            }
            return Err(reason);
        }
        Ok(CompactSessionResponse {
            session_id: snapshot.session_id,
            state: "accepted".into(),
            turn_id: Some(turn),
            reason: None,
        })
    }
    pub(super) async fn context_compacted(&self) {
        if let Ok(tracker) = self.context_tracker() {
            let snapshot = self.snapshot().await;
            let pending = tracker.reading().await.compaction;
            tracker.compacted(snapshot.seq, None).await;
            tracker
                .update(&self.desktop, &snapshot, |r| {
                    let c = r.compaction.get_or_insert_with(ContextCompaction::default);
                    c.state = "completed".into();
                })
                .await;
            let active = self.current_turn.lock().await.clone();
            if let Some(active) = active
                && pending.as_ref().is_some_and(|c| {
                    c.trigger.as_deref() == Some("manual")
                        && c.id.as_deref() == Some(active.synchord_id.as_str())
                })
            {
                self.finish_turn(
                    &active.synchord_id,
                    TurnStatus::Completed,
                    "compacted".into(),
                )
                .await;
            }
        }
    }
}
fn tokens(v: &Value) -> ContextTokens {
    ContextTokens {
        input: v.get("inputTokens").and_then(Value::as_u64),
        cached_input: v.get("cachedInputTokens").and_then(Value::as_u64),
        cache_write: v.get("cacheWriteInputTokens").and_then(Value::as_u64),
        output: v.get("outputTokens").and_then(Value::as_u64),
        reasoning: v.get("reasoningOutputTokens").and_then(Value::as_u64),
        total: v.get("totalTokens").and_then(Value::as_u64),
        ..Default::default()
    }
}
fn parse_usage(r: &mut SessionContextReading, v: &Value) {
    let v = v.get("tokenUsage").unwrap_or(v);
    if !v.is_object() {
        return;
    }
    if v["last"].is_object() {
        let last = tokens(&v["last"]);
        r.used_tokens = last
            .total
            .zip(last.reasoning)
            .map(|(t, n)| t.saturating_sub(n));
        r.last_usage = Some(last);
    }
    if v["total"].is_object() {
        r.total_usage = Some(tokens(&v["total"]));
    }
    r.window_tokens = v
        .get("modelContextWindow")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0);
}
fn parse_account(r: &mut SessionContextReading, v: &Value, id: &str) {
    r.credits_micros = None;
    r.usage_groups.clear();
    r.cost = None;
    let Some(v) = v
        .get("threadUsage")
        .filter(|v| v.get("threadId").and_then(Value::as_str) == Some(id))
    else {
        return;
    };
    r.credits_micros = v.get("estimatedUsageCreditsMicros").and_then(Value::as_u64);
    r.cost = v
        .get("estimatedUsageUsdMicros")
        .and_then(Value::as_f64)
        .map(|usd| ContextCost {
            usd: usd / 1_000_000.,
            estimated: true,
            partial: false,
        });
    r.usage_groups = v
        .get("groups")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(512)
        .map(|g| ContextUsageGroup {
            model: g.get("model").and_then(Value::as_str).map(str::to_owned),
            effort: g
                .get("reasoningEffort")
                .and_then(Value::as_str)
                .map(str::to_owned),
            speed: g.get("speed").and_then(Value::as_str).map(str::to_owned),
            credits_micros: g.get("estimatedUsageCreditsMicros").and_then(Value::as_u64),
            tokens: tokens(g),
        })
        .collect();
}
