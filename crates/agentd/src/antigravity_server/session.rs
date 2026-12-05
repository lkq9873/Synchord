use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde_json::{Value, json};
use synchord_protocol::{
    AgentImplementation, AgentKind, AgentPath, RpcClient, SessionConfigChangeBehavior,
    SessionConfigChoice, SessionConfigOption, SessionConfigValue, SessionEventKind, SessionQuota,
    SessionQuotaStatus, SessionSnapshot, ToolCallStatus, TurnId, TurnStatus,
};
use tokio::sync::{Mutex, watch};

use super::{
    account, agents,
    anchors::{Anchor, Anchors},
    connect::{Client, Stream},
    install, launch_options, orchestrator, policy,
    projection::{Outputs, Projection},
    shared,
};
use crate::{
    attachments::NativeTurn,
    event_journal::EventJournal,
    session::{SessionCapabilities, SessionIdentity, initial_session_snapshot, replacement_offer},
};

pub(crate) mod artifact_review;
mod catalog;
mod commands;
pub(crate) mod context;
mod copy;
mod feedback;
mod goal;
mod history;
mod interactions;
pub(crate) mod mentions;
mod removal;
mod side;
mod subagents;

pub(crate) use catalog::without_conversation as commands_without_conversation;
pub(crate) use side::delete_side_history;

struct Active {
    id: TurnId,
    start: u32,
    /// The Agent began it itself, on a background task's or a subagent's
    /// word: the server's own turn runs on from the person's last words.
    continued: bool,
    is_compact: bool,
    checkpoint: Option<(u32, Value)>,
    seen_running: bool,
    cancelled: bool,
    protocol_failed: bool,
    /// Why the server says this run ended, when it says.
    termination: Option<String>,
    projection: Projection,
}

/// A turn that ended while a command of its own still ran. The server puts
/// a command that outlasts its wait in the background and lets the model end
/// its run; the command's row is still that turn's, and finishes with it.
struct Trailing {
    id: TurnId,
    start: u32,
    /// One past the turn's last step.
    end: u32,
    projection: Projection,
}

/// How many finished turns are followed for a command still running.
const MAX_TRAILING: usize = 8;

#[derive(Clone)]
pub(crate) struct ServerSession {
    native_id: Arc<str>,
    version: Arc<str>,
    workspace: AgentPath,
    directories: Arc<Mutex<Vec<String>>>,
    trajectory_id: Arc<Mutex<String>>,
    mode: Arc<Mutex<String>>,
    interactions: Arc<Mutex<interactions::State>>,
    interaction_delivery: Arc<Mutex<()>>,
    inputs: crate::user_input::Inputs,
    /// The questions of subagents, which no turn's beginning withdraws.
    child_inputs: crate::user_input::Inputs,
    /// The subagents this conversation started, as its stream tells of them.
    subagents: Arc<Mutex<subagents::State>>,
    /// The conversation's native `/goal` state, tracked from stream updates.
    goal: Arc<Mutex<goal::State>>,
    snapshot: Arc<Mutex<SessionSnapshot>>,
    desktop: RpcClient,
    journal: EventJournal,
    delivery: Arc<Mutex<()>>,
    context_refresh: Arc<Mutex<()>>,
    operation: Arc<Mutex<()>>,
    active: Arc<Mutex<Option<Active>>>,
    local_turn: Arc<Mutex<Option<TurnId>>>,
    /// Finished turns whose background commands have not ended yet.
    trailing: Arc<Mutex<Vec<Trailing>>>,
    /// How many steps the conversation had when its last turn ended. With no
    /// turn running, a step at or past this is a run the server began itself.
    frontier: Arc<Mutex<u32>>,
    anchors: Arc<Mutex<Anchors>>,
    model: Arc<Mutex<String>>,
    custom_orchestrator: bool,
    orchestrator: Arc<Mutex<Option<orchestrator::State>>>,
    /// Start-time custom agent name (`GetAgentScripts` / `agentScriptItem`).
    agent_variant: Option<String>,
    /// Start-time appended prompt and tool restrictions (`session.launchOptions`).
    launch_options: Arc<synchord_protocol::SessionLaunchOptions>,
    /// Custom agent choices discovered for this workspace, for `config_options`.
    available_agents: Arc<Vec<SessionConfigChoice>>,
    quota: Arc<Mutex<SessionQuota>>,
    /// Recorded only on saved side conversations (`SIDE_QUESTION`).
    side_parent: Option<crate::persistence::StoredSessionParent>,
    desktop_mcp: Option<crate::desktop_mcp::DesktopMcp>,
    team: Option<crate::team::mcp::TeamMcp>,
    owned_mcp_servers: Arc<Vec<String>>,
    closing: Arc<AtomicBool>,
    stop: watch::Sender<bool>,
}

impl ServerSession {
    pub(crate) fn leads_team(&self) -> bool {
        self.team.as_ref().is_some_and(|team| team.is_open())
    }

