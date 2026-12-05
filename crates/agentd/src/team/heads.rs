//! Starting, waiting for and stopping heads, and the team as the desktop and
//! the lead see it.
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::Duration;

use serde_json::{Map, Value, json};
use synchord_protocol::{
    AgentKind, AgentPath, CreateSessionParams, MAX_MEMBERS, MAX_MINUTES_PER_HEAD, RpcClient,
    SessionEventKind, SessionId, SessionRuntimeState, SessionTeam, TeamChangedNotification,
    TeamHeadMerge, TeamHeadStatus, TeamLeadRoute, TeamMember, TeamSettings, TurnId, TurnStatus,
    member_names,
};
use uuid::Uuid;

use super::catalog;
use super::isolation;
use super::kept;
use super::record::{Busy, HeadRecord, now_unix_ms};
use super::{AGENTS, ToolAnswer, agent_id, agent_name, uses_team_mcp};
use crate::ServerState;

const DEFAULT_WAIT_SECONDS: u64 = 120;
const MAX_WAIT_SECONDS: u64 = 600;
const MAX_BRIEF_CHARS: usize = 16_000;
const MAX_TITLE_CHARS: usize = 80;
/// A report as the lead receives it: the head's final reply, head and tail.
const REPORT_LIMIT: usize = 24 * 1024;
const WATCH_INTERVAL: Duration = Duration::from_millis(200);

const OFF: &str = "Delegation is off for this conversation. The user can switch it on and choose the Agents in the team panel; until then, do the work yourself.";

pub(super) async fn call(
    state: &Arc<ServerState>,
    client: &RpcClient,
    lead: &SessionId,
    arguments: Value,
    cancelled: impl Future<Output = ()> + Send,
) -> ToolAnswer {
    match arguments.get("action").and_then(Value::as_str) {
        Some("start") => start(state, client, lead, &arguments).await,
        Some("wait") => wait(state, lead, &arguments, cancelled).await,
        Some("stop") => stop_by_handle(state, client, lead, &arguments).await,
        Some("list") => list(state, lead).await,
        _ => ToolAnswer::refused("Unknown action: use start, wait, stop or list."),
    }
}

fn parse_agent(id: &str) -> Option<AgentKind> {
    AGENTS.into_iter().find(|agent| agent_id(*agent) == id)
}

/// The team's members as a lead is told them.
fn roster(settings: &TeamSettings) -> String {
    if settings.members.is_empty() {
        return "none yet".to_owned();
    }
    catalog::members_described(&settings.members)
}

/// The lead's title, or the first line of the brief, on one bounded line.
fn title_for(title: Option<&str>, brief: &str) -> String {
    let source = title
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| brief.lines().next().unwrap_or(brief).trim());
    let line = source.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MAX_TITLE_CHARS {
        return line;
    }
    let mut cut = line.chars().take(MAX_TITLE_CHARS - 1).collect::<String>();
    cut.push('…');
    cut
}

/// What follows the brief in the head's first prompt. Visible in the head's
/// conversation, so what the head was told is what the user reads.
fn footer(lead_title: &str, lead_agent: &str, own_worktree: bool) -> String {
    let workspace = if own_worktree {
        "You work in your own Git worktree of the lead's checkout: it starts at a local baseline commit holding the lead's uncommitted work, but none of its ignored files (dependencies, build output, local settings). Change only what the task needs; your changes are merged back into the lead's checkout when you finish."
    } else {
        "Other Agents may be editing other files in this workspace at the same time: change only what the task needs."
    };
    let git_rules = if own_worktree {
        "Do not commit, push, rewrite history or run git stash."
    } else {
        "Do not commit, push or rewrite history."
    };
    format!(
        "Sent by Synchord for the lead conversation \"{lead_title}\" ({lead_agent}), which gave you this task and waits for your report. {workspace} {git_rules} Finish with a short report: what you changed, how you checked it and anything left open."
    )
}

fn head_json(head: &HeadRecord) -> Map<String, Value> {
    let mut entry = Map::new();
    entry.insert("head".into(), json!(head.handle));
    if let Some(member) = &head.member {
        entry.insert("member".into(), json!(member));
    }
    entry.insert("agent".into(), json!(agent_id(head.agent)));
    entry.insert("title".into(), json!(head.title));
    entry.insert("status".into(), json!(head.status));
    if let Some(detail) = &head.detail {
        entry.insert("detail".into(), json!(detail));
    }
    if let Some(merged) = &head.merged {
        entry.insert("mergedIntoYourCheckout".into(), json!(merged));
    }
    if let Some(worktree) = &head.worktree {
        entry.insert("worktree".into(), json!(worktree.path));
    }
    if let Some(setup) = head
        .setup
        .as_ref()
        .or_else(|| head.worktree.as_ref().and_then(|w| w.setup.as_ref()))
    {
        entry.insert("setup".into(), json!(setup));
    }
    if let Some(model) = &head.model {
        entry.insert("model".into(), json!(model));
    }
    if let Some(effort) = &head.reasoning_effort {
        entry.insert("effort".into(), json!(effort));
    }
    if let Some(mode) = &head.permission_mode {
        entry.insert(
            "permissions".into(),
            json!(catalog::permission_name(head.agent, mode)),
        );
    }
    entry.insert("conversation".into(), json!(head.session_id));
    entry
}

/// What a head's worktree brought back, as a sentence for its report.
pub(super) fn merge_summary(head: &HeadRecord) -> Option<String> {
    let merged = head.merged.as_ref()?;
    if merged.changed.is_empty() && merged.conflicts.is_empty() && merged.unmerged.is_empty() {
        return Some("Its worktree had no changes to merge.".to_owned());
    }
    let mut parts = Vec::new();
    if !merged.changed.is_empty() {
        parts.push(format!(
            "Merged into your checkout: {}.",
            listed(&merged.changed)
        ));
    }
    if !merged.conflicts.is_empty() {
        parts.push(format!(
            "Conflicts to resolve in: {}.",
            listed(&merged.conflicts)
        ));
    }
    if !merged.unmerged.is_empty() {
        parts.push(format!(
            "Not merged into your checkout: {}.",
            listed(&merged.unmerged)
        ));
    }
    Some(parts.join(" "))
}

pub(super) fn listed(paths: &[String]) -> String {
    const SHOWN: usize = 20;
    let mut text = paths
        .iter()
        .take(SHOWN)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if paths.len() > SHOWN {
        text.push_str(&format!(" and {} more", paths.len() - SHOWN));
    }
    text
}

