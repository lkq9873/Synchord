//! Grok Build's MCP sign-in page (`_x.ai/mcp/elicit`).
//!
//! An MCP server that wants a browser sign-in asks the client. The shell's
//! card is this method: a form, or a page whose address the person may open.
//! Grok's own terminal opens that address when Accept is chosen. Synchord
//! shows the server's name and the full address and does not open it. The
//! desktop opens it only when the person chooses Open. Accept, decline and
//! cancel are the answer the shell deserializes (`action`).
//!
//! `http` is allowed, as a loopback proof server is. `file` and `javascript`
//! are not. The live request body was not captured on 1.0.89 (a signed-in
//! `session/new` needs an account). The fields read here are the ones beside
//! `McpElicitExtRequest` in that binary: `serverName`, `elicitationId`,
//! `requestedSchema`, and an internally tagged mode whose URL variant carries
//! the address.

use serde_json::{Value, json};
use synchord_protocol::{InputField, RpcRequest, UserInputAction, UserInputResponse};

use super::AcpSession;
use crate::user_input;

pub(super) const METHOD: &str = "_x.ai/mcp/elicit";
pub(super) const COMPLETE: &str = "_x.ai/mcp/elicit_complete";

/// What the person is asked. `url` set means a page, not a form.
struct Asked {
    server: String,
    title: String,
    url: Option<String>,
    fields: Vec<InputField>,
}

/// The page or the form, or nothing Synchord can show safely.
fn asked(params: &Value) -> Option<Asked> {
    let server = crate::grok_mcp_auth::server_name(params)?.to_owned();
    let mode = mode_name(params);
    if mode == Some("url") || (mode.is_none() && page_url(params).is_some()) {
        let url = page_url(params)?;
        return Some(Asked {
            title: title(&server, message(params)),
            server,
            url: Some(url),
            fields: Vec::new(),
        });
    }
    if mode.is_some_and(|mode| mode != "form") {
        return None;
    }
    let mut form = params.clone();
    if form.get("message").is_none()
        && let Some(text) = message(params)
    {
        form["message"] = json!(text);
    }
    if form.get("requestedSchema").is_none()
        && let Some(schema) = params.get("requested_schema")
    {
        form["requestedSchema"] = schema.clone();
    }
    form["mode"] = json!("form");
    let (text, fields) = user_input::form(&form)?;
    Some(Asked {
        title: title(&server, Some(&text)),
        server,
        url: None,
        fields,
    })
}

fn mode_name(params: &Value) -> Option<&str> {
    match params.get("mode")? {
        Value::String(mode) => Some(mode.as_str()),
        Value::Object(fields) => fields.get("mode").and_then(Value::as_str),
        _ => None,
    }
}

fn message(params: &Value) -> Option<&str> {
    ["message", "title"]
        .iter()
        .find_map(|key| params.get(*key).and_then(Value::as_str))
        .or_else(|| {
            params
                .get("mode")
                .and_then(Value::as_object)
                .and_then(|fields| fields.get("message"))
                .and_then(Value::as_str)
        })
        .filter(|text| !text.is_empty() && text.len() <= 8192 && !text.contains('\0'))
}

/// An address the browser can open: http(s) only, the same bound `sign_in`
/// uses, so a loopback proof server works and a `file` URL does not.
fn page_url(params: &Value) -> Option<String> {
    let candidates = [
        params.get("url"),
        params.get("authorizationUrl"),
        params.get("authorization_url"),
        params.get("mode").and_then(|mode| mode.get("url")),
    ];
    candidates
        .into_iter()
        .find_map(|value| value.and_then(crate::agent_extensions::web_address))
}

fn title(server: &str, message: Option<&str>) -> String {
    let text = match message {
        Some(message) if message.contains(server) => message.to_owned(),
        Some(message) => format!("{server}: {message}"),
        None => format!("Sign in to {server}"),
    };
    crate::tool_text::truncate_line(&text, 1_024)
}

/// What the shell deserializes. A page carries no form content.
fn reply(page: bool, response: &UserInputResponse) -> Value {
    match response.action {
        UserInputAction::Accept if page => json!({"action": "accept"}),
        UserInputAction::Accept => json!({"action": "accept", "content": response.values}),
        UserInputAction::Decline => json!({"action": "decline"}),
        UserInputAction::Cancel => json!({"action": "cancel"}),
    }
}

impl AcpSession {
    fn owns_elicit(&self, params: &Value) -> bool {
        match params
            .get("sessionId")
            .and_then(Value::as_str)
            .or_else(|| params.get("session_id").and_then(Value::as_str))
        {
            Some(id) => id == self.acp_session_id.as_ref(),
            None => true,
        }
    }