    pub(crate) async fn native_title(
        &self,
    ) -> Result<Option<(String, synchord_protocol::SessionTitleSource)>, String> {
        if self.closing.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let client = shared().client().await?;
        let listing = client.call("GetAllCascadeTrajectories", &json!({})).await?;
        Ok(match &self.side_parent {
            Some(parent) => {
                native_side_summary_title(&listing, &self.native_id, &parent.native_session_id)
            }
            None => native_summary_title(&listing, &self.native_id),
        })
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn launch(
        desktop: RpcClient,
        workspace: AgentPath,
        model: Option<String>,
        effort: Option<String>,
        permission: Option<String>,
        start_choices: Option<synchord_protocol::SessionStartChoices>,
        identity: SessionIdentity,
        journal: EventJournal,
        desktop_tools: crate::desktop_tools::DesktopTools,
        team: Option<crate::team::LeadLaunch>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let side_parent = identity.attached_to.clone();
        let is_side = side_parent.is_some();
        if is_side && identity.allow_replacement {
            return Err(
                "Saved side conversations must retain their original native identity.".into(),
            );
        }
        let start_choices = start_choices.unwrap_or_default();
        if is_side && start_choices.agent_variant.is_some() {
            return Err(
                "Antigravity side conversations inherit their parent's context and cannot select a custom agent."
                    .into(),
            );
        }
        let requested_agent = if is_side {
            None
        } else {
            agents::resolve_requested(
                start_choices.agent_variant.as_deref(),
                identity.restored_snapshot.as_ref(),
            )?
        };
        let launch_options_id = identity
            .attached_to
            .as_ref()
            .map_or(&identity.session_id, |parent| &parent.session_id);
        let launch_options = Arc::new(launch_options::read(journal.root(), launch_options_id)?);
        let directories = crate::session_directories::read(journal.root(), &identity.session_id);
        let mode = policy::resolve(permission.as_deref(), identity.restored_snapshot.as_ref())?;
        let client = shared().client().await?;
        let effective_version = shared().effective_version().await;
        launch_options::ensure_supported(&launch_options, effective_version.as_deref())?;
        let custom_orchestrator =
            !is_side && orchestrator::supports_custom(effective_version.as_deref());
        if !custom_orchestrator && start_choices.has_orchestrator_fields() {
            return Err(
                "Choosing Orchestrator's plan and execution models requires Antigravity language server 2.34.0 or later"
                    .into(),
            );
        }
        let status = offered(&client).await?;
        // An explicit choice is never replaced. A saved one that is no longer
        // offered must not lock its conversation: it moves on, and says so.
        let saved = saved_model(identity.restored_snapshot.as_ref());
        let (requested, retired, legacy_hint, orch_state, native_model) = if custom_orchestrator {
            let (requested, retired, legacy_hint) = match model {
                Some(model) => {
                    if orchestrator::is_any_orchestrator_name(&model) {
                        if !orchestrator::available(&status) {
                            return Err(
                                "Antigravity does not currently offer multiple models for Orchestrator"
                                    .into(),
                            );
                        }
                        (
                            orchestrator::MODEL_ID.to_owned(),
                            None,
                            orchestrator::is_hardcoded_label(&model).then_some(model),
                        )
                    } else {
                        let label = orchestrator::offered_non_orchestrator_label(&status, &model)
                            .ok_or_else(|| {
                            format!("Antigravity does not currently offer model {model}")
                        })?;
                        (label, None, None)
                    }
                }
                None => match saved.as_deref() {
                    Some(saved_name) if orchestrator::is_any_orchestrator_name(saved_name) => {
                        if orchestrator::available(&status) {
                            (
                                orchestrator::MODEL_ID.to_owned(),
                                None,
                                orchestrator::is_hardcoded_label(saved_name)
                                    .then(|| saved_name.to_owned()),
                            )
                        } else {
                            let fallback = orchestrator::default_plan_model(&status)
                                .ok_or("Antigravity did not report any model for this account")?;
                            (fallback, saved.clone(), None)
                        }
                    }
                    Some(saved_name) => {
                        match orchestrator::offered_non_orchestrator_label(&status, saved_name) {
                            Some(label) => (label, None, None),
                            None => {
                                let fallback = orchestrator::default_plan_model(&status).ok_or(
                                    "Antigravity did not report any model for this account",
                                )?;
                                (fallback, saved.clone(), None)
                            }
                        }
                    }
                    None => {
                        let fallback = orchestrator::default_plan_model(&status)
                            .ok_or("Antigravity did not report any model for this account")?;
                        (fallback, None, None)
                    }
                },
            };
            if orchestrator::is_custom_name(&requested) {
                if effort
                    .as_deref()
                    .is_some_and(|e| !e.is_empty() && e != "default")
                {
                    return Err(
                        "Choose Orchestrator reasoning effort through the plan and execution model options"
                            .into(),
                    );
                }
                let (saved_plan, saved_exec) =
                    orchestrator::State::from_snapshot(identity.restored_snapshot.as_ref());
                let plan_base = match start_choices.orchestrator_plan_model.as_deref() {
                    Some(wanted) => orchestrator::offered_non_orchestrator_label(&status, wanted)
                        .ok_or_else(|| {
                        format!("Antigravity does not currently offer model {wanted}")
                    })?,
                    None => saved_plan
                        .as_deref()
                        .and_then(|s| orchestrator::offered_non_orchestrator_label(&status, s))
                        .or_else(|| {
                            legacy_hint
                                .as_deref()
                                .and_then(|legacy| orchestrator::legacy_plan_hint(&status, legacy))
                        })
                        .or_else(|| orchestrator::default_plan_model(&status))
                        .ok_or("Antigravity did not report any model for this account")?,
                };
                let plan_model = super::model_menu::with_effort(
                    &status,
                    &plan_base,
                    start_choices.orchestrator_plan_effort.as_deref(),
                )?;
                let exec_base = match start_choices.orchestrator_execution_model.as_deref() {
                    Some(wanted) => orchestrator::offered_non_orchestrator_label(&status, wanted)
                        .ok_or_else(|| {
                        format!("Antigravity does not currently offer model {wanted}")
                    })?,
                    None => saved_exec
                        .as_deref()
                        .and_then(|s| orchestrator::offered_non_orchestrator_label(&status, s))
                        .filter(|candidate| {
                            resolve_model(&status, candidate).ok()
                                != resolve_model(&status, &plan_model).ok()
                        })
                        .or_else(|| orchestrator::default_execution_model(&status, &plan_model))
                        .ok_or(
                            "Antigravity does not currently offer multiple models for Orchestrator",
                        )?,
                };
                let execution_model = super::model_menu::with_effort(
                    &status,
                    &exec_base,
                    start_choices.orchestrator_execution_effort.as_deref(),
                )?;
                let orch = orchestrator::State {
                    plan_model,
                    execution_model,
                };
                let (native_plan, _) = orch.resolve_distinct_enums(&status)?;
                (requested, retired, legacy_hint, Some(orch), native_plan)
            } else {
                if start_choices.has_orchestrator_fields() {
                    return Err(
                        "Orchestrator plan and execution models can be chosen only with the Orchestrator model"
                            .into(),
                    );
                }
                let requested =
                    super::model_menu::with_effort(&status, &requested, effort.as_deref())?;
                let native_model = resolve_model(&status, &requested)?;
                (requested, retired, None, None, native_model)
            }
        } else {
            let (requested, retired) = match model {
                Some(model) => (
                    offered_label(&status, &model).ok_or_else(|| {
                        format!("Antigravity does not currently offer model {model}")
                    })?,
                    None,
                ),
                None => match saved.as_deref().map(|saved| offered_label(&status, saved)) {
                    Some(Some(label)) => (label, None),
                    Some(None) => (default_label(&status)?, saved.clone()),
                    None => (default_label(&status)?, None),
                },
            };
            let requested = super::model_menu::with_effort(&status, &requested, effort.as_deref())?;
            let native_model = resolve_model(&status, &requested)?;
            (requested, retired, None, None, native_model)
        };
        let _ = legacy_hint;
        if requested_agent.is_some()
            && (orch_state.is_some() || orchestrator::is_any_orchestrator_name(&requested))
        {
            return Err(
                "Custom agents cannot be combined with Orchestrator mode; choose a single model or the Default agent."
                    .into(),
            );
        }
        let discovered_agents = if is_side {
            Vec::new()
        } else if requested_agent.is_some()
            && (identity.native_session_id.is_none() || identity.allow_replacement)
        {
            agents::discover(&client, &workspace, &directories).await?
        } else {
            agents::discover(&client, &workspace, &directories)
                .await
                .unwrap_or_default()
        };
        let resolve_agent_item = |wanted: Option<&str>| -> Result<Option<Value>, String> {
            let Some(wanted) = wanted else {
                return Ok(None);
            };
            let found = discovered_agents
                .iter()
                .find(|candidate| candidate.choice.value == wanted)
                .map(|candidate| candidate.item.clone())
                .ok_or_else(|| format!("Antigravity does not list agent {wanted}"))?;
            Ok(Some(found))
        };
        let mut native_id = identity
            .native_session_id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let trajectory = if identity.native_session_id.is_some() {
            match trajectory(&client, &native_id).await {
                Ok(value) => value,
                Err(error) if !identity.allow_replacement => {
                    return Err(replacement_offer(
                        "Antigravity language server",
                        &native_id,
                        error,
                    ));
                }
                Err(_) => {
                    let agent_item = resolve_agent_item(requested_agent.as_deref())?;
                    native_id = uuid::Uuid::new_v4().to_string();
                    create(
                        &client,
                        &native_id,
                        &workspace,
                        &directories,
                        &native_model,
                        &mode,
                        agent_item.as_ref(),
                    )
                    .await?;
                    trajectory(&client, &native_id).await?
                }
            }
        } else {
            let agent_item = resolve_agent_item(requested_agent.as_deref())?;
            create(
                &client,
                &native_id,
                &workspace,
                &directories,
                &native_model,
                &mode,
                agent_item.as_ref(),
            )
            .await?;
            trajectory(&client, &native_id).await?
        };
        let active_agent = if is_side {
            None
        } else {
            agents::trajectory_agent_name(&trajectory).or(requested_agent)
        };
        if active_agent.is_some()
            && (orch_state.is_some() || orchestrator::is_any_orchestrator_name(&requested))
        {
            return Err(
                "Custom agents cannot be combined with Orchestrator mode; choose a single model or the Default agent."
                    .into(),
            );
        }
        let available_agents: Vec<SessionConfigChoice> = if is_side {
            Vec::new()
        } else {
            discovered_agents
                .into_iter()
                .map(|agent| agent.choice)
                .collect()
        };
        if !idle(&trajectory) {
            return Err("Antigravity reports this conversation still running; Synchord will not adopt another client's active invocation".into());
        }
        if is_side
            && trajectory
                .pointer("/trajectory/metadata/parentConversationId")
                .and_then(Value::as_str)
                .is_some_and(|p| !p.is_empty())
        {
            return Err(
                "Antigravity side conversations cannot adopt a subagent trajectory.".into(),
            );
        }
        if identity.native_session_id.as_ref() == Some(&native_id) {
            if is_side {
                policy::resume_side_with_directories(
                    &client,
                    &native_id,
                    &workspace,
                    &directories,
                    &mode,
                    &trajectory,
                )
                .await?;
            } else {
                policy::resume_with_directories(
                    &client,
                    &native_id,
                    &workspace,
                    &directories,
                    &mode,
                    &trajectory,
                )
                .await?;
            }
        }
        if orch_state.is_some() {
            orchestrator::set_plan_execute_annotation(&client, &native_id, true).await?;
        } else if custom_orchestrator
            && saved
                .as_deref()
                .is_some_and(orchestrator::is_any_orchestrator_name)
        {
            orchestrator::set_plan_execute_annotation(&client, &native_id, false).await?;
        }
        let capability_model = orch_state
            .as_ref()
            .map_or(requested.as_str(), |state| state.plan_model.as_str());
        let mut snapshot = initial_session_snapshot(
            &identity,
            workspace.clone(),
            options_for(
                &status,
                &requested,
                &mode,
                custom_orchestrator,
                orch_state.as_ref(),
                active_agent.as_deref(),
                &available_agents,
            ),
            Vec::new(),
            session_capabilities(&status, capability_model, is_side),
        );
        snapshot.runtime = synchord_protocol::SessionRuntimeState::Ready;
        let mut anchors = if identity
            .native_session_id
            .as_ref()
            .is_some_and(|old| old != &native_id)
        {
            // The replaced conversation's coordinates and grants name another
            // cascade. Left on disk, they would refuse this one's next open.
            let fresh = Anchors::new(&native_id);
            fresh.save(journal.root(), &identity.session_id)?;
            fresh
        } else {
            Anchors::load(journal.root(), &identity.session_id, &native_id)?
        };
        // A successful native rewind remains authoritative even if the
        // coordinate write failed; reconcile against the durable context.
        {
            let events =
                EventJournal::read_passive_all(journal.root(), &identity.session_id)?.events;
            let retained = crate::session::held_turns(&events);
            anchors
                .turns
                .retain(|a| retained.iter().any(|t| t.id == a.turn_id));
        }
        let closed_to_messages = identity
            .restored_snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.messages_closed.is_some());
        let (desktop_mcp, team) = if is_side || closed_to_messages {
            (None, None)
        } else {
            let desktop_mcp = crate::desktop_mcp::DesktopMcp::start(
                desktop.clone(),
                AgentKind::Antigravity,
                identity.session_id.clone(),
                journal.clone(),
                desktop_tools,
            )
            .await?;
            let team = crate::team::mcp::TeamMcp::for_lead(team).await?;
            (desktop_mcp, team)
        };
        Ok(Self::finish_launch(
            &client,
            &status,
            native_id,
            &trajectory,
            workspace,
            directories,
            requested,
            mode,
            snapshot,
            anchors,
            desktop,
            journal,
            side_parent,
            desktop_mcp,
            team,
            custom_orchestrator,
            orch_state,
            active_agent,
            launch_options,
            available_agents,
            retired,
        )
        .await?)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn finish_launch(
        client: &Client,
        status: &Value,
        native_id: String,
        trajectory: &Value,
        workspace: AgentPath,
        directories: Vec<String>,
        requested: String,
        mode: String,
        snapshot: SessionSnapshot,
        anchors: Anchors,
        desktop: RpcClient,
        journal: EventJournal,
        side_parent: Option<crate::persistence::StoredSessionParent>,
        desktop_mcp: Option<crate::desktop_mcp::DesktopMcp>,
        team: Option<crate::team::mcp::TeamMcp>,
        custom_orchestrator: bool,
        orch_state: Option<orchestrator::State>,
        agent_variant: Option<String>,
        launch_options: Arc<synchord_protocol::SessionLaunchOptions>,
        available_agents: Vec<SessionConfigChoice>,
        retired: Option<String>,
    ) -> Result<Self, String> {
        let is_side = side_parent.is_some();
        let trajectory_id = trajectory
            .pointer("/trajectory/trajectoryId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or("Antigravity trajectory identity is missing")?
            .to_owned();
        let initial_frontier = step_count(trajectory)?;
        let min_step = anchors
            .side_start
            .unwrap_or(if is_side { initial_frontier } else { 0 });
        let stream = subscribe(client, &native_id).await?;
        let quota_windows = match &orch_state {
            Some(state) => state.quota_windows(status),
            None => model_allowance(status, &requested),
        };
        let quota = SessionQuota {
            revision: 1,
            status: SessionQuotaStatus::Ready,
            windows: quota_windows,
            read_at_ms: Some(crate::muse_allowance::now_ms()),
            unavailable_reason: None,
        };
        let mut subagents = subagents::State::recorded_from(snapshot.tasks.as_ref(), min_step);
        subagents.seed_trajectory(
            &native_id,
            trajectory,
            &anchors,
            &shared().conversation_folder(&native_id),
        );
        let initial_tasks = subagents.initial_tasks();
        let goal_state = goal::State::from_snapshot(snapshot.goal.as_ref());
        let version: Arc<str> = shared()
            .effective_version()
            .await
            .unwrap_or_else(|| install::VERSION.to_owned())
            .into();
        let owned_mcp_servers: Arc<Vec<String>> = Arc::new(
            desktop_mcp
                .iter()
                .flat_map(crate::desktop_mcp::DesktopMcp::antigravity_servers)
                .map(|(name, _)| name)
                .chain(team.iter().map(|team| team.antigravity_config().0))
                .collect(),
        );
        let session = Self {
            native_id: native_id.into(),
            version,
            workspace,
            directories: Arc::new(Mutex::new(directories)),
            trajectory_id: Arc::new(Mutex::new(trajectory_id)),
            mode: Arc::new(Mutex::new(mode)),
            interactions: Arc::new(Mutex::new(interactions::State::default())),
            interaction_delivery: Arc::new(Mutex::new(())),
            inputs: crate::user_input::Inputs::default(),
            child_inputs: crate::user_input::Inputs::default(),
            subagents: Arc::new(Mutex::new(subagents)),
            goal: Arc::new(Mutex::new(goal_state)),
            snapshot: Arc::new(Mutex::new(snapshot)),
            desktop,
            journal,
            delivery: Arc::new(Mutex::new(())),
            context_refresh: Arc::new(Mutex::new(())),
            operation: Arc::new(Mutex::new(())),
            active: Arc::new(Mutex::new(None)),
            local_turn: Arc::new(Mutex::new(None)),
            trailing: Arc::new(Mutex::new(Vec::new())),
            frontier: Arc::new(Mutex::new(initial_frontier)),
            anchors: Arc::new(Mutex::new(anchors)),
            model: Arc::new(Mutex::new(requested)),
            custom_orchestrator,
            orchestrator: Arc::new(Mutex::new(orch_state)),
            agent_variant,
            launch_options,
            available_agents: Arc::new(available_agents),
            quota: Arc::new(Mutex::new(quota)),
            side_parent,
            desktop_mcp,
            team,
            owned_mcp_servers,
            closing: Arc::new(AtomicBool::new(false)),
            stop: watch::channel(false).0,
        };
        if let Some(servers) = &session.desktop_mcp {
            servers
                .attach(session.snapshot.clone(), session.delivery.clone())
                .await;
        }
        // The native catalog is a convenience; a conversation opens without it.
        let commands = match session.command_options().await {
            Ok(commands) => commands,
            Err(_) => catalog::controls_for(is_side),
        };
        session
            .emit(None, SessionEventKind::CommandsChanged { commands })
            .await;
        session
            .emit(
                None,
                SessionEventKind::ConfigOptionsChanged {
                    config_options: session.snapshot().await.config_options,
                },
            )
            .await;
        session
            .emit(
                None,
                SessionEventKind::TasksChanged {
                    tasks: initial_tasks,
                },
            )
            .await;
        let watch_session = session.clone();
        let generation = client.generation;
        tokio::spawn(async move {
            watch_session.observe(stream, generation).await;
        });
        if let Some(retired) = retired {
            session
                .emit(
                    None,
                    SessionEventKind::Notice {
                        level: synchord_protocol::NoticeLevel::Warning,
                        text: format!(
                            "Antigravity no longer offers {retired}; this conversation now uses {}",
                            session.model.lock().await
                        ),
                    },
                )
                .await;
        }
        Ok(session)
    }

    pub(crate) fn agent(&self) -> AgentImplementation {
        AgentImplementation {
            id: AgentKind::Antigravity,
            name: "Antigravity".into(),
            version: self.version.to_string(),
            protocol_version: 1,
        }
    }
    pub(crate) fn native_session_id(&self) -> &str {
        &self.native_id
    }
    pub(crate) async fn snapshot(&self) -> SessionSnapshot {
        self.snapshot.lock().await.clone()
    }

    pub(crate) async fn start_turn(&self, turn: NativeTurn) -> Result<TurnId, String> {
        self.start_turn_with_mentions(turn, Vec::new()).await
    }

    pub(crate) async fn start_turn_with_mentions(
        &self,
        turn: NativeTurn,
        mentions: Vec<synchord_protocol::ContextMention>,
    ) -> Result<TurnId, String> {
        self.start_turn_full(turn, mentions, true).await
    }

    pub(super) async fn start_turn_inner(
        &self,
        turn: NativeTurn,
        unpause_goal: bool,
    ) -> Result<TurnId, String> {
        self.start_turn_full(turn, Vec::new(), unpause_goal).await
    }

    async fn start_turn_full(
        &self,
        turn: NativeTurn,
        mentions: Vec<synchord_protocol::ContextMention>,
        unpause_goal: bool,
    ) -> Result<TurnId, String> {
        let _operation = self.operation.lock().await;
        if self.closing.load(Ordering::Acquire) {
            return Err("Antigravity conversation is closed".into());
        }
        if self.active.lock().await.is_some() || self.local_turn.lock().await.is_some() {
            return Err("a turn is already running in this session".into());
        }
        if self.side_parent.is_some() {
            if turn.model_for_turn.is_some() {
                return Err("A side conversation does not take a one-turn model.".into());
            }
            crate::codex_session::side::validate_prompt(&turn.display_prompt)?;
            if turn.skill.is_some()
                || !turn.attachments.is_empty()
                || !turn.images.is_empty()
                || !turn.files.is_empty()
                || !mentions.is_empty()
            {
                return Err("Saved side conversations accept text questions only.".into());
            }
        }
        if turn.allow_commands
            && turn.skill.is_none()
            && let Some(command) = crate::session::user_shell_command(&turn.display_prompt)
        {
            if self.side_parent.is_some() {
                return Err("Run shell commands in the main conversation.".into());
            }
            if !mentions.is_empty() {
                return Err("Shell commands take no @ context mentions.".into());
            }
            let command = command.to_owned();
            return self.start_composer_shell(turn, command).await;
        }
        if let Some(command) = commands::parse(&turn)? {
            if !mentions.is_empty() {
                return Err("Local slash commands take no @ context mentions.".into());
            }
            return self.start_local_turn(turn, command).await;
        }
        let client = shared().client().await?;
        let (start, idle) = standing(&client, &self.native_id).await?;
        if !idle {
            return Err("Antigravity conversation is not idle".into());
        }
        let status = offered(&client).await?;
        let standing = self.effective_plan_label().await;
        let temporary = turn
            .model_for_turn
            .as_ref()
            .map(|model| {
                offered_label(&status, model)
                    .ok_or_else(|| {
                        format!("Antigravity does not currently offer model {model} for one turn.")
                    })
                    .and_then(|label| resolve_model(&status, &label).map(|native| (label, native)))
            })
            .transpose()?;
        let (label, mut cascade_config, custom_spec) = if let Some((label, native)) = &temporary {
            let mut cascade_config = if self.agent_variant.is_some() {
                config_for_custom_agent(native)
            } else {
                config(native)
            };
            let mut custom_spec = None;
            self.apply_turn_policies(&mut cascade_config, &mut custom_spec)
                .await?;
            (label.as_str(), cascade_config, custom_spec)
        } else {
            let (cascade_config, custom_spec) = self.build_turn_request_configs(&status).await?;
            (standing.as_str(), cascade_config, custom_spec)
        };
        let turn_settings = super::settings::turn_settings(&client).await;
        if turn_settings.use_ai_credits {
            cascade_config["plannerConfig"]["useAiCredits"] = json!(true);
        }
        if let Some(review_mode) = turn_settings.artifact_review_mode {
            cascade_config["plannerConfig"]["toolConfig"]["notifyUser"]["artifactReviewMode"] =
                json!(review_mode);
        }
        self.snapshot.lock().await.image_input_supported = image_input_support(&status, &standing);
        // Pictures go as the server's own media input, which the model is
        // given with the message (measured on 2.19.1; its older `images`
        // field is ignored). The account's listing says which models take
        // them, and one that does not is said so before anything is sent.
        if !turn.images.is_empty() && !takes_images(&status, label) {
            return Err(format!(
                "{label} does not take pictures. Choose another model, or send the message without them"
            ));
        }
        // A PDF, Word or PowerPoint file goes the same way: measured on
        // 2.19.1 with Gemini 3.8 Flash, the only models it was measured on.
        if !turn.files.is_empty() && !label.starts_with("Gemini") {
            return Err(format!(
                "{label} does not take files here. Choose a Gemini model, or send the message without them"
            ));
        }
        let media: Vec<Value> = turn
            .images
            .iter()
            .map(|image| json!({"mimeType":image.media_type,"inlineData":image.data_base64}))
            .chain(
                turn.files
                    .iter()
                    .map(|file| json!({"mimeType":file.media_type,"inlineData":file.data_base64})),
            )
            .collect();
        let (mut items, skill) = self
            .items(&turn.prompt, turn.skill.as_ref(), turn.allow_commands)
            .await?;
        let resolved_mentions = self.resolve_mentions(&client, &mentions).await?;
        if !resolved_mentions.items.is_empty() {
            let mut combined = resolved_mentions.items;
            combined.append(&mut items);
            items = combined;
        }
        let context = if self.side_parent.is_none() {
            self.journal
                .composer_shell
                .pending(&self.journal, &turn.display_prompt, turn.allow_commands)
                .await
        } else {
            None
        };
        if let Some(context) = &context {
            items.push(json!({"text":context}));
        }
        let is_compact = (turn.allow_commands || turn.skill.is_some())
            && context::is_compact_prompt(&turn.prompt, turn.skill.as_ref());
        if is_compact {
            let has_input = start > 0
                && trajectory(&client, &self.native_id)
                    .await
                    .is_ok_and(|traj| context::has_user_input(&traj));
            if !has_input {
                return Err("Nothing to compact yet.".into());
            }
        }
        let id = TurnId::new();
        {
            let mut anchors = self.anchors.lock().await;
            anchors.turns.push(Anchor {
                turn_id: id.clone(),
                step_index: start,
            });
            let session = self.snapshot.lock().await.session_id.clone();
            if let Err(error) = anchors.save(self.journal.root(), &session) {
                anchors.turns.pop();
                return Err(error);
            }
        }
        *self.active.lock().await = Some(Active {
            id: id.clone(),
            start,
            continued: false,
            is_compact,
            checkpoint: None,
            seen_running: false,
            cancelled: false,
            protocol_failed: false,
            termination: None,
            projection: self.projection(),
        });
        self.inputs.begin(id.clone()).await;
        self.interactions.lock().await.seen.clear();
        self.emit(
            Some(id.clone()),
            SessionEventKind::TurnStarted {
                prompt: turn.display_prompt,
                attachments: turn.attachments,
                skill,
                mentions: resolved_mentions.summaries,
                origin: turn.origin,
            },
        )
        .await;
        if is_compact {
            self.context_compact_started(&id).await;
        }
        if unpause_goal {
            self.unpause_goal_for_turn().await;
        }
        let mut request = json!({
            "cascadeId": &*self.native_id,
            "items": items,
            "cascadeConfig": cascade_config,
        });
        if let Some((model, _)) = temporary {
            self.emit(Some(id.clone()), crate::turn_model::selected(model))
                .await;
        }
        if let Some(spec) = custom_spec {
            request["customAgentSpec"] = spec;
        }
        if !media.is_empty() {
            request["media"] = Value::Array(media);
        }
        if let Err(error) = client.call("SendUserCascadeMessage", &request).await {
            self.fail(&id, error.clone()).await;
            if is_compact {
                return Err(error);
            }
        } else if context.is_some() {
            self.journal.composer_shell.delivered().await;
        }
        Ok(id)
    }

    pub(crate) async fn cancel_turn(&self, id: &TurnId) -> Result<bool, String> {
        // Native cancellation names the cascade, not a particular invocation.
        // Keep a following turn from starting while this request is in flight.
        let _operation = self.operation.lock().await;
        if self.journal.composer_shell.cancel(Some(id)) {
            return Ok(true);
        }
        {
            let mut local = self.local_turn.lock().await;
            if local.as_ref() == Some(id) {
                self.emit(
                    Some(id.clone()),
                    SessionEventKind::TurnCompleted {
                        status: TurnStatus::Cancelled,
                        stop_reason: "cancelled".into(),
                    },
                )
                .await;
                *local = None;
                return Ok(true);
            }
        }
        let _decisions = self.interaction_delivery.lock().await;
        {
            let mut active = self.active.lock().await;
            let Some(turn) = active.as_mut().filter(|a| &a.id == id) else {
                return Ok(false);
            };
            turn.cancelled = true;
        }
        self.reject_pending(id).await;
        self.cancel_mcp();
        let result = async {
            let client = shared().client().await?;
            client
                .call(
                    "CancelCascadeInvocation",
                    &json!({"cascadeId":&*self.native_id, "killBackgroundTasks":true}),
                )
                .await
        }
        .await;
        // The server refuses to cancel a cascade that has already stopped.
        if let Err(error) = result
            && !self.stopped().await
        {
            if let Some(turn) = self.active.lock().await.as_mut().filter(|a| &a.id == id) {
                turn.cancelled = false;
            }
            return Err(error);
        }
        let session = self.clone();
        let id = id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if let Ok(client) = shared().client().await
                && let Ok((_, true)) = standing(&client, &session.native_id).await
            {
                session
                    .finish(&id, TurnStatus::Cancelled, "cancelled")
                    .await;
            }
        });
        Ok(true)
    }

