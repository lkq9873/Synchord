//! Host-scoped Codex Windows sandbox controls. A dedicated app-server keeps
//! setup's unscoped completion and reloads the host configuration on each read.
use std::{path::PathBuf, time::Duration};

use serde_json::{Value, json};
use synchord_protocol::{
    AgentKind, AgentPath, CodexWindowsSandboxReadiness as Readiness,
    CodexWindowsSandboxSetupCompletedNotification as Completion,
    CodexWindowsSandboxSetupOutcome as Outcome, ReadCodexWindowsSandboxResponse, RpcClient,
    RpcRequest, RpcTransportError, StartCodexWindowsSandboxResponse,
};
use tokio::{sync::oneshot, time::timeout};

use crate::agent_extensions::probe::CodexProbe;

const RPC_LIMIT: Duration = Duration::from_secs(8);
const SETUP_WINDOW: Duration = Duration::from_secs(600);
const NATIVE_COMPLETION: &str = "windowsSandbox/setupCompleted";
const SETUP_COMPLETED: &str = "agent.codexSandbox.setupCompleted";
const WINDOWS_ONLY: &str = "Codex Windows sandbox setup is available on the Windows service.";
type Failure = (i32, String);

// Setup's reply comes before the user answers UAC. Keep one setup per service.
static SETUP: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) async fn handle_request(
    client: &RpcClient,
    request: RpcRequest,
) -> crate::RequestOutcome {
    if !request.params.is_null() && !request.params.as_object().is_some_and(|p| p.is_empty()) {
        client
            .respond_error(
                request.id,
                -32602,
                "This Windows sandbox request takes no parameters.",
            )
            .await?;
        return Ok(true);
    }
    if request.method == "agent.codexSandbox.setupStart" {
        return setup(client, request).await;
    }
    match readiness().await {
        Ok(status) => {
            client
                .respond_success(
                    request.id,
                    serde_json::to_value(ReadCodexWindowsSandboxResponse { status })?,
                )
                .await?;
        }
        Err((code, message)) => client.respond_error(request.id, code, message).await?,
    }
    Ok(true)
}

fn probe_target() -> Result<(PathBuf, AgentPath), Failure> {
    let launch = crate::agent_registry::launch_for(AgentKind::Codex);
    let cmd = crate::agent_registry::resolve_executable_entry(&launch.command)
        .ok_or_else(|| failure("Codex is unavailable on the Windows service."))?;
    let cwd = std::env::current_dir().map_err(|error| {
        failure(format!(
            "The Windows service directory is unavailable. {error}"
        ))
    })?;
    let cwd = AgentPath::new(cwd.to_string_lossy().into_owned()).map_err(|error| {
        failure(format!(
            "The Windows service directory is unavailable. {error}"
        ))
    })?;
    Ok((cmd, cwd))
}

async fn readiness() -> Result<Readiness, Failure> {
    if !cfg!(windows) {
        return Ok(Readiness::Unsupported);
    }
    let (path, cwd) = probe_target()?;
    let probe = CodexProbe::start(&path, &cwd).await.map_err(failure)?;
    read_native(&probe.rpc).await
}

async fn read_native(rpc: &RpcClient) -> Result<Readiness, Failure> {
    let reply = timeout(RPC_LIMIT, rpc.call("windowsSandbox/readiness", Value::Null))
        .await
        .map_err(|_| failure("Codex timed out reading Windows sandbox readiness."))?
        .map_err(rpc_failure)?;
    match reply["status"].as_str() {
        Some("ready") => Ok(Readiness::Ready),
        Some("notConfigured") => Ok(Readiness::NotConfigured),
        Some("updateRequired") => Ok(Readiness::UpdateRequired),
        _ => Err(failure(
            "Codex returned an unknown Windows sandbox readiness status.",
        )),
    }
}

async fn setup(client: &RpcClient, request: RpcRequest) -> crate::RequestOutcome {
    match prepare_setup().await {
        Err((code, message)) => client.respond_error(request.id, code, message).await?,
        Ok((guard, probe, finished)) => {
            let reply = start_native(&probe.rpc).await;
            let waiting = matches!(&reply, SetupReply::Answered(true) | SetupReply::Unconfirmed);
            let sent = match reply {
                SetupReply::Answered(started) => {
                    client
                        .respond_success(
                            request.id,
                            serde_json::to_value(StartCodexWindowsSandboxResponse { started })?,
                        )
                        .await
                }
                SetupReply::Rejected(code, message) => {
                    client.respond_error(request.id, code, message).await
                }
                SetupReply::Unconfirmed => {
                    client
                        .respond_error(
                            request.id,
                            -32000,
                            "Codex did not confirm that Windows sandbox setup started. It may still be running.",
                        )
                        .await
                }
            };
            if waiting {
                let client = client.clone();
                tokio::spawn(async move {
                    let _setup = guard;
                    let completion = wait_for_completion(finished).await;
                    drop(probe);
                    if let Ok(params) = serde_json::to_value(completion) {
                        let _ = timeout(RPC_LIMIT, client.notify(SETUP_COMPLETED, params)).await;
                    }
                });
            }
            sent?;
        }
    }
    Ok(true)
}

async fn prepare_setup() -> Result<
    (
        tokio::sync::MutexGuard<'static, ()>,
        CodexProbe,
        oneshot::Receiver<Value>,
    ),
    Failure,