pub(super) fn status_word(status: TeamHeadStatus) -> &'static str {
    match status {
        TeamHeadStatus::Starting => "starting",
        TeamHeadStatus::Running => "running",
        TeamHeadStatus::Completed => "completed",
        TeamHeadStatus::Failed => "failed",
        TeamHeadStatus::Stopped => "stopped",
        TeamHeadStatus::Interrupted => "interrupted",
    }
}

fn pretty(value: Value) -> String {
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string())
}

/// A head that began its brief.
pub(super) struct StartedHead {
    pub(super) handle: String,
    pub(super) session_id: SessionId,
    pub(super) member: String,
    pub(super) title: String,
}

/// The lead's `start`, as its tool answers it.
async fn start(
    state: &Arc<ServerState>,
    client: &RpcClient,
    lead: &SessionId,
    arguments: &Value,
) -> ToolAnswer {
    match start_head(state, client, lead, arguments, None).await {
        Ok(started) => {
            let mut entry = Map::new();
            entry.insert("head".into(), json!(started.handle));
            entry.insert("member".into(), json!(started.member));
            entry.insert("title".into(), json!(started.title));
            entry.insert("status".into(), json!("running"));
            entry.insert("conversation".into(), json!(started.session_id));
            entry.insert(
                "note".into(),
                json!("Call wait to collect its report when you need it."),
            );
            ToolAnswer::ok(pretty(Value::Object(entry)))
        }
        Err(reason) => ToolAnswer::refused(reason),
    }
}

/// Start one head of `lead` from `{agent, title, brief}`, under the team's
/// settings, or say why not. The tool and the block both start here;
/// a block's heads know the lead's turn whose reply asked for them.
pub(super) async fn start_head(
    state: &Arc<ServerState>,
    client: &RpcClient,
    lead: &SessionId,
    arguments: &Value,
    lead_turn: Option<&TurnId>,
) -> Result<StartedHead, String> {
    let settings = state.teams.settings(lead);
    if !settings.enabled {
        return Err(OFF.to_owned());
    }
    let asked = |key: &str| {
        arguments
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    let names = member_names(&settings.members, agent_id);
    // A member by name; for a lead that names an Agent, that Agent's first
    // free member.
    let index = match (asked("member"), asked("agent")) {
        (Some(name), _) => names
            .iter()
            .position(|known| known.eq_ignore_ascii_case(name))
            .ok_or_else(|| {
                format!(
                    "There is no member {name} in this team. Members: {}.",
                    roster(&settings)
                )
            })?,
        (None, Some(named)) => {
            let Some(agent) = parse_agent(named) else {
                return Err(format!(
                    "start needs a member. Members: {}.",
                    roster(&settings)
                ));
            };
            let theirs: Vec<usize> = (0..settings.members.len())
                .filter(|index| settings.members[*index].agent == agent)
                .collect();
            let Some(first) = theirs.first().copied() else {
                return Err(format!(
                    "No member of this team runs on {}. Members: {}.",
                    agent_name(agent),
                    roster(&settings)
                ));
            };
            theirs
                .into_iter()
                .find(|index| state.teams.free(lead, &names[*index]))
                .unwrap_or(first)
        }
        (None, None) => {
            return Err(format!(
                "start needs a member. Members: {}.",
                roster(&settings)
            ));
        }
    };
    let member = settings.members[index].clone();
    let name = names[index].clone();
    let agent = member.agent;
    let brief = arguments
        .get("brief")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if brief.is_empty() {
        return Err("start needs a brief: the complete, self-contained task.".into());
    }
    if brief.chars().count() > MAX_BRIEF_CHARS {
        return Err(
            "The brief is longer than 16,000 characters. Split the work between heads.".into(),
        );
    }
    let title = title_for(arguments.get("title").and_then(Value::as_str), brief);
    // The member's model and effort as the user set them, an effort the model
    // does not take left to the model.
    let catalogs = catalog::read(state.durable_store.lock().await.root());
    let (model, effort) = catalog::fit(catalog::find(&catalogs, agent), &member);
    let Some(lead_session) = state.sessions.lock().await.get(lead).cloned() else {
        return Err("This conversation is not open.".into());
    };
    let workspace = lead_session.snapshot().await.workspace_path;
    let reservation = match state.teams.reserve(lead, &name) {
        Ok(reservation) => reservation,
        Err(Busy::Working(handle)) => {
            return Err(format!(
                "{name} is working on {handle}; a member takes one part at a time. Wait for it, or give the part to another member. Members: {}.",
                roster(&settings)
            ));
        }
        Err(Busy::Starting) => {
            return Err(format!("{name} is being started with another part."));
        }
    };
    // Its own worktree, or the lead's checkout, shared. Either way
    // the head's conversation belongs to the lead's project.
    let (launch_in, worktree) = if settings.worktrees {
        let root = state.durable_store.lock().await.root().to_path_buf();
        let directory = root
            .join(isolation::DIRECTORY)
            .join(Uuid::new_v4().to_string());
        let worktree = isolation::add_with_setup(&root, workspace.as_str(), &directory).await?;
        match AgentPath::new(worktree.workspace.clone()) {
            Ok(path) => (Some(path), Some(worktree)),
            Err(error) => {
                let _ = isolation::remove(&worktree).await;
                return Err(format!("Could not use the head's worktree: {error}"));
            }
        }
    } else {
        if let Some(reason) = crate::workspace_peer_refusal(state, lead, &workspace).await {
            return Err(reason);
        }
        (None, None)
    };
    let created = crate::create_session(
        state,
        client,
        CreateSessionParams {
            workspace_path: Some(workspace),
            agent,
            model,
            reasoning_effort: effort,
            transport: Some(crate::session::primary_transport(agent)),
            // The member's mode, else the Agent's default for a new
            // conversation.
            permission_mode: member.permission_mode.clone(),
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
        },
        launch_in,
    )
    .await;
    let (head, started_on) = match created {
        // What the Agent says it started on, its defaults included.
        Ok(created) => {
            let current = |id: &str| {
                created
                    .snapshot
                    .config_options
                    .iter()
                    .find(|option| option.id == id)
                    .and_then(|option| match &option.current_value {
                        synchord_protocol::SessionConfigValue::String(value) => Some(value.clone()),
                        _ => None,
                    })
            };
            let started_on = (
                current("model"),
                current("reasoning_effort"),
                current("permission_mode"),
            );
            (created.snapshot.session_id, started_on)
        }
        Err((_, message)) => {
            if let Some(worktree) = &worktree {
                let _ = isolation::remove(worktree).await;
            }
            return Err(format!(
                "Could not start a {} head: {message}",
                agent_name(agent)
            ));
        }
    };
    let lead_title = {
        let mut store = state.durable_store.lock().await;
        if let Err(error) = store.update_session(&head, Some(title.clone()), None, None) {
            eprintln!("agentd: could not title a head's conversation: {error}");
        }
        store
            .session(lead)
            .map(|stored| stored.title().to_owned())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| "Untitled".to_owned())
    };
    let registered = state.teams.update(lead, |record| {
        record.handles_issued += 1;
        let handle = format!("h{}", record.handles_issued);
        record.heads.push(HeadRecord {
            handle: handle.clone(),
            session_id: head.clone(),
            agent,
            title: title.clone(),
            status: TeamHeadStatus::Starting,
            brief_turn_id: None,
            started_at_unix_ms: now_unix_ms(),
            finished_at_unix_ms: None,
            detail: None,
            collected: false,
            worktree: worktree.clone(),
            merged: None,
            setup: worktree.as_ref().and_then(|w| w.setup.clone()),
            _setup_skipped: Default::default(),
            member: Some(name.clone()),
            model: started_on.0.clone(),
            reasoning_effort: started_on.1.clone(),
            permission_mode: started_on.2.clone(),
            lead_turn_id: lead_turn.cloned(),
        });
        handle
    });
    let handle = match registered {
        Ok(handle) => handle,
        Err(error) => {
            crate::close_live_session(state, &head).await;
            if let Some(worktree) = &worktree {
                let _ = isolation::remove(worktree).await;
            }
            return Err(format!("Could not record the head: {error}"));
        }
    };
    drop(reservation);
    notify(state, client, lead).await;
    let prompt = format!(
        "{brief}\n\n---\n{}",
        footer(
            &lead_title,
            agent_name(lead_session.agent().id),
            worktree.is_some()
        )
    );
    match crate::start_turn_now(
        state,
        &head,
        prompt,
        Vec::new(),
        None,
        crate::TurnSource::Forwarded(None),
    )
    .await
    {
        Ok(turn) => {
            let stopped_meanwhile = state
                .teams
                .update_head(&head, |entry| {
                    entry.brief_turn_id = Some(turn.clone());
                    let stopped = entry.status != TeamHeadStatus::Starting;
                    if !stopped {
                        entry.status = TeamHeadStatus::Running;
                    }
                    stopped
                })
                .ok()
                .flatten()
                .is_some_and(|(_, stopped)| stopped);
            if stopped_meanwhile && let Some(session) = live(state, &head).await {
                let _ = session.cancel_turn(&turn).await;
            }
            tokio::spawn(watch_head(
                Arc::downgrade(state),
                client.clone(),
                head.clone(),
                turn,
                settings.minutes_per_head,
            ));
            notify(state, client, lead).await;
            Ok(StartedHead {
                handle,
                session_id: head,
                member: name,
                title,
            })
        }
        Err(refusal) => {
            let _ = state.teams.update_head(&head, |entry| {
                entry.finish(TeamHeadStatus::Failed, Some(refusal.message.clone()));
            });
            crate::close_live_session(state, &head).await;
            // The brief never ran there: nothing in the worktree to keep.
            if let Some(worktree) = &worktree
                && isolation::remove(worktree).await.is_ok()
            {
                let _ = state
                    .teams
                    .update_head(&head, |entry| entry.worktree = None);
            }
            notify(state, client, lead).await;
            Err(format!(
                "{handle} could not start its brief: {}",
                refusal.message
            ))
        }
    }
}

