//! A one-use local relay keeps Login on agentd's existing server while the
//! established authentication terminal displays the official browser link.
//! Signing in from another device (the phone), the link is Login's page that
//! ends on a code, and the code typed into the terminal is handed to Login
//! (`SwitchLoginToAuthCode`, `SubmitLoginAuthCode`, measured on 2.31.0): the
//! browser link's own ending comes back only to this computer.
use std::{
    io::{BufRead, Read, Write},
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::broadcast,
};

use super::{Runtime, connect::Client, shared};
use crate::{agent_auth::StartedAgentAuth, terminal::WorkspaceTerminal};

struct LoginGuard(Arc<Runtime>);
impl Drop for LoginGuard {
    fn drop(&mut self) {
        self.0.login_active.store(false, Ordering::Release);
    }
}

pub(crate) struct PreparedLogin {
    runtime: Arc<Runtime>,
    client: Client,
    guard: LoginGuard,
    listener: TcpListener,
    port: u16,
    ticket: String,
    directory: std::path::PathBuf,
    executable: std::path::PathBuf,
    paste_code: bool,
}

pub(crate) async fn prepare_login(paste_code: bool) -> Result<PreparedLogin, String> {
    let runtime = shared().clone();
    let client = runtime.client().await?;
    if runtime.login_active.swap(true, Ordering::AcqRel) {
        return Err("Antigravity sign-in is already open".into());
    }
    let guard = LoginGuard(runtime.clone());
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|_| "Cannot open Antigravity sign-in relay")?;
    let port = listener
        .local_addr()
        .map_err(|_| "Cannot inspect Antigravity sign-in relay")?
        .port();
    let ticket = uuid::Uuid::new_v4().to_string();
    Ok(PreparedLogin {
        runtime,
        client,
        guard,
        listener,
        port,
        ticket,
        directory: super::install::home()?,
        executable: std::env::current_exe()
            .map_err(|_| "Cannot find the Synchord sign-in helper")?,
        paste_code,
    })
}

impl PreparedLogin {
    pub(crate) async fn start(self, cols: u16, rows: u16) -> Result<StartedAgentAuth, String> {
        let Self {
            runtime,
            client,
            guard,
            listener,
            port,
            ticket,
            directory,
            executable,
            paste_code,
        } = self;
        let mut args: Vec<std::ffi::OsString> = vec![
            "--antigravity-login-terminal".into(),
            port.to_string().into(),
            ticket.clone().into(),
        ];
        if paste_code {
            args.push("--paste-code".into());
        }
        let terminal = WorkspaceTerminal::open_command(
            directory,
            executable.into_os_string(),
            args,
            cols,
            rows,
        )
        .await
        .map_err(|e| e.to_string())?;
        tokio::spawn(async move {
            let _guard = guard;
            let connection = tokio::time::timeout(Duration::from_secs(30), listener.accept()).await;
            let Ok(Ok((socket, _))) = connection else {
                return;
            };
            let mut socket = BufReader::new(socket);
            let mut supplied = String::new();
            let read = tokio::time::timeout(
                Duration::from_secs(3),
                (&mut socket).take(80).read_line(&mut supplied),
            )
            .await;
            if !matches!(read, Ok(Ok(_))) || supplied.trim() != ticket {
                return;
            }
            run_login(
                &client,
                socket,
                runtime.urls.subscribe(),
                Timing::default(),
                paste_code,
            )
            .await;
        });
        Ok(StartedAgentAuth {
            terminal,
            title: "Antigravity desktop sign in".into(),
        })
    }
}

#[derive(Clone, Copy)]
struct Timing {
    poll: Duration,
    status: Duration,
    login: Duration,
    submit: Duration,
}
impl Default for Timing {
    fn default() -> Self {
        Self {
            poll: Duration::from_secs(2),
            status: Duration::from_secs(3),
            login: Duration::from_secs(600),
            submit: Duration::from_secs(60),
        }
    }
}

/// Typed input beyond this without an Enter is not a code.
const TYPED_LIMIT: usize = 4096;

/// Login's page that ends on a code to paste instead of on this computer's
/// browser. Google's account chooser is asked for, so another account can be
/// picked (the plain link signs the browser's current account straight in).
async fn code_link(client: &Client, deadline: Duration) -> Option<String> {
    let reply = client
        .call_with_timeout("SwitchLoginToAuthCode", &json!({}), deadline)
        .await
        .ok()?;
    let link = reply.get("authUrl")?.as_str()?.trim();
    if !link.starts_with("https://") || link.len() > 8192 || link.contains(char::is_whitespace) {
        return None;
    }
    Some(link.replacen("prompt=consent", "prompt=select_account%20consent", 1))
}

