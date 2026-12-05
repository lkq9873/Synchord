//! Signing in to an MCP server. The Agent runs its own OAuth
//! flow: it answers the URL the user opens and waits, in its own process, for
//! the browser to come back to a local callback. That process is kept until
//! the Agent reports how it ended, for at most `WINDOW`, and
//! `agent.extension.signIn` then tells the page.
//!
//! Measured against a stand-in OAuth server that approves at once
//! (a local measurement): Codex 0.158.0's app-server answers
//! `mcpServer/oauth/login` with `authorizationUrl` and later sends
//! `mcpServer/oauthLogin/completed`; Claude Code 2.1.283 answers
//! `mcp_authenticate` with `authUrl`, and its `mcp_status` reports the server
//! `connected` once the browser has come back; Muse Code 1.4.1's
//! `muse mcp login` prints the URL and says when it has signed in.

use std::{
    collections::HashMap,
    future::Future,
    path::Path,
    pin::Pin,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use serde_json::{Value, json};
use synchord_protocol::{
    AgentPath, ExtensionSignInNotification, RpcClient, RpcInbound,
    connect_rpc_allow_missing_version,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    sync::oneshot,
    task::AbortHandle,
};

use super::probe::{self, Probe};
use crate::acp_session::AcpSession;
use crate::claude_session::ClaudeSession;

/// How long the Agent waits for the browser.
const WINDOW: Duration = Duration::from_secs(600);
/// How often a Claude Code server is looked at while it waits.
const POLL: Duration = Duration::from_secs(2);
/// How long Muse Code may take to find the server's sign-in and say where
/// it is: it asks the server first.
const MUSE_START: Duration = Duration::from_secs(30);

type Outcome = Pin<Box<dyn Future<Output = bool> + Send>>;

/// A sign-in the Agent has started.
pub(super) struct Started {
    /// Where the user signs in; none when the Agent needed nothing more.
    pub(super) url: Option<String>,
    /// Whether the server ended signed in; it holds the waiting process.
    outcome: Outcome,
}

/// The sign-ins waiting for a browser, by Agent, workspace and server: a
/// second one for the same server replaces the first, whose tab the user
/// has probably closed.
static WAITING: LazyLock<Mutex<HashMap<String, (u64, AbortHandle)>>> =
    LazyLock::new(Default::default);
static STARTED: AtomicU64 = AtomicU64::new(0);

/// Waits out a started sign-in off the request, then says how it ended.
pub(super) fn report(started: Started, client: RpcClient, notice: ExtensionSignInNotification) {
    let key = serde_json::to_string(&(notice.agent, &notice.workspace_path, &notice.name))
        .expect("serializable sign-in key");
    let generation = STARTED.fetch_add(1, Ordering::Relaxed);
    let outcome = started.outcome;
    // Registered before the task can finish and take itself out again.
    let mut waiting = WAITING.lock().expect("sign-in registry poisoned");
    let task_key = key.clone();
    let task = tokio::spawn(async move {
        let success = outcome.await;
        {
            let mut waiting = WAITING.lock().expect("sign-in registry poisoned");
            // A newer sign-in to the same server reports for itself.
            if waiting
                .get(&task_key)
                .is_some_and(|(current, _)| *current == generation)
            {
                waiting.remove(&task_key);
            }
        }
        if let Ok(params) = serde_json::to_value(ExtensionSignInNotification { success, ..notice })
        {
            let _ = client.notify("agent.extension.signIn", params).await;
        }
    });
    if let Some((_, previous)) = waiting.insert(key, (generation, task.abort_handle())) {
        previous.abort();
    }
}

/// An authorization URL the page may open: http(s), bounded, printable.
/// The elicitation card uses the same check (`web_address`).
pub(crate) fn url(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    (text.len() <= 8192
        && (text.starts_with("https://") || text.starts_with("http://"))
        && !text.chars().any(|c| c.is_control() || c.is_whitespace()))
    .then(|| text.to_owned())
}

/// Codex: its app-server, started for the sign-in, runs the flow.
pub(super) async fn codex(
    path: &Path,
    workspace: &AgentPath,
    name: &str,
) -> Result<Started, String> {
    let mut child = Probe::spawn(path, &["app-server", "--stdio"], workspace)?;
    let (rpc, mut inbox) = connect_rpc_allow_missing_version(
        child.0.stdout().ok_or("Missing sign-in output")?,
        child.0.stdin().ok_or("Missing sign-in input")?,
    );
    let (done, finished) = oneshot::channel::<bool>();
    let callback = rpc.clone();
    let server = name.to_owned();
    let pump = tokio::spawn(async move {
        let mut done = Some(done);
        while let Some(message) = inbox.recv().await {
            match message {
                RpcInbound::Request(request) => {
                    let _ = callback
                        .respond_error(request.id, -32601, "Sign-in only")
                        .await;
                }
                RpcInbound::Notification(note)
                    if note.method == "mcpServer/oauthLogin/completed"
                        && note.params["name"] == server.as_str() =>
                {
                    if let Some(done) = done.take() {
                        let _ = done.send(note.params["success"] == true);
                    }
                }
                _ => {}
            }
        }
    });
    let started = async {
        probe::rpc_call(
            &rpc,
            "initialize",
            json!({
                "clientInfo":{"name":"synchord-extensions","version":env!("CARGO_PKG_VERSION")},
                "capabilities":{"experimentalApi":true,"requestAttestation":false}
            }),
        )
        .await?;
        rpc.notify("initialized", json!({}))
            .await
            .map_err(|_| "Could not start the sign-in.".to_owned())?;
        let answer = probe::rpc_call(
            &rpc,
            "mcpServer/oauth/login",
            json!({"name": name, "timeoutSecs": WINDOW.as_secs()}),
        )
        .await
        .map_err(|_| "Codex could not start the server's sign-in.".to_owned())?;
        url(&answer["authorizationUrl"])
            .ok_or_else(|| "Codex did not say where to sign in.".to_owned())
    }
    .await;
    let address = match started {
        Ok(address) => address,
        Err(error) => {
            pump.abort();
            return Err(error);
        }
    };
    Ok(Started {
        url: Some(address),
        outcome: Box::pin(async move {
            // The app-server waits for the browser; it goes with this future.
            let _child = child;
            let _rpc = rpc;
            let ended = tokio::time::timeout(WINDOW, finished).await;
            pump.abort();
            matches!(ended, Ok(Ok(true)))
        }),
    })
}

/// Whether Claude Code's `mcp_status` answer lists `name` connected; `None`
/// while it still waits.
fn claude_connected(status: &Value, name: &str) -> Option<bool> {
    let server = status["mcpServers"]
        .as_array()?
        .iter()
        .find(|server| server["name"] == name)?;
    match server["status"].as_str()? {
        "connected" => Some(true),
        "failed" | "disabled" => Some(false),
        _ => None,
    }
}

/// Claude Code's answer to `mcp_authenticate`: the URL, or none when the
/// server needed nothing more.
fn claude_started(answer: &Value) -> Result<Option<String>, String> {
    if answer["requiresUserAction"] != true {
        return Ok(None);
    }
    url(&answer["authUrl"])
        .map(Some)
        .ok_or_else(|| "Claude Code did not say where to sign in.".to_owned())
}

/// Claude Code, in the conversation that is open.
pub(super) async fn claude_live(session: ClaudeSession, name: &str) -> Result<Started, String> {
    let address = claude_started(&session.mcp_authenticate(name).await?)?;
    let server = name.to_owned();
    Ok(Started {
        outcome: Box::pin(async move {
            let deadline = tokio::time::Instant::now() + WINDOW;
            while tokio::time::Instant::now() < deadline {
                match session.mcp_status().await {
                    Ok(status) => {
                        if let Some(ended) = claude_connected(&status, &server) {
                            return ended;
                        }
                    }
                    // The conversation has gone, and its callback with it.
                    Err(_) => return false,
                }
                tokio::time::sleep(POLL).await;
            }
            false
        }),
        url: address,
    })
}

/// Claude Code without an open conversation: a process started for the
/// sign-in, which loads the same configuration a conversation would.
pub(super) async fn claude(
    path: &Path,
    workspace: &AgentPath,
    name: &str,
) -> Result<Started, String> {
    let mut child = Probe::spawn(path, &probe::CLAUDE_ARGS, workspace)?;
    let mut stdin = child.0.stdin().ok_or("Missing sign-in input")?;
    let mut stdout = BufReader::new(child.0.stdout().ok_or("Missing sign-in output")?);
    probe::claude_request(
        &mut stdin,
        &mut stdout,
        "initialize",
        json!({"subtype": "initialize"}),
    )
    .await?;
    let answer = probe::claude_request(
        &mut stdin,
        &mut stdout,
        "sign-in",
        json!({"subtype": "mcp_authenticate", "serverName": name}),
    )
    .await
    .map_err(|_| "Claude Code could not start the server's sign-in.".to_owned())?;
    let address = claude_started(&answer)?;
    let server = name.to_owned();
    Ok(Started {
        outcome: Box::pin(async move {
            let _child = child;
            let deadline = tokio::time::Instant::now() + WINDOW;
            let mut asked = 0_u32;
            while tokio::time::Instant::now() < deadline {
                asked += 1;
                match probe::claude_request(
                    &mut stdin,
                    &mut stdout,
                    &format!("status-{asked}"),
                    json!({"subtype": "mcp_status"}),
                )
                .await
                {
                    Ok(status) => {
                        if let Some(ended) = claude_connected(&status, &server) {
                            return ended;
                        }
                    }
                    Err(_) => return false,
                }
                tokio::time::sleep(POLL).await;
            }
            false
        }),
        url: address,
    })
}

/// Muse Code: `muse mcp login`, which without a terminal prints the URL
/// rather than opening a browser, waits for the browser at a loopback
/// callback, then says "Logged in to MCP server `name`." and exits.
pub(super) async fn muse(
    path: &Path,
    workspace: &AgentPath,
    name: &str,
) -> Result<Started, String> {
    let mut child = Probe::spawn(path, &["mcp", "login", name], workspace)?;
    // Given nothing to read, it asks nothing.
    drop(child.0.stdin());
    let stdout = child.0.stdout().ok_or("Missing sign-in output")?;
    let mut lines = BufReader::new(stdout).take(64 * 1024).lines();
    let address = tokio::time::timeout(MUSE_START, async {
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(address) = url(&Value::String(line.trim().to_owned())) {
                return Some(address);
            }
        }
        None
    })
    .await
    .ok()
    .flatten()
    .ok_or("Muse Code could not start the server's sign-in.")?;
    Ok(Started {
        url: Some(address),
        outcome: Box::pin(async move {
            tokio::time::timeout(WINDOW, async move {
                let mut said = false;
                while let Ok(Some(line)) = lines.next_line().await {
                    said |= line.starts_with("Logged in to MCP server");
                }
                said && child.0.wait().await.is_ok_and(|status| status.success())
            })
            .await
            .unwrap_or(false)
        }),
    })
}