async fn live(state: &ServerState, session: &SessionId) -> Option<crate::session::SessionHandle> {
    state.sessions.lock().await.get(session).cloned()
}

/// Follow a head's brief turn until it ends, then record how, close its Agent
/// process so its live slot is free, and tell the desktop and any waiter.
async fn watch_head(
    state: Weak<ServerState>,
    client: RpcClient,
    head: SessionId,
    turn: TurnId,
    minutes: u16,
) {
    let budget = Budget::new(minutes);
    let mut nudged = false;
    let mut out_of_time = false;
    loop {
        tokio::time::sleep(WATCH_INTERVAL).await;
        let Some(state) = state.upgrade() else {
            return;
        };
        if let Some(session) = live(&state, &head).await {
            if !nudged && budget.nearly_spent() {
                nudged = true;
                // Only an Agent that takes a message into a running turn can
                // be told; the others are stopped at the end as they are.
                if session.snapshot().await.accepts_turn_steering
                    && let Err(error) = session
                        .steer_turn(
                            &turn,
                            crate::attachments::PreparedTurn::with_skill(
                                WRAP_UP.to_owned(),
                                Vec::new(),
                                None,
                            )
                            .expect("nonempty static wrap-up prompt"),
                        )
                        .await
                {
                    eprintln!("agentd: could not tell a head to wrap up: {error}");
                }
            }
            if !out_of_time && budget.spent() {
                out_of_time = true;
                let _ = state.teams.update_head(&head, |entry| {
                    entry.detail = Some(format!("Stopped: its {minutes}-minute budget ran out."));
                });
                let _ = session.cancel_turn(&turn).await;
            }
        }
        let outcome = match live(&state, &head).await {
            // No longer live: its journal says how the brief ended, if it did.
            None => {
                let root = state.durable_store.lock().await.root().to_path_buf();
                Some(ended_offline(&root, &head, &turn))
            }
            Some(session) => {
                let snapshot = session.snapshot().await;
                let status = snapshot
                    .turns
                    .iter()
                    .find(|entry| entry.turn_id == turn)
                    .map(|entry| entry.status.clone());
                match status {
                    Some(TurnStatus::Completed) => Some((TeamHeadStatus::Completed, None)),
                    Some(TurnStatus::Cancelled) => Some((TeamHeadStatus::Stopped, None)),
                    Some(TurnStatus::Failed) => Some((TeamHeadStatus::Failed, None)),
                    _ if snapshot.runtime == synchord_protocol::SessionRuntimeState::Exited => {
                        Some((
                            TeamHeadStatus::Failed,
                            Some("Its Agent process exited.".to_owned()),
                        ))
                    }
                    _ => None,
                }
            }
        };
        let Some((status, detail)) = outcome else {
            continue;
        };
        let root = state.durable_store.lock().await.root().to_path_buf();
        let detail = detail.or_else(|| {
            (status == TeamHeadStatus::Failed)
                .then(|| brief_outcome(&root, &head, &turn).1)
                .flatten()
        });
        // Before the head counts as finished, so that its lead's `wait` and
        // reports find its changes back.
        let (merged, note) = settle_worktree(
            &state,
            &client,
            &head,
            status == TeamHeadStatus::Completed || out_of_time,
        )
        .await;
        let merged_back = merged
            .as_ref()
            .is_some_and(|merged| !merged.keeps_worktree());
        let recorded = state
            .teams
            .update_head(&head, |entry| {
                if entry.status.is_active() {
                    if status != TeamHeadStatus::Stopped {
                        // A stop asked for too late to matter is not the outcome.
                        entry.detail = None;
                    }
                    entry.finish(status, detail);
                }
                if let Some(note) = note {
                    entry.detail = Some(match entry.detail.take() {
                        Some(detail) => format!("{detail} {note}"),
                        None => note,
                    });
                }
                entry.merged = merged;
            })
            .ok()
            .flatten();
        close_when_idle(&state, &head).await;
        if merged_back {
            remove_merged_worktree(&state, &head).await;
        }
        if let Some((lead, ())) = recorded {
            notify(&state, &client, &lead).await;
        }
        return;
    }
}

