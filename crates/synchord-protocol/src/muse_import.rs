//! Bringing another Agent's configuration into Muse Code
//! (`session.museImport.*`): a preview of every item, then a confirmed
//! copy. Muse Code has no import of its own; what it reads from the
//! other Agents' homes it reads live. This writes only Muse Code's own
//! files, only what the preview named, and skips what is already there.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::SessionId;

/// Whose configuration is brought in.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum MuseImportSource {
    ClaudeCode,
    Codex,
}

/// Preview what an import would copy. Nothing is written.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MuseImportParams {
    pub session_id: SessionId,
    pub source: MuseImportSource,
}

/// One thing the preview is willing to name.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MuseImportItem {
    /// `mcp`, `instructions` or `skipped`.
    pub kind: String,
    pub name: String,
}

/// The list shown before anyone confirms the copy: every item, or how
/// many of them were left unlisted.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MuseImportPreview {
    pub empty: bool,
    pub message: String,
    pub items: Vec<MuseImportItem>,
    /// Items not listed because the list is long; counted, never hidden.
    pub items_omitted: u32,
    pub warnings: Vec<String>,
    pub note: String,
}

/// Copy the preview into Muse Code's own files. Refused unless
/// `confirmed` is true.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunMuseImportParams {
    pub session_id: SessionId,
    pub source: MuseImportSource,
    pub confirmed: bool,
}

/// What the confirmed copy changed. Values that were copied are not
/// returned.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MuseImportRun {
    pub wrote_settings: bool,
    pub wrote_agents: bool,
    pub message: String,
    pub skipped: Vec<String>,
}
