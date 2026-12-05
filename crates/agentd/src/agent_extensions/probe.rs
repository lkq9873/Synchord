//! Bounded metadata subprocesses. None starts/resumes a vendor conversation or
//! submits a model prompt. Dropping a probe also stops its owned MCP children.
use std::{
    collections::HashMap,
    path::Path,
    process::Stdio,
    sync::{LazyLock, Mutex},
    time::Duration,
};

use serde_json::{Value, json};
use synchord_protocol::{AgentPath, RpcClient, RpcInbound, connect_rpc_allow_missing_version};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout, Command},
    sync::oneshot,
    task::JoinHandle,
};

use crate::process_tree::ProcessTree;

pub(crate) const TIMEOUT: Duration = Duration::from_secs(10);
const OUTPUT_LIMIT: usize = 2 * 1024 * 1024;

/// A listing command in a process group of its own; dropping it kills the
/// group (see `process_tree`).
pub(super) struct Probe(pub(super) ProcessTree);
impl Probe {
    pub(super) fn spawn(path: &Path, args: &[&str], workspace: &AgentPath) -> Result<Self, String> {
        ProcessTree::spawn(
            Command::new(path)
                .args(args)
                .current_dir(workspace.as_str())
                .env("MUSE_NO_AUTO_UPDATE", "1")
                .env("NO_COLOR", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null()),
        )
        .map(Self)
        .map_err(|_| "Could not start the Agent's listing command.".into())
    }
}

async fn bounded(stream: impl AsyncRead + Unpin) -> Result<Vec<u8>, String> {
    let mut output = Vec::new();
    stream
        .take((OUTPUT_LIMIT + 1) as u64)
        .read_to_end(&mut output)
        .await
        .map_err(|_| "Could not read the Agent's listing.".to_owned())?;
    if output.len() > OUTPUT_LIMIT {
        return Err("The Agent's listing exceeded the read limit.".into());
    }
    Ok(output)
}

pub(crate) async fn text(
    path: &Path,
    args: &[&str],
    workspace: &AgentPath,
) -> Result<String, String> {
    text_within(path, args, workspace, TIMEOUT).await
}

/// A command's output and whether it succeeded; a failing command's output
/// can still say why (a JSON acknowledgement, say).
pub(crate) async fn run_within(
    path: &Path,
    args: &[&str],
    workspace: &AgentPath,
    limit: Duration,
) -> Result<(bool, String), String> {
    let mut probe = Probe::spawn(path, args, workspace)?;
    // It reads nothing: its input ends at once.
    drop(probe.0.stdin());
    let stdout = probe.0.stdout().ok_or("Missing listing output")?;
    tokio::time::timeout(limit, async {
        let output = bounded(stdout).await?;
        let status = probe
            .0
            .wait()
            .await
            .map_err(|_| "The listing command exited unexpectedly.")?;
        let output =
            String::from_utf8(output).map_err(|_| "The listing was not valid text.".to_owned())?;
        Ok((status.success(), output))
    })
    .await
    .map_err(|_| "The Agent's listing timed out.".to_owned())?
}

pub(crate) async fn text_within(
    path: &Path,
    args: &[&str],
    workspace: &AgentPath,
    limit: Duration,
) -> Result<String, String> {
    match run_within(path, args, workspace, limit).await? {
        (true, output) => Ok(output),
        (false, _) => {
            Err("The Agent could not provide this listing. Check its CLI for details.".into())
        }
    }
}

pub(crate) async fn json(
    path: &Path,
    args: &[&str],
    workspace: &AgentPath,
) -> Result<Value, String> {
    json_within(path, args, workspace, TIMEOUT).await
}

pub(crate) async fn json_within(
    path: &Path,
    args: &[&str],
    workspace: &AgentPath,
    limit: Duration,
) -> Result<Value, String> {
    serde_json::from_str(&text_within(path, args, workspace, limit).await?)
        .map_err(|_| "The Agent did not return the expected JSON listing.".into())
}

/// Said of a listing left to finish after its answer was due.
pub(crate) const STILL_REFRESHING: &str =
    "The Agent is still refreshing what this lists. Refresh in a moment.";

type Finishing = tokio::sync::watch::Receiver<Option<Result<Value, String>>>;
/// The listings still running, by what was asked: a read that comes while one
/// runs waits for that one instead of starting another beside it.
static FINISHING: LazyLock<Mutex<HashMap<String, Finishing>>> = LazyLock::new(Mutex::default);

