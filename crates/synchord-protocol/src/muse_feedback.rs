//! Muse Code's `/feedback` (`session.museFeedback.*`): two steps, as
//! Antigravity's is. The preview shows everything Synchord will send,
//! whole; the submit sends it only when `confirmed` is true. What Muse
//! Code then packs itself -- the session record and any files, under its
//! own redaction -- cannot be shown before the fact, and the preview
//! says so.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::SessionId;

/// The four report classes Muse Code's `feedback/submit` names.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum MuseFeedbackClassification {
    Bug,
    BadResult,
    GoodResult,
    Other,
}

/// What the person filled in: a class, the report in their own words, and
/// whether files and the session record may ride with it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MuseFeedbackParams {
    pub session_id: SessionId,
    pub classification: MuseFeedbackClassification,
    pub note: String,
    pub with_files: bool,
    pub attach_session_record: bool,
}

/// Everything Synchord will send, shown before anyone confirms: the
/// exact parameters, the note whole (never shortened), and what Muse
/// Code itself will add that no preview can show.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MuseFeedbackPreview {
    pub session_id: SessionId,
    pub classification: MuseFeedbackClassification,
    /// The report whole, exactly as it will be sent.
    pub note: String,
    pub with_files: bool,
    pub attach_session_record: bool,
    /// The `feedback/submit` parameters as one JSON document.
    pub payload: String,
    pub explanation: String,
}

/// Send the previewed report. Refused unless `confirmed` is true.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SubmitMuseFeedbackParams {
    pub session_id: SessionId,
    pub classification: MuseFeedbackClassification,
    pub note: String,
    pub with_files: bool,
    pub attach_session_record: bool,
    pub confirmed: bool,
}

/// Muse Code's receipt for one confirmed submit.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MuseFeedbackResult {
    pub session_id: SessionId,
    /// How the submit resolved, in Muse Code's own word (`uploaded`,
    /// `recorded`, `noCredential`, ...). An open vocabulary: a newer
    /// Muse may name one this page does not know.
    pub outcome: String,
    /// The bundle Muse Code wrote on this computer first.
    pub bundle_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub upload_id: Option<String>,
    pub session_record_attached: bool,
    pub session_record_truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message: Option<String>,
}
