use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use std::time::Instant;

use serde_json::{Value, json};
use synchord_protocol::{
    AgentAuthActionId, AgentKind, AgentPath, AgentdInitializeResponse, ApprovalRequest,
    ApprovalResponse, CancelTurnParams, CancelTurnResponse, CheckAgentsHealthResponse,
    CloseSessionParams, CloseSessionResponse, CloseTerminalParams, CloseTerminalResponse,
    CreateSessionParams, CreateSessionResponse, GetDurableStateResponse, GetGitStatusParams,
    GetGitStatusResponse, InspectWorkspacePathsParams, InspectWorkspacePathsResponse,
    ListAgentsResponse, ListWorkspaceDirectoryParams, ListWorkspaceDirectoryResponse,
    METHOD_NOT_FOUND, OpenSessionParams, OpenTerminalParams, OpenTerminalResponse, PingParams,
    PingResponse, ReadGitDiffParams, ReadGitDiffResponse, ReadSessionEventsParams,
    ReadSessionEventsResponse, ReadWorkspaceFileParams, ReadWorkspaceFileResponse,
    ReadWorkspaceImageParams, ReadWorkspaceImageResponse, RelPath, RpcClient, RpcInbound,
    RpcTransportError, SearchWorkspaceFilesParams, SearchWorkspaceFilesResponse,
    SessionConfigValue, SessionEventKind, SessionEventNotification, SessionSnapshot,
    SetSessionConfigOptionParams, SetSessionConfigOptionResponse, ShutdownResponse, SnapshotParams,
    StartAgentAuthParams, StartAgentAuthResponse, StartTurnParams, StartTurnResponse,
    SteerTurnParams, SteerTurnResponse, TerminalExitNotification, TerminalOutputNotification,
    TerminalOwner, TerminalProfile, WriteTerminalParams, WriteTerminalResponse, connect_rpc,
};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::time::timeout;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let config = parse_args()?;
    // Both of these own their own process wiring and must not start the shared
    // agentd connection below: the stub *is* the Agent, and the probe measures
    // agentd through an inbox that does not print or backpressure.
    if config.acp_agent_stub {
        return run_acp_agent_stub(
            config.stub_chunks,
            config.stub_chunk_bytes,
            config.stub_chunk_delay_us,
            config.stub_flush_every,
        )
        .await;
    }
    if config.throughput_probe {
        return run_throughput_probe(
            config.stub_chunks,
            config.stub_chunk_bytes,
            config.stub_chunk_delay_us,
            config.stub_flush_every,
            config.probe_drain_delay_us,
            config.throughput_sessions,
        )
        .await;
    }
    let agentd_path = match std::env::var_os("AGENTD_PATH") {
        Some(path) => path.into(),
        None => std::env::current_exe()?.with_file_name("agentd"),
    };
    let mut child = Command::new(agentd_path)
        .arg("--stdio")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let child_stdin = child.stdin.take().ok_or("agentd stdin was not piped")?;
    let child_stdout = child.stdout.take().ok_or("agentd stdout was not piped")?;
    let child_stderr = child.stderr.take().ok_or("agentd stderr was not piped")?;

    let stderr_task = tokio::spawn(async move {
        let mut lines = BufReader::new(child_stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            eprintln!("[agentd] {line}");
        }
    });

    let (client, mut inbox) = connect_rpc(child_stdout, child_stdin);
    let (event_sender, mut event_receiver) = mpsc::channel(128);
    let (terminal_sender, mut terminal_receiver) = mpsc::channel(128);
    let approval_answered = Arc::new(AtomicBool::new(false));
    let handler_approval_answered = Arc::clone(&approval_answered);
    let approve = config.approve;
    let hold_approval = config.hold_approval;
    let responder = client.clone();
    let inbound_task = tokio::spawn(async move {
        while let Some(inbound) = inbox.recv().await {
            match inbound {
                RpcInbound::Request(request) if request.method == "client.ping" => {
                    let params: PingParams = serde_json::from_value(request.params)?;
                    responder
                        .respond_success(
                            request.id,
                            serde_json::to_value(PingResponse { pong: params.nonce })?,
                        )
                        .await?;
                }
                RpcInbound::Request(request) if request.method == "approval.request" => {
                    let approval: ApprovalRequest = serde_json::from_value(request.params)?;
                    if hold_approval {
                        eprintln!(
                            "holding approval {} without a response",
                            approval.approval_id
                        );
                        continue;
                    }
                    let option_id = if approve {
                        let option_id = chosen_approval_option(&approval.options);
                        eprintln!(
                            "answering approval {} with {option_id:?}",
                            approval.approval_id
                        );
                        option_id
                    } else {
                        None
                    };
                    responder
                        .respond_success(
                            request.id,
                            serde_json::to_value(ApprovalResponse {
                                option_id,
                                feedback: None,
                            })?,
                        )
                        .await?;
                    handler_approval_answered.store(true, Ordering::Relaxed);
                }
                RpcInbound::Request(request) => {
                    responder
                        .respond_error(
                            request.id,
                            METHOD_NOT_FOUND,
                            format!("client method not found: {}", request.method),
                        )
                        .await?;
                }
                RpcInbound::Notification(notification)
                    if notification.method == "session.event" =>
                {
                    let notification: SessionEventNotification =
                        serde_json::from_value(notification.params)?;
                    match &notification.event.event {
                        SessionEventKind::Unknown { name, .. } => {
                            eprintln!("event seq={} Unknown({name})", notification.event.seq);
                        }
                        event => eprintln!("event seq={} {event:?}", notification.event.seq),
                    }
                    event_sender.send(notification.event).await?;
                }
                RpcInbound::Notification(notification)
                    if notification.method == "terminal.output" =>
                {
                    terminal_sender
                        .send(TerminalProbeEvent::Output(serde_json::from_value(
                            notification.params,
                        )?))
                        .await?;
                }
                RpcInbound::Notification(notification)
                    if notification.method == "terminal.exit" =>
                {
                    terminal_sender
                        .send(TerminalProbeEvent::Exit(serde_json::from_value(
                            notification.params,
                        )?))
                        .await?;
                }
                RpcInbound::Notification(notification) => {
                    eprintln!(
                        "notification {}: {}",
                        notification.method, notification.params
                    );
                }
                RpcInbound::ProtocolError(error) => {
                    eprintln!("protocol error from agentd: {error}");
                }
            }
        }
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    });

    let initialize: AgentdInitializeResponse =
        serde_json::from_value(rpc_call(&client, "agentd.initialize", json!({})).await?)?;
    if initialize.protocol_version != synchord_protocol::PROTOCOL_VERSION {
        return Err("agentd protocol version mismatch".into());
    }
    let discovered: ListAgentsResponse =
        serde_json::from_value(rpc_call(&client, "agent.list", json!({})).await?)?;
    if !config.health_probe
        && !discovered
            .agents
            .iter()
            .any(|agent| agent.id == config.agent && agent.available)
    {
        return Err("selected agent was not discovered as available".into());
    }
    let concurrency_result = if config.concurrency_probe {
        let health_client = client.clone();
        let health =
            tokio::spawn(async move { rpc_call(&health_client, "agent.health", json!({})).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        let started = Instant::now();
        let concurrent_initialize = timeout(
            Duration::from_secs(2),
            rpc_call(&client, "agentd.initialize", json!({})),
        )
        .await
        .map_err(|_| "agentd.initialize was blocked behind agent.health")??;
        let concurrent_initialize: AgentdInitializeResponse =
            serde_json::from_value(concurrent_initialize)?;
        let initialize_ms = started.elapsed().as_millis();
        let health = timeout(Duration::from_secs(20), health)
            .await
            .map_err(|_| "concurrent agent.health did not finish within 20 seconds")???;
        let health: CheckAgentsHealthResponse = serde_json::from_value(health)?;
        Some(json!({
            "initializeMs": initialize_ms,
            "protocolVersion": concurrent_initialize.protocol_version,
            "healthAgents": health.agents.len(),
        }))
    } else {
        None
    };
    let health_result = if config.health_probe {
        let health: CheckAgentsHealthResponse =
            serde_json::from_value(rpc_call(&client, "agent.health", json!({})).await?)?;
        Some(health.agents)
    } else {
        None
    };
    verify_unknown_method(&client).await?;
    let probe: PingResponse = serde_json::from_value(
        rpc_call(
            &client,
            "system.probe",
            serde_json::to_value(PingParams {
                nonce: "phase-0".to_owned(),
            })?,
        )
        .await?,
    )?;
    if probe.pong != "phase-0" {
        return Err("bidirectional RPC probe returned the wrong nonce".into());
    }
    let initial_state: GetDurableStateResponse =
        serde_json::from_value(rpc_call(&client, "state.snapshot", json!({})).await?)?;
    let initial_replay = read_durable_events(&client, &initial_state).await?;
    let opened = if config.prompt.is_none()
        && !config.health_probe
        && !config.multi_session_probe
        && config.auth_paste_code.is_none()
    {
        if let Some(saved) = initial_state.sessions.first() {
            let opened: CreateSessionResponse = serde_json::from_value(
                rpc_call(
                    &client,
                    "session.open",
                    serde_json::to_value(OpenSessionParams {
                        session_id: saved.session_id.clone(),
                        // The probe observes recovery; it must never cause a
                        // replacement of the Agent's own conversation.
                        allow_replacement: false,
                        defer_start: false,
                    })?,
                )
                .await?,
            )?;
            Some(json!({
                "openedExisting": opened.opened_existing,
                "nativeResumed": opened.native_resumed,
                "interruptedTurn": opened.interrupted_turn,
                "pendingApprovalsDropped": opened.pending_approvals_dropped,
                "seq": opened.snapshot.seq,
                "runtime": opened.snapshot.runtime,
                "transport": opened.snapshot.transport,
                "configOptions": opened.snapshot.config_options.iter().map(|option| json!({
                    "id": option.id,
                    "currentValue": option.current_value,
                })).collect::<Vec<_>>(),
            }))
        } else {
            None
        }
    } else {
        None
    };

    let live_result = match config.prompt.clone() {
        Some(prompt) => Some(
            run_live_turn(
                &client,
                &mut event_receiver,
                &approval_answered,
                prompt,
                &config,
                child.id(),
            )
            .await?,
        ),
        None => None,
    };
    let workspace_result = if config.workspace_probe {
        Some(run_workspace_probe(&client, &mut terminal_receiver, &config).await?)
    } else {
        None
    };
    let multi_session_result = if config.multi_session_probe {
        let primary_agents = [
            AgentKind::Codex,
            AgentKind::Claude,
            AgentKind::Antigravity,
            AgentKind::Grok,
            AgentKind::Muse,
        ]
        .into_iter()
        .filter(|kind| {
            discovered
                .agents
                .iter()
                .any(|agent| agent.id == *kind && agent.available)
        })
        .collect::<Vec<_>>();
        let probe_agents = if primary_agents.len() == 5 {
            primary_agents
        } else {
            vec![config.agent]
        };
        Some(run_multi_session_probe(&client, &config, &probe_agents).await?)
    } else {
        None
    };
    let auth_paste_code_result = match config.auth_paste_code.as_deref() {
        Some(code) => Some(
            run_auth_paste_code_probe(&client, &mut terminal_receiver, config.agent, code).await?,
        ),
        None => None,
    };
    let durable_state: GetDurableStateResponse =
        serde_json::from_value(rpc_call(&client, "state.snapshot", json!({})).await?)?;
    let final_replay = read_durable_events(&client, &durable_state).await?;

    let shutdown: ShutdownResponse =
        serde_json::from_value(rpc_call(&client, "agentd.shutdown", json!({})).await?)?;
    let status = child.wait().await?;
    inbound_task.await??;
    stderr_task.await?;

    println!(
        "{}",
        serde_json::to_string(&json!({
            "protocolVersion": initialize.protocol_version,
            "agents": discovered.agents,
            "health": health_result,
            "concurrency": concurrency_result,
            "bidirectionalRpc": initialize.capabilities.bidirectional_rpc,
            "probe": probe.pong,
            "unknownMethodHandled": true,
            "initialReplay": initial_replay,
            "opened": opened,
            "finalReplay": final_replay,
            "shutdown": shutdown.shutting_down,
            "agentdExit": status.code(),
            "live": live_result,
            "workspace": workspace_result,
            "multiSession": multi_session_result,
            "authPasteCode": auth_paste_code_result,
            "durableState": durable_state,
        }))?
    );
    Ok(())
}

async fn read_durable_events(
    client: &RpcClient,
    state: &GetDurableStateResponse,
) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
    let mut sessions = serde_json::Map::new();
    for session in &state.sessions {
        let mut after_seq = 0;
        let mut count = 0_usize;
        let mut snapshot_seq = 0;
        let mut compacted_prefix_omitted = false;
        let mut snapshot = None;
        let mut tail = Vec::new();
        loop {
            let page: ReadSessionEventsResponse = serde_json::from_value(
                rpc_call(
                    client,
                    "session.events",
                    serde_json::to_value(ReadSessionEventsParams {
                        session_id: session.session_id.clone(),
                        after_seq,
                        latest_turns: None,
                    })?,
                )
                .await?,
            )?;
            if snapshot.is_none() {
                snapshot_seq = page.snapshot_seq;
                compacted_prefix_omitted = page.compacted_prefix_omitted;
                snapshot = page.snapshot.clone();
            }
            if let Some(last) = page.events.last() {
                after_seq = last.seq;
            }
            let page_len = page.events.len();
            count += page_len;
            tail.extend(page.events);
            if !page.has_more {
                break;
            }
            if page_len == 0 {
                return Err("event replay reported more data without returning progress".into());
            }
        }
        let reconstructed = snapshot.as_ref().map(|current| {
            let mut reconstructed = current.clone();
            reconstructed.apply_events(&tail);
            reconstructed
        });
        sessions.insert(
            session.session_id.to_string(),
            json!({
                "events": count,
                "lastSeq": after_seq.max(snapshot_seq),
                "snapshotSeq": snapshot_seq,
                "compactedPrefixOmitted": compacted_prefix_omitted,
                "reconstructedSeq": reconstructed.as_ref().map(|item| item.seq),
                "reconstructedRuntime": reconstructed.as_ref().map(|item| item.runtime.clone()),
            }),
        );
    }
    Ok(Value::Object(sessions))
}