    pub(crate) async fn set_config_option(
        &self,
        key: String,
        value: SessionConfigValue,
    ) -> Result<Vec<SessionConfigOption>, Box<dyn std::error::Error + Send + Sync>> {
        let _operation = self.operation.lock().await;
        if self.active.lock().await.is_some() || self.local_turn.lock().await.is_some() {
            return Err(
                "Wait for the Antigravity turn to finish before changing its settings".into(),
            );
        }
        let is_orch_option = matches!(
            key.as_str(),
            orchestrator::PLAN_MODEL_OPTION
                | orchestrator::PLAN_EFFORT_OPTION
                | orchestrator::EXEC_MODEL_OPTION
                | orchestrator::EXEC_EFFORT_OPTION
        );
        if is_orch_option && !self.custom_orchestrator {
            return Err("This Antigravity configuration is unavailable".into());
        }
        if key == agents::OPTION_ID {
            return Err(
                "Antigravity's agent is chosen when a conversation starts; start a new conversation to switch agents."
                    .into(),
            );
        }
        if key != "model"
            && key != "reasoning_effort"
            && key != "permission_mode"
            && !is_orch_option
        {
            return Err("This Antigravity configuration is unavailable".into());
        }
        if key == "permission_mode" && self.side_parent.is_some() {
            return Err(
                "Antigravity side conversations inherit permissions from their parent conversation."
                    .into(),
            );
        }
        let SessionConfigValue::String(value) = value else {
            return Err("Antigravity model selection requires a label".into());
        };
        let client = shared().client().await?;
        let status = client.call("GetUserStatus", &json!({})).await?;
        if key == "model" {
            if self.agent_variant.is_some() && orchestrator::is_any_orchestrator_name(&value) {
                return Err(
                    "Custom agents cannot be combined with Orchestrator mode; choose a single model or start a new conversation with the Default agent."
                        .into(),
                );
            }
            if self.custom_orchestrator && orchestrator::is_any_orchestrator_name(&value) {
                if !orchestrator::available(&status) {
                    return Err(
                        "Antigravity does not currently offer multiple models for Orchestrator"
                            .into(),
                    );
                }
                let next = if let Some(existing) = self.orchestrator.lock().await.clone() {
                    existing
                } else {
                    let plan_model = orchestrator::is_hardcoded_label(&value)
                        .then(|| orchestrator::legacy_plan_hint(&status, &value))
                        .flatten()
                        .or_else(|| orchestrator::default_plan_model(&status))
                        .ok_or("Antigravity did not report any model for this account")?;
                    let execution_model =
                        orchestrator::default_execution_model(&status, &plan_model).ok_or(
                            "Antigravity does not currently offer multiple models for Orchestrator",
                        )?;
                    orchestrator::State {
                        plan_model,
                        execution_model,
                    }
                };
                next.resolve_distinct_enums(&status)?;
                orchestrator::set_plan_execute_annotation(&client, &self.native_id, true).await?;
                {
                    let mut quota = self.quota.lock().await;
                    quota.revision += 1;
                    quota.status = SessionQuotaStatus::Ready;
                    quota.windows = next.quota_windows(&status);
                    quota.read_at_ms = Some(crate::muse_allowance::now_ms());
                }
                *self.orchestrator.lock().await = Some(next);
                *self.model.lock().await = orchestrator::MODEL_ID.to_owned();
            } else {
                let label = if self.custom_orchestrator {
                    orchestrator::offered_non_orchestrator_label(&status, &value)
                } else {
                    offered_label(&status, &value)
                }
                .ok_or_else(|| format!("Antigravity does not currently offer model {value}"))?;
                if self.is_custom_orchestrator_active().await {
                    orchestrator::set_plan_execute_annotation(&client, &self.native_id, false)
                        .await?;
                    *self.orchestrator.lock().await = None;
                }
                {
                    let mut quota = self.quota.lock().await;
                    quota.revision += 1;
                    quota.status = SessionQuotaStatus::Ready;
                    quota.windows = model_allowance(&status, &label);
                    quota.read_at_ms = Some(crate::muse_allowance::now_ms());
                }
                *self.model.lock().await = label;
            }
        } else if key == "reasoning_effort" {
            if self.is_custom_orchestrator_active().await {
                return Err(
                    "Choose Orchestrator reasoning effort through the plan and execution model options"
                        .into(),
                );
            }
            let label =
                super::model_menu::with_effort(&status, &self.model.lock().await, Some(&value))?;
            {
                let mut quota = self.quota.lock().await;
                quota.revision += 1;
                quota.status = SessionQuotaStatus::Ready;
                quota.windows = model_allowance(&status, &label);
                quota.read_at_ms = Some(crate::muse_allowance::now_ms());
            }
            *self.model.lock().await = label;
        } else if is_orch_option {
            let mut next = self
                .orchestrator
                .lock()
                .await
                .clone()
                .ok_or("This Antigravity configuration is unavailable")?;
            match key.as_str() {
                orchestrator::PLAN_MODEL_OPTION => {
                    next.plan_model = orchestrator::offered_non_orchestrator_label(&status, &value)
                        .ok_or_else(|| {
                            format!("Antigravity does not currently offer model {value}")
                        })?;
                }
                orchestrator::PLAN_EFFORT_OPTION => {
                    next.plan_model =
                        super::model_menu::with_effort(&status, &next.plan_model, Some(&value))?;
                }
                orchestrator::EXEC_MODEL_OPTION => {
                    next.execution_model = orchestrator::offered_non_orchestrator_label(
                        &status, &value,
                    )
                    .ok_or_else(|| format!("Antigravity does not currently offer model {value}"))?;
                }
                orchestrator::EXEC_EFFORT_OPTION => {
                    next.execution_model = super::model_menu::with_effort(
                        &status,
                        &next.execution_model,
                        Some(&value),
                    )?;
                }
                _ => unreachable!(),
            }
            next.resolve_distinct_enums(&status)?;
            {
                let mut quota = self.quota.lock().await;
                quota.revision += 1;
                quota.status = SessionQuotaStatus::Ready;
                quota.windows = next.quota_windows(&status);
                quota.read_at_ms = Some(crate::muse_allowance::now_ms());
            }
            *self.orchestrator.lock().await = Some(next);
        } else {
            let mode = policy::resolve(Some(&value), None)?;
            let previous = self.mode.lock().await.clone();
            let directories = self.directories.lock().await.clone();
            policy::change_with_directories_from(
                &client,
                &self.native_id,
                &self.workspace,
                &directories,
                Some(&previous),
                &mode,
            )
            .await?;
            *self.mode.lock().await = mode;
        }
        let model = self.model.lock().await.clone();
        let orch = self.orchestrator.lock().await.clone();
        let effective = orch
            .as_ref()
            .map_or(model.as_str(), |state| state.plan_model.as_str());
        let options = options_for(
            &status,
            &model,
            &self.mode.lock().await,
            self.custom_orchestrator,
            orch.as_ref(),
            self.agent_variant.as_deref(),
            &self.available_agents,
        );
        self.snapshot.lock().await.image_input_supported = image_input_support(&status, effective);
        self.emit(
            None,
            SessionEventKind::ConfigOptionsChanged {
                config_options: options.clone(),
            },
        )
        .await;
        if let Ok(commands) = self.command_options().await {
            self.emit(None, SessionEventKind::CommandsChanged { commands })
                .await;
        }
        Ok(options)
    }

