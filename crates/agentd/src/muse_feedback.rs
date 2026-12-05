//! Muse Code's `/feedback`, in two steps as Antigravity's is
//! (`session.museFeedback.preview`, then `session.museFeedback.submit`):
//! the person fills in a class and their reason and chooses what may
//! ride with it; the preview shows everything Synchord will send, whole
//! and unshortened; only a confirmed submit calls Muse's
//! `feedback/submit`.
//!
//! The parameter shape is Muse Code 1.4.24's exported schema
//! (`FeedbackSubmitParams`): the call itself is the explicit confirm, a
//! bug needs its note, and the session record may ride only with a bug
//! or a bad result. What Muse then packs -- the record and any files,
//! under its own redaction, written as a bundle on this computer first
//! -- is Muse's, and no preview can show its bytes; the preview says
//! exactly that instead of pretending otherwise (the round-8 F5 lesson:
//! a shortened preview of a whole send). Nothing here is ever sent to
//! Meta without the second step.

use std::sync::Arc;

use serde_json::{Value, json};
use synchord_protocol::{
    MuseFeedbackClassification, MuseFeedbackParams, MuseFeedbackPreview, MuseFeedbackResult,
    RpcClient, RpcRequest, SubmitMuseFeedbackParams,
};

use crate::ServerState;
use crate::session::SessionHandle;

const CONFIRM: &str = "Confirm this before Muse Code sends the feedback.";
const UNAVAILABLE: &str = "This version of Muse Code does not provide feedback.";
const EXPLANATION: &str = "This is everything Synchord will send, shown whole. Muse Code then packs the session record and any files you allowed itself, with its own redaction, writes that bundle on this computer first, and uploads it to Meta. Synchord cannot show the bundle's bytes before you confirm; nothing rides that you did not choose above.";

type Error = (i32, String);

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    match dispatch(state, &request.method, request.params).await {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err((code, message)) => client.respond_error(request.id, code, message).await?,
    }
    Ok(true)
}

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_json::from_value(value).map_err(|error| (-32602, format!("invalid params: {error}")))
}