async fn run_workspace_probe(
    client: &RpcClient,
    terminal_events: &mut mpsc::Receiver<TerminalProbeEvent>,
    config: &Config,
) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
    let workspace = AgentPath::new(std::env::current_dir()?.to_string_lossy().into_owned())?;
    let created: CreateSessionResponse = serde_json::from_value(
        rpc_call(
            client,
            "session.create",
            serde_json::to_value(CreateSessionParams {
                workspace_path: Some(workspace),
                agent: config.agent,
                model: config.model.clone(),
                reasoning_effort: config.reasoning_effort.clone(),
                transport: session_transport(config.agent, config.transport),
                permission_mode: None,
                team: None,
                web_search: None,
                plugin_dir: None,
                start_choices: None,
                tool_restrictions: None,
                append_system_prompt: None,
                codex_project_trust: None,
                project_id: None,
                section_id: None,
                projectless: false,
            })?,
        )
        .await?,
    )?;
    let listing: ListWorkspaceDirectoryResponse = serde_json::from_value(
        rpc_call(
            client,
            "workspace.listDirectory",
            serde_json::to_value(ListWorkspaceDirectoryParams {
                session_id: created.snapshot.session_id.clone(),
                directory: None,
            })?,
        )
        .await?,
    )?;
    if !listing
        .entries
        .iter()
        .any(|entry| entry.path.as_str() == "README.md")
    {
        return Err("workspace listing did not contain README.md".into());
    }
    let session_id = created.snapshot.session_id;
    let search: SearchWorkspaceFilesResponse = serde_json::from_value(
        rpc_call(
            client,
            "workspace.searchFiles",
            serde_json::to_value(SearchWorkspaceFilesParams {
                session_id: session_id.clone(),
                query: "readme".to_owned(),
            })?,
        )
        .await?,
    )?;
    if !search.paths.iter().any(|path| path.as_str() == "README.md") {
        return Err("workspace search did not contain README.md".into());
    }
    let readme: ReadWorkspaceFileResponse = serde_json::from_value(
        rpc_call(
            client,
            "workspace.readFile",
            serde_json::to_value(ReadWorkspaceFileParams {
                session_id: session_id.clone(),
                path: RelPath::new("README.md")?,
                offset_bytes: None,
                start_line: None,
            })?,
        )
        .await?,
    )?;
    if !readme.content.starts_with("# Synchord") {
        return Err("workspace read returned unexpected README.md content".into());
    }
    let observed: InspectWorkspacePathsResponse = serde_json::from_value(
        rpc_call(
            client,
            "workspace.inspectPaths",
            serde_json::to_value(InspectWorkspacePathsParams {
                session_id: session_id.clone(),
                paths: vec![RelPath::new("README.md")?, RelPath::new("missing.preview")?],
            })?,
        )
        .await?,
    )?;
    if observed.paths.len() != 2
        || observed.paths[0].revision.is_none()
        || observed.paths[1].status != synchord_protocol::WorkspacePathStatus::Missing
    {
        return Err("workspace observation returned unexpected path state".into());
    }
    let image: ReadWorkspaceImageResponse = serde_json::from_value(
        rpc_call(
            client,
            "workspace.readImage",
            serde_json::to_value(ReadWorkspaceImageParams {
                session_id: session_id.clone(),
                path: RelPath::new("apps/desktop/electron/build/icon.png")?,
            })?,
        )
        .await?,
    )?;
    if image.mime_type != "image/png" || !image.data_base64.starts_with("iVBOR") {
        return Err("workspace image read returned unexpected icon data".into());
    }
    let git_status: GetGitStatusResponse = serde_json::from_value(
        rpc_call(
            client,
            "git.status",
            serde_json::to_value(GetGitStatusParams {
                session_id: session_id.clone(),
                repository: None,
            })?,
        )
        .await?,
    )?;
    if !git_status.repository {
        return Err("workspace Git probe did not detect this repository".into());
    }
    let diff = match git_status.changes.first() {
        Some(change) => Some(serde_json::from_value::<ReadGitDiffResponse>(
            rpc_call(
                client,
                "git.readDiff",
                serde_json::to_value(ReadGitDiffParams {
                    session_id: session_id.clone(),
                    repository: None,
                    path: change.path.clone(),
                })?,
            )
            .await?,
        )?),
        None => None,
    };
    let opened_terminal: OpenTerminalResponse = serde_json::from_value(
        rpc_call(
            client,
            "terminal.open",
            serde_json::to_value(OpenTerminalParams {
                owner: TerminalOwner::Session { session_id },
                cols: 80,
                rows: 24,
                profile: TerminalProfile::DefaultShell,
            })?,
        )
        .await?,
    )?;
    let written: WriteTerminalResponse = serde_json::from_value(
        rpc_call(
            client,
            "terminal.write",
            serde_json::to_value(WriteTerminalParams {
                terminal_id: opened_terminal.terminal_id.clone(),
                data: "printf 'TERMINAL_OK\\n'; exit\n".to_owned(),
            })?,
        )
        .await?,
    )?;
    if !written.written {
        return Err("terminal probe input was not accepted".into());
    }
    let (terminal_output, terminal_exit_code) = timeout(Duration::from_secs(15), async {
        let mut output = Vec::new();
        loop {
            match terminal_events.recv().await {
                Some(TerminalProbeEvent::Output(notification))
                    if notification.terminal_id == opened_terminal.terminal_id =>
                {
                    output.extend(notification.data);
                }
                Some(TerminalProbeEvent::Exit(notification))
                    if notification.terminal_id == opened_terminal.terminal_id =>
                {
                    break Ok::<_, &'static str>((output, notification.exit_code));
                }
                Some(_) => {}
                None => return Err("terminal event stream closed"),
            }
        }
    })
    .await
    .map_err(|_| "timed out waiting for terminal probe")??;
    if !String::from_utf8_lossy(&terminal_output).contains("TERMINAL_OK") {
        return Err("terminal probe did not receive expected PTY output".into());
    }

    Ok(json!({
        "rootEntries": listing.entries.len(),
        "searchMatches": search.paths.len(),
        "searchTruncated": search.truncated,
        "readPath": readme.path,
        "readBytes": readme.byte_len,
        "observedRevision": observed.paths[0].revision,
        "observedMissing": true,
        "truncated": readme.truncated,
        "imagePath": image.path,
        "imageBytes": image.byte_len,
        "imageMimeType": image.mime_type,
        "gitBranch": git_status.branch,
        "gitHead": git_status.head,
        "gitChanges": git_status.changes.len(),
        "diffPath": diff.as_ref().map(|value| &value.path),
        "diffBytes": diff.as_ref().map(|value| value.patch.len()),
        "diffTruncated": diff.as_ref().map(|value| value.truncated),
        "terminalOutput": true,
        "terminalExitCode": terminal_exit_code,
    }))
}