/// A listing that may first refresh what it lists. Codex 0.160.0's `plugin
/// list` fetches its remote catalog when its copy is old (24 s measured on
/// 2026-10-06, 0.4 s after). Stopped at `TIMEOUT` each time, it never
/// finished refreshing, and the page said "timed out" for good. So it is
/// answered by `TIMEOUT` like any other, and one not done by then is left to
/// finish, for `finish` at most, with the next read finding it refreshed.
pub(crate) async fn json_finishing(
    path: &Path,
    args: &[&str],
    workspace: &AgentPath,
    finish: Duration,
) -> Result<Value, String> {
    json_finishing_by(path, args, workspace, TIMEOUT, finish).await
}

async fn json_finishing_by(
    path: &Path,
    args: &[&str],
    workspace: &AgentPath,
    answer_by: Duration,
    finish: Duration,
) -> Result<Value, String> {
    let key = format!(
        "{}\0{}\0{}",
        path.display(),
        args.join("\0"),
        workspace.as_str()
    );
    let mut finished = {
        let mut running = FINISHING.lock().unwrap_or_else(|held| held.into_inner());
        match running.get(&key) {
            Some(running) => running.clone(),
            None => {
                let (answer, finished) = tokio::sync::watch::channel(None);
                running.insert(key.clone(), finished.clone());
                let (path, workspace) = (path.to_owned(), workspace.clone());
                let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
                tokio::spawn(async move {
                    let args: Vec<&str> = args.iter().map(String::as_str).collect();
                    let result = json_within(&path, &args, &workspace, finish).await;
                    FINISHING
                        .lock()
                        .unwrap_or_else(|held| held.into_inner())
                        .remove(&key);
                    let _ = answer.send(Some(result));
                });
                finished
            }
        }
    };
    match tokio::time::timeout(answer_by, finished.wait_for(Option::is_some)).await {
        Ok(Ok(result)) => result
            .clone()
            .unwrap_or_else(|| Err("The Agent's listing timed out.".into())),
        Ok(Err(_)) => Err("The Agent's listing timed out.".into()),
        Err(_) => Err(STILL_REFRESHING.into()),
    }
}

pub(crate) async fn rpc_call(
    rpc: &RpcClient,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    rpc_call_within(rpc, method, params, TIMEOUT).await
}

pub(crate) async fn rpc_call_within(
    rpc: &RpcClient,
    method: &str,
    params: Value,
    limit: Duration,
) -> Result<Value, String> {
    tokio::time::timeout(limit, rpc.call(method, params))
        .await
        .map_err(|_| "The Agent's listing timed out.".to_owned())?
        .map_err(|_| {
            "The Agent could not provide this listing through its current interface.".into()
        })
}

pub(crate) struct CodexProbe {
    pub(crate) rpc: RpcClient,
    _child: Probe,
    pump: JoinHandle<()>,
}
impl CodexProbe {
    pub(crate) async fn start(path: &Path, workspace: &AgentPath) -> Result<Self, String> {
        Self::open(path, workspace, None).await
    }

    /// Keep one process-scoped notification, even if it arrives before its
    /// request's response.
    pub(crate) async fn start_observing(
        path: &Path,
        workspace: &AgentPath,
        method: &'static str,
    ) -> Result<(Self, oneshot::Receiver<Value>), String> {
        let (send, receive) = oneshot::channel();
        let probe = Self::open(path, workspace, Some((method, send))).await?;
        Ok((probe, receive))
    }

