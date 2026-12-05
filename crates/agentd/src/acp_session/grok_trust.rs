//! Grok Build's folder trust (1.0.46, measured 2026-10-05 with a loopback
//! model, a local measurement).
//!
//! Grok loads what a folder configures for it -- its instructions
//! (`AGENTS.md`, `CLAUDE.md`, rules), MCP servers, hooks, skills, subagents,
//! language servers and permission rules -- only in a folder the person
//! trusts, since a cloned repository can ship any of them. Its terminal asks;
//! a client that does not say it can ask is asked nothing, and Grok loads
//! none of them: a workspace's `AGENTS.md` never reached the model. A client
//! that says so in its `initialize` (`_meta["x.ai/folderTrust"].interactive`)
//! is sent `_x.ai/folder_trust/request {sessionId, cwd, workspace,
//! configKinds}` for a conversation opened in such a folder, and Grok waits
//! (up to 30 minutes) for `{outcome: "trust" | "reject"}`. A trust is kept in
//! `~/.grok/trusted_folders.toml`; a rejection is not asked about again by
//! the same process; an error leaves the folder untrusted, to be asked about
//! by the next conversation.
//!
//! Grok loads a trusted folder's MCP servers, plugins and hooks at once, but
//! builds the instructions and skills into a conversation when it begins it,
//! and keeps what it built when the conversation is loaded again -- even one
//! with no turns, which it keeps too: the conversation that asked had none,
//! closed and reloaded or not. A conversation that has had no turn yet
//! therefore starts afresh on a new Grok conversation (`fresh_start`); one
//! that has is told its next conversation has them.

use serde_json::{Value, json};
use synchord_protocol::{
    InputChoice, InputField, InputFieldKind, NoticeLevel, RpcRequest, SessionEventKind,
    UserInputAction,
};

use super::AcpSession;

pub(super) const METHOD: &str = "_x.ai/folder_trust/request";
/// Asked of the person.
const TITLE: &str = "Trust this folder for Grok Build?";
const TRUST: &str = "trust";
const REJECT: &str = "reject";
/// Said once a conversation with turns has the folder trusted.
pub(super) const TRUSTED_LATER: &str = "Grok Build trusts this folder now. Its MCP servers and hooks are loaded; its instructions and skills apply from your next conversation here.";
/// Said when the folder stays untrusted.
pub(super) const UNTRUSTED: &str = "Grok Build is working without this folder's instructions and settings, because the folder is not trusted.";

/// What Synchord's `initialize` tells Grok, in its capabilities' `_meta`: it
/// can ask the person whether to trust a folder.
pub(crate) fn capability() -> (&'static str, Value) {
    ("x.ai/folderTrust", json!({"interactive": true}))
}

/// What Grok found in the folder, in words.
fn found(kind: &str) -> String {
    match kind {
        "instructions" => "project instructions",
        "mcp" => "MCP servers",
        "hooks" => "hooks",
        "skills" => "skills",
        "agents" => "subagents",
        "lsp" => "language servers",
        "permission" => "permission rules",
        "claude" => "Claude Code settings",
        "cursor" => "Cursor settings",
        "plugins" => "plugins",
        other => return other.chars().filter(|c| !c.is_control()).take(64).collect(),
    }
    .to_owned()
}

/// The question: the folder by Grok's name for it, and what is in it.
fn question(params: &Value) -> Option<(String, Vec<InputField>)> {
    let workspace = params
        .get("workspace")
        .or_else(|| params.get("cwd"))
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty() && !path.chars().any(char::is_control))?;
    let kinds: Vec<String> = params
        .get("configKinds")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(16)
        .map(found)
        .filter(|words| !words.is_empty())
        .collect();
    let description = if kinds.is_empty() {
        "Grok Build loads what a folder configures for it only in a folder you trust.".to_owned()
    } else {
        format!("Found in it: {}.", kinds.join(", "))
    };
    let choice = |value: &str, label: &str, description: &str| InputChoice {
        value: value.to_owned(),
        label: label.to_owned(),
        description: description.to_owned(),
        preview: None,
    };
    Some((
        TITLE.to_owned(),
        vec![InputField {
            id: "decision".to_owned(),
            label: crate::tool_text::truncate_line(workspace, 1_024),
            description,
            kind: InputFieldKind::SingleSelect,
            required: true,
            choices: vec![
                choice(
                    TRUST,
                    "Trust this folder",
                    "Grok Build loads them in every conversation in this folder. MCP servers and hooks can run commands on this computer.",
                ),
                choice(
                    REJECT,
                    "Don't trust",
                    "Grok Build works in this folder without them.",
                ),
            ],
            minimum: None,
            maximum: None,
            min_length: None,
            max_length: None,
            alternative_to: None,
            min_items: None,
            max_items: None,
        }],
    ))
}

