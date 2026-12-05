//! A Grok Build MCP sign-in waiting for the person.
//!
//! The tools page starts it on the open conversation. The address arrives
//! later as `_x.ai/mcp/elicit`, and the page and that card meet here by the
//! server's name. Nothing here opens a browser.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use serde_json::Value;
use tokio::sync::oneshot;

struct Wait {
    session: String,
    done: oneshot::Sender<bool>,
}

static WAITING: LazyLock<Mutex<HashMap<String, Wait>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn lock() -> std::sync::MutexGuard<'static, HashMap<String, Wait>> {
    WAITING.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// The MCP server a Grok notice names, when the name is safe to show.
pub(crate) fn server_name(params: &Value) -> Option<&str> {
    [
        "serverName",
        "server_name",
        "mcpServerName",
        "mcp_server_name",
    ]
    .iter()
    .find_map(|key| params.get(*key).and_then(Value::as_str))
    .filter(|name| !name.is_empty() && name.len() <= 256 && !name.chars().any(char::is_control))
}

/// `session` is the conversation signing in to `server`. A second sign-in to
/// the same server ends the first as not signed in.
pub(crate) fn begin(server: &str, session: &str) -> oneshot::Receiver<bool> {
    let (done, wait) = oneshot::channel();
    if let Some(previous) = lock().insert(
        server.to_owned(),
        Wait {
            session: session.to_owned(),
            done,
        },
    ) {
        let _ = previous.done.send(false);
    }
    wait
}

/// The conversation that started a sign-in to `server`, when one is waiting.
pub(crate) fn session_for(server: &str) -> Option<String> {
    lock().get(server).map(|wait| wait.session.clone())
}

/// The sign-in ended. A name nobody is waiting on is ignored.
pub(crate) fn finish(server: &str, success: bool) {
    if let Some(wait) = lock().remove(server) {
        let _ = wait.done.send(success);
    }
}

/// Drop a sign-in that never started, without reporting it.
pub(crate) fn cancel(server: &str) {
    lock().remove(server);
}

/// How `_x.ai/mcp/elicit_complete` ended. The shell sends that notice when
/// the flow has finished (measured as a three-field payload whose named
/// fields are `elicitationId` and `serverName`). A refusal names itself. No
/// verdict is success.
pub(crate) fn completed_ok(params: &Value) -> bool {
    if params.get("success").and_then(Value::as_bool) == Some(false) {
        return false;
    }
    if params
        .get("error")
        .and_then(Value::as_str)
        .is_some_and(|text| !text.is_empty())
    {
        return false;
    }
    let word = ["action", "status", "outcome"]
        .iter()
        .find_map(|key| params.get(*key).and_then(Value::as_str))
        .unwrap_or("accept");
    !matches!(
        word,
        "decline"
            | "declined"
            | "cancel"
            | "cancelled"
            | "canceled"
            | "error"
            | "failed"
            | "failure"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_completion_without_a_refusal_is_signed_in() {
        assert!(completed_ok(&json!({
            "elicitationId": "e",
            "serverName": "probe"
        })));
        assert!(completed_ok(&json!({"action": "accept"})));
        assert!(!completed_ok(&json!({"action": "decline"})));
        assert!(!completed_ok(&json!({"status": "cancelled"})));
        assert!(!completed_ok(&json!({"success": false})));
        assert!(!completed_ok(&json!({"error": "no"})));
        assert!(completed_ok(&json!({"error": ""})));
    }
}
