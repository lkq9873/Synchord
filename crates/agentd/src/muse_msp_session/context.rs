use super::*;
use synchord_protocol::{
    CompactSessionResponse, ContextChildUsage, ContextCompaction, ContextCost, ContextTokens,
    SessionContextReading,
};
impl MuseMspSession {
    pub(crate) async fn read_context(&self) -> Result<SessionContextReading, String> {
        let v = self
            .msp
            .call(
                "session/read",
                json!({"sessionId":self.msp_session_id.as_ref(),"excludeItems":false}),
            )
            .await
            .map_err(|e| e.to_string())?;
        if v.pointer("/session/sessionId").and_then(Value::as_str)
            != Some(self.msp_session_id.as_ref())
        {
            return Err("Muse Code returned context for a different conversation.".into());
        }
        // Inline history has no context/cumulative members. Read a bounded tail
        // of native view events without subscribing, attaching or starting a turn.
        let mut pages = Vec::new();
        if v.pointer("/history/snapshot/state").is_none() {
            let mut cursor: Option<String> = None;
            for _ in 0..4 {
                let mut params = json!({"sessionId":self.msp_session_id.as_ref(),"direction":"backward","limit":256});
                if let Some(c) = &cursor {
                    params["cursor"] = Value::String(c.clone());
                }
                let page = self
                    .msp
                    .call("view/page", params)
                    .await
                    .map_err(|e| e.to_string())?;
                let events = page
                    .get("events")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let done = events.iter().any(|e| {
                    e.get("method").and_then(Value::as_str) == Some("session/contextUsage")
                }) && events
                    .iter()
                    .any(|e| e.get("method").and_then(Value::as_str) == Some("session/tokenUsage"));
                pages.push(events);
                let next = page
                    .get("nextCursor")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if done || next.is_none() || next == cursor {
                    break;
                }
                cursor = next;
            }
        }
        Ok(self
            .event_journal
            .context()
            .update(&self.desktop, &self.snapshot().await, |r| {
                if let Some(state) = v.pointer("/history/snapshot/state") {
                    if let Some(c) = state.get("contextUsage").filter(|v| v.is_object()) {
                        parse_context(r, c);
                    }
                    if let Some(t) = state.get("tokenUsage").filter(|v| v.is_object()) {
                        parse_cumulative(r, t);
                    }
                }
                for page in pages.iter().rev() {
                    for event in page {
                        let params = &event["params"];
                        match event.get("method").and_then(Value::as_str) {
                            Some("session/contextUsage") => parse_context(r, params),
                            Some("session/tokenUsage") => parse_call(r, params),
                            Some("item/completed" | "item/updated") => {
                                parse_item(r, &params["item"])
                            }
                            _ => {}
                        }
                    }
                }
                let items = v
                    .pointer("/history/items")
                    .or_else(|| v.pointer("/history/snapshot/state/items"));
                for item in items.and_then(Value::as_array).into_iter().flatten() {
                    parse_item(r, item);
                }
            })
            .await)
    }
    pub(super) async fn observe_context(&self, method: &str, v: &Value) {
        if !matches!(
            method,
            "session/contextUsage"
                | "session/tokenUsage"
                | "item/started"
                | "item/updated"
                | "item/completed"
        ) {
            return;
        }
        if method.starts_with("item/")
            && !matches!(
                v.pointer("/item/kind").and_then(Value::as_str),
                Some("compaction" | "subagent")
            )
        {
            return;
        }
        let snapshot = self.snapshot().await;
        if v.pointer("/item/kind").and_then(Value::as_str) == Some("compaction")
            && v.pointer("/item/outcome").and_then(Value::as_str) == Some("compacted")
        {
            let old = self.event_journal.context().reading().await;
            let id = v.pointer("/item/itemId").and_then(Value::as_str);
            if old
                .compaction
                .as_ref()
                .is_none_or(|c| c.id.as_deref() != id || c.state != "completed")
            {
                self.event_journal
                    .context()
                    .compacted(snapshot.seq, None)
                    .await;
            }
        }
        self.event_journal
            .context()
            .update(&self.desktop, &snapshot, |r| match method {
                "session/contextUsage" => parse_context(r, v),
                "session/tokenUsage" => parse_call(r, v),
                _ => parse_item(r, &v["item"]),
            })
            .await;
    }
    pub(crate) async fn compact_context(&self) -> Result<CompactSessionResponse, String> {
        // Native admission rejects active turns and missing runs without invoking a prompt.
        let previous = self.event_journal.context().reading().await.compaction;
        let command = command_id();
        let v = self
            .msp
            .call(
                "session/compact",
                json!({"commandId":command,"sessionId":self.msp_session_id.as_ref()}),
            )
            .await
            .map_err(|e| e.to_string())?;
        let status = v
            .get("status")
            .and_then(Value::as_str)
            .ok_or("Muse Code omitted compaction admission status")?;
        if !matches!(status, "accepted" | "noop") {
            return Err(format!(
                "Muse Code returned unknown compaction status: {status}"
            ));
        }
        let snapshot = self.snapshot().await;
        let reason = v.get("reason").and_then(Value::as_str).map(str::to_owned);
        self.event_journal
            .context()
            .update(&self.desktop, &snapshot, |r| {
                // Completion can precede the ack; do not replace a terminal fact with admission.
                if r.compaction == previous {
                    r.compaction = Some(ContextCompaction {
                        id: Some(command),
                        state: status.into(),
                        reason: reason.clone(),
                        trigger: Some("manual".into()),
                        ..Default::default()
                    });
                }
            })
            .await;
        Ok(CompactSessionResponse {
            session_id: snapshot.session_id,
            state: status.into(),
            turn_id: None,
            reason,
        })
    }
}
fn parse_call(r: &mut SessionContextReading, v: &Value) {
    parse_cumulative(r, &v["cumulative"]);
    let mut t = tokens(&v["usage"]);
    t.prompt = v.get("promptTokens").and_then(Value::as_u64);
    t.total = v.get("totalTokens").and_then(Value::as_u64);
    t.duration_ms = v.get("durationMs").and_then(Value::as_u64);
    r.last_usage = Some(t);
}
fn tokens(v: &Value) -> ContextTokens {
    ContextTokens {
        input: v.get("inputTokens").and_then(Value::as_u64),
        cached_input: v.get("cachedTokens").and_then(Value::as_u64),
        cache_read: v.get("cacheReadTokens").and_then(Value::as_u64),
        cache_write: v.get("cacheWriteTokens").and_then(Value::as_u64),
        output: v.get("outputTokens").and_then(Value::as_u64),
        reasoning: v.get("reasoningTokens").and_then(Value::as_u64),
        ..Default::default()
    }
}
fn parse_context(r: &mut SessionContextReading, v: &Value) {
    r.used_tokens = v.get("usedTokens").and_then(Value::as_u64);
    r.window_tokens = v
        .get("windowTokens")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0);
    r.pressure = v.get("pressure").and_then(Value::as_str).map(str::to_owned);
}
fn parse_cumulative(r: &mut SessionContextReading, v: &Value) {
    if !v.is_object() {
        return;
    }
    r.total_usage = Some(ContextTokens {
        prompt: v.get("promptTokens").and_then(Value::as_u64),
        total: v.get("totalTokens").and_then(Value::as_u64),
        ..tokens(v)
    });
    r.cost = v
        .pointer("/cost/usd")
        .and_then(Value::as_f64)
        .map(|usd| ContextCost {
            usd,
            partial: v
                .pointer("/cost/partial")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            estimated: true,
        });
}
fn parse_item(r: &mut SessionContextReading, item: &Value) {
    match item.get("kind").and_then(Value::as_str) {
        Some("compaction") => {
            let outcome = item.get("outcome").and_then(Value::as_str);
            let reason = item.get("reason").and_then(Value::as_str);
            let state = match outcome {
                Some("compacted") => "completed",
                Some("noop") => "noop",
                Some("failed") => "failed",
                Some("cancelled") => "cancelled",
                // The host marks an attempt whose serve segment ended
                // without a clean close `crash_inferred`; that attempt can
                // never finish, so on (re)read it settles as cancelled --
                // the same terminal a mid-way stop reaches -- instead of
                // reporting `running` until the next compaction succeeds.
                _ if reason == Some("crash_inferred") => "cancelled",
                _ => "running",
            };
            r.compaction = Some(ContextCompaction {
                id: item
                    .get("itemId")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                state: state.into(),
                trigger: item
                    .get("trigger")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                before_tokens: item.get("tokensBefore").and_then(Value::as_u64),
                after_tokens: item.get("tokensAfter").and_then(Value::as_u64),
                reason: reason.map(str::to_owned),
            });
        }
        Some("subagent") => {
            if let (Some(id), Some(usage)) = (
                item.get("subagentId").and_then(Value::as_str),
                item.get("usage").filter(|v| v.is_object()),
            ) {
                r.children.retain(|c| c.id != id);
                if r.children.len() < 512 {
                    r.children.push(ContextChildUsage {
                        id: id.into(),
                        tokens: tokens(usage),
                    });
                    r.children.sort_by(|a, b| a.id.cmp(&b.id));
                }
            }
        }
        _ => {}
    }
}