    pub(crate) async fn quota(&self, refresh: bool) -> SessionQuota {
        if refresh && !self.closing.load(Ordering::Acquire) {
            let reading = async {
                let client = shared().client().await?;
                let params = json!({});
                let (status, summary) = tokio::join!(
                    client.call("GetUserStatus", &params),
                    client.call("RetrieveUserQuotaSummary", &params),
                );
                status.map(|status| (status, summary.ok()))
            }
            .await;
            let model = self.model.lock().await.clone();
            let orch = self.orchestrator.lock().await.clone();
            let mut quota = self.quota.lock().await;
            quota.revision += 1;
            match reading {
                Ok((value, summary)) => {
                    quota.status = SessionQuotaStatus::Ready;
                    // The model's group in the account's summary, with the
                    // windows it declares (five hours and seven days); a model
                    // no group names -- Gemini 4 Argon, a week of its own --
                    // by its own reading.
                    if let Some(state) = &orch {
                        let group = summary
                            .as_ref()
                            .map(|summary| {
                                orchestrator::merge_quota_summary(summary, &value, state)
                            })
                            .unwrap_or_default();
                        quota.windows = if group.is_empty() {
                            state.quota_windows(&value)
                        } else {
                            group
                        };
                    } else {
                        let group = summary
                            .as_ref()
                            .map(|summary| {
                                super::quota_summary::model_windows(summary, &model, Some(&value))
                            })
                            .unwrap_or_default();
                        quota.windows = if group.is_empty() {
                            model_allowance(&value, &model)
                        } else {
                            group
                        };
                    }
                    quota.read_at_ms = Some(crate::muse_allowance::now_ms());
                }
                Err(_) => {
                    quota.status = SessionQuotaStatus::Error;
                    quota.windows.clear();
                    quota.read_at_ms = None;
                }
            }
        }
        self.quota.lock().await.clone()
    }

