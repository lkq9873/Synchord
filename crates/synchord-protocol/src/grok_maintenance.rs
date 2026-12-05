//! Grok Build's doctor, disk and Claude import (`session.grokMaintenance.*`,
//! `session.grokImport.*`). A fix, a cleanup and the import write nothing
//! until the person confirms. These types carry summaries, not permission
//! bodies, environment values or MCP headers.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::SessionId;

/// Read Grok Build's doctor findings, a configuration summary and disk use
/// for one open conversation. Nothing is fixed or deleted.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokMaintenanceParams {
    pub session_id: SessionId,
}

/// One `grok doctor` finding, shortened for the page.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokDoctorFinding {
    pub id: String,
    /// `issue` or `recommendation`, as doctor reported it.
    pub disposition: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub remediation: Option<GrokFindingRemediation>,
    /// True when this doctor run's `automaticRemediation` is present.
    /// A fix is offered only then.
    pub automatic: bool,
}

/// The text doctor offers for a finding. Not a command Synchord runs on
/// its own; an automatic fix goes through `session.grokMaintenance.apply`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokFindingRemediation {
    pub fix: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub config_path: Option<String>,
}

/// One compatibility cell from `grok inspect`, without the rest of that report.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokCompatCell {
    pub vendor: String,
    pub surface: String,
    pub enabled: bool,
    pub source: String,
}

/// What `grok inspect --json` says that this page is willing to show.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokInspectSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub grok_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_trusted: Option<bool>,
    /// Layer paths or names. Not the files' contents.
    pub config_layers: Vec<String>,
    pub compat: Vec<GrokCompatCell>,
    pub hook_count: u32,
    pub skill_count: u32,
    pub mcp_count: u32,
    pub plugin_count: u32,
    pub agent_count: u32,
    /// Conflict names, when inspect reports any. Not their values.
    pub conflicts: Vec<String>,
}

/// One directory `grok du` counted under the Grok home.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokDiskDir {
    pub name: String,
    pub bytes: u64,
}

/// Disk use from `grok du --json`, without its path lists.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokDiskSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub grok_home: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub total_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub volume_available_bytes: Option<u64>,
    pub top_level: Vec<GrokDiskDir>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unclassified_reason: Option<String>,
    pub worktree_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub registry: Option<String>,
}

/// The read-only page: doctor, inspect, disk, and the cleanup offer.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokMaintenance {
    pub findings: Vec<GrokDoctorFinding>,
    pub inspect: GrokInspectSummary,
    pub disk: GrokDiskSummary,
    /// Output of `grok worktree gc --max-age 7d --dry-run`.
    pub cleanup_offer: String,
    pub note: String,
}

/// A change that runs only when `confirmed` is true.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum GrokMaintenanceAction {
    /// `grok doctor fix <id> --yes`, and only for a finding whose fresh
    /// doctor read has an automatic remediation.
    DoctorFix,
    /// `grok du --clean --yes`.
    DuClean,
    /// `grok du --clean-orphaned --yes`.
    DuCleanOrphaned,
    /// `grok worktree gc --max-age 7d`, without `--force`.
    WorktreeGc,
}

/// Run one confirmed maintenance action, then read the page again.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApplyGrokMaintenanceParams {
    pub session_id: SessionId,
    pub action: GrokMaintenanceAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub id: Option<String>,
    pub confirmed: bool,
}

/// What the confirmed action printed, and the page afterwards.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokMaintenanceApply {
    pub action: GrokMaintenanceAction,
    pub output: String,
    pub maintenance: GrokMaintenance,
}

/// Preview what a Claude import would copy. Nothing is written.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokImportParams {
    pub session_id: SessionId,
}

/// One thing the preview is willing to name.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokImportItem {
    /// `env`, `permission`, `mcp`, `hook`, `rule` or `skill`.
    pub kind: String,
    pub name: String,
}

/// The list shown before anyone confirms the copy.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokImportPreview {
    pub empty: bool,
    pub message: String,
    pub items: Vec<GrokImportItem>,
    pub warnings: Vec<String>,
    pub note: String,
}

/// Copy the preview into the user config. Refused unless `confirmed` is true.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunGrokImportParams {
    pub session_id: SessionId,
    pub confirmed: bool,
}

/// What the confirmed copy changed. Values that were copied are not returned.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokImportRun {
    pub wrote_config: bool,
    pub wrote_hooks: bool,
    pub message: String,
    pub skipped: Vec<String>,
}