/// Hold one conversation per Agent at once (at least two), then close each.
/// There is no cap on conversations to reach.
async fn run_multi_session_probe(
    client: &RpcClient,
    config: &Config,
    agents: &[AgentKind],
) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
    let workspace = AgentPath::new(std::env::current_dir()?.to_string_lossy().into_owned())?;
    let mut sessions = Vec::new();
    let mut launched_agents = Vec::new();
    for index in 0..agents.len().max(2) {
        let agent = agents[index % agents.len()];
        let created: CreateSessionResponse = serde_json::from_value(
            rpc_call(
                client,
                "session.create",
                serde_json::to_value(CreateSessionParams {
                    workspace_path: Some(workspace.clone()),
                    agent,
                    model: (agent == config.agent)
                        .then(|| config.model.clone())
                        .flatten(),
                    reasoning_effort: (agent == config.agent)
                        .then(|| config.reasoning_effort.clone())
                        .flatten(),
                    transport: session_transport(agent, config.transport),
                    permission_mode: None,
                    team: None,
                    web_search: None,
                    plugin_dir: None,
                    start_choices: None,
                    tool_restrictions: None,
                    append_system_prompt: None,
                    codex_project_trust: None,
                    project_id: None,
                    section_id: None,
                    projectless: false,
                })?,
            )
            .await?,
        )?;
        sessions.push(created.snapshot.session_id);
        launched_agents.push(agent);
    }
    let unique = sessions
        .iter()
        .collect::<std::collections::HashSet<_>>()
        .len();
    if unique != sessions.len() {
        return Err("multi-session probe returned duplicate Synchord session IDs".into());
    }
    for session_id in &sessions {
        let closed: CloseSessionResponse = serde_json::from_value(
            rpc_call(
                client,
                "session.close",
                serde_json::to_value(CloseSessionParams {
                    session_id: session_id.clone(),
                })?,
            )
            .await?,
        )?;
        if !closed.closed {
            return Err("multi-session probe could not close a live Agent".into());
        }
    }
    Ok(json!({
        "liveSessions": sessions.len(),
        "agents": launched_agents,
        "mixedPrimaryAgents": agents.len() == 5,
        "closed": sessions.len()
    }))
}

enum TerminalProbeEvent {
    Output(TerminalOutputNotification),
    Exit(TerminalExitNotification),
}