    pub(crate) async fn close(&self) {
        if self.closing.swap(true, Ordering::AcqRel) {
            return;
        }
        self.journal.composer_shell.cancel(None);
        let local_id = self.local_turn.lock().await.take();
        if let Some(id) = local_id {
            self.emit(
                Some(id),
                SessionEventKind::TurnCompleted {
                    status: TurnStatus::Cancelled,
                    stop_reason: "session_closed".into(),
                },
            )
            .await;
        }
        let active_id = self.active.lock().await.as_ref().map(|a| a.id.clone());
        if let Some(id) = active_id {
            let _ = self.cancel_turn(&id).await;
            self.finish(&id, TurnStatus::Cancelled, "session_closed")
                .await;
        }
        // Nothing follows a background command once the conversation is
        // closed: its row says stopped rather than run for ever.
        let followed = std::mem::take(&mut *self.trailing.lock().await);
        for turn in followed {
            for event in turn
                .projection
                .interrupted_tools(&self.native_id, ToolCallStatus::Cancelled)
            {
                self.emit(Some(turn.id.clone()), event).await;
            }
        }
        // Nor does a subagent go on unseen, or wait for an answer no one
        // can give any more.
        self.stop_subagents().await;
        if let Some(servers) = &self.desktop_mcp {
            servers.close();
        }
        if let Some(team) = &self.team {
            team.close();
        }
        let _ = self.stop.send(true);
        self.quota.lock().await.status = SessionQuotaStatus::Closed;
        self.emit(None, SessionEventKind::AgentExited { exit_code: None })
            .await;
    }

    async fn observe(self, mut stream: Stream, mut generation: u64) {
        let mut stop = self.stop.subscribe();
        loop {
            if self.closing.load(Ordering::Acquire) {
                return;
            }
            let next =
                tokio::select! { result = stream.next() => result, _ = stop.changed() => return };
            match next {
                Ok(Some(message)) => {
                    if let Err(error) = self.update(&message).await {
                        self.fail_active(error).await;
                    }
                    continue;
                }
                _ if self.closing.load(Ordering::Acquire) => return,
                _ => {
                    self.fail_active(
                        "Antigravity state stream was interrupted; the prompt was not replayed"
                            .into(),
                    )
                    .await
                }
            }
            let mut recovered = None;
            for _ in 0..5 {
                tokio::select! { _ = stop.changed() => return, _ = tokio::time::sleep(Duration::from_millis(300)) => {} }
                if let Ok(client) = shared().client().await {
                    // Rehydrate the same identity before subscribing to a new
                    // process. No StartCascade or substitute ID on recovery.
                    if trajectory(&client, &self.native_id).await.is_ok()
                        && let Ok(next) = subscribe(&client, &self.native_id).await
                    {
                        recovered = Some((next, client.generation));
                        break;
                    }
                }
            }
            let Some((next, next_generation)) = recovered else {
                // No subagent can be answered through a server that is gone.
                self.forget_child_interactions().await;
                self.emit(None, SessionEventKind::AgentExited { exit_code: None })
                    .await;
                return;
            };
            if generation != next_generation {
                self.emit(None, SessionEventKind::Notice { level: synchord_protocol::NoticeLevel::Info,
                    text: "Antigravity's server restarted, and this conversation was reloaded from where it was".into() }).await;
            }
            generation = next_generation;
            stream = next;
            // Whatever ran under the old stream is counted again from the
            // new one's first frame.
            self.subagents.lock().await.recount();
        }
    }

    async fn update(&self, message: &Value) -> Result<(), String> {
        let update = message
            .get("update")
            .ok_or("Antigravity returned an invalid state update")?;
        if update["conversationId"]
            .as_str()
            .is_some_and(|id| id != &*self.native_id)
        {
            return Err("Antigravity stream returned another conversation's state".into());
        }
        // Process goal section updates before turn_update so any terminal
        // Completed/Cancelled state is journaled ahead of TurnCompleted.
        self.observe_goal(update).await;
        // The conversation's own steps first: a delegation's row is known
        // before the subagents it started are told as tasks.
        let turn = self.turn_update(update).await;
        self.follow_subagents(update).await?;
        turn
    }