    /// The server asks the person. The answer goes back off the inbox loop,
    /// and Synchord does not open the address.
    pub(super) async fn grok_mcp_elicit(&self, request: RpcRequest) {
        let asked = self
            .owns_elicit(&request.params)
            .then(|| asked(&request.params))
            .flatten();
        let Some(asked) = asked else {
            let _ = self
                .acp
                .respond_success(request.id, json!({"action": "cancel"}))
                .await;
            return;
        };
        let server = asked.server.clone();
        let page = asked.url.clone();
        let key = serde_json::to_string(&request.id).unwrap_or_default();
        let turn = self.current_turn.lock().await.clone();
        let mut pending = if let Some(turn) = turn {
            self.inputs
                .prepare(
                    key.clone(),
                    self.id().await,
                    turn,
                    asked.title.clone(),
                    asked.fields.clone(),
                )
                .await
        } else {
            None
        };
        if pending.is_none() {
            pending = self
                .inputs
                .prepare_unbound(key, self.id().await, asked.title, asked.fields)
                .await;
        }
        let pending =
            pending.map(|pending| pending.asked_by_server(Some(server.clone()), page.clone()));
        if pending.is_none() {
            // Answer Grok's stdin request before ending sign-in so an immediate
            // follow-up sign-in never races ahead of this elicit reply.
            let _ = self
                .acp
                .respond_success(request.id, json!({"action": "cancel"}))
                .await;
            crate::grok_mcp_auth::finish(&server, false);
            return;
        }
        let session = self.clone();
        tokio::spawn(async move {
            let response = match pending {
                Some(pending) => session.inputs.ask(&session.desktop, pending).await,
                None => user_input::cancelled(),
            };
            let _ = session
                .acp
                .respond_success(request.id, reply(page.is_some(), &response))
                .await;
            // Declining or cancelling the card ends the sign-in after the ACP
            // reply has been written. Accept still waits for `elicit_complete`.
            if response.action != UserInputAction::Accept {
                crate::grok_mcp_auth::finish(&server, false);
            }
        });
    }

    /// The shell says the browser flow ended.
    pub(super) fn grok_elicit_complete(&self, params: &Value) {
        if !self.owns_elicit(params) {
            return;
        }
        let Some(server) = crate::grok_mcp_auth::server_name(params) else {
            return;
        };
        crate::grok_mcp_auth::finish(server, crate::grok_mcp_auth::completed_ok(params));
    }

    /// Start the shell's OAuth flow. The address, when the server needs one,
    /// arrives as `_x.ai/mcp/elicit` and is not returned here: the tools page
    /// opens `authorizationUrl` on its own.
    pub(crate) async fn mcp_auth_trigger(&self, server: &str) -> Result<(), String> {
        if self.agent.id != synchord_protocol::AgentKind::Grok {
            return Err(
                "Open the Grok Build conversation that uses this server, then sign in.".into(),
            );
        }
        let call = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            self.acp.call(
                "_x.ai/mcp/auth_trigger",
                json!({
                    "session_id": self.acp_session_id.as_ref(),
                    "server_name": server,
                }),
            ),
        )
        .await;
        match call {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(error)) => Err(format!(
                "Grok Build could not start the server's sign-in. {error}"
            )),
            Err(_) => Err("Grok Build did not start the server's sign-in.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_url_card_keeps_the_server_name_and_the_loopback_address() {
        let asked = asked(&json!({
            "serverName": "probe",
            "elicitationId": "elicit-1",
            "message": "Sign in to continue",
            "mode": "url",
            "url": "http://127.0.0.1:9/authorize?state=1"
        }))
        .unwrap();
        assert_eq!(asked.server, "probe");
        assert!(asked.title.contains("probe"), "{}", asked.title);
        assert_eq!(
            asked.url.as_deref(),
            Some("http://127.0.0.1:9/authorize?state=1")
        );
        assert!(asked.fields.is_empty());
    }

    #[test]
    fn a_mode_object_and_a_file_address_are_not_opened() {
        let nested = asked(&json!({
            "server_name": "probe",
            "mode": {"mode": "url", "url": "https://auth.example/a"}
        }))
        .unwrap();
        assert_eq!(nested.url.as_deref(), Some("https://auth.example/a"));
        assert!(
            asked(&json!({
                "serverName": "probe",
                "mode": "url",
                "url": "file:///etc/passwd"
            }))
            .is_none()
        );
        assert!(
            asked(&json!({
                "serverName": "probe",
                "mode": "url",
                "url": "javascript:alert(1)"
            }))
            .is_none()
        );
    }

    #[test]
    fn a_form_stays_a_form_and_the_answer_names_the_action() {
        let asked = asked(&json!({
            "serverName": "probe",
            "message": "Your name",
            "mode": "form",
            "requestedSchema": {
                "type": "object",
                "properties": {"name": {"type": "string", "title": "Name"}},
                "required": ["name"]
            }
        }))
        .unwrap();
        assert!(asked.url.is_none());
        assert_eq!(asked.fields.len(), 1);
        assert!(asked.title.contains("probe"));
        let accept = UserInputResponse {
            action: UserInputAction::Accept,
            values: Default::default(),
            clarification: None,
        };
        assert_eq!(reply(true, &accept), json!({"action": "accept"}));
        assert_eq!(reply(false, &accept)["action"], json!("accept"));
        let decline = UserInputResponse {
            action: UserInputAction::Decline,
            values: Default::default(),
            clarification: None,
        };
        assert_eq!(reply(true, &decline), json!({"action": "decline"}));
    }
}
