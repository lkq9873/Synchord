mod context;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};
use synchord_protocol::{
    AgentImplementation, AgentKind, AgentPath, ApprovalDetail, ApprovalEscalation, ApprovalId,
    ApprovalOption, ApprovalRequest, ApprovalResponse, INTERNAL_ERROR, METHOD_NOT_FOUND, RpcClient,
    RpcInbound, SessionCommand, SessionCommandAction, SessionConfigChangeBehavior,
    SessionConfigChoice, SessionConfigOption, SessionConfigValue, SessionEventKind, SessionId,
    SessionSnapshot, ToolCallId, ToolCallStatus, TurnId, TurnStatus,
};
use synchord_protocol::{
    FileChangeKind, GoalStatus, NoticeLevel, PlanEntry, PlanEntryStatus, SessionGoal,
    SessionGoalAction, ToolDetail, ToolFileChange, ToolKind, ToolText, TurnOrigin,
};
use tokio::sync::Mutex;
use tokio::time::{sleep, timeout};

use crate::event_journal::EventJournal;
use crate::session::{SessionIdentity, command_argument, replacement_offer, slash_command_name};
use crate::shared_host::{Hold, HostSpec, SharedHost};
use crate::tool_text;

mod auto_review;
mod background_tasks;
mod cancel;
mod collaboration_mode;
mod desktop_tools;
mod directories;
pub(crate) mod experimental;
mod feedback;
mod images;
pub(crate) mod import;
mod instructions;
pub(crate) mod memories;
mod native_history;
mod notices;
mod permission_update;
mod plan;
mod read_state;
mod revert;
pub(crate) use read_state::mark_thread_read;
pub(crate) mod side;
mod speed;
mod subagents;
mod team;
mod title;
mod tools;
pub(crate) mod windows_sandbox;
use native_history::NativePermission;
pub(crate) use native_history::history_tool_event;
use speed::{ModelSpeeds, Speed};
use tools::ActiveTools;

const CODEX_STATE_RETRY_DELAYS: [Duration; 3] = [
    Duration::from_millis(500),
    Duration::from_millis(1_500),
    Duration::from_secs(5),
];

#[derive(Debug)]
struct CodexStateTemporarilyUnavailable;

impl fmt::Display for CodexStateTemporarilyUnavailable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(
            "Codex state is temporarily unavailable while Codex Desktop may be updating or switching accounts. Wait for Codex Desktop to finish, then retry; Synchord did not modify Codex state.",
        )
    }
}

impl std::error::Error for CodexStateTemporarilyUnavailable {}

#[derive(Clone, Debug)]
struct CodexModel {
    id: String,
    name: String,
    description: Option<String>,
    default_effort: String,
    efforts: Vec<SessionConfigChoice>,
    speeds: ModelSpeeds,
    /// The catalog's input modalities; absence is unknown, not text-only.
    supports_images: Option<bool>,
}

/// One of the three approval postures Codex's own clients offer, with the
/// app-server policy each one sends. The ids, names and policies mirror
/// the audited codex-acp 1.10.0 `AgentMode`. Keep these stable after wrapper
/// retirement; `agent-full-access` meets the Desktop's existing confirmation.
struct CodexPermission {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    approval_policy: &'static str,
    approvals_reviewer: &'static str,
    full_access: bool,
}

/// Ordered from the most to the least access, so the default comes first.
const CODEX_PERMISSIONS: [CodexPermission; 3] = [
    CodexPermission {
        id: "agent-full-access",
        name: "Full access",
        description: "Unrestricted access to the internet and any file on your computer",
        approval_policy: "never",
        approvals_reviewer: "user",
        full_access: true,
    },
    CodexPermission {
        id: "agent",
        name: "Approve for me",
        description: "Only ask for actions detected as potentially unsafe",
        approval_policy: "on-request",
        approvals_reviewer: "auto_review",
        full_access: false,
    },
    CodexPermission {
        id: "read-only",
        name: "Ask for approval",
        description: "Always ask to edit external files and use the internet",
        approval_policy: "on-request",
        approvals_reviewer: "user",
        full_access: false,
    },
];

/// Automatic approval, every Agent's default.
/// Only new threads start in it: a reopened conversation keeps the posture
/// saved with it, and one that has none of Synchord's -- taken from Codex's
/// own history -- the policy its app-server reports (`NativePermission`).
pub(crate) const CODEX_DEFAULT_PERMISSION: &str = "agent-full-access";

/// The posture a launch starts in. `own` says it is the conversation's --
/// asked for now, or saved with it -- rather than the default for a new one.
#[derive(Clone)]
struct InitialPermission {
    mode: String,
    own: bool,
}

/// What a saved conversation shows for one of its settings.
fn saved_setting(snapshot: Option<&SessionSnapshot>, id: &str) -> Option<String> {
    snapshot?
        .config_options
        .iter()
        .find(|option| option.id == id)
        .and_then(|option| match &option.current_value {
            SessionConfigValue::String(value) => Some(value.clone()),
            _ => None,
        })
}

/// The postures a new Codex conversation can start in, the default first.
pub(crate) fn permission_choices() -> Vec<SessionConfigChoice> {
    CODEX_PERMISSIONS
        .iter()
        .map(|permission| SessionConfigChoice {
            value: permission.id.to_owned(),
            name: permission.name.to_owned(),
            description: Some(permission.description.to_owned()),
        })
        .collect()
}

/// The permission a new native session starts with.
///
/// The request's own mode wins, and an unknown one is refused before any
/// process starts. This path used to take no permission at all: `session.create`
/// accepted `permissionMode`, the ACP route honoured it, and native Codex --
/// the default route for new sessions -- silently started at "agent", which
/// auto-reviews approvals the user asked to review themselves. The create
/// params promise the opposite: a mode chosen at creation is applied or it is an
/// error, never ignored. Found by the first real-turn probe, whose dry run asked
/// for read-only and read back "agent".
///
/// With no mode asked for, a reopened conversation takes the one saved with
/// it. It used to take what the app-server reported of the resumed thread,
/// and Codex restores a thread's approval policy, reviewer, model and effort
/// in a new process but not its sandbox (0.160.0: a full-access thread comes
/// back `workspaceWrite`). So a conversation in Full access, reopened after
/// Synchord or the app-server restarted, ran in a sandbox that asked for
/// nothing, under the name "Workspace access (CLI)".
fn initial_permission(
    requested: Option<String>,
    restored: Option<&SessionSnapshot>,
) -> Result<InitialPermission, String> {
    if let Some(value) = requested {
        return codex_permission(&value)
            .map(|permission| InitialPermission {
                mode: permission.id.to_owned(),
                own: true,
            })
            .ok_or_else(|| format!("unknown Codex permission mode: {value}"));
    }
    let raw = saved_setting(restored, "permission_mode");
    let saved = raw.as_deref().and_then(codex_permission).map(|p| p.id);
    let native_saved = raw.as_deref().is_some_and(|mode| {
        matches!(
            mode,
            "cli-policy" | "cli-full-access" | "cli-always-approve"
        )
    });
    let missing_restored = restored.is_some() && saved.is_none() && !native_saved;
    Ok(InitialPermission {
        mode: saved
            .unwrap_or(if missing_restored {
                "read-only"
            } else {
                CODEX_DEFAULT_PERMISSION
            })
            .to_owned(),
        own: saved.is_some() || missing_restored,
    })
}
fn codex_permission(id: &str) -> Option<&'static CodexPermission> {
    CODEX_PERMISSIONS
        .iter()
        .find(|permission| permission.id == id)
}