    /// What a frame says of the conversation's own run.
    async fn turn_update(&self, update: &Value) -> Result<(), String> {
        self.between_turns(update).await?;
        let mut current = self.active.lock().await;
        let Some(active) = current.as_mut() else {
            return Ok(());
        };
        let status = update["status"].as_str().unwrap_or("");
        if matches!(
            status,
            "CASCADE_RUN_STATUS_RUNNING"
                | "CASCADE_RUN_STATUS_BUSY"
                | "CASCADE_RUN_STATUS_CANCELING"
        ) {
            active.seen_running = true;
        }
        let steps = update.pointer("/mainTrajectoryUpdate/stepsUpdate");
        let events = if let Some(steps) = steps {
            let empty = Vec::new();
            let indices = steps
                .get("indices")
                .map(|v| v.as_array().ok_or("Invalid Antigravity step indices"))
                .transpose()?
                .unwrap_or(&empty);
            let steps = steps
                .get("steps")
                .map(|v| v.as_array().ok_or("Invalid Antigravity steps"))
                .transpose()?
                .unwrap_or(&empty);
            if indices
                .iter()
                .any(|i| i.as_u64().is_some_and(|n| n >= active.start as u64))
            {
                active.seen_running = true;
            }
            for (index, step) in indices.iter().zip(steps) {
                if let Some(idx) = index
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|&n| n >= active.start)
                    && (step["type"].as_str() == Some("CORTEX_STEP_TYPE_CHECKPOINT")
                        || step.get("checkpoint").is_some())
                {
                    active.checkpoint = Some((idx, step.clone()));
                }
            }
            let mut events =
                active
                    .projection
                    .update(&self.native_id, active.start, indices, steps)?;
            self.delegations(&active.id, active.start, indices, steps, &mut events)
                .await;
            events
        } else {
            Vec::new()
        };
        let pending_steps = steps
            .and_then(|s| s["steps"].as_array())
            .cloned()
            .unwrap_or_default();
        let pending_indices = steps
            .and_then(|s| s["indices"].as_array())
            .cloned()
            .unwrap_or_default();
        // A frame left over from the previous run can still arrive: only a
        // run this turn started, ending at or after its first step, counts.
        if active.seen_running
            && let Some(executor) = update.get("executorMetadata")
            && let Some(reason) = executor["terminationReason"].as_str()
            && executor["lastStepIdx"]
                .as_u64()
                .is_none_or(|last| last >= active.start as u64)
        {
            active.termination = Some(reason.to_owned());
        }
        let start = active.start;
        let id = active.id.clone();
        let cancelled = active.cancelled;
        let protocol_failed = active.protocol_failed;
        let termination = active.termination.clone();
        // A tool that failed is a step the model went on from. The run failed
        // when the server says so, or when it ended on an error.
        let failed = protocol_failed
            || termination.as_deref() == Some("EXECUTOR_TERMINATION_REASON_ERROR")
            || active.projection.ended_in_error();
        let done = status == "CASCADE_RUN_STATUS_IDLE" && active.seen_running;
        drop(current);
        for event in events {
            self.emit(Some(id.clone()), event).await;
        }
        if !done && !cancelled {
            self.dispatch_interactions(&id, start, &pending_indices, &pending_steps)
                .await?;
        }
        if done {
            self.finish(
                &id,
                if cancelled {
                    TurnStatus::Cancelled
                } else if failed {
                    TurnStatus::Failed
                } else {
                    TurnStatus::Completed
                },
                if cancelled {
                    "cancelled"
                } else if protocol_failed {
                    "protocol_error"
                } else if failed {
                    "native_error"
                } else {
                    match termination.as_deref() {
                        Some(
                            "EXECUTOR_TERMINATION_REASON_MAX_INVOCATIONS"
                            | "EXECUTOR_TERMINATION_REASON_MAX_FORCED_INVOCATIONS",
                        ) => "max_turn_requests",
                        Some("EXECUTOR_TERMINATION_REASON_MAX_TOKEN_BUDGET_EXCEEDED") => {
                            "max_tokens"
                        }
                        _ => "end_turn",
                    }
                },
            )
            .await;
        }
        Ok(())
    }

    /// What a frame says outside the running turn. A command a finished turn
    /// left in the background reports its end in that turn's own row. And the
    /// server begins runs of its own -- it answers a finished background
    /// command itself -- which no prompt of Synchord's started: such a run is
    /// a turn the Agent began, so its words, tools and end reach the
    /// conversation. Measured on 2.19.1, 2026-10-07.
    async fn between_turns(&self, update: &Value) -> Result<(), String> {
        let Some(steps) = update.pointer("/mainTrajectoryUpdate/stepsUpdate") else {
            return Ok(());
        };
        let (Some(indices), Some(steps)) = (steps["indices"].as_array(), steps["steps"].as_array())
        else {
            return Ok(());
        };
        if indices.len() != steps.len() {
            return Err("Invalid Antigravity step update".into());
        }
        let mut finished = Vec::new();
        {
            let mut trailing = self.trailing.lock().await;
            for turn in trailing.iter_mut() {
                let (own_indices, own_steps): (Vec<Value>, Vec<Value>) = indices
                    .iter()
                    .zip(steps)
                    .filter(|(index, _)| {
                        index
                            .as_u64()
                            .is_some_and(|n| n >= turn.start as u64 && n < turn.end as u64)
                    })
                    .map(|(index, step)| (index.clone(), step.clone()))
                    .unzip();
                if own_indices.is_empty() {
                    continue;
                }
                let events = turn.projection.update(
                    &self.native_id,
                    turn.start,
                    &own_indices,
                    &own_steps,
                )?;
                finished.extend(
                    events
                        .into_iter()
                        .filter(|event| matches!(event, SessionEventKind::ToolCall { .. }))
                        .map(|event| (turn.id.clone(), event)),
                );
            }
            trailing.retain(|turn| turn.projection.running(&self.native_id));
        }
        for (id, event) in finished {
            self.emit(Some(id), event).await;
        }
        // Only a run in progress is a turn: a step that arrives with the
        // conversation idle (what a stop leaves behind) begins nothing.
        let running = matches!(
            update["status"].as_str(),
            Some("CASCADE_RUN_STATUS_RUNNING" | "CASCADE_RUN_STATUS_BUSY")
        );
        if !running
            || self.active.lock().await.is_some()
            || self.local_turn.lock().await.is_some()
            || self.closing.load(Ordering::Acquire)
        {
            return Ok(());
        }
        let frontier = *self.frontier.lock().await;
        let Some((first, step)) = indices
            .iter()
            .zip(steps)
            .filter_map(|(index, step)| Some((u32::try_from(index.as_u64()?).ok()?, step)))
            .filter(|(index, _)| *index >= frontier)
            .min_by_key(|(index, _)| *index)
        else {
            return Ok(());
        };
        if step.get("userInput").is_some() {
            // Not this client's message, and not the server's own run.
            return Ok(());
        }
        // A message the user sends now is the same moment: one of the two
        // takes the turn, never both.
        let _operation = self.operation.lock().await;
        if self.local_turn.lock().await.is_some() {
            return Ok(());
        }
        let id = TurnId::new();
        {
            let mut active = self.active.lock().await;
            if active.is_some() || *self.frontier.lock().await != frontier {
                return Ok(());
            }
            *active = Some(Active {
                id: id.clone(),
                start: first,
                continued: true,
                is_compact: false,
                checkpoint: None,
                seen_running: true,
                cancelled: false,
                protocol_failed: false,
                termination: None,
                projection: self.projection(),
            });
        }
        {
            // Fork and rewind count this turn's steps too. Losing the write
            // costs those two for this turn, not the turn.
            let mut anchors = self.anchors.lock().await;
            anchors.turns.push(Anchor {
                turn_id: id.clone(),
                step_index: first,
            });
            let session = self.snapshot.lock().await.session_id.clone();
            if anchors.save(self.journal.root(), &session).is_err() {
                anchors.turns.pop();
            }
        }
        self.inputs.begin(id.clone()).await;
        self.interactions.lock().await.seen.clear();
        // The server says why it began: a background task of the
        // conversation's reported its end, or a subagent it had delegated to
        // sent its word back ("Message from DeepCoder (DeepCoder)", measured
        // on 2.19.1 with /boost).
        let notified = matches!(
            step.pointer("/systemMessage/eventType")
                .and_then(Value::as_str),
            Some("task_notification" | "agent_message")
        );
        let origin = if notified {
            synchord_protocol::TurnOrigin::BackgroundTask {
                summary: step
                    .pointer("/systemMessage/renderInfo/title")
                    .and_then(Value::as_str)
                    .filter(|title| !title.trim().is_empty())
                    .map(|title| title.chars().take(512).collect()),
            }
        } else {
            synchord_protocol::TurnOrigin::Agent
        };
        self.emit(
            Some(id),
            SessionEventKind::TurnStarted {
                prompt: String::new(),
                attachments: Vec::new(),
                skill: None,
                mentions: Vec::new(),
                origin: Some(origin),
            },
        )
        .await;
        Ok(())
    }

    /// Whether the server reports this conversation idle right now.
    async fn stopped(&self) -> bool {
        match shared().client().await {
            Ok(client) => standing(&client, &self.native_id)
                .await
                .is_ok_and(|(_, idle)| idle),
            Err(_) => false,
        }
    }

    async fn fail_active(&self, error: String) {
        let _operation = self.operation.lock().await;
        let id = self.active.lock().await.as_ref().map(|a| a.id.clone());
        if let Some(id) = id {
            self.fail(&id, error).await;
        }
    }
    async fn fail(&self, id: &TurnId, error: String) {
        let _decisions = self.interaction_delivery.lock().await;
        let running = {
            let mut active = self.active.lock().await;
            active
                .as_mut()
                .filter(|a| &a.id == id)
                .map(|a| a.protocol_failed = true)
                .is_some()
        };
        self.emit(
            Some(id.clone()),
            SessionEventKind::ProtocolError { message: error },
        )
        .await;
        if running {
            self.reject_pending(id).await;
            self.cancel_mcp();
            // A broken stream or ambiguous send can leave the server working
            // after Synchord ends its turn. Stop only this owned cascade, with
            // no prompt replay and a bounded best-effort cancellation.
            let stopping = async {
                shared()
                    .client()
                    .await?
                    .call_with_timeout(
                        "CancelCascadeInvocation",
                        &json!({"cascadeId":&*self.native_id,"killBackgroundTasks":true}),
                        Duration::from_secs(3),
                    )
                    .await
            };
            if !matches!(
                tokio::time::timeout(Duration::from_secs(5), stopping).await,
                Ok(Ok(_))
            ) && !self.stopped().await
            {
                self.emit(Some(id.clone()), SessionEventKind::Notice { level: synchord_protocol::NoticeLevel::Warning,
                    text: "Antigravity did not confirm the stop. Wait for it to finish before sending another message".into() }).await;
            }
        }
        self.finish(id, TurnStatus::Failed, "protocol_error").await;
    }
    async fn finish(&self, id: &TurnId, status: TurnStatus, reason: &str) {
        self.reject_pending(id).await;
        self.cancel_mcp();
        let mut active = self.active.lock().await;
        if active.as_ref().is_none_or(|turn| &turn.id != id) {
            return;
        }
        let turn = active.take().expect("checked above");
        let end = turn.projection.end().max(turn.start);
        // Read the native turn while its boundary is still exclusively ours.
        // This includes edits made before a cancelled or failed turn ended.
        if turn.seen_running {
            let diff = async {
                let client = shared().client().await?;
                super::turn_diffs::read(&client, &self.native_id, turn.start, end, turn.continued)
                    .await
            }
            .await;
            match diff {
                Ok(Some(event)) => self.emit(Some(id.clone()), event).await,
                // A turn the Agent began itself: the server's diff is of its
                // turn since the person's last words, earlier turns included,
                // and none of it is this turn's alone. Each step keeps its own
                // changes; nothing is wrong to say.
                Ok(None) => {}
                Err(error) => {
                    self.emit(
                        Some(id.clone()),
                        SessionEventKind::Notice {
                            level: synchord_protocol::NoticeLevel::Warning,
                            text: format!("The turn's file diff is unavailable: {error}"),
                        },
                    )
                    .await
                }
            }
        }
        {
            let mut frontier = self.frontier.lock().await;
            *frontier = (*frontier).max(end);
        }
        // A run that ended by itself can leave a command running: the server
        // put it in the background, and its row goes on to its own end. A
        // run that was stopped or failed leaves nothing running.
        let followed = status == TurnStatus::Completed && turn.projection.running(&self.native_id);
        if !followed {
            let tool_status = if status == TurnStatus::Cancelled {
                ToolCallStatus::Cancelled
            } else {
                ToolCallStatus::Failed
            };
            for event in turn
                .projection
                .interrupted_tools(&self.native_id, tool_status)
            {
                self.emit(Some(id.clone()), event).await;
            }
        }
        self.emit(
            Some(id.clone()),
            SessionEventKind::TurnCompleted {
                status: status.clone(),
                stop_reason: reason.into(),
            },
        )
        .await;
        let turn_start = turn.start;
        let is_compact = turn.is_compact;
        let checkpoint = turn.checkpoint;
        let seen_running = turn.seen_running;
        if followed {
            let mut trailing = self.trailing.lock().await;
            trailing.push(Trailing {
                id: id.clone(),
                start: turn.start,
                end,
                projection: turn.projection,
            });
            // Following is bounded: the oldest is let go of, said stopped.
            while trailing.len() > MAX_TRAILING {
                let dropped = trailing.remove(0);
                for event in dropped
                    .projection
                    .interrupted_tools(&self.native_id, ToolCallStatus::Cancelled)
                {
                    self.emit(Some(dropped.id.clone()), event).await;
                }
            }
        }
        drop(active);
        if status != TurnStatus::Cancelled && !self.closing.load(Ordering::Acquire) {
            self.finish_pending_goal().await;
        }
        if (is_compact || checkpoint.is_some()) && !self.closing.load(Ordering::Acquire) {
            let session = self.clone();
            let turn_id = id.clone();
            let reason = reason.to_owned();
            tokio::spawn(async move {
                session
                    .observe_compaction_turn(
                        &turn_id, turn_start, is_compact, checkpoint, status, &reason,
                    )
                    .await;
            });
        } else if self.side_parent.is_some()
            && seen_running
            && !self.closing.load(Ordering::Acquire)
        {
            let session = self.clone();
            tokio::spawn(async move {
                let _ = session.read_context().await;
            });
        }
    }
    /// A turn's projection, which can show what the server keeps for this
    /// conversation: its generated pictures and its documents.
    fn projection(&self) -> Projection {
        Projection::reading(Outputs {
            folder: shared().conversation_folder(&self.native_id),
            images: self.journal.tool_images(),
        })
    }

    fn mcp_specs(&self) -> Vec<Value> {
        self.desktop_mcp
            .iter()
            .flat_map(crate::desktop_mcp::DesktopMcp::antigravity_servers)
            .map(|(_, spec)| spec)
            .chain(self.team.iter().map(|team| team.antigravity_config().1))
            .collect()
    }

    fn cancel_mcp(&self) {
        if let Some(servers) = &self.desktop_mcp {
            servers.cancel();
        }
        if let Some(team) = &self.team {
            team.cancel();
        }
    }

    pub(super) async fn is_custom_orchestrator_active(&self) -> bool {
        self.orchestrator.lock().await.is_some()
    }

    pub(super) async fn effective_plan_label(&self) -> String {
        if let Some(state) = self.orchestrator.lock().await.as_ref() {
            return state.plan_model.clone();
        }
        self.model.lock().await.clone()
    }

    pub(super) async fn display_model(&self) -> String {
        if let Some(state) = self.orchestrator.lock().await.as_ref() {
            return orchestrator::format_pair_label(&state.plan_model, &state.execution_model);
        }
        self.model.lock().await.clone()
    }

    pub(super) async fn build_turn_request_configs(
        &self,
        status: &Value,
    ) -> Result<(Value, Option<Value>), String> {
        let mut custom_spec = None;
        let mut cascade_config = if let Some(state) = self.orchestrator.lock().await.clone() {
            let (plan_enum, execution_enum) = state.resolve_distinct_enums(status)?;
            orchestrator::apply_default_agent(&mut custom_spec);
            orchestrator::cascade_config(&plan_enum, &execution_enum)
        } else if self.agent_variant.is_some() {
            let label = self.model.lock().await.clone();
            let native_model = resolve_model(status, &label)?;
            config_for_custom_agent(&native_model)
        } else {
            let label = self.model.lock().await.clone();
            let native_model = resolve_model(status, &label)?;
            config(&native_model)
        };
        self.apply_turn_policies(&mut cascade_config, &mut custom_spec)
            .await?;
        Ok((cascade_config, custom_spec))
    }

    async fn apply_turn_policies(
        &self,
        cascade_config: &mut Value,
        custom_spec: &mut Option<Value>,
    ) -> Result<(), String> {
        let mode = self.mode.lock().await.clone();
        let directories = self.directories.lock().await.clone();
        let runtime = shared();
        let home_folder = runtime.home_folder();
        let config_folder = runtime.config_folder();
        let builtin_folder = runtime.builtin_folder();
        let context = launch_options::TurnContext {
            workspace: std::path::Path::new(self.workspace.as_str()),
            directories: &directories,
            home_folder: &home_folder,
            config_folder: &config_folder,
            builtin_folder: &builtin_folder,
            state_folder: self.journal.root(),
        };
        let protected = launch_options::ProtectedWriteScope::resolve(context).await;
        policy::apply_turn_permission_config(&mode, &protected, cascade_config);
        policy::apply_turn_dynamic_workspaces(&directories, cascade_config)?;
        if self.agent_variant.is_some() {
            apply_custom_agent_mcp_config(self.mcp_specs(), cascade_config);
        } else {
            self.apply_mcp_config(cascade_config, custom_spec);
        }
        launch_options::apply_turn(&self.launch_options, cascade_config);
        Ok(())
    }

    /// Update this conversation's extra folders live: updates the private
    /// Antigravity project roots, applies `dynamicWorkspaceUris` on every
    /// subsequent turn, and refreshes slash commands/skills discovered from
    /// the added folders.
    pub(crate) async fn set_session_directories(
        &self,
        directories: &[String],
    ) -> Result<(), String> {
        if self.side_parent.is_some() {
            return Err(
                "Antigravity side conversations inherit folders from their parent conversation."
                    .into(),
            );
        }
        if self.closing.load(Ordering::Acquire) {
            return Err("Antigravity conversation is closed".into());
        }
        let _operation = self.operation.lock().await;
        let client = shared().client().await?;
        let previous = self.directories.lock().await.clone();
        policy::update_directories(
            &client,
            &self.native_id,
            &self.workspace,
            &previous,
            directories,
        )
        .await?;
        *self.directories.lock().await = directories.to_vec();
        if let Ok(commands) = self.command_options().await {
            self.emit(None, SessionEventKind::CommandsChanged { commands })
                .await;
        }
        Ok(())
    }

    pub(super) fn apply_mcp_config(
        &self,
        cascade_config: &mut Value,
        custom_agent_spec: &mut Option<Value>,
    ) {
        apply_mcp_config_with_specs(self.mcp_specs(), cascade_config, custom_agent_spec);
    }

    async fn emit(&self, id: Option<TurnId>, mut event: SessionEventKind) {
        if let Some(team) = &self.team {
            team.observe_turn(id.as_ref(), &event);
        }
        if let Some(servers) = &self.desktop_mcp {
            servers
                .attach_capture(&mut event, &self.journal.tool_images())
                .await;
            match &event {
                SessionEventKind::TurnStarted { .. } => {
                    if let Some(turn) = &id {
                        servers.begin(turn.clone()).await;
                    }
                }
                SessionEventKind::TurnCompleted { .. } => servers.cancel(),
                SessionEventKind::AgentExited { .. } => servers.close(),
                _ => {}
            }
        }
        let _delivery = self.delivery.lock().await;
        self.journal
            .emit(&self.snapshot, &self.desktop, id, event)
            .await;
    }
}

