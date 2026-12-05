use super::*;
use synchord_protocol::{ContextCategory, SessionContextReading};
impl AcpSession {
    pub(crate) async fn read_context(&self) -> Result<SessionContextReading, String> {
        if self.agent.id != AgentKind::Grok {
            return Err("This ACP Agent has no context read method.".into());
        }
        let reply = self
            .acp
            .call(
                "_x.ai/session/info",
                json!({"sessionId":self.acp_session_id.as_ref()}),
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(self.observe_context(&reply).await)
    }
    pub(super) async fn observe_context(&self, reply: &Value) -> SessionContextReading {
        self.event_journal
            .context()
            .update(&self.desktop, &self.snapshot().await, |r| parse(r, reply))
            .await
    }
}
fn parse(r: &mut SessionContextReading, v: &Value) {
    let info = v.get("result").unwrap_or(v);
    let c = &info["context"];
    r.used_tokens = c.get("used").and_then(Value::as_u64);
    r.window_tokens = c.get("total").and_then(Value::as_u64).filter(|n| *n > 0);
    r.auto_compact_percent = c.get("autoCompactThresholdPercent").and_then(Value::as_f64);
    r.message_count = c.get("messageCount").and_then(Value::as_u64);
    r.tool_call_count = c.get("toolCallCount").and_then(Value::as_u64);
    r.compaction_count = c.get("compactionCount").and_then(Value::as_u64);
    r.categories = c
        .get("usageCategories")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let label = c.get("label")?.as_str()?;
            Some(ContextCategory {
                id: c
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or(label)
                    .to_owned(),
                label: label.into(),
                tokens: c.get("tokens").and_then(Value::as_u64),
                kind: "used".into(),
                estimated: false,
                detail: c.get("detail").and_then(Value::as_str).map(str::to_owned),
            })
        })
        .collect();
}