impl AcpSession {
    /// Grok asks whether to trust the conversation's folder: the person
    /// decides, off the inbox's loop, and Grok is answered.
    pub(super) async fn grok_folder_trust(&self, request: RpcRequest) {
        let ours = request.params.get("sessionId").and_then(Value::as_str)
            == Some(self.acp_session_id.as_ref());
        let pending = match question(&request.params) {
            Some((title, fields)) if ours => {
                self.inputs
                    .prepare_unbound(
                        serde_json::to_string(&request.id).unwrap_or_default(),
                        self.id().await,
                        title,
                        fields,
                    )
                    .await
            }
            _ => None,
        };
        let Some(pending) = pending else {
            // Not answered as a decision: Grok asks the next conversation.
            let _ = self
                .acp
                .respond_error(
                    request.id,
                    -32602,
                    "Synchord could not ask about this folder".to_owned(),
                )
                .await;
            return;
        };
        let session = self.clone();
        tokio::spawn(async move {
            let response = session.inputs.ask(&session.desktop, pending).await;
            let decision = match response.action {
                UserInputAction::Accept => response.values.get("decision").and_then(Value::as_str),
                UserInputAction::Decline => Some(REJECT),
                UserInputAction::Cancel => None,
            };
            let trusted = decision == Some(TRUST);
            let answered = match decision {
                Some(_) => session
                    .acp
                    .respond_success(
                        request.id,
                        json!({"outcome": if trusted { TRUST } else { REJECT }}),
                    )
                    .await
                    .is_ok(),
                // Put off: untrusted for now, and asked again next time.
                None => {
                    let _ = session
                        .acp
                        .respond_error(request.id, -32800, "The person did not decide".to_owned())
                        .await;
                    false
                }
            };
            if trusted && answered {
                let snapshot = session.snapshot().await;
                if snapshot.turns.is_empty() {
                    crate::fresh_start::request(snapshot.session_id);
                } else {
                    session.notice(TRUSTED_LATER).await;
                }
            } else {
                session.notice(UNTRUSTED).await;
            }
        });
    }

    async fn notice(&self, text: &str) {
        let turn_id = self.current_turn.lock().await.clone();
        self.emit(
            turn_id,
            SessionEventKind::Notice {
                level: NoticeLevel::Info,
                text: text.to_owned(),
            },
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_question_names_the_folder_and_what_grok_found_there() {
        let (title, fields) = question(&json!({
            "sessionId": "s", "cwd": "/w/sub", "workspace": "/w",
            "configKinds": ["mcp", "permission", "lsp", "claude", "hooks", "agents", "instructions", "skills", "future"]
        }))
        .unwrap();
        assert_eq!(title, TITLE);
        assert_eq!(fields[0].label, "/w");
        assert_eq!(
            fields[0].description,
            "Found in it: MCP servers, permission rules, language servers, Claude Code settings, hooks, subagents, project instructions, skills, future."
        );
        let values: Vec<&str> = fields[0]
            .choices
            .iter()
            .map(|choice| choice.value.as_str())
            .collect();
        assert_eq!(values, [TRUST, REJECT]);
        assert!(question(&json!({"configKinds": ["mcp"]})).is_none());
        assert_eq!(
            question(&json!({"cwd": "/w"})).unwrap().1[0].description,
            "Grok Build loads what a folder configures for it only in a folder you trust."
        );
    }
}
