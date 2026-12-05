use super::*;
use synchord_protocol::{ContextCategory, ContextDetail, SessionContextReading};
impl ClaudeSession {
    pub(super) async fn context_compact_started(&self, turn: &TurnId) {
        self.event_journal
            .context()
            .update(&self.desktop, &self.snapshot().await, |r| {
                r.compaction = Some(synchord_protocol::ContextCompaction {
                    id: Some(turn.to_string()),
                    state: "running".into(),
                    trigger: Some("manual".into()),
                    ..Default::default()
                });
            })
            .await;
    }
    pub(super) async fn context_turn_settled(
        &self,
        turn: &TurnId,
        status: &TurnStatus,
        reason: &str,
    ) {
        if self
            .event_journal
            .context()
            .reading()
            .await
            .compaction
            .as_ref()
            .is_some_and(|c| c.id.as_deref() == Some(turn.as_str()))
        {
            self.event_journal
                .context()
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
    pub(crate) async fn read_context(&self) -> Result<SessionContextReading, String> {
        let reply = self
            .call_control(json!({"subtype":"get_context_usage"}))
            .await?;
        Ok(self.observe_context(&reply).await)
    }
    pub(super) async fn observe_context(&self, reply: &Value) -> SessionContextReading {
        self.event_journal
            .context()
            .update(&self.desktop, &self.snapshot().await, |r| parse(r, reply))
            .await
    }
    pub(super) async fn observe_compaction(&self, value: &Value) {
        let snapshot = self.snapshot().await;
        self.event_journal
            .context()
            .compacted(snapshot.seq, None)
            .await;
        self.event_journal
            .context()
            .update(&self.desktop, &snapshot, |r| {
                r.compaction = Some(synchord_protocol::ContextCompaction {
                    id: snapshot.turns.last().map(|t| t.turn_id.to_string()),
                    state: "completed".into(),
                    trigger: value
                        .pointer("/compact_metadata/trigger")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    before_tokens: value
                        .pointer("/compact_metadata/pre_tokens")
                        .and_then(Value::as_u64),
                    after_tokens: first_u64(
                        value,
                        &[
                            "/compact_metadata/postTokens",
                            "/compact_metadata/post_tokens",
                        ],
                    ),
                    ..Default::default()
                });
            })
            .await;
    }
}
fn parse(r: &mut SessionContextReading, v: &Value) {
    r.used_tokens = first_u64(
        v,
        &[
            "/totalTokens",
            "/total_tokens",
            "/context_usage/total_tokens",
        ],
    );
    r.window_tokens =
        first_u64(v, &["/maxTokens", "/max_tokens", "/context_window"]).filter(|n| *n > 0);
    r.auto_compact_tokens = v.get("autoCompactThreshold").and_then(Value::as_u64);
    r.auto_compact_enabled = v.get("isAutoCompactEnabled").and_then(Value::as_bool);
    r.categories = v
        .get("categories")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let name = c.get("name")?.as_str()?;
            Some(ContextCategory {
                id: name.to_lowercase().replace(' ', "_"),
                label: name.into(),
                tokens: c.get("tokens").and_then(Value::as_u64),
                kind: c
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("used")
                    .into(),
                estimated: false,
                detail: None,
            })
        })
        .collect();
    r.details.clear();
    for (key, kind) in [
        ("memoryFiles", "memory_file"),
        ("mcpTools", "mcp_tool"),
        ("deferredTools", "deferred_tool"),
        ("agents", "agent"),
    ] {
        for row in v
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(512)
        {
            let name = row
                .get("name")
                .or_else(|| row.get("path"))
                .or_else(|| row.get("toolName"))
                .and_then(Value::as_str)
                .or_else(|| row.as_str());
            if let Some(name) = name {
                r.details.push(ContextDetail {
                    kind: kind.into(),
                    name: name.into(),
                    tokens: row.get("tokens").and_then(Value::as_u64),
                    detail: row
                        .get("serverName")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                });
            }
        }
    }
    if let Some(breakdown) = v.get("messageBreakdown").and_then(Value::as_object) {
        for (name, n) in breakdown {
            if let Some(tokens) = n.as_u64() {
                r.details.push(ContextDetail {
                    kind: "messages".into(),
                    name: name.clone(),
                    tokens: Some(tokens),
                    detail: None,
                });
            }
        }
    }
}