async fn dispatch(state: &ServerState, method: &str, params: Value) -> Result<Value, Error> {
    if method == "session.museFeedback.preview" {
        let params: MuseFeedbackParams = parse(params)?;
        let (session, handle) = live(state, &params.session_id).await?;
        if !handle.feedback_available() {
            return Err((-32000, UNAVAILABLE.to_owned()));
        }
        validate(&params)?;
        let payload = wire_params(&session, &params);
        return value(MuseFeedbackPreview {
            session_id: params.session_id,
            classification: params.classification,
            note: params.note,
            with_files: params.with_files,
            attach_session_record: params.attach_session_record,
            payload: serde_json::to_string_pretty(&payload)
                .map_err(|error| (-32603, error.to_string()))?,
            explanation: EXPLANATION.to_owned(),
        });
    }
    let params: SubmitMuseFeedbackParams = parse(params)?;
    if !params.confirmed {
        return Err((-32000, CONFIRM.to_owned()));
    }
    let filled = MuseFeedbackParams {
        session_id: params.session_id.clone(),
        classification: params.classification,
        note: params.note,
        with_files: params.with_files,
        attach_session_record: params.attach_session_record,
    };
    let (session, handle) = live(state, &params.session_id).await?;
    if !handle.feedback_available() {
        return Err((-32000, UNAVAILABLE.to_owned()));
    }
    validate(&filled)?;
    let sent = handle
        .submit_feedback(&wire_params(&session, &filled))
        .await
        .map_err(|reason| (-32000, reason))?;
    value(MuseFeedbackResult {
        session_id: params.session_id,
        outcome: sent
            .get("outcome")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        bundle_path: sent
            .get("bundlePath")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        upload_id: sent
            .get("uploadId")
            .and_then(Value::as_str)
            .map(str::to_owned),
        session_record_attached: sent
            .get("sessionRecordAttached")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        session_record_truncated: sent
            .get("sessionRecordTruncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        message: sent
            .get("cause")
            .and_then(Value::as_str)
            .or_else(|| sent.get("sessionNote").and_then(Value::as_str))
            .or_else(|| sent.get("localTracingNote").and_then(Value::as_str))
            .map(str::to_owned),
    })
}

fn value<T: serde::Serialize>(result: T) -> Result<Value, Error> {
    serde_json::to_value(result).map_err(|error| (-32603, error.to_string()))
}

async fn live(
    state: &ServerState,
    session: &synchord_protocol::SessionId,
) -> Result<(String, crate::muse_msp_session::MuseMspSession), Error> {
    match state.sessions.lock().await.get(session) {
        Some(SessionHandle::MuseMsp(handle)) => {
            Ok((handle.native_session_id().to_owned(), handle.clone()))
        }
        Some(_) => Err((
            -32602,
            "Feedback here belongs to a Muse Code conversation.".to_owned(),
        )),
        None => Err((
            -32001,
            "Live conversation not found; open it first.".to_owned(),
        )),
    }
}

/// Muse's own rules for the call, checked before anything is shown or
/// sent (its schema, `FeedbackSubmitParams` on 1.4.24).
fn validate(params: &MuseFeedbackParams) -> Result<(), Error> {
    if params.classification == MuseFeedbackClassification::Bug && params.note.trim().is_empty() {
        return Err((
            -32602,
            "Say what went wrong: a bug report needs its note.".to_owned(),
        ));
    }
    if params.attach_session_record
        && !matches!(
            params.classification,
            MuseFeedbackClassification::Bug | MuseFeedbackClassification::BadResult
        )
    {
        return Err((
            -32602,
            "The session record rides only with a bug or a bad result.".to_owned(),
        ));
    }
    if params.attach_session_record && !params.with_files {
        return Err((
            -32602,
            "The session record rides only with the files consent.".to_owned(),
        ));
    }
    Ok(())
}

fn wire(classification: MuseFeedbackClassification) -> &'static str {
    match classification {
        MuseFeedbackClassification::Bug => "bug",
        MuseFeedbackClassification::BadResult => "badResult",
        MuseFeedbackClassification::GoodResult => "goodResult",
        MuseFeedbackClassification::Other => "other",
    }
}

/// The one parameter document both steps use: the preview prints it and
/// the confirmed submit sends it, so what was shown is what goes.
fn wire_params(native_session: &str, params: &MuseFeedbackParams) -> Value {
    json!({
        "commandId": crate::muse_msp_session::command_id(),
        "sessionId": native_session,
        "classification": wire(params.classification),
        "note": params.note,
        "withFiles": params.with_files,
        "attachSessionRecord": params.attach_session_record,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::SessionId;

    fn filled(
        classification: MuseFeedbackClassification,
        note: &str,
        attach: bool,
    ) -> MuseFeedbackParams {
        MuseFeedbackParams {
            session_id: SessionId::new(),
            classification,
            note: note.to_owned(),
            with_files: true,
            attach_session_record: attach,
        }
    }

    #[test]
    fn muses_own_rules_are_checked_first() {
        assert!(validate(&filled(MuseFeedbackClassification::Bug, "", false)).is_err());
        assert!(validate(&filled(MuseFeedbackClassification::Bug, "broken", true)).is_ok());
        assert!(validate(&filled(MuseFeedbackClassification::BadResult, "", true)).is_ok());
        assert!(
            validate(&filled(
                MuseFeedbackClassification::GoodResult,
                "great",
                true
            ))
            .is_err()
        );
        assert!(validate(&filled(MuseFeedbackClassification::Other, "", false)).is_ok());
        // The record without the files consent is refused at the preview.
        let mut no_files = filled(MuseFeedbackClassification::Bug, "broken", true);
        no_files.with_files = false;
        assert!(validate(&no_files).is_err());
        // The preview's document is the submit's, note whole.
        let long = "x".repeat(6000);
        let params = filled(MuseFeedbackClassification::Bug, &long, true);
        let wire = wire_params("native-1", &params);
        assert_eq!(wire["note"].as_str().unwrap().len(), 6000);
        assert_eq!(wire["classification"], "bug");
        assert_eq!(wire["sessionId"], "native-1");
    }
}