/// A finished head's worktree: merged back into the lead's checkout
/// when `merge` (its brief completed or its time ran out), kept otherwise.
/// Returns what came back, and a note for its detail.
async fn settle_worktree(
    state: &Arc<ServerState>,
    client: &RpcClient,
    head: &SessionId,
    merge: bool,
) -> (Option<TeamHeadMerge>, Option<String>) {
    let Some((lead, handle, worktree)) = state.teams.head_worktree(head) else {
        return (None, None);
    };
    if !merge {
        return (None, Some(kept::kept_note(&worktree.path)));
    }
    // Not under another conversation's running turn in the lead's checkout.
    // The head's detail says so meanwhile, and gets back what it said.
    let mut waiting = None;
    loop {
        let workspace = state
            .durable_store
            .lock()
            .await
            .session(&lead)
            .map(|stored| stored.workspace_path.clone());
        let busy = match &workspace {
            Some(workspace) => crate::workspace_peer_refusal(state, &lead, workspace)
                .await
                .is_some(),
            None => false,
        };
        if !busy {
            break;
        }
        if waiting.is_none() {
            waiting = Some(
                state
                    .teams
                    .update_head(head, |entry| {
                        entry.detail.replace(
                            "Waiting to merge back: another conversation is working in the leader's checkout."
                                .to_owned(),
                        )
                    })
                    .ok()
                    .flatten()
                    .and_then(|(_, previous)| previous),
            );
            notify(state, client, &lead).await;
        }
        tokio::time::sleep(WATCH_INTERVAL).await;
    }
    if let Some(previous) = waiting {
        let _ = state
            .teams
            .update_head(head, |entry| entry.detail = previous);
    }
    match isolation::merge_back(&worktree, &handle).await {
        Ok(merged) => {
            let note = kept::unmerged_paths_note(&merged.unmerged, &worktree.path);
            (Some(merged), note)
        }
        Err(error) => (None, Some(kept::unmerged_note(&error, &worktree.path))),
    }
}

/// Remove a merged head's worktree once its process has closed; a head the
/// user has taken up again keeps it.
async fn remove_merged_worktree(state: &Arc<ServerState>, head: &SessionId) {
    if live(state, head).await.is_some() {
        return;
    }
    let Some((_, _, worktree)) = state.teams.head_worktree(head) else {
        return;
    };
    match isolation::remove(&worktree).await {
        Ok(()) => {
            let _ = state.teams.update_head(head, |entry| entry.worktree = None);
        }
        Err(error) => eprintln!("agentd: could not remove a merged head's worktree: {error}"),
    }
}

/// What a head is told when most of its budget is spent. Visible in its
/// conversation, as every message Synchord sends a head is.
const WRAP_UP: &str = "Synchord: most of this task's time budget is spent. Stop starting new work, finish what is in progress and write your report now.";

/// A head's time budget: told to wrap up at four fifths, stopped at the end.
struct Budget {
    started: tokio::time::Instant,
    length: Duration,
}

impl Budget {
    fn new(minutes: u16) -> Self {
        Self {
            started: tokio::time::Instant::now(),
            length: minute() * u32::from(minutes),
        }
    }

    fn nearly_spent(&self) -> bool {
        self.started.elapsed() >= self.length * 4 / 5
    }

    fn spent(&self) -> bool {
        self.started.elapsed() >= self.length
    }
}

/// How long a budget minute lasts: a minute, unless a test shortens it.
fn minute() -> Duration {
    std::env::var("SYNCHORD_TEAM_MINUTE_MS")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|ms| (50..=60_000).contains(ms))
        .map(Duration::from_millis)
        .unwrap_or(Duration::from_secs(60))
}

/// How a brief ended whose conversation is no longer live: closed by the
/// user, or its Agent process gone and its conversation reclaimed.
fn ended_offline(root: &Path, head: &SessionId, turn: &TurnId) -> (TeamHeadStatus, Option<String>) {
    let mut outcome = (
        TeamHeadStatus::Stopped,
        Some("Its conversation was closed.".to_owned()),
    );
    for event in crate::event_journal::read_turn(root, head, turn) {
        match event.event {
            SessionEventKind::TurnCompleted { status, .. } => {
                outcome = match status {
                    TurnStatus::Completed => (TeamHeadStatus::Completed, None),
                    TurnStatus::Failed => (TeamHeadStatus::Failed, None),
                    _ => (TeamHeadStatus::Stopped, None),
                };
            }
            SessionEventKind::AgentExited { .. } => {
                outcome = (
                    TeamHeadStatus::Failed,
                    Some("Its Agent process exited.".to_owned()),
                );
            }
            _ => {}
        }
    }
    outcome
}

/// Free the head's live slot once nothing more is running or waiting in it.
/// A message the user queued in it keeps it open.
async fn close_when_idle(state: &Arc<ServerState>, head: &SessionId) {
    let Some(session) = live(state, head).await else {
        return;
    };
    let snapshot = session.snapshot().await;
    let running = snapshot
        .turns
        .iter()
        .any(|turn| turn.status == TurnStatus::Running);
    let queued = state
        .durable_store
        .lock()
        .await
        .session(head)
        .is_some_and(|stored| stored.has_queued_prompts());
    if !running && !queued {
        crate::close_live_session(state, head).await;
    }
}

/// The final reply of a head's brief turn, and the reason it ended.
fn brief_outcome(root: &Path, head: &SessionId, turn: &TurnId) -> (String, Option<String>) {
    let (text, reason) = turn_reply(root, head, turn);
    let report = crate::tool_text::head_and_tail(text.trim(), REPORT_LIMIT).text;
    (report, reason)
}

/// A turn's final reply, bounded to `limit` (head and tail).
pub(super) fn reply_text(root: &Path, session: &SessionId, turn: &TurnId, limit: usize) -> String {
    let (text, _) = turn_reply(root, session, turn);
    crate::tool_text::head_and_tail(text.trim(), limit).text
}