/// Delete only this conversation's verified private project. Native 2.22.0
/// DeleteProject also removes its conversations, children and brain files;
/// a CLI origin belongs to another store/project and remains untouched.
/// Best effort after the Synchord record has been removed.
pub(crate) async fn forget(native_id: &str) -> Result<(), String> {
    match ServerSession::remove_history(native_id).await {
        Err(error)
            if error == "Antigravity local server returned not_found"
                && !ServerSession::history_snapshot_path(native_id)?.exists() =>
        {
            if let Ok(path) = ServerSession::history_snapshot_path(native_id) {
                let _ = std::fs::remove_file(crate::usage_stats::antigravity_copy_path(&path));
            }
            Ok(())
        }
        result => result,
    }
}

/// Only for an identity this adapter created and no conversation ever used:
/// a fork that failed before it was published.
pub(super) async fn discard(client: &Client, id: &str) {
    let _ = client
        .call("DeleteCascadeTrajectory", &json!({"cascadeId":id}))
        .await;
    let _ = policy::delete(client, id).await;
}

async fn create(
    client: &Client,
    id: &str,
    workspace: &AgentPath,
    directories: &[String],
    model: &str,
    mode: &str,
    agent_script: Option<&Value>,
) -> Result<(), String> {
    policy::create_with_directories(client, id, workspace, directories, mode).await?;
    let mut body = json!({
        "cascadeId": id,
        "projectEnvConfig": {"projectId": id, "defaultProjectEnvironment": {}},
        "source": "CORTEX_TRAJECTORY_SOURCE_CASCADE_CLIENT",
        "requestedModel": model,
    });
    if let Some(item) = agent_script {
        body["agentScriptItem"] = item.clone();
    }
    let result = client.call("StartCascade", &body).await?;
    if result["cascadeId"].as_str() != Some(id) {
        return Err(
            "Antigravity created a different conversation ID; the prompt was not sent".into(),
        );
    }
    policy::apply_conversation_preset(client, id, mode).await?;
    Ok(())
}

/// How many steps a trajectory reading holds. Protobuf JSON leaves out a
/// zero and an empty list.
fn step_count(value: &Value) -> Result<u32, String> {
    let count = match value.get("numTotalSteps") {
        Some(count) => count
            .as_u64()
            .ok_or("Antigravity did not report a valid step boundary")?,
        None => value
            .pointer("/trajectory/steps")
            .and_then(Value::as_array)
            .map_or(0, |steps| steps.len() as u64),
    };
    u32::try_from(count).map_err(|_| "Antigravity did not report a valid step boundary".into())
}

async fn trajectory(client: &Client, id: &str) -> Result<Value, String> {
    let result = client
        .call(
            "GetCascadeTrajectory",
            &json!({"cascadeId":id, "trajectoryVerbosity":"CLIENT_TRAJECTORY_VERBOSITY_PROD_UI"}),
        )
        .await?;
    if result
        .pointer("/trajectory/cascadeId")
        .and_then(Value::as_str)
        != Some(id)
    {
        return Err("Antigravity returned a different or missing conversation identity".into());
    }
    Ok(result)
}
fn native_summary_title(
    listing: &Value,
    id: &str,
) -> Option<(String, synchord_protocol::SessionTitleSource)> {
    use synchord_protocol::SessionTitleSource as Source;
    let summary = listing.get("trajectorySummaries")?.get(id)?;
    if let Some(title) = summary
        .pointer("/annotations/title")
        .and_then(Value::as_str)
    {
        return (!title.trim().is_empty()).then(|| (title.to_owned(), Source::Agent));
    }
    summary["summary"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(|s| (s.to_owned(), Source::Agent))
}

fn native_side_summary_title(
    listing: &Value,
    id: &str,
    parent_id: &str,
) -> Option<(String, synchord_protocol::SessionTitleSource)> {
    use synchord_protocol::SessionTitleSource as Source;
    let summaries = listing.get("trajectorySummaries")?;
    if let Some(title) = summaries
        .get(id)
        .and_then(|summary| summary.pointer("/annotations/title"))
        .and_then(Value::as_str)
    {
        return (!title.trim().is_empty()).then(|| (title.to_owned(), Source::Agent));
    }
    // A forked SIDE_QUESTION copies the parent's Step 0 text into its own
    // `summary`, while Antigravity registers the side question's title on the
    // parent's `annotations.sideQuestionTitles`. Never fall back to `summary`.
    let parent_annotations = summaries.get(parent_id)?.get("annotations")?;
    let title = match parent_annotations.get("sideQuestionTitles") {
        Some(Value::Array(titles)) => parent_annotations
            .get("sideQuestionCascadeIds")
            .and_then(Value::as_array)
            .and_then(|ids| ids.iter().position(|cid| cid.as_str() == Some(id)))
            .and_then(|index| titles.get(index))
            .and_then(Value::as_str),
        Some(Value::Object(map)) => map.get(id).and_then(Value::as_str),
        _ => None,
    };
    title
        .filter(|s| !s.trim().is_empty())
        .map(|s| (s.to_owned(), Source::Agent))
}

fn apply_mcp_config_with_specs(
    specs: Vec<Value>,
    cascade_config: &mut Value,
    custom_agent_spec: &mut Option<Value>,
) {
    if specs.is_empty() {
        return;
    }
    cascade_config["plannerConfig"]["toolConfig"]["mcp"] = json!({
        "nonBlockingTurnLoad": false,
        "enableLazyLoad": false,
        "forceDisable": false,
    });
    let spec = custom_agent_spec.get_or_insert_with(|| json!({"builtinAgent": {}}));
    if !spec.get("builtinAgent").is_some_and(Value::is_object) {
        spec["builtinAgent"] = json!({});
    }
    // `sdk.ResolveCustomAgentSpec` skips `builtinAgent.customizationDiscovery`
    // unless `builtinAgent.defaultAgent` is set (2.33.0 and 2.34.0). Preserve
    // an existing `defaultAgent` (e.g. Orchestrator's `planExecute: true`).
    if !spec["builtinAgent"]
        .get("defaultAgent")
        .is_some_and(Value::is_object)
    {
        spec["builtinAgent"]["defaultAgent"] = json!({
            "isInteractive": true,
            "surface": "AGENT_SURFACE_HUB",
        });
    }
    spec["builtinAgent"]["customizationDiscovery"]["mcp"] = json!({
        "inheritUser": true,
        "servers": specs,
    });
}

/// Custom-agent turns (`StartCascade.agentScriptItem`) omit `customAgentSpec`
/// and `plannerConfig.conversational` so the agent's own system prompt and
/// declarative configuration are not overwritten; Synchord's MCP servers attach
/// through `plannerConfig.customizationDiscoveryConfig.mcp` instead.
fn apply_custom_agent_mcp_config(specs: Vec<Value>, cascade_config: &mut Value) {
    if specs.is_empty() {
        return;
    }
    cascade_config["plannerConfig"]["toolConfig"]["mcp"] = json!({
        "nonBlockingTurnLoad": false,
        "enableLazyLoad": false,
        "forceDisable": false,
    });
    cascade_config["plannerConfig"]["customizationDiscoveryConfig"]["mcp"] = json!({
        "inheritUser": true,
        "servers": specs,
    });
}

/// Where a conversation stands: how many steps it has, and whether it is
/// idle. Asked before every turn, so it is read from the server's listing of
/// the conversations it has loaded (a kilobyte each) and not from the
/// conversation's own record, which grows by some 45 KB a turn. Measured on
/// 2.19.1: through a run the two agreed at every one of fifty readings, and a
/// conversation with no step is listed without a count. One the listing does
/// not have is read whole.
async fn standing(client: &Client, id: &str) -> Result<(u32, bool), String> {
    if let Ok(listing) = client.call("GetAllCascadeTrajectories", &json!({})).await
        && let Some(summary) = listing
            .get("trajectorySummaries")
            .and_then(|summaries| summaries.get(id))
        && let Some(status) = summary["status"].as_str()
        && let Some(count) = match summary.get("stepCount") {
            None => Some(0),
            Some(count) => count.as_u64().and_then(|count| u32::try_from(count).ok()),
        }
    {
        return Ok((count, status == "CASCADE_RUN_STATUS_IDLE"));
    }
    let whole = trajectory(client, id).await?;
    Ok((step_count(&whole)?, idle(&whole)))
}
async fn subscribe(client: &Client, id: &str) -> Result<Stream, String> {
    client.stream("StreamAgentStateUpdates", &json!({"conversationId":id,
        "subscriberId":format!("synchord-{}", uuid::Uuid::new_v4()), "trajectoryVerbosity":"CLIENT_TRAJECTORY_VERBOSITY_PROD_UI"})).await
}
fn idle(value: &Value) -> bool {
    value["status"].as_str() == Some("CASCADE_RUN_STATUS_IDLE")
}
pub(super) fn config(model: &str) -> Value {
    json!({
        "plannerConfig": {
            "planModel": model,
            "conversational": {
                "plannerMode": "CONVERSATIONAL_PLANNER_MODE_DEFAULT",
                "agenticMode": true
            },
            "experiments": {
                "values": {
                    "enable-compact-slash-command": {
                        "boolValue": true
                    }
                }
            }
        },
        "checkpointConfig": {
            "enabled": true,
            "isSync": true
        }
    })
}

/// Turn `cascadeConfig` for a conversation started with `agentScriptItem`:
/// leaves out `plannerConfig.conversational` because `conversational` shares
/// `CascadePlannerConfig`'s planner-type oneof with declarative custom agents.
fn config_for_custom_agent(model: &str) -> Value {
    json!({
        "plannerConfig": {
            "planModel": model,
            "experiments": {
                "values": {
                    "enable-compact-slash-command": {
                        "boolValue": true
                    }
                }
            }
        },
        "checkpointConfig": {
            "enabled": true,
            "isSync": true
        }
    })
}
/// The account's status with at least one model in it. Signed out, the
/// server answers with none, and the reason is that, not a missing model.
async fn offered(client: &Client) -> Result<Value, String> {
    let status = client.call("GetUserStatus", &json!({})).await?;
    if account::configs(&status).next().is_some() {
        return Ok(status);
    }
    let auth = client.call("GetAuthStatus", &json!({})).await?;
    Err(
        if auth
            .pointer("/authResult/hasValidAuth")
            .and_then(Value::as_bool)
            == Some(true)
        {
            "Antigravity did not report any model for this account".into()
        } else {
            account::NOT_SIGNED_IN.into()
        },
    )
}

/// The label of the offered model `wanted` names: its label, or the stable
/// id (`gemini-3.6-flash-low`) a preference saved for the CLI holds.
fn offered_label(status: &Value, wanted: &str) -> Option<String> {
    account::configs(status)
        .filter(|row| row["disabled"].as_bool() != Some(true))
        .find(|row| {
            row["label"].as_str() == Some(wanted) || row["modelId"].as_str() == Some(wanted)
        })
        .and_then(|row| row["label"].as_str())
        .map(str::to_owned)
}

/// A conversation's allowance is its own model's. The account's page lists
/// every model's; a strip beside one conversation showing the first two of
/// fourteen would show two it is not using.
fn model_allowance(status: &Value, label: &str) -> Vec<synchord_protocol::AgentQuotaWindow> {
    account::model_quota(status, label).into_iter().collect()
}

/// Whether the account's listing says the model named `label` takes pictures.
fn takes_images(status: &Value, label: &str) -> bool {
    image_input_support(status, label) == Some(true)
}

fn image_input_support(status: &Value, label: &str) -> Option<bool> {
    account::configs(status)
        .find(|row| row["label"].as_str() == Some(label))
        .and_then(|row| row["supportsImages"].as_bool())
}

fn default_label(status: &Value) -> Result<String, String> {
    account::default_model(status)
        .ok_or_else(|| "Antigravity did not report any model for this account".into())
}

pub(super) fn resolve_model(status: &Value, label: &str) -> Result<String, String> {
    let row = account::configs(status)
        .find(|r| r["label"].as_str() == Some(label) && r["disabled"].as_bool() != Some(true))
        .ok_or_else(|| format!("Antigravity does not currently offer model {label}"))?;
    row.pointer("/modelOrAlias/model")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "Antigravity did not report this model's current native identity".into())
}
fn saved_model(snapshot: Option<&SessionSnapshot>) -> Option<String> {
    snapshot?
        .config_options
        .iter()
        .find(|o| o.id == "model")
        .and_then(|o| match &o.current_value {
            SessionConfigValue::String(s) if !s.is_empty() => Some(s.clone()),
            _ => None,
        })
}
fn session_capabilities(status: &Value, model: &str, is_side: bool) -> SessionCapabilities {
    if is_side {
        SessionCapabilities {
            accepts_image_prompts: false,
            image_input_supported: None,
            file_input_media_types: &[],
            accepts_turn_steering: false,
            rewinds_conversation: false,
            rewinds_files_with_conversation: false,
        }
    } else {
        SessionCapabilities {
            accepts_image_prompts: true,
            image_input_supported: image_input_support(status, model),
            file_input_media_types: crate::file_input::native_types(
                synchord_protocol::AgentKind::Antigravity,
            ),
            accepts_turn_steering: true,
            rewinds_conversation: true,
            rewinds_files_with_conversation: true,
        }
    }
}

