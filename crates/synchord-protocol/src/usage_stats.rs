//! Tokens over time, per Agent, as each one records them: the numbers behind
//! the usage page's totals and its day-by-day grid.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{AgentKind, AgentPath};

#[derive(Clone, Debug, Default, Deserialize, Serialize, TS)]
#[serde(default, rename_all = "camelCase")]
pub struct ReadUsageStatsParams {
    /// Minutes the reader's clock is ahead of UTC, so that a day is the
    /// reader's day.
    pub utc_offset_minutes: i32,
    /// Other home directories on this computer whose Agents' records count
    /// too -- the Windows user's, as the service sees it from WSL. Only the
    /// Agents' own record directories under them are read.
    #[ts(as = "Option<Vec<AgentPath>>", optional)]
    pub other_homes: Vec<AgentPath>,
    /// Only these Agents' numbers, when any are named: the page asks for each
    /// on its own and shows each as it comes. None named is every Agent.
    #[ts(as = "Option<Vec<AgentKind>>", optional)]
    pub agents: Vec<AgentKind>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadUsageStatsResponse {
    pub agents: Vec<AgentUsageStats>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UsageStatsResetMode {
    /// Forget retained usage and preserve the current counting period.
    ClearDeleted,
    /// Start a new counting period for the selected Agents.
    FromNow,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResetUsageStatsParams {
    pub mode: UsageStatsResetMode,
    /// Omit for all four record-based Agents.
    #[ts(optional)]
    pub agent: Option<AgentKind>,
    /// Include these homes when taking a baseline, as for usage.stats.
    #[serde(default)]
    #[ts(as = "Option<Vec<AgentPath>>", optional)]
    pub other_homes: Vec<AgentPath>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ResetUsageStatsResponse {
    pub agents: Vec<AgentKind>,
    pub mode: UsageStatsResetMode,
    #[ts(type = "number")]
    pub reset_at_unix_ms: i64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UsageLedgerInfo {
    /// Distinct conversations contributing retained tokens to this reading.
    #[ts(type = "number")]
    pub deleted_conversations: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub counting_from_unix_ms: Option<i64>,
    /// Explains a lost or unavailable ledger, including a possibly lost reset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub warning: Option<String>,
}

/// `usage.today` uses `ReadUsageStatsParams` and never queries an account or
/// starts an Agent. Counts cover local records, including `otherHomes`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadUsageTodayResponse {
    /// Today's `YYYY-MM-DD` in the requested fixed UTC offset.
    pub date: String,
    pub agents: Vec<AgentUsageToday>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentUsageToday {
    pub agent: AgentKind,
    pub source: UsageSource,
    pub counts: UsageCounts,
    /// No available reading is different from an observed zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unavailable: Option<UsageGap>,
    /// Records skipped across the source; today's reading may be too low.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub unreadable: Option<u64>,
    /// Explanations of omissions or extra unrecorded server calls, such as
    /// Antigravity Auto's safety checks outside recorded conversation logs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ledger: Option<UsageLedgerInfo>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentUsageStats {
    pub agent: AgentKind,
    pub source: UsageSource,
    /// Why there are no numbers, when there are none: not zero usage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unavailable: Option<UsageGap>,
    /// Each day with usage, oldest first.
    pub days: Vec<UsageDay>,
    /// Everything counted.
    pub totals: UsageCounts,
    /// By model, largest first, where the source names models.
    pub models: Vec<UsageByModel>,
    /// Where `models` come from when not where the totals do: Codex's account
    /// has no split by model, so its models are its session records on this
    /// computer, which leave out other devices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub models_from: Option<UsageSource>,
    /// Each hour with usage, oldest first, in the reader's time: the week's
    /// hours. Absent where the source counts days only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<UsageHour>>", optional)]
    pub hours: Vec<UsageHour>,
    /// Where `hours` come from when not where the totals do: Codex's account
    /// counts days, so its hours are its session records on this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub hours_from: Option<UsageSource>,
    /// Each day's counts by model, oldest first, from where `models` come:
    /// the models of a month or a week.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<UsageDayModel>>", optional)]
    pub day_models: Vec<UsageDayModel>,
    /// Conversations counted, where the source knows them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sessions: Option<u64>,
    /// Each day's conversations, oldest first, by their place among those
    /// `sessions` counts (from 0): how many conversations a month or a week
    /// had. Absent where the source does not know them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<UsageSessionDay>>", optional)]
    pub session_days: Vec<UsageSessionDay>,
    /// The longest one turn ran, in seconds, where the source says: Codex's
    /// account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub longest_turn_seconds: Option<u64>,
    /// Records that could not be read -- malformed lines, unreadable files or
    /// databases -- and so are not in the numbers, which are then too low.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub unreadable: Option<u64>,
    /// Explanations of omissions or extra unrecorded server calls, such as
    /// Antigravity Auto's safety checks outside recorded conversation logs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ledger: Option<UsageLedgerInfo>,
}

/// Where an Agent's numbers come from.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UsageSource {
    /// The vendor's account, as it reports it: every device that uses it.
    Account,
    /// The Agent's local session records, including retained usage when indicated.
    Records,
}

/// Why an Agent has no numbers.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UsageGap {
    /// The Agent is not installed where Synchord runs it.
    NotInstalled,
    /// The account did not report its usage: signed out, signed in with an
    /// API key, or the request failed.
    NotReported,
    /// No session records where Synchord runs the Agent: it has not been used
    /// here.
    NoRecords,
    /// Its records are there but could not be read.
    Unreadable,
}

/// Tokens as the Agent's own records count them. `tokens` is everything the
/// model took in and gave out: input, including what its cache supplied, and
/// output. The parts are there when the source reports them.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UsageCounts {
    #[ts(type = "number")]
    pub tokens: u64,
    /// All input, cached input included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub input: Option<u64>,
    /// The part of the input the cache supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub cached: Option<u64>,
    /// The part of the input written to the cache, where the source counts
    /// it apart (Claude Code, Antigravity).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub cache_writes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub output: Option<u64>,
    /// The part of the output that was thinking, where the source counts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub reasoning: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UsageDay {
    /// `YYYY-MM-DD`, in the reader's time.
    pub date: String,
    #[ts(type = "number")]
    pub tokens: u64,
}

/// A day's conversations, in the reader's time.
#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UsageSessionDay {
    /// `YYYY-MM-DD`.
    pub date: String,
    /// Each conversation with usage that day, by its place among the
    /// Agent's.
    pub sessions: Vec<u32>,
}

/// An hour of a day, in the reader's time.
#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UsageHour {
    /// `YYYY-MM-DD`.
    pub date: String,
    /// 0 to 23.
    pub hour: u8,
    #[ts(type = "number")]
    pub tokens: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UsageDayModel {
    /// `YYYY-MM-DD`, in the reader's time.
    pub date: String,
    pub model: String,
    pub counts: UsageCounts,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UsageByModel {
    pub model: String,
    pub counts: UsageCounts,
}
