//! Grok Build's `/feedback`, in two steps as Muse Code's is
//! (`session.grokFeedback.preview`, then `session.grokFeedback.submit`):
//! the preview shows everything Synchord will send, whole; only a confirmed
//! submit calls Grok's own `_x.ai/feedback`.
//!
//! Grok Build 1.0.89 sends a report the moment it is given one: its
//! `/feedback <text>` prompt and its `_x.ai/feedback {session_id,
//! feedback_text}` call both send at once, with no confirmation of their
//! own (measured offline: the maintainer's notes, "/feedback").
//! What it adds to the report -- the conversation's id, model, version,
//! folder and context counts -- is named in the preview, not shown as
//! bytes. Nothing here is sent to xAI without the second step.

use std::{sync::Arc, time::Duration};

use serde_json::{Value, json};
use synchord_protocol::{
    AgentKind, GrokFeedbackParams, GrokFeedbackPreview, GrokFeedbackResult, RpcClient, RpcRequest,
    SessionId, SubmitGrokFeedbackParams,
};

use crate::{ServerState, acp_session::AcpSession, session::SessionHandle};

const CONFIRM: &str = "Confirm this before Grok Build sends the feedback.";
const EMPTY: &str = "Write the feedback first: Grok Build sends only a report with text.";
const UNANSWERED: &str = "Grok Build did not answer within 30 seconds, so the feedback may still have been sent. Do not send it again yet.";
const EXPLANATION: &str = "This is everything Synchord sends, shown whole. Grok Build adds this conversation's id, its model, Grok Build's version, this conversation's folder path and its context-window counts, keeps a copy in the conversation's feedback.jsonl on this computer, and sends the report to xAI. Synchord does not ask it to upload this conversation's trace or files.";
const LIMIT: Duration = Duration::from_secs(30);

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
    if method == "session.grokFeedback.preview" {
        let params: GrokFeedbackParams = parse(params)?;
        let handle = live(state, &params.session_id).await?;
        validate(&params.text)?;
        let payload = wire_params(handle.native_session_id(), &params.text);
        return value(GrokFeedbackPreview {
            session_id: params.session_id,
            text: params.text,
            payload: serde_json::to_string_pretty(&payload)
                .map_err(|error| (-32603, error.to_string()))?,
            explanation: EXPLANATION.to_owned(),
        });
    }
    let params: SubmitGrokFeedbackParams = parse(params)?;
    if !params.confirmed {
        return Err((-32000, CONFIRM.to_owned()));
    }
    let handle = live(state, &params.session_id).await?;
    validate(&params.text)?;
    let sent = tokio::time::timeout(
        LIMIT,
        handle.send_feedback(wire_params(handle.native_session_id(), &params.text)),
    )
    .await
    .map_err(|_| (-32000, UNANSWERED.to_owned()))?
    .map_err(|reason| (-32000, reason))?;
    value(receipt(params.session_id, &sent)?)
}

fn value<T: serde::Serialize>(result: T) -> Result<Value, Error> {
    serde_json::to_value(result).map_err(|error| (-32603, error.to_string()))
}

async fn live(state: &ServerState, session: &SessionId) -> Result<AcpSession, Error> {
    match state.sessions.lock().await.get(session) {
        Some(SessionHandle::Acp(handle)) if handle.agent().id == AgentKind::Grok => {
            Ok(handle.clone())
        }
        Some(_) => Err((
            -32602,
            "Feedback here belongs to a Grok Build conversation.".to_owned(),
        )),
        None => Err((
            -32001,
            "Live conversation not found; open it first.".to_owned(),
        )),
    }
}

fn validate(text: &str) -> Result<(), Error> {
    if text.trim().is_empty() {
        return Err((-32602, EMPTY.to_owned()));
    }
    Ok(())
}

/// The one parameter document both steps use: the preview prints it and
/// the confirmed submit sends it, so what was shown is what goes.
fn wire_params(native_session: &str, text: &str) -> Value {
    json!({
        "session_id": native_session,
        "feedback_text": text,
    })
}

/// Grok's answer, `{success, outcome}`. A send it reports as not done is
/// an error, never a quiet success.
fn receipt(session_id: SessionId, sent: &Value) -> Result<GrokFeedbackResult, Error> {
    let outcome = sent
        .get("outcome")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if sent.get("success").and_then(Value::as_bool) == Some(false) {
        let reason = if outcome.is_empty() {
            "Grok Build did not send the feedback.".to_owned()
        } else {
            format!("Grok Build did not send the feedback ({outcome}).")
        };
        return Err((-32000, reason));
    }
    Ok(GrokFeedbackResult {
        session_id,
        outcome,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_document_is_the_send_and_holds_the_text_whole() {
        let long = "x".repeat(6000);
        let wire = wire_params("native-1", &long);
        assert_eq!(wire["feedback_text"].as_str().unwrap().len(), 6000);
        assert_eq!(wire["session_id"], "native-1");
        assert_eq!(wire.as_object().unwrap().len(), 2, "nothing else rides");
        assert!(validate("  \n").is_err());
        assert!(validate("broken").is_ok());
    }

    #[test]
    fn grok_s_answer_is_its_own_word_and_a_refusal_is_an_error() {
        let id = SessionId::new();
        let kept = receipt(
            id.clone(),
            &json!({"success": true, "outcome": "local_only"}),
        )
        .unwrap();
        assert_eq!(kept.outcome, "local_only");
        assert!(receipt(id, &json!({"success": false, "outcome": "failed"})).is_err());
    }
}