async fn run_auth_paste_code_probe(
    client: &RpcClient,
    terminal_events: &mut mpsc::Receiver<TerminalProbeEvent>,
    agent: AgentKind,
    code: &str,
) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
    let started_at = Instant::now();
    let started: StartAgentAuthResponse = serde_json::from_value(
        rpc_call(
            client,
            "agent.auth.start",
            serde_json::to_value(StartAgentAuthParams {
                agent,
                action: AgentAuthActionId::SignIn,
                cols: 120,
                rows: 40,
                paste_code: Some(true),
                close_live: None,
            })?,
        )
        .await?,
    )?;
    let mut output = Vec::new();
    let (link_ms, link_url) = timeout(Duration::from_secs(30), async {
        loop {
            match terminal_events.recv().await {
                Some(TerminalProbeEvent::Output(notification))
                    if notification.terminal_id == started.terminal_id =>
                {
                    eprint!("{}", String::from_utf8_lossy(&notification.data));
                    output.extend(notification.data);
                    let text = String::from_utf8_lossy(&output);
                    if let Some(url) = extract_auth_link(&text) {
                        break Ok::<_, &'static str>((started_at.elapsed().as_millis(), url));
                    }
                }
                Some(TerminalProbeEvent::Exit(notification))
                    if notification.terminal_id == started.terminal_id =>
                {
                    return Err("auth terminal exited before printing a sign-in link");
                }
                Some(_) => {}
                None => return Err("terminal event stream closed"),
            }
        }
    })
    .await
    .map_err(|_| "timed out waiting for paste-code sign-in link")??;

    let output_len_before_submit = output.len();
    let submit_started = Instant::now();
    let written: WriteTerminalResponse = serde_json::from_value(
        rpc_call(
            client,
            "terminal.write",
            serde_json::to_value(WriteTerminalParams {
                terminal_id: started.terminal_id.clone(),
                data: format!("{code}\n"),
            })?,
        )
        .await?,
    )?;
    if !written.written {
        return Err("auth terminal did not accept pasted code".into());
    }
    let (submit_ms, reply) = timeout(Duration::from_secs(30), async {
        loop {
            match terminal_events.recv().await {
                Some(TerminalProbeEvent::Output(notification))
                    if notification.terminal_id == started.terminal_id =>
                {
                    eprint!("{}", String::from_utf8_lossy(&notification.data));
                    output.extend(notification.data);
                    let tail = String::from_utf8_lossy(&output[output_len_before_submit..]);
                    if let Some(line) = extract_auth_code_reply(&tail, code) {
                        break Ok::<_, &'static str>((submit_started.elapsed().as_millis(), line));
                    }
                }
                Some(TerminalProbeEvent::Exit(notification))
                    if notification.terminal_id == started.terminal_id =>
                {
                    let tail = String::from_utf8_lossy(&output[output_len_before_submit..])
                        .trim()
                        .to_owned();
                    break Ok((submit_started.elapsed().as_millis(), tail));
                }
                Some(_) => {}
                None => return Err("terminal event stream closed"),
            }
        }
    })
    .await
    .map_err(|_| "timed out waiting for paste-code reply")??;

    let closed: CloseTerminalResponse = serde_json::from_value(
        rpc_call(
            client,
            "terminal.close",
            serde_json::to_value(CloseTerminalParams {
                terminal_id: started.terminal_id.clone(),
            })?,
        )
        .await?,
    )?;

    Ok(json!({
        "terminalId": started.terminal_id,
        "title": started.title,
        "linkMs": link_ms,
        "linkUrl": link_url,
        "selectAccountInLink": link_url.contains("select_account"),
        "submitMs": submit_ms,
        "reply": reply,
        "output": String::from_utf8_lossy(&output),
        "closed": closed.closed,
    }))
}

fn extract_auth_link(text: &str) -> Option<String> {
    for line in text.split_inclusive('\n') {
        if !line.ends_with('\n') {
            continue;
        }
        let trimmed = line.trim();
        if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
            return Some(trimmed.to_owned());
        }
    }
    None
}

fn extract_auth_code_reply(tail: &str, code: &str) -> Option<String> {
    let submitted = code.trim();
    for line in tail.split_inclusive('\n') {
        if !line.ends_with('\n') {
            continue;
        }
        let trimmed = line.trim();
        if !trimmed.is_empty() && trimmed != submitted {
            return Some(trimmed.to_owned());
        }
    }
    None
}

async fn verify_unknown_method(
    client: &RpcClient,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let unknown = rpc_call(client, "future.unknown", json!({})).await;
    if matches!(
        unknown,
        Err(RpcTransportError::Remote {
            code: METHOD_NOT_FOUND,
            ..
        })
    ) {
        Ok(())
    } else {
        Err("unknown RPC method did not return method-not-found".into())
    }
}

async fn run_live_turn(
    client: &RpcClient,
    events: &mut mpsc::Receiver<synchord_protocol::SessionEvent>,
    approval_answered: &AtomicBool,
    prompt: String,
    config: &Config,
    agentd_pid: Option<u32>,
) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
    let workspace = AgentPath::new(std::env::current_dir()?.to_string_lossy().into_owned())?;
    let created: CreateSessionResponse = if config.resume_latest {
        // Continue the most recent saved session in a fresh agentd, so a
        // probe can ask the Agent what the previous process was told.
        let state: GetDurableStateResponse =
            serde_json::from_value(rpc_call(client, "state.snapshot", json!({})).await?)?;
        let saved = state
            .sessions
            .first()
            .ok_or("--resume-latest found no saved session")?;
        let opened: CreateSessionResponse = serde_json::from_value(
            rpc_call(
                client,
                "session.open",
                serde_json::to_value(OpenSessionParams {
                    session_id: saved.session_id.clone(),
                    allow_replacement: false,
                    defer_start: false,
                })?,
            )
            .await?,
        )?;
        println!(
            "resumed session {} nativeResumed={} transport={:?}",
            opened.snapshot.session_id, opened.native_resumed, opened.snapshot.transport
        );
        opened
    } else {
        serde_json::from_value(
            rpc_call(
                client,
                "session.create",
                serde_json::to_value(CreateSessionParams {
                    workspace_path: Some(workspace),
                    agent: config.agent,
                    model: config.model.clone(),
                    reasoning_effort: config.reasoning_effort.clone(),
                    transport: session_transport(config.agent, config.transport),
                    permission_mode: config.permission_mode.clone(),
                    team: None,
                    web_search: None,
                    plugin_dir: None,
                    start_choices: None,
                    tool_restrictions: None,
                    append_system_prompt: None,
                    codex_project_trust: None,
                    project_id: None,
                    section_id: None,
                    projectless: false,
                })?,
            )
            .await?,
        )?
    };
    let session_id = created.snapshot.session_id.clone();
    for (config_id, value) in &config.configs {
        let _: SetSessionConfigOptionResponse = serde_json::from_value(
            rpc_call(
                client,
                "session.setConfigOption",
                serde_json::to_value(SetSessionConfigOptionParams {
                    session_id: session_id.clone(),
                    config_id: config_id.clone(),
                    value: SessionConfigValue::String(value.clone()),
                })?,
            )
            .await?,
        )?;
    }
    let mut attachments = Vec::new();
    for path in &config.images {
        use base64::Engine as _;
        let bytes = std::fs::read(path)?;
        let media_type = match path
            .rsplit('.')
            .next()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("png") => "image/png",
            Some("jpg" | "jpeg") => "image/jpeg",
            Some("gif") => "image/gif",
            Some("webp") => "image/webp",
            _ => return Err(format!("--image needs a png, jpeg, gif or webp file: {path}").into()),
        };
        attachments.push(synchord_protocol::TurnAttachment::Image {
            name: path.rsplit('/').next().unwrap_or(path).to_owned(),
            media_type: media_type.to_owned(),
            data_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
        });
    }
    if let Some(mode) = &config.mode {
        let _: SetSessionConfigOptionResponse = serde_json::from_value(
            rpc_call(
                client,
                "session.setConfigOption",
                serde_json::to_value(SetSessionConfigOptionParams {
                    session_id: session_id.clone(),
                    config_id: mode_config_id(config.agent).to_owned(),
                    value: SessionConfigValue::String(mode.clone()),
                })?,
            )
            .await?,
        )?;
    }
    let started: StartTurnResponse = serde_json::from_value(
        rpc_call(
            client,
            "turn.start",
            serde_json::to_value(StartTurnParams {
                skill: None,
                model_for_turn: None,
                mentions: Vec::new(),
                session_id: session_id.clone(),
                prompt,
                attachments,
            })?,
        )
        .await?,
    )?;

    let crash_task = config.crash_agentd_after_ms.map(|delay| {
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(delay)).await;
            let pid = agentd_pid.ok_or("agentd process ID is unavailable")?;
            let status = Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status()
                .await?;
            if !status.success() {
                return Err(format!("failed to kill agentd process {pid}").into());
            }
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        })
    });

    let cancel_task = config.cancel_after_ms.map(|delay| {
        let client = client.clone();
        let session_id = session_id.clone();
        let turn_id = started.turn_id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(delay)).await;
            let response = client
                .call(
                    "turn.cancel",
                    serde_json::to_value(CancelTurnParams {
                        session_id,
                        turn_id,
                    })
                    .expect("cancel params serialize"),
                )
                .await?;
            Ok::<CancelTurnResponse, Box<dyn std::error::Error + Send + Sync>>(
                serde_json::from_value(response)?,
            )
        })
    });
    let steer_task =
        config
            .steer_after_ms
            .zip(config.steer_prompt.clone())
            .map(|(delay, prompt)| {
                let client = client.clone();
                let session_id = session_id.clone();
                let turn_id = started.turn_id.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                    let response = client
                        .call(
                            "turn.steer",
                            serde_json::to_value(SteerTurnParams {
                                attachments: Vec::new(),
                                attachment_ids: Vec::new(),
                                skill: None,
                                mentions: Vec::new(),
                                session_id,
                                turn_id,
                                prompt,
                            })?,
                        )
                        .await?;
                    Ok::<SteerTurnResponse, Box<dyn std::error::Error + Send + Sync>>(
                        serde_json::from_value(response)?,
                    )
                })
            });

    let mut last_seq = 0;
    let mut text = String::new();
    let mut saw_tool_event = false;
    let mut saw_approval_event = false;
    let (turn_status, stop_reason) = timeout(Duration::from_secs(180), async {
        loop {
            let event = events.recv().await.ok_or("session event stream closed")?;
            if event.seq <= last_seq {
                return Err("session event sequence was not strictly increasing");
            }
            last_seq = event.seq;
            match event.event {
                SessionEventKind::AgentMessageChunk { text: chunk }
                | SessionEventKind::CommandOutput { text: chunk } => text.push_str(&chunk),
                SessionEventKind::ToolCall { .. } => saw_tool_event = true,
                SessionEventKind::ApprovalRequested { .. } => saw_approval_event = true,
                SessionEventKind::TurnCompleted {
                    status,
                    stop_reason,
                } if event.turn_id.as_ref() == Some(&started.turn_id) => {
                    break Ok::<_, &'static str>((status, stop_reason));
                }
                _ => {}
            }
        }
    })
    .await
    .map_err(|_| "timed out waiting for turn completion")??;
    if let Some(task) = crash_task {
        task.abort();
    }

    let snapshot: SessionSnapshot = serde_json::from_value(
        rpc_call(
            client,
            "session.snapshot",
            serde_json::to_value(SnapshotParams {
                session_id: session_id.clone(),
            })?,
        )
        .await?,
    )?;
    if snapshot.seq < last_seq {
        return Err(format!(
            "snapshot seq {} was behind last received event seq {last_seq}",
            snapshot.seq
        )
        .into());
    }
    let cancel_result = match cancel_task {
        Some(task) => Some(task.await??.cancelled),
        None => None,
    };
    let steer_result = match steer_task {
        Some(task) => Some(task.await??.accepted),
        None => None,
    };
    Ok(json!({
        "agent": created.agent,
        "sessionId": session_id,
        "turnId": started.turn_id,
        "turnStatus": turn_status,
        "stopReason": stop_reason,
        "text": text,
        "toolEvent": saw_tool_event,
        "permissionMode": config_string(&snapshot, "permission_mode"),
        "approval": config_string(&snapshot, "approval"),
        "approvalEvent": saw_approval_event,
        "approvalAnswered": approval_answered.load(Ordering::Relaxed),
        "cancelRequestAccepted": cancel_result,
        "steerRequestAccepted": steer_result,
        "snapshotSeq": snapshot.seq,
    }))
}

