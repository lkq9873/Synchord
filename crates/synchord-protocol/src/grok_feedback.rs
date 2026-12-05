//! Grok Build's `/feedback` (`session.grokFeedback.*`): two steps, as Muse
//! Code's is. The preview shows everything Synchord will send, whole; the
//! submit sends it only when `confirmed` is true. What Grok Build adds to
//! the report itself is named in the preview, not shown as bytes.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::SessionId;

/// The report in the person's own words.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokFeedbackParams {
    pub session_id: SessionId,
    pub text: String,
}

/// Everything Synchord will send, shown before anyone confirms.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokFeedbackPreview {
    pub session_id: SessionId,
    /// The report whole, exactly as it will be sent.
    pub text: String,
    /// The parameters of Grok Build's feedback call as one JSON document.
    pub payload: String,
    pub explanation: String,
}

/// Send the previewed report. Refused unless `confirmed` is true.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SubmitGrokFeedbackParams {
    pub session_id: SessionId,
    pub text: String,
    pub confirmed: bool,
}

/// Grok Build's receipt for one confirmed submit.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokFeedbackResult {
    pub session_id: SessionId,
    /// How the send resolved, in Grok Build's own word: `submitted` (sent
    /// to xAI) or `local_only` (kept on this computer, not sent). An open
    /// vocabulary: a newer Grok may name one this page does not know.
    pub outcome: String,
}