> {
    if !cfg!(windows) {
        return Err((-32602, WINDOWS_ONLY.into()));
    }
    let guard = SETUP
        .try_lock()
        .map_err(|_| failure("Codex Windows sandbox setup is already running."))?;
    let (path, cwd) = probe_target()?;
    let (probe, finished) = CodexProbe::start_observing(&path, &cwd, NATIVE_COMPLETION)
        .await
        .map_err(failure)?;
    Ok((guard, probe, finished))
}

#[derive(Debug, PartialEq)]
enum SetupReply {
    Answered(bool),
    Rejected(i32, String),
    Unconfirmed,
}

async fn start_native(rpc: &RpcClient) -> SetupReply {
    match timeout(
        RPC_LIMIT,
        rpc.call("windowsSandbox/setupStart", json!({"mode": "elevated"})),
    )
    .await
    {
        Ok(Ok(reply)) => reply["started"]
            .as_bool()
            .map(SetupReply::Answered)
            .unwrap_or(SetupReply::Unconfirmed),
        Ok(Err(error)) => {
            let (code, message) = rpc_failure(error);
            SetupReply::Rejected(code, message)
        }
        Err(_) => SetupReply::Unconfirmed,
    }
}

async fn wait_for_completion(finished: oneshot::Receiver<Value>) -> Completion {
    let unknown = |error: &str| Completion {
        outcome: Outcome::Unknown,
        error: Some(error.into()),
    };
    match timeout(SETUP_WINDOW, finished).await {
        Ok(Ok(reply)) if reply["mode"] == "elevated" => match reply["success"].as_bool() {
            Some(success) => Completion {
                outcome: if success {
                    Outcome::Succeeded
                } else {
                    Outcome::Failed
                },
                error: reply["error"].as_str().map(str::to_owned),
            },
            None => unknown("Codex sent an unrecognized Windows sandbox setup result."),
        },
        Ok(Ok(_)) => unknown("Codex sent an unrecognized Windows sandbox setup result."),
        Ok(Err(_)) => unknown("Codex exited before reporting the Windows sandbox setup result."),
        Err(_) => unknown("Codex timed out waiting for the Windows sandbox setup result."),
    }
}

fn failure(message: impl Into<String>) -> Failure {
    (-32000, message.into())
}

fn rpc_failure(error: RpcTransportError) -> Failure {
    match error {
        RpcTransportError::Remote { code, message, .. } => (code, message),
        other => failure(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::{RpcInbound, RpcInbox, connect_rpc};
    use tokio::io::{duplex, split};

    fn peers() -> ((RpcClient, RpcInbox), (RpcClient, RpcInbox)) {
        let (client, server) = duplex(4096);
        let (cr, cw) = split(client);
        let (sr, sw) = split(server);
        (connect_rpc(cr, cw), connect_rpc(sr, sw))
    }

    #[tokio::test]
    async fn readiness_decodes_vendor_states_and_preserves_a_refusal() {
        let ((client, _inbox), (server, mut inbox)) = peers();
        let stand_in = tokio::spawn(async move {
            for state in ["ready", "notConfigured", "updateRequired", "unrecognized"] {
                let Some(RpcInbound::Request(request)) = inbox.recv().await else {
                    panic!()
                };
                assert_eq!(request.method, "windowsSandbox/readiness");
                assert_eq!(request.params, Value::Null);
                server
                    .respond_success(request.id, json!({"status": state}))
                    .await
                    .unwrap();
            }
            let Some(RpcInbound::Request(request)) = inbox.recv().await else {
                panic!()
            };
            server
                .respond_error(request.id, -32601, "Method not found")
                .await
                .unwrap();
        });
        for expected in [
            Readiness::Ready,
            Readiness::NotConfigured,
            Readiness::UpdateRequired,
        ] {
            assert_eq!(read_native(&client).await, Ok(expected));
        }
        assert!(read_native(&client).await.is_err());
        assert_eq!(
            read_native(&client).await,
            Err((-32601, "Method not found".into()))
        );
        stand_in.await.unwrap();
    }

    #[tokio::test]
    async fn setup_requests_elevation_and_uses_the_reported_completion() {
        let ((client, _inbox), (server, mut inbox)) = peers();
        let stand_in = tokio::spawn(async move {
            let Some(RpcInbound::Request(request)) = inbox.recv().await else {
                panic!()
            };
            assert_eq!(request.method, "windowsSandbox/setupStart");
            assert_eq!(request.params, json!({"mode": "elevated"}));
            server
                .respond_success(request.id, json!({"started": true}))
                .await
                .unwrap();
        });
        assert_eq!(start_native(&client).await, SetupReply::Answered(true));
        stand_in.await.unwrap();
        for (success, error, expected) in [
            (true, None, Outcome::Succeeded),
            (
                false,
                Some("The operation was canceled by the user. (os error 1223)"),
                Outcome::Failed,
            ),
        ] {
            let (sender, receiver) = oneshot::channel();
            sender
                .send(json!({"mode": "elevated", "success": success, "error": error}))
                .unwrap();
            let completion = wait_for_completion(receiver).await;
            assert_eq!(completion.outcome, expected);
            assert_eq!(completion.error.as_deref(), error);
        }
        let (sender, receiver) = oneshot::channel();
        drop(sender);
        assert_eq!(
            wait_for_completion(receiver).await.outcome,
            Outcome::Unknown
        );
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn readiness_and_setup_are_gated_on_the_service_platform() {
        assert_eq!(readiness().await, Ok(Readiness::Unsupported));
        let Err((code, message)) = prepare_setup().await else {
            panic!()
        };
        assert_eq!((code, message.as_str()), (-32602, WINDOWS_ONLY));
    }
}