struct Config {
    prompt: Option<String>,
    approve: bool,
    hold_approval: bool,
    cancel_after_ms: Option<u64>,
    crash_agentd_after_ms: Option<u64>,
    workspace_probe: bool,
    health_probe: bool,
    concurrency_probe: bool,
    multi_session_probe: bool,
    agent: AgentKind,
    model: Option<String>,
    reasoning_effort: Option<String>,
    transport: synchord_protocol::SessionTransport,
    mode: Option<String>,
    /// `--permission-mode`, the launch mode (`permission_mode` on create).
    /// For Grok this is not `--mode`: that one sets the live Plan/Default option.
    permission_mode: Option<String>,
    /// `--config id=value`, applied before the turn.
    configs: Vec<(String, String)>,
    /// `--image path`, attached to the turn.
    images: Vec<String>,
    /// `--resume-latest`: run the prompt in the most recent saved session.
    resume_latest: bool,
    steer_after_ms: Option<u64>,
    steer_prompt: Option<String>,
    acp_agent_stub: bool,
    throughput_probe: bool,
    stub_chunks: usize,
    stub_chunk_bytes: usize,
    stub_chunk_delay_us: u64,
    stub_flush_every: usize,
    probe_drain_delay_us: u64,
    throughput_sessions: usize,
    auth_paste_code: Option<String>,
}

/// A fake ACP Agent that streams a controlled number of `session/update`
/// notifications and never calls a model.
///
/// The throughput round needs to measure `agentd` under a real streamed turn.
/// Using a real Agent for that would spend quota, depend on an account, and give
/// a rate nobody controls. This speaks enough of ACP over stdio for the real
/// `AcpSession` adapter to drive it in Grok Build's place, so everything under
/// measurement -- the transport reader, the inbound queue, the inbox loop, the
/// journal append -- is the production path.
async fn run_acp_agent_stub(
    chunks: usize,
    chunk_bytes: usize,
    chunk_delay_us: u64,
    flush_every: usize,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use tokio::io::AsyncWriteExt;

    let mut stdin = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    let text = "x".repeat(chunk_bytes);

    while let Some(line) = stdin.next_line().await? {
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            continue;
        };
        let id = message.get("id").cloned();
        let reply = |result: Value| -> Option<String> {
            let id = id.clone()?;
            serde_json::to_string(&json!({"jsonrpc": "2.0", "id": id, "result": result})).ok()
        };
        match method {
            "initialize" => {
                if let Some(line) = reply(json!({
                    "protocolVersion": 1,
                    "agentInfo": {"name": "Synchord throughput stub", "version": "0"},
                    "agentCapabilities": {"promptCapabilities": {"image": false}}
                })) {
                    stdout.write_all(line.as_bytes()).await?;
                    stdout.write_all(b"\n").await?;
                    stdout.flush().await?;
                }
            }
            "session/new" | "session/load" => {
                if let Some(line) = reply(json!({"sessionId": "throughput-stub-session"})) {
                    stdout.write_all(line.as_bytes()).await?;
                    stdout.write_all(b"\n").await?;
                    stdout.flush().await?;
                }
            }
            "session/prompt" => {
                // Streamed as fast as the pipe accepts, which is the point: the
                // measurement is of what `agentd` does with a burst, not of how
                // fast a model can talk.
                for index in 0..chunks {
                    // With `flush_every` set, the pause lands at the flush
                    // boundary instead of between chunks: a burst of N frames
                    // reaches the pipe together and is then quiet, which is what
                    // a block-buffered Agent producing at model speed looks
                    // like. Without it, the pause is per chunk.
                    if chunk_delay_us > 0 && flush_every == 0 {
                        stdout.flush().await?;
                        tokio::time::sleep(Duration::from_micros(chunk_delay_us)).await;
                    }
                    let update = json!({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": "throughput-stub-session",
                            "update": {
                                "sessionUpdate": "agent_message_chunk",
                                "content": {"type": "text", "text": format!("{index}:{text}")}
                            }
                        }
                    });
                    let line = serde_json::to_string(&update)?;
                    stdout.write_all(line.as_bytes()).await?;
                    stdout.write_all(b"\n").await?;
                    // Models a block-buffered Agent: N frames reach the pipe as
                    // one burst. This is the ordinary case for a CLI writing to
                    // a pipe, not an exotic one.
                    if flush_every > 0 && (index + 1) % flush_every == 0 {
                        stdout.flush().await?;
                        if chunk_delay_us > 0 {
                            tokio::time::sleep(Duration::from_micros(chunk_delay_us)).await;
                        }
                    }
                }
                stdout.flush().await?;
                if let Some(line) = reply(json!({"stopReason": "end_turn"})) {
                    stdout.write_all(line.as_bytes()).await?;
                    stdout.write_all(b"\n").await?;
                    stdout.flush().await?;
                }
            }
            "session/close" => {
                if let Some(line) = reply(json!({})) {
                    stdout.write_all(line.as_bytes()).await?;
                    stdout.write_all(b"\n").await?;
                    stdout.flush().await?;
                }
                return Ok(());
            }
            "session/cancel" => {}
            _ => {
                if let Some(id) = id {
                    let line = serde_json::to_string(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {"code": METHOD_NOT_FOUND, "message": format!("stub has no {method}")}
                    }))?;
                    stdout.write_all(line.as_bytes()).await?;
                    stdout.write_all(b"\n").await?;
                    stdout.flush().await?;
                }
            }
        }
    }
    Ok(())
}

