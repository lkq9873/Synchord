//! Context occupancy is distinct from cumulative usage and billing estimates.
use crate::{SessionId, TurnId};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionContextParams {
    pub session_id: SessionId,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContextTokens {
    /// Raw provider input; cache inclusion depends on provider.
    #[ts(type = "number | null")]
    pub input: Option<u64>,
    /// Counted-once prompt, if the provider reports it.
    #[ts(type = "number | null")]
    pub prompt: Option<u64>,
    #[ts(type = "number | null")]
    pub cached_input: Option<u64>,
    #[ts(type = "number | null")]
    pub cache_read: Option<u64>,
    #[ts(type = "number | null")]
    pub cache_write: Option<u64>,
    #[ts(type = "number | null")]
    pub output: Option<u64>,
    #[ts(type = "number | null")]
    pub reasoning: Option<u64>,
    #[ts(type = "number | null")]
    pub total: Option<u64>,
    #[ts(type = "number | null")]
    pub duration_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContextCategory {
    /// Stable key, independent of the display label.
    pub id: String,
    pub label: String,
    /// None is unreported, never zero.
    #[ts(type = "number | null")]
    pub tokens: Option<u64>,
    /// used, free, buffer or deferred; only used contributes to occupancy.
    pub kind: String,
    pub estimated: bool,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContextDetail {
    /// memory_file, mcp_tool, deferred_tool, agent, or message category.
    pub kind: String,
    pub name: String,
    #[ts(type = "number | null")]
    pub tokens: Option<u64>,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContextCost {
    /// Provider estimate; not proof of API billing.
    pub usd: f64,
    pub partial: bool,
    pub estimated: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsageGroup {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub speed: Option<String>,
    /// Estimated credits, not currency.
    #[ts(type = "number | null")]
    pub credits_micros: Option<u64>,
    pub tokens: ContextTokens,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContextChildUsage {
    /// Native child identity; not added to parent cumulative usage.
    pub id: String,
    pub tokens: ContextTokens,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContextCompaction {
    pub id: Option<String>,
    /// accepted, running, completed, noop, failed, cancelled or unknown.
    pub state: String,
    pub trigger: Option<String>,
    #[ts(type = "number | null")]
    pub before_tokens: Option<u64>,
    #[ts(type = "number | null")]
    pub after_tokens: Option<u64>,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionContextReading {
    pub session_id: SessionId,
    /// Time of the most recent changed observation.
    #[ts(type = "number | null")]
    pub observed_at_unix_ms: Option<u64>,
    /// True for persisted readings without a live observation.
    pub stale: bool,
    pub unavailable_reason: Option<String>,
    /// Current occupancy, not lifetime usage.
    #[ts(type = "number | null")]
    pub used_tokens: Option<u64>,
    #[ts(type = "number | null")]
    pub window_tokens: Option<u64>,
    #[ts(type = "number | null")]
    pub auto_compact_tokens: Option<u64>,
    pub auto_compact_percent: Option<f64>,
    pub auto_compact_enabled: Option<bool>,
    pub pressure: Option<String>,
    pub categories: Vec<ContextCategory>,
    pub details: Vec<ContextDetail>,
    pub last_usage: Option<ContextTokens>,
    pub total_usage: Option<ContextTokens>,
    pub cost: Option<ContextCost>,
    #[ts(type = "number | null")]
    pub credits_micros: Option<u64>,
    pub usage_groups: Vec<ContextUsageGroup>,
    pub children: Vec<ContextChildUsage>,
    #[ts(type = "number | null")]
    pub message_count: Option<u64>,
    #[ts(type = "number | null")]
    pub tool_call_count: Option<u64>,
    #[ts(type = "number | null")]
    pub compaction_count: Option<u64>,
    pub compaction: Option<ContextCompaction>,
    pub compact_supported: bool,
    pub compact_refusal: Option<String>,
    /// Limitations of individual measurements, including the estimation method.
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CompactSessionResponse {
    pub session_id: SessionId,
    /// Admission only: accepted or noop. Completion arrives in contextChanged.
    pub state: String,
    /// Present when the native compact command runs through its prompt transport.
    pub turn_id: Option<TurnId>,
    pub reason: Option<String>,
}