fn options(status: &Value, model: &str, mode: &str) -> Vec<SessionConfigOption> {
    options_for(status, model, mode, false, None, None, &[])
}

fn options_for(
    status: &Value,
    model: &str,
    mode: &str,
    custom_orchestrator: bool,
    orch: Option<&orchestrator::State>,
    agent_variant: Option<&str>,
    available_agents: &[SessionConfigChoice],
) -> Vec<SessionConfigOption> {
    let mut options = vec![
        policy::option(mode),
        SessionConfigOption {
            id: "model".into(),
            name: "Model".into(),
            description: Some("Select an Antigravity model; its offered variants are in the reasoning effort control".into()),
            category: Some("model".into()),
            current_value: SessionConfigValue::String(model.into()),
            choices: super::model_menu::models_for_version(status, Some(model), custom_orchestrator)
                .into_iter()
                .map(|m| SessionConfigChoice {
                    value: m.id,
                    name: m.name.unwrap_or_default(),
                    description: m.description,
                })
                .collect(),
            change_behavior: SessionConfigChangeBehavior::Live,
        },
    ];
    if let Some(state) = orch {
        options.extend(state.config_options(status));
    } else {
        options.extend(super::model_menu::effort_option(status, model));
    }
    if let Some(agent_option) = agents::option(agent_variant, available_agents) {
        options.push(agent_option);
    }
    options
}

#[cfg(test)]
mod title_tests {
    use super::*;
    #[test]
    fn native_titles_use_the_matching_summary_and_manual_annotation_wins() {
        use synchord_protocol::SessionTitleSource as Source;
        let mut v = json!({"trajectorySummaries":{"parent":{"summary":"Fix parsing"},"child":{"summary":"Unrelated"}}});
        assert_eq!(
            native_summary_title(&v, "parent"),
            Some(("Fix parsing".into(), Source::Agent))
        );
        v["trajectorySummaries"]["parent"]["annotations"] = json!({"title":"My title"});
        assert_eq!(
            native_summary_title(&v, "parent"),
            Some(("My title".into(), Source::Agent))
        );
        v["trajectorySummaries"]["parent"]["annotations"]["title"] = json!("");
        assert_eq!(native_summary_title(&v, "parent"), None);
        assert_eq!(native_summary_title(&v, "missing"), None);
    }

    #[test]
    fn side_native_titles_ignore_inherited_summary_and_read_parent_side_titles() {
        use synchord_protocol::SessionTitleSource as Source;
        let mut v = json!({
            "trajectorySummaries": {
                "parent": {
                    "summary": "Parent prompt",
                    "annotations": {
                        "sideQuestionCascadeIds": ["side-a", "side-b"],
                        "sideQuestionTitles": ["Side A Title"]
                    }
                },
                "side-a": { "summary": "Parent prompt" },
                "side-b": { "summary": "Parent prompt" }
            }
        });
        assert_eq!(
            native_side_summary_title(&v, "side-a", "parent"),
            Some(("Side A Title".into(), Source::Agent))
        );
        // Without a generated side title yet, inherited parent `summary` is ignored.
        assert_eq!(native_side_summary_title(&v, "side-b", "parent"), None);
        // Manual rename on the side cascade itself wins.
        v["trajectorySummaries"]["side-b"]["annotations"] = json!({"title": "Manual Side"});
        assert_eq!(
            native_side_summary_title(&v, "side-b", "parent"),
            Some(("Manual Side".into(), Source::Agent))
        );
    }

    #[test]
    fn mcp_config_sets_hub_default_agent_on_normal_turn_and_preserves_orchestrator_plan_execute() {
        let specs = vec![json!({"serverName": "synchord_team-abc", "command": "/bin/agentd"})];

        let mut normal_cascade = config("MODEL_PLACEHOLDER_M320");
        let mut normal_spec = None;
        apply_mcp_config_with_specs(specs.clone(), &mut normal_cascade, &mut normal_spec);
        assert_eq!(
            normal_cascade["plannerConfig"]["toolConfig"]["mcp"],
            json!({
                "nonBlockingTurnLoad": false,
                "enableLazyLoad": false,
                "forceDisable": false,
            })
        );
        let normal_builtin = &normal_spec.as_ref().unwrap()["builtinAgent"];
        assert_eq!(
            normal_builtin["defaultAgent"],
            json!({"isInteractive": true, "surface": "AGENT_SURFACE_HUB"})
        );
        assert!(normal_builtin["defaultAgent"].get("planExecute").is_none());
        assert_eq!(
            normal_builtin["customizationDiscovery"]["mcp"]["servers"],
            Value::Array(specs.clone())
        );

        let mut orch_cascade = orchestrator::cascade_config("MODEL_NEON", "MODEL_FLASH");
        let mut orch_spec = None;
        orchestrator::apply_default_agent(&mut orch_spec);
        apply_mcp_config_with_specs(specs, &mut orch_cascade, &mut orch_spec);
        let orch_builtin = &orch_spec.as_ref().unwrap()["builtinAgent"];
        assert_eq!(
            orch_builtin["defaultAgent"],
            json!({
                "isInteractive": true,
                "surface": "AGENT_SURFACE_HUB",
                "planExecute": true,
            })
        );
        assert_eq!(
            orch_builtin["customizationDiscovery"]["mcp"]["servers"][0]["serverName"],
            "synchord_team-abc"
        );

        let mut empty_spec = None;
        let mut untouched = config("MODEL_PLACEHOLDER_M320");
        apply_mcp_config_with_specs(Vec::new(), &mut untouched, &mut empty_spec);
        assert!(empty_spec.is_none());
        assert!(untouched["plannerConfig"].get("toolConfig").is_none());

        let mut custom = config_for_custom_agent("MODEL_PLACEHOLDER_M320");
        assert!(custom["plannerConfig"].get("conversational").is_none());
        let custom_specs =
            vec![json!({"serverName": "synchord_desktop-1", "command": "/bin/agentd"})];
        apply_custom_agent_mcp_config(custom_specs.clone(), &mut custom);
        assert_eq!(
            custom["plannerConfig"]["toolConfig"]["mcp"]["nonBlockingTurnLoad"],
            false
        );
        assert_eq!(
            custom["plannerConfig"]["customizationDiscoveryConfig"]["mcp"]["servers"],
            Value::Array(custom_specs)
        );
    }
}
