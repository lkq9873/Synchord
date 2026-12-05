//! Whether an Agent's vendor may keep and train on the person's coding data:
//! Grok Build's `/privacy`, an xAI account setting.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::SessionId;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionPrivacyParams {
    pub session_id: SessionId,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionPrivacy {
    /// Signed in to an account the setting belongs to; with an API key or
    /// signed out there is none to read or change.
    pub signed_in: bool,
    /// The person lets the vendor keep and train on their coding data. Off
    /// when unknown, as the Agent itself treats it.
    pub coding_data_opted_in: bool,
}

/// The account's choice, written by the Agent; answered as `SessionPrivacy`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetSessionPrivacyParams {
    pub session_id: SessionId,
    pub coding_data_opted_in: bool,
}