fn turn_reply(root: &Path, session: &SessionId, turn: &TurnId) -> (String, Option<String>) {
    let mut text = String::new();
    let mut reason = None;
    for event in crate::event_journal::read_turn(root, session, turn) {
        match event.event {
            SessionEventKind::AgentMessageChunk { text: chunk } => text.push_str(&chunk),
            SessionEventKind::AgentMessageSnapshot { text: whole } => text = whole,
            SessionEventKind::TurnCompleted { stop_reason, .. } => reason = Some(stop_reason),
            _ => {}
        }
    }
    (text, reason)
}

async fn wait(
    state: &Arc<ServerState>,
    lead: &SessionId,
    arguments: &Value,
    cancelled: impl Future<Output = ()> + Send,
) -> ToolAnswer {
    let heads = state
        .teams
        .record(lead)
        .map(|record| record.heads)
        .unwrap_or_default();
    let requested = arguments
        .get("heads")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .filter(|list| !list.is_empty());
    let targets = match requested {
        Some(list) => {
            if let Some(unknown) = list
                .iter()
                .find(|handle| !heads.iter().any(|head| &head.handle == *handle))
            {
                return ToolAnswer::refused(format!("There is no head {unknown} in this team."));
            }
            list
        }
        None => heads
            .iter()
            .filter(|head| !head.collected)
            .map(|head| head.handle.clone())
            .collect(),
    };
    if targets.is_empty() {
        return ToolAnswer::ok(pretty(json!({
            "finished": [], "running": [],
            "note": "No heads to wait for: every report has been returned. Call list to see them."
        })));
    }
    let all = arguments.get("mode").and_then(Value::as_str) == Some("all");
    let seconds = arguments
        .get("timeoutSeconds")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_WAIT_SECONDS)
        .clamp(1, MAX_WAIT_SECONDS);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
    let mut changed = state.teams.subscribe();
    tokio::pin!(cancelled);
    let timed_out = loop {
        changed.borrow_and_update();
        let Some(record) = state.teams.record(lead) else {
            return ToolAnswer::refused("This team's record is gone.");
        };
        let active = targets
            .iter()
            .filter(|handle| {
                record
                    .head(handle)
                    .is_some_and(|head| head.status.is_active())
            })
            .count();
        if active == 0 || (!all && active < targets.len()) {
            break false;
        }
        tokio::select! {
            _ = changed.changed() => {}
            _ = tokio::time::sleep_until(deadline) => break true,
            _ = &mut cancelled => {
                return ToolAnswer::refused(
                    "The wait ended with this turn. The heads keep working; wait for them in a later turn.",
                );
            }
        }
    };
    let Some(record) = state.teams.record(lead) else {
        return ToolAnswer::refused("This team's record is gone.");
    };
    let root = state.durable_store.lock().await.root().to_path_buf();
    let (mut finished, mut running, mut collected) = (Vec::new(), Vec::new(), Vec::new());
    for handle in &targets {
        let Some(head) = record.head(handle) else {
            continue;
        };
        let mut entry = head_json(head);
        if head.status.is_active() {
            running.push(Value::Object(entry));
            continue;
        }
        let report = head
            .brief_turn_id
            .as_ref()
            .map(|turn| brief_outcome(&root, &head.session_id, turn).0)
            .unwrap_or_default();
        entry.insert(
            "report".into(),
            json!(if report.is_empty() {
                "(The head gave no final reply.)".to_owned()
            } else {
                report
            }),
        );
        finished.push(Value::Object(entry));
        collected.push(handle.clone());
    }
    let _ = state.teams.update(lead, |record| {
        for head in &mut record.heads {
            if collected.contains(&head.handle) {
                head.collected = true;
            }
        }
    });
    let mut answer = Map::new();
    answer.insert("finished".into(), Value::Array(finished));
    let still_running = !running.is_empty();
    answer.insert("running".into(), Value::Array(running));
    if timed_out && still_running {
        answer.insert(
            "note".into(),
            json!(format!(
                "Waited {seconds} s. Call wait again for the heads still running."
            )),
        );
    }
    ToolAnswer::ok(pretty(Value::Object(answer)))
}

async fn stop_by_handle(
    state: &Arc<ServerState>,
    client: &RpcClient,
    lead: &SessionId,
    arguments: &Value,
) -> ToolAnswer {
    let Some(handle) = arguments.get("head").and_then(Value::as_str) else {
        return ToolAnswer::refused("stop needs a head (h1, h2, ...).");
    };
    let Some(head) = state
        .teams
        .record(lead)
        .and_then(|record| record.head(handle).cloned())
    else {
        return ToolAnswer::refused(format!("There is no head {handle} in this team."));
    };
    if !head.status.is_active() {
        return ToolAnswer::ok(format!(
            "{handle} is not running; it ended {}.",
            status_word(head.status)
        ));
    }
    stop_head(state, &head, "Stopped by the leader.").await;
    notify(state, client, lead).await;
    ToolAnswer::ok(format!(
        "Asked {handle} to stop. wait returns what it had done."
    ))
}

/// Cancel a head's running brief. A head still starting is stopped before its
/// brief begins.
async fn stop_head(state: &Arc<ServerState>, head: &HeadRecord, detail: &str) -> bool {
    let turn = state
        .teams
        .update_head(&head.session_id, |entry| {
            if !entry.status.is_active() {
                return None;
            }
            entry.detail = Some(detail.to_owned());
            if entry.status == TeamHeadStatus::Starting {
                entry.finish(TeamHeadStatus::Stopped, None);
            }
            Some(entry.brief_turn_id.clone())
        })
        .ok()
        .flatten()
        .and_then(|(_, turn)| turn);
    let Some(turn) = turn else {
        return false;
    };
    let Some(turn) = turn else {
        return true;
    };
    match live(state, &head.session_id).await {
        Some(session) => session.cancel_turn(&turn).await.unwrap_or(false),
        None => false,
    }
}