/// Measure a real `agentd` process carrying one streamed turn.
///
/// An earlier decision requires this before the throughput round changes anything, because
/// every claim the round makes otherwise is an assertion. It reports what the
/// Desktop would see (events delivered, and how fast) and, separately, what the
/// journal kept -- so a notification dropped by the bounded inbound queue shows
/// up as a gap rather than as silence.
///
/// It spawns its own `agentd` and its own inbox rather than reusing the shared
/// probe path, because that path prints every event to stderr and forwards
/// through a bounded channel; both would be measured instead of `agentd`.
async fn run_throughput_probe(
    chunks: usize,
    chunk_bytes: usize,
    chunk_delay_us: u64,
    flush_every: usize,
    drain_delay_us: u64,
    sessions: usize,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // This probe writes a launch wrapper and creates sessions, so it
    // must never run against the state directory the Desktop uses. Refused here
    // rather than documented: it *was* documented, and one run still left a
    // "Synchord throughput stub" in the user's New session list, because the run
    // failed before its cleanup and the guard was a sentence in a README.
    let state_dir = std::env::var_os("SYNCHORD_STATE_DIR")
        .map(std::path::PathBuf::from)
        .ok_or("--throughput-probe writes durable state; set SYNCHORD_STATE_DIR to a dedicated absolute directory first")?;
    if !state_dir.is_absolute() {
        return Err("SYNCHORD_STATE_DIR must be an absolute path".into());
    }
    let desktop_state_dir = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".local/state"))
        })
        .map(|root| root.join("synchord"));
    if desktop_state_dir.as_deref() == Some(state_dir.as_path()) {
        return Err(
            "--throughput-probe refuses the Desktop's own state directory; point SYNCHORD_STATE_DIR somewhere disposable"
                .into(),
        );
    }

    let agentd_path = match std::env::var_os("AGENTD_PATH") {
        Some(path) => std::path::PathBuf::from(path),
        None => std::env::current_exe()?.with_file_name("agentd"),
    };
    let stub_path = std::env::current_exe()?;
    let workspace = std::env::current_dir()?;

    // Grok Build is the remaining ACP Agent, so the stub stands in for it:
    // agentd launches `$SYNCHORD_GROK_PATH agent ... stdio`, and this wrapper
    // ignores those arguments and starts the stub with the burst's settings.
    // (It used a custom "My Agent" until those were removed.)
    std::fs::create_dir_all(&state_dir)?;
    let wrapper = state_dir.join("throughput-grok-stub.sh");
    let quoted = |text: &str| format!("'{}'", text.replace('\'', "'\\''"));
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nexec {} --acp-agent-stub --stub-chunks {chunks} --stub-chunk-bytes {chunk_bytes} --stub-chunk-delay-us {chunk_delay_us} --stub-flush-every {flush_every}\n",
            quoted(&stub_path.to_string_lossy()),
        ),
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))?;
    }
    let mut child = Command::new(&agentd_path)
        .arg("--stdio")
        .env("SYNCHORD_GROK_PATH", &wrapper)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let child_stdin = child.stdin.take().ok_or("agentd stdin was not piped")?;
    let child_stdout = child.stdout.take().ok_or("agentd stdout was not piped")?;
    let child_stderr = child.stderr.take().ok_or("agentd stderr was not piped")?;
    tokio::spawn(async move {
        let mut lines = BufReader::new(child_stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            eprintln!("[agentd] {line}");
        }
    });

    let (client, mut inbox) = connect_rpc(child_stdout, child_stdin);
    let delivered = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let completed = Arc::new(AtomicBool::new(false));
    let first_event_at: Arc<std::sync::Mutex<Option<Instant>>> =
        Arc::new(std::sync::Mutex::new(None));
    let last_event_at: Arc<std::sync::Mutex<Option<Instant>>> =
        Arc::new(std::sync::Mutex::new(None));
    let inbox_delivered = Arc::clone(&delivered);
    let inbox_completed = Arc::clone(&completed);
    let inbox_first = Arc::clone(&first_event_at);
    let inbox_last = Arc::clone(&last_event_at);
    let responder = client.clone();
    tokio::spawn(async move {
        while let Some(inbound) = inbox.recv().await {
            match inbound {
                RpcInbound::Request(request) if request.method == "client.ping" => {
                    if let Ok(params) = serde_json::from_value::<PingParams>(request.params)
                        && let Ok(result) =
                            serde_json::to_value(PingResponse { pong: params.nonce })
                    {
                        let _ = responder.respond_success(request.id, result).await;
                    }
                }
                RpcInbound::Request(request) => {
                    let _ = responder
                        .respond_error(request.id, METHOD_NOT_FOUND, "throughput probe")
                        .await;
                }
                RpcInbound::Notification(notification)
                    if notification.method == "session.event" =>
                {
                    // Counted here, with no printing and no channel, so the
                    // number is agentd's delivery rate rather than the probe's.
                    let Ok(event) =
                        serde_json::from_value::<SessionEventNotification>(notification.params)
                    else {
                        continue;
                    };
                    if drain_delay_us > 0 {
                        // Stands in for a slow Desktop consumer. If loss scales
                        // with this, the drop is back-pressure from the reader
                        // rather than an inherently unservable burst.
                        tokio::time::sleep(Duration::from_micros(drain_delay_us)).await;
                    }
                    let now = Instant::now();
                    inbox_first.lock().expect("probe clock").get_or_insert(now);
                    *inbox_last.lock().expect("probe clock") = Some(now);
                    if matches!(
                        event.event.event,
                        SessionEventKind::AgentMessageChunk { .. }
                    ) {
                        inbox_delivered.fetch_add(1, Ordering::Relaxed);
                    }
                    if matches!(event.event.event, SessionEventKind::TurnCompleted { .. }) {
                        inbox_completed.store(true, Ordering::Release);
                    }
                }
                _ => {}
            }
        }
    });

    rpc_call(&client, "agentd.initialize", json!({})).await?;
    let created: CreateSessionResponse = serde_json::from_value(
        rpc_call(
            &client,
            "session.create",
            serde_json::to_value(CreateSessionParams {
                agent: AgentKind::Grok,
                workspace_path: Some(AgentPath::new(workspace.to_string_lossy().into_owned())?),
                model: None,
                reasoning_effort: None,
                transport: None,
                permission_mode: None,
                team: None,
                web_search: None,
                plugin_dir: None,
                start_choices: None,
                tool_restrictions: None,
                append_system_prompt: None,
                codex_project_trust: None,
                project_id: None,
                section_id: None,
                projectless: false,
            })?,
        )
        .await?,
    )?;
    let session_id = created.snapshot.session_id.clone();

    // Everything below can fail -- a rejected turn, a timeout, a workspace the
    // service refuses -- and any peer sessions have to go either way. Cleaning
    // up only on the success path once left a stub Agent from a failed run in
    // the user's New session list.
    let mut peers: Vec<synchord_protocol::SessionId> = Vec::new();
    let mut peer_workspaces: Vec<std::path::PathBuf> = Vec::new();
    let measured = async {
        let started = Instant::now();
        let _turn: StartTurnResponse = serde_json::from_value(
            rpc_call(
                &client,
                "turn.start",
                serde_json::to_value(StartTurnParams {
                skill: None,
                    model_for_turn: None,
                mentions: Vec::new(),
                    session_id: session_id.clone(),
                    prompt: "throughput".to_owned(),
                    attachments: Vec::new(),
                })?,
            )
            .await?,
        )?;
        let accepted = started.elapsed();
        // A-11's claim is about starving a runtime worker, which only shows when
        // several sessions stream at once through one agentd. The extra sessions
        // are started here so the first one's numbers are measured under that load.
                for index in 1..sessions {
            // A separate workspace per peer, because `agentd` deliberately admits
            // only one running turn per exact workspace path. Sharing one would
            // measure that rule instead of the runtime.
            let peer_workspace = workspace.join(format!("target/throughput-probe-{index}"));
            std::fs::create_dir_all(&peer_workspace)?;
            peer_workspaces.push(peer_workspace.clone());
            let peer: CreateSessionResponse = serde_json::from_value(
                rpc_call(
                    &client,
                    "session.create",
                    serde_json::to_value(CreateSessionParams {
                        agent: AgentKind::Grok,
                        workspace_path: Some(AgentPath::new(peer_workspace.to_string_lossy().into_owned())?),
                        model: None,
                        reasoning_effort: None,
                        transport: None,
                        permission_mode: None,
                        team: None,
                        web_search: None,
                        plugin_dir: None,
                        start_choices: None,
                        tool_restrictions: None,
                        append_system_prompt: None,
                        codex_project_trust: None,
                        project_id: None,
                        section_id: None,
                        projectless: false,
                    })?,
                )
                .await?,
            )?;
            rpc_call(
                &client,
                "turn.start",
                serde_json::to_value(StartTurnParams {
                skill: None,
                    model_for_turn: None,
                mentions: Vec::new(),
                    session_id: peer.snapshot.session_id.clone(),
                    prompt: "throughput".to_owned(),
                    attachments: Vec::new(),
                })?,
            )
            .await?;
            peers.push(peer.snapshot.session_id);
        }

        let deadline = Instant::now() + Duration::from_secs(120);
        while !completed.load(Ordering::Acquire) {
            if Instant::now() > deadline {
                return Err("throughput probe timed out waiting for turn completion".into());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // `turn_completed` is emitted by the prompt task, and a response bypasses
        // the inbound queue entirely -- so it can overtake chunks that are still
        // queued. Reading the journal the moment it arrives measures the probe's
        // impatience rather than agentd's delivery. Settle until the count stops
        // moving.
        let mut settled = delivered.load(Ordering::Relaxed);
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let now = delivered.load(Ordering::Relaxed);
            if now == settled {
                break;
            }
            settled = now;
            if Instant::now() > deadline {
                break;
            }
        }
        let wall = started.elapsed();
        let streamed = {
            let first = *first_event_at.lock().expect("probe clock");
            let last = *last_event_at.lock().expect("probe clock");
            match (first, last) {
                (Some(first), Some(last)) => last.duration_since(first),
                _ => Duration::ZERO,
            }
        };

        // What the journal kept, which is the question the bounded inbound queue
        // raises: a dropped notification is a chunk that never reaches disk.
        let mut journalled = 0usize;
        let mut after_seq = 0u64;
        let mut sequence_gap: Option<String> = None;
        let mut expected_seq = 0u64;
        loop {
            let page: ReadSessionEventsResponse = serde_json::from_value(
                rpc_call(
                    &client,
                    "session.events",
                    serde_json::to_value(ReadSessionEventsParams {
                        session_id: session_id.clone(),
                        after_seq,
                        latest_turns: None,
                    })?,
                )
                .await?,
            )?;
            for event in &page.events {
                expected_seq += 1;
                if event.seq != expected_seq && sequence_gap.is_none() {
                    sequence_gap = Some(format!("expected seq {expected_seq}, saw {}", event.seq));
                }
                expected_seq = event.seq;
                if matches!(event.event, SessionEventKind::AgentMessageChunk { .. }) {
                    journalled += 1;
                }
            }
            match page.events.last() {
                Some(last) if page.has_more => after_seq = last.seq,
                _ => break,
            }
        }

        let delivered = delivered.load(Ordering::Relaxed);
        let rate = |count: usize, span: Duration| {
            if span.is_zero() {
                0.0
            } else {
                count as f64 / span.as_secs_f64()
            }
        };
        println!("--- agentd streamed-turn throughput ---");
        println!("concurrent turns  {sessions}");
        println!("agentd            {}", agentd_path.display());
        println!(
            "chunks sent       {chunks} x {chunk_bytes} bytes, {chunk_delay_us} us apart, flushed every {}",
            if flush_every == 0 {
                "burst".to_owned()
            } else {
                flush_every.to_string()
            }
        );
        println!(
            "turn.start ack    {:.1} ms",
            accepted.as_secs_f64() * 1000.0
        );
        println!("turn wall time    {:.1} ms", wall.as_secs_f64() * 1000.0);
        println!(
            "events delivered  {delivered} ({:.0}/s over {:.1} ms of streaming)",
            rate(delivered, streamed),
            streamed.as_secs_f64() * 1000.0
        );
        println!("events journalled {journalled}");
        println!(
            "delivered lost    {} ({:.2}%)",
            chunks.saturating_sub(delivered),
            (chunks.saturating_sub(delivered) as f64 / chunks.max(1) as f64) * 100.0
        );
        println!(
            "journalled lost   {} ({:.2}%)",
            chunks.saturating_sub(journalled),
            (chunks.saturating_sub(journalled) as f64 / chunks.max(1) as f64) * 100.0
        );
        println!(
            "sequence          {}",
            sequence_gap.unwrap_or_else(|| "contiguous".to_owned())
        );


        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    }
    .await;

    for workspace in peer_workspaces {
        let _ = std::fs::remove_dir_all(workspace);
    }
    for peer in peers {
        let _ = rpc_call(
            &client,
            "session.close",
            serde_json::to_value(CloseSessionParams { session_id: peer })?,
        )
        .await;
    }
    let _ = rpc_call(
        &client,
        "session.close",
        serde_json::to_value(CloseSessionParams {
            session_id: session_id.clone(),
        })?,
    )
    .await;
    let _ = rpc_call(&client, "agentd.shutdown", json!({})).await;
    let _ = timeout(Duration::from_secs(5), child.wait()).await;
    let _ = child.start_kill();
    measured
}