/// The per-turn policy fields for a posture. `turn/start` applies them to the
/// turn and to subsequent ones, so every turn states its own.
fn codex_turn_policy(permission: &CodexPermission) -> [(&'static str, Value); 3] {
    let sandbox = if permission.full_access {
        json!({"type": "dangerFullAccess"})
    } else {
        json!({
            "type": "workspaceWrite",
            "writableRoots": [],
            "networkAccess": false,
            "excludeTmpdirEnvVar": false,
            "excludeSlashTmp": false
        })
    };
    [
        ("approvalPolicy", json!(permission.approval_policy)),
        ("approvalsReviewer", json!(permission.approvals_reviewer)),
        ("sandboxPolicy", sandbox),
    ]
}

/// Runtime roots give the Agent project context, while per-turn roots retain
/// the chosen sandbox posture. Read-only and full-access policies are untouched.
fn workspace_roots(workspace: &AgentPath, directories: &[String]) -> Vec<String> {
    std::iter::once(workspace.as_str().to_owned())
        .chain(
            directories
                .iter()
                .filter(|path| path.as_str() != workspace.as_str())
                .cloned(),
        )
        .collect()
}
fn add_writable_roots(params: &mut Map<String, Value>, directories: &[String]) {
    let Some(policy) = params.get_mut("sandboxPolicy") else {
        return;
    };
    if policy["type"].as_str() != Some("workspaceWrite") || directories.is_empty() {
        return;
    }
    let Some(roots) = policy
        .get_mut("writableRoots")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for directory in directories {
        let value = json!(directory);
        if !roots.contains(&value) {
            roots.push(value);
        }
    }
}

/// The turn's input items: the prompt, then any direct images as data URLs.
fn codex_input(prompt: &str, images: &[crate::attachments::NativeImage]) -> Value {
    let mut input = vec![json!({"type": "text", "text": prompt, "text_elements": []})];
    input.extend(images.iter().map(|image| {
        json!({
            "type": "image",
            "url": format!("data:{};base64,{}", image.media_type, image.data_base64)
        })
    }));
    Value::Array(input)
}

fn codex_skill_input(
    prompt: &str,
    images: &[crate::attachments::NativeImage],
    skill: Option<&crate::skills::ResolvedSkill>,
) -> Value {
    let mut input = codex_input(prompt, images);
    if let Some(skill) = skill {
        input
            .as_array_mut()
            .expect("Codex input is an array")
            .push(skill.codex_item());
    }
    input
}

/// What `/review` and its variants ask Codex to review.
fn review_target(command: &str, argument: &str) -> Result<Value, String> {
    let argument = argument.trim();
    match command {
        "review" if argument.is_empty() => Ok(json!({"type": "uncommittedChanges"})),
        "review" => Ok(json!({"type": "custom", "instructions": argument})),
        "review-branch" if !argument.is_empty() => {
            Ok(json!({"type": "baseBranch", "branch": argument}))
        }
        "review-commit" if !argument.is_empty() => {
            Ok(json!({"type": "commit", "sha": argument, "title": null}))
        }
        "review-branch" => Err("Usage: /review-branch <base branch>".to_owned()),
        "review-commit" => Err("Usage: /review-commit <commit>".to_owned()),
        _ => Err(format!("not a review command: /{command}")),
    }
}

/// The signed-in account as `account/read` reports it, without the email.
fn format_account(response: &Value) -> String {
    match response.pointer("/account/type").and_then(Value::as_str) {
        Some("chatgpt") => match response
            .pointer("/account/planType")
            .and_then(Value::as_str)
        {
            Some(plan) => format!("ChatGPT subscription ({plan})"),
            None => "ChatGPT subscription".to_owned(),
        },
        Some("apiKey") => "OpenAI API key".to_owned(),
        Some("amazonBedrock") => "Amazon Bedrock".to_owned(),
        Some(other) => other.to_owned(),
        None if response.get("requiresOpenaiAuth").and_then(Value::as_bool) == Some(true) => {
            "Not signed in".to_owned()
        }
        None => "Not reported".to_owned(),
    }
}

#[derive(Clone, Debug)]
struct ActiveTurn {
    synchord_id: TurnId,
    native_id: Option<String>,
    /// Codex began this turn itself (a goal's continuation): no Synchord
    /// request is waiting on it, and its Synchord id is Codex's own.
    agent_begun: bool,
    review: bool,
}

/// The dynamic tools a new thread starts with: the desktop tools the desktop
/// can host (its browser, other apps' windows on Windows), and the team tool
/// while delegation is on.
fn tool_catalog(desktop: crate::desktop_tools::DesktopTools, team: bool) -> Value {
    let tools = desktop
        .offered()
        .map(crate::desktop_tools::DesktopTool::definition)
        .chain(team.then(crate::team::definition))
        .map(|mut definition| {
            definition["type"] = json!("function");
            definition
        })
        .collect::<Vec<_>>();
    if tools.is_empty() {
        Value::Null
    } else {
        Value::Array(tools)
    }
}

#[derive(Clone)]
pub struct CodexSession {
    rpc: RpcClient,
    native_thread_id: Arc<str>,
    proposed_plan: Arc<Mutex<Option<synchord_protocol::PendingSessionPlan>>>,
    fresh_native_thread: bool,
    agent: AgentImplementation,
    snapshot: Arc<Mutex<SessionSnapshot>>,
    event_delivery: Arc<Mutex<()>>,
    current_turn: Arc<Mutex<Option<ActiveTurn>>>,
    turn_model: Arc<crate::turn_model::Restoration>,
    cancel_requested: Arc<Mutex<Option<TurnId>>>,
    active_tools: Arc<Mutex<ActiveTools>>,
    background_tasks: Arc<background_tasks::BackgroundTasks>,
    /// Its hold on the app-server every Codex conversation shares.
    hold: Arc<Hold>,
    closing: Arc<AtomicBool>,
    /// Whether this conversation has let go of the host: once only.
    released: Arc<AtomicBool>,
    /// Ends the host monitor when the conversation closes.
    stopped: Arc<tokio::sync::Notify>,
    pending_permissions: crate::session::PendingPermissions,
    desktop_tools: crate::desktop_tools::DesktopTools,
    /// Desktop tool and team calls in progress, answered when their turn ends.
    pending_tool_calls: crate::session::PendingPermissions,
    /// This parent turn's calls, scoped by native thread, turn and call id.
    desktop_calls: Arc<Mutex<HashMap<desktop_tools::CallKey, crate::desktop_tools::DesktopTool>>>,
    desktop_tool_owners: desktop_tools::Owners,
    /// What the user allowed with the desktop tools for this conversation.
    desktop_grants: crate::desktop_tools::DesktopGrants,
    /// The lead's port, for a thread whose catalog has the team tool.
    team: Option<crate::team::LeadPort>,
    /// The thread this process started with the team tool in its catalog.
    team_thread: Option<Arc<str>>,
    desktop: RpcClient,
    inputs: crate::user_input::Inputs,
    models: Arc<Vec<CodexModel>>,
    model: Arc<Mutex<String>>,
    effort: Arc<Mutex<String>>,
    mode: Arc<Mutex<String>>,
    permission: Arc<Mutex<String>>,
    web_search_mode: Option<synchord_protocol::CodexWebSearchMode>,
    developer_instructions: Option<Arc<str>>,
    native_permission: Option<Arc<NativePermission>>,
    directories: Arc<Mutex<Option<Vec<String>>>>,
    speed: Arc<Mutex<Speed>>,
    latest_usage: Arc<Mutex<Option<Value>>>,
    attributed_usage: Arc<Mutex<Option<(TurnId, synchord_protocol::UsageCounts)>>>,
    /// Each subagent thread's latest reply, for the parent's record of it
    /// finishing: the child's own traffic is not shown.
    subagent_replies: Arc<Mutex<HashMap<String, String>>>,
    subagent_models: Arc<Mutex<subagents::Models>>,
    /// Denials of Codex's auto-review the person can still allow once.
    auto_review_denials: Arc<Mutex<auto_review::Denials>>,
    /// `/import`'s detection and the imports waited for (`import`).
    imports: Arc<Mutex<import::Imports>>,
    /// What Codex said besides its reply: shown, or waiting for a turn.
    notices: Arc<Mutex<crate::notice_queue::NoticeQueue>>,
    event_journal: side::Events,
    /// One temporary conversation, independently routed on the shared host.
    side: Arc<Mutex<Option<CodexSession>>>,
}

fn reported_token_counts(value: &Value) -> Option<synchord_protocol::UsageCounts> {
    let counts = value.pointer("/tokenUsage/total")?;
    Some(synchord_protocol::UsageCounts {
        tokens: counts.get("totalTokens")?.as_u64()?,
        input: counts.get("inputTokens").and_then(Value::as_u64),
        cached: counts.get("cachedInputTokens").and_then(Value::as_u64),
        cache_writes: None,
        output: counts.get("outputTokens").and_then(Value::as_u64),
        reasoning: counts.get("reasoningOutputTokens").and_then(Value::as_u64),
    })
}

impl CodexSession {
    pub(crate) async fn reported_turn_tokens(
        &self,
        turn: &TurnId,
    ) -> Option<synchord_protocol::UsageCounts> {
        self.attributed_usage
            .lock()
            .await
            .as_ref()
            .filter(|(owner, _)| owner == turn)
            .map(|(_, counts)| counts.clone())
    }
    pub(crate) async fn reported_tokens(&self) -> Option<synchord_protocol::UsageCounts> {
        let latest = self.latest_usage.lock().await.clone();
        if let Some(value) = latest {
            return reported_token_counts(&value);
        }
        // A resumed/imported thread can have unrecorded native history. Only
        // a thread we actually started, before its first turn, has a known zero.
        if self.fresh_native_thread && self.snapshot.lock().await.turns.is_empty() {
            return Some(synchord_protocol::UsageCounts {
                tokens: 0,
                input: Some(0),
                cached: Some(0),
                cache_writes: None,
                output: Some(0),
                reasoning: Some(0),
            });
        }
        None
    }
    pub(crate) fn read_tool_output(
        &self,
        tool: &ToolCallId,
        offset: u64,
    ) -> Result<synchord_protocol::ToolOutputPage, String> {
        self.event_journal
            .tool_outputs()
            .ok_or("This temporary conversation keeps no whole tool outputs")?
            .read(tool, offset)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn launch(
        desktop: RpcClient,
        workspace_path: AgentPath,
        requested_model: Option<String>,
        requested_effort: Option<String>,
        requested_permission: Option<String>,
        identity: SessionIdentity,
        event_journal: EventJournal,
        desktop_tools: crate::desktop_tools::DesktopTools,
        team: Option<crate::team::LeadLaunch>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let permission =
            initial_permission(requested_permission, identity.restored_snapshot.as_ref())?;
        for (attempt, retry_delay) in CODEX_STATE_RETRY_DELAYS
            .iter()
            .map(Some)
            .chain(std::iter::once(None))
            .enumerate()
        {
            match Self::launch_once(
                desktop.clone(),
                workspace_path.clone(),
                requested_model.clone(),
                requested_effort.clone(),
                permission.clone(),
                identity.clone(),
                event_journal.clone(),
                desktop_tools,
                team.clone(),
            )
            .await
            {
                Ok(session) => return Ok(session),
                Err(error)
                    if error
                        .downcast_ref::<CodexStateTemporarilyUnavailable>()
                        .is_some()
                        && retry_delay.is_some() =>
                {
                    let retry_delay = retry_delay.expect("guarded by is_some");
                    eprintln!(
                        "Codex state initialization is temporarily unavailable; retrying launch {}/{} in {} ms",
                        attempt + 2,
                        CODEX_STATE_RETRY_DELAYS.len() + 1,
                        retry_delay.as_millis()
                    );
                    sleep(*retry_delay).await;
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!("the final Codex launch attempt always returns")
    }

    #[allow(clippy::too_many_arguments)]
    async fn launch_once(
        desktop: RpcClient,
        workspace_path: AgentPath,
        requested_model: Option<String>,
        requested_effort: Option<String>,
        permission: InitialPermission,
        identity: SessionIdentity,
        event_journal: EventJournal,
        desktop_tools: crate::desktop_tools::DesktopTools,
        team: Option<crate::team::LeadLaunch>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        // Every Codex conversation shares one app-server. A launch that
        // fails, or is cancelled, lets go of it as its hold is dropped.
        let hold = SharedHost::acquire(host_spec()).await?;
        Self::open_thread(
            hold,
            desktop,
            workspace_path,
            requested_model,
            requested_effort,
            permission,
            identity,
            event_journal,
            desktop_tools,
            team,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn open_thread(
        hold: Arc<Hold>,
        desktop: RpcClient,
        workspace_path: AgentPath,
        requested_model: Option<String>,
        requested_effort: Option<String>,
        permission: InitialPermission,
        identity: SessionIdentity,
        event_journal: EventJournal,
        desktop_tools: crate::desktop_tools::DesktopTools,
        team: Option<crate::team::LeadLaunch>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        // Codex keeps a thread's dynamic tools for life, so a new thread gets
        // the team tool only while delegation is on.
        let team_tool = team.as_ref().is_some_and(|team| team.enabled);
        let dynamic_tools = tool_catalog(desktop_tools, team_tool);
        let mut started_thread = false;
        let version = hold.host().version.clone();
        let rpc = hold.host().rpc.clone();

        let catalog = timeout(
            Duration::from_secs(20),
            rpc.call("model/list", json!({"includeHidden": false})),
        )
        .await
        .map_err(|_| "Codex model/list timed out")??;
        let models = parse_models(&catalog);
        if models.is_empty() {
            return Err("Codex model/list returned no visible models".into());
        }
        let model = requested_model.unwrap_or_else(|| {
            crate::model_catalog::codex_default(&catalog)
                .expect("checked non-empty")
                .to_owned()
        });
        let selected_model = models
            .iter()
            .find(|candidate| candidate.id == model)
            .ok_or_else(|| format!("unknown Codex model: {model}"))?;
        let effort = requested_effort
            .clone()
            .unwrap_or_else(|| selected_model.default_effort.clone());
        if !selected_model
            .efforts
            .iter()
            .any(|candidate| candidate.value == effort)
        {
            return Err(format!("unsupported Codex effort {effort} for {model}").into());
        }

        let directories =
            crate::session_directories::read_record(event_journal.root(), &identity.session_id);
        let roots = workspace_roots(&workspace_path, directories.as_deref().unwrap_or_default());
        let directory_changed =
            crate::conversation_directory::was_changed(event_journal.root(), &identity.session_id);
        let run_reader = crate::runs::readonly::journal(&event_journal);
        let launch_options_id = identity
            .attached_to
            .as_ref()
            .map_or(&identity.session_id, |parent| &parent.session_id);
        let launch_options = crate::session_tool_restrictions::read_launch_options(
            event_journal.root(),
            launch_options_id,
            AgentKind::Codex,
        )?;
        let web_search_mode = if run_reader {
            Some(synchord_protocol::CodexWebSearchMode::Disabled)
        } else {
            launch_options.tool_restrictions.web_search_mode
        };
        let launch_config = if run_reader {
            Some(crate::runs::readonly::codex_config(&rpc, workspace_path.as_str()).await?)
        } else {
            let mut config = Map::new();
            crate::session_tool_restrictions::codex_search(&mut config, web_search_mode);
            (!config.is_empty()).then_some(Value::Object(config))
        };
        if web_search_mode == Some(synchord_protocol::CodexWebSearchMode::Cached)
            && permission.mode == CODEX_DEFAULT_PERMISSION
        {
            return Err(crate::session_tool_restrictions::CODEX_CACHED_SANDBOX_REQUIRED.into());
        }
        if identity
            .attached_to
            .as_ref()
            .is_some_and(|p| !p.native_history)
        {
            return Err(
                "This side has a saved local transcript only; native continuation is not provided."
                    .into(),
            );
        }
        let developer_instructions = if identity.attached_to.is_some() {
            Some(instructions::for_side(
                launch_options.append_system_prompt.as_deref(),
                &side::SIDE_INSTRUCTIONS.replace("temporary", "saved"),
            ))
        } else {
            launch_options.append_system_prompt.map(Arc::from)
        };
        let start_payload = || {
            let mut payload = json!({
                "model": model,
                "cwd": workspace_path.as_str(),
                "runtimeWorkspaceRoots": roots,
                "approvalPolicy": if run_reader { "never" } else { "on-request" },
                "sandbox": if run_reader { "read-only" } else { "workspace-write" },
                "config": launch_config,
                "ephemeral": false,
                "dynamicTools": dynamic_tools,
            });
            instructions::set(&mut payload, developer_instructions.as_deref());
            payload
        };
        let created = if let Some(native_thread_id) = identity.native_session_id.as_deref() {
            // Without the thread's turns: this conversation's record is
            // Synchord's own, and nothing here read them. Codex says so
            // itself otherwise ("Full-history hydration is deprecated for
            // paginated threads"; measured on 0.160.0), which the user saw
            // as a reopened conversation's first line.
            // With the conversation's own posture said again: a new process
            // gives a resumed thread the configured sandbox, not the one its
            // turns ran in, and what Codex does of itself before the next
            // turn (a goal it continues) would run under that.
            let posture = permission
                .own
                .then(|| codex_permission(&permission.mode))
                .flatten();
            let resume = |key: &str| {
                let mut payload = json!({ key: native_thread_id, "excludeTurns": true });
                if directory_changed
                    || crate::relocation::was_moved(event_journal.root(), &identity.session_id)
                {
                    payload["cwd"] = json!(workspace_path.as_str());
                }
                if directory_changed || directories.is_some() {
                    payload["runtimeWorkspaceRoots"] = json!(roots);
                }
                if let Some(posture) = posture {
                    payload["approvalPolicy"] = json!(posture.approval_policy);
                    payload["approvalsReviewer"] = json!(posture.approvals_reviewer);
                    payload["sandbox"] = json!(if run_reader {
                        "read-only"
                    } else if posture.full_access {
                        "danger-full-access"
                    } else {
                        "workspace-write"
                    });
                }
                if let Some(config) = &launch_config {
                    payload["config"] = config.clone();
                }
                instructions::set(&mut payload, developer_instructions.as_deref());
                if identity.attached_to.is_some() {
                    payload["config"]["features.multi_agent"] = json!(false);
                }
                if run_reader {
                    payload["approvalPolicy"] = json!("never");
                    payload["sandbox"] = json!("read-only");
                }
                payload
            };
            let resume_payloads = [resume("threadId"), resume("id")];
            let mut resumed = None;
            for payload in resume_payloads {
                match timeout(Duration::from_secs(30), rpc.call("thread/resume", payload)).await {
                    Ok(Ok(value))
                        if value
                            .pointer("/thread/id")
                            .and_then(Value::as_str)
                            .is_some()
                            || value.get("id").and_then(Value::as_str).is_some() =>
                    {
                        resumed = Some(value);
                        break;
                    }
                    Ok(Err(error)) => {
                        eprintln!("Codex thread/resume rejected: {error}");
                    }
                    Err(error) => {
                        eprintln!("Codex thread/resume timed out: {error}");
                    }
                    Ok(Ok(_)) => {
                        eprintln!("Codex thread/resume omitted thread id");
                    }
                }
            }
            if let Some(resumed) = resumed {
                resumed
            } else if !identity.allow_replacement || identity.attached_to.is_some() {
                // Every rejected resume payload was logged to stderr and
                // then a brand-new thread was started under the same Synchord
                // history. Ask before discarding the Agent's context.
                return Err(replacement_offer(
                    "Codex",
                    native_thread_id,
                    // Accurate for both shapes of failure in the loop above:
                    // a rejection and a timeout both leave `resumed` unset.
                    "native thread/resume did not return a thread",
                ));
            } else {
                crate::codex_project_trust::check_replacement(&rpc, &workspace_path).await?;
                started_thread = true;
                timeout(
                    Duration::from_secs(30),
                    rpc.call("thread/start", start_payload()),
                )
                .await
                .map_err(|_| "Codex thread/start timed out")??
            }
        } else {
            started_thread = true;
            timeout(
                Duration::from_secs(30),
                rpc.call("thread/start", start_payload()),
            )
            .await
            .map_err(|_| "Codex thread/start timed out")??
        };
        let native_thread_id: Arc<str> = created
            .pointer("/thread/id")
            .and_then(Value::as_str)
            .or_else(|| created.get("id").and_then(Value::as_str))
            .ok_or("Codex thread start/resume omitted thread id")?
            .to_owned()
            .into();
        // Let go of the thread again if this launch fails from here on: the
        // shared process no longer ends with it.
        if identity.attached_to.is_some() && hold.host().holds_thread(&native_thread_id) {
            return Err("The saved Codex side is already owned by another conversation; it was not closed or changed.".into());
        }
        let opened_thread = OpenedThread {
            rpc: rpc.clone(),
            thread: Some(native_thread_id.to_string()),
        };
        if identity
            .native_session_id
            .as_deref()
            .is_some_and(|expected| expected != native_thread_id.as_ref())
            && !identity.allow_replacement
        {
            return Err(
                "Codex resumed a different native thread; the original identity was preserved"
                    .into(),
            );
        }
        if let Some(parent) = &identity.attached_to
            && (identity.native_session_id.as_deref() != Some(native_thread_id.as_ref())
                || created
                    .pointer("/thread/attachedToThreadId")
                    .and_then(Value::as_str)
                    != Some(parent.native_session_id.as_str())
                || created
                    .pointer("/thread/ephemeral")
                    .and_then(Value::as_bool)
                    != Some(false))
        {
            return Err("Codex did not resume the exact saved side and its original parent; its saved identity was preserved.".into());
        }
        let native_permission = if identity.native_session_id.as_deref()
            == Some(native_thread_id.as_ref())
        {
            if created
                .pointer("/thread/status/type")
                .and_then(Value::as_str)
                == Some("active")
            {
                return Err("The native Codex conversation is active in another client; finish it there before reopening".into());
            }
            if permission.own {
                None
            } else {
                Some(Arc::new(NativePermission::from_resume(&created)?))
            }
        } else {
            None
        };
        let permission = if let Some(native) = &native_permission {
            native.mode_id.to_owned()
        } else {
            permission.mode
        };
        let saved = identity.restored_snapshot.as_ref();
        let recover_model = crate::turn_model::recover_on_open(saved);
        let model = if recover_model {
            saved_setting(saved, "model")
                .ok_or("Codex has no saved conversation model to restore.")?
        } else {
            created
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or(&model)
                .to_owned()
        };
        let effort = requested_effort
            .or_else(|| {
                recover_model
                    .then(|| saved_setting(saved, "reasoning_effort"))
                    .flatten()
            })
            .or_else(|| {
                created
                    .get("reasoningEffort")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or(effort);
        // Plan mode and speed are Synchord's to keep: each turn states
        // them, and a reopened conversation shows what it showed.
        let mode = saved_setting(saved, "mode")
            .filter(|mode| mode == "plan")
            .unwrap_or_else(|| "default".to_owned());
        let speed = saved_setting(saved, speed::OPTION_ID)
            .as_deref()
            .and_then(Speed::from_value)
            .and_then(|speed| {
                models
                    .iter()
                    .find(|candidate| candidate.id == model)
                    .map(|candidate| candidate.speeds.available_speed(speed))
            })
            .unwrap_or_default();
        let mut config_options =
            codex_config_options(&models, &model, &effort, &mode, &permission, speed)?;
        if recover_model {
            collaboration_mode::apply(&rpc, &native_thread_id, &mode, &model, &effort)
                .await
                .map_err(|error| {
                    format!("Codex could not restore the conversation model to {model}: {error}")
                })?;
        }
        if let Some(native) = &native_permission {
            native.decorate(&mut config_options);
        }
        // `turn/steer` is part of the app-server's own method table, and image
        // input is a per-model modality the catalog reports.
        let capabilities = crate::session::SessionCapabilities {
            accepts_image_prompts: models
                .iter()
                .any(|model| model.supports_images == Some(true)),
            image_input_supported: model_image_input_support(&models, &model),
            file_input_media_types: &[],
            accepts_turn_steering: true,
            // `thread/revert` (`revert`).
            rewinds_conversation: true,
            rewinds_files_with_conversation: false,
        };
        let attached = identity.attached_to.is_some();
        let capabilities = if attached {
            crate::session::SessionCapabilities {
                accepts_image_prompts: false,
                image_input_supported: None,
                file_input_media_types: &[],
                accepts_turn_steering: false,
                rewinds_conversation: false,
                rewinds_files_with_conversation: false,
            }
        } else {
            capabilities
        };
        let team_thread = (started_thread && team_tool).then(|| native_thread_id.clone());
        // Its traffic, and its subagents', from the shared process; what came
        // before this comes first.
        let inbox = hold.claim(
            &native_thread_id,
            (
                "thread/unsubscribe",
                json!({"threadId": native_thread_id.as_ref()}),
            ),
        )?;
        opened_thread.keep();
        hold.launched();
        let mut snapshot = crate::session::initial_session_snapshot(
            &identity,
            workspace_path,
            config_options,
            if attached {
                Vec::new()
            } else {
                codex_commands()
            },
            capabilities,
        );
        // The old side's close is recorded. Only after the exact native
        // identity/attachment was resumed and claimed is its new handle ready.
        if attached {
            snapshot.runtime = synchord_protocol::SessionRuntimeState::Ready;
        }
        let session = Self {
            rpc,
            native_thread_id,
            fresh_native_thread: started_thread,
            web_search_mode,
            developer_instructions,
            agent: AgentImplementation {
                id: AgentKind::Codex,
                name: "Codex".to_owned(),
                version,
                protocol_version: 2,
            },
            snapshot: Arc::new(Mutex::new(snapshot)),
            event_delivery: Arc::new(Mutex::new(())),
            current_turn: Arc::new(Mutex::new(None)),
            turn_model: Arc::default(),
            cancel_requested: Arc::new(Mutex::new(None)),
            active_tools: Arc::new(Mutex::new(ActiveTools::new(event_journal.tool_outputs()))),
            background_tasks: Arc::new(background_tasks::BackgroundTasks::default()),
            hold,
            closing: Arc::new(AtomicBool::new(false)),
            released: Arc::new(AtomicBool::new(false)),
            stopped: Arc::new(tokio::sync::Notify::new()),
            pending_permissions: Arc::new(Mutex::new(HashMap::new())),
            desktop_tools,
            pending_tool_calls: Arc::new(Mutex::new(HashMap::new())),
            desktop_calls: Arc::new(Mutex::new(HashMap::new())),
            desktop_tool_owners: Default::default(),
            desktop_grants: crate::desktop_tools::DesktopGrants::default(),
            team_thread,
            team: team.map(|team| team.port),
            desktop,
            inputs: crate::user_input::Inputs::default(),
            models: Arc::new(models),
            model: Arc::new(Mutex::new(model)),
            effort: Arc::new(Mutex::new(effort)),
            mode: Arc::new(Mutex::new(mode)),
            permission: Arc::new(Mutex::new(permission)),
            native_permission,
            directories: Arc::new(Mutex::new(directories)),
            speed: Arc::new(Mutex::new(speed)),
            latest_usage: Arc::new(Mutex::new(None)),
            attributed_usage: Arc::new(Mutex::new(None)),
            subagent_replies: Arc::new(Mutex::new(HashMap::new())),
            subagent_models: Arc::new(Mutex::new(subagents::Models::default())),
            auto_review_denials: Arc::default(),
            imports: Arc::default(),
            proposed_plan: Arc::default(),
            notices: Arc::default(),
            event_journal: if let Some(parent) = identity.attached_to.clone() {
                side::Events::Attached {
                    journal: event_journal,
                    parent,
                }
            } else {
                side::Events::Durable(event_journal)
            },
            side: Arc::new(Mutex::new(None)),
        };
        session
            .background_tasks
            .restore(session.snapshot.lock().await.tasks.clone())
            .await;
        // Before the inbox runs: resuming a thread whose goal is active makes
        // Codex begin its next step at once, and that turn is labelled with
        // the goal. A build without goals leaves the snapshot as it was.
        match timeout(
            Duration::from_secs(10),
            session.rpc.call(
                "thread/goal/get",
                json!({"threadId": session.native_thread_id.as_ref()}),
            ),
        )
        .await
        {
            Ok(Ok(value)) => {
                session
                    .goal_reported(value.get("goal").and_then(codex_goal))
                    .await;
            }
            Ok(Err(error)) => eprintln!("Codex thread/goal/get failed: {error}"),
            Err(_) => eprintln!("Codex thread/goal/get timed out"),
        }
        tokio::spawn(run_inbox(session.clone(), inbox));
        tokio::spawn(monitor_host(session.clone()));
        tokio::spawn(background_tasks::observe(session.clone()));
        Ok(session)
    }

    pub async fn id(&self) -> SessionId {
        self.snapshot.lock().await.session_id.clone()
    }

    pub fn agent(&self) -> AgentImplementation {
        self.agent.clone()
    }

    pub fn native_session_id(&self) -> &str {
        &self.native_thread_id
    }

    /// The thread this process started with the team tool, if it did.
    pub(crate) fn team_tool_thread(&self) -> Option<String> {
        self.team_thread.as_deref().map(str::to_owned)
    }

    pub(crate) async fn skills(&self) -> Result<Vec<crate::skills::ResolvedSkill>, String> {
        let snapshot = self.snapshot().await;
        let value = crate::agent_extensions::probe::rpc_call(
            &self.rpc,
            "skills/list",
            json!({"cwds":[snapshot.workspace_path.as_str()], "forceReload":true}),
        )
        .await?;
        crate::skills::codex(
            &snapshot.session_id,
            snapshot.workspace_path.as_str(),
            &value,
        )
    }

    pub(crate) async fn extension_request(
        &self,
        method: &str,
        params: Value,
        limit: std::time::Duration,
    ) -> Result<Value, String> {
        crate::agent_extensions::probe::rpc_call_within(&self.rpc, method, params, limit).await
    }

    pub async fn snapshot(&self) -> SessionSnapshot {
        self.snapshot.lock().await.clone()
    }

    pub async fn start_turn(&self, turn: crate::attachments::NativeTurn) -> Result<TurnId, String> {
        self.turn_model.check()?;
        if self.saved_side_parent().is_some() {
            if turn.model_for_turn.is_some() {
                return Err("A side conversation does not take a one-turn model.".into());
            }
            if self.closing.load(Ordering::Relaxed) || !self.hold.host().running() {
                return Err("Reopen this saved side before sending a question.".into());
            }
            side::validate_prompt(&turn.display_prompt)?;
            if turn.skill.is_some()
                || !turn.attachments.is_empty()
                || !turn.images.is_empty()
                || !turn.files.is_empty()
            {
                return Err("Saved side conversations accept text questions only.".into());
            }
        }
        let crate::attachments::NativeTurn {
            display_prompt,
            skill,
            prompt,
            attachments,
            images,
            origin,
            allow_commands,
            model_for_turn,
            team_context,
            // Codex reads no file (`file_input`): the session sent an Office
            // file's text instead and refused a PDF before this.
            files: _,
        } = turn;
        let allow_commands = allow_commands && skill.is_none();
        let command = if allow_commands {
            slash_command_name(&prompt)
        } else {
            None
        };
        // Codex begins a goal's next step the moment one ends, so a message
        // sent then finds that turn running. It joins it, as Codex's own
        // turn/start does; a command is a turn of its own and waits.
        let running = self.current_turn.lock().await.clone();
        if let Some(active) = running.filter(|active| active.agent_begun) {
            if model_for_turn.is_some() {
                return Err("A one-turn model cannot be applied to a running turn.".into());
            }
            let commands = self.snapshot.lock().await.commands.clone();
            if let Some(name) = command.filter(|name| {
                commands.iter().any(|command| {
                    command.name.eq_ignore_ascii_case(name)
                        || command
                            .aliases
                            .iter()
                            .any(|alias| alias.eq_ignore_ascii_case(name))
                })
            }) {
                return Err(format!(
                    "Codex is working toward its goal on its own. /{name} runs as a turn of its own: queue it, or pause the goal."
                ));
            }
            if !images.is_empty() {
                let model = self.model.lock().await;
                if !self
                    .models
                    .iter()
                    .any(|m| m.id == *model && m.supports_images == Some(true))
                {
                    return Err(format!("{model} does not accept image input"));
                }
            }
            let native_id = active
                .native_id
                .clone()
                .ok_or("Codex has not identified the turn it began")?;
            self.steer_with_plan_boundary(json!({
                "threadId": self.native_thread_id.as_ref(),
                "expectedTurnId": native_id,
                "input": codex_skill_input(&prompt, &images, skill.as_ref())
            }))
            .await?;
            self.emit(
                Some(active.synchord_id.clone()),
                SessionEventKind::TurnSteered {
                    attachments,
                    prompt: display_prompt,
                    skill: skill.as_ref().map(|s| s.invocation()),
                    mentions: Vec::new(),
                },
            )
            .await;
            return Ok(active.synchord_id);
        }
        if allow_commands && let Some(shell) = crate::session::user_shell_command(&prompt) {
            if !images.is_empty() || !attachments.is_empty() {
                return Err("A shell command takes no attachments.".to_owned());
            }
            let shell = shell.to_owned();
            return self.start_shell_turn(display_prompt, shell).await;
        }
        if matches!(command, Some("usage" | "context")) {
            return self
                .start_usage_turn(command == Some("context"), prompt)
                .await;
        }
        if command == Some("status") {
            return self.start_status_turn(prompt).await;
        }
        if matches!(command, Some("feedback")) {
            let words = command_argument(&prompt).to_owned();
            return self.start_feedback_turn(prompt, words).await;
        }
        if let Some(terminals @ ("ps" | "stop")) = command {
            if !command_argument(&prompt).is_empty() {
                return Err(format!("/{terminals} takes no argument."));
            }
            let stop = terminals == "stop";
            return self.start_terminals_turn(prompt, stop).await;
        }
        if command == Some("compact") {
            return self.start_compact_turn(prompt).await;
        }
        if command == Some("skills") {
            return self.start_skills_turn(prompt).await;
        }
        if command == Some("hooks") {
            if !command_argument(&prompt).is_empty() {
                return Err("/hooks takes no argument: it lists this workspace's Codex hooks. Trust or untrust them in Codex itself.".to_owned());
            }
            return self.start_hooks_turn(prompt).await;
        }
        if let Some(review @ ("review" | "review-branch" | "review-commit")) = command {
            let target = review_target(review, command_argument(&prompt))?;
            return self.start_review_turn(prompt.clone(), target).await;
        }

        let prompt = if allow_commands {
            codex_native_prompt(prompt)?
        } else {
            prompt
        };
        let standing_model = self.model.lock().await.clone();
        let model = model_for_turn.as_ref().unwrap_or(&standing_model);
        let selected = self.models.iter().find(|candidate| &candidate.id == model);
        if model_for_turn.is_some() && selected.is_none() {
            return Err(format!("Unknown Codex model: {model}"));
        }
        if !images.is_empty() && !selected.is_some_and(|model| model.supports_images == Some(true))
        {
            return Err(format!(
                "{model} does not accept image input. Choose a model that does, or reference an image inside the workspace."
            ));
        }
        let turn_id = self
            .begin_turn(
                display_prompt,
                attachments,
                skill.as_ref().map(|s| s.invocation()),
                origin,
            )
            .await?;
        let mut effort = self.effort.lock().await.clone();
        if let Some(override_model) = &model_for_turn {
            if override_model != &standing_model {
                if let Err(error) = self.turn_model.begin(override_model) {
                    self.finish_turn(&turn_id, TurnStatus::Failed, error.clone())
                        .await;
                    return Err(error);
                }
                if let Some(selected) = selected
                    && !selected.efforts.iter().any(|choice| choice.value == effort)
                {
                    effort.clone_from(&selected.default_effort);
                }
            }
            self.emit(
                Some(turn_id.clone()),
                crate::turn_model::selected(override_model.clone()),
            )
            .await;
        }
        let mode = self.mode.lock().await.clone();
        let permission = self.permission.lock().await.clone();
        let speed = *self.speed.lock().await;
        let mut params = Map::from_iter([
            ("threadId".to_owned(), json!(self.native_thread_id.as_ref())),
            (
                "input".to_owned(),
                codex_skill_input(&prompt, &images, skill.as_ref()),
            ),
            ("model".to_owned(), json!(model)),
            ("effort".to_owned(), json!(effort)),
            ("summary".to_owned(), json!("auto")),
            // Codex keeps this as the user message's `clientId` in the thread's
            // history, which is how a fork later finds this turn natively.
            ("clientUserMessageId".to_owned(), json!(turn_id.as_str())),
        ]);
        if let Some(native) = self
            .native_permission
            .as_ref()
            .filter(|native| native.mode_id == permission)
        {
            params.extend(native.policy.clone());
        } else {
            let permission =
                codex_permission(&permission).ok_or("Unknown Codex permission mode")?;
            for (key, value) in codex_turn_policy(permission) {
                params.insert(key.to_owned(), value);
            }
        }
        let directory_changed = matches!(&self.event_journal, side::Events::Durable(journal)
            if crate::conversation_directory::was_changed(journal.root(), journal.session_id()));
        let directories = self.directories.lock().await.clone();
        if directory_changed || directories.is_some() {
            let workspace = &self.snapshot.lock().await.workspace_path;
            let directories = directories.as_deref().unwrap_or_default();
            if directory_changed {
                params.insert("cwd".into(), json!(workspace.as_str()));
            }
            params.insert(
                "runtimeWorkspaceRoots".into(),
                json!(workspace_roots(workspace, directories)),
            );
            add_writable_roots(&mut params, directories);
        }
        if self.event_journal.is_run_reader() {
            params.insert("sandboxPolicy".into(), json!({"type":"readOnly"}));
            params.insert("approvalPolicy".into(), json!("never"));
            params.insert("approvalsReviewer".into(), json!("user"));
        }
        if let Some(tier) = selected
            .filter(|model| model.speeds.offered())
            .and_then(|model| {
                model
                    .speeds
                    .request_value(model.speeds.available_speed(speed))
            })
        {
            // For this turn only, and stated every turn, so a turn never
            // inherits a tier from an earlier one.
            params.insert("serviceTierForTurn".to_owned(), json!(tier));
        }
        // A lead's team instructions, as developer context Codex places
        // before the user's message; the transcript never shows them.
        if let Some(context) = team_context {
            params.insert(
                "additionalContext".to_owned(),
                json!({"synchord_team": {"kind": "application", "value": context}}),
            );
        }
        params.insert(
            "collaborationMode".to_owned(),
            collaboration_mode::collaboration_mode(&mode, model, &effort),
        );
        let response = self.rpc.call("turn/start", Value::Object(params)).await;
        match response {
            Ok(response) => {
                let Some(native_id) = response.pointer("/turn/id").and_then(Value::as_str) else {
                    let error = "Codex turn/start omitted turn.id".to_owned();
                    self.finish_turn(&turn_id, TurnStatus::Failed, error.clone())
                        .await;
                    return Err(error);
                };
                if let Some(active) = self.current_turn.lock().await.as_mut()
                    && active.synchord_id == turn_id
                {
                    active.native_id = Some(native_id.to_owned());
                }
                Ok(turn_id)
            }
            Err(error) => {
                self.finish_turn(
                    &turn_id,
                    TurnStatus::Failed,
                    format!("turn/start failed: {error}"),
                )
                .await;
                Err(error.to_string())
            }
        }
    }

    /// Branch this thread with `thread/fork`. A cut names its native turn by
    /// the user message's `clientId`, which is the Synchord turn id sent as
    /// `clientUserMessageId`. Turns Synchord answered itself have none, so the
    /// latest turn at or before the cut that Codex holds is used.
    pub(crate) async fn fork(&self, cut: crate::session::ForkCut<'_>) -> Result<String, String> {
        let current = self
            .current_turn
            .lock()
            .await
            .as_ref()
            .map(|turn| turn.synchord_id.clone());
        let snapshot = self.snapshot().await;
        if crate::session::turn_running(&snapshot, current.as_ref()) {
            return Err("Wait for the current Codex turn to finish before forking.".to_owned());
        }
        let prompt = self.saved_prompt(&snapshot.session_id)?;
        let mut params = json!({"threadId": self.native_thread_id.as_ref(), "excludeTurns": true});
        instructions::set(&mut params, prompt.as_deref());
        if let Some(mode) = self.web_search_mode {
            params["config"] = json!({"web_search":mode});
        }
        if let crate::session::ForkCut::Through { turns, .. } = cut {
            params["lastTurnId"] = json!(self.native_turn_through(turns).await?);
        }
        // Codex can announce the new thread before returning its ID (0.169.0).
        // Do not let the shared host infer that it is this thread's subagent.
        let _preparing = self.hold.host().prepare_thread();
        let response = self
            .rpc
            .call("thread/fork", params)
            .await
            .map_err(|error| format!("Codex could not fork this thread: {error}"))?;
        let forked = response
            .pointer("/thread/id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| "Codex did not report the forked thread.".to_owned())?;
        // The fork is its own conversation's, which resumes it when opened;
        // the shared process lets go of it until then.
        self.hold.host().root(&forked);
        let _ = timeout(
            Duration::from_secs(2),
            self.rpc
                .call("thread/unsubscribe", json!({"threadId": forked.as_str()})),
        )
        .await;
        Ok(forked)
    }

    async fn native_turn_through(
        &self,
        turns: &[crate::session::ForkTurn],
    ) -> Result<String, String> {
        let native = self.native_turns().await?;
        let recorded = self.recorded_items().await;
        // A turn Codex began itself carries no user message; its Synchord id
        // is Codex's turn id. A `!` command's is found by its command's item.
        turns
            .iter()
            .rev()
            .find_map(|turn| native.of(turn, &recorded))
            .ok_or_else(|| "Codex holds no turn Synchord sent at or before this point; turns sent before Synchord recorded them with Codex cannot be located. Fork the whole conversation instead.".to_owned())
    }

    pub async fn steer_turn(
        &self,
        turn_id: &TurnId,
        turn: crate::attachments::NativeTurn,
    ) -> Result<bool, String> {
        let crate::attachments::NativeTurn {
            display_prompt,
            prompt,
            skill,
            attachments,
            images,
            ..
        } = turn;
        let active = self.current_turn.lock().await.clone();
        let Some(active) = active.filter(|active| &active.synchord_id == turn_id) else {
            return Ok(false);
        };
        let Some(native_id) = active.native_id else {
            return Err("Codex turn has not accepted steering yet".to_owned());
        };
        if !images.is_empty() {
            let model = self.model.lock().await;
            if !self
                .models
                .iter()
                .any(|m| m.id == *model && m.supports_images == Some(true))
            {
                return Err(format!("{model} does not accept image input"));
            }
        }
        self.steer_with_plan_boundary(json!({
            "threadId": self.native_thread_id.as_ref(),
            "expectedTurnId": native_id,
            "input": codex_skill_input(&prompt, &images, skill.as_ref())
        }))
        .await?;
        // Same record as the ACP path: the injected prompt belongs to the turn
        // it was injected into, or the transcript shows a reply to nothing.
        self.emit(
            Some(turn_id.clone()),
            SessionEventKind::TurnSteered {
                attachments,
                prompt: display_prompt,
                skill: skill.as_ref().map(|s| s.invocation()),
                mentions: Vec::new(),
            },
        )
        .await;
        Ok(true)
    }

    pub async fn cancel_turn(&self, turn_id: &TurnId) -> Result<bool, String> {
        {
            let active = self.current_turn.lock().await;
            if !active.as_ref().is_some_and(|t| &t.synchord_id == turn_id) {
                return Ok(false);
            }
            *self.cancel_requested.lock().await = Some(turn_id.clone());
            crate::session::cancel_pending_permissions(&self.pending_tool_calls).await;
        }
        let result = timeout(cancel::STOP_DEADLINE, self.interrupt_starting_turn(turn_id))
            .await
            .unwrap_or_else(|_| {
                Err("Codex did not accept stopping this turn within 10 seconds; the same turn remains the target. Retry Stop or inspect the Agent diagnostics.".to_owned())
            });
        if result != Ok(true) {
            crate::session::clear_failed_cancel_request(&self.cancel_requested, turn_id).await;
        }
        result
    }

    pub async fn set_config_option(
        &self,
        config_id: String,
        value: SessionConfigValue,
    ) -> Result<Vec<SessionConfigOption>, Box<dyn std::error::Error + Send + Sync>> {
        if self.current_turn.lock().await.is_some() {
            return Err("session configuration cannot change while a turn is running".into());
        }
        let SessionConfigValue::String(value) = value else {
            return Err("Codex configuration values must be strings".into());
        };
        match config_id.as_str() {
            "model" => {
                let selected = self
                    .models
                    .iter()
                    .find(|candidate| candidate.id == value)
                    .ok_or_else(|| format!("unknown Codex model: {value}"))?;
                *self.model.lock().await = value;
                let mut effort = self.effort.lock().await;
                if !selected
                    .efforts
                    .iter()
                    .any(|candidate| candidate.value == *effort)
                {
                    *effort = selected.default_effort.clone();
                }
                let mut speed = self.speed.lock().await;
                *speed = selected.speeds.available_speed(*speed);
            }
            "reasoning_effort" => *self.effort.lock().await = value,
            "mode" => {
                let mut mode = self.mode.lock().await;
                self.apply_collaboration_mode(&value).await?;
                *mode = value;
            }
            "permission_mode" => {
                if !self
                    .native_permission
                    .as_ref()
                    .is_some_and(|native| native.mode_id == value)
                {
                    codex_permission(&value)
                        .ok_or_else(|| format!("unknown Codex permission mode: {value}"))?;
                }
                let mut permission = self.permission.lock().await;
                self.apply_permission(&value).await?;
                *permission = value;
            }
            speed::OPTION_ID => {
                let model = self.model.lock().await.clone();
                let speeds = self
                    .models
                    .iter()
                    .find(|candidate| candidate.id == model)
                    .map(|candidate| &candidate.speeds)
                    .filter(|speeds| speeds.offered())
                    .ok_or_else(|| format!("{model} does not offer fast mode"))?;
                let speed = Speed::from_value(&value).ok_or_else(|| {
                    format!("Unknown Codex speed {value}. Choose off, on, or ultrafast.")
                })?;
                if speeds.request_value(speed).is_none() {
                    return Err(match speed {
                        Speed::Ultrafast => format!("{model} does not offer Ultrafast."),
                        _ => format!("{model} does not offer fast mode"),
                    }
                    .into());
                }
                *self.speed.lock().await = speed;
            }
            _ => return Err(format!("unsupported Codex configuration: {config_id}").into()),
        }
        let model = self.model.lock().await.clone();
        let effort = self.effort.lock().await.clone();
        let mode = self.mode.lock().await.clone();
        let permission = self.permission.lock().await.clone();
        let speed = *self.speed.lock().await;
        let mut options =
            codex_config_options(&self.models, &model, &effort, &mode, &permission, speed)?;
        if let Some(native) = &self.native_permission {
            native.decorate(&mut options);
        }
        self.snapshot.lock().await.image_input_supported =
            model_image_input_support(&self.models, &model);
        self.emit(
            None,
            SessionEventKind::ConfigOptionsChanged {
                config_options: options.clone(),
            },
        )
        .await;
        if config_id == "mode" {
            self.dismiss_plan().await;
        }
        Ok(options)
    }

    /// Give Codex's thread the conversation's name, so Codex's own history
    /// shows what Synchord shows (`thread/name/set`, persisted by 0.155.1).
    pub async fn rename_native(&self, name: &str) -> Result<(), String> {
        self.rpc
            .call(
                "thread/name/set",
                json!({"threadId": self.native_thread_id.as_ref(), "name": name}),
            )
            .await
            .map(|_| ())
            .map_err(|error| format!("Codex did not rename its thread: {error}"))
    }

    pub async fn close(&self) {
        if self.released.swap(true, Ordering::SeqCst) {
            return;
        }
        self.inputs.cancel_all().await;
        self.closing.store(true, Ordering::Relaxed);
        if let Some(side) = self.side.lock().await.take() {
            Box::pin(side.close()).await;
        }
        self.stopped.notify_one();
        // The process outlives this conversation now, so what it started
        // stops here: its turns, its subagents' and its background terminals
        // ended with its own process before. Each call is bounded: a living
        // but unresponsive app-server must not hold agentd's global
        // session-lifecycle gate forever.
        if self.hold.host().running() {
            let family = self.hold.host().family(&self.native_thread_id);
            for (thread, turn) in &family {
                if let Some(turn) = turn {
                    let _ = timeout(
                        Duration::from_secs(2),
                        self.rpc.call(
                            "turn/interrupt",
                            json!({"threadId": thread, "turnId": turn}),
                        ),
                    )
                    .await;
                }
            }
            for (thread, _) in &family {
                let _ = timeout(
                    Duration::from_secs(2),
                    self.rpc.call(
                        "thread/backgroundTerminals/clean",
                        json!({"threadId": thread}),
                    ),
                )
                .await;
            }
        }
        self.background_tasks.close(self).await;
        crate::session::cancel_pending_permissions(&self.pending_tool_calls).await;
        crate::session::cancel_pending_permissions(&self.pending_permissions).await;
        let _ = timeout(
            Duration::from_secs(2),
            self.rpc.call(
                "thread/unsubscribe",
                json!({"threadId": self.native_thread_id.as_ref()}),
            ),
        )
        .await;
        // The last conversation on the process ends it.
        self.hold.release().await;
        if matches!(
            self.event_journal,
            side::Events::Temporary(_) | side::Events::Attached { .. }
        ) {
            self.emit(None, SessionEventKind::AgentExited { exit_code: None })
                .await;
        }
    }

    pub async fn stop_task(&self, task_id: &str) -> Result<bool, String> {
        background_tasks::stop(self, task_id).await
    }

    /// Claims the turn slot and announces it. Test-and-set under one lock
    /// acquisition: four of the six adapters already did this, and the two that
    /// checked at the top of `start_turn` and set here were relying on
    /// `main.rs` holding `session_lifecycle` across `start_turn` to close the
    /// window between them.
    async fn begin_turn(
        &self,
        prompt: String,
        attachments: Vec<synchord_protocol::AttachmentSummary>,
        skill: Option<synchord_protocol::SkillInvocation>,
        origin: Option<synchord_protocol::TurnOrigin>,
    ) -> Result<TurnId, String> {
        let turn_id = TurnId::new();
        {
            let mut current = self.current_turn.lock().await;
            if current.is_some() {
                return Err("a turn is already running in this session".to_owned());
            }
            *current = Some(ActiveTurn {
                synchord_id: turn_id.clone(),
                native_id: None,
                agent_begun: false,
                review: false,
            });
        }
        self.emit(
            Some(turn_id.clone()),
            SessionEventKind::TurnStarted {
                prompt,
                attachments,
                skill,
                origin,
                mentions: Vec::new(),
            },
        )
        .await;
        Ok(turn_id)
    }

    /// Codex announced a turn. One Synchord asked for takes the native id; one
    /// Codex began itself -- the next step toward an active goal, which
    /// follows every turn's end -- becomes a turn of its own, under Codex's
    /// id so a fork can find it, marked with why it began.
    async fn turn_started(&self, native_id: &str) {
        let begun = {
            let mut current = self.current_turn.lock().await;
            match current.as_mut() {
                // The inbox can receive items before turn/start's response
                // future resumes. Bind the announced native ID before
                // accepting its diff. A turn Codex began at the same moment
                // takes the request in, as Codex's own turn/start does.
                Some(active) => {
                    if active.native_id.is_none() {
                        active.native_id = Some(native_id.to_owned());
                    }
                    None
                }
                None => {
                    let Ok(turn_id) = TurnId::parse(native_id) else {
                        return;
                    };
                    *current = Some(ActiveTurn {
                        synchord_id: turn_id.clone(),
                        native_id: Some(native_id.to_owned()),
                        agent_begun: true,
                        review: false,
                    });
                    Some(turn_id)
                }
            }
        };
        let Some(turn_id) = begun else {
            return;
        };
        let origin = match self.snapshot.lock().await.goal.as_ref() {
            Some(goal) if goal.status == GoalStatus::Active => TurnOrigin::Goal {
                objective: Some(goal.objective.clone()),
            },
            _ => TurnOrigin::Agent,
        };
        self.emit(
            Some(turn_id),
            SessionEventKind::TurnStarted {
                prompt: String::new(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                skill: None,
                origin: Some(origin),
            },
        )
        .await;
    }

    /// Record the goal as Codex now reports it, once per change.
    async fn goal_reported(&self, goal: Option<SessionGoal>) {
        if self.snapshot.lock().await.goal == goal {
            return;
        }
        self.emit(None, SessionEventKind::GoalChanged { goal })
            .await;
    }

    /// `/goal`: Codex's thread goal, which Codex keeps working toward on its
    /// own, one turn after another, until the model reports it complete.
    pub(crate) async fn set_goal(
        &self,
        action: SessionGoalAction,
    ) -> Result<Option<SessionGoal>, String> {
        self.turn_model.check()?;
        if self.turn_model.pending() {
            return Err("Wait for the one-turn model to finish before changing the goal.".into());
        }
        let thread = json!(self.native_thread_id.as_ref());
        let current = self
            .rpc
            .call("thread/goal/get", json!({"threadId": thread}))
            .await
            .map_err(|error| format!("Codex could not read this thread's goal: {error}"))?
            .get("goal")
            .and_then(codex_goal);
        let (method, mut params) = match action {
            SessionGoalAction::Set { objective } => {
                let objective = objective.trim();
                if objective.is_empty() {
                    return Err("Say what the goal is: /goal <objective>".to_owned());
                }
                if objective.chars().count() > CODEX_GOAL_OBJECTIVE_LIMIT {
                    return Err(format!(
                        "A Codex goal is at most {CODEX_GOAL_OBJECTIVE_LIMIT} characters."
                    ));
                }
                match &current {
                    Some(goal) if goal.status != GoalStatus::Complete => {
                        return Err(
                            "Codex already has a goal in progress. Clear it first with /goal clear."
                                .to_owned(),
                        );
                    }
                    // A new goal counts its own usage: setting an objective
                    // over a finished goal would keep the old one's tokens
                    // and leave it complete.
                    Some(_) => {
                        self.rpc
                            .call(
                                "thread/goal/clear",
                                json!({"threadId": thread, "origin": "automatic"}),
                            )
                            .await
                            .map_err(|error| {
                                format!("Codex could not clear the finished goal: {error}")
                            })?;
                    }
                    None => {}
                }
                (
                    "thread/goal/set",
                    json!({"threadId": thread, "objective": objective}),
                )
            }
            SessionGoalAction::Pause | SessionGoalAction::Resume => {
                let pause = matches!(action, SessionGoalAction::Pause);
                match &current {
                    None => return Err("Codex has no goal in this conversation.".to_owned()),
                    Some(goal) if goal.status == GoalStatus::Complete => {
                        return Err(
                            "The goal is complete. Set a new one with /goal <objective>."
                                .to_owned(),
                        );
                    }
                    Some(_) => {}
                }
                (
                    "thread/goal/set",
                    json!({"threadId": thread, "status": if pause { "paused" } else { "active" }}),
                )
            }
            SessionGoalAction::Clear => {
                if current.is_none() {
                    self.goal_reported(None).await;
                    return Ok(None);
                }
                ("thread/goal/clear", json!({"threadId": thread}))
            }
            // As Codex's terminal edits one: the new objective, the goal's
            // budget kept, and its state unless it had stopped for good.
            SessionGoalAction::Edit { objective } => {
                let objective = objective.trim();
                if objective.is_empty() {
                    return Err("Say what the goal is now: /goal edit <objective>".to_owned());
                }
                if objective.chars().count() > CODEX_GOAL_OBJECTIVE_LIMIT {
                    return Err(format!(
                        "A Codex goal is at most {CODEX_GOAL_OBJECTIVE_LIMIT} characters."
                    ));
                }
                let Some(goal) = &current else {
                    return Err("Codex has no goal in this conversation to change.".to_owned());
                };
                let status = match goal.status {
                    GoalStatus::Paused => "paused",
                    GoalStatus::Blocked => "blocked",
                    GoalStatus::UsageLimited => "usageLimited",
                    GoalStatus::Active | GoalStatus::BudgetLimited | GoalStatus::Complete => {
                        "active"
                    }
                };
                let mut params =
                    json!({"threadId": thread, "objective": objective, "status": status});
                if let Some(budget) = goal.token_budget {
                    params["tokenBudget"] = json!(budget);
                }
                ("thread/goal/set", params)
            }
        };
        // This entry point serves explicit session.setGoal actions. Native
        // automatic goal steps do not come through it. Missing provenance
        // supplies no user authorization on Codex 0.162.1.
        params["origin"] = json!("user");
        if method == "thread/goal/set" && params["status"] != "paused" {
            self.apply_current_settings().await?;
        }
        let response = self
            .rpc
            .call(method, params)
            .await
            .map_err(|error| format!("Codex refused the goal change: {error}"))?;
        let goal = response.get("goal").and_then(codex_goal);
        self.goal_reported(goal.clone()).await;
        Ok(goal)
    }

    /// `!command`: the workspace's shell, as Codex's terminal runs it
    /// (`thread/shellCommand`, 0.160.0, measured offline 2026-10-05). Codex
    /// begins a turn of its own for it, runs the command as a
    /// `commandExecution` item of source `userShell`, unsandboxed, and puts
    /// the command and its output into the conversation as the person's
    /// message (`<user_shell_command>`), so the model reads it next time. The
    /// turn begun here is the one Codex announces.
    async fn start_shell_turn(&self, prompt: String, command: String) -> Result<TurnId, String> {
        let turn_id = self.begin_turn(prompt, Vec::new(), None, None).await?;
        let started = timeout(
            Duration::from_secs(15),
            self.rpc.call(
                "thread/shellCommand",
                json!({"threadId": self.native_thread_id.as_ref(), "command": command}),
            ),
        )
        .await;
        let failure = match started {
            Ok(Ok(_)) => None,
            Ok(Err(error)) => Some(format!("Codex did not run the command: {error}")),
            Err(_) => Some("Codex did not take the command in time.".to_owned()),
        };
        if let Some(failure) = failure {
            self.finish_turn(&turn_id, TurnStatus::Failed, failure)
                .await;
        }
        Ok(turn_id)
    }

    async fn start_usage_turn(&self, context_only: bool, prompt: String) -> Result<TurnId, String> {
        let turn_id = self.begin_turn(prompt, Vec::new(), None, None).await?;
        let session = self.clone();
        let returned = turn_id.clone();
        tokio::spawn(async move {
            let output = if context_only {
                session.format_context().await
            } else {
                session.format_usage().await
            };
            match output {
                Ok(text) => {
                    session
                        .emit(
                            Some(turn_id.clone()),
                            SessionEventKind::CommandOutput { text },
                        )
                        .await;
                    session
                        .finish_turn(&turn_id, TurnStatus::Completed, "client_command".to_owned())
                        .await;
                }
                Err(error) => {
                    session
                        .finish_turn(&turn_id, TurnStatus::Failed, error)
                        .await;
                }
            }
        });
        Ok(returned)
    }

    /// `/ps` lists the thread's background terminals; `/stop` stops them all.
    async fn start_terminals_turn(&self, prompt: String, stop: bool) -> Result<TurnId, String> {
        let turn_id = self.begin_turn(prompt, Vec::new(), None, None).await?;
        let session = self.clone();
        let returned = turn_id.clone();
        tokio::spawn(async move {
            let done = if stop {
                background_tasks::stop_all(&session).await
            } else {
                background_tasks::listing(&session).await
            };
            match done {
                Ok(text) => {
                    session
                        .emit(
                            Some(turn_id.clone()),
                            SessionEventKind::CommandOutput { text },
                        )
                        .await;
                    session
                        .finish_turn(&turn_id, TurnStatus::Completed, "client_command".to_owned())
                        .await;
                }
                Err(error) => {
                    session
                        .finish_turn(&turn_id, TurnStatus::Failed, error)
                        .await
                }
            }
        });
        Ok(returned)
    }

    /// `/status`: who Codex is signed in as and how this session is set up.
    async fn start_status_turn(&self, prompt: String) -> Result<TurnId, String> {
        let turn_id = self.begin_turn(prompt, Vec::new(), None, None).await?;
        let session = self.clone();
        let returned = turn_id.clone();
        tokio::spawn(async move {
            let text = session.format_status().await;
            session
                .emit(
                    Some(turn_id.clone()),
                    SessionEventKind::CommandOutput { text },
                )
                .await;
            session
                .finish_turn(&turn_id, TurnStatus::Completed, "client_command".to_owned())
                .await;
        });
        Ok(returned)
    }

    async fn format_status(&self) -> String {
        let account = match self.rpc.call("account/read", json!({})).await {
            Ok(response) => format_account(&response),
            Err(error) => format!("unavailable ({error})"),
        };
        let model = self.model.lock().await.clone();
        let has_speed_option = self
            .models
            .iter()
            .any(|candidate| candidate.id == model && candidate.speeds.offered());
        let permission = self.permission.lock().await.clone();
        let permission =
            codex_permission(&permission).map_or(permission.clone(), |known| known.name.to_owned());
        let fast = if has_speed_option {
            self.speed.lock().await.value()
        } else {
            "not offered for this model"
        };
        let context = self.latest_usage.lock().await.as_ref().and_then(|usage| {
            let used = usage
                .pointer("/tokenUsage/total/totalTokens")
                .and_then(Value::as_u64)?;
            let window = usage
                .pointer("/tokenUsage/modelContextWindow")
                .and_then(Value::as_u64)?;
            Some(format!(
                "{} of {} tokens",
                format_number(used),
                format_number(window)
            ))
        });
        format!(
            "### Codex status\n\n| Item | Value |\n| --- | --- |\n| Account | {account} |\n| Transport | Codex app-server {} |\n| Model | {model} |\n| Reasoning effort | {} |\n| Mode | {} |\n| Permissions | {permission} |\n| Fast mode | {fast} |\n| Context | {} |",
            self.agent.version,
            self.effort.lock().await,
            self.mode.lock().await,
            context.as_deref().unwrap_or("not reported yet")
        )
    }

    /// `/review`, `/review-branch` and `/review-commit`: Codex's own reviewer,
    /// inline on this thread, so its findings land in this conversation.
    async fn start_review_turn(&self, prompt: String, target: Value) -> Result<TurnId, String> {
        self.apply_current_settings().await?;
        let turn_id = self.begin_turn(prompt, Vec::new(), None, None).await?;
        if let Some(active) = self.current_turn.lock().await.as_mut() {
            active.review = true;
        }
        let response = self
            .rpc
            .call(
                "review/start",
                json!({
                    "threadId": self.native_thread_id.as_ref(),
                    "target": target,
                    "delivery": "inline"
                }),
            )
            .await;
        match response {
            Ok(response) => {
                if let Some(native_id) = response.pointer("/turn/id").and_then(Value::as_str)
                    && let Some(active) = self.current_turn.lock().await.as_mut()
                    && active.synchord_id == turn_id
                {
                    active.native_id = Some(native_id.to_owned());
                }
                Ok(turn_id)
            }
            Err(error) => {
                self.finish_turn(
                    &turn_id,
                    TurnStatus::Failed,
                    format!("review/start failed: {error}"),
                )
                .await;
                Err(error.to_string())
            }
        }
    }

    async fn start_compact_turn(&self, _prompt: String) -> Result<TurnId, String> {
        self.compact_context()
            .await?
            .turn_id
            .ok_or_else(|| "Codex compaction omitted its operation turn".into())
    }

    async fn start_skills_turn(&self, prompt: String) -> Result<TurnId, String> {
        let turn_id = self.begin_turn(prompt, Vec::new(), None, None).await?;
        let session = self.clone();
        let returned = turn_id.clone();
        tokio::spawn(async move {
            let workspace = session.snapshot.lock().await.workspace_path.clone();
            match session
                .rpc
                .call(
                    "skills/list",
                    json!({"cwds": [workspace.as_str()], "forceReload": false}),
                )
                .await
            {
                Ok(value) => {
                    let skills = value
                        .pointer("/data/0/skills")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let rows = skills
                        .iter()
                        .take(64)
                        .filter_map(|skill| {
                            let name = skill
                                .get("name")?
                                .as_str()?
                                .chars()
                                .take(80)
                                .collect::<String>();
                            let scope = skill
                                .get("scope")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown");
                            let enabled = skill
                                .get("enabled")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            Some(format!(
                                "- **{name}** · {scope} · {}",
                                if enabled { "enabled" } else { "disabled" }
                            ))
                        })
                        .collect::<Vec<_>>();
                    let text = if rows.is_empty() {
                        "### Codex skills\n\nNo skills were reported for this workspace.".to_owned()
                    } else {
                        format!("### Codex skills\n\n{}", rows.join("\n"))
                    };
                    session
                        .emit(
                            Some(turn_id.clone()),
                            SessionEventKind::CommandOutput { text },
                        )
                        .await;
                    session
                        .finish_turn(&turn_id, TurnStatus::Completed, "client_command".to_owned())
                        .await;
                }
                Err(error) => {
                    session
                        .finish_turn(&turn_id, TurnStatus::Failed, error.to_string())
                        .await
                }
            }
        });
        Ok(returned)
    }

    /// `hooks/list` for the workspace, answered without a model turn.
    async fn start_hooks_turn(&self, prompt: String) -> Result<TurnId, String> {
        let turn_id = self.begin_turn(prompt, Vec::new(), None, None).await?;
        let session = self.clone();
        let returned = turn_id.clone();
        tokio::spawn(async move {
            let workspace = session.snapshot.lock().await.workspace_path.clone();
            match session
                .rpc
                .call("hooks/list", json!({"cwds": [workspace.as_str()]}))
                .await
            {
                Ok(value) => {
                    session
                        .emit(
                            Some(turn_id.clone()),
                            SessionEventKind::CommandOutput {
                                text: format_codex_hooks(&value),
                            },
                        )
                        .await;
                    session
                        .finish_turn(&turn_id, TurnStatus::Completed, "client_command".to_owned())
                        .await;
                }
                Err(error) => {
                    session
                        .finish_turn(&turn_id, TurnStatus::Failed, error.to_string())
                        .await
                }
            }
        });
        Ok(returned)
    }

    /// Its app-server, for reading the extensions this conversation sees.
    pub(crate) fn extension_rpc(&self) -> &RpcClient {
        &self.rpc
    }

    async fn format_context(&self) -> Result<String, String> {
        let usage = self.latest_usage.lock().await.clone();
        let Some(usage) = usage else {
            return Ok("### Context usage\n\nNo completed Codex model call has reported context usage yet.".to_owned());
        };
        let total = usage.pointer("/tokenUsage/total").unwrap_or(&Value::Null);
        let window = usage
            .pointer("/tokenUsage/modelContextWindow")
            .and_then(Value::as_u64);
        Ok(format!(
            "### Context usage\n\n| Metric | Tokens |\n| --- | ---: |\n| Total | {} |\n| Input | {} |\n| Cached input | {} |\n| Output | {} |\n| Reasoning output | {} |\n| Model context window | {} |",
            count(total, "totalTokens"),
            count(total, "inputTokens"),
            count(total, "cachedInputTokens"),
            count(total, "outputTokens"),
            count(total, "reasoningOutputTokens"),
            window
                .map(format_number)
                .unwrap_or_else(|| "unavailable".to_owned())
        ))
    }

    async fn format_usage(&self) -> Result<String, String> {
        let (limits, account) = tokio::join!(
            self.rpc.call("account/rateLimits/read", json!({})),
            // Passing a threadId changes this endpoint to thread-only usage and
            // leaves the account totals null until that thread has persisted.
            self.rpc.call("account/usage/read", json!({}))
        );
        let limits = limits.map_err(|error| error.to_string())?;
        let account = account.map_err(|error| error.to_string())?;
        let credits = limits
            .pointer("/rateLimits/credits")
            .unwrap_or(&Value::Null);
        let summary = account.get("summary").unwrap_or(&Value::Null);
        // Both of Codex's windows, each under its own length: the first
        // alone left the week out of the answer.
        let mut windows = String::new();
        for key in ["primary", "secondary"] {
            let Some(window) = limits
                .pointer(&format!("/rateLimits/{key}"))
                .filter(|window| window.is_object())
            else {
                continue;
            };
            let length = window
                .get("windowDurationMins")
                .and_then(Value::as_u64)
                .map(format_duration)
                .unwrap_or_else(|| key.to_owned());
            let used = window
                .get("usedPercent")
                .and_then(Value::as_f64)
                .map(|value| format!("{value:.0}%"))
                .unwrap_or_else(|| "unavailable".to_owned());
            let reset = window
                .get("resetsAt")
                .and_then(Value::as_u64)
                .map(|value| format!("Unix {value}"))
                .unwrap_or_else(|| "unavailable".to_owned());
            windows.push_str(&format!(
                "| {length} limit used | {used} |\n| {length} limit resets at | {reset} |\n"
            ));
        }
        if windows.is_empty() {
            windows.push_str("| Current limit used | unavailable |\n");
        }
        let balance = credits
            .get("balance")
            .and_then(Value::as_str)
            .unwrap_or("unavailable");
        Ok(format!(
            "### Codex usage and limits\n\n| Metric | Value |\n| --- | ---: |\n{windows}| Credit balance | {balance} |\n| Lifetime tokens | {} |\n| Peak daily tokens | {} |",
            count(summary, "lifetimeTokens"),
            count(summary, "peakDailyTokens")
        ))
    }

    /// Ends the turn and frees its slot in one step. The slot is held from
    /// before the end is journaled until it is free, so a start sent once the
    /// snapshot reads `ready` waits for it rather than being refused as a turn
    /// still running, and a turn Codex begins next is journaled after this end.
    async fn finish_turn(&self, turn_id: &TurnId, status: TurnStatus, reason: String) {
        let mut active = self.current_turn.lock().await;
        if active
            .as_ref()
            .is_none_or(|turn| &turn.synchord_id != turn_id)
        {
            return;
        }
        if self.turn_model.pending() {
            self.restore_turn_model(turn_id).await;
        }
        self.finish_active_tools(
            turn_id,
            if status == TurnStatus::Cancelled {
                ToolCallStatus::Cancelled
            } else {
                ToolCallStatus::Failed
            },
        )
        .await;
        self.emit(
            Some(turn_id.clone()),
            SessionEventKind::TurnCompleted {
                status: status.clone(),
                stop_reason: reason.clone(),
            },
        )
        .await;
        self.plan_turn_finished(turn_id, &status).await;
        active.take();
        self.cancel_requested.lock().await.take();
        drop(active);
        self.context_turn_settled(turn_id, status, &reason).await;
        self.background_tasks.wake();
    }

    async fn finish_active_tools(&self, turn_id: &TurnId, status: ToolCallStatus) {
        let events = self.active_tools.lock().await.finish(turn_id, status);
        for event in events {
            self.emit(Some(turn_id.clone()), event).await;
        }
    }

    async fn emit(&self, turn_id: Option<TurnId>, kind: SessionEventKind) {
        match &kind {
            SessionEventKind::TurnStarted { .. } => {
                self.desktop_calls.lock().await.clear();
                if let Some(turn) = &turn_id {
                    self.inputs.begin(turn.clone()).await;
                }
            }
            SessionEventKind::TurnCompleted { .. } | SessionEventKind::AgentExited { .. } => {
                self.inputs.cancel_all().await;
                crate::session::cancel_pending_permissions(&self.pending_tool_calls).await;
                crate::session::cancel_pending_permissions(&self.pending_permissions).await;
            }
            _ => {}
        }
        if matches!(
            kind,
            SessionEventKind::TurnStarted { .. }
                | SessionEventKind::ConversationRewound { .. }
                | SessionEventKind::AgentExited { .. }
        ) {
            self.proposed_plan.lock().await.take();
        }
        let started = matches!(kind, SessionEventKind::TurnStarted { .. })
            .then(|| turn_id.clone())
            .flatten();
        let _delivery = self.event_delivery.lock().await;
        self.event_journal
            .emit(&self.snapshot, &self.desktop, turn_id, kind)
            .await;
        // What Codex said while no turn ran opens the next one.
        if let Some(turn) = started {
            let waiting = self.notices.lock().await.take_pending(&turn);
            for (level, text) in waiting {
                self.event_journal
                    .emit(
                        &self.snapshot,
                        &self.desktop,
                        Some(turn.clone()),
                        SessionEventKind::Notice { level, text },
                    )
                    .await;
            }
        }
    }
}

fn parse_models(value: &Value) -> Vec<CodexModel> {
    crate::model_catalog::codex_rows(value)
        .into_iter()
        .filter_map(|model| {
            Some(CodexModel {
                id: model.get("model")?.as_str()?.to_owned(),
                name: model
                    .get("displayName")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| {
                        model
                            .get("model")
                            .and_then(Value::as_str)
                            .unwrap_or("Codex")
                    })
                    .to_owned(),
                description: model
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                default_effort: model
                    .get("defaultReasoningEffort")
                    .and_then(Value::as_str)
                    .unwrap_or("medium")
                    .to_owned(),
                efforts: model
                    .get("supportedReasoningEfforts")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|effort| {
                        let value = effort.get("reasoningEffort")?.as_str()?.to_owned();
                        Some(SessionConfigChoice {
                            name: value.clone(),
                            value,
                            description: effort
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                        })
                    })
                    .collect(),
                speeds: ModelSpeeds::parse(model),
                supports_images: model.get("inputModalities").and_then(Value::as_array).map(
                    |modalities| {
                        modalities
                            .iter()
                            .any(|modality| modality.as_str() == Some("image"))
                    },
                ),
            })
        })
        .collect()
}

fn model_image_input_support(models: &[CodexModel], selected: &str) -> Option<bool> {
    models
        .iter()
        .find(|model| model.id == selected)
        .and_then(|model| model.supports_images)
}

pub(crate) fn desktop_history_copy_options(
    catalog: &Value,
    model: &str,
    effort: &str,
) -> Result<Vec<SessionConfigOption>, String> {
    codex_config_options(
        &parse_models(catalog),
        model,
        effort,
        "default",
        "read-only",
        Speed::Standard,
    )
}

fn codex_config_options(
    models: &[CodexModel],
    model: &str,
    effort: &str,
    mode: &str,
    permission: &str,
    speed: Speed,
) -> Result<Vec<SessionConfigOption>, String> {
    let selected = models
        .iter()
        .find(|candidate| candidate.id == model)
        .ok_or_else(|| format!("unknown Codex model: {model}"))?;
    if !selected.efforts.iter().any(|choice| choice.value == effort) {
        return Err(format!("unsupported Codex effort {effort} for {model}"));
    }
    if !["default", "plan"].contains(&mode) {
        return Err(format!("unsupported Codex mode: {mode}"));
    }
    if !["cli-policy", "cli-full-access", "cli-always-approve"].contains(&permission) {
        codex_permission(permission)
            .ok_or_else(|| format!("unsupported Codex permission mode: {permission}"))?;
    }
    let mut options = vec![
        SessionConfigOption {
            id: "model".to_owned(),
            name: "Model".to_owned(),
            description: Some("Applied to subsequent Codex turns.".to_owned()),
            category: Some("model".to_owned()),
            current_value: SessionConfigValue::String(model.to_owned()),
            choices: models
                .iter()
                .map(|model| SessionConfigChoice {
                    value: model.id.clone(),
                    name: model.name.clone(),
                    description: model.description.clone(),
                })
                .collect(),
            change_behavior: SessionConfigChangeBehavior::Live,
        },
        SessionConfigOption {
            id: "reasoning_effort".to_owned(),
            name: "Reasoning effort".to_owned(),
            description: Some("Applied to subsequent Codex turns.".to_owned()),
            category: Some("model".to_owned()),
            current_value: SessionConfigValue::String(effort.to_owned()),
            choices: selected.efforts.clone(),
            change_behavior: SessionConfigChangeBehavior::Live,
        },
        SessionConfigOption {
            id: "mode".to_owned(),
            name: "Mode".to_owned(),
            description: Some("Default coding or structured Plan mode.".to_owned()),
            category: Some("mode".to_owned()),
            current_value: SessionConfigValue::String(mode.to_owned()),
            choices: vec![
                SessionConfigChoice {
                    value: "default".to_owned(),
                    name: "Default".to_owned(),
                    description: None,
                },
                SessionConfigChoice {
                    value: "plan".to_owned(),
                    name: "Plan".to_owned(),
                    description: None,
                },
            ],
            change_behavior: SessionConfigChangeBehavior::Live,
        },
        SessionConfigOption {
            id: "permission_mode".to_owned(),
            name: "Permissions".to_owned(),
            description: Some(
                "Who approves Codex's actions. Applied to subsequent turns.".to_owned(),
            ),
            category: Some("mode".to_owned()),
            current_value: SessionConfigValue::String(permission.to_owned()),
            choices: permission_choices(),
            change_behavior: SessionConfigChangeBehavior::Live,
        },
    ];
    options.extend(selected.speeds.option(speed));
    Ok(options)
}

/// Bound on `thread/turns/list` pages read to place a fork: 50 turns each.
const FORK_TURN_PAGES: usize = 100;

/// What the Codex TUI's `/init` sends as the user's message, verbatim from
/// `codex-rs/tui/assets/prompt_for_init_command.md` at `rust-v0.155.1`
/// (Apache-2.0). The app-server has no `/init`; the TUI only submits this.
const CODEX_INIT_PROMPT: &str = include_str!("codex_init_prompt.md");

/// The text Codex receives for a prompt: `/init` becomes the TUI's AGENTS.md
/// instructions, anything else goes as typed. The TUI's `/init` takes no
/// argument, and `/init` with one is not a command Codex knows, so it is
/// refused rather than sent to the model as text.
fn codex_native_prompt(prompt: String) -> Result<String, String> {
    if slash_command_name(&prompt) != Some("init") {
        return Ok(prompt);
    }
    if command_argument(&prompt).is_empty() {
        Ok(CODEX_INIT_PROMPT.to_owned())
    } else {
        Err(
            "/init takes no argument: it asks Codex to write AGENTS.md for this workspace."
                .to_owned(),
        )
    }
}

/// Codex refuses a longer objective ("goal objective must be at most 4000
/// characters", 0.155.1).
const CODEX_GOAL_OBJECTIVE_LIMIT: usize = 4000;

/// A `ThreadGoal` as Codex 0.155.1 reports it, in Synchord's terms. A status
/// this build does not know is not guessed at.
fn codex_goal(value: &Value) -> Option<SessionGoal> {
    let status = match value.get("status")?.as_str()? {
        "active" => GoalStatus::Active,
        "paused" => GoalStatus::Paused,
        "blocked" => GoalStatus::Blocked,
        "usageLimited" => GoalStatus::UsageLimited,
        "budgetLimited" => GoalStatus::BudgetLimited,
        "complete" => GoalStatus::Complete,
        _ => return None,
    };
    Some(SessionGoal {
        objective: value.get("objective")?.as_str()?.to_owned(),
        status,
        tokens_used: value.get("tokensUsed").and_then(Value::as_u64),
        token_budget: value.get("tokenBudget").and_then(Value::as_u64),
        time_used_seconds: value.get("timeUsedSeconds").and_then(Value::as_u64),
        // Codex reports usage, not progress.
        percent_complete: None,
        current_work: None,
        next_work: None,
    })
}

/// `hooks/list`, as Codex 0.155.1 answers it: per directory, each hook with
/// its event, matcher, handler, enablement and trust. Codex runs only trusted
/// hooks, which is why the trust column matters.
fn format_codex_hooks(value: &Value) -> String {
    use crate::acp_session::markdown_table_cell as cell;
    let text = |item: &Value, key: &str| {
        item.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let entries = value
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let hooks: Vec<&Value> = entries
        .iter()
        .flat_map(|entry| {
            entry
                .get("hooks")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
        })
        .take(64)
        .collect();
    let mut output = if hooks.is_empty() {
        "### Codex hooks\n\nCodex reports no hooks for this workspace.".to_owned()
    } else {
        "### Codex hooks\n\n| Event | Matcher | Handler | State | Trust | Timeout |\n| --- | --- | --- | --- | --- | ---: |".to_owned()
    };
    let mut sources = Vec::new();
    for hook in &hooks {
        let handler = match text(hook, "handlerType").as_str() {
            "command" => text(hook, "command").chars().take(240).collect(),
            "mcpTool" => format!("MCP {} · {}", text(hook, "server"), text(hook, "tool")),
            other => other.to_owned(),
        };
        let state = match hook.get("enabled").and_then(Value::as_bool) {
            Some(true) => "enabled",
            Some(false) => "disabled",
            None => "not reported",
        };
        let timeout = hook
            .get("timeoutSec")
            .and_then(Value::as_u64)
            .map_or_else(|| "—".to_owned(), |seconds| format!("{seconds} s"));
        let matcher = text(hook, "matcher");
        output.push_str(&format!(
            "\n| {} | {} | {} | {state} | {} | {timeout} |",
            cell(&text(hook, "eventName")),
            if matcher.is_empty() {
                "—".to_owned()
            } else {
                cell(&matcher)
            },
            cell(&handler),
            cell(&text(hook, "trustStatus")),
        ));
        let source = format!("{} ({})", text(hook, "sourcePath"), text(hook, "source"));
        if !sources.contains(&source) {
            sources.push(source);
        }
    }
    if !sources.is_empty() {
        output.push_str("\n\nSources:\n");
        output.push_str(
            &sources
                .iter()
                .map(|source| format!("- {}", cell(source)))
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    let notes: Vec<String> = entries
        .iter()
        .flat_map(|entry| {
            let warnings = entry
                .get("warnings")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned);
            let errors = entry
                .get("errors")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .map(|error| format!("{}: {}", text(error, "path"), text(error, "message")));
            warnings.chain(errors).collect::<Vec<_>>()
        })
        .take(16)
        .collect();
    if !notes.is_empty() {
        output.push_str("\n\nCodex reported:\n");
        output.push_str(
            &notes
                .iter()
                .map(|note| format!("- {}", cell(note)))
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    output
}

pub(crate) fn codex_commands() -> Vec<SessionCommand> {
    crate::conversation_directory::commands(
        vec![
        SessionCommand {
            name: "agents".into(),
            description: "Inspect this conversation's subagent threads".into(),
            input_hint: None,
            aliases: vec!["agent".into(), "subagents".into()],
            action: SessionCommandAction::ShowSubagents,
        },
        SessionCommand {
            name: "memories".to_owned(),
            description: "Manage Codex memory defaults and reset saved memories".to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::ManageMemories,
        },
        SessionCommand {
            name: "model".to_owned(),
            description: "Switch the active Codex model".to_owned(),
            input_hint: Some("<model>".to_owned()),
            aliases: vec!["m".to_owned()],
            action: SessionCommandAction::SetConfigOption {
                config_id: "model".to_owned(),
            },
        },
        SessionCommand {
            name: "effort".to_owned(),
            description: "Set Codex reasoning effort".to_owned(),
            input_hint: Some("<level>".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::SetConfigOption {
                config_id: "reasoning_effort".to_owned(),
            },
        },
        SessionCommand {
            name: "mode".to_owned(),
            description: "Choose Default or Plan mode".to_owned(),
            input_hint: Some("<default|plan>".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::SetConfigOption {
                config_id: "mode".to_owned(),
            },
        },
        SessionCommand {
            name: "permissions".to_owned(),
            description: "Choose who approves Codex's actions".to_owned(),
            input_hint: Some("<read-only|agent|agent-full-access>".to_owned()),
            aliases: vec!["approvals".to_owned()],
            action: SessionCommandAction::SetConfigOption {
                config_id: "permission_mode".to_owned(),
            },
        },
        SessionCommand {
            name: "status".to_owned(),
            description: "Show the signed-in account, model, permissions and context".to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::ShowSessionContext,
        },
        SessionCommand {
            name: "context".to_owned(),
            description: "Show thread context and token usage".to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::ShowSessionContext,
        },
        SessionCommand {
            name: "review".to_owned(),
            description: "Review uncommitted changes, or follow review instructions".to_owned(),
            input_hint: Some("[instructions]".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::Prompt,
        },
        SessionCommand {
            name: "review-branch".to_owned(),
            description: "Review this branch against a base branch".to_owned(),
            input_hint: Some("<base branch>".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::Prompt,
        },
        SessionCommand {
            name: "review-commit".to_owned(),
            description: "Review one commit".to_owned(),
            input_hint: Some("<commit>".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::Prompt,
        },
        SessionCommand {
            name: "usage".to_owned(),
            description: "Show account usage, credits, and rate-limit window".to_owned(),
            input_hint: None,
            aliases: vec!["cost".to_owned()],
            action: SessionCommandAction::ShowUsage,
        },
        SessionCommand {
            name: "compact".to_owned(),
            description: "Compact this Codex thread's context".to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::CompactSession,
        },
        SessionCommand {
            name: "skills".to_owned(),
            description: "List Codex skills for this workspace".to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::ShowSkills,
        },
        SessionCommand {
            name: "fast".to_owned(),
            description: "Turn Codex fast mode on or off for models that offer it".to_owned(),
            input_hint: Some("[on|off]".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::SetConfigOption {
                config_id: speed::OPTION_ID.to_owned(),
            },
        },
        SessionCommand {
            name: "add-dir".to_owned(),
            description: "Let Codex reach a folder besides the workspace".to_owned(),
            input_hint: Some("[path]".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::AddDirectory,
        },
        SessionCommand {
            name: "fork".to_owned(),
            description: "Copy this conversation into a new one with its own Codex thread"
                .to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::ForkSession,
        },
        SessionCommand {
            name: "import".to_owned(),
            description: "Import setup, this project and recent chats from Claude Code".to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::ImportSetup,
        },
        SessionCommand {
            name: "experimental".to_owned(),
            description: "Switch Codex's experimental features on or off".to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::ManageExperimentalFeatures,
        },
        SessionCommand {
            name: "feedback".to_owned(),
            description: "Send feedback to OpenAI, with this session's logs if you choose"
                .to_owned(),
            input_hint: Some("[what happened]".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::Prompt,
        },
        SessionCommand {
            name: "ps".to_owned(),
            description: "List background terminals".to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::Prompt,
        },
        SessionCommand {
            name: "stop".to_owned(),
            description: "Stop all background terminals".to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::Prompt,
        },
        // `thread/revert` (`codex_session::revert`).
        SessionCommand {
            name: "rewind".to_owned(),
            description: "Take the conversation back to before a message; files stay as they are"
                .to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::RewindConversation,
        },
        SessionCommand {
            name: "side".to_owned(),
            description: "Ask in a temporary side conversation without interrupting this thread"
                .to_owned(),
            input_hint: Some("[question]".to_owned()),
            aliases: vec!["btw".to_owned()],
            action: SessionCommandAction::OpenSideConversation,
        },
        SessionCommand {
            name: "init".to_owned(),
            description: "Create an AGENTS.md file with instructions for Codex".to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::Prompt,
        },
        SessionCommand {
            name: "goal".to_owned(),
            description:
                "Give Codex a goal to keep working toward on its own, or pause, resume or clear it"
                    .to_owned(),
            input_hint: Some("<objective> | pause | resume | clear".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::ManageGoal,
        },
        SessionCommand {
            name: "hooks".to_owned(),
            description: "List this workspace's Codex hooks and whether Codex trusts them"
                .to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::Prompt,
        },
    ],
        true,
    )
}

async fn run_inbox(session: CodexSession, mut inbox: crate::shared_host::Inbox) {
    // Coalesce bursts without delaying a final item or a cancellation. The
    // timer also flushes a quiet command's last chunk while it is still running.
    let mut output_tick = tokio::time::interval(Duration::from_millis(200));
    output_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let inbound = tokio::select! {
            inbound = inbox.recv() => match inbound { Some(inbound) => inbound, None => break },
            _ = output_tick.tick() => {
                let mut active_tools = session.active_tools.lock().await;
                let events = active_tools.flush();
                for (turn_id, event) in events { session.emit(turn_id, event).await; }
                drop(active_tools);
                continue;
            }
        };
        match inbound {
            RpcInbound::Notification(notification) => {
                map_notification(&session, notification.method, notification.params).await
            }
            RpcInbound::Request(request) if request.method == "item/tool/call" => {
                if request.params["tool"] == crate::team::TOOL {
                    team::dispatch(&session, request).await;
                } else {
                    desktop_tools::dispatch(&session, request).await;
                }
            }
            RpcInbound::Request(request)
                if request.method == "item/commandExecution/requestApproval"
                    || request.method == "item/fileChange/requestApproval" =>
            {
                // Emitted in the reader's order, answered off the loop: an
                // unanswered approval used to stall every later app-server
                // message for as long as the dialog stayed open.
                let pending = announce_approval(&session, request).await;
                let session = session.clone();
                tokio::spawn(async move { answer_approval(session, pending).await });
            }
            RpcInbound::Request(request)
                if request.method == "item/tool/requestUserInput"
                    || request.method == "mcpServer/elicitation/request" =>
            {
                let native_questions = request.method == "item/tool/requestUserInput";
                // An MCP server's form, or the page it asks the person to
                // visit (URL mode); Codex names the server.
                let elicitation = (!native_questions)
                    .then(|| crate::user_input::elicitation(&request.params))
                    .flatten();
                let page = elicitation.as_ref().and_then(|asked| asked.url.clone());
                let parsed = if native_questions {
                    crate::user_input::questions(&request.params, false)
                } else {
                    elicitation.map(|asked| (asked.title, asked.fields))
                };
                let valid_thread = request.params.get("threadId").and_then(Value::as_str)
                    == Some(session.native_thread_id.as_ref());
                let active = session.current_turn.lock().await.clone();
                let valid_turn = active.as_ref().is_some_and(|active| {
                    request
                        .params
                        .get("turnId")
                        .and_then(Value::as_str)
                        .is_none_or(|id| {
                            active
                                .native_id
                                .as_deref()
                                .is_none_or(|native| native == id)
                        })
                });
                let pending = if let (Some((title, fields)), Some(turn), true) = (
                    parsed,
                    active.map(|active| active.synchord_id),
                    valid_thread && valid_turn,
                ) {
                    session
                        .inputs
                        .prepare(
                            serde_json::to_string(&request.id).unwrap_or_default(),
                            session.id().await,
                            turn,
                            title,
                            fields,
                        )
                        .await
                        .map(|pending| {
                            if native_questions {
                                pending
                            } else {
                                let server = request
                                    .params
                                    .get("serverName")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned);
                                pending.asked_by_server(server, page.clone())
                            }
                        })
                } else {
                    None
                };
                let session = session.clone();
                tokio::spawn(async move {
                    let response = match pending {
                        Some(pending) => session.inputs.ask(&session.desktop, pending).await,
                        None => crate::user_input::cancelled(),
                    };
                    let answer = if native_questions {
                        json!({"answers":crate::user_input::answer_map(&request.params, &response, false)})
                    } else {
                        // A visited page has no content to return.
                        let content = (response.action
                            == synchord_protocol::UserInputAction::Accept
                            && page.is_none())
                        .then_some(response.values);
                        json!({"action":response.action,"content":content})
                    };
                    let _ = session.rpc.respond_success(request.id, answer).await;
                });
            }
            RpcInbound::Request(request) => {
                let _ = session
                    .rpc
                    .respond_error(
                        request.id,
                        METHOD_NOT_FOUND,
                        format!("unsupported Codex callback: {}", request.method),
                    )
                    .await;
            }
            RpcInbound::ProtocolError(error) => {
                let turn_id = current_turn_id(&session).await;
                session
                    .emit(
                        turn_id,
                        SessionEventKind::ProtocolError {
                            message: format!("Codex protocol error: {error}"),
                        },
                    )
                    .await;
            }
        }
    }
    session.background_tasks.close(&session).await;
    let events = session.active_tools.lock().await.finish_all();
    for (turn_id, event) in events {
        session.emit(turn_id, event).await;
    }
}

async fn map_notification(session: &CodexSession, method: String, params: Value) {
    // A subagent's thread reports to this client too: Codex 0.155.1 sends a
    // spawned agent's turns, items, deltas and token readings to whoever
    // holds its parent. Its words are not this conversation's -- they ran
    // into the parent's reply -- and the parent's own collaboration items
    // say what it was asked and what it returned.
    if let Some(other) = params
        .get("threadId")
        .and_then(Value::as_str)
        .filter(|id| *id != session.native_thread_id.as_ref())
    {
        if method == "turn/completed" {
            desktop_tools::cancel_child_turn(
                session,
                other,
                params.pointer("/turn/id").and_then(Value::as_str),
            )
            .await;
        }
        if method == "item/completed"
            && params.pointer("/item/type").and_then(Value::as_str) == Some("agentMessage")
            && let Some(text) = params.pointer("/item/text").and_then(Value::as_str)
        {
            let mut replies = session.subagent_replies.lock().await;
            if replies.len() >= SUBAGENT_REPLIES_KEPT && !replies.contains_key(other) {
                replies.clear();
            }
            replies.insert(other.to_owned(), text.to_owned());
        }
        return;
    }
    let turn_id = current_turn_id(session).await;
    match method.as_str() {
        "turn/started" => {
            if params.get("threadId").and_then(Value::as_str)
                == Some(session.native_thread_id.as_ref())
                && let Some(id) = params.pointer("/turn/id").and_then(Value::as_str)
            {
                session.turn_started(id).await;
            }
        }
        "thread/goal/updated" => {
            if params.get("threadId").and_then(Value::as_str)
                == Some(session.native_thread_id.as_ref())
                && let Some(goal) = params.get("goal").and_then(codex_goal)
            {
                session.goal_reported(Some(goal)).await;
            }
        }
        "thread/goal/cleared" => {
            if params.get("threadId").and_then(Value::as_str)
                == Some(session.native_thread_id.as_ref())
            {
                session.goal_reported(None).await;
            }
        }
        "item/commandExecution/outputDelta" => {
            if params.get("threadId").and_then(Value::as_str)
                == Some(session.native_thread_id.as_ref())
            {
                let mut tools = session.active_tools.lock().await;
                if let Some(owner) = params
                    .get("itemId")
                    .and_then(Value::as_str)
                    .and_then(|id| tools.owner(id, params.get("turnId").and_then(Value::as_str)))
                {
                    tools.push_output(&owner, &params);
                }
            }
        }
        "item/commandExecution/terminalInteraction" => {
            if params.get("threadId").and_then(Value::as_str)
                == Some(session.native_thread_id.as_ref())
            {
                session.background_tasks.wake();
            }
        }
        "serverRequest/resolved" => {
            if let Some(id) = params.get("requestId") {
                session
                    .inputs
                    .cancel(&serde_json::to_string(id).unwrap_or_default())
                    .await;
            }
        }
        "item/agentMessage/delta" => {
            // An empty delta is no text; a recorded empty chunk could never
            // be named by a feedback range.
            if let Some(text) = params
                .get("delta")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
            {
                session
                    .emit(
                        turn_id,
                        SessionEventKind::AgentMessageChunk {
                            text: text.to_owned(),
                        },
                    )
                    .await;
            }
        }
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
            if let Some(text) = params.get("delta").and_then(Value::as_str) {
                session
                    .emit(
                        turn_id,
                        SessionEventKind::AgentThoughtChunk {
                            text: text.to_owned(),
                        },
                    )
                    .await;
            }
        }
        "item/reasoning/summaryPartAdded" => {
            // A new reasoning summary section. Without a break the sections
            // ran together into one paragraph.
            if params
                .get("summaryIndex")
                .and_then(Value::as_u64)
                .is_some_and(|index| index > 0)
            {
                session
                    .emit(
                        turn_id,
                        SessionEventKind::AgentThoughtChunk {
                            text: "\n\n".to_owned(),
                        },
                    )
                    .await;
            }
        }
        "turn/plan/updated" => {
            if let Some(event) = codex_plan_event(&params) {
                session.emit(turn_id, event).await;
            }
        }
        "turn/diff/updated" => {
            let active = session.current_turn.lock().await.clone();
            if let Some(active) = active
                && params.get("threadId").and_then(Value::as_str)
                    == Some(session.native_thread_id.as_ref())
                && let Some(native_id) = params.get("turnId").and_then(Value::as_str)
                && active.native_id.as_deref() == Some(native_id)
                && let Some(diff) = params.get("diff").and_then(Value::as_str)
            {
                session
                    .emit(
                        Some(active.synchord_id),
                        SessionEventKind::TurnDiffUpdated {
                            diff: Some(tool_text::head(diff, tool_text::TURN_DIFF_LIMIT)),
                        },
                    )
                    .await;
            }
        }
        "item/started" | "item/completed" => {
            if params
                .get("threadId")
                .and_then(Value::as_str)
                .is_some_and(|id| id != session.native_thread_id.as_ref())
            {
                return;
            }
            let active = session.current_turn.lock().await.clone();
            let item = params.get("item").unwrap_or(&Value::Null);
            let completed = method == "item/completed";
            let native_turn = params.get("turnId").and_then(Value::as_str);
            let current = active.as_ref().is_some_and(|turn| {
                turn.native_id
                    .as_deref()
                    .zip(native_turn)
                    .is_none_or(|(active, reported)| active == reported)
            });
            let owner = if completed
                && params.get("threadId").and_then(Value::as_str)
                    == Some(session.native_thread_id.as_ref())
            {
                let tools = session.active_tools.lock().await;
                item.get("id")
                    .and_then(Value::as_str)
                    .and_then(|id| tools.owner(id, native_turn))
            } else {
                None
            };
            let turn_id =
                owner.or_else(|| current.then(|| active.as_ref().unwrap().synchord_id.clone()));
            let command = item.get("type").and_then(Value::as_str) == Some("commandExecution");
            // A completed task must not be observable before task.read can
            // read its authoritative final output from the journal.
            if command && turn_id.is_some() {
                tools::publish_item(session, item, completed, turn_id.clone(), native_turn).await;
            }
            if params.get("threadId").and_then(Value::as_str)
                == Some(session.native_thread_id.as_ref())
            {
                session
                    .background_tasks
                    .item(
                        session,
                        item,
                        native_turn,
                        turn_id.clone(),
                        completed,
                        current,
                    )
                    .await;
            }
            if command { return; }
            if item.get("type").and_then(Value::as_str) == Some("subAgentActivity") {
                // A child can report activity after its parent's turn ended.
                // Keep read-only execution evidence without inventing a turn.
                session.subagent_models.lock().await.observe(item);
            }
            if item.get("type").and_then(Value::as_str) == Some("contextCompaction") {
                if completed {
                    // A manual compaction completes our turn. Publish its
                    // notice first so it cannot spill into the next reply.
                    session
                        .notice(NoticeLevel::Info, notices::COMPACTED.to_owned())
                        .await;
                    session.context_compacted().await;
                }
                return;
            }
            if turn_id.is_none() {
                return;
            }
            if completed && reasoning_with_summary(item) {
                // Each reasoning item streams its summary from index 0 with
                // no section break of its own, so two items in a row ran
                // together ("**Checking the build****Reading the log**",
                // seen 2026-11-18). A break after each keeps them apart.
                session
                    .emit(
                        turn_id.clone(),
                        SessionEventKind::AgentThoughtChunk {
                            text: "\n\n".to_owned(),
                        },
                    )
                    .await;
            }
            if item.get("type").and_then(Value::as_str) == Some("exitedReviewMode") {
                // A review's findings are the review item's own text.
                if let Some(review) = item
                    .get("review")
                    .and_then(Value::as_str)
                    .filter(|text| completed && !text.trim().is_empty())
                {
                    session
                        .emit(
                            turn_id,
                            SessionEventKind::AgentMessageChunk {
                                text: review.to_owned(),
                            },
                        )
                        .await;
                }
                return;
            }
            if item.get("type").and_then(Value::as_str) == Some("plan") {
                // Plan mode's proposed plan is its own item, not agent text,
                // and its streamed deltas are documented as not adding up to
                // the final content. The completed item is the plan.
                if completed && let Some(turn) = turn_id.as_ref() {
                    session.proposed_plan(turn, item.get("text").and_then(Value::as_str)).await;
                }
                if let Some(text) = item
                    .get("text")
                    .and_then(Value::as_str)
                    .filter(|text| completed && !text.trim().is_empty())
                {
                    session
                        .emit(
                            turn_id,
                            SessionEventKind::AgentMessageChunk {
                                text: text.to_owned(),
                            },
                        )
                        .await;
                }
                return;
            }
            if item.get("type").and_then(Value::as_str) == Some("subAgentActivity") {
                let reply = if completed
                    && item.get("kind").and_then(Value::as_str) == Some("completed")
                    && let Some(child) = item.get("agentThreadId").and_then(Value::as_str)
                {
                    session.subagent_replies.lock().await.remove(child)
                } else {
                    None
                };
                if let Some(event) = subagent_activity_event(item, completed, reply) {
                    session.emit(turn_id, event).await;
                }
                return;
            }
            tools::publish_item(session, item, completed, turn_id, native_turn).await;
        }
        "thread/tokenUsage/updated" => {
            // The same reading `/context` renders as prose, as two numbers a
            // control can draw. Codex pushes this after a model call, so the
            // reading follows the turn without anything being polled.
            if let Some(usage) = context_usage_event(&params) {
                session.emit(turn_id.clone(), usage).await;
            }
            let active = session.current_turn.lock().await.clone();
            if let Some(active) = active
                && active.native_id.as_deref().zip(params.get("turnId").and_then(Value::as_str)).is_some_and(|(expected, reported)| expected == reported)
                && let Some(counts) = reported_token_counts(&params)
            {
                *session.attributed_usage.lock().await = Some((active.synchord_id, counts));
            }
            session.observe_context(&params).await;
            *session.latest_usage.lock().await = Some(params);
        }
        "thread/compacted" => { session.context_compacted().await; }
        "turn/completed" => {
            let active = session.current_turn.lock().await.clone();
            if params
                .get("threadId")
                .and_then(Value::as_str)
                .is_some_and(|id| id != session.native_thread_id.as_ref())
                || active
                    .as_ref()
                    .and_then(|turn| turn.native_id.as_deref())
                    .zip(params.pointer("/turn/id").and_then(Value::as_str))
                    .is_some_and(|(active, reported)| active != reported)
            {
                return;
            }
            if let Some(turn_id) = turn_id {
                let native_status = params
                    .pointer("/turn/status")
                    .and_then(Value::as_str)
                    .unwrap_or("failed");
                let cancelled = session.cancel_requested.lock().await.as_ref() == Some(&turn_id);
                let status = if cancelled || native_status == "interrupted" {
                    TurnStatus::Cancelled
                } else if native_status == "completed" {
                    TurnStatus::Completed
                } else {
                    TurnStatus::Failed
                };
                let reason = params
                    .pointer("/turn/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or(native_status)
                    .to_owned();
                session.finish_turn(&turn_id, status, reason).await;
            }
        }
        // A skill list read earlier is out of date.
        "skills/changed" => {
            session.emit(None, SessionEventKind::SkillsChanged).await;
        }
        "item/autoApprovalReview/started" | "item/autoApprovalReview/completed" => {
            session.auto_review_reported(&params).await;
        }
        "autoApprovalReview/strictReviewRequired" => {
            session
                .notice(NoticeLevel::Warning, auto_review::STRICT_REVIEW.to_owned())
                .await;
        }
        "guardianWarning" => {
            if let Some(message) = auto_review::warning_shown(&params) {
                session.notice(NoticeLevel::Warning, message).await;
            }
        }
        "warning"
        | "configWarning"
        | "deprecationNotice"
        | "model/rerouted"
        | "model/verification"
        | "model/safetyBuffering/updated"
        | "modelProvider/authRecoveryStarted"
        | "modelProvider/authRecoveryCompleted"
        | "hook/completed" => {
            if let Some((level, text)) = notices::notice(&method, &params) {
                session.notice(level, text).await;
            }
        }
        "error" => {
            // Codex reconnecting on its own: a warning, and the turn runs on.
            if let Some(text) = notices::retrying(&params) {
                session.notice(NoticeLevel::Warning, text).await;
            } else {
                let message = params
                    .pointer("/error/message")
                    .or_else(|| params.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("Codex app-server error")
                    .to_owned();
                session
                    .emit(turn_id, SessionEventKind::ProtocolError { message })
                    .await;
            }
        }
        "externalAgentConfig/import/progress" | "externalAgentConfig/import/completed" => {
            session.import_reported(method.as_str(), &params).await;
        }
        "remoteControl/status/changed"
        | "thread/started"
        | "thread/status/changed"
        // A revert Synchord asked for, recorded as `conversation_rewound`.
        | "thread/reverted"
        | "account/rateLimits/updated"
        | "account/updated"
        | "thread/settings/updated"
        | "mcpServer/startupStatus/updated" => {}
        // Streaming previews of what the completed item states in full. Each
        // delta would otherwise be journaled as its own Unknown record.
        "item/fileChange/outputDelta" | "item/fileChange/patchUpdated" | "item/plan/delta" => {}
        // Codex's terminal shows none of these either: a name Synchord itself
        // set (`thread/name/set` is the only source), the deprecated twin of
        // the compaction item, a hook still running (one worth a line is
        // shown when it completes), and housekeeping.
        "thread/name/updated"
        | "hook/started"
        | "app/list/updated"
        | "fs/changed"
        | "turn/moderationMetadata"
        | "windows/worldWritableWarning"
        | "windowsSandbox/setupCompleted" => {}
        _ => {
            session
                .emit(
                    turn_id,
                    SessionEventKind::Unknown {
                        name: method,
                        payload: params,
                    },
                )
                .await
        }
    }
}

/// Subagent replies kept for the parent's record at most; a thread tree that
/// spawns more starts over rather than growing without bound.
const SUBAGENT_REPLIES_KEPT: usize = 64;

/// A subagent's activity as the multi-agent v2 tools report it to the parent
/// (`subAgentActivity`, Codex 0.155.1): started, messaged, interrupted or
/// finished, by its path in the agent tree. A finished one carries its last
/// reply when the child's thread reported one.
fn subagent_activity_event(
    item: &Value,
    completed: bool,
    reply: Option<String>,
) -> Option<SessionEventKind> {
    let tool_call_id = ToolCallId::parse(item.get("id")?.as_str()?.to_owned()).ok()?;
    let path = item
        .get("agentPath")
        .and_then(Value::as_str)
        .unwrap_or("subagent");
    let title = match item.get("kind").and_then(Value::as_str) {
        Some("started") => format!("Spawned agent {path}"),
        Some("interacted") => format!("Messaged agent {path}"),
        Some("interrupted") => format!("Interrupted agent {path}"),
        Some("completed") => format!("Agent {path} finished"),
        Some(other) => format!("Agent {path}: {other}"),
        None => format!("Agent {path}"),
    };
    Some(SessionEventKind::ToolCall {
        tool_call_id,
        title,
        status: if completed {
            ToolCallStatus::Completed
        } else {
            ToolCallStatus::InProgress
        },
        kind: Some(ToolKind::Agent),
        detail: reply.map(|reply| ToolDetail::Text {
            input: None,
            output: Some(tool_text::head(&reply, tool_text::TEXT_LIMIT)),
            images: None,
        }),
    })
}

/// Map an app-server item to a tool call carrying what the item reports.
///
/// Field names follow the app-server v2 `ThreadItem` union as generated by
/// Codex CLI 0.153.4 (`codex app-server generate-ts`).
fn codex_tool_event(item: &Value, completed: bool) -> Option<SessionEventKind> {
    let item_type = item.get("type")?.as_str()?;
    let tool_call_id = ToolCallId::parse(item.get("id")?.as_str()?.to_owned()).ok()?;
    let text = |key: &str| item.get(key).and_then(Value::as_str);
    let (title, kind, detail) = match item_type {
        "commandExecution" => {
            let command = text("command").unwrap_or("Command").to_owned();
            let detail = ToolDetail::Command {
                command: command.clone(),
                cwd: text("cwd").map(str::to_owned),
                output: text("aggregatedOutput")
                    .filter(|output| !output.is_empty())
                    .map(|output| {
                        tool_text::head_and_tail(output, tool_text::COMMAND_OUTPUT_LIMIT)
                    }),
                exit_code: item
                    .get("exitCode")
                    .and_then(Value::as_i64)
                    .and_then(|code| i32::try_from(code).ok()),
                duration_ms: item.get("durationMs").and_then(Value::as_u64),
                description: None,
                git_operation: None,
            };
            let (title, kind) = command_activity(item, command);
            (title, kind, Some(detail))
        }
        "fileChange" => {
            let changes = codex_file_changes(item.get("changes"));
            (
                file_change_title(&changes),
                ToolKind::Edit,
                Some(ToolDetail::FileChanges { changes }),
            )
        }
        "mcpToolCall" => {
            let server = text("server").unwrap_or("MCP").to_owned();
            let tool = text("tool").unwrap_or("tool").to_owned();
            let title = format!("{server} / {tool}");
            let detail = ToolDetail::Mcp {
                server,
                tool,
                arguments: item
                    .get("arguments")
                    .and_then(|value| tool_text::json(value, tool_text::TEXT_LIMIT)),
                result: item.get("result").and_then(mcp_result_text),
                images: None,
                error: item
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .map(|message| tool_text::truncate_line(message, tool_text::TEXT_LIMIT)),
            };
            (title, ToolKind::Mcp, Some(detail))
        }
        "dynamicToolCall" => {
            let detail = ToolDetail::Text {
                input: item
                    .get("arguments")
                    .and_then(|value| tool_text::json(value, tool_text::TEXT_LIMIT)),
                output: dynamic_output_text(item.get("contentItems")),
                images: None,
            };
            let tool = text("tool").unwrap_or("Tool");
            let title = match crate::desktop_tools::DesktopTool::of_call(tool) {
                Some(desktop) => desktop.call_title(item.get("arguments").unwrap_or(&Value::Null)),
                None => tool.to_owned(),
            };
            (title, ToolKind::Other, Some(detail))
        }
        "collabAgentToolCall" => {
            // What each subagent last reported: `wait` carries their final
            // messages, which is how their work reaches this conversation.
            let states: Vec<String> = item
                .get("agentsStates")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .filter_map(|(_, state)| {
                    let status = state.get("status").and_then(Value::as_str)?;
                    Some(match state.get("message").and_then(Value::as_str) {
                        Some(message) if !message.is_empty() => format!("{status}: {message}"),
                        _ => status.to_owned(),
                    })
                })
                .collect();
            let input = text("prompt")
                .filter(|prompt| !prompt.is_empty())
                .map(|prompt| tool_text::head(prompt, tool_text::TEXT_LIMIT));
            let output = (completed && !states.is_empty())
                .then(|| tool_text::head(&states.join("\n\n"), tool_text::TEXT_LIMIT));
            let detail = (input.is_some() || output.is_some()).then_some(ToolDetail::Text {
                input,
                output,
                images: None,
            });
            let title = match text("tool") {
                Some("spawnAgent") => "Spawn agent".to_owned(),
                Some("sendInput") => "Message agent".to_owned(),
                Some("wait") => "Wait for agents".to_owned(),
                Some("closeAgent") => "Close agent".to_owned(),
                Some("resumeAgent") => "Resume agent".to_owned(),
                other => format!("Agent {}", other.unwrap_or("task")),
            };
            (title, ToolKind::Agent, detail)
        }
        "webSearch" => {
            let (title, kind) = web_search_title(item);
            (title, kind, None)
        }
        "imageView" => (
            "View image".to_owned(),
            ToolKind::Read,
            text("path").map(|path| ToolDetail::Text {
                input: Some(tool_text::head(path, tool_text::TEXT_LIMIT)),
                output: None,
                images: None,
            }),
        ),
        // The image itself is attached once the item completes
        // (`images::attach_images`).
        "imageGeneration" => (
            "Generate image".to_owned(),
            ToolKind::Other,
            Some(ToolDetail::GeneratedMedia {
                media: synchord_protocol::GeneratedMediaKind::Image,
                prompt: text("revisedPrompt")
                    .filter(|prompt| !prompt.is_empty())
                    .map(|prompt| tool_text::truncate_line(prompt, 2_000)),
                path: text("savedPath")
                    .filter(|path| !path.is_empty())
                    .map(|path| tool_text::truncate_line(path, 4_096)),
                images: None,
            }),
        ),
        // Codex's interruptible `clock.sleep`.
        "sleep" => (
            format!(
                "sleep {}",
                sleep_length(item.get("durationMs").and_then(Value::as_u64).unwrap_or(0))
            ),
            ToolKind::Other,
            None,
        ),
        _ => return None,
    };
    let status = if !completed {
        ToolCallStatus::InProgress
    } else {
        match item.get("status").and_then(Value::as_str) {
            Some("failed") => ToolCallStatus::Failed,
            // Declined is the user's answer to an approval, not a failure of
            // the tool: it never ran.
            Some("declined" | "cancelled") => ToolCallStatus::Cancelled,
            _ => ToolCallStatus::Completed,
        }
    };
    Some(SessionEventKind::ToolCall {
        tool_call_id,
        title,
        status,
        kind: Some(kind),
        detail,
    })
}

/// How long a sleep lasts, as a person writes it: `750ms`, `30s`, `2m`, `1m30s`.
fn sleep_length(milliseconds: u64) -> String {
    if milliseconds < 1000 {
        return format!("{milliseconds}ms");
    }
    let seconds = milliseconds / 1000;
    match (seconds / 60, seconds % 60) {
        (0, seconds) => format!("{seconds}s"),
        (minutes, 0) => format!("{minutes}m"),
        (minutes, seconds) => format!("{minutes}m{seconds}s"),
    }
}

/// Use the server's classification, not a shell-string heuristic. A mixed or
/// unknown action stays a command; reading a file before running a build must
/// not make the whole operation look like a harmless read.
fn command_activity(item: &Value, command: String) -> (String, ToolKind) {
    let Some(actions) = item
        .get("commandActions")
        .and_then(Value::as_array)
        .filter(|actions| !actions.is_empty())
    else {
        return (command, ToolKind::Execute);
    };
    // One command Codex could not classify is still one Codex unwrapped:
    // `echo hi` rather than `/bin/bash -lc 'echo hi'`, which is what the
    // default models' `exec` runs. The detail keeps the exact command.
    if let [action] = actions.as_slice()
        && action.get("type").and_then(Value::as_str) == Some("unknown")
        && let Some(parsed) = action
            .get("command")
            .and_then(Value::as_str)
            .filter(|parsed| !parsed.trim().is_empty())
    {
        return (parsed.to_owned(), ToolKind::Execute);
    }
    if actions.iter().any(|action| {
        !matches!(
            action.get("type").and_then(Value::as_str),
            Some("read" | "listFiles" | "search")
        )
    }) {
        return (command, ToolKind::Execute);
    }
    let kind = if actions
        .iter()
        .any(|action| action.get("type").and_then(Value::as_str) == Some("search"))
    {
        ToolKind::Search
    } else {
        ToolKind::Read
    };
    let mut subjects = Vec::new();
    for action in actions {
        let text = |key: &str| {
            action
                .get(key)
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
        };
        let subject = match text("type") {
            Some("read") => text("name").or_else(|| text("path")),
            Some("listFiles") => text("path"),
            Some("search") => text("query").or_else(|| text("path")),
            _ => return (command, ToolKind::Execute),
        };
        if let Some(subject) = subject {
            if subjects.len() < 3 {
                subjects.push(tool_text::truncate_line(subject, 160));
            }
        } else {
            // Classification can still be useful when there is no friendly
            // subject, but the exact command is the only honest title.
            return (command, kind);
        }
    }
    let mut title = subjects.join(", ");
    if actions.len() > subjects.len() {
        title.push_str(&format!(" +{}", actions.len() - subjects.len()));
    }
    (title, kind)
}

fn codex_file_changes(changes: Option<&Value>) -> Vec<ToolFileChange> {
    let mut budget = tool_text::FILE_DIFF_BUDGET;
    changes
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|change| {
            let path = change.get("path")?.as_str()?.to_owned();
            let (kind, move_path) = match change.pointer("/kind/type").and_then(Value::as_str) {
                Some("add") => (FileChangeKind::Added, None),
                Some("delete") => (FileChangeKind::Deleted, None),
                _ => match change.pointer("/kind/move_path").and_then(Value::as_str) {
                    Some(target) => (FileChangeKind::Moved, Some(target.to_owned())),
                    None => (FileChangeKind::Modified, None),
                },
            };
            let diff = change
                .get("diff")
                .and_then(Value::as_str)
                .filter(|diff| !diff.is_empty())
                .map(|diff| {
                    // Past the budget a file keeps its size and loses its text.
                    let bounded = tool_text::head(diff, tool_text::FILE_DIFF_LIMIT.min(budget));
                    budget -= bounded.text.len();
                    bounded
                });
            Some(ToolFileChange {
                path,
                change: kind,
                move_path,
                diff,
            })
        })
        .take(tool_text::FILE_CHANGES_MAX)
        .collect()
}

/// A short, language-neutral title: the file names themselves.
fn file_change_title(changes: &[ToolFileChange]) -> String {
    let names: Vec<&str> = changes
        .iter()
        .take(3)
        .map(|change| {
            change
                .path
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(&change.path)
        })
        .collect();
    match changes.len() {
        0 => "File changes".to_owned(),
        1..=3 => names.join(", "),
        count => format!("{} +{}", names.join(", "), count - 3),
    }
}

fn mcp_result_text(result: &Value) -> Option<ToolText> {
    let texts: Vec<&str> = result
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect();
    if !texts.is_empty() {
        return Some(tool_text::head(&texts.join("\n"), tool_text::TEXT_LIMIT));
    }
    result
        .get("structuredContent")
        .and_then(|value| tool_text::json(value, tool_text::TEXT_LIMIT))
}

fn dynamic_output_text(items: Option<&Value>) -> Option<ToolText> {
    let texts: Vec<&str> = items
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("inputText"))
        .filter_map(|item| item.get("text").and_then(Value::as_str))
        .collect();
    (!texts.is_empty()).then(|| tool_text::head(&texts.join("\n"), tool_text::TEXT_LIMIT))
}

/// What the search looked for, or the page it opened.
fn web_search_title(item: &Value) -> (String, ToolKind) {
    let action = item.get("action");
    let field = |key: &str| {
        action
            .and_then(|action| action.get(key))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
    };
    let (title, kind) = match action
        .and_then(|action| action.get("type"))
        .and_then(Value::as_str)
    {
        Some("open_page") => (field("url").map(str::to_owned), ToolKind::Fetch),
        Some("find_in_page") => (
            match (field("pattern"), field("url")) {
                (Some(pattern), Some(url)) => Some(format!("{pattern} · {url}")),
                (pattern, url) => pattern.or(url).map(str::to_owned),
            },
            ToolKind::Fetch,
        ),
        _ => (
            item.get("query")
                .and_then(Value::as_str)
                .filter(|query| !query.is_empty())
                .or_else(|| field("query"))
                .map(str::to_owned),
            ToolKind::Search,
        ),
    };
    (
        tool_text::truncate_line(title.as_deref().unwrap_or("Web search"), 300),
        kind,
    )
}

/// A plan update. The app-server sends structured steps; older versions sent
/// prose, which stays visible as reasoning rather than being dropped.
fn codex_plan_event(params: &Value) -> Option<SessionEventKind> {
    match params.get("plan")? {
        Value::Array(steps) => {
            let entries = steps
                .iter()
                .filter_map(|step| {
                    let content = step.get("step")?.as_str()?.trim();
                    if content.is_empty() {
                        return None;
                    }
                    let status = match step.get("status").and_then(Value::as_str) {
                        Some("completed") => PlanEntryStatus::Completed,
                        Some("inProgress") => PlanEntryStatus::InProgress,
                        _ => PlanEntryStatus::Pending,
                    };
                    Some(PlanEntry {
                        content: tool_text::truncate_line(content, tool_text::PLAN_ENTRY_LIMIT),
                        status,
                    })
                })
                .take(tool_text::PLAN_ENTRIES_MAX)
                .collect();
            let explanation = params
                .get("explanation")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(|text| tool_text::truncate_line(text, tool_text::TEXT_LIMIT));
            Some(SessionEventKind::PlanUpdated {
                entries,
                explanation,
            })
        }
        Value::String(text) if !text.trim().is_empty() => {
            Some(SessionEventKind::AgentThoughtChunk {
                text: format!("\n{text}\n"),
            })
        }
        _ => None,
    }
}

/// A reasoning item whose summary has words: its thought ends a paragraph.
fn reasoning_with_summary(item: &Value) -> bool {
    item.get("type").and_then(Value::as_str) == Some("reasoning")
        && item
            .get("summary")
            .and_then(Value::as_array)
            .is_some_and(|parts| {
                parts
                    .iter()
                    .any(|part| part.as_str().is_some_and(|text| !text.trim().is_empty()))
            })
}

/// An approval the app-server is waiting on, recorded in the reader's order.
struct PendingApproval {
    request_id: synchord_protocol::RpcId,
    approval_id: ApprovalId,
    turn_id: TurnId,
    title: String,
    options: Vec<ApprovalOption>,
    detail: Option<ApprovalDetail>,
    decisions: Vec<String>,
}

/// At most this many escalations reach the dialog. A list longer than this is
/// not read, and the count that follows it says what was left out.
const APPROVAL_ESCALATIONS_MAX: usize = 16;

/// One sandbox path or host, bounded before it is recorded.
const APPROVAL_PATH_LIMIT: usize = 512;

/// What an approval request says beyond its title.
///
/// `item/fileChange/requestApproval` carries `itemId`, `reason` and `grantRoot`
/// and nothing about the files, so the file list comes from the pending item
/// the reader already tracked. A command request can refer to one subcommand
/// of that item, so its own `command` and `cwd` take precedence. Everything
/// else here -- the host a sandboxed command would reach, the
/// paths it would gain, the tree `grantRoot` would open for the session -- has
/// no place in a title and is what the decision actually turns on.
async fn approval_detail(
    session: &CodexSession,
    request: &synchord_protocol::RpcRequest,
) -> Option<ApprovalDetail> {
    let params = &request.params;
    let text = |key: &str| {
        params
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    let tool = if write_stdin(params) {
        // `command` here is the text to write into a terminal that is already
        // running, not a command line. Drawing it as `$ y` would say the
        // opposite of what the decision is about, and the tracked item is the
        // terminal rather than this input.
        params
            .get("command")
            .and_then(Value::as_str)
            .map(|input| ToolDetail::Text {
                input: Some(tool_text::head(input, tool_text::TEXT_LIMIT)),
                output: None,
                images: None,
            })
    } else {
        let tracked = match params
            .get("itemId")
            .and_then(Value::as_str)
            .and_then(|id| ToolCallId::parse(id.to_owned()).ok())
        {
            Some(id) => session.active_tools.lock().await.pending_detail(&id),
            None => None,
        };
        text("command")
            .map(|command| ToolDetail::Command {
                command: tool_text::truncate_line(command, tool_text::TEXT_LIMIT),
                cwd: text("cwd")
                    .map(|cwd| tool_text::truncate_line(cwd, APPROVAL_PATH_LIMIT))
                    .or_else(|| match &tracked {
                        Some(ToolDetail::Command { cwd, .. }) => cwd.clone(),
                        _ => None,
                    }),
                output: None,
                exit_code: None,
                duration_ms: None,
                description: None,
                git_operation: None,
            })
            .or(tracked)
    };
    let reason = params
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|reason| !reason.is_empty())
        .map(|reason| tool_text::truncate_line(reason, tool_text::TEXT_LIMIT));
    let (escalations, omitted_escalations) = codex_escalations(params);
    ApprovalDetail {
        tool,
        reason,
        escalations,
        omitted_escalations,
        ..ApprovalDetail::default()
    }
    .into_option()
}

/// Input written into a terminal the Agent already has running, rather than a
/// new command. Older servers send no `kind` and mean `command`.
fn write_stdin(params: &Value) -> bool {
    params.get("kind").and_then(Value::as_str) == Some("writeStdin")
}

/// The access a decision would grant on top of the call itself.
fn codex_escalations(params: &Value) -> (Vec<ApprovalEscalation>, Option<u64>) {
    let mut escalations = Vec::new();
    let path = |value: &str| tool_text::truncate_line(value, APPROVAL_PATH_LIMIT);
    if write_stdin(params) {
        escalations.push(ApprovalEscalation::TerminalInput);
    }
    if let Some(context) = params
        .get("networkApprovalContext")
        .filter(|value| value.is_object())
    {
        escalations.push(ApprovalEscalation::Network {
            host: context
                .get("host")
                .and_then(Value::as_str)
                .filter(|host| !host.is_empty())
                .map(path),
            protocol: context
                .get("protocol")
                .and_then(Value::as_str)
                .map(|protocol| tool_text::truncate_line(protocol, 32)),
        });
    }
    if params
        .pointer("/additionalPermissions/network/enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        // Network access without a named host is the wider request, so it is
        // reported rather than dropped for lacking a detail.
        escalations.push(ApprovalEscalation::Network {
            host: None,
            protocol: None,
        });
    }
    for entry in params
        .pointer("/additionalPermissions/fileSystem/entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let write = match entry.get("access").and_then(Value::as_str) {
            Some("write") => true,
            Some("read") => false,
            // `deny` narrows the sandbox and grants nothing; anything else is
            // a mode this build does not understand, which is not a grant.
            _ => continue,
        };
        if let Some(named) = sandbox_path(entry.get("path")) {
            escalations.push(ApprovalEscalation::FileSystem {
                path: path(&named),
                write,
            });
        }
    }
    // The superseded flat arrays, still sent by servers that predate `entries`.
    for (key, write) in [("read", false), ("write", true)] {
        for value in params
            .pointer(&format!("/additionalPermissions/fileSystem/{key}"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            escalations.push(ApprovalEscalation::FileSystem {
                path: path(value),
                write,
            });
        }
    }
    if let Some(root) = params
        .get("grantRoot")
        .and_then(Value::as_str)
        .filter(|root| !root.is_empty())
    {
        escalations.push(ApprovalEscalation::WriteRoot { path: path(root) });
    }
    let omitted = escalations.len().saturating_sub(APPROVAL_ESCALATIONS_MAX) as u64;
    escalations.truncate(APPROVAL_ESCALATIONS_MAX);
    (escalations, (omitted > 0).then_some(omitted))
}

/// A sandbox entry's path as one readable string. The union covers a literal
/// path, a glob, and named roots whose meaning is the name itself.
fn sandbox_path(value: Option<&Value>) -> Option<String> {
    let value = value?;
    match value.get("type").and_then(Value::as_str) {
        Some("path") => value.get("path").and_then(Value::as_str).map(str::to_owned),
        Some("glob_pattern") => value
            .get("pattern")
            .and_then(Value::as_str)
            .map(str::to_owned),
        Some("special") => {
            let special = value.get("value")?;
            let kind = special.get("kind").and_then(Value::as_str)?;
            let named = special
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or(kind)
                .to_owned();
            Some(match special.get("subpath").and_then(Value::as_str) {
                Some(subpath) if !subpath.is_empty() => format!("{named}/{subpath}"),
                _ => named,
            })
        }
        // A bare string is what the superseded arrays hold.
        _ => value.as_str().map(str::to_owned),
    }
}

async fn announce_approval(
    session: &CodexSession,
    request: synchord_protocol::RpcRequest,
) -> PendingApproval {
    let turn_id = current_turn_id(session).await.unwrap_or_default();
    let detail = approval_detail(session, &request).await;
    let title = detail
        .as_ref()
        .and_then(|detail| match detail.tool.as_ref() {
            // The files are the title a patch approval never had.
            Some(ToolDetail::FileChanges { changes }) if !changes.is_empty() => {
                Some(file_change_title(changes))
            }
            Some(ToolDetail::Command { command, .. }) => Some(command.clone()),
            _ => None,
        })
        .or_else(|| {
            // Not the stdin case: there the text is the detail, and a title of
            // "y" would read as a command the user is allowing.
            (!write_stdin(&request.params))
                .then(|| {
                    request
                        .params
                        .get("reason")
                        .and_then(Value::as_str)
                        .filter(|reason| !reason.trim().is_empty())
                })
                .flatten()
                .map(str::to_owned)
        })
        .unwrap_or_else(|| {
            if request.method.contains("fileChange") {
                "Apply file changes"
            } else if write_stdin(&request.params) {
                "Send input to a running command"
            } else {
                "Run command"
            }
            .to_owned()
        });
    let decisions: Vec<String> = request
        .params
        .get("availableDecisions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let decisions = if decisions.is_empty() {
        vec![
            "accept".to_owned(),
            "acceptForSession".to_owned(),
            "decline".to_owned(),
        ]
    } else {
        decisions
    };
    let options: Vec<_> = decisions
        .iter()
        .map(|decision| ApprovalOption {
            option_id: decision.clone(),
            label: match decision.as_str() {
                "accept" => "Allow once",
                "acceptForSession" => "Allow for session",
                "decline" => "Deny",
                "cancel" => "Cancel",
                other => other,
            }
            .to_owned(),
        })
        .collect();
    let approval_id = ApprovalId::new();
    session
        .emit(
            Some(turn_id.clone()),
            SessionEventKind::ApprovalRequested {
                approval_id: approval_id.clone(),
                title: title.clone(),
                options: options.clone(),
                detail: detail.clone(),
            },
        )
        .await;
    PendingApproval {
        request_id: request.id,
        approval_id,
        turn_id,
        title,
        options,
        detail,
        decisions,
    }
}

async fn answer_approval(session: CodexSession, pending: PendingApproval) {
    let PendingApproval {
        request_id,
        approval_id,
        turn_id,
        title,
        options,
        detail,
        decisions,
    } = pending;
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
    {
        let mut pending = session.pending_permissions.lock().await;
        // The inbox can have announced this just before the host exited.
        // Register under the same lock the exit/close path drains, and never
        // display a late request from a thread which has already gone.
        if session.closing.load(Ordering::Relaxed) || !session.hold.host().running() {
            let _ = cancel_tx.send(());
        } else {
            pending.insert(approval_id.clone(), cancel_tx);
        }
    }

    let ask = session.desktop.call(
        "approval.request",
        serde_json::to_value(ApprovalRequest {
            session_id: session.id().await,
            turn_id,
            approval_id: approval_id.clone(),
            title,
            options,
            detail,
        })
        .expect("approval serializes"),
    );
    let selected = tokio::select! {
        // Biased so a cancel wins a tie. Refusing a tool call the user stopped
        // is the safe end of that race, and it is what ACP requires of a client
        // that has sent `session/cancel`; the same rule is applied here so the
        // two transports of one product do not answer differently.
        biased;
        _ = cancel_rx => {
            if let Err(error) = session
                .desktop
                .notify(
                    "approval.dismiss",
                    serde_json::to_value(synchord_protocol::ApprovalDismissNotification {
                        approval_id: approval_id.clone(),
                    })
                    .expect("approval dismiss notifications serialize"),
                )
                .await
            {
                eprintln!("failed to dismiss a cancelled Codex approval: {error}");
            }
            denial_decision(&decisions)
        }
        response = ask => response
            .ok()
            .and_then(|value| serde_json::from_value::<ApprovalResponse>(value).ok())
            .and_then(|response| response.option_id)
            .filter(|choice| decisions.contains(choice))
            .or_else(|| denial_decision(&decisions)),
    };
    session
        .pending_permissions
        .lock()
        .await
        .remove(&approval_id);
    // No decision the app-server offered denies this, so answering at all would
    // mean guessing -- and the only decisions left to guess from are the ones
    // that allow. An error answer refuses the tool call without selecting
    // anything, which is the fail-closed end of the same choice.
    match selected {
        Some(decision) => {
            let _ = session
                .rpc
                .respond_success(request_id, json!({"decision": decision}))
                .await;
        }
        None => {
            let _ = session
                .rpc
                .respond_error(
                    request_id,
                    INTERNAL_ERROR,
                    "Synchord has no answer for this approval and will not select an option that allows it",
                )
                .await;
        }
    }
}

/// The denial the app-server itself offered.
///
/// The user's own selection is validated against `decisions`; the fallback used
/// to bypass that check and answer `"cancel"`, which the default list this
/// function builds does not contain. Ordered most explicit first, and it never
/// returns a decision that is not in the offered set.
fn denial_decision(decisions: &[String]) -> Option<String> {
    ["decline", "reject", "deny", "cancel", "abort"]
        .into_iter()
        .find(|candidate| decisions.iter().any(|decision| decision == candidate))
        .map(str::to_owned)
}

async fn current_turn_id(session: &CodexSession) -> Option<TurnId> {
    session
        .current_turn
        .lock()
        .await
        .as_ref()
        .map(|active| active.synchord_id.clone())
}

/// The app-server every Codex conversation shares.
pub(crate) fn host_spec() -> HostSpec {
    let launch = crate::agent_registry::launch_for(AgentKind::Codex);
    HostSpec {
        key: "codex app-server".to_owned(),
        command: launch.command,
        args: launch.args.iter().map(|arg| (*arg).to_owned()).collect(),
        env: Vec::new(),
        cwd: None,
        initialize: json!({
            "clientInfo": {"name": "synchord", "title": "Synchord", "version": env!("CARGO_PKG_VERSION")},
            "capabilities": {"experimentalApi": true, "requestAttestation": false}
        }),
        lenient: true,
        initialized_notification: true,
        find_parents: true,
        classify: classify_initialize_error,
    }
}

/// Why the app-server did not initialize, from its error and the last lines
/// it wrote (`shared_host` waits briefly for them).
pub(crate) fn classify_initialize_error(
    source: String,
    stderr_tail: &[String],
) -> Box<dyn std::error::Error + Send + Sync> {
    if stderr_tail
        .iter()
        .any(|line| is_temporary_codex_state_error(line))
    {
        Box::new(CodexStateTemporarilyUnavailable)
    } else {
        format!("Codex initialize failed: {source}").into()
    }
}

fn is_temporary_codex_state_error(line: &str) -> bool {
    line.contains("failed to initialize sqlite state runtime")
        || line.contains("failed to initialize state runtime")
}

/// Say the Agent exited when the shared process ends, unless this
/// conversation closed first.
async fn monitor_host(session: CodexSession) {
    let mut exit = session.hold.host().exit();
    loop {
        let exited = *exit.borrow_and_update();
        if let Some(exit_code) = exited {
            if !session.closing.load(Ordering::Relaxed) {
                let turn_id = current_turn_id(&session).await;
                if session.turn_model.pending()
                    && let Some(turn_id) = &turn_id
                {
                    session
                        .finish_turn(turn_id, TurnStatus::Failed, "agent_exited".into())
                        .await;
                }
                session
                    .emit(turn_id, SessionEventKind::AgentExited { exit_code })
                    .await;
            }
            return;
        }
        tokio::select! {
            changed = exit.changed() => if changed.is_err() { return },
            _ = session.stopped.notified() => return,
        }
    }
}

/// A thread a launch opened on the shared process, let go of if the launch
/// fails before its conversation holds it.
struct OpenedThread {
    rpc: RpcClient,
    thread: Option<String>,
}

impl OpenedThread {
    fn keep(mut self) {
        self.thread = None;
    }
}

impl Drop for OpenedThread {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            let rpc = self.rpc.clone();
            tokio::spawn(async move {
                let _ = timeout(
                    Duration::from_secs(2),
                    rpc.call("thread/unsubscribe", json!({"threadId": thread})),
                )
                .await;
            });
        }
    }
}

/// Codex's token report as a context reading, or nothing.
///
/// What fills the window is the last model call: `last`. `total` adds up every
/// call of the thread, so it passed the window within one conversation of a few
/// tool calls, and the ring read full (reported 2026-09-25). Reasoning output
/// is dropped from the context after its turn, which is how Codex's own
/// `tokens_in_context_window` counts it.
///
/// `modelContextWindow` is absent until a model call has reported one, and a
/// window of zero would divide a ring by nothing. Both are refused rather than
/// filled in -- the wrapper Codex ships makes the same choice.
fn context_usage_event(params: &Value) -> Option<SessionEventKind> {
    let last = params.pointer("/tokenUsage/last")?;
    let used = last
        .get("totalTokens")
        .and_then(Value::as_u64)?
        .saturating_sub(
            last.get("reasoningOutputTokens")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        );
    let size = params
        .pointer("/tokenUsage/modelContextWindow")
        .and_then(Value::as_u64)
        .filter(|size| *size > 0)?;
    Some(SessionEventKind::ContextUsage { used, size })
}

fn count(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_u64)
        .map(format_number)
        .unwrap_or_else(|| "unavailable".to_owned())
}

fn format_number(value: u64) -> String {
    let chars: Vec<_> = value.to_string().chars().rev().collect();
    chars
        .chunks(3)
        .map(|chunk| chunk.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join(",")
        .chars()
        .rev()
        .collect()
}

fn format_duration(minutes: u64) -> String {
    if minutes.is_multiple_of(1_440) {
        format!("{} days", minutes / 1_440)
    } else if minutes.is_multiple_of(60) {
        format!("{} hours", minutes / 60)
    } else {
        format!("{minutes} minutes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_roots_extend_only_workspace_write_and_preserve_native_roots() {
        let directories = vec!["/extra".into()];
        let mut params = serde_json::Map::from_iter([(
            "sandboxPolicy".into(),
            json!({"type":"workspaceWrite","writableRoots":["/native"],"networkAccess":false}),
        )]);
        add_writable_roots(&mut params, &directories);
        add_writable_roots(&mut params, &directories);
        assert_eq!(
            params["sandboxPolicy"]["writableRoots"],
            json!(["/native", "/extra"])
        );
        assert_eq!(params["sandboxPolicy"]["networkAccess"], false);
        for policy in [
            json!({"type":"readOnly"}),
            json!({"type":"dangerFullAccess"}),
        ] {
            let mut params = serde_json::Map::from_iter([("sandboxPolicy".into(), policy.clone())]);
            add_writable_roots(&mut params, &directories);
            assert_eq!(params["sandboxPolicy"], policy);
        }
    }

    #[test]
    fn null_network_context_is_absent_and_a_host_does_not_hide_wider_network_access() {
        assert_eq!(
            codex_escalations(&json!({"networkApprovalContext": null})),
            (vec![], None)
        );
        let (access, omitted) = codex_escalations(&json!({
            "networkApprovalContext": {"host": "example.test", "protocol": "https"},
            "additionalPermissions": {"network": {"enabled": true}}
        }));
        assert!(omitted.is_none());
        assert_eq!(access.len(), 2);
        assert!(
            matches!(&access[0], ApprovalEscalation::Network { host: Some(host), .. } if host == "example.test")
        );
        assert!(matches!(
            &access[1],
            ApprovalEscalation::Network { host: None, .. }
        ));
    }

    #[test]
    fn parses_catalog_and_model_specific_efforts() {
        let models = parse_models(&json!({"data":[
            {"model":"gpt-b","displayName":"B","description":"secondary","hidden":false,"isDefault":false,"defaultReasoningEffort":"low","supportedReasoningEfforts":[{"reasoningEffort":"low","description":"fast"}]},
            {"model":"gpt-a","displayName":"A","description":"default","hidden":false,"isDefault":true,"defaultReasoningEffort":"medium","supportedReasoningEfforts":[{"reasoningEffort":"medium","description":"balanced"},{"reasoningEffort":"high","description":"deep"}]}
        ]}));
        assert_eq!(models[0].id, "gpt-b");
        let options =
            codex_config_options(&models, "gpt-a", "high", "plan", "agent", Speed::Standard)
                .unwrap();
        assert_eq!(options[1].choices.len(), 2);
        assert_eq!(
            options[2].current_value,
            SessionConfigValue::String("plan".to_owned())
        );
    }

    #[test]
    fn maps_codex_command_items_to_tools() {
        let event = codex_tool_event(&json!({"type":"commandExecution","id":"tool-1","command":"cargo test","status":"completed"}), true).unwrap();
        assert!(
            matches!(event, SessionEventKind::ToolCall { title, status: ToolCallStatus::Completed, .. } if title == "cargo test")
        );
    }

    fn policy(id: &str) -> serde_json::Map<String, Value> {
        codex_turn_policy(codex_permission(id).unwrap())
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect()
    }

    #[test]
    fn each_permission_sends_the_policy_codex_acp_sends() {
        let ask = policy("read-only");
        assert_eq!(ask["approvalPolicy"], "on-request");
        assert_eq!(ask["approvalsReviewer"], "user");
        assert_eq!(ask["sandboxPolicy"]["type"], "workspaceWrite");
        assert_eq!(ask["sandboxPolicy"]["networkAccess"], false);

        let auto = policy("agent");
        assert_eq!(auto["approvalPolicy"], "on-request");
        assert_eq!(auto["approvalsReviewer"], "auto_review");
        assert_eq!(auto["sandboxPolicy"]["type"], "workspaceWrite");

        let full = policy("agent-full-access");
        assert_eq!(full["approvalPolicy"], "never");
        assert_eq!(full["sandboxPolicy"]["type"], "dangerFullAccess");
        assert!(codex_permission("bypass").is_none());
        assert_eq!(CODEX_DEFAULT_PERMISSION, "agent-full-access");
    }

    /// A mode chosen at creation is applied or refused, never dropped.
    #[test]
    fn a_new_session_starts_with_the_permission_it_was_asked_for() {
        let fresh = initial_permission(None, None).unwrap();
        assert_eq!(fresh.mode, CODEX_DEFAULT_PERMISSION);
        assert!(!fresh.own);
        // The Desktop offers these at creation and reads the first as the default.
        assert_eq!(permission_choices()[0].value, CODEX_DEFAULT_PERMISSION);
        for mode in ["read-only", "agent", "agent-full-access"] {
            let asked = initial_permission(Some(mode.to_owned()), None).unwrap();
            assert_eq!(asked.mode, mode);
            assert!(asked.own);
        }
        let refused = initial_permission(Some("bypass".to_owned()), None)
            .err()
            .unwrap();
        assert!(
            refused.contains("unknown Codex permission mode"),
            "{refused}"
        );
    }

    /// A reopened conversation takes its saved Synchord posture. Without a
    /// recognized saved mode it asks, even if Codex reports wider access.
    #[test]
    fn a_reopened_session_takes_its_saved_permission() {
        let saved = |mode: &str| {
            let mut snapshot = crate::session::initial_session_snapshot(
                &SessionIdentity {
                    attached_to: None,
                    session_id: SessionId::new(),
                    workspace_root: synchord_protocol::WorkspaceRootId::new(),
                    native_session_id: None,
                    transport: synchord_protocol::SessionTransport::Native,
                    restored_snapshot: None,
                    allow_replacement: false,
                },
                crate::test_paths::agent_path("workspace"),
                Vec::new(),
                Vec::new(),
                crate::session::SessionCapabilities::default(),
            );
            snapshot.config_options = vec![SessionConfigOption {
                id: "permission_mode".to_owned(),
                name: "Permissions".to_owned(),
                description: None,
                category: None,
                current_value: SessionConfigValue::String(mode.to_owned()),
                choices: Vec::new(),
                change_behavior: SessionConfigChangeBehavior::Live,
            }];
            snapshot
        };
        for mode in ["agent-full-access", "agent", "read-only"] {
            let kept = initial_permission(None, Some(&saved(mode))).unwrap();
            assert_eq!(kept.mode, mode);
            assert!(kept.own, "{mode} is the conversation's own");
        }
        for native in ["cli-policy", "cli-full-access", "cli-always-approve"] {
            let reported = initial_permission(None, Some(&saved(native))).unwrap();
            assert!(!reported.own, "{native} is Codex's to report");
        }
        let mut unnamed = saved("agent-full-access");
        unnamed.config_options.clear();
        let fallback = initial_permission(None, Some(&unnamed)).unwrap();
        assert_eq!(fallback.mode, "read-only");
        assert!(fallback.own);
        // What is asked for now wins over what was saved.
        let asked =
            initial_permission(Some("read-only".to_owned()), Some(&saved("agent"))).unwrap();
        assert_eq!(asked.mode, "read-only");
    }

    fn catalog() -> Vec<CodexModel> {
        parse_models(&json!({"data": [
            {"model": "gpt-fast", "displayName": "Fast", "isDefault": true, "hidden": false,
             "defaultReasoningEffort": "medium",
             "supportedReasoningEfforts": [{"reasoningEffort": "medium"}],
             "additionalSpeedTiers": ["fast"], "inputModalities": ["text", "image"]},
            {"model": "gpt-tiered", "displayName": "Tiered", "hidden": false,
             "defaultReasoningEffort": "low",
             "supportedReasoningEfforts": [{"reasoningEffort": "low"}],
             "additionalSpeedTiers": [], "serviceTiers": [{"id": "fast", "name": "Fast", "description": ""}],
             "inputModalities": ["text"]},
            {"model": "gpt-plain", "displayName": "Plain", "hidden": false,
             "defaultReasoningEffort": "low",
             "supportedReasoningEfforts": [{"reasoningEffort": "low"}]}
        ]}))
    }

    #[test]
    fn the_catalog_says_which_models_offer_fast_mode_and_images() {
        let models = catalog();
        let find = |id: &str| models.iter().find(|model| model.id == id).unwrap();
        assert_eq!(
            find("gpt-fast").speeds.request_value(Speed::Fast),
            Some("fast")
        );
        assert_eq!(find("gpt-fast").supports_images, Some(true));
        assert_eq!(
            find("gpt-tiered").speeds.request_value(Speed::Fast),
            Some("fast")
        );
        assert_eq!(find("gpt-tiered").supports_images, Some(false));
        assert!(!find("gpt-plain").speeds.offered());
        assert_eq!(find("gpt-plain").supports_images, None);
        assert_eq!(model_image_input_support(&models, "not-listed"), None);
    }

    #[test]
    fn fast_mode_words_come_from_the_catalog_where_it_gives_them() {
        let described = ModelSpeeds::parse(&json!({
            "serviceTiers": [{"id": "priority", "name": "Fast",
                              "description": "2x speed, increased usage"}]
        }));
        let option = described.option(Speed::Standard).unwrap();
        assert_eq!(
            option.choices[1].description.as_deref(),
            Some("2x speed, increased usage")
        );
        assert_eq!(
            option.description.as_deref(),
            Some("2x speed, increased usage")
        );
        // An empty catalog description, and the older field alone, keep the
        // standing words.
        let silent = ModelSpeeds::parse(&json!({
            "serviceTiers": [{"id": "fast", "name": "Fast", "description": ""}]
        }));
        assert_eq!(
            silent.option(Speed::Standard).unwrap().choices[1]
                .description
                .as_deref(),
            Some("1.5x speed, increased usage")
        );
        let legacy = ModelSpeeds::parse(&json!({"additionalSpeedTiers": ["fast"]}));
        assert_eq!(
            legacy.option(Speed::Standard).unwrap().choices[1]
                .description
                .as_deref(),
            Some("1.5x speed, increased usage")
        );
    }

    #[test]
    fn permissions_are_offered_and_fast_mode_only_where_the_model_has_it() {
        let models = catalog();
        let ids = |model: &str| -> Vec<String> {
            codex_config_options(
                &models,
                model,
                if model == "gpt-fast" { "medium" } else { "low" },
                "default",
                "agent",
                Speed::Standard,
            )
            .unwrap()
            .into_iter()
            .map(|option| option.id)
            .collect()
        };
        assert_eq!(
            ids("gpt-fast"),
            [
                "model",
                "reasoning_effort",
                "mode",
                "permission_mode",
                "fast_mode"
            ]
        );
        assert_eq!(
            ids("gpt-plain"),
            ["model", "reasoning_effort", "mode", "permission_mode"]
        );
        let options = codex_config_options(
            &models,
            "gpt-fast",
            "medium",
            "default",
            "agent-full-access",
            Speed::Fast,
        )
        .unwrap();
        let permission = options
            .iter()
            .find(|option| option.id == "permission_mode")
            .unwrap();
        assert_eq!(permission.category.as_deref(), Some("mode"));
        assert_eq!(
            permission.current_value,
            SessionConfigValue::String("agent-full-access".into())
        );
        assert_eq!(permission.choices.len(), 3);
        let fast = options
            .iter()
            .find(|option| option.id == "fast_mode")
            .unwrap();
        assert_eq!(fast.current_value, SessionConfigValue::String("on".into()));
        assert!(
            codex_config_options(
                &models,
                "gpt-fast",
                "medium",
                "default",
                "yolo",
                Speed::Standard
            )
            .is_err()
        );
    }

    #[test]
    fn images_travel_as_data_urls_after_the_prompt() {
        let input = codex_input(
            "what is this?",
            &[crate::attachments::NativeImage {
                media_type: "image/png".to_owned(),
                data_base64: "iVBORw0KGgo=".to_owned(),
            }],
        );
        assert_eq!(input[0]["type"], "text");
        assert_eq!(input[0]["text"], "what is this?");
        assert_eq!(input[1]["type"], "image");
        assert_eq!(input[1]["url"], "data:image/png;base64,iVBORw0KGgo=");
        assert_eq!(codex_input("hi", &[]).as_array().unwrap().len(), 1);
    }

    #[test]
    fn review_commands_choose_what_codex_reviews() {
        assert_eq!(
            review_target("review", "").unwrap(),
            json!({"type": "uncommittedChanges"})
        );
        assert_eq!(
            review_target("review", " focus on error handling ").unwrap(),
            json!({"type": "custom", "instructions": "focus on error handling"})
        );
        assert_eq!(
            review_target("review-branch", "main").unwrap(),
            json!({"type": "baseBranch", "branch": "main"})
        );
        assert_eq!(
            review_target("review-commit", "abc123").unwrap(),
            json!({"type": "commit", "sha": "abc123", "title": null})
        );
        assert!(review_target("review-branch", "").is_err());
        assert!(review_target("review-commit", "  ").is_err());
        assert_eq!(command_argument("/review-branch   main  "), "main");
        assert_eq!(command_argument("/review"), "");
    }

    #[test]
    fn the_account_is_named_by_its_kind_and_plan_never_its_email() {
        let chatgpt = format_account(
            &json!({"account": {"type": "chatgpt", "email": "someone@example.com", "planType": "pro"}, "requiresOpenaiAuth": true}),
        );
        assert_eq!(chatgpt, "ChatGPT subscription (pro)");
        assert!(!chatgpt.contains('@'));
        assert_eq!(
            format_account(&json!({"account": {"type": "apiKey"}})),
            "OpenAI API key"
        );
        assert_eq!(
            format_account(&json!({"account": null, "requiresOpenaiAuth": true})),
            "Not signed in"
        );
        assert_eq!(format_account(&json!({})), "Not reported");
    }

    #[test]
    fn status_is_its_own_command_and_reviews_take_arguments() {
        let commands = codex_commands();
        let find = |name: &str| {
            commands
                .iter()
                .find(|command| command.name == name)
                .unwrap()
        };
        assert!(
            find("context").aliases.is_empty(),
            "/status no longer means /context"
        );
        assert_eq!(
            find("status").action,
            SessionCommandAction::ShowSessionContext
        );
        for review in ["review", "review-branch", "review-commit"] {
            assert_eq!(find(review).action, SessionCommandAction::Prompt);
        }
        assert_eq!(find("init").action, SessionCommandAction::Prompt);
        assert_eq!(
            find("permissions").action,
            SessionCommandAction::SetConfigOption {
                config_id: "permission_mode".to_owned()
            }
        );
    }

    /// `ThreadGoal` as Codex 0.155.1 reports it (a local measurement).
    #[test]
    fn a_codex_goal_keeps_its_usage_and_an_unknown_status_is_not_guessed() {
        let goal = codex_goal(&json!({
            "threadId": "t", "objective": "Ship", "status": "budgetLimited", "tokenBudget": 1000,
            "tokensUsed": 6, "timeUsedSeconds": 3, "createdAt": 1, "updatedAt": 2
        }))
        .unwrap();
        assert_eq!(
            goal,
            SessionGoal {
                objective: "Ship".to_owned(),
                status: GoalStatus::BudgetLimited,
                tokens_used: Some(6),
                token_budget: Some(1000),
                time_used_seconds: Some(3),
                percent_complete: None,
                current_work: None,
                next_work: None,
            }
        );
        assert_eq!(
            codex_goal(&json!({"objective": "x", "status": "usageLimited", "tokenBudget": null}))
                .unwrap()
                .token_budget,
            None
        );
        assert!(codex_goal(&json!({"objective": "Ship", "status": "archived"})).is_none());
        assert!(codex_goal(&json!({"status": "active"})).is_none());
    }

    /// The shape installed Codex 0.155.1 returned for a user `hooks.json`
    /// (a local measurement), trimmed to what the table reads.
    #[test]
    fn hooks_list_as_codex_reports_it_becomes_a_table_with_trust() {
        let value = json!({"data": [{
            "cwd": "/w",
            "hooks": [
                {"eventName": "preToolUse", "handlerType": "command", "command": "echo checked",
                 "matcher": "Bash", "timeoutSec": 30, "enabled": true, "trustStatus": "untrusted",
                 "source": "user", "sourcePath": "/home/u/.codex/hooks.json"},
                {"eventName": "stop", "handlerType": "command", "command": "notify-send done | tee log",
                 "matcher": null, "timeoutSec": 600, "enabled": true, "trustStatus": "trusted",
                 "source": "user", "sourcePath": "/home/u/.codex/hooks.json"}
            ],
            "warnings": ["failed to parse hooks config /w/.codex/hooks.json: EOF"],
            "errors": []
        }]});
        let text = format_codex_hooks(&value);
        assert!(
            text.contains("| preToolUse | Bash | echo checked | enabled | untrusted | 30 s |"),
            "{text}"
        );
        assert!(text.contains("notify-send done \\| tee log"), "{text}");
        assert_eq!(text.matches("/home/u/.codex/hooks.json (user)").count(), 1);
        assert!(text.contains("failed to parse hooks config"));
        assert!(
            format_codex_hooks(
                &json!({"data": [{"cwd": "/w", "hooks": [], "warnings": [], "errors": []}]})
            )
            .contains("no hooks")
        );
    }

    /// `/init` sends what the TUI sends, and the words it was typed as stay the
    /// transcript's. With an argument it is not an `/init` Codex knows.
    #[test]
    fn init_sends_the_tuis_agents_md_prompt() {
        let sent = codex_native_prompt("/init".to_owned()).unwrap();
        assert!(sent.starts_with("Generate a file named AGENTS.md"));
        assert!(sent.contains("do not overwrite or modify it"));
        assert_eq!(codex_native_prompt(" /init ".to_owned()).unwrap(), sent);
        assert!(codex_native_prompt("/init please".to_owned()).is_err());
        assert_eq!(
            codex_native_prompt("explain init".to_owned()).unwrap(),
            "explain init"
        );
    }

    fn detail_of(event: SessionEventKind) -> (ToolCallStatus, Option<ToolKind>, ToolDetail) {
        let SessionEventKind::ToolCall {
            status,
            kind,
            detail,
            ..
        } = event
        else {
            panic!("expected a tool call");
        };
        (status, kind, detail.expect("a detail"))
    }

    #[test]
    fn a_command_carries_what_ran_and_how_it_ended() {
        let started = codex_tool_event(
            &json!({"type":"commandExecution","id":"c1","command":"cargo test","cwd":"/w","status":"inProgress","aggregatedOutput":null,"exitCode":null,"durationMs":null}),
            false,
        )
        .unwrap();
        let (status, kind, detail) = detail_of(started);
        assert_eq!(status, ToolCallStatus::InProgress);
        assert_eq!(kind, Some(ToolKind::Execute));
        assert_eq!(
            detail,
            ToolDetail::Command {
                command: "cargo test".to_owned(),
                cwd: Some("/w".to_owned()),
                output: None,
                exit_code: None,
                duration_ms: None,
                description: None,
                git_operation: None,
            }
        );

        let finished = codex_tool_event(
            &json!({"type":"commandExecution","id":"c1","command":"cargo test","cwd":"/w","status":"failed","aggregatedOutput":"test failed\n","exitCode":101,"durationMs":2500}),
            true,
        )
        .unwrap();
        let (status, _, detail) = detail_of(finished);
        assert_eq!(status, ToolCallStatus::Failed);
        let ToolDetail::Command {
            output,
            exit_code,
            duration_ms,
            ..
        } = detail
        else {
            panic!("expected a command");
        };
        assert_eq!(output.unwrap().text, "test failed\n");
        assert_eq!(exit_code, Some(101));
        assert_eq!(duration_ms, Some(2500));
    }

    #[test]
    fn command_actions_classify_reads_and_searches_without_hiding_execution() {
        for (actions, expected_kind, expected_title) in [
            (
                json!([{"type":"read","command":"cat src/main.rs","name":"main.rs","path":"/w/src/main.rs"}]),
                ToolKind::Read,
                "main.rs",
            ),
            (
                json!([{"type":"listFiles","command":"ls","path":"/w/src"}]),
                ToolKind::Read,
                "/w/src",
            ),
            (
                json!([{"type":"search","command":"rg TODO","query":"TODO","path":"/w"}]),
                ToolKind::Search,
                "TODO",
            ),
            (
                json!([{"type":"listFiles","path":null},{"type":"unknown","command":"make"}]),
                ToolKind::Execute,
                "full command",
            ),
            (
                json!([{"type":"read","name":"README"},{"type":"unknown","command":"make"}]),
                ToolKind::Execute,
                "full command",
            ),
            (json!([]), ToolKind::Execute, "full command"),
            // One unclassified command is titled as Codex unwrapped it.
            (
                json!([{"type":"unknown","command":"echo hi && exit 3"}]),
                ToolKind::Execute,
                "echo hi && exit 3",
            ),
            (
                json!([{"type":"unknown","command":"  "}]),
                ToolKind::Execute,
                "full command",
            ),
            (
                json!([{"type":"unknown","command":"make"},{"type":"unknown","command":"make test"}]),
                ToolKind::Execute,
                "full command",
            ),
        ] {
            let item = json!({"type":"commandExecution","id":"cmd","command":"full command","commandActions":actions});
            let event = codex_tool_event(&item, false).unwrap();
            let SessionEventKind::ToolCall {
                title,
                kind,
                detail,
                ..
            } = event
            else {
                panic!("command")
            };
            assert_eq!(kind, Some(expected_kind));
            assert_eq!(title, expected_title);
            assert!(
                matches!(detail, Some(ToolDetail::Command { command, .. }) if command == "full command")
            );
        }
    }

    #[test]
    fn a_declined_command_is_cancelled_not_failed() {
        let declined = codex_tool_event(
            &json!({"type":"commandExecution","id":"c2","command":"rm -rf target","status":"declined"}),
            true,
        )
        .unwrap();
        assert_eq!(detail_of(declined).0, ToolCallStatus::Cancelled);
    }

    #[test]
    fn long_command_output_is_bounded_before_it_is_journaled() {
        let output = format!("BEGIN{}FINAL ERROR", "line\n".repeat(20_000));
        let finished = codex_tool_event(
            &json!({"type":"commandExecution","id":"c3","command":"make","status":"completed","aggregatedOutput":output,"exitCode":0}),
            true,
        )
        .unwrap();
        let ToolDetail::Command { output, .. } = detail_of(finished).2 else {
            panic!("expected a command");
        };
        let output = output.unwrap();
        assert!(output.text.len() <= tool_text::COMMAND_OUTPUT_LIMIT + 8);
        assert!(output.text.starts_with("BEGIN"));
        assert!(output.text.ends_with("FINAL ERROR"));
        assert!(output.omitted_bytes.unwrap() > 0);
    }

    #[test]
    fn a_file_change_lists_every_file_with_its_diff() {
        let event = codex_tool_event(
            &json!({"type":"fileChange","id":"f1","status":"completed","changes":[
                {"path":"/w/src/new.rs","kind":{"type":"add"},"diff":"+fn main() {}\n"},
                {"path":"/w/src/lib.rs","kind":{"type":"update","move_path":null},"diff":"@@ -1 +1 @@\n-a\n+b\n"},
                {"path":"/w/old.rs","kind":{"type":"update","move_path":"/w/moved.rs"},"diff":""},
                {"path":"/w/gone.rs","kind":{"type":"delete"},"diff":"-x\n"}
            ]}),
            true,
        )
        .unwrap();
        let SessionEventKind::ToolCall { title, .. } = &event else {
            panic!("expected a tool call");
        };
        assert_eq!(title, "new.rs, lib.rs, old.rs +1");
        let (status, kind, detail) = detail_of(event);
        assert_eq!(status, ToolCallStatus::Completed);
        assert_eq!(kind, Some(ToolKind::Edit));
        let ToolDetail::FileChanges { changes } = detail else {
            panic!("expected file changes");
        };
        let kinds: Vec<_> = changes.iter().map(|change| change.change).collect();
        assert_eq!(
            kinds,
            [
                FileChangeKind::Added,
                FileChangeKind::Modified,
                FileChangeKind::Moved,
                FileChangeKind::Deleted
            ]
        );
        assert_eq!(
            changes[1].diff.as_ref().unwrap().text,
            "@@ -1 +1 @@\n-a\n+b\n"
        );
        assert_eq!(changes[2].move_path.as_deref(), Some("/w/moved.rs"));
        assert!(changes[2].diff.is_none(), "an empty diff is not a diff");
    }

    #[test]
    fn diffs_past_the_budget_keep_their_size_and_lose_their_text() {
        let big = "+".repeat(tool_text::FILE_DIFF_LIMIT);
        let files: Vec<_> = (0..6)
            .map(|index| json!({"path":format!("/w/{index}.rs"),"kind":{"type":"add"},"diff":big}))
            .collect();
        let changes = codex_file_changes(Some(&Value::Array(files)));
        let kept: usize = changes
            .iter()
            .map(|change| change.diff.as_ref().unwrap().text.len())
            .sum();
        assert_eq!(kept, tool_text::FILE_DIFF_BUDGET);
        let last = changes[5].diff.as_ref().unwrap();
        assert!(last.text.is_empty());
        assert_eq!(last.omitted_bytes, Some(tool_text::FILE_DIFF_LIMIT as u64));
    }

    #[test]
    fn an_mcp_call_keeps_its_arguments_result_and_error() {
        let event = codex_tool_event(
            &json!({"type":"mcpToolCall","id":"m1","server":"docs","tool":"search","status":"completed",
                "arguments":{"q":"tokio"},
                "result":{"content":[{"type":"text","text":"3 hits"},{"type":"image","data":"…"}],"structuredContent":null},
                "error":null}),
            true,
        )
        .unwrap();
        let (_, kind, detail) = detail_of(event);
        assert_eq!(kind, Some(ToolKind::Mcp));
        let ToolDetail::Mcp {
            server,
            tool,
            arguments,
            result,
            error,
            ..
        } = detail
        else {
            panic!("expected an MCP call");
        };
        assert_eq!((server.as_str(), tool.as_str()), ("docs", "search"));
        assert_eq!(arguments.unwrap().text, "{\n  \"q\": \"tokio\"\n}");
        assert_eq!(result.unwrap().text, "3 hits");
        assert!(error.is_none());
    }

    #[test]
    fn a_web_search_is_titled_by_what_it_looked_for() {
        let search = codex_tool_event(
            &json!({"type":"webSearch","id":"w1","query":"tauri drag drop","action":{"type":"search","query":"tauri drag drop"}}),
            true,
        )
        .unwrap();
        let SessionEventKind::ToolCall { title, kind, .. } = search else {
            panic!("expected a tool call");
        };
        assert_eq!(title, "tauri drag drop");
        assert_eq!(kind, Some(ToolKind::Search));
        let (title, kind) = web_search_title(
            &json!({"type":"webSearch","id":"w2","query":"","action":{"type":"open_page","url":"https://tauri.app"}}),
        );
        assert_eq!(
            (title.as_str(), kind),
            ("https://tauri.app", ToolKind::Fetch)
        );
    }

    #[test]
    fn a_structured_plan_becomes_a_plan_update() {
        let event = codex_plan_event(&json!({
            "threadId":"t","turnId":"u","explanation":"  Start with the adapter  ",
            "plan":[
                {"step":"Read the adapter","status":"completed"},
                {"step":"Map the items","status":"inProgress"},
                {"step":"  ","status":"pending"},
                {"step":"Write the tests","status":"pending"}
            ]
        }))
        .unwrap();
        let SessionEventKind::PlanUpdated {
            entries,
            explanation,
        } = event
        else {
            panic!("expected a plan update");
        };
        assert_eq!(explanation.as_deref(), Some("Start with the adapter"));
        let statuses: Vec<_> = entries.iter().map(|entry| entry.status).collect();
        assert_eq!(
            statuses,
            [
                PlanEntryStatus::Completed,
                PlanEntryStatus::InProgress,
                PlanEntryStatus::Pending
            ],
            "a blank step is dropped"
        );
    }

    #[test]
    fn a_prose_plan_from_an_older_app_server_stays_visible() {
        let event = codex_plan_event(&json!({"plan":"1. do it"})).unwrap();
        assert!(
            matches!(event, SessionEventKind::AgentThoughtChunk { text } if text.contains("do it"))
        );
        assert!(codex_plan_event(&json!({"plan":null})).is_none());
    }

    #[test]
    fn formats_numbers_and_windows() {
        assert_eq!(format_number(1_234_567), "1,234,567");
        assert_eq!(format_duration(10_080), "7 days");
    }

    #[test]
    fn an_unanswered_approval_denies_with_a_decision_codex_offered() {
        let offered = |values: &[&str]| {
            values
                .iter()
                .map(|value| (*value).to_owned())
                .collect::<Vec<_>>()
        };

        // The default list this adapter builds when the app-server sends no
        // `availableDecisions` has no "cancel" in it, which is what the old
        // fallback answered.
        assert_eq!(
            denial_decision(&offered(&["accept", "acceptForSession", "decline"])).as_deref(),
            Some("decline")
        );
        assert_eq!(
            denial_decision(&offered(&["accept", "cancel"])).as_deref(),
            Some("cancel")
        );
        // Most explicit denial first, so a set offering both is answered with
        // the one that refuses rather than the one that abandons.
        assert_eq!(
            denial_decision(&offered(&["cancel", "decline"])).as_deref(),
            Some("decline")
        );
        // Nothing offered denies: the caller answers with an RPC error rather
        // than selecting from the decisions that remain, which all allow.
        assert_eq!(
            denial_decision(&offered(&["accept", "acceptForSession"])),
            None
        );
        assert_eq!(denial_decision(&[]), None);
    }

    #[test]
    fn classifies_only_the_observed_temporary_codex_state_failure() {
        assert!(is_temporary_codex_state_error(
            "Error: failed to initialize sqlite state runtime under /agent-owned/codex-home"
        ));
        assert!(is_temporary_codex_state_error(
            "failed to initialize state runtime at /agent-owned/codex-home"
        ));
        assert!(!is_temporary_codex_state_error(
            "failed to load plugin: missing or invalid plugin.json"
        ));
        assert!(!is_temporary_codex_state_error("authentication required"));
    }
}

#[cfg(test)]
mod codex_context_usage_tests {
    use super::*;

    #[test]
    fn the_last_call_fills_the_window_not_the_threads_total() {
        // Five tool calls into a conversation: the thread's total is past the
        // window, while the last call holds 41k of it, 1k of which was
        // reasoning that the next call no longer carries.
        let params = json!({"tokenUsage": {
            "total": {"totalTokens": 410_000, "inputTokens": 400_000, "outputTokens": 10_000},
            "last": {"totalTokens": 42_000, "inputTokens": 40_000, "outputTokens": 2_000,
                     "reasoningOutputTokens": 1_000},
            "modelContextWindow": 272_000
        }});
        assert_eq!(
            context_usage_event(&params),
            Some(SessionEventKind::ContextUsage {
                used: 41_000,
                size: 272_000
            })
        );
    }

    #[test]
    fn no_window_is_no_reading_rather_than_a_guess() {
        // `modelContextWindow` is absent until a model call has reported one.
        // `/context` says "unavailable" for exactly this case; a control cannot
        // say that, so it says nothing.
        assert_eq!(
            context_usage_event(&json!({"tokenUsage": {"last": {"totalTokens": 41_000}}})),
            None
        );
        assert_eq!(
            context_usage_event(
                &json!({"tokenUsage": {"last": {"totalTokens": 1}, "modelContextWindow": 0}})
            ),
            None
        );
        // A thread total alone is not an occupancy.
        assert_eq!(
            context_usage_event(&json!({"tokenUsage": {
                "total": {"totalTokens": 41_000}, "modelContextWindow": 272_000
            }})),
            None
        );
        assert_eq!(
            context_usage_event(&json!({"tokenUsage": {"modelContextWindow": 272_000}})),
            None
        );
    }
}