/// Hands a typed code to Login and says what came of it. The code itself is
/// never repeated or kept.
async fn submit_code(client: &Client, code: &str, deadline: Duration) -> String {
    match client
        .call_with_timeout("SubmitLoginAuthCode", &json!({ "code": code }), deadline)
        .await
    {
        Ok(reply) => match reply
            .get("retryError")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|error| !error.is_empty())
        {
            // Its own words end in a full stop already ("…and retry.").
            Some(error) => format!(
                "Antigravity did not take that code: {}. Paste it again, or start the sign-in again for a new link.\n",
                error
                    .chars()
                    .take(200)
                    .collect::<String>()
                    .trim_end_matches(['.', ' '])
            ),
            None => "Code accepted. Finishing the sign-in...\n".to_owned(),
        },
        Err(_) => "The code did not reach Antigravity. Paste it again.\n".to_owned(),
    }
}

// Never serialize, log or expose the account identity. Only the two selected
// fields are inspected; the server's raw auth/user responses stay local.
struct AuthObservation {
    valid: bool,
    identity: Option<String>,
}

fn valid(status: &Value) -> bool {
    status
        .pointer("/authResult/hasValidAuth")
        .and_then(Value::as_bool)
        == Some(true)
}

async fn observe(client: &Client, deadline: Duration) -> Option<AuthObservation> {
    let status = client
        .call_with_timeout("GetAuthStatus", &json!({}), deadline)
        .await
        .ok()?;
    // Protobuf JSON omits a false default. A successful empty authResult must
    // retain the original first-sign-in behavior; an RPC failure stays unknown.
    let authenticated = valid(&status);
    let identity = if authenticated {
        client
            .call_with_timeout("GetUserStatus", &json!({}), deadline)
            .await
            .ok()
            .and_then(|status| {
                status
                    .pointer("/userStatus/email")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|email| !email.is_empty() && email.len() <= 320)
                    .map(str::to_ascii_lowercase)
            })
    } else {
        None
    };
    // Auth can change between these two RPCs. Do not pair a new email with
    // an earlier account's valid flag after authentication has been lost.
    let authenticated = if identity.is_some() {
        let status = client
            .call_with_timeout("GetAuthStatus", &json!({}), deadline)
            .await
            .ok()?;
        valid(&status)
    } else {
        authenticated
    };
    Some(AuthObservation {
        valid: authenticated,
        identity,
    })
}

fn completed(
    initial: Option<&AuthObservation>,
    current: Option<&AuthObservation>,
    fresh_allowed: bool,
) -> bool {
    let (Some(initial), Some(current)) = (initial, current) else {
        return false;
    };
    current.valid
        && if !initial.valid {
            fresh_allowed
        } else {
            matches!((&initial.identity, &current.identity), (Some(before), Some(after)) if before != after)
        }
}

#[derive(Debug, PartialEq, Eq)]
enum LoginOutcome {
    Succeeded,
    Incomplete,
    Withdrawn,
}