async fn list(state: &Arc<ServerState>, lead: &SessionId) -> ToolAnswer {
    let record = state.teams.record(lead);
    let settings = record
        .as_ref()
        .map(|record| record.settings.clone())
        .unwrap_or_default();
    let heads = record.map(|record| record.heads).unwrap_or_default();
    let active = heads.iter().filter(|head| head.status.is_active()).count();
    let mut answer = Map::new();
    answer.insert("enabled".into(), json!(settings.enabled));
    answer.insert("ownWorktrees".into(), json!(settings.worktrees));
    // Each member as the user set it, and the part it works on.
    let names = member_names(&settings.members, agent_id);
    answer.insert(
        "members".into(),
        Value::Array(
            settings
                .members
                .iter()
                .zip(&names)
                .map(|(member, name)| {
                    let mut entry = Map::new();
                    entry.insert("member".into(), json!(name));
                    entry.insert("agent".into(), json!(agent_id(member.agent)));
                    if let Some(model) = &member.model {
                        entry.insert("model".into(), json!(model));
                    }
                    if let Some(effort) = &member.reasoning_effort {
                        entry.insert("effort".into(), json!(effort));
                    }
                    if let Some(mode) = &member.permission_mode {
                        entry.insert(
                            "permissions".into(),
                            json!(catalog::permission_name(member.agent, mode)),
                        );
                    }
                    if let Some(working) = heads.iter().find(|head| {
                        head.status.is_active() && head.member.as_deref() == Some(name.as_str())
                    }) {
                        entry.insert("workingOn".into(), json!(working.handle));
                    }
                    Value::Object(entry)
                })
                .collect(),
        ),
    );
    answer.insert("minutesPerHead".into(), json!(settings.minutes_per_head));
    answer.insert("active".into(), json!(active));
    answer.insert(
        "heads".into(),
        Value::Array(
            heads
                .iter()
                .map(|head| {
                    let mut entry = head_json(head);
                    entry.insert("reported".into(), json!(head.collected));
                    Value::Object(entry)
                })
                .collect(),
        ),
    );
    if !settings.enabled {
        answer.insert("note".into(), json!(OFF));
    }
    ToolAnswer::ok(pretty(Value::Object(answer)))
}

