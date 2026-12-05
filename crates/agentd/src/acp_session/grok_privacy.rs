//! Grok Build's `/privacy`: whether xAI may keep and train on the person's
//! coding data -- "Coding data, retention, and training" in its settings,
//! opted out by default. An xAI account setting, not Grok's config: its pager
//! reads it from `x.ai/auth/info` (`codingDataRetentionOptOut`, reported
//! opted out when no one is signed in) and writes it with
//! `x.ai/privacy/setCodingDataRetention {codingDataRetentionOptOut}`, which
//! Grok sends to xAI and answers with the value kept (1.0.46 source). A team
//! with zero data retention, or one whose admin decides it, is refused by
//! xAI, whose words come back as the error. Only that one value is taken from
//! the account's information.

use std::time::Duration;

use serde_json::{Value, json};
use synchord_protocol::SessionPrivacy;
use tokio::time::timeout;

use super::AcpSession;

const PRIVACY_CALL_WAIT: Duration = Duration::from_secs(20);

fn opted_out(answer: &Value) -> Option<bool> {
    answer
        .get("result")
        .unwrap_or(answer)
        .get("codingDataRetentionOptOut")
        .and_then(Value::as_bool)
}

impl AcpSession {
    async fn grok_privacy_call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(PRIVACY_CALL_WAIT, self.acp.call(method, params))
            .await
            .map_err(|_| "Grok Build did not answer in time.".to_owned())?
            .map_err(|error| error.to_string())
    }

    /// The account's choice as Grok knows it.
    pub(crate) async fn grok_privacy(&self) -> Result<SessionPrivacy, String> {
        let info = self
            .grok_privacy_call("_x.ai/auth/info", json!({}))
            .await
            .map_err(|error| format!("Grok Build could not say: {error}"))?;
        Ok(privacy_from_info(&info))
    }

    /// Change the account's choice through Grok, as its settings do.
    pub(crate) async fn grok_set_privacy(&self, opted_in: bool) -> Result<SessionPrivacy, String> {
        let answer = self
            .grok_privacy_call(
                "_x.ai/privacy/setCodingDataRetention",
                json!({"codingDataRetentionOptOut": !opted_in}),
            )
            .await
            .map_err(|error| format!("xAI did not change it: {error}"))?;
        privacy_from_change(&answer)
    }
}

/// The account's choice in an `_x.ai/auth/info` answer.
pub(crate) fn privacy_from_info(info: &Value) -> SessionPrivacy {
    let info = info.get("result").unwrap_or(info);
    // An account has an address, which is only looked at, not kept; an
    // API key or no sign-in has no account setting to show.
    let signed_in = info
        .get("email")
        .and_then(Value::as_str)
        .is_some_and(|email| !email.is_empty());
    SessionPrivacy {
        signed_in,
        coding_data_opted_in: signed_in && opted_out(info) == Some(false),
    }
}

/// What xAI kept, from `_x.ai/privacy/setCodingDataRetention`'s answer.
pub(crate) fn privacy_from_change(answer: &Value) -> Result<SessionPrivacy, String> {
    match opted_out(answer) {
        Some(out) => Ok(SessionPrivacy {
            signed_in: true,
            coding_data_opted_in: !out,
        }),
        None => Err("Grok Build did not say what xAI kept.".to_owned()),
    }
}
