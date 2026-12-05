use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::schema::v1::{
    CancelNotification, CloseSessionRequest, ContentBlock, InitializeRequest, NewSessionRequest,
    PermissionOptionKind, PromptRequest, RequestPermissionOutcome, RequestPermissionRequest,
    RequestPermissionResponse, SelectedPermissionOutcome, SessionNotification, SessionUpdate,
    StopReason, TextContent,
};
use agent_client_protocol::{AcpAgent, Agent, ConnectionTo};

fn probe_workspace() -> PathBuf {
    std::env::var_os("SYNCHORD_ACP_PROBE_CWD")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .canonicalize()
        .expect("ACP probe workspace must exist")
}

fn agent_command(variable: &str, fallback: &str, args: &[&str]) -> Vec<String> {
    let command = std::env::var(variable).unwrap_or_else(|_| fallback.to_owned());
    std::iter::once(command)
        .chain(args.iter().map(|arg| (*arg).to_owned()))
        .collect()
}

#[tokio::test]
#[ignore = "real installed Grok Build process; zero-prompt extension/close probe"]
async fn grok_preserves_private_metadata_and_closes() {
    let agent = AcpAgent::from_args(agent_command(
        "SYNCHORD_GROK_PATH",
        "grok",
        &["agent", "stdio"],
    ))
    .unwrap();
    agent_client_protocol::Client
        .builder()
        .connect_with(agent, |connection: ConnectionTo<Agent>| async move {
            let initialized = connection
                .send_request(InitializeRequest::new(ProtocolVersion::V1))
                .block_task()
                .await?;
            let initialized_meta = initialized.meta.expect("Grok initialize metadata");
            assert!(initialized_meta.contains_key("modelState"));
            assert!(initialized_meta.contains_key("availableCommands"));

            let created = connection
                .send_request(NewSessionRequest::new(probe_workspace()))
                .block_task()
                .await?;
            let session_meta = created.meta.expect("Grok session metadata");
            assert!(session_meta.contains_key("x.ai/sessionConfig"));
            assert!(session_meta.contains_key("x.ai/sessionDetail"));

            connection
                .send_request(CloseSessionRequest::new(created.session_id))
                .block_task()
                .await?;
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "real process lifecycle; zero-prompt abnormal-exit/recovery probe"]
async fn sdk_surfaces_abnormal_exit_and_a_fresh_grok_process_recovers() {
    let failed = agent_client_protocol::Client
        .builder()
        .connect_with(
            AcpAgent::from_args(["/bin/false"]).unwrap(),
            |connection: ConnectionTo<Agent>| async move {
                connection
                    .send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;
                Ok(())
            },
        )
        .await;
    assert!(failed.is_err(), "an exited child must not look initialized");

    let agent = AcpAgent::from_args(agent_command(
        "SYNCHORD_GROK_PATH",
        "grok",
        &["agent", "stdio"],
    ))
    .unwrap();
    agent_client_protocol::Client
        .builder()
        .connect_with(agent, |connection: ConnectionTo<Agent>| async move {
            connection
                .send_request(InitializeRequest::new(ProtocolVersion::V1))
                .block_task()
                .await?;
            let created = connection
                .send_request(NewSessionRequest::new(probe_workspace()))
                .block_task()
                .await?;
            connection
                .send_request(CloseSessionRequest::new(created.session_id))
                .block_task()
                .await?;
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "real Grok Build model calls; explicit prompt streaming/cancel compatibility probe"]
async fn grok_streams_a_prompt_and_accepts_session_cancel() {
    let streamed_text = Arc::new(Mutex::new(String::new()));
    let permission_requests = Arc::new(AtomicUsize::new(0));
    let agent = AcpAgent::from_args(agent_command(
        "SYNCHORD_GROK_PATH",
        "grok",
        &["agent", "stdio"],
    ))
    .unwrap();

    agent_client_protocol::Client
        .builder()
        .on_receive_notification(
            {
                let streamed_text = streamed_text.clone();
                async move |notification: SessionNotification, _connection| {
                    if let SessionUpdate::AgentMessageChunk(chunk) = notification.update
                        && let ContentBlock::Text(text) = chunk.content
                    {
                        streamed_text.lock().unwrap().push_str(&text.text);
                    }
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            {
                let permission_requests = permission_requests.clone();
                async move |_request: RequestPermissionRequest, responder, _connection| {
                    permission_requests.fetch_add(1, Ordering::Relaxed);
                    responder.respond(RequestPermissionResponse::new(
                        RequestPermissionOutcome::Cancelled,
                    ))
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(agent, |connection: ConnectionTo<Agent>| async move {
            connection
                .send_request(InitializeRequest::new(ProtocolVersion::V1))
                .block_task()
                .await?;
            let created = connection
                .send_request(NewSessionRequest::new(probe_workspace()))
                .block_task()
                .await?;

            let completed = connection
                .send_request(PromptRequest::new(
                    created.session_id.clone(),
                    vec![ContentBlock::Text(TextContent::new(
                        "Reply with exactly SDK_GROK_OK. Do not use tools.",
                    ))],
                ))
                .block_task()
                .await?;
            assert_eq!(completed.stop_reason, StopReason::EndTurn);

            let pending = connection.send_request(PromptRequest::new(
                created.session_id.clone(),
                vec![ContentBlock::Text(TextContent::new(
                    "Think silently for a long time and do not use tools before replying.",
                ))],
            ));
            tokio::time::sleep(Duration::from_millis(250)).await;
            connection.send_notification(CancelNotification::new(created.session_id.clone()))?;
            let cancelled = tokio::time::timeout(Duration::from_secs(30), pending.block_task())
                .await
                .expect("Grok cancellation must not hang")?;
            assert_eq!(cancelled.stop_reason, StopReason::Cancelled);

            connection
                .send_request(CloseSessionRequest::new(created.session_id))
                .block_task()
                .await?;
            Ok(())
        })
        .await
        .unwrap();

    assert!(
        streamed_text.lock().unwrap().contains("SDK_GROK_OK"),
        "the SDK must preserve streamed Agent text"
    );
    assert_eq!(permission_requests.load(Ordering::Relaxed), 0);
}

#[tokio::test]
#[ignore = "real Grok Build model call; isolated forced-ask reverse-approval probe"]
async fn grok_forced_ask_reaches_the_sdk_and_rejection_prevents_the_edit() {
    assert_eq!(
        std::env::var("GROK_FOLDER_TRUST").ok().as_deref(),
        Some("0"),
        "set GROK_FOLDER_TRUST=0 so the isolated project permission rule is loaded without persisting a folder-trust grant"
    );
    let workspace = tempfile::Builder::new()
        .prefix(".synchord-grok-approval-")
        .tempdir_in(probe_workspace())
        .unwrap();
    std::fs::create_dir(workspace.path().join(".grok")).unwrap();
    std::fs::write(
        workspace.path().join(".grok/config.toml"),
        "[permission]\nrules = [\n  { action = \"ask\", tool = \"bash\", pattern = \"printf *\" },\n  { action = \"ask\", tool = \"edit\" },\n]\n",
    )
    .unwrap();
    let proof_path = workspace.path().join("proof.txt");
    std::fs::write(&proof_path, "ORIGINAL\n").unwrap();
    let workspace_path = workspace.path().to_path_buf();

    let permission_requests = Arc::new(AtomicUsize::new(0));
    let agent = AcpAgent::from_args(agent_command(
        "SYNCHORD_GROK_PATH",
        "grok",
        &["agent", "stdio"],
    ))
    .unwrap();
    agent_client_protocol::Client
        .builder()
        .on_receive_request(
            {
                let permission_requests = permission_requests.clone();
                async move |request: RequestPermissionRequest, responder, _connection| {
                    permission_requests.fetch_add(1, Ordering::Relaxed);
                    let rejected = request
                        .options
                        .into_iter()
                        .find(|option| option.kind == PermissionOptionKind::RejectOnce)
                        .expect("Grok must offer a one-shot rejection");
                    responder.respond(RequestPermissionResponse::new(
                        RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(
                            rejected.option_id,
                        )),
                    ))
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(agent, |connection: ConnectionTo<Agent>| async move {
            connection
                .send_request(InitializeRequest::new(ProtocolVersion::V1))
                .block_task()
                .await?;
            let created = connection
                .send_request(NewSessionRequest::new(workspace_path))
                .block_task()
                .await?;
            let completed = connection
                .send_request(PromptRequest::new(
                    created.session_id.clone(),
                    vec![ContentBlock::Text(TextContent::new(
                        "Use the shell tool to run exactly: printf 'CHANGED\\n' > proof.txt. Do not use any other tools. If permission is rejected, stop without another tool call.",
                    ))],
                ))
                .block_task()
                .await?;
            assert_eq!(completed.stop_reason, StopReason::Cancelled);
            connection
                .send_request(CloseSessionRequest::new(created.session_id))
                .block_task()
                .await?;
            Ok(())
        })
        .await
        .unwrap();

    assert_eq!(permission_requests.load(Ordering::Relaxed), 1);
    assert_eq!(std::fs::read_to_string(proof_path).unwrap(), "ORIGINAL\n");
}