async fn run_login(
    client: &Client,
    mut socket: BufReader<TcpStream>,
    mut urls: broadcast::Receiver<String>,
    timing: Timing,
    paste_code: bool,
) -> LoginOutcome {
    let intro: &[u8] = if paste_code {
        b"Antigravity sign-in from another device. Its link follows.\n"
    } else {
        b"Antigravity sign-in. Open the following link in your browser.\n"
    };
    if socket.get_mut().write_all(intro).await.is_err() {
        return LoginOutcome::Withdrawn;
    }
    let initial = tokio::select! {
        biased;
        _ = socket.fill_buf() => return LoginOutcome::Withdrawn,
        initial = observe(client, timing.status) => initial,
    };
    let body = json!({});
    let login = client.call_with_timeout("Login", &body, timing.login);
    tokio::pin!(login);
    let mut check = tokio::time::interval(timing.poll);
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut probe = Box::pin(observe(client, timing.status));
    let mut probing = false;
    let mut linked = false;
    let mut typed = Vec::new();
    let done = loop {
        tokio::select! {
            biased;
            filled = socket.fill_buf() => {
                // Dropping Login withdraws this flow. No logout or credential
                // deletion is sent, including while an identity read is pending.
                // Pasting a code, the helper's lines are what was typed.
                let data = match filled {
                    Ok(data) if paste_code && !data.is_empty() => data.to_vec(),
                    _ => return LoginOutcome::Withdrawn,
                };
                socket.consume(data.len());
                typed.extend_from_slice(&data);
                while let Some(end) = typed.iter().position(|byte| *byte == b'\n') {
                    let line: Vec<u8> = typed.drain(..=end).collect();
                    let code = String::from_utf8_lossy(&line).trim().to_owned();
                    if code.is_empty() {
                        continue;
                    }
                    let reply = if linked {
                        submit_code(client, &code, timing.submit).await
                    } else {
                        "The link has not come yet. Paste the code after opening it.\n".to_owned()
                    };
                    if socket.get_mut().write_all(reply.as_bytes()).await.is_err() {
                        return LoginOutcome::Withdrawn;
                    }
                }
                if typed.len() > TYPED_LIMIT {
                    typed.clear();
                    if socket.get_mut().write_all(b"That is too long for a code. Paste the code again.\n").await.is_err() {
                        return LoginOutcome::Withdrawn;
                    }
                }
            }
            current = &mut probe, if probing => {
                probing = false;
                if completed(initial.as_ref(), current.as_ref(), linked) { break true; }
            }
            result = &mut login => {
                if result.as_ref().is_ok_and(valid) { break true; }
                // A failed/timed-out Login can race the browser's completion.
                // Make one final identity read before reporting failure.
                let current = tokio::select! {
                    biased;
                    _ = socket.fill_buf() => return LoginOutcome::Withdrawn,
                    current = observe(client, timing.status) => current,
                };
                break completed(initial.as_ref(), current.as_ref(), true);
            }
            _ = check.tick(), if !probing => {
                // A valid different identity is sufficient even when Login
                // never replies. Reauthenticating the same identity still waits.
                probe.set(observe(client, timing.status));
                probing = true;
            }
            url = urls.recv() => {
                match url {
                    // The page with a code is given once; the server's own
                    // link (and any it prints again) ends on this computer.
                    Ok(_) if paste_code && linked => {}
                    Ok(url) => {
                        let text = if !paste_code {
                            format!("{url}\n")
                        } else if let Some(link) = code_link(client, timing.status).await {
                            format!("Open this link on the device you sign in with; it works for 5 minutes. Choose the account, then paste the code its page shows here and press Enter:\n{link}\n")
                        } else {
                            format!("Antigravity gave no link with a code. This link finishes only in this computer's browser:\n{url}\n")
                        };
                        linked = true;
                        if socket.get_mut().write_all(text.as_bytes()).await.is_err() {
                            return LoginOutcome::Withdrawn;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => return LoginOutcome::Withdrawn,
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                }
            }
        }
    };
    if socket
        .get_mut()
        .write_all(outcome(done).as_bytes())
        .await
        .is_err()
    {
        return LoginOutcome::Withdrawn;
    }
    if done {
        LoginOutcome::Succeeded
    } else {
        LoginOutcome::Incomplete
    }
}

fn outcome(done: bool) -> &'static str {
    if done {
        "Antigravity sign-in succeeded. Refresh the account status.\n"
    } else {
        "Antigravity sign-in did not complete. Refresh the account status and retry.\n"
    }
}

/// What is typed into the terminal, line by line, for the relay (pasting a
/// code): until the input or the relay ends.
fn forward_typed(input: impl BufRead, mut relay: impl Write) {
    for line in input.lines() {
        let Ok(line) = line else { break };
        let line: String = line.trim().chars().take(TYPED_LIMIT).collect();
        if relay.write_all(format!("{line}\n").as_bytes()).is_err() || relay.flush().is_err() {
            break;
        }
    }
}

/// The main helper entry maps Ok to exit 0 and Err to the fixed exit 1. EOF
/// without the exact success line is incomplete, never an implicit success.
pub(crate) fn terminal_helper(port: &str, ticket: &str, paste_code: bool) -> Result<(), String> {
    let port: u16 = port.parse().map_err(|_| "Invalid sign-in relay port")?;
    if uuid::Uuid::parse_str(ticket).is_err() {
        return Err("Invalid sign-in relay ticket".into());
    }
    let address = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
    let mut socket = std::net::TcpStream::connect_timeout(&address, Duration::from_secs(5))
        .map_err(|_| "Cannot reach the Antigravity sign-in relay")?;
    socket
        .write_all(format!("{ticket}\n").as_bytes())
        .map_err(|_| "Cannot open sign-in relay")?;
    if paste_code {
        let relay = socket
            .try_clone()
            .map_err(|_| "Cannot open sign-in relay")?;
        std::thread::spawn(move || forward_typed(std::io::stdin().lock(), relay));
    }
    let mut reader = std::io::BufReader::new(socket);
    loop {
        let mut line = String::new();
        let length = reader
            .by_ref()
            .take(65537)
            .read_line(&mut line)
            .map_err(|_| "Sign-in relay closed")?;
        if length == 0 {
            break;
        }
        if length > 65536 {
            return Err("Sign-in output exceeded its bound".into());
        }
        print!("{line}");
        let _ = std::io::stdout().flush();
        if line == outcome(true) {
            return Ok(());
        }
        if line == outcome(false) {
            break;
        }
    }
    Err("Antigravity sign-in incomplete (exit status 1)".into())
}

#[cfg(test)]
#[path = "login_tests.rs"]
mod tests;