    async fn open(
        path: &Path,
        workspace: &AgentPath,
        mut observation: Option<(&'static str, oneshot::Sender<Value>)>,
    ) -> Result<Self, String> {
        let mut child = Probe::spawn(path, &["app-server", "--stdio"], workspace)?;
        let (rpc, mut inbox) = connect_rpc_allow_missing_version(
            child.0.stdout().ok_or("Missing listing output")?,
            child.0.stdin().ok_or("Missing listing input")?,
        );
        let callback = rpc.clone();
        let pump = tokio::spawn(async move {
            while let Some(message) = inbox.recv().await {
                match message {
                    RpcInbound::Request(request) => {
                        let _ = callback
                            .respond_error(
                                request.id,
                                -32601,
                                "This Codex process takes no callbacks",
                            )
                            .await;
                    }
                    RpcInbound::Notification(note)
                        if observation
                            .as_ref()
                            .is_some_and(|(method, _)| note.method == *method) =>
                    {
                        if let Some((_, send)) = observation.take() {
                            let _ = send.send(note.params);
                        }
                    }
                    _ => {}
                }
            }
        });
        let probe = Self {
            rpc,
            _child: child,
            pump,
        };
        rpc_call(
            &probe.rpc,
            "initialize",
            json!({
                "clientInfo":{"name":"synchord-extensions","version":env!("CARGO_PKG_VERSION")},
                "capabilities":{"experimentalApi":true,"requestAttestation":false}
            }),
        )
        .await?;
        probe
            .rpc
            .notify("initialized", json!({}))
            .await
            .map_err(|_| "Could not initialize the listing interface.")?;
        Ok(probe)
    }
}
impl Drop for CodexProbe {
    fn drop(&mut self) {
        self.pump.abort();
    }
}

/// Claude Code over its control protocol, without a prompt or a persistent
/// session, for a listing, a sign-in or a sign-out. The normal MCP
/// configuration is intentional, matching native conversations: these are
/// what the page lists and signs in to. Hooks are off and the commands
/// settings name for credentials are blanked (`claude_settings::PROBE_LAYER`):
/// none of these calls a model.
pub(super) const CLAUDE_ARGS: [&str; 9] = [
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--no-session-persistence",
    "--settings",
    crate::claude_settings::PROBE_LAYER,
];

/// What a listing asks of Claude Code: its `initialize`, its servers' status
/// and its settings, these as the person's own layers give them.
pub(crate) async fn claude(
    path: &Path,
    workspace: &AgentPath,
) -> Result<(Value, Result<Value, String>, Result<Value, String>), String> {
    let mut probe = Probe::spawn(path, &CLAUDE_ARGS, workspace)?;
    let mut stdin = probe.0.stdin().ok_or("Missing listing input")?;
    let mut stdout = BufReader::new(probe.0.stdout().ok_or("Missing listing output")?);
    let initialized = claude_control(&mut stdin, &mut stdout, "initialize").await?;
    // Servers connect after `initialize` answers; one still connecting is
    // asked about again for a moment, so that a remote server waiting for
    // its sign-in says so rather than "pending".
    let deadline = tokio::time::Instant::now() + SETTLE;
    let mut asked = 0_u32;
    let mcp = loop {
        asked += 1;
        let mcp = claude_request(
            &mut stdin,
            &mut stdout,
            &format!("mcp_status-{asked}"),
            json!({"subtype": "mcp_status"}),
        )
        .await;
        let connecting = mcp.as_ref().is_ok_and(|status| {
            status["mcpServers"]
                .as_array()
                .is_some_and(|servers| servers.iter().any(|server| server["status"] == "pending"))
        });
        if !connecting || tokio::time::Instant::now() >= deadline {
            break mcp;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    let settings = claude_control(&mut stdin, &mut stdout, "get_settings")
        .await
        .map(crate::claude_settings::without_probe_layer);
    Ok((initialized, mcp, settings))
}

/// How long a listing waits for Claude Code's servers to finish connecting.
const SETTLE: Duration = Duration::from_secs(4);

async fn claude_control(
    stdin: &mut ChildStdin,
    stdout: &mut BufReader<ChildStdout>,
    subtype: &str,
) -> Result<Value, String> {
    claude_request(stdin, stdout, subtype, json!({ "subtype": subtype })).await
}

/// One control request, under the caller's id, answered before `TIMEOUT`.
pub(super) async fn claude_request(
    stdin: &mut ChildStdin,
    stdout: &mut BufReader<ChildStdout>,
    id: &str,
    request: Value,
) -> Result<Value, String> {
    tokio::time::timeout(TIMEOUT, async {
        let mut bytes = 0;
            let request = json!({"type":"control_request","request_id":id,"request":request});
            stdin.write_all(format!("{request}\n").as_bytes()).await.map_err(|_| "Could not request the listing.")?;
            loop {
                let mut line = Vec::new();
                (&mut *stdout).take((OUTPUT_LIMIT.saturating_sub(bytes) + 1) as u64)
                    .read_until(b'\n', &mut line).await.map_err(|_| "Could not read the listing.")?;
                bytes += line.len();
                if bytes > OUTPUT_LIMIT { return Err("The Agent's listing exceeded the read limit.".to_owned()); }
                if line.is_empty() { return Err("The Agent closed its listing interface.".to_owned()); }
                let frame: Value = serde_json::from_slice(&line).map_err(|_| "Invalid listing response.")?;
                if frame["type"] == "control_request" {
                    // Listing must not acquire approvals, execute hooks on the
                    // user's behalf, or wait for a callback it cannot answer.
                    let response = json!({"type":"control_response","response":{"subtype":"error","request_id":frame["request_id"],"error":"Read-only extension inventory"}});
                    stdin.write_all(format!("{response}\n").as_bytes()).await.map_err(|_| "Could not decline a listing callback.")?;
                }
                if frame["type"] == "control_response" && frame["response"]["request_id"] == id {
                    if frame["response"]["subtype"] != "success" { return Err("Claude Code could not provide this listing.".to_owned()); }
                    return Ok(frame["response"]["response"].clone());
                }
            }
    }).await.map_err(|_| "Claude Code's listing timed out.".to_owned())?
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::process_tree::testing::executable;

    /// A listing that takes a while the first time, as one refreshing a
    /// catalog behind it does, and is quick once that is done.
    #[tokio::test]
    async fn a_listing_still_refreshing_is_left_to_finish_and_is_there_for_the_next_read() {
        let folder = tempfile::tempdir().unwrap();
        let cli = folder.path().join("cli");
        executable(
            &cli,
            "#!/bin/sh\necho run >> runs\n[ -e refreshed ] || { while [ ! -e release ]; do sleep 0.01; done; touch refreshed; }\necho '{\"installed\": [1]}'\n",
        );
        let workspace = AgentPath::new(folder.path().to_str().unwrap()).unwrap();
        let runs = || {
            std::fs::read_to_string(folder.path().join("runs"))
                .unwrap_or_default()
                .lines()
                .count()
        };
        let read = |answer_by: u64| {
            let (cli, workspace) = (cli.clone(), workspace.clone());
            async move {
                json_finishing_by(
                    &cli,
                    &["list"],
                    &workspace,
                    Duration::from_millis(answer_by),
                    Duration::from_secs(10),
                )
                .await
            }
        };

        // Not done when its answer is due: said so, and not stopped.
        assert_eq!(read(20).await, Err(STILL_REFRESHING.to_owned()));
        tokio::time::timeout(Duration::from_secs(10), async {
            while runs() == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the first listing command started");
        assert!(!folder.path().join("refreshed").exists());
        // A read meanwhile waits for the one running rather than starting another.
        let mut waiting = std::pin::pin!(read(10_000));
        tokio::select! {
            biased;
            result = &mut waiting => panic!("finished before release: {result:?}"),
            () = tokio::task::yield_now() => {}
        }
        std::fs::write(folder.path().join("release"), "").unwrap();
        assert_eq!(waiting.await, Ok(json!({"installed": [1]})));
        assert!(folder.path().join("refreshed").exists());
        assert_eq!(runs(), 1);
        // Refreshed, so the next is quick.
        assert_eq!(read(10_000).await, Ok(json!({"installed": [1]})));
        assert_eq!(runs(), 2);
        assert!(
            FINISHING
                .lock()
                .unwrap()
                .keys()
                .all(|key| !key.starts_with(cli.to_str().unwrap()))
        );
    }

    /// One that never finishes is stopped at its own limit, and the next read
    /// starts again.
    #[tokio::test]
    async fn a_listing_that_never_finishes_is_stopped_at_its_limit() {
        let folder = tempfile::tempdir().unwrap();
        let cli = folder.path().join("cli");
        executable(&cli, "#!/bin/sh\necho run >> runs\nsleep 30\n");
        let workspace = AgentPath::new(folder.path().to_str().unwrap()).unwrap();
        let read = |answer_by: u64, finish: u64| {
            let (cli, workspace) = (cli.clone(), workspace.clone());
            async move {
                json_finishing_by(
                    &cli,
                    &["list"],
                    &workspace,
                    Duration::from_millis(answer_by),
                    Duration::from_millis(finish),
                )
                .await
            }
        };
        // Its answer is due well before the run's own limit, with room for a
        // loaded machine to pause between setting the deadline and polling it.
        let mut first = std::pin::pin!(read(400, 800));
        let mut second = std::pin::pin!(read(10_000, 800));
        tokio::select! {
            biased;
            result = &mut first => panic!("finished immediately: {result:?}"),
            result = &mut second => panic!("finished immediately: {result:?}"),
            () = tokio::task::yield_now() => {}
        }
        assert_eq!(first.await, Err(STILL_REFRESHING.to_owned()));
        // Its own limit has passed by the time this one's answer is due.
        assert_eq!(
            second.await,
            Err("The Agent's listing timed out.".to_owned())
        );
        assert_eq!(
            std::fs::read_to_string(folder.path().join("runs"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }
}