/// The team as the desktop shows it: settings, why the conversation cannot
/// lead with them if it cannot, and the heads whose conversations remain.
pub(crate) async fn team_snapshot(state: &Arc<ServerState>, lead: &SessionId) -> SessionTeam {
    let record = state.teams.record(lead);
    let settings = record
        .as_ref()
        .map(|record| record.settings.clone())
        .unwrap_or_default();
    let (stored, heads) = {
        let store = state.durable_store.lock().await;
        let stored = store
            .session(lead)
            .map(|stored| (stored.agent, stored.native_session_id.clone()));
        let heads = record
            .as_ref()
            .map(|record| {
                record
                    .heads
                    .iter()
                    .filter(|head| store.contains_session(&head.session_id))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        (stored, heads)
    };
    let sessions = state.sessions.lock().await;
    let lead_route = stored
        .as_ref()
        .map_or(TeamLeadRoute::Block, |(agent, native)| {
            route(
                *agent,
                record
                    .as_ref()
                    .and_then(|record| record.tool_thread.as_deref()),
                native,
            )
        });
    let unavailable = if settings.enabled
        && lead_route == TeamLeadRoute::Tool
        && sessions
            .get(lead)
            .is_some_and(|session| !session.leads_team())
    {
        stored.as_ref().and_then(|(agent, _)| match agent {
            AgentKind::Claude => Some("Claude Code loads Synchord's team tool when its process starts; reopen this conversation to lead.".to_owned()),
            AgentKind::Grok => Some("Grok Build loads Synchord's team tool when the conversation opens. Reopen this conversation to lead.".to_owned()),
            AgentKind::Muse => Some("Reopen this conversation in a Muse Code host that supports session MCP to load Synchord's team tool.".to_owned()),
            AgentKind::Antigravity => Some("Antigravity loads Synchord's team tool when the conversation opens. Reopen this conversation to lead.".to_owned()),
            _ => None,
        })
    } else {
        None
    };
    let heads = heads
        .iter()
        .map(|head| head.view(sessions.contains_key(&head.session_id)))
        .collect();
    SessionTeam {
        lead_session_id: lead.clone(),
        settings,
        lead_route,
        lead_unavailable: unavailable,
        heads,
    }
}

/// Session MCP and a Codex thread that started with the tool use it.
/// Codex threads that started without the dynamic tool use a fenced block.
pub(super) fn route(agent: AgentKind, tool_thread: Option<&str>, native: &str) -> TeamLeadRoute {
    match agent {
        agent if uses_team_mcp(agent) => TeamLeadRoute::Tool,
        AgentKind::Codex if tool_thread == Some(native) => TeamLeadRoute::Tool,
        _ => TeamLeadRoute::Block,
    }
}

pub(crate) async fn notify(state: &Arc<ServerState>, client: &RpcClient, lead: &SessionId) {
    let team = team_snapshot(state, lead).await;
    let _ = client
        .notify(
            "team.changed",
            serde_json::to_value(TeamChangedNotification { team }).expect("teams serialize"),
        )
        .await;
}

fn validate(settings: &TeamSettings) -> Result<TeamSettings, String> {
    if settings.members.len() > usize::from(MAX_MEMBERS) {
        return Err(format!("A team has at most {MAX_MEMBERS} members."));
    }
    if !(1..=MAX_MINUTES_PER_HEAD).contains(&settings.minutes_per_head) {
        return Err(format!(
            "A member's time is between 1 and {MAX_MINUTES_PER_HEAD} minutes."
        ));
    }
    if settings.enabled && settings.members.is_empty() {
        return Err("Add at least one member.".to_owned());
    }
    // Blank choices are the Agent's defaults.
    let mut members = Vec::new();
    for member in &settings.members {
        let chosen = |value: &Option<String>| {
            value
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        let (model, reasoning_effort) = (chosen(&member.model), chosen(&member.reasoning_effort));
        if [&model, &reasoning_effort]
            .iter()
            .any(|value| value.as_ref().is_some_and(|value| value.len() > 200))
        {
            return Err("A member's model or effort name is too long.".to_owned());
        }
        // A mode its Agent does not start in would fail every part it takes.
        let permission_mode = chosen(&member.permission_mode);
        if let Some(mode) = &permission_mode {
            let offered = crate::agent_registry::permission_choices(member.agent);
            if !offered.iter().any(|choice| &choice.value == mode) {
                return Err(format!(
                    "{} has no permission mode {mode}; it offers {}.",
                    agent_name(member.agent),
                    offered
                        .iter()
                        .map(|choice| choice.value.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        }
        members.push(TeamMember {
            agent: member.agent,
            model,
            reasoning_effort,
            permission_mode,
        });
    }
    Ok(TeamSettings {
        members,
        ..settings.clone()
    })
}

/// Why a new conversation cannot start with these team settings.
pub(crate) fn reject_creation(settings: &TeamSettings) -> Option<String> {
    validate(settings).err()
}

/// Change a conversation's team settings. A change to its MCP list reopens an
/// idle conversation on the same native identity. Claude Code loads the tool
/// when first switched on and keeps it until the process ends.
pub(crate) async fn configure(
    state: &Arc<ServerState>,
    client: &RpcClient,
    lead: &SessionId,
    settings: TeamSettings,
) -> Result<SessionTeam, (i32, String)> {
    let settings = validate(&settings).map_err(|reason| (-32602, reason))?;
    let Some((agent, workspace)) = state
        .durable_store
        .lock()
        .await
        .session(lead)
        .map(|stored| (stored.agent, stored.workspace_path.clone()))
    else {
        return Err((-32004, "durable session not found".to_owned()));
    };
    if settings.enabled
        && settings.worktrees
        && let Some(reason) = isolation::unavailable(workspace.as_str()).await
    {
        return Err((-32602, reason));
    }
    let lifecycle = state.session_lifecycle.lock().await;
    if state.launching.lock().await.contains_key(lead) {
        return Err((
            -32002,
            "This conversation is opening. Try changing delegation again once it has opened."
                .to_owned(),
        ));
    }
    let mut restart = false;
    if uses_team_mcp(agent)
        && (settings.enabled || agent != AgentKind::Claude)
        && let Some(session) = live(state, lead).await
        && settings.enabled != session.leads_team()
    {
        let snapshot = session.snapshot().await;
        restart =
            snapshot.runtime != SessionRuntimeState::Exited && snapshot.messages_closed.is_none();
        if restart
            && (snapshot.runtime != SessionRuntimeState::Ready
                || snapshot
                    .turns
                    .iter()
                    .any(|turn| turn.status == TurnStatus::Running)
                || snapshot.tasks.as_ref().is_some_and(|tasks| {
                    tasks.observing && tasks.live_background.iter().any(|task| !task.ambient)
                })
                || snapshot
                    .goal
                    .as_ref()
                    .is_some_and(|goal| goal.status == synchord_protocol::GoalStatus::Active))
        {
            let message = if agent == AgentKind::Claude {
                "Switching delegation on restarts Claude Code's process; wait for the current turn to finish.".to_owned()
            } else {
                format!(
                    "Changing delegation reloads this conversation in {}. Wait for the current turn or background work to finish.",
                    agent_name(agent)
                )
            };
            return Err((-32002, message));
        }
    }
    let save = || {
        state
            .teams
            .update(lead, |record| record.settings = settings)
            .map_err(|error| (-32603, format!("could not save the team: {error}")))
    };
    if restart {
        if let Err(error) =
            crate::restart_session(state, client, lead, lifecycle, None, true, save).await
        {
            notify(state, client, lead).await;
            return Err(error);
        }
    } else {
        if !state.durable_store.lock().await.contains_session(lead) {
            return Err((-32004, "durable session not found".to_owned()));
        }
        save()?;
        drop(lifecycle);
    }
    notify(state, client, lead).await;
    let team = team_snapshot(state, lead).await;
    if let Some(message) = team.lead_unavailable {
        return Err((-32002, message));
    }
    Ok(team)
}

/// One member's brief and, once it finished, its report: what the desktop
/// shows when the user opens the member in the background view. Read from
/// the member's journal, never loaded with the team.
pub(crate) fn head_detail(
    state: &ServerState,
    root: &Path,
    lead: &SessionId,
    member: &SessionId,
) -> Result<synchord_protocol::TeamHeadDetail, String> {
    let record = state
        .teams
        .record(lead)
        .ok_or_else(|| "That conversation leads no team.".to_owned())?;
    let head = record
        .heads
        .iter()
        .find(|head| &head.session_id == member)
        .ok_or_else(|| "That conversation is not a member of this team.".to_owned())?;
    let Some(turn) = &head.brief_turn_id else {
        return Ok(synchord_protocol::TeamHeadDetail::default());
    };
    let brief = crate::event_journal::read_turn(root, member, turn)
        .into_iter()
        .find_map(|event| match event.event {
            SessionEventKind::TurnStarted { prompt, .. } => Some(prompt),
            _ => None,
        })
        // The footer Synchord adds follows the brief after a rule.
        .map(|prompt| {
            prompt
                .rsplit_once("\n\n---\n")
                .map_or(prompt.as_str(), |(brief, _)| brief)
                .trim()
                .to_owned()
        });
    let report = (!head.status.is_active())
        .then(|| reply_text(root, member, turn, REPORT_LIMIT))
        .filter(|report| !report.is_empty());
    Ok(synchord_protocol::TeamHeadDetail { brief, report })
}

/// Stop one head, or every running head, of a lead: the desktop's Stop and
/// Stop all.
pub(crate) async fn stop_heads(
    state: &Arc<ServerState>,
    client: &RpcClient,
    lead: &SessionId,
    only: Option<&SessionId>,
) -> Result<u32, String> {
    let heads = state
        .teams
        .record(lead)
        .map(|record| record.heads)
        .unwrap_or_default();
    if let Some(only) = only
        && !heads.iter().any(|head| &head.session_id == only)
    {
        return Err("That conversation is not a member of this team.".to_owned());
    }
    let mut stopped = 0;
    for head in heads
        .iter()
        .filter(|head| head.status.is_active() && only.is_none_or(|only| only == &head.session_id))
    {
        if stop_head(state, head, "Stopped from the team panel.").await {
            stopped += 1;
        }
    }
    notify(state, client, lead).await;
    Ok(stopped)
}

/// The lead is being deleted: stop its running heads and drop its record.
/// Its heads stay as ordinary conversations.
pub(crate) async fn forget_lead(state: &Arc<ServerState>, lead: &SessionId) {
    let heads = state
        .teams
        .record(lead)
        .map(|record| record.heads)
        .unwrap_or_default();
    for head in heads.iter().filter(|head| head.status.is_active()) {
        stop_head(state, head, "Its leader was deleted.").await;
    }
    // A head in its own worktree is found through the record until its
    // conversation goes.
    if !heads.iter().any(|head| head.worktree.is_some()) {
        state.teams.remove(lead);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_one_bounded_line() {
        assert_eq!(
            title_for(Some("  Fix   the parser  "), "brief"),
            "Fix the parser"
        );
        assert_eq!(title_for(None, "First line\nsecond"), "First line");
        let long = "word ".repeat(40);
        let title = title_for(Some(&long), "brief");
        assert_eq!(title.chars().count(), MAX_TITLE_CHARS);
        assert!(title.ends_with('…'));
    }

    fn member(agent: AgentKind, model: &str) -> TeamMember {
        TeamMember {
            agent,
            model: Some(model.to_owned()),
            reasoning_effort: None,
            permission_mode: None,
        }
    }

    /// Members are kept as the user set them, two of one Agent included;
    /// blank choices are the Agent's defaults; there are at most four.
    #[test]
    fn settings_are_validated() {
        let settings = validate(&TeamSettings {
            enabled: true,
            members: vec![
                member(AgentKind::Muse, "spark"),
                member(AgentKind::Muse, "  "),
                member(AgentKind::Codex, "gpt"),
            ],
            minutes_per_head: 30,
            worktrees: false,
        })
        .unwrap();
        assert_eq!(settings.members.len(), 3);
        assert_eq!(settings.members[1].model, None);
        let five = (0..5).map(|_| member(AgentKind::Muse, "spark")).collect();
        assert!(
            validate(&TeamSettings {
                enabled: true,
                members: five,
                minutes_per_head: 30,
                worktrees: false,
            })
            .is_err()
        );
        assert!(
            validate(&TeamSettings {
                enabled: true,
                members: Vec::new(),
                minutes_per_head: 30,
                worktrees: false,
            })
            .is_err()
        );
        // Off, there may be no members yet.
        assert!(validate(&TeamSettings::default()).is_ok());
    }

    #[test]
    fn session_mcp_leads_and_a_codex_thread_with_the_tool_lead_by_tool() {
        for agent in [
            AgentKind::Claude,
            AgentKind::Grok,
            AgentKind::Muse,
            AgentKind::Antigravity,
        ] {
            assert_eq!(route(agent, None, "n"), TeamLeadRoute::Tool);
        }
        assert_eq!(
            route(AgentKind::Codex, Some("thread"), "thread"),
            TeamLeadRoute::Tool
        );
        assert_eq!(
            route(AgentKind::Codex, None, "thread"),
            TeamLeadRoute::Block
        );
        assert_eq!(
            route(AgentKind::Codex, Some("other"), "thread"),
            TeamLeadRoute::Block
        );
        let on = TeamSettings {
            enabled: true,
            members: vec![member(AgentKind::Codex, "gpt")],
            minutes_per_head: 30,
            worktrees: false,
        };
        assert!(reject_creation(&on).is_none());
        assert!(
            reject_creation(&TeamSettings {
                members: Vec::new(),
                ..on
            })
            .is_some()
        );
    }

    #[test]
    fn a_reports_merge_sentence_lists_the_files_and_the_conflicts() {
        let mut head = crate::team::record::tests_support::head("h1");
        assert_eq!(merge_summary(&head), None);
        head.merged = Some(TeamHeadMerge::default());
        assert_eq!(
            merge_summary(&head).unwrap(),
            "Its worktree had no changes to merge."
        );
        head.merged = Some(TeamHeadMerge {
            changed: vec!["a.rs".into(), "b.rs".into()],
            conflicts: vec!["b.rs".into()],
            ..TeamHeadMerge::default()
        });
        assert_eq!(
            merge_summary(&head).unwrap(),
            "Merged into your checkout: a.rs, b.rs. Conflicts to resolve in: b.rs."
        );
        head.merged = Some(TeamHeadMerge {
            changed: (0..25).map(|index| format!("f{index}")).collect(),
            conflicts: Vec::new(),
            ..TeamHeadMerge::default()
        });
        assert!(merge_summary(&head).unwrap().ends_with("f19 and 5 more."));
        head.merged = Some(TeamHeadMerge {
            unmerged: vec!["vendor/tool".into()],
            ..TeamHeadMerge::default()
        });
        assert_eq!(
            merge_summary(&head).unwrap(),
            "Not merged into your checkout: vendor/tool."
        );
    }

    #[test]
    fn the_footer_names_the_lead_and_asks_for_a_report_without_commits() {
        let shared = footer("Refactor", "Claude Code", false);
        assert!(shared.contains("\"Refactor\" (Claude Code)"));
        assert!(shared.contains("Do not commit"));
        assert!(shared.contains("report"));
        assert!(shared.contains("Other Agents may be editing"));
        // A head in its own worktree is told what it has and what comes back.
        let own = footer("Refactor", "Claude Code", true);
        assert!(own.contains("your own Git worktree"));
        assert!(own.contains("none of its ignored files"));
        assert!(own.contains("merged back"));
        assert!(own.contains("Do not commit"));
        assert!(own.contains("git stash"));
    }

    /// A report is read from a journal another writer may be appending to:
    /// a half-written last line is skipped and the file is left as it was.
    #[test]
    fn a_report_is_the_briefs_final_reply_read_without_touching_the_journal() {
        use synchord_protocol::{SessionEvent, TurnStatus};
        let root = tempfile::tempdir().unwrap();
        let head = SessionId::new();
        let (brief, later) = (TurnId::new(), TurnId::new());
        let journal = crate::event_journal::EventJournal::open(root.path(), head.clone()).unwrap();
        let events = [
            (
                Some(&brief),
                SessionEventKind::AgentMessageChunk {
                    text: "Draft ".into(),
                },
            ),
            (
                Some(&brief),
                SessionEventKind::AgentMessageSnapshot {
                    text: "Changed ".into(),
                },
            ),
            (
                Some(&brief),
                SessionEventKind::AgentMessageChunk {
                    text: "parse.rs.".into(),
                },
            ),
            (
                Some(&later),
                SessionEventKind::AgentMessageChunk {
                    text: "Not the report.".into(),
                },
            ),
            (
                Some(&brief),
                SessionEventKind::TurnCompleted {
                    status: TurnStatus::Completed,
                    stop_reason: "end_turn".into(),
                },
            ),
        ];
        for (seq, (turn, event)) in events.into_iter().enumerate() {
            journal
                .append(&SessionEvent {
                    session_id: head.clone(),
                    seq: seq as u64 + 1,
                    turn_id: turn.cloned(),
                    event,
                })
                .unwrap();
        }
        let path = std::fs::read_dir(root.path().join("events"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.extend_from_slice(br#"{"sessionId":"half-writ"#);
        std::fs::write(&path, &bytes).unwrap();

        let (report, reason) = brief_outcome(root.path(), &head, &brief);
        assert_eq!(report, "Changed parse.rs.");
        assert_eq!(reason.as_deref(), Some("end_turn"));
        assert_eq!(
            ended_offline(root.path(), &head, &brief),
            (TeamHeadStatus::Completed, None)
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        // A brief with nothing recorded was closed before it ended.
        assert_eq!(
            ended_offline(root.path(), &head, &TurnId::new()).0,
            TeamHeadStatus::Stopped
        );
    }

    #[test]
    fn agent_ids_round_trip() {
        for agent in [
            AgentKind::Codex,
            AgentKind::Claude,
            AgentKind::Grok,
            AgentKind::Muse,
            AgentKind::Antigravity,
        ] {
            assert_eq!(parse_agent(agent_id(agent)), Some(agent));
        }
        assert_eq!(parse_agent("copilot"), None);
    }
}