fn parse_args() -> Result<Config, Box<dyn std::error::Error + Send + Sync>> {
    let mut args = std::env::args().skip(1);
    let mut config = Config {
        prompt: None,
        approve: false,
        hold_approval: false,
        cancel_after_ms: None,
        crash_agentd_after_ms: None,
        workspace_probe: false,
        health_probe: false,
        concurrency_probe: false,
        multi_session_probe: false,
        agent: AgentKind::Grok,
        model: None,
        reasoning_effort: None,
        transport: synchord_protocol::SessionTransport::Native,
        mode: None,
        permission_mode: None,
        configs: Vec::new(),
        images: Vec::new(),
        resume_latest: false,
        steer_after_ms: None,
        steer_prompt: None,
        acp_agent_stub: false,
        throughput_probe: false,
        stub_chunks: 2_000,
        stub_chunk_bytes: 64,
        stub_chunk_delay_us: 0,
        stub_flush_every: 0,
        probe_drain_delay_us: 0,
        throughput_sessions: 1,
        auth_paste_code: None,
    };
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--prompt" => config.prompt = Some(args.next().ok_or("--prompt requires text")?),
            "--config" => {
                let pair = args.next().ok_or("--config requires id=value")?;
                let (id, value) = pair.split_once('=').ok_or("--config requires id=value")?;
                config.configs.push((id.to_owned(), value.to_owned()));
            }
            "--image" => config
                .images
                .push(args.next().ok_or("--image requires a file path")?),
            "--resume-latest" => config.resume_latest = true,
            "--approve" => config.approve = true,
            "--hold-approval" => config.hold_approval = true,
            "--cancel-after-ms" => {
                config.cancel_after_ms = Some(
                    args.next()
                        .ok_or("--cancel-after-ms requires a number")?
                        .parse()?,
                );
            }
            "--crash-agentd-after-ms" => {
                config.crash_agentd_after_ms = Some(
                    args.next()
                        .ok_or("--crash-agentd-after-ms requires a number")?
                        .parse()?,
                );
            }
            "--acp-agent-stub" => config.acp_agent_stub = true,
            "--throughput-probe" => config.throughput_probe = true,
            "--stub-chunks" => {
                config.stub_chunks = args
                    .next()
                    .ok_or("--stub-chunks requires a number")?
                    .parse()?;
            }
            "--stub-chunk-bytes" => {
                config.stub_chunk_bytes = args
                    .next()
                    .ok_or("--stub-chunk-bytes requires a number")?
                    .parse()?;
            }
            "--throughput-sessions" => {
                config.throughput_sessions = args
                    .next()
                    .ok_or("--throughput-sessions requires a number")?
                    .parse()?;
            }
            "--probe-drain-delay-us" => {
                config.probe_drain_delay_us = args
                    .next()
                    .ok_or("--probe-drain-delay-us requires a number")?
                    .parse()?;
            }
            "--stub-flush-every" => {
                config.stub_flush_every = args
                    .next()
                    .ok_or("--stub-flush-every requires a number")?
                    .parse()?;
            }
            "--stub-chunk-delay-us" => {
                config.stub_chunk_delay_us = args
                    .next()
                    .ok_or("--stub-chunk-delay-us requires a number")?
                    .parse()?;
            }
            "--workspace-probe" => config.workspace_probe = true,
            "--health-probe" => config.health_probe = true,
            "--concurrency-probe" => config.concurrency_probe = true,
            "--multi-session-probe" => config.multi_session_probe = true,
            "--auth-paste-code" => {
                config.auth_paste_code =
                    Some(args.next().ok_or("--auth-paste-code requires a code")?);
            }
            "--model" => config.model = Some(args.next().ok_or("--model requires an ID")?),
            "--reasoning-effort" => {
                config.reasoning_effort =
                    Some(args.next().ok_or("--reasoning-effort requires a value")?);
            }
            "--mode" => config.mode = Some(args.next().ok_or("--mode requires a value")?),
            "--permission-mode" => {
                config.permission_mode =
                    Some(args.next().ok_or("--permission-mode requires a value")?);
            }
            "--transport" => {
                config.transport = match args.next().as_deref() {
                    Some("acp") => synchord_protocol::SessionTransport::Acp,
                    Some("native") => synchord_protocol::SessionTransport::Native,
                    Some("antigravity_server") => {
                        synchord_protocol::SessionTransport::AntigravityServer
                    }
                    Some("msp") => synchord_protocol::SessionTransport::Msp,
                    _ => {
                        return Err(
                            "--transport requires acp, native, antigravity_server or msp".into(),
                        );
                    }
                };
            }
            "--steer-after-ms" => {
                config.steer_after_ms = Some(
                    args.next()
                        .ok_or("--steer-after-ms requires a number")?
                        .parse()?,
                );
            }
            "--steer-prompt" => {
                config.steer_prompt = Some(args.next().ok_or("--steer-prompt requires text")?);
            }
            "--agent" => {
                config.agent = match args.next().as_deref() {
                    Some("grok") => AgentKind::Grok,
                    Some("muse") => AgentKind::Muse,
                    Some("codex") => AgentKind::Codex,
                    Some("claude") => AgentKind::Claude,
                    Some("antigravity") => AgentKind::Antigravity,
                    Some(value) => return Err(format!("unsupported agent: {value}").into()),
                    None => {
                        return Err(
                            "--agent requires grok, muse, codex, claude, or antigravity".into()
                        );
                    }
                };
            }
            _ => return Err(format!("unknown argument: {argument}").into()),
        }
    }
    if config.steer_after_ms.is_some() != config.steer_prompt.is_some() {
        return Err("--steer-after-ms and --steer-prompt must be used together".into());
    }
    if config.approve && config.hold_approval {
        return Err("--approve and --hold-approval cannot be combined".into());
    }
    Ok(config)
}