/// Grok Build, in the conversation that is open. `_x.ai/mcp/auth_trigger`
/// takes `session_id` and `server_name` (1.0.89). The address is not
/// returned: the tools page would open it, and the person decides on the
/// elicitation card instead.
pub(super) async fn grok(session: &AcpSession, name: &str) -> Result<Started, String> {
    let native = session.native_session_id().to_owned();
    let wait = crate::grok_mcp_auth::begin(name, &native);
    if let Err(error) = session.mcp_auth_trigger(name).await {
        crate::grok_mcp_auth::cancel(name);
        return Err(error);
    }
    let server = name.to_owned();
    Ok(Started {
        url: None,
        outcome: Box::pin(async move {
            let ended = tokio::time::timeout(WINDOW, wait).await;
            if ended.is_err() {
                crate::grok_mcp_auth::cancel(&server);
            }
            matches!(ended, Ok(Ok(true)))
        }),
    })
}

/// One control request to a Claude Code process started for it, which loads
/// the configuration a conversation would, and ends with this.
pub(super) async fn claude_control(
    path: &Path,
    workspace: &AgentPath,
    request: Value,
) -> Result<(), String> {
    let mut child = Probe::spawn(path, &probe::CLAUDE_ARGS, workspace)?;
    let mut stdin = child.0.stdin().ok_or("Missing control input")?;
    let mut stdout = BufReader::new(child.0.stdout().ok_or("Missing control output")?);
    probe::claude_request(
        &mut stdin,
        &mut stdout,
        "initialize",
        json!({"subtype": "initialize"}),
    )
    .await?;
    probe::claude_request(&mut stdin, &mut stdout, "change", request)
        .await
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_web_address_is_offered_to_open() {
        assert_eq!(
            url(&json!("https://auth.example/authorize?a=1")).as_deref(),
            Some("https://auth.example/authorize?a=1")
        );
        assert_eq!(
            url(&json!("http://127.0.0.1:9/authorize")).as_deref(),
            Some("http://127.0.0.1:9/authorize")
        );
        for bad in [
            json!("file:///etc/passwd"),
            json!("javascript:alert(1)"),
            json!("https://a b"),
            json!("https://a\nb"),
            json!(7),
        ] {
            assert_eq!(url(&bad), None, "{bad}");
        }
    }

    #[test]
    fn claude_code_waits_until_the_server_is_connected_or_fails() {
        let status = |state: &str| json!({"mcpServers":[{"name":"other","status":"connected"},{"name":"remote","status":state}]});
        assert_eq!(claude_connected(&status("needs-auth"), "remote"), None);
        assert_eq!(claude_connected(&status("pending"), "remote"), None);
        assert_eq!(claude_connected(&status("connected"), "remote"), Some(true));
        assert_eq!(claude_connected(&status("failed"), "remote"), Some(false));
        assert_eq!(claude_connected(&status("connected"), "missing"), None);
    }

    #[test]
    fn claude_code_needing_nothing_more_is_not_asked_to_open_a_page() {
        assert_eq!(
            claude_started(&json!({"requiresUserAction":false,"callbackExpected":false})),
            Ok(None)
        );
        assert_eq!(
            claude_started(
                &json!({"authUrl":"https://auth.example/a","requiresUserAction":true,"callbackExpected":true})
            ),
            Ok(Some("https://auth.example/a".into()))
        );
        assert!(claude_started(&json!({"authUrl":"mailto:x","requiresUserAction":true})).is_err());
    }
}