/// The one-time allow. Grok 1.0.77 labels it "Yes, proceed" and ids it
/// `allow-once`; an older card said "Allow once". The first option on the
/// 1.0.77 card is the persistent bash allow, so a label miss must not take it.
fn chosen_approval_option(options: &[synchord_protocol::ApprovalOption]) -> Option<String> {
    options
        .iter()
        .find(|option| option.option_id == "allow-once" || option.option_id == "allow_once")
        .or_else(|| {
            options.iter().find(|option| {
                let label = option.label.to_ascii_lowercase();
                label.contains("allow once") || label.contains("yes, proceed")
            })
        })
        .or_else(|| options.first())
        .map(|option| option.option_id.clone())
}

fn config_string(snapshot: &SessionSnapshot, id: &str) -> Option<String> {
    snapshot
        .config_options
        .iter()
        .find(|option| option.id == id)
        .map(|option| match &option.current_value {
            SessionConfigValue::String(value) => value.clone(),
            SessionConfigValue::Boolean(value) => value.to_string(),
        })
}

/// The session option `--mode` sets, per Agent, as the adapters name it:
/// a permission mode for Claude Code, Antigravity and Muse Code (Muse's
/// MSP adapter answers `permission_mode` and refuses anything else), and
/// the `mode` option for Grok Build and Codex, as before.
fn mode_config_id(agent: AgentKind) -> &'static str {
    if matches!(
        agent,
        AgentKind::Claude | AgentKind::Antigravity | AgentKind::Muse
    ) {
        "permission_mode"
    } else {
        "mode"
    }
}

fn session_transport(
    agent: AgentKind,
    transport: synchord_protocol::SessionTransport,
) -> Option<synchord_protocol::SessionTransport> {
    // Muse serves only MSP and the service refuses a session that names no
    // transport, so `--agent muse` needs `--transport msp` as Antigravity
    // needs `--transport antigravity_server`. Grok names none: ACP is its
    // only route and the service supplies it.
    matches!(
        agent,
        AgentKind::Codex | AgentKind::Claude | AgentKind::Antigravity | AgentKind::Muse
    )
    .then_some(transport)
}

async fn rpc_call(
    client: &RpcClient,
    method: &str,
    params: Value,
) -> Result<Value, RpcTransportError> {
    // A real Agent's session.create includes process start and, for Grok's
    // asking mode, the zero-token /always-approve setup. 30s dropped that
    // open while the service was still applying it.
    timeout(Duration::from_secs(90), client.call(method, params))
        .await
        .map_err(|_| RpcTransportError::ResponseDropped)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::ApprovalOption;

    fn option(id: &str, label: &str) -> ApprovalOption {
        ApprovalOption {
            option_id: id.to_owned(),
            label: label.to_owned(),
        }
    }

    #[test]
    fn approve_picks_once_not_the_persistent_bash_allow() {
        let grok_177 = vec![
            option("always-allow", "Yes, and don't ask again for bash commands"),
            option("allow-once", "Yes, proceed"),
            option("reject-once", "No, and tell Grok what to do differently"),
            option("reject-always", "No, and don't ask again for this command"),
        ];
        assert_eq!(
            chosen_approval_option(&grok_177).as_deref(),
            Some("allow-once")
        );

        let older = vec![
            option("allow-edits-session", "Allow for this session"),
            option("allow-once", "Allow once"),
            option("reject-once", "Reject"),
        ];
        assert_eq!(
            chosen_approval_option(&older).as_deref(),
            Some("allow-once")
        );
        assert_eq!(chosen_approval_option(&[]), None);
    }

    #[test]
    fn muse_sessions_name_the_msp_transport() {
        use synchord_protocol::SessionTransport;
        assert_eq!(
            session_transport(AgentKind::Muse, SessionTransport::Msp),
            Some(SessionTransport::Msp)
        );
        assert_eq!(
            session_transport(AgentKind::Claude, SessionTransport::Native),
            Some(SessionTransport::Native)
        );
        assert_eq!(
            session_transport(AgentKind::Antigravity, SessionTransport::AntigravityServer),
            Some(SessionTransport::AntigravityServer)
        );
        assert_eq!(
            session_transport(AgentKind::Grok, SessionTransport::Native),
            None
        );
    }

    #[test]
    fn mode_sets_each_agents_permission_option() {
        assert_eq!(mode_config_id(AgentKind::Muse), "permission_mode");
        assert_eq!(mode_config_id(AgentKind::Claude), "permission_mode");
        assert_eq!(mode_config_id(AgentKind::Antigravity), "permission_mode");
        assert_eq!(mode_config_id(AgentKind::Grok), "mode");
        assert_eq!(mode_config_id(AgentKind::Codex), "mode");
    }

    #[test]
    fn paste_code_probe_extracts_complete_link_and_reply_after_echo() {
        let partial = "Antigravity sign-in from another device. Its link follows.\r\nhttps://accounts.google.com/o/oauth2/v2/auth?prompt=select_account%20consent";
        assert_eq!(extract_auth_link(partial), None);

        let complete = format!("{partial}&state=abc\r\n");
        assert_eq!(
            extract_auth_link(&complete).as_deref(),
            Some(
                "https://accounts.google.com/o/oauth2/v2/auth?prompt=select_account%20consent&state=abc"
            )
        );

        let echo_only = "4/wrong-code\r\n";
        assert_eq!(extract_auth_code_reply(echo_only, "4/wrong-code"), None);

        let with_reply = "4/wrong-code\r\nAntigravity did not take that code: invalid_grant. Paste it again, or start the sign-in again for a new link.\r\n";
        assert_eq!(
            extract_auth_code_reply(with_reply, "4/wrong-code").as_deref(),
            Some(
                "Antigravity did not take that code: invalid_grant. Paste it again, or start the sign-in again for a new link."
            )
        );
    }
}
