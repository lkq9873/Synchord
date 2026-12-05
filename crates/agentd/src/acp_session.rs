mod relocation;
pub(crate) use relocation::relocate_native;
mod composer_shell;
mod context;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use synchord_protocol::{
    AgentImplementation, AgentKind, AgentPath, ApprovalDetail, ApprovalId, ApprovalOption,
    ApprovalRequest, ApprovalResponse, FileChangeKind, ListSubagentsResponse, METHOD_NOT_FOUND,
    ReadSubagentResponse, ResidentSession, RpcClient, RpcInbound, RpcRequest, RpcTransportError,
    SessionCommand, SessionCommandAction, SessionConfigChangeBehavior, SessionConfigChoice,
    SessionConfigOption, SessionConfigValue, SessionEventKind, SessionId, SessionSnapshot,
    SessionTask, ToolCallId, ToolCallStatus, ToolDetail, ToolFileChange, ToolKind, ToolText,
    TurnId, TurnOrigin, TurnStatus,
};
use tokio::sync::Mutex;
use tokio::time::{sleep, timeout};

use crate::agent_registry::{launch_for, resolve_executable};
use crate::event_journal::EventJournal;
use crate::session::{SessionIdentity, replacement_offer, slash_command_name};
use crate::shared_host::{Hold, HostSpec, SharedHost};
use crate::team::{LeadLaunch, mcp::TeamMcp};
use crate::tool_text;

pub(crate) mod grok_agents;
mod grok_approval;
pub(crate) use grok_approval::{
    GROK_APPROVAL_ASK, GROK_APPROVAL_AUTO, GROK_ASKING_PERMISSION_MODE, GROK_ASKING_SETUP_PROMPT,
    GROK_AUTO_APPROVE_PERMISSION_MODE, GROK_AUTO_SETUP_PROMPT, GROK_PERMISSION_MODES,
    approval_for_launch, grok_approval_option, grok_approval_prompt, grok_permission_choices,
    grok_permission_flag, grok_permission_option, grok_sandbox_profile,
    resolve_grok_permission_mode, session_auto_mode,
};
mod grok_compact;
mod grok_controls;
mod grok_fs;
pub(crate) mod grok_import;
mod grok_interject;
pub(crate) mod grok_maintenance;
mod grok_media;
pub(crate) mod grok_memory;
mod grok_oauth;
pub(crate) mod grok_permissions;
mod grok_plan;
pub(crate) mod grok_privacy;
mod grok_prompts;
mod grok_questions;
mod grok_rewind;
mod grok_roster;
pub(crate) mod grok_settings;
mod grok_side;
pub(crate) mod grok_subagents;
mod grok_tasks;
pub(crate) mod grok_toml;
mod grok_trust;
mod grok_turn_model;
mod grok_usage;
mod grok_workflows;

/// Said once when this open conversation's Grok history is deleted, and
/// returned for every later message. Kept as one fixed sentence so the
/// desktop can translate it.
const HISTORY_DELETED: &str = "This Grok Build conversation was deleted from Grok Build's own history. Synchord kept this transcript and will not send it another message.";

#[derive(Clone)]
pub struct AcpSession {
    acp: RpcClient,
    acp_session_id: Arc<str>,
    agent: AgentImplementation,
    snapshot: Arc<Mutex<SessionSnapshot>>,
    event_delivery: Arc<Mutex<()>>,
    current_turn: Arc<Mutex<Option<TurnId>>>,
    turn_model: Arc<crate::turn_model::Restoration>,
    cancel_requested: Arc<Mutex<Option<TurnId>>>,
    active_tools: Arc<Mutex<HashMap<ToolCallId, String>>>,
    /// The turn each tool call began in and its last title, so a command Grok
    /// moved to the background reports into that turn, under its name, after
    /// the turn ended.
    tool_owners: Arc<Mutex<HashMap<ToolCallId, (TurnId, String)>>>,
    /// What Grok's running Imagine calls were asked for (`grok_media`).
    grok_media_prompts: Arc<Mutex<grok_media::MediaPrompts>>,
    grok_prompts: Arc<Mutex<GrokPrompts>>,
    /// Prompt token totals observed on this process (`grok_usage`).
    grok_spend: Arc<Mutex<grok_usage::Spend>>,
    /// Grok's background commands, for the task strip (`grok_tasks`).
    grok_tasks: Arc<Mutex<Vec<SessionTask>>>,
    /// Grok's workflow runs, for the task strip (`grok_workflows`).
    grok_runs: Arc<Mutex<grok_workflows::Runs>>,
    /// Child sessions this conversation spawned (`grok_subagents`).
    grok_subagents: Arc<Mutex<grok_subagents::Children>>,
    /// Grok's goal as last journaled, and its schedules (`grok_controls`).
    grok_controls: Arc<Mutex<grok_controls::Controls>>,
    /// The `/btw` side conversation open on this one (`grok_side`).
    grok_side: crate::side_questions::SideQuestions,
    /// Synchord's desktop tools (the browser; other apps' windows on
    /// Windows), each given to the session as an MCP server of its own.
    desktop_mcp: Option<crate::desktop_mcp::DesktopMcp>,
    team: Option<TeamMcp>,
    /// Its hold on the process it shares with others of its mode, and of its
    /// folder where the process may be confined to one.
    hold: Arc<Hold>,
    closing: Arc<AtomicBool>,
    /// Whether this conversation has let go of the host: once only.
    released: Arc<AtomicBool>,
    /// Ends the host monitor when the conversation closes.
    stopped: Arc<tokio::sync::Notify>,
    /// Set once this open Grok conversation's own history was deleted.
    /// Later messages are refused here. On 1.0.46 a later `session/prompt`
    /// on that process answers invalid params and does not write the
    /// directory back.
    history_deleted: Arc<AtomicBool>,
    /// Set while `/always-approve on|off` is in flight, so its
    /// `turn_completed` is not journaled as an unknown event. The reader
    /// clears it when that notification arrives.
    grok_policy_prompt: Arc<AtomicBool>,
    /// Announcement ids already emitted for this live conversation. A repeat
    /// of the same id, including the copies a shared process delivers to
    /// every session, is not a second notice.
    grok_seen_announcements: Arc<Mutex<HashSet<String>>>,
    desktop: RpcClient,
    inputs: crate::user_input::Inputs,
    /// The account catalog. 1.0.62 replaces the partial list from
    /// `session/new` when `_x.ai/models/update` arrives (`grok_catalog`).
    grok_models: Arc<Mutex<Vec<GrokModelConfig>>>,
    image_prompt_supported: bool,
    /// Images sent as embedded resources, for an Agent that reads them so
    /// without advertising image prompts.
    images_as_resources: bool,
    steering_supported: bool,
    event_journal: EventJournal,
    pending_permissions: crate::session::PendingPermissions,
}

/// Grok runs one prompt at a time from its own queue and names each one in
/// `_x.ai/queue/changed`: the prompts Synchord sends, and those Grok begins
/// itself when a background task or subagent finishes.
#[derive(Default)]
struct GrokPrompts {
    /// The prompt the turn Synchord started runs under, once the queue names it.
    user: Option<(TurnId, String)>,
    /// A prompt Grok began itself, and the turn that shows it.
    agent: Option<(TurnId, String)>,
    /// The prompts Grok last reported finished, with their stop reasons.
    ended: VecDeque<(String, String)>,
}

impl GrokPrompts {
    fn stop_reason(&self, prompt_id: &str) -> Option<&str> {
        self.ended
            .iter()
            .find(|(ended, _)| ended == prompt_id)
            .map(|(_, stop_reason)| stop_reason.as_str())
    }
}

/// Finished prompts remembered at most; a turn looks back one or two.
const GROK_PROMPTS_ENDED_KEPT: usize = 16;
/// How long a turn's end waits for Grok's own report that its prompt finished.
const GROK_PROMPT_REPORT_WAIT: Duration = Duration::from_secs(1);
/// How long an announced title waits for Grok's record to hold it: two
/// seconds in all.
const GROK_TITLE_RECORD_READS: usize = 10;
const GROK_TITLE_RECORD_WAIT: Duration = Duration::from_millis(200);

#[derive(Clone, Debug, Eq, PartialEq)]
struct GrokModelConfig {
    id: String,
    name: String,
    description: Option<String>,
    reasoning_effort: String,
    reasoning_efforts: Vec<SessionConfigChoice>,
    /// Sizes `_meta.contextWindows` listed. Empty unless there are at least two:
    /// a single size is not a choice (Grok Build 1.0.46).
    context_windows: Vec<u64>,
    /// `_meta.totalContextTokens` when it is one of the sizes. On a fresh
    /// session this is the window in use. After a selection it stays the
    /// model's default; the selection is `reported_context_window`.
    default_context_window: Option<u64>,
    /// `_meta.contextWindow` when it is one of the sizes. `session/load` of a
    /// session set to 500000 reported this as 500000 while `totalContextTokens`
    /// stayed 256000.
    reported_context_window: Option<u64>,
}

/// Token counts Grok accepts for `session/set_model`'s `_meta.contextWindow`.
/// A JSON number is the measured shape; `"256k"` and a size outside the list
/// were rejected (1.0.46).
fn grok_context_from_meta(meta: &Value) -> (Vec<u64>, Option<u64>, Option<u64>) {
    let mut windows = Vec::new();
    if let Some(list) = meta.get("contextWindows").and_then(Value::as_array) {
        for value in list {
            let Some(window) = positive_u64(value) else {
                continue;
            };
            if !windows.contains(&window) {
                windows.push(window);
            }
        }
    }
    if windows.len() < 2 {
        return (Vec::new(), None, None);
    }
    let listed = |value: Option<&Value>| {
        value
            .and_then(positive_u64)
            .filter(|window| windows.contains(window))
    };
    let default_window =
        listed(meta.get("totalContextTokens")).or_else(|| windows.first().copied());
    let reported_window = listed(meta.get("contextWindow"));
    (windows, default_window, reported_window)
}

fn positive_u64(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_i64().and_then(|number| u64::try_from(number).ok()))
        .filter(|number| *number > 0)
}

fn context_window_label(tokens: u64) -> String {
    if tokens.is_multiple_of(1000) {
        format!("{}k", tokens / 1000)
    } else {
        tokens.to_string()
    }
}

/// The size to show. A requested size the model lists wins; otherwise the
/// model's default (`totalContextTokens`), otherwise the first listed size.
fn chosen_context_window(model: &GrokModelConfig, requested: Option<u64>) -> Option<u64> {
    if model.context_windows.len() < 2 {
        return None;
    }
    requested
        .filter(|window| model.context_windows.contains(window))
        .or(model.default_context_window)
        .filter(|window| model.context_windows.contains(window))
        .or_else(|| model.context_windows.first().copied())
}

/// `_meta` for `session/set_model`. `contextWindow` is a JSON number.
/// `autoCompactThresholdPercent` is not sent: putting 70 there left the
/// reported threshold at 80 (1.0.46).
fn grok_set_model_meta(effort: &str, context_window: Option<u64>) -> Value {
    let mut meta = serde_json::Map::new();
    if !effort.is_empty() {
        meta.insert(
            "reasoningEffort".to_owned(),
            Value::String(effort.to_owned()),
        );
    }
    if let Some(window) = context_window {
        meta.insert("contextWindow".to_owned(), json!(window));
    }
    Value::Object(meta)
}

const GROK_ASKING_SETUP_TIMEOUT: Duration = Duration::from_secs(20);

fn restored_grok_permission_mode(snapshot: Option<&SessionSnapshot>) -> Option<&str> {
    config_string_value(&snapshot?.config_options, "permission_mode")
        .or(Some(GROK_ASKING_PERMISSION_MODE))
}

/// Refused rather than ignored: a caller that asks for a permission mode an
/// Agent has no launch flag for must not be told it got one.
pub(crate) fn validated_permission_mode(
    agent_kind: AgentKind,
    requested: Option<&str>,
) -> Result<Option<String>, String> {
    match (agent_kind, requested) {
        (_, None) => Ok(None),
        (AgentKind::Grok, Some(mode))
            if GROK_PERMISSION_MODES
                .iter()
                .any(|(value, ..)| *value == mode) =>
        {
            Ok(Some(mode.to_owned()))
        }
        (AgentKind::Grok, Some(mode)) => Err(format!("unknown Grok permission mode: {mode}")),
        _ => Err("this Agent has no launch permission mode".to_owned()),
    }
}

/// Web search and fetch for this conversation. The flag is fixed per process
/// (`--disable-web-search` before `agent`), so a live change is refused.
/// Not a composer mode id: the lead puts the choice on the new conversation.
fn grok_web_search_option(enabled: bool) -> SessionConfigOption {
    SessionConfigOption {
        id: "web_search".to_owned(),
        name: "Web search".to_owned(),
        description: Some(
            "Search and fetch the web in this conversation. Chosen when it starts. Off starts a process without those tools."
                .to_owned(),
        ),
        category: None,
        current_value: SessionConfigValue::Boolean(enabled),
        choices: Vec::new(),
        change_behavior: SessionConfigChangeBehavior::NewSession,
    }
}

/// `false` is Grok's `--disable-web-search`. Another Agent has no such
/// switch, so refusing it is not the same as leaving search on. Omitted
/// and true are left for the caller.
pub(crate) fn validated_web_search(
    agent_kind: AgentKind,
    requested: Option<bool>,
) -> Result<Option<bool>, String> {
    match (agent_kind, requested) {
        (AgentKind::Grok, requested) => Ok(requested),
        (_, None | Some(true)) => Ok(requested),
        _ => Err("this Agent has no web search switch".to_owned()),
    }
}

/// Requested wins. A reopen passes nothing and reads the saved boolean.
/// An old snapshot with no boolean stays on.
fn grok_web_search_enabled(requested: Option<bool>, restored: Option<bool>) -> bool {
    requested.or(restored).unwrap_or(true)
}

fn restored_grok_web_search(snapshot: Option<&SessionSnapshot>) -> Option<bool> {
    config_bool_value(&snapshot?.config_options, "web_search")
}

/// The plugin root for this conversation. A live change is refused: Grok
/// binds the directory when the session starts, and a new process does not
/// remember it. Not a composer mode id.
fn grok_plugin_dir_option(dir: &str) -> SessionConfigOption {
    SessionConfigOption {
        id: "plugin_dir".to_owned(),
        name: "Plugin directory".to_owned(),
        description: Some(
            "Plugins from this directory for this conversation. Chosen when it starts. That directory's hooks and MCP servers are trusted."
                .to_owned(),
        ),
        category: None,
        current_value: SessionConfigValue::String(dir.to_owned()),
        choices: Vec::new(),
        change_behavior: SessionConfigChangeBehavior::NewSession,
    }
}

/// An absolute directory is Grok's `_meta.pluginDirs` and Claude Code's
/// `--plugin-dir`. Another Agent has no such session field. Omitted stays
/// omitted.
pub(crate) fn validated_plugin_dir(
    agent_kind: AgentKind,
    requested: Option<&AgentPath>,
) -> Result<Option<String>, String> {
    let Some(path) = requested else {
        return Ok(None);
    };
    if path.as_str().chars().any(char::is_control) {
        return Err("plugin directory cannot contain control characters".into());
    }
    match agent_kind {
        AgentKind::Grok | AgentKind::Claude => Ok(Some(path.as_str().to_owned())),
        _ => Err("this Agent has no per-conversation plugin directory".into()),
    }
}

/// Requested wins. A reopen passes nothing and reads the saved path. A path
/// that is no longer absolute is not sent.
/// What a Grok Build that loads no plugin folder is told of at a start. 2.x
/// takes `--plugin-dir` and `pluginDirs` and loads nothing from either, and
/// its answer to `initialize` says so; 1.x's says that it loads them (1.0.97
/// and 2.0.6).
const PLUGIN_DIR_NOT_LOADED: &str = "Grok Build 2.x does not load a plugin folder for one conversation. Start the conversation without it, and add what it needs to Grok Build itself.";

fn loads_plugin_dirs(initialized: &Value) -> bool {
    initialized.pointer("/_meta/x.ai~1pluginDirs") != Some(&Value::Bool(false))
}

/// What a conversation that was started with one is told, on a Grok Build that
/// does not load it: it goes on without.
fn plugin_dir_left_out(dir: &str) -> String {
    format!(
        "Grok Build 2.x does not load a plugin folder for one conversation, so this one goes on without {dir}: its skills, hooks and MCP servers are not there."
    )
}

fn resolved_grok_plugin_dir(requested: Option<String>, restored: Option<String>) -> Option<String> {
    requested
        .or(restored)
        .filter(|path| !path.chars().any(char::is_control) && AgentPath::new(path).is_ok())
}

fn restored_grok_plugin_dir(snapshot: Option<&SessionSnapshot>) -> Option<String> {
    config_string_value(&snapshot?.config_options, "plugin_dir").map(str::to_owned)
}

fn restored_grok_agent_profile(snapshot: Option<&SessionSnapshot>) -> Option<String> {
    config_string_value(&snapshot?.config_options, grok_agents::OPTION_ID)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

/// Tool calls whose turn is remembered at most; older ones rarely report again.
const TOOL_OWNERS_KEPT: usize = 512;

/// Grok's session modes as 1.0.40 switches them with `session/set_mode`
/// (measured against a loopback model): Plan, and back to the
/// default. The model can also enter and leave Plan itself.
const GROK_MODES: [(&str, &str); 2] = [("default", "Default"), ("plan", "Plan")];

fn grok_mode_option(mode: &str) -> SessionConfigOption {
    SessionConfigOption {
        id: "mode".to_owned(),
        name: "Mode".to_owned(),
        description: Some(
            "Default building, or Plan. Plan refuses file edits other than its plan file. A shell command can still run.".to_owned(),
        ),
        category: Some("mode".to_owned()),
        current_value: SessionConfigValue::String(mode.to_owned()),
        choices: GROK_MODES
            .iter()
            .map(|(value, name)| SessionConfigChoice {
                value: (*value).to_owned(),
                name: (*name).to_owned(),
                description: None,
            })
            .collect(),
        change_behavior: SessionConfigChangeBehavior::Live,
    }
}

/// Grok's own list of its options, with the ones only Synchord keeps as
/// `current` has them: the permission mode its process was started in, ask
/// or auto on that sandbox, web search, and Plan. Grok 1.0.46 sends its
/// list after every model change (`config_option_update`: the model and the
/// effort), and taking that for the whole took both away -- the composer
/// lost them, and a conversation created with a model could not start
/// afresh once its folder was trusted.
fn with_synchord_grok_options(
    mut reported: Vec<SessionConfigOption>,
    current: &[SessionConfigOption],
    models: &[GrokModelConfig],
) -> Vec<SessionConfigOption> {
    // `context_window` is Synchord's. Grok's own `config_option_update` lists
    // the model and the effort only, so taking that list whole would drop the
    // window the same way it used to drop permission mode and Plan.
    for id in [
        "permission_mode",
        "approval",
        "web_search",
        "plugin_dir",
        "agent_profile",
        "mode",
        "context_window",
    ] {
        if reported.iter().any(|option| option.id == id) {
            continue;
        }
        let Some(kept) = current.iter().find(|option| option.id == id) else {
            continue;
        };
        if id == "context_window" {
            if let Some(option) = context_window_for_model(kept, &reported, models) {
                reported.push(option);
            }
            continue;
        }
        reported.push(kept.clone());
    }
    reported
}

/// Keep the window when the model Grok just named still lists it. A model
/// with no choice loses the option. An empty catalogue (a test, or a notice
/// that arrived before the models were known) keeps what the conversation had.
fn context_window_for_model(
    kept: &SessionConfigOption,
    reported: &[SessionConfigOption],
    models: &[GrokModelConfig],
) -> Option<SessionConfigOption> {
    if models.is_empty() {
        return Some(kept.clone());
    }
    let model_id = config_string_value(reported, "model")?;
    let model = models.iter().find(|model| model.id == model_id)?;
    let requested = match &kept.current_value {
        SessionConfigValue::String(value) => value.parse().ok(),
        SessionConfigValue::Boolean(_) => None,
    };
    let window = chosen_context_window(model, requested)?;
    let mut option = kept.clone();
    option.current_value = SessionConfigValue::String(window.to_string());
    option.choices = model
        .context_windows
        .iter()
        .map(|tokens| SessionConfigChoice {
            value: tokens.to_string(),
            name: context_window_label(*tokens),
            description: None,
        })
        .collect();
    Some(option)
}

/// `options` with Grok's mode set to `mode`, when Grok reported one this
/// build knows and it differs.
fn with_grok_mode(options: &[SessionConfigOption], mode: &str) -> Option<Vec<SessionConfigOption>> {
    if !GROK_MODES.iter().any(|(value, _)| *value == mode)
        || config_string_value(options, "mode") == Some(mode)
    {
        return None;
    }
    let mut options = options.to_vec();
    match options.iter_mut().find(|option| option.id == "mode") {
        Some(option) => option.current_value = SessionConfigValue::String(mode.to_owned()),
        None => options.push(grok_mode_option(mode)),
    }
    Some(options)
}

/// Apply the recorded asking policy and drain its notifications without a user
/// turn. The prompt result and inbox are waited on together so a filled inbound
/// queue cannot stall the reader before the setup response arrives.
async fn apply_grok_asking_policy(
    acp: &RpcClient,
    inbox: &mut crate::shared_host::Inbox,
    acp_session_id: &str,
    prompt_text: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let prompt = timeout(
        GROK_ASKING_SETUP_TIMEOUT,
        acp.call(
            "session/prompt",
            json!({
                "sessionId": acp_session_id,
                "prompt": [{"type": "text", "text": prompt_text}]
            }),
        ),
    );
    tokio::pin!(prompt);
    let response = loop {
        tokio::select! {
            result = &mut prompt => {
                break match result {
                    Err(_) => {
                        return Err(
                            "Grok permission setup timed out while applying /always-approve off"
                                .into(),
                        );
                    }
                    Ok(Err(error)) => {
                        return Err(format!("Grok permission setup failed: {error}").into());
                    }
                    Ok(Ok(response)) => response,
                };
            }
            inbound = inbox.recv() => {
                match inbound {
                    None => {
                        return Err(
                            "Grok permission setup ended because the Agent process closed".into(),
                        );
                    }
                    Some(inbound) => {
                        check_grok_setup_inbound(acp, inbound).await?;
                    }
                }
            }
        }
    };
    // The response can win the select while preceding frames remain queued.
    while let Ok(inbound) = inbox.try_recv() {
        check_grok_setup_inbound(acp, inbound).await?;
    }
    let stop_reason = response.get("stopReason").and_then(Value::as_str);
    if stop_reason != Some("end_turn") {
        return Err(format!(
            "Grok permission setup did not complete; stop reason was {stop_reason:?}"
        )
        .into());
    }
    grok_policy_is_a_command(&response)
}

/// `/always-approve on|off` is a command, not a model turn. 1.x reports a
/// command as `end_turn` and zero tokens. 2.x (2.0.6) reports only
/// `promptId` for one, and `totalTokens`, `usage` and `modelId` for a model
/// turn, which is what a slash command it does not know becomes. Anything else
/// is refused rather than recorded as the policy.
fn grok_policy_is_a_command(
    response: &Value,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let meta = response.get("_meta").and_then(Value::as_object);
    let command = meta.is_some_and(|meta| match meta.get("totalTokens") {
        Some(total) => total.as_u64() == Some(0),
        None => {
            meta.get("promptId").is_some_and(Value::is_string)
                && !meta.contains_key("usage")
                && !meta.contains_key("modelId")
        }
    });
    if !command {
        return Err("Grok permission setup did not report the expected zero-token command result; refusing to claim asking mode".into());
    }
    Ok(())
}

async fn check_grok_setup_inbound(
    acp: &RpcClient,
    inbound: RpcInbound,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    match inbound {
        RpcInbound::Request(request) => {
            let method = request.method.clone();
            answer_grok_setup_request(acp, request).await;
            Err(format!("Grok permission setup unexpectedly requested {method}").into())
        }
        RpcInbound::ProtocolError(error) => {
            Err(format!("Grok permission setup received a protocol error: {error}").into())
        }
        RpcInbound::Notification(_) => Ok(()),
    }
}

async fn answer_grok_setup_request(acp: &RpcClient, request: RpcRequest) {
    if request.method == "session/request_permission" {
        let _ = acp
            .respond_success(request.id, json!({"outcome": {"outcome": "cancelled"}}))
            .await;
    } else if let Some(result) =
        crate::shared_host::grok_client_hook_result(&request.method, &request.params)
    {
        // Setup still refuses the session. The deny has to go out first:
        // an error here is the fail-open the hook was measured to take.
        let _ = acp.respond_success(request.id, result).await;
    } else {
        let _ = acp
            .respond_error(
                request.id,
                METHOD_NOT_FOUND,
                format!(
                    "unsupported ACP callback during Grok permission setup: {}",
                    request.method
                ),
            )
            .await;
    }
}

/// What `open_session` opens once the process is held.
struct OpenSession {
    desktop: RpcClient,
    desktop_tools: crate::desktop_tools::DesktopTools,
    team: Option<LeadLaunch>,
    workspace_path: AgentPath,
    agent_kind: AgentKind,
    model: Option<String>,
    reasoning_effort: Option<String>,
    grok_permission_mode: Option<String>,
    /// Resolved before the process starts. The option records this value,
    /// which is the process that was actually started.
    web_search: bool,
    /// Resolved before the session starts. `Some` is sent on new and load.
    plugin_dir: Option<String>,
    /// Resolved before the session starts. `Some` is `_meta.agentProfile`
    /// on new and load. `None` leaves the key out.
    agent_profile: Option<String>,
    identity: SessionIdentity,
    event_journal: EventJournal,
    launch_name: &'static str,
}

#[derive(Clone, Copy, Default)]
struct GrokToolFlags {
    disable_web_tools: bool,
    disable_subagents: bool,
}

/// The process Grok Build conversations started the same way share:
/// its permission flag, sandbox profile, web-search flag, and plugin
/// directory are fixed per process. Two sessions ran at once on one
/// `grok agent stdio`, and `session/close` unloaded one while the other
/// went on (1.0.40).
///
/// A sandbox confines the whole process, and its workspace is the folder the
/// process started in, whatever folder a conversation has. Started in this
/// service's, the desktop's program folder, the workspace and strict sandboxes
/// could not write the project and could change that folder (1.0.97 and 2.0.6). So a process that may be confined starts in its
/// conversations' folder, and only they share it. That is every mode but full
/// access, which turns the sandbox off: asking and auto-review keep the one
/// the person set up in Grok Build.
///
/// 1.0.89 takes `--sandbox PROFILE` before
/// `agent` (`grok agent --sandbox` is rejected). 1.0.52 takes
/// `--disable-web-search` when it is placed before `agent`. Auto-review is
/// not part of this key: `_meta.autoMode` is per session. The agent
/// profile is per session too (`_meta.agentProfile`).
/// `GROK_ACTIVE_AGENT_MESSAGES` is set on every process and is not part
/// of the key: it registers `_x.ai/subagent/message` and the model's
/// `send_subagent_message` tool.
///
/// 1.0.70 discovers a `_meta.pluginDirs` root (`has_mcp=true`) and still
/// starts MCP with `config_count=0`. `agent --plugin-dir` is what spawns
/// that directory's `.mcp.json` servers. The flag applies to the whole
/// process, so a conversation that did not choose the directory does not
/// share it.
fn grok_host_spec(
    command: std::ffi::OsString,
    workspace: &str,
    mode: Option<&str>,
    web_search: bool,
    plugin_dir: Option<&str>,
    tools: GrokToolFlags,
) -> HostSpec {
    let flag = grok_permission_flag(mode);
    let sandbox = grok_sandbox_profile(mode);
    let confined_to = (sandbox != Some("off")).then_some(workspace);
    let trust = grok_trust::capability();
    let plugin_dir = plugin_dir.filter(|dir| !dir.is_empty());
    let mut args = Vec::new();
    if let Some(profile) = sandbox {
        args.push("--sandbox".to_owned());
        args.push(profile.to_owned());
    }
    if !web_search {
        args.push("--disable-web-search".to_owned());
    }
    let subagents = if tools.disable_subagents {
        args.push("--no-subagents".to_owned());
        " --no-subagents"
    } else {
        ""
    };
    args.push("agent".to_owned());
    // Do not let a restricted process connect to an ordinary native leader.
    let standalone = if tools.disable_subagents || tools.disable_web_tools {
        args.push("--no-leader".to_owned());
        " --no-leader"
    } else {
        ""
    };
    args.extend(flag.map(str::to_owned));
    if let Some(dir) = plugin_dir {
        args.push("--plugin-dir".to_owned());
        args.push(dir.to_owned());
    }
    args.push("stdio".to_owned());
    let sandbox_flag = sandbox
        .map(|profile| format!(" --sandbox {profile}"))
        .unwrap_or_default();
    let web = if web_search {
        ""
    } else {
        " --disable-web-search"
    };
    let plugin = plugin_dir
        .map(|dir| format!(" --plugin-dir {dir}"))
        .unwrap_or_default();
    let folder = confined_to
        .map(|folder| format!(" in {folder}"))
        .unwrap_or_default();
    HostSpec {
        key: format!(
            "grok{sandbox_flag}{web}{subagents} agent{standalone}{}{}{plugin}{folder}",
            flag.map(|flag| format!(" {flag}")).unwrap_or_default(),
            sandbox
                .map(|profile| format!(" GROK_SANDBOX={profile}"))
                .unwrap_or_default(),
        ),
        command,
        args,
        env: {
            let mut env = sandbox
                .map(|profile| vec![("GROK_SANDBOX".to_owned(), profile.to_owned())])
                .unwrap_or_default();
            env.push(("GROK_ACTIVE_AGENT_MESSAGES".to_owned(), "1".to_owned()));
            env.push(crate::grok_update::no_self_update());
            env
        },
        cwd: confined_to.map(std::path::PathBuf::from),
        initialize: json!({
            "protocolVersion": 1,
            "clientCapabilities": {
                "fs": {"readTextFile": false, "writeTextFile": false},
                "terminal": false,
                // `url` as well as `form`: a server's sign-in page is
                // `_x.ai/mcp/elicit`, shown and not opened (`grok_oauth`).
                "elicitation": {"form": {}, "url": {}},
                "_meta": {
                    "jetbrains": {
                        "air": {
                            "version": 1,
                            "capabilities": ["sessionFailure"]
                        }
                    },
                    // Grok asks Synchord whether to trust a folder, rather
                    // than loading nothing it configures (`grok_trust`).
                    (trust.0): trust.1,
                    // Workspace writes. Without this, 1.0.62 sends nothing
                    // (`grok_fs`). Reads stay the agent's.
                    "x.ai/fs_notify": true
                }
            },
            "clientInfo": {"name": "Synchord", "version": env!("CARGO_PKG_VERSION")}
        }),
        lenient: false,
        initialized_notification: false,
        find_parents: false,
        classify: |error, _| format!("ACP initialize failed: {error}").into(),
    }
}

pub(crate) struct AcpLaunchRequest {
    pub(crate) desktop: RpcClient,
    pub(crate) desktop_tools: crate::desktop_tools::DesktopTools,
    pub(crate) team: Option<LeadLaunch>,
    pub(crate) workspace_path: AgentPath,
    pub(crate) agent_kind: AgentKind,
    pub(crate) model: Option<String>,
    pub(crate) reasoning_effort: Option<String>,
    pub(crate) permission_mode: Option<String>,
    /// `Some(false)` starts this conversation with web search off. `None`
    /// restores the saved boolean, and an old snapshot stays on.
    pub(crate) web_search: Option<bool>,
    /// Grok only. `Some` is the plugin root. It is sent on `session/new` and
    /// `session/load`, and the process is started with `agent --plugin-dir`.
    /// The directory is part of the shared-process key, so a sibling that
    /// did not choose it does not inherit that directory's hooks or MCP
    /// servers. `None` restores a saved path.
    pub(crate) plugin_dir: Option<String>,
    /// Grok only. Chosen when the conversation starts (`_meta.agentProfile`).
    /// `None` restores a saved name. Empty string is the configured agent.
    pub(crate) start_choices: Option<synchord_protocol::SessionStartChoices>,
    pub(crate) identity: SessionIdentity,
    pub(crate) event_journal: EventJournal,
}

impl AcpSession {
    pub async fn launch(
        request: AcpLaunchRequest,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let AcpLaunchRequest {
            desktop,
            desktop_tools,
            team,
            workspace_path,
            agent_kind,
            model,
            reasoning_effort,
            permission_mode,
            web_search,
            plugin_dir,
            start_choices,
            identity,
            event_journal,
        } = request;
        // Grok Build is the one Agent left on this adapter: Copilot and My
        // Agents were removed, and Claude and Codex ACP were retired.
        if agent_kind != AgentKind::Grok {
            return Err("this Agent does not use the ACP adapter".into());
        }
        let launch = launch_for(agent_kind);
        let launch_name = launch.name;
        if !matches!(agent_kind, AgentKind::Grok) && (model.is_some() || reasoning_effort.is_some())
        {
            return Err("model and reasoning effort are not supported for this agent".into());
        }
        if model.as_deref().is_some_and(str::is_empty)
            || reasoning_effort.as_deref().is_some_and(str::is_empty)
        {
            return Err("model and reasoning effort cannot be empty".into());
        }
        let permission_mode = validated_permission_mode(agent_kind, permission_mode.as_deref())?;
        let grok_permission_mode = (agent_kind == AgentKind::Grok)
            .then(|| {
                resolve_grok_permission_mode(
                    permission_mode.as_deref(),
                    restored_grok_permission_mode(identity.restored_snapshot.as_ref()),
                )
                .map(str::to_owned)
            })
            .transpose()?;
        let restrictions = crate::session_tool_restrictions::read(
            event_journal.root(),
            &identity.session_id,
            agent_kind,
        )?;
        let tool_flags = GrokToolFlags {
            disable_web_tools: restrictions.disable_web_tools == Some(true),
            disable_subagents: restrictions.disable_subagents == Some(true),
        };
        let web_search = !tool_flags.disable_web_tools
            && grok_web_search_enabled(
                web_search,
                restored_grok_web_search(identity.restored_snapshot.as_ref()),
            );
        let plugin_dir = resolved_grok_plugin_dir(
            plugin_dir,
            restored_grok_plugin_dir(identity.restored_snapshot.as_ref()),
        );
        let agent_profile = grok_agents::selection(
            std::path::Path::new(workspace_path.as_str()),
            start_choices
                .as_ref()
                .and_then(|choices| choices.agent_profile.as_deref()),
            restored_grok_agent_profile(identity.restored_snapshot.as_ref()).as_deref(),
        )?;
        if let Some(native_id) = &identity.native_session_id {
            crate::conversation_directory::rebind_grok(
                event_journal.root(),
                &identity.session_id,
                native_id,
                &workspace_path,
            )?;
        }
        let launch_path =
            resolve_executable(&launch.command).ok_or("ACP Agent executable was not found")?;
        // Grok Build conversations started the same way share a process: the mode's flag, sandbox, and web-search flag are fixed
        // per process, and the model and effort are set in each session.
        // A launch that fails, or is cancelled, lets go of it -- and of the
        // session it opened -- as its hold is dropped.
        let hold = SharedHost::acquire(grok_host_spec(
            launch_path.into_os_string(),
            workspace_path.as_str(),
            grok_permission_mode.as_deref(),
            web_search,
            plugin_dir.as_deref(),
            tool_flags,
        ))
        .await?;
        let left_out = plugin_dir
            .as_deref()
            .filter(|dir| !dir.is_empty() && !loads_plugin_dirs(&hold.host().initialized))
            .map(plugin_dir_left_out);
        if left_out.is_some() && identity.native_session_id.is_none() {
            return Err(PLUGIN_DIR_NOT_LOADED.into());
        }
        // Said once: the conversation's own record has it from then on.
        let left_out = left_out.filter(|text| {
            !crate::event_journal::EventJournal::read_passive_all(
                event_journal.root(),
                &identity.session_id,
            )
            .is_ok_and(|page| {
                page.events.iter().any(|event| {
                    matches!(&event.event, SessionEventKind::Notice { text: said, .. } if said == text)
                })
            })
        });
        let session = Self::open_session(
            hold.clone(),
            OpenSession {
                desktop,
                desktop_tools,
                team,
                workspace_path,
                agent_kind,
                model,
                reasoning_effort,
                grok_permission_mode,
                web_search,
                plugin_dir,
                agent_profile,
                identity,
                event_journal,
                launch_name,
            },
        )
        .await?;
        hold.launched();
        if let Some(text) = left_out {
            session
                .emit(
                    None,
                    SessionEventKind::Notice {
                        level: synchord_protocol::NoticeLevel::Warning,
                        text,
                    },
                )
                .await;
        }
        Ok(session)
    }

    async fn open_session(
        hold: Arc<Hold>,
        open: OpenSession,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let OpenSession {
            desktop,
            desktop_tools,
            team,
            workspace_path,
            agent_kind,
            model,
            reasoning_effort,
            grok_permission_mode,
            web_search,
            plugin_dir,
            agent_profile,
            identity,
            event_journal,
            launch_name,
        } = open;
        let acp = hold.host().rpc.clone();
        let initialized = hold.host().initialized.clone();
        let restoring = identity.native_session_id.is_some();
        let protocol_version = initialized["protocolVersion"]
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .ok_or("ACP initialize omitted protocolVersion")?;
        let image_input_supported = initialized
            .pointer("/agentCapabilities/promptCapabilities/image")
            .and_then(Value::as_bool);
        let image_prompt_supported = image_input_supported == Some(true);
        // Grok Build advertises no image prompts but takes an image as an
        // embedded resource: it saves the blob among its attachments and reads
        // it with its read tool (1.0.44). What another
        // Agent would do with one is not known, so it stays refused there.
        let images_as_resources = !image_prompt_supported
            && agent_kind == AgentKind::Grok
            && initialized
                .pointer("/agentCapabilities/promptCapabilities/embeddedContext")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        // Grok Build takes a message mid-turn (`_x.ai/interject`,
        // `grok_interject`) without advertising steering.
        let steering_supported =
            advertises_turn_steering(&initialized) || agent_kind == AgentKind::Grok;
        let agent = AgentImplementation {
            id: agent_kind,
            name: if agent_kind == AgentKind::Grok {
                launch_name.to_owned()
            } else {
                initialized
                    .pointer("/agentInfo/name")
                    .and_then(Value::as_str)
                    .unwrap_or(launch_name)
                    .to_owned()
            },
            version: initialized
                .pointer("/agentInfo/version")
                .or_else(|| initialized.pointer("/_meta/agentVersion"))
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            protocol_version,
        };
        let initial_commands = session_commands(agent_kind, &initialized);

        // Grok takes a session's MCP servers when it opens it, on the
        // process it shares with other conversations.
        let desktop_mcp = crate::desktop_mcp::DesktopMcp::start(
            desktop.clone(),
            agent_kind,
            identity.session_id.clone(),
            event_journal.clone(),
            desktop_tools,
        )
        .await?;
        // Its own history was deleted. Loading it fails and would offer a
        // new conversation; this transcript stays, and nothing is sent.
        let closed_to_messages = identity
            .restored_snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.messages_closed.is_some());
        let team = if closed_to_messages {
            None
        } else {
            TeamMcp::for_lead(team).await?
        };
        let servers: Vec<Value> = desktop_mcp
            .iter()
            .flat_map(crate::desktop_mcp::DesktopMcp::acp_servers)
            .chain(team.iter().map(TeamMcp::acp_config))
            .collect();
        // Grok Build rejects `additionalDirectories` on `session/new`,
        // `session/load` and `session/resume` ("a session works only in its
        // cwd"; 1.0.70, rechecked on 1.0.89). 1.0.50 and 1.0.52 accepted the
        // field and then ignored it. Sending it fails the open. Extra folders
        // are remembered by Synchord and are not sent (`session_directories`).
        let start_params = |native_id: Option<&str>| {
            session_start_params(
                workspace_path.as_str(),
                native_id,
                &servers,
                plugin_dir.as_deref(),
                session_auto_mode(grok_permission_mode.as_deref()),
                agent_profile.as_deref(),
            )
        };
        let mut replaced = false;
        let (created, mut inbox) = if let Some(native_session_id) =
            identity.native_session_id.as_deref()
        {
            // Its history replays before `session/load` answers: claimed
            // first, it reaches this conversation and is drained below.
            let inbox = hold.claim(
                native_session_id,
                ("session/close", json!({"sessionId": native_session_id})),
            )?;
            if closed_to_messages {
                (json!({"sessionId": native_session_id}), inbox)
            } else {
                let loaded = timeout(
                    Duration::from_secs(20),
                    acp.call("session/load", start_params(Some(native_session_id))),
                )
                .await;
                match loaded {
                    Ok(Ok(mut loaded)) => {
                        loaded
                            .as_object_mut()
                            .ok_or("ACP session/load returned a non-object response")?
                            .insert(
                                "sessionId".to_owned(),
                                Value::String(native_session_id.to_owned()),
                            );
                        (loaded, inbox)
                    }
                    // Grok Build 2.x has it open elsewhere. It is there, so it
                    // is never replaced, whoever asked: opening it here once it
                    // is closed there brings it back whole.
                    Ok(Err(error)) if crate::native_history::grok::not_opened(&error).is_some() => {
                        return Err(crate::native_history::grok::not_opened(&error)
                            .unwrap_or_default()
                            .into());
                    }
                    // One rule for every ACP Agent. A conversation with no
                    // turns does not exist on the Agent's side, so a load
                    // failure is the common case rather than an anomaly -- but
                    // replacing the conversation still discards the Agent's own
                    // context, so it happens only when the caller has been asked.
                    Ok(Err(error)) if !identity.allow_replacement => {
                        return Err(replacement_offer(
                            launch_name,
                            native_session_id,
                            format!("ACP session/load failed: {error}"),
                        ));
                    }
                    // Not an offer. A timeout is a wrapper that did not answer,
                    // not a conversation that is gone -- replacing it would discard
                    // the Agent's context over a transient hang, and the dialog
                    // would explain the failure with a cause that does not apply.
                    // The classifier already treats a timeout as retryable.
                    Err(_) => {
                        return Err(format!(
                        "{launch_name} ACP session/load timed out while recovering conversation {native_session_id}; Synchord did not replace it."
                    )
                    .into());
                    }
                    _ => {
                        // Replaced: the old session is not this conversation's.
                        replaced = true;
                        hold.unclaim();
                        drop(inbox);
                        let created = timeout(
                            Duration::from_secs(20),
                            acp.call("session/new", start_params(None)),
                        )
                        .await
                        .map_err(|_| "ACP session/new timed out")??;
                        let session_id = created["sessionId"]
                            .as_str()
                            .ok_or("ACP session/new omitted sessionId")?;
                        let inbox = hold.claim(
                            session_id,
                            ("session/close", json!({"sessionId": session_id})),
                        )?;
                        (created, inbox)
                    }
                }
            }
        } else {
            let created = timeout(
                Duration::from_secs(20),
                acp.call("session/new", start_params(None)),
            )
            .await
            .map_err(|_| "ACP session/new timed out")??;
            let session_id = created["sessionId"]
                .as_str()
                .ok_or("ACP session/new omitted sessionId")?;
            let inbox = hold.claim(
                session_id,
                ("session/close", json!({"sessionId": session_id})),
            )?;
            (created, inbox)
        };
        let acp_session_id: Arc<str> = created["sessionId"]
            .as_str()
            .ok_or("ACP session/new omitted sessionId")?
            .to_owned()
            .into();
        let mut commands = if closed_to_messages {
            identity
                .restored_snapshot
                .as_ref()
                .map(|snapshot| snapshot.commands.clone())
                .unwrap_or(initial_commands)
        } else if agent_kind == AgentKind::Grok {
            match timeout(
                Duration::from_secs(5),
                acp.call(
                    "_x.ai/commands/list",
                    json!({"sessionId": acp_session_id.as_ref()}),
                ),
            )
            .await
            {
                Ok(Ok(response)) => {
                    let discovered = parse_available_commands(&response);
                    if discovered.is_empty() {
                        initial_commands
                    } else {
                        with_grok_client_commands(discovered)
                    }
                }
                _ => initial_commands,
            }
        } else {
            initial_commands
        };
        // Notices that arrive while the partial catalog is replaced. The
        // opening drain reads them after `set_model`.
        let mut parked_catalog = Vec::new();
        let (mut config_options, mut grok_models) = if closed_to_messages {
            (
                identity
                    .restored_snapshot
                    .as_ref()
                    .map(|snapshot| snapshot.config_options.clone())
                    .unwrap_or_default(),
                Vec::new(),
            )
        } else {
            match agent_kind {
                AgentKind::Grok => {
                    let (mut options, mut models) = parse_grok_config(&created);
                    // 1.0.46 listed `contextWindows` on `initialize`. 1.0.62's
                    // `initialize` and `session/new` do not: two models, one
                    // size, and the real catalog follows as
                    // `_x.ai/models/update`. A session payload that already
                    // names two sizes keeps them.
                    supplement_grok_context_windows(&mut models, &initialized);
                    options = refresh_grok_options(&models, &options);
                    options.push(grok_permission_option(
                        grok_permission_mode
                            .as_deref()
                            .unwrap_or(GROK_AUTO_APPROVE_PERMISSION_MODE),
                    ));
                    options.push(grok_mode_option("default"));
                    options.push(grok_approval_option(approval_for_launch(
                        grok_permission_mode
                            .as_deref()
                            .unwrap_or(GROK_AUTO_APPROVE_PERMISSION_MODE),
                    )));
                    options.push(grok_web_search_option(web_search));
                    if let Some(dir) = &plugin_dir {
                        options.push(grok_plugin_dir_option(dir));
                    }
                    if let Some(option) = grok_agents::recorded(
                        std::path::Path::new(workspace_path.as_str()),
                        agent_profile.as_deref(),
                    ) {
                        options.push(option);
                    }
                    // Before `set_model`. The notice usually arrives during
                    // `commands/list` and is already queued. A new session
                    // whose list is still partial adopts `currentModelId`
                    // (1.0.62's real default). A loaded session keeps the
                    // model `session/load` reported.
                    absorb_grok_model_catalog(
                        &mut inbox,
                        &mut models,
                        &mut options,
                        &mut parked_catalog,
                        !restoring || replaced,
                    )
                    .await;
                    // The notice usually arrives during `commands/list`. When
                    // it does not, the last complete catalog for this
                    // installed version is already a menu. It is offered
                    // without window sizes: sending one before the notice is
                    // rejected. The notice, once it arrives, replaces it.
                    if grok_catalog_is_partial(&models) {
                        offer_remembered_grok_models(
                            event_journal.root(),
                            &agent.version,
                            &mut models,
                            &mut options,
                        );
                    } else {
                        remember_grok_models(event_journal.root(), &agent.version, &models);
                    }
                    (options, models)
                }
                AgentKind::Muse | AgentKind::Codex | AgentKind::Claude => {
                    unreachable!("Agent does not launch through ACP")
                }
                AgentKind::Antigravity => {
                    unreachable!("Antigravity CLI does not launch through ACP")
                }
            }
        };
        // Set in the session, as a live change is: the process is shared, so
        // its launch cannot carry one conversation's model and effort.
        // A conversation that no longer accepts messages is not sent a model.
        if !closed_to_messages
            && agent_kind == AgentKind::Grok
            && (model.is_some() || reasoning_effort.is_some())
        {
            let model_id = model
                .clone()
                .or_else(|| config_string_value(&config_options, "model").map(str::to_owned))
                .ok_or("Grok session omitted its current model")?;
            let projected = rebuild_grok_config(
                &grok_models,
                &config_options,
                &model_id,
                reasoning_effort.as_deref(),
                None,
            )?;
            let effort = config_string_value(&projected, "reasoning_effort")
                .ok_or("Grok session omitted its reasoning effort")?
                .to_owned();
            let context_window = config_string_value(&projected, "context_window")
                .and_then(|value| value.parse().ok());
            timeout(
                Duration::from_secs(20),
                acp.call(
                    "session/set_model",
                    json!({
                        "sessionId": acp_session_id.as_ref(),
                        "modelId": model_id,
                        "_meta": grok_set_model_meta(&effort, context_window)
                    }),
                ),
            )
            .await
            .map_err(|_| "Grok session/set_model timed out")??;
            config_options = projected;
        }
        // A reopen does not pass the model again. `session/load` is the copy
        // Grok kept, when it reports one. A field it omits is not a reset to
        // the model default, and a load that failed has no native session
        // left, so the journaled choice is applied on the fresh one.
        if !closed_to_messages
            && agent_kind == AgentKind::Grok
            && restoring
            && let Some(restored) = &identity.restored_snapshot
        {
            let recover_model = crate::turn_model::recover_on_open(Some(restored));
            if recover_model
                && config_string_value(&restored.config_options, "model")
                    .is_none_or(|id| !grok_models.iter().any(|model| model.id == id))
            {
                return Err(
                    "Grok Build cannot restore the saved conversation model on reopen.".into(),
                );
            }
            let merged = restore_omitted_grok_choices(
                &grok_models,
                &config_options,
                &restored.config_options,
                &created,
                replaced || recover_model,
            )?;
            if !grok_settings_match(&config_options, &merged) {
                let model_id = config_string_value(&merged, "model")
                    .ok_or("Grok session omitted its current model")?
                    .to_owned();
                let effort = config_string_value(&merged, "reasoning_effort").unwrap_or("");
                let context_window = config_string_value(&merged, "context_window")
                    .and_then(|value| value.parse().ok());
                timeout(
                    Duration::from_secs(20),
                    acp.call(
                        "session/set_model",
                        json!({
                            "sessionId": acp_session_id.as_ref(),
                            "modelId": model_id,
                            "_meta": grok_set_model_meta(effort, context_window)
                        }),
                    ),
                )
                .await
                .map_err(|_| "Grok session/set_model timed out")??;
                config_options = merged;
            }
        }
        // What Grok announced about its goal and schedules while the session
        // opened: it announces again each schedule it restores on a load.
        let mut announced = Vec::new();
        let mut held = Vec::new();
        let mut announcements = Vec::new();
        let mut files = Vec::new();
        if agent_kind == AgentKind::Grok {
            drain_opening(
                &mut inbox,
                acp_session_id.as_ref(),
                &mut announced,
                &mut held,
                &mut announcements,
                &mut files,
                OpeningCatalog {
                    queued: std::mem::take(&mut parked_catalog),
                    models: &mut grok_models,
                    options: &mut config_options,
                    apply: !closed_to_messages,
                },
            );
            if !closed_to_messages && !grok_catalog_is_partial(&grok_models) {
                remember_grok_models(event_journal.root(), &agent.version, &grok_models);
            }
            if !closed_to_messages {
                if let Some(restored) = identity.restored_snapshot.as_ref()
                    && let Some(saved) = config_string_value(&restored.config_options, "approval")
                    && grok_approval::saved_approval_to_restore(
                        grok_permission_mode.as_deref(),
                        saved,
                    )
                    && let Some(option) = config_options
                        .iter_mut()
                        .find(|option| option.id == "approval")
                {
                    option.current_value = SessionConfigValue::String(saved.to_owned());
                }
                if let Some(prompt) = grok_approval_prompt(
                    grok_permission_mode.as_deref(),
                    config_string_value(&config_options, "approval"),
                ) && let Err(error) =
                    apply_grok_asking_policy(&acp, &mut inbox, acp_session_id.as_ref(), prompt)
                        .await
                {
                    return Err(error);
                }
            }
        }
        if restoring {
            drain_opening(
                &mut inbox,
                acp_session_id.as_ref(),
                &mut announced,
                &mut held,
                &mut announcements,
                &mut files,
                OpeningCatalog {
                    queued: Vec::new(),
                    models: &mut grok_models,
                    options: &mut config_options,
                    apply: !closed_to_messages,
                },
            );
            if let Some(restored) = &identity.restored_snapshot {
                if commands.is_empty() {
                    commands = restored.commands.clone();
                }
                if config_options.is_empty() {
                    config_options = restored.config_options.clone();
                }
            }
        }

        let rewinds_conversation = agent.id == AgentKind::Grok;
        let grok_subagents = Arc::new(Mutex::new(grok_subagents::load(
            event_journal.root(),
            event_journal.session_id(),
            acp_session_id.as_ref(),
        )));
        let mut initial = crate::session::initial_session_snapshot(
            &identity,
            workspace_path,
            config_options,
            commands,
            crate::session::SessionCapabilities {
                accepts_image_prompts: image_prompt_supported || images_as_resources,
                image_input_supported,
                file_input_media_types: &[],
                accepts_turn_steering: steering_supported,
                // Grok Build cuts its conversation (`_x.ai/rewind/execute`
                // mode `conversation_only`, `grok_rewind`).
                rewinds_conversation,
                rewinds_files_with_conversation: false,
            },
        );
        // Commands the record already showed. A new process has not seen
        // Grok list them, so one that was running is ended here; the next
        // list puts back any Grok still names.
        let remembered_tasks = if agent.id == AgentKind::Grok {
            grok_tasks::remember(initial.tasks.as_mut())
        } else {
            Vec::new()
        };
        // Restored from the snapshot, not from memory: a cold open has a new
        // process and must still refuse without sending.
        let history_deleted = initial.messages_closed.is_some();
        let session = Self {
            inputs: crate::user_input::Inputs::default(),
            acp,
            acp_session_id,
            agent,
            snapshot: Arc::new(Mutex::new(initial)),
            event_delivery: Arc::new(Mutex::new(())),
            current_turn: Arc::new(Mutex::new(None)),
            turn_model: Arc::default(),
            cancel_requested: Arc::new(Mutex::new(None)),
            active_tools: Arc::new(Mutex::new(HashMap::new())),
            tool_owners: Arc::new(Mutex::new(HashMap::new())),
            grok_media_prompts: Arc::new(Mutex::new(HashMap::new())),
            grok_prompts: Arc::new(Mutex::new(GrokPrompts::default())),
            grok_spend: Arc::new(Mutex::new(grok_usage::Spend::default())),
            grok_tasks: Arc::new(Mutex::new(remembered_tasks)),
            grok_runs: Arc::default(),
            grok_subagents,
            grok_controls: Arc::new(Mutex::new(grok_controls::Controls::default())),
            grok_side: crate::side_questions::SideQuestions::default(),
            desktop_mcp,
            team,
            hold,
            closing: Arc::new(AtomicBool::new(false)),
            released: Arc::new(AtomicBool::new(false)),
            stopped: Arc::new(tokio::sync::Notify::new()),
            history_deleted: Arc::new(AtomicBool::new(history_deleted)),
            grok_policy_prompt: Arc::new(AtomicBool::new(false)),
            grok_seen_announcements: Arc::new(Mutex::new(HashSet::new())),
            desktop,
            grok_models: Arc::new(Mutex::new(grok_models)),
            image_prompt_supported,
            images_as_resources,
            steering_supported,
            event_journal: event_journal.with_file_diffs(),
            pending_permissions: Arc::new(Mutex::new(HashMap::new())),
        };

        if let Some(servers) = &session.desktop_mcp {
            servers
                .attach(session.snapshot.clone(), session.event_delivery.clone())
                .await;
        }
        // Journaled from the start, so a Grok conversation closed before its
        // first turn reopens in its own mode -- asking, or the sandbox --
        // rather than the fallback of full access.
        if grok_permission_mode.is_some() {
            let persisted = session.snapshot.lock().await.config_options.clone();
            session
                .emit(
                    None,
                    SessionEventKind::ConfigOptionsChanged {
                        config_options: persisted,
                    },
                )
                .await;
        }
        for update in &announced {
            session.grok_control_update(update).await;
        }
        for params in &announcements {
            session.note_grok_announcements(params).await;
        }
        for params in &files {
            if let Some(event) = grok_fs::files_changed(params) {
                session.emit(None, event).await;
            }
        }
        // After set_model. 1.0.62 updates the list and sends no
        // `_x.ai/sessions/changed` for that. A list that fails does not fail
        // the open. A change drained while opening is covered by this list.
        if agent_kind == AgentKind::Grok {
            session.refresh_grok_roster().await;
        }
        tokio::spawn(run_acp_inbox(session.clone(), held, inbox));
        tokio::spawn(monitor_host(session.clone()));
        Ok(session)
    }

    pub async fn id(&self) -> SessionId {
        self.snapshot.lock().await.session_id.clone()
    }

    pub fn agent(&self) -> AgentImplementation {
        self.agent.clone()
    }

    pub fn native_session_id(&self) -> &str {
        &self.acp_session_id
    }

    /// Grok's own title for this conversation, from its `summary.json`
    /// (see `title_from_summary` in `native_history/grok.rs`): the generated
    /// title is the Agent's; only a rename (`title_is_manual`) is the
    /// person's. The live `session_info_update` carries the text without
    /// that distinction, so the record is the source.
    pub(crate) async fn native_title(
        &self,
    ) -> Result<Option<(String, synchord_protocol::SessionTitleSource)>, String> {
        if self.agent.id != AgentKind::Grok {
            return Ok(None);
        }
        let native = self.acp_session_id.to_string();
        tokio::task::spawn_blocking(move || crate::native_history::grok_title(&native))
            .await
            .map_err(|error| error.to_string())
    }

    /// Grok announced a title. Its record takes the same text and says who
    /// gave it, a moment before or after the announcement: wait briefly for
    /// the record to agree, then publish it with its source. A record that
    /// never agrees publishes nothing here; the turn's end reads it again.
    async fn title_announced(&self, announced: &str) {
        let announced = announced.trim().to_owned();
        if announced.is_empty() {
            return;
        }
        let session_id = self.snapshot.lock().await.session_id.clone();
        let native = self.acp_session_id.to_string();
        tokio::spawn(async move {
            for _ in 0..GROK_TITLE_RECORD_READS {
                let id = native.clone();
                let read =
                    tokio::task::spawn_blocking(move || crate::native_history::grok_title(&id))
                        .await
                        .ok()
                        .flatten();
                if let Some((title, source)) = read.filter(|(title, _)| *title == announced) {
                    crate::conversation_titles::native_title_changed(&session_id, title, source);
                    return;
                }
                sleep(GROK_TITLE_RECORD_WAIT).await;
            }
        });
    }

    pub(crate) async fn extension_commands(&self) -> synchord_protocol::ExtensionSection {
        crate::agent_extensions::grok_commands(&self.acp, &self.acp_session_id).await
    }

    pub(crate) async fn skills(&self) -> Result<Vec<crate::skills::ResolvedSkill>, String> {
        let snapshot = self.snapshot().await;
        let value = crate::agent_extensions::probe::rpc_call(
            &self.acp,
            "_x.ai/commands/list",
            json!({"sessionId":self.acp_session_id.as_ref()}),
        )
        .await?;
        crate::skills::grok(&snapshot.session_id, &value)
    }

    /// One confirmed `/feedback` send through Grok's own call (`grok_feedback`
    /// shows it whole first). The call is the person's confirmation.
    pub(crate) async fn send_feedback(&self, params: Value) -> Result<Value, String> {
        self.acp
            .call("_x.ai/feedback", params)
            .await
            .map_err(|error| {
                // Grok gives the reason in `data` ("Feedback is off: ...").
                let reason = match &error {
                    synchord_protocol::RpcTransportError::Remote {
                        data: Some(Value::String(reason)),
                        ..
                    } => reason.clone(),
                    _ => error.to_string(),
                };
                format!("Grok Build did not take the feedback: {reason}")
            })
    }

    /// Title Grok's own session, as its history lists it: `_x.ai/session/rename
    /// {sessionId, title}` answers `{success: true}` (1.0.40, measured against
    /// a loopback model).
    pub(crate) async fn rename_native(&self, name: &str) -> Result<(), String> {
        let reply = self
            .acp
            .call(
                "_x.ai/session/rename",
                json!({"sessionId": self.acp_session_id.as_ref(), "title": name}),
            )
            .await
            .map_err(|error| format!("Grok Build could not rename its session: {error}"))?;
        if reply.get("success").and_then(Value::as_bool) == Some(false) {
            return Err("Grok Build did not rename its session.".to_owned());
        }
        Ok(())
    }

    /// Remove Grok's own session on this connection: `_x.ai/session/delete
    /// {sessionId}` (1.0.46). A delete from anywhere else lets the
    /// next prompt on this process write the directory again. A delete on
    /// this process does not: the next `session/prompt` is `-32602` Invalid
    /// params, the directory stays gone, and no model is called. This
    /// conversation stays open in Synchord, says so once, and refuses later
    /// messages before they are sent.
    pub(crate) async fn delete_native(&self) -> Result<(), String> {
        let current = self.current_turn.lock().await.clone();
        if crate::session::turn_running(&self.snapshot().await, current.as_ref()) {
            return Err(
                "Wait for the current Grok Build turn to finish, or stop it, before deleting its native history."
                    .to_owned(),
            );
        }
        let session_id = self.acp_session_id.as_ref().to_owned();
        // Children are recorded first. The vendor delete removes the
        // parent's `subagents/` listing and leaves each child's directory.
        let children = crate::native_history::grok_child_session_dirs(&session_id)?;
        let reply = self
            .acp
            .call("_x.ai/session/delete", json!({"sessionId": session_id}))
            .await
            .map_err(|error| format!("Grok Build could not delete its session: {error}"))?;
        crate::native_history::grok_delete_accepted(reply)?;
        crate::native_history::grok_remove_child_sessions(&children)?;
        // A subagent id's vendor delete succeeds and removes nothing.
        crate::native_history::grok_purge_subagent(&session_id)?;
        if !self.history_deleted.swap(true, Ordering::SeqCst) {
            let turn_id = {
                let mut snapshot = self.snapshot.lock().await;
                // Before the notice, so the checkpoint that notice writes
                // carries the reason. Replaying the notice does not.
                snapshot.messages_closed = Some(HISTORY_DELETED.to_owned());
                snapshot.turns.last().map(|turn| turn.turn_id.clone())
            };
            self.emit(
                turn_id,
                SessionEventKind::Notice {
                    level: synchord_protocol::NoticeLevel::Warning,
                    text: HISTORY_DELETED.to_owned(),
                },
            )
            .await;
        }
        Ok(())
    }

    /// Branch a Grok Build session with `_x.ai/session/fork` (verified against
    /// the signed-in 1.0.40 CLI: `targetPromptIndex` is inclusive, and the
    /// fork loads with `session/load`).
    pub(crate) async fn fork(&self, cut: crate::session::ForkCut<'_>) -> Result<String, String> {
        let current = self.current_turn.lock().await.clone();
        if crate::session::turn_running(&self.snapshot().await, current.as_ref()) {
            return Err(
                "Wait for the current Grok Build turn to finish before forking.".to_owned(),
            );
        }
        let cwd = self.snapshot().await.workspace_path;
        let mut params = json!({
            "sourceSessionId": self.acp_session_id.as_ref(),
            "sourceCwd": cwd.as_str(),
            "newCwd": cwd.as_str(),
        });
        if let crate::session::ForkCut::Through { turns, later } = cut {
            let points = self
                .acp
                .call(
                    "_x.ai/rewind/points",
                    json!({"sessionId": self.acp_session_id.as_ref()}),
                )
                .await
                .map_err(|error| format!("Grok Build could not list its prompts: {error}"))?;
            params["targetPromptIndex"] = json!(grok_prompts::fork_index(&points, turns, later)?);
        }
        let forked = self
            .acp
            .call("_x.ai/session/fork", params)
            .await
            .map_err(|error| format!("Grok Build could not fork this session: {error}"))?;
        forked
            .get("newSessionId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| "Grok Build did not report the forked session.".to_owned())
    }

    pub async fn snapshot(&self) -> SessionSnapshot {
        self.snapshot.lock().await.clone()
    }

    /// The process's resident conversations. False when the list fails, times
    /// out, or has no session array. Opening and a model change do not wait
    /// on it past the timeout, and do not fail when it does.
    async fn refresh_grok_roster(&self) -> bool {
        let listed = timeout(
            Duration::from_secs(5),
            self.acp.call("_x.ai/sessions/list", json!({})),
        )
        .await;
        let Ok(Ok(value)) = listed else {
            return false;
        };
        let Some(sessions) = grok_roster::from_list(&value) else {
            return false;
        };
        self.publish_grok_roster(sessions).await;
        true
    }

    async fn publish_grok_roster(&self, sessions: Vec<ResidentSession>) {
        let unchanged = self.snapshot.lock().await.resident_sessions.as_ref() == Some(&sessions);
        if unchanged {
            return;
        }
        self.emit(None, SessionEventKind::ResidentSessions { sessions })
            .await;
    }

    pub async fn set_config_option(
        &self,
        config_id: String,
        value: SessionConfigValue,
    ) -> Result<Vec<SessionConfigOption>, Box<dyn std::error::Error + Send + Sync>> {
        self.turn_model.check()?;
        if self.current_turn.lock().await.is_some() {
            return Err("session configuration cannot change while a turn is running".into());
        }
        let current_options = self.snapshot.lock().await.config_options.clone();
        let option = current_options
            .iter()
            .find(|option| option.id == config_id)
            .ok_or_else(|| format!("unknown session configuration option: {config_id}"))?;
        if option.change_behavior == SessionConfigChangeBehavior::NewSession {
            return Err(format!("{} requires a new session", option.name).into());
        }
        // Auto-review's only listed choice is itself, so the generic choice
        // check would hide the reason a live switch is refused.
        if self.agent.id == AgentKind::Grok
            && config_id == "approval"
            && let SessionConfigValue::String(requested) = &value
        {
            let current =
                config_string_value(&current_options, "approval").unwrap_or(GROK_APPROVAL_AUTO);
            if grok_approval::approval_change_refused(current, requested) {
                return Err(grok_approval::AUTO_REVIEW_FIXED.into());
            }
        }
        validate_config_value(option, &value)?;

        let config_options = match self.agent.id {
            AgentKind::Grok => {
                let SessionConfigValue::String(requested_value) = &value else {
                    return Err("Grok configuration values must be strings".into());
                };
                if config_id == "approval" {
                    return self
                        .set_grok_approval(requested_value, current_options)
                        .await;
                }
                if config_id == "mode" {
                    self.acp
                        .call(
                            "session/set_mode",
                            json!({"sessionId": self.acp_session_id.as_ref(), "modeId": requested_value}),
                        )
                        .await?;
                    let config_options = with_grok_mode(&current_options, requested_value)
                        .unwrap_or(current_options);
                    self.emit(
                        None,
                        SessionEventKind::ConfigOptionsChanged {
                            config_options: config_options.clone(),
                        },
                    )
                    .await;
                    return Ok(config_options);
                }
                let current_model = config_string_value(&current_options, "model")
                    .ok_or("Grok session omitted its current model")?;
                let requested_window = if config_id == "context_window" {
                    Some(requested_value.parse::<u64>().map_err(|_| {
                        "Grok context window must be a token count, such as 256000".to_owned()
                    })?)
                } else {
                    None
                };
                let (model_id, requested_effort) = match config_id.as_str() {
                    "model" => (requested_value.as_str(), None),
                    "reasoning_effort" => (current_model, Some(requested_value.as_str())),
                    "context_window" => (current_model, None),
                    "permission_mode" => return Err(
                        "Grok's permission mode is a launch flag; start a new session to change it"
                            .into(),
                    ),
                    _ => return Err(format!("unsupported Grok configuration: {config_id}").into()),
                };
                let models = self.grok_models.lock().await.clone();
                let projected = rebuild_grok_config(
                    &models,
                    &current_options,
                    model_id,
                    requested_effort,
                    requested_window,
                )?;
                if config_id == "context_window"
                    && config_string_value(&projected, "context_window") != Some(requested_value)
                {
                    return Err(format!(
                        "model '{model_id}' does not support context window {requested_value}"
                    )
                    .into());
                }
                self.turn_model.explicit_change();
                self.set_grok_model(&projected).await?;
                projected
            }
            AgentKind::Muse | AgentKind::Codex | AgentKind::Claude => {
                unreachable!("Agent does not launch through ACP")
            }
            AgentKind::Antigravity => unreachable!("Antigravity CLI does not launch through ACP"),
        };

        self.emit(
            None,
            SessionEventKind::ConfigOptionsChanged {
                config_options: config_options.clone(),
            },
        )
        .await;
        // 1.0.62 updates the resident list on set_model and sends no
        // `_x.ai/sessions/changed` for it.
        self.refresh_grok_roster().await;
        Ok(config_options)
    }

    /// Ask or auto for this conversation only. The process, its sandbox, and
    /// `permission_mode` stay as launched. A result that is not the zero-token
    /// command is refused and the recorded approval does not move.
    async fn set_grok_approval(
        &self,
        requested: &str,
        mut options: Vec<SessionConfigOption>,
    ) -> Result<Vec<SessionConfigOption>, Box<dyn std::error::Error + Send + Sync>> {
        let current = config_string_value(&options, "approval").unwrap_or(GROK_APPROVAL_AUTO);
        if requested == current {
            return Ok(options);
        }
        if grok_approval::approval_change_refused(current, requested) {
            return Err(grok_approval::AUTO_REVIEW_FIXED.into());
        }
        let prompt = match requested {
            GROK_APPROVAL_ASK => GROK_ASKING_SETUP_PROMPT,
            GROK_APPROVAL_AUTO => GROK_AUTO_SETUP_PROMPT,
            _ => return Err(format!("unknown Grok approval: {requested}").into()),
        };
        self.grok_policy_prompt.store(true, Ordering::SeqCst);
        let response = timeout(
            GROK_ASKING_SETUP_TIMEOUT,
            self.acp.call(
                "session/prompt",
                json!({
                    "sessionId": self.acp_session_id.as_ref(),
                    "prompt": [{"type": "text", "text": prompt}]
                }),
            ),
        )
        .await;
        let response = match response {
            Err(_) => {
                self.grok_policy_prompt.store(false, Ordering::SeqCst);
                return Err(
                    "Grok permission change timed out while applying /always-approve".into(),
                );
            }
            Ok(Err(error)) => {
                self.grok_policy_prompt.store(false, Ordering::SeqCst);
                return Err(format!("Grok permission change failed: {error}").into());
            }
            Ok(Ok(response)) => response,
        };
        let stop_reason = response.get("stopReason").and_then(Value::as_str);
        if stop_reason != Some("end_turn") {
            self.grok_policy_prompt.store(false, Ordering::SeqCst);
            return Err(format!(
                "Grok permission change did not complete; stop reason was {stop_reason:?}"
            )
            .into());
        }
        if let Err(error) = grok_policy_is_a_command(&response) {
            self.grok_policy_prompt.store(false, Ordering::SeqCst);
            return Err(error);
        }
        let Some(option) = options.iter_mut().find(|option| option.id == "approval") else {
            self.grok_policy_prompt.store(false, Ordering::SeqCst);
            return Err("Grok session has no approval control".into());
        };
        option.current_value = SessionConfigValue::String(requested.to_owned());
        self.emit(
            None,
            SessionEventKind::ConfigOptionsChanged {
                config_options: options.clone(),
            },
        )
        .await;
        Ok(options)
    }

    pub(crate) fn leads_team(&self) -> bool {
        self.team.as_ref().is_some_and(TeamMcp::is_open)
    }

    pub async fn start_turn(
        &self,
        turn: crate::attachments::PreparedTurn,
    ) -> Result<TurnId, String> {
        self.turn_model.check()?;
        if self.agent.id == AgentKind::Grok && self.history_deleted.load(Ordering::SeqCst) {
            return Err(HISTORY_DELETED.into());
        }
        if turn.has_images() && !self.image_prompt_supported && !self.images_as_resources {
            return Err(
                "this ACP Agent did not report the image prompt capability; use a bounded text/code attachment or reference an image already inside the workspace".into(),
            );
        }
        if self.agent.id == AgentKind::Grok
            && turn.allow_commands
            && turn.skill.is_none()
            && let Some(Err(usage)) = grok_prompts::imagine_prompt(&turn.prompt)
        {
            return Err(usage.into());
        }
        let model_options = if let Some(model) = &turn.model_for_turn {
            let current_options = self.snapshot.lock().await.config_options.clone();
            let models = self.grok_models.lock().await;
            let projected = rebuild_grok_config(&models, &current_options, model, None, None)
                .map_err(|error| error.to_string())?;
            (config_string_value(&current_options, "model") != Some(model)).then_some(projected)
        } else {
            None
        };
        let shell = (turn.allow_commands && turn.skill.is_none())
            .then(|| crate::session::user_shell_command(&turn.prompt).map(str::to_owned))
            .flatten();
        if shell.is_some() && (self.closing.load(Ordering::Relaxed) || !self.hold.host().running())
        {
            return Err("Reopen this conversation before running a shell command.".into());
        }
        let turn_id = TurnId::new();
        let shell = {
            let mut current = self.current_turn.lock().await;
            if current.is_some() {
                return Err("a turn is already running in this session".into());
            }
            *current = Some(turn_id.clone());
            shell.map(|command| (command, self.event_journal.composer_shell.begin(&turn_id)))
        };
        self.cancel_requested.lock().await.take();
        self.emit(
            Some(turn_id.clone()),
            SessionEventKind::TurnStarted {
                prompt: turn.prompt.clone(),
                attachments: turn.summaries(),
                mentions: Vec::new(),
                skill: turn.skill.as_ref().map(|s| s.invocation()),
                origin: turn.origin.clone(),
            },
        )
        .await;

        let session = self.clone();
        let spawned_turn_id = turn_id.clone();
        tokio::spawn(async move {
            if let Some((command, cancel)) = shell {
                session
                    .run_composer_shell(spawned_turn_id, command, cancel)
                    .await;
            } else {
                session
                    .run_prompt(spawned_turn_id, turn, model_options)
                    .await;
            }
        });
        Ok(turn_id)
    }

    pub async fn cancel_turn(&self, turn_id: &TurnId) -> Result<bool, RpcTransportError> {
        if self.event_journal.composer_shell.cancel(Some(turn_id)) {
            return Ok(true);
        }
        let is_current = self.current_turn.lock().await.as_ref() == Some(turn_id);
        if !is_current {
            return Ok(false);
        }
        *self.cancel_requested.lock().await = Some(turn_id.clone());
        if let Err(error) = self
            .acp
            .notify(
                "session/cancel",
                json!({"sessionId": self.acp_session_id.as_ref()}),
            )
            .await
        {
            crate::session::clear_failed_cancel_request(&self.cancel_requested, turn_id).await;
            return Err(error);
        }
        if let Some(team) = &self.team {
            team.cancel_turn(turn_id);
        }
        self.inputs.cancel_all().await;
        crate::session::cancel_pending_permissions(&self.pending_permissions).await;
        Ok(true)
    }

    pub async fn steer_turn(
        &self,
        turn_id: &TurnId,
        turn: crate::attachments::NativeTurn,
    ) -> Result<bool, String> {
        if self.event_journal.composer_shell.running(turn_id) {
            return Err(
                "Wait for the shell command to finish before sending another message.".into(),
            );
        }
        let crate::attachments::NativeTurn {
            display_prompt,
            prompt,
            attachments,
            ..
        } = turn;
        if self.agent.id == AgentKind::Grok && self.history_deleted.load(Ordering::SeqCst) {
            return Err(HISTORY_DELETED.to_owned());
        }
        if !self.steering_supported {
            return Err("turn steering is not supported by this Agent".to_owned());
        }
        if self.current_turn.lock().await.as_ref() != Some(turn_id) {
            return Ok(false);
        }
        if self.agent.id == AgentKind::Grok {
            return self
                .interject_grok(turn_id, display_prompt, prompt, attachments)
                .await;
        }
        let response = self
            .acp
            .call(
                "_session/steering",
                json!({
                    "sessionId": self.acp_session_id.as_ref(),
                    "prompt": [{"type": "text", "text": prompt}]
                }),
            )
            .await
            .map_err(|error| error.to_string())?;
        match response.get("outcome").and_then(Value::as_str) {
            Some("injected") => {
                // Recorded against the turn it went into, because steering
                // starts no turn of its own and the transcript otherwise shows
                // the answer with nothing that asked for it.
                self.emit(
                    Some(turn_id.clone()),
                    SessionEventKind::TurnSteered {
                        attachments,
                        prompt: display_prompt,
                        skill: None,
                        mentions: Vec::new(),
                    },
                )
                .await;
                Ok(true)
            }
            Some("failed") => Ok(false),
            Some("startedNewTurn") => Err(format!(
                "{} started a separate turn instead of steering the active Synchord turn",
                self.agent.name
            )),
            _ => Err(format!(
                "{} returned an unknown steering outcome",
                self.agent.name
            )),
        }
    }

    pub async fn close(&self) {
        if self.released.swap(true, Ordering::SeqCst) {
            return;
        }
        self.event_journal.composer_shell.cancel(None);
        self.inputs.cancel_all().await;
        if let Some(servers) = &self.desktop_mcp {
            servers.close();
        }
        if let Some(team) = &self.team {
            team.close();
        }
        self.closing.store(true, Ordering::Relaxed);
        crate::side_questions::end(self).await;
        self.stopped.notify_one();
        // The process outlives this conversation now, so what it started
        // stops here, as ending the process stopped it: a prompt still
        // running and its background commands. `session/close` unloads the
        // session (Grok 1.0.40 advertises it). Each call is bounded.
        if self.hold.host().running() {
            if self.current_turn.lock().await.is_some() {
                let _ = self
                    .acp
                    .notify(
                        "session/cancel",
                        json!({"sessionId": self.acp_session_id.as_ref()}),
                    )
                    .await;
            }
            let running: Vec<String> = self
                .grok_tasks
                .lock()
                .await
                .iter()
                .filter(|task| task.status.as_deref() == Some("running"))
                .map(|task| task.id.clone())
                .collect();
            for task in running {
                let _ = timeout(
                    Duration::from_secs(2),
                    self.acp.call(
                        "_x.ai/task/kill",
                        json!({"sessionId": self.acp_session_id.as_ref(), "taskId": task}),
                    ),
                )
                .await;
            }
            let _ = timeout(
                Duration::from_secs(2),
                self.acp.call(
                    "session/close",
                    json!({"sessionId": self.acp_session_id.as_ref()}),
                ),
            )
            .await;
        }
        // The last conversation on the process ends it.
        self.hold.release().await;
    }

    async fn run_prompt(
        &self,
        turn_id: TurnId,
        turn: crate::attachments::PreparedTurn,
        model_options: Option<Vec<SessionConfigOption>>,
    ) {
        let prompt = turn.prompt.clone();
        let grok_controls =
            turn.allow_commands && turn.skill.is_none() && self.agent.id == AgentKind::Grok;
        let grok_command = grok_controls.then(|| slash_command_name(&prompt)).flatten();
        if let Some(command) = grok_command {
            if command.eq_ignore_ascii_case("context") {
                self.run_grok_context(turn_id).await;
                return;
            }
            if ["usage", "cost"]
                .iter()
                .any(|candidate| command.eq_ignore_ascii_case(candidate))
            {
                self.run_grok_usage(turn_id).await;
                return;
            }
            if let Some(reason) = unavailable_grok_command_reason(command) {
                self.finish_unavailable_command(turn_id, reason).await;
                return;
            }
        }
        // `/remember` and a one-line `#` are billed turns if Grok sees them.
        // Synchord writes the inbox note itself (`grok_memory`).
        if grok_controls && let Some(request) = grok_memory::remember_request(&prompt) {
            self.run_grok_remember(turn_id, request).await;
            return;
        }
        let mut blocks = turn.acp_json_blocks(self.images_as_resources);
        if !turn.allow_commands
            && turn.skill.is_none()
            && let Some(text) = crate::turn_source::forwarded_cli_text(&prompt)
        {
            blocks[0]["text"] = json!(text);
        }
        let context = self
            .event_journal
            .composer_shell
            .pending(&self.event_journal, &prompt, turn.allow_commands)
            .await;
        if let Some(context) = &context {
            blocks.push(json!({"type": "text", "text": format!("\n\n{context}")}));
        }
        // `/imagine` and `/imagine-video` say to Grok what its own interface
        // says (`grok_prompts`).
        if grok_controls && let Some(Ok(sent)) = grok_prompts::imagine_prompt(&prompt) {
            blocks[0]["text"] = json!(sent);
        }
        let result = async {
            if let Some(model) = turn.model_for_turn {
                if let Some(options) = model_options {
                    self.turn_model.begin(&model)?;
                    self.set_grok_model(&options).await.map_err(|error| {
                        format!("Grok Build could not select {model} for this turn: {error}")
                    })?;
                }
                self.emit(Some(turn_id.clone()), crate::turn_model::selected(model))
                    .await;
            }
            if self.cancel_requested.lock().await.as_ref() == Some(&turn_id) {
                return Ok(json!({"stopReason": "cancelled"}));
            }
            let result = self
                .acp
                .call(
                    "session/prompt",
                    json!({
                        "sessionId": self.acp_session_id.as_ref(),
                        "prompt": blocks
                    }),
                )
                .await
                .map_err(|error| error.to_string());
            if result.is_ok() && context.is_some() {
                self.event_journal.composer_shell.delivered().await;
            }
            result
        }
        .await;

        self.grok_prompt_read(&turn_id, result.as_ref().ok()).await;
        if let Ok(response) = result.as_ref() {
            self.note_grok_prompt_usage(&turn_id, response).await;
        }
        // Grok can begin a prompt of its own between finishing this one and
        // answering it, which ends this turn first.
        let mut current = self.current_turn.lock().await;
        if current.as_ref() != Some(&turn_id) {
            return;
        }
        let answered = match result {
            Ok(response) => {
                let stop_reason = response["stopReason"]
                    .as_str()
                    .unwrap_or("unknown")
                    .to_owned();
                let compact =
                    grok_command.is_some_and(|command| command.eq_ignore_ascii_case("compact"));
                self.end_prompt_turn(&turn_id, stop_reason, compact).await;
                true
            }
            Err(error) => {
                self.restore_grok_model(&turn_id).await;
                if self.take_cancel_request(&turn_id).await {
                    self.finish_active_tools(&turn_id, ToolCallStatus::Cancelled)
                        .await;
                    self.emit(
                        Some(turn_id.clone()),
                        SessionEventKind::TurnCompleted {
                            status: TurnStatus::Cancelled,
                            stop_reason: "cancelled".to_owned(),
                        },
                    )
                    .await;
                } else {
                    self.finish_active_tools(&turn_id, ToolCallStatus::Failed)
                        .await;
                    self.emit(
                        Some(turn_id.clone()),
                        SessionEventKind::ProtocolError {
                            message: format!("ACP prompt failed: {error}"),
                        },
                    )
                    .await;
                    self.emit(
                        Some(turn_id.clone()),
                        SessionEventKind::TurnCompleted {
                            status: TurnStatus::Failed,
                            stop_reason: "protocol_error".to_owned(),
                        },
                    )
                    .await;
                }
                false
            }
        };
        *current = None;
        drop(current);
        if answered {
            // After the turn, so the reading is the one that includes it.
            // Only Grok reaches the body of this; the ACP agents that push
            // `usage_update` have already reported theirs.
            self.refresh_grok_context_usage(Some(turn_id)).await;
        }
    }

    /// Grok 1.0.40 reports every prompt finished before it answers it, slash
    /// commands and failures included: waiting for that report means
    /// everything Grok sent for the prompt has been read into this turn.
    async fn grok_prompt_read(&self, turn_id: &TurnId, response: Option<&Value>) {
        if self.agent.id != AgentKind::Grok {
            return;
        }
        let answered = response
            .and_then(|response| response.pointer("/_meta/promptId"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let deadline = tokio::time::Instant::now() + GROK_PROMPT_REPORT_WAIT;
        loop {
            {
                let prompts = self.grok_prompts.lock().await;
                let named = prompts
                    .user
                    .as_ref()
                    .filter(|(user, _)| user == turn_id)
                    .map(|(_, prompt_id)| prompt_id.clone());
                let Some(prompt_id) = answered.clone().or(named) else {
                    return;
                };
                if prompts.stop_reason(&prompt_id).is_some() {
                    return;
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return;
            }
            sleep(Duration::from_millis(5)).await;
        }
    }

    /// Ends a turn whose prompt the Agent finished; the caller holds
    /// `current_turn` and clears it.
    async fn end_prompt_turn(&self, turn_id: &TurnId, stop_reason: String, compact: bool) {
        self.restore_grok_model(turn_id).await;
        let was_cancelled = self.take_cancel_request(turn_id).await;
        let status = turn_status(&stop_reason, was_cancelled);
        if compact {
            let snapshot = self.snapshot().await;
            if status == TurnStatus::Completed {
                self.event_journal
                    .context()
                    .compacted(snapshot.seq, None)
                    .await;
            }
            let state = match status {
                TurnStatus::Completed => "completed",
                TurnStatus::Cancelled => "cancelled",
                _ => "failed",
            };
            self.event_journal
                .context()
                .update(&self.desktop, &snapshot, |r| {
                    r.compaction = Some(grok_compact::manual_compact_record(
                        r.compaction.as_ref(),
                        turn_id.as_str(),
                        state,
                        &stop_reason,
                    ))
                })
                .await;
        }
        if status == TurnStatus::Cancelled {
            self.finish_active_tools(turn_id, ToolCallStatus::Cancelled)
                .await;
        } else if compact && status == TurnStatus::Completed {
            self.emit(
                Some(turn_id.clone()),
                SessionEventKind::CommandOutput {
                    text: "Conversation context compacted.".to_owned(),
                },
            )
            .await;
        }
        // Everything Grok reported for the prompt has been read by now.
        self.flush_grok_goal().await;
        self.emit(
            Some(turn_id.clone()),
            SessionEventKind::TurnCompleted {
                status: status.clone(),
                stop_reason: if compact && status == TurnStatus::Completed {
                    "client_command".to_owned()
                } else {
                    stop_reason
                },
            },
        )
        .await;
    }

    async fn finish_unavailable_command(&self, turn_id: TurnId, reason: &str) {
        // Held while the end is journaled, as a prompt's turn holds it.
        let mut current = self.current_turn.lock().await;
        self.emit(
            Some(turn_id.clone()),
            SessionEventKind::CommandOutput {
                text: format!("**Command unavailable in Synchord:** {reason}"),
            },
        )
        .await;
        self.emit(
            Some(turn_id.clone()),
            SessionEventKind::TurnCompleted {
                status: TurnStatus::Failed,
                stop_reason: "unsupported_client_command".to_owned(),
            },
        )
        .await;
        if current.as_ref() == Some(&turn_id) {
            *current = None;
        }
    }

    /// Grok answers its context on request rather than pushing it, so the
    /// reading is fetched once when a turn ends.
    ///
    /// `_x.ai/session/info` is the same zero-token call `/context` already
    /// makes -- measured as costing no model tokens -- so this adds one
    /// RPC per turn and no quota. A failure is silent: the control simply keeps
    /// its previous reading, which is better than a turn reporting an error
    /// about a number nobody asked for.
    async fn refresh_grok_context_usage(&self, turn_id: Option<TurnId>) {
        if self.agent.id != AgentKind::Grok {
            return;
        }
        let Ok(response) = self
            .acp
            .call(
                "_x.ai/session/info",
                json!({"sessionId": self.acp_session_id.as_ref()}),
            )
            .await
        else {
            return;
        };
        self.observe_context(&response).await;
        if let Some(usage) = grok_context_usage(&response) {
            self.emit(turn_id, usage).await;
        }
    }

    async fn run_grok_context(&self, turn_id: TurnId) {
        let result = self
            .acp
            .call(
                "_x.ai/session/info",
                json!({"sessionId": self.acp_session_id.as_ref()}),
            )
            .await;

        let mut current = self.current_turn.lock().await;
        match result {
            Ok(response) => match format_grok_context(&response) {
                Ok(text) => {
                    self.emit(
                        Some(turn_id.clone()),
                        SessionEventKind::CommandOutput { text },
                    )
                    .await;
                    self.emit(
                        Some(turn_id.clone()),
                        SessionEventKind::TurnCompleted {
                            status: TurnStatus::Completed,
                            stop_reason: "client_command".to_owned(),
                        },
                    )
                    .await;
                }
                Err(message) => {
                    self.emit(
                        Some(turn_id.clone()),
                        SessionEventKind::ProtocolError { message },
                    )
                    .await;
                    self.emit(
                        Some(turn_id.clone()),
                        SessionEventKind::TurnCompleted {
                            status: TurnStatus::Failed,
                            stop_reason: "client_command_failed".to_owned(),
                        },
                    )
                    .await;
                }
            },
            Err(error) => {
                self.emit(
                    Some(turn_id.clone()),
                    SessionEventKind::ProtocolError {
                        message: format!("Grok session context failed: {error}"),
                    },
                )
                .await;
                self.emit(
                    Some(turn_id.clone()),
                    SessionEventKind::TurnCompleted {
                        status: TurnStatus::Failed,
                        stop_reason: "client_command_failed".to_owned(),
                    },
                )
                .await;
            }
        }

        if current.as_ref() == Some(&turn_id) {
            *current = None;
        }
    }

    async fn run_grok_usage(&self, turn_id: TurnId) {
        let (billing, context) = tokio::join!(
            self.acp.call("_x.ai/billing", json!({})),
            self.acp.call(
                "_x.ai/session/info",
                json!({"sessionId": self.acp_session_id.as_ref()}),
            ),
        );
        let output = match (billing, context) {
            (Ok(billing), Ok(context)) => format_grok_usage(&billing, &context),
            // 2.x has `_x.ai/account/usage` in its place (2.0.6), and what
            // this conversation used is still there to say.
            (Err(RpcTransportError::Remote { code: -32601, .. }), Ok(context)) => {
                let plan = self.acp.call("_x.ai/account/usage", json!({})).await;
                format_grok_context(&context)
                    .map(|context| format!("{}\n\n{context}", format_grok_plan_usage(plan)))
            }
            (Err(error), _) | (_, Err(error)) => Err(error.to_string()),
        };
        let mut current = self.current_turn.lock().await;
        match output {
            Ok(text) => {
                self.emit(
                    Some(turn_id.clone()),
                    SessionEventKind::CommandOutput { text },
                )
                .await;
                self.emit(
                    Some(turn_id.clone()),
                    SessionEventKind::TurnCompleted {
                        status: TurnStatus::Completed,
                        stop_reason: "client_command".to_owned(),
                    },
                )
                .await;
            }
            Err(message) => {
                self.emit(
                    Some(turn_id.clone()),
                    SessionEventKind::ProtocolError {
                        message: format!("Grok usage query failed: {message}"),
                    },
                )
                .await;
                self.emit(
                    Some(turn_id.clone()),
                    SessionEventKind::TurnCompleted {
                        status: TurnStatus::Failed,
                        stop_reason: "client_command_failed".to_owned(),
                    },
                )
                .await;
            }
        }
        if current.as_ref() == Some(&turn_id) {
            *current = None;
        }
    }

    /// One sentence into Grok's global inbox. No model turn: `/remember` and
    /// a leading `#` are billed prompts when Grok receives them.
    async fn run_grok_remember(&self, turn_id: TurnId, request: grok_memory::RememberRequest) {
        let text = match request {
            grok_memory::RememberRequest::Empty => {
                "Write the note after /remember or #, as one sentence.".to_owned()
            }
            grok_memory::RememberRequest::Rejected(reason) => reason.to_owned(),
            grok_memory::RememberRequest::Save(line) => {
                match self.grok_save_memory_line(&line).await {
                    Ok(saved) => saved,
                    Err(reason) => reason,
                }
            }
        };
        let mut current = self.current_turn.lock().await;
        self.emit(
            Some(turn_id.clone()),
            SessionEventKind::CommandOutput { text },
        )
        .await;
        self.emit(
            Some(turn_id.clone()),
            SessionEventKind::TurnCompleted {
                status: TurnStatus::Completed,
                stop_reason: "client_command".to_owned(),
            },
        )
        .await;
        if current.as_ref() == Some(&turn_id) {
            *current = None;
        }
    }

    /// Grok's queue names the prompt it runs (1.0.40, measured through a
    /// loopback models endpoint). Besides Synchord's prompts, it begins its
    /// own when a background task or subagent finishes, `task-completed-<id>`
    /// whose text is the reminder the model answers; that reply becomes a turn
    /// the Agent began. A task that finishes during a turn is queued
    /// behind it, and Grok begins it after finishing that turn's prompt but
    /// before answering it: the finished turn ends here, first.
    async fn grok_queue_changed(&self, params: &Value) {
        if params.get("sessionId").and_then(Value::as_str) != Some(self.acp_session_id.as_ref()) {
            return;
        }
        let Some(prompt_id) = params
            .get("runningPromptId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        let begun_by_grok = match self.grok_workflow_origin(prompt_id).await {
            Some(origin) => Some(origin),
            None => {
                grok_prompt_origin(prompt_id, params.get("runningText").and_then(Value::as_str))
            }
        };
        let mut current = self.current_turn.lock().await;
        let mut prompts = self.grok_prompts.lock().await;
        let named = |named: &Option<(TurnId, String)>| {
            named.as_ref().is_some_and(|(_, named)| named == prompt_id)
        };
        // The queue repeats the running prompt while it runs.
        if named(&prompts.user) || named(&prompts.agent) {
            return;
        }
        if let Some(turn_id) = current.clone() {
            let runs_prompt = prompts
                .user
                .as_ref()
                .filter(|(user, _)| *user == turn_id)
                .map(|(_, running)| running.clone());
            let Some(running) = runs_prompt else {
                // Synchord's turn has not been named yet: this is its prompt,
                // unless Grok began its own just before it, in which case the
                // turn shows both.
                if begun_by_grok.is_none()
                    && prompts
                        .agent
                        .as_ref()
                        .is_none_or(|(agent, _)| *agent != turn_id)
                {
                    prompts.user = Some((turn_id, prompt_id.to_owned()));
                }
                return;
            };
            let Some(stop_reason) = prompts.stop_reason(&running).map(str::to_owned) else {
                return;
            };
            drop(prompts);
            self.end_prompt_turn(&turn_id, stop_reason, false).await;
            prompts = self.grok_prompts.lock().await;
        }
        let turn_id = TurnId::new();
        *current = Some(turn_id.clone());
        prompts.agent = Some((turn_id.clone(), prompt_id.to_owned()));
        drop(prompts);
        self.cancel_requested.lock().await.take();
        self.emit(
            Some(turn_id.clone()),
            SessionEventKind::TurnStarted {
                prompt: String::new(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                skill: None,
                origin: Some(begun_by_grok.unwrap_or(TurnOrigin::Agent)),
            },
        )
        .await;
        if prompt_id.starts_with(grok_interject::FALLBACK_PREFIX) {
            self.emit(
                Some(turn_id),
                SessionEventKind::Notice {
                    level: synchord_protocol::NoticeLevel::Info,
                    text: grok_interject::LATE.to_owned(),
                },
            )
            .await;
        }
    }

    /// A background command's end, which Grok reports as `task_completed`
    /// rather than as a final tool update: the tool row in the turn that
    /// started it takes its outcome, output and duration.
    async fn grok_task_completed(&self, params: &Value) -> bool {
        let Some(task) = params.pointer("/update/task_snapshot") else {
            return false;
        };
        let Some(tool_call_id) = task
            .get("task_id")
            .and_then(Value::as_str)
            .and_then(|id| ToolCallId::parse(id).ok())
        else {
            return false;
        };
        let Some((turn_id, title)) = self.tool_owners.lock().await.get(&tool_call_id).cloned()
        else {
            return false;
        };
        self.active_tools.lock().await.remove(&tool_call_id);
        let exit_code = task
            .get("exit_code")
            .and_then(Value::as_i64)
            .and_then(|code| i32::try_from(code).ok());
        let status = if task.get("explicitly_killed").and_then(Value::as_bool) == Some(true) {
            ToolCallStatus::Cancelled
        } else if exit_code == Some(0) {
            ToolCallStatus::Completed
        } else {
            ToolCallStatus::Failed
        };
        let millis = |key: &str| {
            let at = task.get(key)?;
            Some(
                at.get("secs_since_epoch")?.as_u64()? * 1000
                    + at.get("nanos_since_epoch")?.as_u64()? / 1_000_000,
            )
        };
        let duration_ms = millis("end_time")
            .zip(millis("start_time"))
            .and_then(|(end, start)| end.checked_sub(start));
        let killed = status == ToolCallStatus::Cancelled;
        let ended = self
            .grok_tasks
            .lock()
            .await
            .iter_mut()
            .find(|item| item.id == tool_call_id.as_str())
            .map(|item| grok_tasks::ended(item, killed, exit_code, duration_ms))
            .is_some();
        if ended {
            self.publish_grok_tasks().await;
        }
        let detail =
            task.get("command")
                .and_then(Value::as_str)
                .map(|command| ToolDetail::Command {
                    command: tool_text::truncate_line(command, tool_text::TEXT_LIMIT),
                    description: tool_text::description(
                        task.get("description").and_then(Value::as_str),
                    ),
                    cwd: task.get("cwd").and_then(Value::as_str).map(str::to_owned),
                    output: task
                        .get("output")
                        .and_then(Value::as_str)
                        .filter(|output| !output.is_empty())
                        .map(|output| {
                            tool_text::head_and_tail(output, tool_text::COMMAND_OUTPUT_LIMIT)
                        }),
                    exit_code,
                    duration_ms,
                    git_operation: None,
                });
        self.emit(
            Some(turn_id),
            SessionEventKind::ToolCall {
                tool_call_id,
                title,
                status,
                kind: Some(synchord_protocol::ToolKind::Execute),
                detail,
            },
        )
        .await;
        true
    }

    /// `_x.ai/models/update` after open. The opening path applies the one
    /// that arrives before `set_model`; this is a later copy.
    async fn apply_live_grok_catalog(&self, params: &Value) {
        let mut options = self.snapshot.lock().await.config_options.clone();
        let mut models = self.grok_models.lock().await.clone();
        let before = options.clone();
        // After open the selected model stays. Adopting `currentModelId`
        // here would move a conversation that already called `set_model`:
        // the notice names no session.
        if !take_grok_model_catalog(params, &mut models, &mut options, false) {
            return;
        }
        if !grok_catalog_is_partial(&models) {
            remember_grok_models(self.event_journal.root(), &self.agent.version, &models);
        }
        *self.grok_models.lock().await = models;
        if grok_menu_changed(&before, &options) {
            self.emit(
                None,
                SessionEventKind::ConfigOptionsChanged {
                    config_options: options,
                },
            )
            .await;
        }
    }

    /// Keep the conversation's context-window option on the selection Grok
    /// just applied. The option is journaled with the other config options.
    async fn grok_model_changed(&self, update: &Value) -> bool {
        let Some(model_id) = update
            .get("model_id")
            .and_then(Value::as_str)
            .filter(|model_id| !model_id.is_empty())
        else {
            return false;
        };
        let selection = update
            .get("context_window_selection")
            .and_then(positive_u64);
        let current = self.snapshot.lock().await.config_options.clone();
        if self
            .turn_model
            .ignore_model(model_id, config_string_value(&current, "model"))
        {
            return true;
        }
        let models = self.grok_models.lock().await.clone();
        let Ok(config_options) = rebuild_grok_config(&models, &current, model_id, None, selection)
        else {
            return true;
        };
        if config_options != current {
            self.emit(
                None,
                SessionEventKind::ConfigOptionsChanged { config_options },
            )
            .await;
        }
        true
    }

    /// A model attempt Grok says failed. The message is the notice; the raw
    /// notification is not kept. 1.0.46: `type`, `error_type`, `message`.
    async fn grok_retry_notice(&self, update: &Value) -> bool {
        let Some(message) = update
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|message| !message.is_empty())
        else {
            return true;
        };
        let failed = matches!(
            update.get("type").and_then(Value::as_str),
            Some("failed" | "error")
        ) || update.get("error_type").and_then(Value::as_str).is_some();
        let turn_id = self.current_turn.lock().await.clone();
        self.emit(
            turn_id,
            SessionEventKind::Notice {
                level: if failed {
                    synchord_protocol::NoticeLevel::Warning
                } else {
                    synchord_protocol::NoticeLevel::Info
                },
                text: tool_text::truncate_line(message, 240),
            },
        )
        .await;
        true
    }

    /// Emit each new announcement once. A repeated id is the same notice.
    async fn note_grok_announcements(&self, params: &Value) {
        for event in grok_announcement_events(params) {
            let SessionEventKind::Announcement { ref id, .. } = event else {
                continue;
            };
            let fresh = self.grok_seen_announcements.lock().await.insert(id.clone());
            if fresh {
                self.emit(None, event).await;
            }
        }
    }

    /// Keep `tokens_before` and `tokens_after` on the context reading. The
    /// journal would otherwise store this notice with a null payload.
    async fn note_grok_auto_compact(&self, update: &Value) {
        let Some(sizes) = grok_compact::grok_compact_sizes(update) else {
            return;
        };
        let turn_id = self
            .current_turn
            .lock()
            .await
            .as_ref()
            .map(|turn_id| turn_id.as_str().to_owned());
        let snapshot = self.snapshot().await;
        self.event_journal
            .context()
            .update(&self.desktop, &snapshot, |reading| {
                grok_compact::apply_grok_compact_sizes(reading, turn_id, sizes);
            })
            .await;
    }

    /// Grok's own session notifications that Synchord maps. Fragments and
    /// duplicates of something already recorded are consumed and not stored.
    /// Anything else is still recorded as it comes.
    async fn grok_session_notification(&self, params: &Value) -> bool {
        if params.get("sessionId").and_then(Value::as_str) != Some(self.acp_session_id.as_ref()) {
            return false;
        }
        let update = params.get("update").unwrap_or(&Value::Null);
        match update.get("sessionUpdate").and_then(Value::as_str) {
            Some("turn_completed") => self.grok_turn_ended(update).await,
            Some("background_tasks") => self.grok_background_tasks(update).await,
            Some("workflow_updated") => self.grok_workflow_updated(update).await,
            Some("goal_updated") => self.grok_control_update(update).await,
            // `session/set_model` with `_meta.contextWindow` answers with this,
            // not with a config option. 1.0.46: `model_id`, `context_window_selection`.
            Some("model_changed") => self.grok_model_changed(update).await,
            // Manual `/compact` uses this name too. The sizes have to be
            // copied before an unmatched notice is stored with a null payload.
            Some("auto_compact_completed") => {
                self.note_grok_auto_compact(update).await;
                true
            }
            // A child's own `session/update`s follow, under `child_session_id`.
            // Measured 2026-10-05, grok 1.0.46 (`grok_subagents`).
            Some("subagent_spawned") => {
                let turn = self.current_turn.lock().await.clone();
                self.retain_grok_subagents(|views| {
                    let retention = grok_subagents::note_spawn(views, params);
                    if let Some(turn) = &turn {
                        for session_id in &retention.adopt {
                            grok_subagents::remember_turn(views, session_id, turn.as_str());
                        }
                    }
                    retention
                })
                .await;
                true
            }
            Some("subagent_finished") => {
                self.retain_grok_subagents(|views| {
                    let before = finish_is_live(views, params);
                    let changed = grok_subagents::note_finish(views, params);
                    let after = finish_is_live(views, params);
                    grok_subagents::Retention {
                        changed,
                        adopt: Vec::new(),
                        tasks: changed && before != after,
                    }
                })
                .await;
                true
            }
            // One fragment of a tool's arguments. The `tool_call` update
            // already carries the finished `rawInput`. 1.0.46 sends one of
            // these per streamed piece, which is what fills a turn with
            // hundreds of `unknown` lines. The others repeat a fact the
            // transcript already has, or nothing it shows.
            Some(
                "tool_call_delta_chunk"
                | "response_completed"
                | "pending_interaction"
                | "interaction_resolved"
                | "session_summary_generated"
                | "last_turn_summary"
                | "subagent_progress"
                | "task_backgrounded",
            ) => true,
            Some("retry_state") => self.grok_retry_notice(update).await,
            _ => false,
        }
    }

    async fn retain_grok_subagents(
        &self,
        change: impl FnOnce(
            &mut crate::subagent_views::Views<grok_subagents::Source>,
        ) -> grok_subagents::Retention,
    ) {
        let retention = {
            let mut state = self.grok_subagents.lock().await;
            let Ok(views) = &mut *state else {
                return;
            };
            let retention = change(views);
            if retention.changed {
                let parent = self.acp_session_id.as_ref();
                for thread in &retention.adopt {
                    if thread != parent {
                        self.hold.adopt(thread, parent);
                    }
                }
                if let Err(error) =
                    views.save(self.event_journal.root(), self.event_journal.session_id())
                {
                    eprintln!("Cannot retain Grok Build child views: {error}");
                }
            }
            retention
        };
        if retention.tasks {
            self.publish_grok_tasks().await;
        }
    }

    pub async fn list_subagents(&self) -> Result<ListSubagentsResponse, String> {
        let state = self.grok_subagents.lock().await;
        let views = state.as_ref().map_err(|error| error.clone())?;
        Ok(views.list())
    }

    pub async fn read_subagent(&self, id: &str) -> Result<ReadSubagentResponse, String> {
        let state = self.grok_subagents.lock().await;
        let views = state.as_ref().map_err(|error| error.clone())?;
        views.read(id)
    }

    /// Grok lists the session's background commands whenever one starts or
    /// ends; the strip shows them, and a running one can be stopped.
    async fn grok_background_tasks(&self, update: &Value) -> bool {
        let Some(listed) = update.get("tasks").and_then(Value::as_array) else {
            return false;
        };
        let owners: HashMap<String, TurnId> = self
            .tool_owners
            .lock()
            .await
            .iter()
            .map(|(tool_call_id, (turn_id, _))| (tool_call_id.as_str().to_owned(), turn_id.clone()))
            .collect();
        let changed = {
            let mut tasks = self.grok_tasks.lock().await;
            let items = grok_tasks::listed(listed, &tasks, |id| owners.get(id).cloned());
            let changed = *tasks != items;
            *tasks = items;
            changed
        };
        if changed {
            self.publish_grok_tasks().await;
        }
        true
    }

    /// Stop a background command Grok runs for this conversation
    /// (`_x.ai/task/kill`, 1.0.40), end one of its schedules, or cancel one
    /// running subagent (`_x.ai/subagent/cancel`, measured 2026-10-10 on
    /// 1.0.46 and 1.0.50). Grok then tells the model the user stopped a
    /// command, which begins a reply of its own.
    pub async fn stop_task(&self, task_id: &str) -> Result<bool, String> {
        if self.agent.id != AgentKind::Grok {
            return Err("This transport does not support stopping a task".to_owned());
        }
        if self.closing.load(Ordering::Relaxed) {
            return Err("Grok Build process is closed".to_owned());
        }
        if let Some(schedule) = self.grok_schedule(task_id).await {
            return self.stop_grok_schedule(&schedule).await;
        }
        if let Some(stopped) = self.cancel_grok_subagent(task_id).await? {
            return Ok(stopped);
        }
        if !grok_tasks::running(&self.grok_tasks.lock().await, task_id) {
            return Err("The task is not running in this live session".to_owned());
        }
        let reply = self
            .acp
            .call(
                "_x.ai/task/kill",
                json!({"sessionId": self.acp_session_id.as_ref(), "taskId": task_id}),
            )
            .await
            .map_err(|error| format!("Grok Build could not stop the task: {error}"))?;
        // Answered as `{result: {taskId, outcome}}`; `killed` is the outcome
        // measured. The task's own end then arrives as usual.
        let outcome = reply
            .pointer("/result/outcome")
            .or_else(|| reply.get("outcome"))
            .and_then(Value::as_str);
        Ok(outcome == Some("killed"))
    }

    /// Move one foreground command to the background (`_x.ai/terminal/background`,
    /// Grok's Ctrl+B). The reply is not the proof: an unknown id answers at
    /// once with an empty body, and a real id's reply can lag the
    /// `background_tasks` notice. Success is the id appearing in that list.
    pub async fn background_tool(
        &self,
        tool_call_id: &synchord_protocol::ToolCallId,
    ) -> Result<bool, String> {
        if self.agent.id != AgentKind::Grok {
            return Err("This transport does not support backgrounding a tool".to_owned());
        }
        if self.closing.load(Ordering::Relaxed) {
            return Err("Grok Build process is closed".to_owned());
        }
        let id = tool_call_id.as_str().to_owned();
        let tasks = Arc::clone(&self.grok_tasks);
        let watching = id.clone();
        grok_tasks::background_terminal(&self.acp, self.acp_session_id.as_ref(), &id, move || {
            let tasks = Arc::clone(&tasks);
            let id = watching.clone();
            async move { tasks.lock().await.iter().any(|task| task.id == id) }
        })
        .await
    }

    /// One note for a running subagent (`_x.ai/subagent/message`). The process
    /// is started with `GROK_ACTIVE_AGENT_MESSAGES`, which is what registers
    /// the method. Stopping the main turn stays `session/cancel` and does not
    /// cancel the child.
    pub async fn message_task(&self, task_id: &str, prompt: &str) -> Result<bool, String> {
        if self.agent.id != AgentKind::Grok {
            return Err("This Agent's tasks take no messages".to_owned());
        }
        if self.closing.load(Ordering::Relaxed) {
            return Err("Grok Build process is closed".to_owned());
        }
        let prompt = grok_subagents::checked_message(prompt)?.to_owned();
        let running = {
            let state = self.grok_subagents.lock().await;
            match state.as_ref() {
                Ok(views) => grok_subagents::is_running_stop(views, task_id),
                Err(error) => return Err(error.clone()),
            }
        };
        if !running {
            return Err("That subagent is not running in this conversation.".to_owned());
        }
        let reply = self
            .acp
            .call(
                "_x.ai/subagent/message",
                grok_subagents::message_params(self.acp_session_id.as_ref(), task_id, &prompt),
            )
            .await
            .map_err(|error| format!("Grok Build could not take the message: {error}"))?;
        grok_subagents::message_outcome(&reply)?;
        Ok(true)
    }

    /// Cancel one running subagent. `None` when `task_id` is not one.
    /// Measured 2026-10-10: `{sessionId, subagentId}` answers
    /// `{result: {subagentId, cancelled: true, outcome: {kind: "cancelled"}}}`.
    async fn cancel_grok_subagent(&self, task_id: &str) -> Result<Option<bool>, String> {
        let known = {
            let state = self.grok_subagents.lock().await;
            let Ok(views) = state.as_ref() else {
                return Ok(None);
            };
            grok_subagents::is_running_stop(views, task_id)
        };
        if !known {
            return Ok(None);
        }
        let reply = self
            .acp
            .call(
                "_x.ai/subagent/cancel",
                json!({
                    "sessionId": self.acp_session_id.as_ref(),
                    "subagentId": task_id,
                }),
            )
            .await
            .map_err(|error| format!("Grok Build could not stop the subagent: {error}"))?;
        let cancelled = reply
            .pointer("/result/cancelled")
            .or_else(|| reply.pointer("/result/result/cancelled"))
            .or_else(|| reply.get("cancelled"))
            .and_then(Value::as_bool);
        Ok(Some(cancelled == Some(true)))
    }

    /// Cumulative prompt tokens seen on this process. Zero is the baseline
    /// before the first report. Another Agent on this adapter has none.
    pub(crate) async fn reported_tokens(&self) -> Option<synchord_protocol::UsageCounts> {
        if self.agent.id != AgentKind::Grok {
            return None;
        }
        Some(self.grok_spend.lock().await.cumulative())
    }

    /// The cumulative total after `turn`'s prompt, when that prompt reported.
    pub(crate) async fn reported_turn_tokens(
        &self,
        turn: &TurnId,
    ) -> Option<synchord_protocol::UsageCounts> {
        if self.agent.id != AgentKind::Grok {
            return None;
        }
        self.grok_spend.lock().await.for_turn(turn)
    }

    async fn note_grok_prompt_usage(&self, turn: &TurnId, response: &Value) {
        let (Some(prompt_id), Some(usage)) = (
            grok_usage::prompt_id(response),
            response
                .pointer("/_meta/usage")
                .filter(|_| grok_usage::prompt_usage(response).is_some()),
        ) else {
            return;
        };
        self.note_grok_usage(prompt_id, turn, usage).await;
    }

    async fn note_grok_usage(&self, prompt_id: &str, turn: &TurnId, usage: &Value) {
        let Some(counts) = grok_usage::usage_counts(usage) else {
            return;
        };
        let fresh = self
            .grok_spend
            .lock()
            .await
            .observe(prompt_id, turn, counts);
        if fresh {
            self.record_grok_last_report(usage).await;
        }
    }

    /// The context card's last prompt. Occupancy stays whatever
    /// `_x.ai/session/info` last said; this only fills `lastUsage` and `cost`.
    async fn record_grok_last_report(&self, usage: &Value) {
        let Some((tokens, cost)) = grok_usage::last_report(usage) else {
            return;
        };
        self.event_journal
            .context()
            .update(&self.desktop, &self.snapshot().await, |reading| {
                reading.last_usage = Some(tokens);
                reading.cost = cost;
            })
            .await;
    }

    /// Grok reports each prompt it finishes. One it began itself ends its
    /// turn here; Synchord's own end when answered, or when Grok begins a
    /// prompt of its own first (`grok_queue_changed`).
    async fn grok_turn_ended(&self, update: &Value) -> bool {
        let Some(prompt_id) = update.get("prompt_id").and_then(Value::as_str) else {
            return false;
        };
        let stop_reason = update
            .get("stop_reason")
            .and_then(Value::as_str)
            .unwrap_or("end_turn")
            .to_owned();
        let raw_usage = update
            .get("usage")
            .filter(|_| grok_usage::turn_usage(update).is_some());
        let mut current = self.current_turn.lock().await;
        let mut prompts = self.grok_prompts.lock().await;
        if prompts.ended.len() >= GROK_PROMPTS_ENDED_KEPT {
            prompts.ended.pop_front();
        }
        prompts
            .ended
            .push_back((prompt_id.to_owned(), stop_reason.clone()));
        let owner = prompts
            .user
            .iter()
            .chain(prompts.agent.iter())
            .find(|(_, running)| running == prompt_id)
            .map(|(turn, _)| turn.clone());
        let Some((turn_id, _)) = prompts
            .agent
            .take_if(|(_, running)| running.as_str() == prompt_id)
        else {
            drop(prompts);
            drop(current);
            if let (Some(owner), Some(usage)) = (owner, raw_usage) {
                self.note_grok_usage(prompt_id, &owner, usage).await;
            }
            // The live ask/auto slash is not a turn. Its completion names a
            // prompt this conversation did not start.
            return self.grok_policy_prompt.swap(false, Ordering::SeqCst);
        };
        drop(prompts);
        if let Some(usage) = raw_usage {
            self.note_grok_usage(prompt_id, &turn_id, usage).await;
        }
        if current.as_ref() == Some(&turn_id) {
            self.end_prompt_turn(&turn_id, stop_reason, false).await;
            *current = None;
        }
        drop(current);
        // Off the reader's loop, which Grok keeps writing to meanwhile.
        let session = self.clone();
        tokio::spawn(async move { session.refresh_grok_context_usage(Some(turn_id)).await });
        true
    }

    async fn take_cancel_request(&self, turn_id: &TurnId) -> bool {
        let mut requested = self.cancel_requested.lock().await;
        if requested.as_ref() == Some(turn_id) {
            requested.take();
            true
        } else {
            false
        }
    }

    /// Ends the tools still running in a turn. A command Grok moved to the
    /// background belongs to the turn that started it and keeps running when
    /// a later turn ends.
    async fn finish_active_tools(&self, turn_id: &TurnId, status: ToolCallStatus) {
        let elsewhere: Vec<ToolCallId> = self
            .tool_owners
            .lock()
            .await
            .iter()
            .filter(|(_, (owner, _))| owner != turn_id)
            .map(|(tool_call_id, _)| tool_call_id.clone())
            .collect();
        let tools: Vec<_> = self
            .active_tools
            .lock()
            .await
            .extract_if(|tool_call_id, _| !elsewhere.contains(tool_call_id))
            .collect();
        for (tool_call_id, title) in tools {
            self.emit(
                Some(turn_id.clone()),
                SessionEventKind::tool_call(tool_call_id, title, status.clone()),
            )
            .await;
        }
    }

    async fn emit(&self, turn_id: Option<TurnId>, mut kind: SessionEventKind) {
        if let Some(team) = &self.team {
            team.observe_turn(turn_id.as_ref(), &kind);
        }
        // Grok's result of a desktop tool call leaves out the picture it
        // captured.
        if let Some(servers) = &self.desktop_mcp {
            servers
                .attach_capture(&mut kind, &self.event_journal.tool_images())
                .await;
        }
        match &kind {
            SessionEventKind::TurnStarted { .. } => {
                if let Some(turn) = &turn_id {
                    self.inputs.begin(turn.clone()).await;
                    if let Some(servers) = &self.desktop_mcp {
                        servers.begin(turn.clone()).await;
                    }
                }
            }
            SessionEventKind::TurnCompleted { .. } | SessionEventKind::AgentExited { .. } => {
                self.inputs.cancel_all().await;
                if let Some(servers) = &self.desktop_mcp {
                    if matches!(&kind, SessionEventKind::AgentExited { .. }) {
                        servers.close();
                    } else {
                        servers.cancel();
                    }
                }
            }
            _ => {}
        }
        let _delivery = self.event_delivery.lock().await;
        self.event_journal
            .emit(&self.snapshot, &self.desktop, turn_id, kind)
            .await;
    }

    /// A child session's completed file diff, on the turn that spawned it.
    /// The tool row stays out of this conversation. Measured 2026-10-10:
    /// the child's completed `tool_call_update` still carries `type: diff`
    /// with `oldText` and `newText`. Locations alone do not.
    async fn project_child_file_diff(&self, params: &Value) {
        let Some(update) = params.get("update") else {
            return;
        };
        let name = update.get("sessionUpdate").and_then(Value::as_str);
        if !matches!(name, Some("tool_call" | "tool_call_update")) {
            return;
        }
        if update.get("status").and_then(Value::as_str) != Some("completed") {
            return;
        }
        let changes: Vec<ToolFileChange> = acp_file_changes(update)
            .into_iter()
            .filter(|change| change.diff.is_some())
            .collect();
        if changes.is_empty() {
            return;
        }
        let Some(tool_id) = update.get("toolCallId").and_then(Value::as_str) else {
            return;
        };
        let Some(session_id) = params.get("sessionId").and_then(Value::as_str) else {
            return;
        };
        let origin = {
            let state = self.grok_subagents.lock().await;
            let Ok(views) = state.as_ref() else {
                return;
            };
            grok_subagents::origin_turn(views, session_id)
        };
        let Some(origin) = origin else {
            return;
        };
        let Ok(turn_id) = TurnId::parse(origin) else {
            return;
        };
        let Ok(tool_call_id) = ToolCallId::parse(format!("{session_id}:{tool_id}")) else {
            return;
        };
        let kind = SessionEventKind::ToolCall {
            tool_call_id,
            title: String::new(),
            status: ToolCallStatus::Completed,
            kind: None,
            detail: Some(ToolDetail::FileChanges { changes }),
        };
        let _delivery = self.event_delivery.lock().await;
        let Some(diff) = self.event_journal.preview_reported_diff(&turn_id, &kind) else {
            return;
        };
        self.event_journal
            .emit(&self.snapshot, &self.desktop, Some(turn_id), diff)
            .await;
    }
}

/// Whether the initialize response advertises the ACP steering wire protocol.
///
/// An agent that takes a follow-up injected into the running turn says so at
/// `_meta.steering.supported`; both the Codex and the Claude ACP wrappers set
/// it. Synchord used to ask the Agent's name instead, which read a
/// per-transport capability as a per-Agent fact and so hid steering on every
/// Agent but Codex. Reading the advertisement also means an Agent that stops
/// sending it stops being offered steering, without a code change here.
fn advertises_turn_steering(initialized: &Value) -> bool {
    initialized
        .pointer("/_meta/steering/supported")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub(crate) fn session_commands(agent_kind: AgentKind, initialized: &Value) -> Vec<SessionCommand> {
    let commands = initialized
        .get("_meta")
        .map(parse_available_commands)
        .unwrap_or_default();
    if agent_kind == AgentKind::Grok {
        with_grok_client_commands(commands)
    } else {
        commands
    }
}

/// Pull `_x.ai/models/update` off the inbox before `set_model`. 1.0.62
/// queues it during `session/new`. A catalog that still has no window
/// choice waits up to a second. Everything else is parked for the opening
/// drain.
async fn absorb_grok_model_catalog(
    inbox: &mut crate::shared_host::Inbox,
    models: &mut Vec<GrokModelConfig>,
    options: &mut Vec<SessionConfigOption>,
    parked: &mut Vec<RpcInbound>,
    adopt_announced: bool,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    loop {
        while let Ok(inbound) = inbox.try_recv() {
            if !note_opening_catalog(&inbound, models, options, adopt_announced) {
                parked.push(inbound);
            }
        }
        if !grok_catalog_is_partial(models) {
            break;
        }
        let rest = deadline.saturating_duration_since(tokio::time::Instant::now());
        if rest.is_zero() {
            break;
        }
        match timeout(rest, inbox.recv()).await {
            Ok(Some(inbound)) => {
                if !note_opening_catalog(&inbound, models, options, adopt_announced) {
                    parked.push(inbound);
                }
            }
            _ => break,
        }
    }
}

fn note_opening_catalog(
    inbound: &RpcInbound,
    models: &mut Vec<GrokModelConfig>,
    options: &mut Vec<SessionConfigOption>,
    adopt_announced: bool,
) -> bool {
    let RpcInbound::Notification(notification) = inbound else {
        return false;
    };
    if notification.method != "_x.ai/models/update" {
        return false;
    }
    take_grok_model_catalog(&notification.params, models, options, adopt_announced)
}

/// What arrived before the reader, including a model catalog parked while
/// `set_model` ran. Kept together so the opening drain stays one call.
struct OpeningCatalog<'a> {
    queued: Vec<RpcInbound>,
    models: &'a mut Vec<GrokModelConfig>,
    options: &'a mut Vec<SessionConfigOption>,
    /// A conversation closed to messages does not take the catalog.
    apply: bool,
}

/// Drains what the Agent sent while the session opened -- its history
/// replayed, which Synchord keeps itself -- but for what Grok announced then
/// about the session's goal and schedules, which `announced` keeps in order.
fn drain_opening(
    inbox: &mut crate::shared_host::Inbox,
    session_id: &str,
    announced: &mut Vec<Value>,
    held: &mut Vec<RpcInbound>,
    announcements: &mut Vec<Value>,
    files: &mut Vec<Value>,
    catalog: OpeningCatalog<'_>,
) {
    let OpeningCatalog {
        queued,
        models,
        options,
        apply,
    } = catalog;
    let mut pending = queued;
    while let Ok(inbound) = inbox.try_recv() {
        pending.push(inbound);
    }
    for inbound in pending {
        // After `set_model`. Filling the catalog here keeps the model that
        // call just set. Adopting `currentModelId` would undo it: the
        // notice names no session.
        if apply && note_opening_catalog(&inbound, models, options, false) {
            continue;
        }
        let notification = match inbound {
            RpcInbound::Notification(notification) => notification,
            // A question asked while the conversation opened -- Grok's
            // whether to trust its folder -- is answered once it is open.
            request @ RpcInbound::Request(_) => {
                held.push(request);
                continue;
            }
            RpcInbound::ProtocolError(_) => continue,
        };
        // Product announcements arrive while the process is starting, before
        // this conversation's reader exists. Left in the inbox they become an
        // unknown row, or are dropped. They open no turn.
        if notification.method == "_x.ai/announcements/update" {
            announcements.push(notification.params);
            continue;
        }
        // A write during open is the same notice as a later one. Left in the
        // inbox it becomes an unknown row, or is dropped with the rest.
        if notification.method == "_x.ai/fs_notify" {
            files.push(notification.params);
            continue;
        }
        let update = &notification.params["update"];
        let control = match notification.method.as_str() {
            "_x.ai/session_notification" => {
                update.get("sessionUpdate").and_then(Value::as_str) == Some("goal_updated")
            }
            method => method.starts_with("_x.ai/scheduled_task_"),
        };
        if control
            && notification.params.get("sessionId").and_then(Value::as_str) == Some(session_id)
        {
            announced.push(update.clone());
        }
    }
}

/// One `_x.ai/announcements/update`. Items without an id, or with neither a
/// title nor a message, are skipped. `cta` and the other vendor fields are
/// not copied. `dismissible: null` stays absent.
fn grok_announcement_events(params: &Value) -> Vec<SessionEventKind> {
    params
        .get("announcements")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let id = item.get("id").and_then(Value::as_str)?.trim();
            if id.is_empty() {
                return None;
            }
            let title = item
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let message = item
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if title.is_empty() && message.is_empty() {
                return None;
            }
            let severity = item
                .get("severity")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|severity| !severity.is_empty())
                .unwrap_or("info");
            Some(SessionEventKind::Announcement {
                id: tool_text::truncate_line(id, 128),
                title: tool_text::truncate_line(title, 240),
                message: tool_text::truncate_line(message, 2000),
                severity: tool_text::truncate_line(severity, 32),
                dismissible: item.get("dismissible").and_then(Value::as_bool),
            })
        })
        .collect()
}

fn session_start_params(
    cwd: &str,
    session_id: Option<&str>,
    servers: &[Value],
    plugin_dir: Option<&str>,
    auto_mode: bool,
    agent_profile: Option<&str>,
) -> Value {
    let mut params = json!({"cwd": cwd, "mcpServers": servers});
    if let Some(session_id) = session_id {
        params["sessionId"] = Value::String(session_id.to_owned());
    }
    // Per session, on both new and load. 1.0.62 remembers the skills only
    // when this is sent again on a new process. 1.0.70 still does not start
    // the directory's MCP servers from this field; that is `agent --plugin-dir`
    // on the process (`grok_host_spec`). 1.0.89 `autoMode` and `agentProfile`
    // are the same kind of per-session field. Neither is a process key.
    // An empty profile is the configured agent, so the key is omitted.
    let mut meta = serde_json::Map::new();
    if let Some(plugin_dir) = plugin_dir.filter(|dir| !dir.is_empty()) {
        meta.insert("pluginDirs".to_owned(), json!([plugin_dir]));
    }
    if auto_mode {
        meta.insert("autoMode".to_owned(), Value::Bool(true));
    }
    if let Some(profile) = agent_profile.filter(|name| !name.is_empty()) {
        meta.insert("agentProfile".to_owned(), Value::String(profile.to_owned()));
    }
    if !meta.is_empty() {
        params["_meta"] = Value::Object(meta);
    }
    params
}

fn parse_available_commands(value: &Value) -> Vec<SessionCommand> {
    value
        .get("availableCommands")
        .or_else(|| value.get("commands"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|command| {
            let name = command.get("name")?.as_str()?.trim();
            if name.is_empty() || name.chars().any(char::is_whitespace) {
                return None;
            }
            Some(SessionCommand {
                name: name.to_owned(),
                description: command
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("Agent command")
                    .to_owned(),
                input_hint: command
                    .pointer("/input/hint")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                aliases: Vec::new(),
                action: SessionCommandAction::Prompt,
            })
        })
        .collect()
}

fn with_grok_client_commands(commands: Vec<SessionCommand>) -> Vec<SessionCommand> {
    let mut merged = vec![
        SessionCommand {
            name: "model".to_owned(),
            description: "Switch the active Grok Build model".to_owned(),
            input_hint: Some("<model>".to_owned()),
            aliases: vec!["m".to_owned()],
            action: SessionCommandAction::SetConfigOption {
                config_id: "model".to_owned(),
            },
        },
        SessionCommand {
            name: "effort".to_owned(),
            description: "Set reasoning effort for the active Grok Build model".to_owned(),
            input_hint: Some("<level>".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::SetConfigOption {
                config_id: "reasoning_effort".to_owned(),
            },
        },
        SessionCommand {
            name: "context-window".to_owned(),
            description: "Set the context window for this Grok Build conversation".to_owned(),
            input_hint: Some("<tokens>".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::SetConfigOption {
                config_id: "context_window".to_owned(),
            },
        },
        SessionCommand {
            name: "usage".to_owned(),
            description: "Show SpaceXSI account limits and session token usage".to_owned(),
            input_hint: None,
            aliases: vec!["cost".to_owned()],
            action: SessionCommandAction::ShowUsage,
        },
        SessionCommand {
            name: "remember".to_owned(),
            description: "Save one sentence to Grok's long-term memory".to_owned(),
            input_hint: Some("<sentence>".to_owned()),
            aliases: Vec::new(),
            // The desktop sends this as a turn. agentd writes the note and
            // does not forward it (`run_grok_remember`).
            action: SessionCommandAction::Prompt,
        },
    ];
    merged.extend(commands.into_iter().filter_map(|mut command| {
        if [
            "model",
            "m",
            "effort",
            "context-window",
            "usage",
            "cost",
            "remember",
            "imagine",
            "imagine-video",
            "fork",
            "btw",
            "side",
            "rewind",
            "agents",
            "agent",
            "subagents",
            "settings",
            "config",
            "preferences",
            "prefs",
            "permissions",
            "permission-rules",
            "doctor",
            "import-claude",
        ]
        .contains(&command.name.as_str())
        {
            return None;
        }
        match command.name.as_str() {
            "compact" => command.action = SessionCommandAction::CompactSession,
            "context" => command.action = SessionCommandAction::ShowSessionContext,
            // Sent to Grok it opens its terminal's browser; here, the dialog
            // (`grok_memory`).
            "memory" => command.action = SessionCommandAction::ManageMemoryFiles,
            "session-info" => command.aliases = vec!["status".to_owned(), "info".to_owned()],
            // The goal strip's controls send Grok's own `/goal` prompts.
            "goal" => {
                command.action = SessionCommandAction::ManageGoal;
                command.input_hint =
                    Some("<objective> [--budget <tokens>] | pause | resume | clear".to_owned());
            }
            name => {
                if let Some(reason) = unavailable_grok_command_reason(name) {
                    command.action = SessionCommandAction::Unavailable {
                        reason: reason.to_owned(),
                    };
                }
            }
        }
        Some(command)
    }));
    // Grok lists `/memory` only while its memory is on; the instruction files
    // are there either way (`grok_memory`).
    if !merged.iter().any(|command| command.name == "memory") {
        merged.push(SessionCommand {
            name: "memory".to_owned(),
            description: "Open the instruction files Grok Build reads, and its memory".to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::ManageMemoryFiles,
        });
    }
    // Grok's pager's; its ACP catalog leaves it out (`grok_privacy`).
    merged.push(SessionCommand {
        name: "privacy".to_owned(),
        description: "Choose whether SpaceXSI may keep and train on your coding data".to_owned(),
        input_hint: None,
        aliases: Vec::new(),
        action: SessionCommandAction::ManagePrivacy,
    });
    // Grok's pager's `/settings`, with its documented aliases `/config`,
    // `/preferences` and `/prefs` (1.0.89, its slash-command guide). Its ACP
    // catalog leaves the config page out. The dialog is
    // `session.grokSettings.*`, not Muse's contributor setting.
    merged.push(SessionCommand {
        name: "settings".to_owned(),
        description: "Read and change Grok Build's config.toml".to_owned(),
        input_hint: None,
        aliases: vec![
            "config".to_owned(),
            "preferences".to_owned(),
            "prefs".to_owned(),
        ],
        action: SessionCommandAction::ManageGrokSettings,
    });
    merged.push(SessionCommand {
        name: "permissions".to_owned(),
        description: "Add or remove Grok Build's allow, ask and deny permission rules".to_owned(),
        input_hint: None,
        aliases: vec!["permission-rules".to_owned()],
        action: SessionCommandAction::ManagePermissions,
    });
    // Grok's pager asks it with `_x.ai/btw`; its ACP catalog leaves it out.
    merged.push(SessionCommand {
        name: "btw".to_owned(),
        description: "Ask a side question without adding it to this conversation".to_owned(),
        input_hint: Some("[question]".to_owned()),
        aliases: vec!["side".to_owned()],
        action: SessionCommandAction::OpenSideConversation,
    });
    // From its rewind points; the pager's `/rewind` is not in the catalog.
    merged.push(SessionCommand {
        name: "rewind".to_owned(),
        description:
            "Restore files to how they were before a message, and continue from there if you like"
                .to_owned(),
        input_hint: None,
        aliases: Vec::new(),
        action: SessionCommandAction::RewindFiles,
    });
    merged.push(SessionCommand {
        name: "fork".to_owned(),
        description: "Copy this conversation into a new one with its own Grok Build session"
            .to_owned(),
        input_hint: None,
        aliases: Vec::new(),
        action: SessionCommandAction::ForkSession,
    });
    // Grok's pager's, left out of its ACP catalog; sent as the pager sends
    // them (`grok_prompts`).
    merged.push(SessionCommand {
        name: "imagine".to_owned(),
        description: "Generate an image from a text description".to_owned(),
        input_hint: Some("<description>".to_owned()),
        aliases: Vec::new(),
        action: SessionCommandAction::Prompt,
    });
    merged.push(SessionCommand {
        name: "imagine-video".to_owned(),
        description: "Generate a video from a text description".to_owned(),
        input_hint: Some("<description>".to_owned()),
        aliases: Vec::new(),
        action: SessionCommandAction::Prompt,
    });
    // The contract's name. Grok's catalog does not list it; a native prompt
    // of the same name is dropped above so this is the only one.
    merged.push(SessionCommand {
        name: "agents".to_owned(),
        description: "Read this conversation's subagents".to_owned(),
        input_hint: None,
        aliases: vec!["agent".to_owned(), "subagents".to_owned()],
        action: SessionCommandAction::ShowSubagents,
    });
    // A native `/doctor` or `/import-claude` would be sent as a prompt. These
    // open the maintenance page and the import preview instead.
    merged.push(SessionCommand {
        name: "doctor".to_owned(),
        description: "Read Grok Build's doctor, configuration summary and disk use".to_owned(),
        input_hint: None,
        aliases: Vec::new(),
        action: SessionCommandAction::ManageGrokMaintenance,
    });
    merged.push(SessionCommand {
        name: "import-claude".to_owned(),
        description: "Preview Claude Code settings to copy into Grok Build".to_owned(),
        input_hint: None,
        aliases: Vec::new(),
        action: SessionCommandAction::ImportGrokClaude,
    });
    crate::conversation_directory::commands(merged, true)
}

fn unavailable_grok_command_reason(command: &str) -> Option<&'static str> {
    if command.eq_ignore_ascii_case("always-approve") {
        Some(
            "Grok's always-approve policy for this conversation is the Approval control. Synchord does not toggle it from this command.",
        )
    } else {
        None
    }
}

/// Grok's session info as a context reading, or nothing.
///
/// `context.used` and `context.total` are the same fields `/context` renders;
/// a total of zero is refused because a ring cannot be drawn against it.
fn grok_context_usage(response: &Value) -> Option<SessionEventKind> {
    let context = response.get("result").unwrap_or(response).get("context")?;
    let used = context.get("used").and_then(Value::as_u64)?;
    let size = context
        .get("total")
        .and_then(Value::as_u64)
        .filter(|size| *size > 0)?;
    Some(SessionEventKind::ContextUsage { used, size })
}

fn format_grok_context(response: &Value) -> Result<String, String> {
    let info = response.get("result").unwrap_or(response);
    let context = info
        .get("context")
        .ok_or_else(|| "Grok session info omitted context".to_owned())?;
    let used = context_u64(context, "used")?;
    let total = context_u64(context, "total")?;
    let free = context_u64(context, "freeTokens")?;
    let usage_pct = context_u64(context, "usagePct")?;
    let model = info
        .get("modelDisplayName")
        .or_else(|| info.get("model"))
        .and_then(Value::as_str)
        .unwrap_or("Grok Build");
    let turns = info.get("turns").and_then(Value::as_u64).unwrap_or(0);
    let messages = context
        .get("messageCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let tool_calls = context
        .get("toolCallCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let compactions = context
        .get("compactionCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let threshold = context
        .get("autoCompactThresholdPercent")
        .and_then(Value::as_u64);

    let mut output = format!(
        "### Session context\n\n**{}**\n\n| Metric | Value |\n| --- | ---: |\n| Context used | {} / {} tokens ({}%) |\n| Context free | {} tokens |\n| Turns | {} |\n| Messages | {} |\n| Tool calls | {} |\n| Compactions | {} |",
        markdown_table_cell(model),
        format_count(used),
        format_count(total),
        usage_pct,
        format_count(free),
        turns,
        messages,
        tool_calls,
        compactions,
    );
    if let Some(threshold) = threshold {
        output.push_str(&format!("\n| Auto-compact threshold | {threshold}% |"));
    }

    if let Some(categories) = context.get("usageCategories").and_then(Value::as_array)
        && !categories.is_empty()
    {
        output.push_str(
            "\n\n#### Usage breakdown\n\n| Category | Tokens | Detail |\n| --- | ---: | --- |",
        );
        for category in categories {
            let label = category
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("Other");
            let tokens = category.get("tokens").and_then(Value::as_u64).unwrap_or(0);
            let detail = category.get("detail").and_then(Value::as_str).unwrap_or("");
            output.push_str(&format!(
                "\n| {} | {} | {} |",
                markdown_table_cell(label),
                format_count(tokens),
                markdown_table_cell(detail),
            ));
        }
    }
    Ok(output)
}

const GROK_2X_ALLOWANCE_NOT_READ: &str =
    "Grok Build 2.x does not report its allowance in a form Synchord can read yet.";

/// 2.x's allowance for `/usage`, from `_x.ai/account/usage`, read as the
/// account card reads it (`agent_health::grok_plan_window`, 2.0.9).
fn format_grok_plan_usage(answer: Result<Value, RpcTransportError>) -> String {
    let Ok(answer) = answer else {
        return GROK_2X_ALLOWANCE_NOT_READ.to_owned();
    };
    let usage = answer.get("result").unwrap_or(&answer);
    match usage.get("kind").and_then(Value::as_str) {
        Some("modelEndpoint" | "apiKey") => "Grok Build uses an API key or a model endpoint of your own, which has no plan allowance to show.".to_owned(),
        Some("planUsage") => {
            let (plan, window) = crate::agent_health::grok_plan_window(usage);
            let used = window
                .used_percent
                .map_or_else(|| "not reported".to_owned(), |used| format!("{used}%"));
            let resets = usage
                .get("resetsAtMs")
                .and_then(Value::as_i64)
                .and_then(chrono::DateTime::<chrono::Utc>::from_timestamp_millis)
                .map_or_else(
                    || "unknown".to_owned(),
                    |at| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                );
            let mut output = format!(
                "### Grok usage and limits\n\n| Metric | Value |\n| --- | ---: |\n| Subscription | {} |\n| Account limit used | {} |\n| Resets at | {} |",
                markdown_table_cell(plan.as_deref().unwrap_or("Unknown")),
                markdown_table_cell(&used),
                markdown_table_cell(&resets),
            );
            if let Some(mode) = usage
                .pointer("/onDemand/mode")
                .and_then(Value::as_str)
                .filter(|mode| {
                    mode.len() <= 24
                        && mode
                            .chars()
                            .all(|character| character.is_ascii_alphabetic() || character == '_')
                })
            {
                output.push_str(&format!("\n| On-demand | {mode} |"));
            }
            output
        }
        _ => GROK_2X_ALLOWANCE_NOT_READ.to_owned(),
    }
}

fn format_grok_usage(billing: &Value, context: &Value) -> Result<String, String> {
    let config = billing
        .get("config")
        .ok_or_else(|| "Grok billing response omitted config".to_owned())?;
    let used_share = match crate::agent_health::grok_used_share(config) {
        Some(used) => format!("{used}%"),
        None => "not reported".to_owned(),
    };
    let tier = billing
        .get("subscription_tier")
        .or_else(|| billing.get("subscriptionTier"))
        .or_else(|| config.get("subscription_tier"))
        .or_else(|| config.get("subscriptionTier"))
        .and_then(Value::as_str)
        .map(format_grok_subscription_tier)
        .unwrap_or_else(|| "Unknown".to_owned());
    let period = config.get("currentPeriod").unwrap_or(&Value::Null);
    let period_type = period
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("USAGE_PERIOD_TYPE_UNKNOWN")
        .trim_start_matches("USAGE_PERIOD_TYPE_")
        .to_ascii_lowercase();
    let starts = period
        .get("start")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let ends = period
        .get("end")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let mut output = format!(
        "### Grok usage and limits\n\n| Metric | Value |\n| --- | ---: |\n| Subscription | {} |\n| {} limit used | {} |\n| Period starts | {} |\n| Resets at | {} |",
        markdown_table_cell(&tier),
        markdown_table_cell(&period_type),
        markdown_table_cell(&used_share),
        markdown_table_cell(starts),
        markdown_table_cell(ends),
    );
    for (label, key) in [
        ("On-demand cap", "onDemandCap"),
        ("On-demand used", "onDemandUsed"),
        ("Prepaid balance", "prepaidBalance"),
    ] {
        let Some(amount) = config.get(key).and_then(grok_money_val) else {
            continue;
        };
        output.push_str(&format!(
            "\n| {} | {} |",
            markdown_table_cell(label),
            format_grok_money(amount),
        ));
    }
    output.push_str("\n\n");
    output.push_str(&format_grok_context(context)?);
    Ok(output)
}

/// Money fields on the measured billing body are `{"val": n}`. A bare number
/// is accepted. The unit is whatever Grok put in `val`; this reading does not
/// name a currency.
fn grok_money_val(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.get("val").and_then(Value::as_f64))
        .filter(|number| number.is_finite())
}

fn format_grok_money(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.2}")
    }
}

fn format_grok_subscription_tier(tier: &str) -> String {
    match tier.to_ascii_lowercase().as_str() {
        "x_premium_plus" => "X Premium+".to_owned(),
        "x_premium" => "X Premium".to_owned(),
        "x_basic" => "X Basic".to_owned(),
        "supergrok" => "SuperGrok".to_owned(),
        "supergrok_lite" => "SuperGrok Lite".to_owned(),
        "supergrok_plus" => "SuperGrok+".to_owned(),
        "supergrok_heavy" => "SuperGrok Heavy".to_owned(),
        _ => tier.to_owned(),
    }
}

fn context_u64(context: &Value, key: &str) -> Result<u64, String> {
    context
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("Grok session context omitted {key}"))
}

fn format_count(value: u64) -> String {
    let digits = value.to_string();
    let mut formatted = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, character) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            formatted.push(',');
        }
        formatted.push(character);
    }
    formatted
}

pub(crate) fn markdown_table_cell(value: &str) -> String {
    value.replace('|', "\\|").replace(['\r', '\n'], " ")
}

pub(crate) fn parse_acp_config_options(value: &Value) -> Vec<SessionConfigOption> {
    value
        .get("configOptions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|option| {
            let current_value = match option.get("currentValue")? {
                Value::String(value) => SessionConfigValue::String(value.clone()),
                Value::Bool(value) => SessionConfigValue::Boolean(*value),
                _ => return None,
            };
            let choices = option
                .get("options")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|choice| {
                    Some(SessionConfigChoice {
                        value: choice.get("value")?.as_str()?.to_owned(),
                        name: choice
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_else(|| choice["value"].as_str().unwrap_or(""))
                            .to_owned(),
                        description: choice
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    })
                })
                .collect();
            Some(SessionConfigOption {
                id: option.get("id")?.as_str()?.to_owned(),
                name: option.get("name")?.as_str()?.to_owned(),
                description: option
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                category: option
                    .get("category")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                current_value,
                choices,
                change_behavior: SessionConfigChangeBehavior::Live,
            })
        })
        .collect()
}

fn parse_grok_config(value: &Value) -> (Vec<SessionConfigOption>, Vec<GrokModelConfig>) {
    let Some(models) = value.get("models") else {
        return (Vec::new(), Vec::new());
    };
    let current_model = models
        .get("currentModelId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let available_models: Vec<GrokModelConfig> = models
        .get("availableModels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let id = model.get("modelId")?.as_str()?.to_owned();
            let mut reasoning_efforts: Vec<SessionConfigChoice> = model
                .pointer("/_meta/reasoningEfforts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|effort| {
                    let value = effort
                        .get("value")
                        .or_else(|| effort.get("id"))?
                        .as_str()?
                        .to_owned();
                    Some(SessionConfigChoice {
                        name: effort
                            .get("label")
                            .and_then(Value::as_str)
                            .unwrap_or(&value)
                            .to_owned(),
                        value,
                        description: effort
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    })
                })
                .collect();
            // Grok lists its tiers from highest to lowest. Every scale in
            // Synchord reads lowest first, as discovery orders them, and the
            // last one is the one drawn as the top.
            reasoning_efforts.sort_by_key(|choice| crate::agent_registry::tier_rank(&choice.value));
            let (context_windows, default_context_window, reported_context_window) = model
                .get("_meta")
                .map(grok_context_from_meta)
                .unwrap_or((Vec::new(), None, None));
            Some(GrokModelConfig {
                id: id.clone(),
                name: model
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(&id)
                    .to_owned(),
                description: model
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                reasoning_effort: model
                    .pointer("/_meta/reasoningEffort")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                reasoning_efforts,
                context_windows,
                default_context_window,
                reported_context_window,
            })
        })
        .collect();
    let selected_effort = value
        .get("_meta")
        .and_then(|meta| meta.get("x.ai/sessionConfig"))
        .and_then(|config| config.get("options"))
        .and_then(Value::as_array)
        .and_then(|options| {
            options.iter().find(|option| {
                option.get("category").and_then(Value::as_str) == Some("mode")
                    && option.get("selected").and_then(Value::as_bool) == Some(true)
            })
        })
        .and_then(|option| option.get("id"))
        .and_then(Value::as_str)
        .or_else(|| {
            available_models
                .iter()
                .find(|model| model.id == current_model)
                .map(|model| model.reasoning_effort.as_str())
        })
        .unwrap_or_default();

    let selected_window = available_models
        .iter()
        .find(|model| model.id == current_model)
        .and_then(|model| {
            model
                .reported_context_window
                .or(model.default_context_window)
        });
    let config_options = grok_config_options(
        &available_models,
        current_model,
        selected_effort,
        selected_window,
    );
    (config_options, available_models)
}

/// Fill sizes from `initialize`'s model catalog when the session payload left
/// them out. A selection already reported on the session model is left alone.
fn supplement_grok_context_windows(models: &mut [GrokModelConfig], initialized: &Value) {
    let Some(catalog) = initialized
        .pointer("/_meta/modelState/availableModels")
        .and_then(Value::as_array)
    else {
        return;
    };
    for model in models.iter_mut() {
        if model.context_windows.len() >= 2 {
            continue;
        }
        let Some(meta) = catalog.iter().find_map(|entry| {
            (entry.get("modelId").and_then(Value::as_str) == Some(model.id.as_str()))
                .then(|| entry.get("_meta"))
                .flatten()
        }) else {
            continue;
        };
        let (windows, default_window, _) = grok_context_from_meta(meta);
        if windows.len() >= 2 {
            model.context_windows = windows;
            model.default_context_window = default_window;
        }
    }
}

fn refresh_grok_options(
    models: &[GrokModelConfig],
    options: &[SessionConfigOption],
) -> Vec<SessionConfigOption> {
    let Some(model_id) = config_string_value(options, "model") else {
        return options.to_vec();
    };
    let effort = config_string_value(options, "reasoning_effort").unwrap_or("");
    let window =
        config_string_value(options, "context_window").and_then(|value| value.parse().ok());
    grok_config_options(models, model_id, effort, window)
}

fn grok_config_options(
    models: &[GrokModelConfig],
    current_model: &str,
    current_effort: &str,
    current_window: Option<u64>,
) -> Vec<SessionConfigOption> {
    let model_choices = models
        .iter()
        .map(|model| SessionConfigChoice {
            value: model.id.clone(),
            name: model.name.clone(),
            description: model.description.clone(),
        })
        .collect();
    let mut options = vec![SessionConfigOption {
        id: "model".to_owned(),
        name: "Model".to_owned(),
        description: Some("The model used for subsequent turns in this session.".to_owned()),
        category: Some("model".to_owned()),
        current_value: SessionConfigValue::String(current_model.to_owned()),
        choices: model_choices,
        change_behavior: SessionConfigChangeBehavior::Live,
    }];
    if let Some(model) = models.iter().find(|model| model.id == current_model) {
        options.push(SessionConfigOption {
            id: "reasoning_effort".to_owned(),
            name: "Reasoning effort".to_owned(),
            description: Some(
                "Grok currently applies reasoning effort only when creating a session.".to_owned(),
            ),
            category: Some("thought_level".to_owned()),
            current_value: SessionConfigValue::String(current_effort.to_owned()),
            choices: model.reasoning_efforts.clone(),
            change_behavior: SessionConfigChangeBehavior::Live,
        });
        if let Some(window) = chosen_context_window(model, current_window) {
            options.push(SessionConfigOption {
                id: "context_window".to_owned(),
                name: "Context window".to_owned(),
                description: Some(
                    "How many tokens this conversation keeps. A smaller window makes Grok compact sooner.".to_owned(),
                ),
                category: Some("context".to_owned()),
                current_value: SessionConfigValue::String(window.to_string()),
                choices: model
                    .context_windows
                    .iter()
                    .map(|tokens| SessionConfigChoice {
                        value: tokens.to_string(),
                        name: context_window_label(*tokens),
                        description: None,
                    })
                    .collect(),
                change_behavior: SessionConfigChangeBehavior::Live,
            });
        }
    }
    options
}

/// Whether this payload names an effort for `model_id`. An omitted field is
/// not the model's default: a fresh session and a proto3 zero both leave it
/// out, and the journaled choice has to stay.
fn payload_reports_effort(payload: &Value, model_id: &str) -> bool {
    let on_model = payload
        .pointer("/models/availableModels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|model| model.get("modelId").and_then(Value::as_str) == Some(model_id))
        .and_then(|model| model.pointer("/_meta/reasoningEffort"))
        .and_then(Value::as_str)
        .is_some_and(|effort| !effort.is_empty());
    if on_model {
        return true;
    }
    payload
        .pointer("/_meta/x.ai/sessionConfig/options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|option| {
            option.get("category").and_then(Value::as_str) == Some("mode")
                && option.get("selected").and_then(Value::as_bool) == Some(true)
                && option
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| !id.is_empty())
        })
}

fn grok_settings_match(left: &[SessionConfigOption], right: &[SessionConfigOption]) -> bool {
    ["model", "reasoning_effort", "context_window"]
        .into_iter()
        .all(|id| config_string_value(left, id) == config_string_value(right, id))
}

fn grok_choice_values(options: &[SessionConfigOption], id: &str) -> Option<Vec<String>> {
    options.iter().find(|option| option.id == id).map(|option| {
        option
            .choices
            .iter()
            .map(|choice| choice.value.clone())
            .collect()
    })
}

/// The selected model, effort, or window moved, or a choice list did.
fn grok_menu_changed(left: &[SessionConfigOption], right: &[SessionConfigOption]) -> bool {
    if !grok_settings_match(left, right) {
        return true;
    }
    ["model", "reasoning_effort", "context_window"]
        .into_iter()
        .any(|id| grok_choice_values(left, id) != grok_choice_values(right, id))
}

/// Write the account catalog when it names two window sizes. A partial
/// `session/new` list is not this catalog and must not replace it.
fn remember_grok_models(root: &std::path::Path, version: &str, models: &[GrokModelConfig]) {
    if grok_catalog_is_partial(models) {
        return;
    }
    let available: Vec<Value> = models.iter().map(grok_model_as_catalog_entry).collect();
    crate::grok_model_catalog::remember(root, version, &available);
}

/// Offer the last complete catalog while `session/new` is still the short
/// list. The current model stays. Window sizes are left off: the server
/// rejects one sent before its own notice. The notice replaces this menu.
fn offer_remembered_grok_models(
    root: &std::path::Path,
    version: &str,
    models: &mut Vec<GrokModelConfig>,
    options: &mut Vec<SessionConfigOption>,
) {
    if !grok_catalog_is_partial(models) {
        return;
    }
    let Some(current) = config_string_value(options, "model") else {
        return;
    };
    let Some(mut available) = crate::grok_model_catalog::load(root, version) else {
        return;
    };
    if !available
        .iter()
        .any(|model| model.get("modelId").and_then(Value::as_str) == Some(current))
    {
        return;
    }
    for model in &mut available {
        if let Some(meta) = model.get_mut("_meta").and_then(Value::as_object_mut) {
            meta.remove("contextWindows");
            meta.remove("contextWindow");
            meta.remove("totalContextTokens");
        }
    }
    let _ = take_grok_model_catalog(
        &json!({"availableModels": available}),
        models,
        options,
        false,
    );
}

fn grok_model_as_catalog_entry(model: &GrokModelConfig) -> Value {
    let mut meta = json!({
        "reasoningEfforts": model.reasoning_efforts.iter().map(|choice| {
            let mut effort = json!({"value": choice.value, "label": choice.name});
            if let Some(description) = &choice.description {
                effort["description"] = json!(description);
            }
            effort
        }).collect::<Vec<_>>()
    });
    if model.context_windows.len() >= 2 {
        meta["contextWindows"] = json!(model.context_windows);
    }
    if let Some(window) = model.default_context_window {
        meta["totalContextTokens"] = json!(window);
    }
    let mut entry = json!({"modelId": model.id, "name": model.name, "_meta": meta});
    if let Some(description) = &model.description {
        entry["description"] = json!(description);
    }
    entry
}

/// 1.0.62's `session/new` lists two models and no `contextWindows`. The
/// account catalog is that shape until two sizes are known.
fn grok_catalog_is_partial(models: &[GrokModelConfig]) -> bool {
    models.is_empty() || models.iter().all(|model| model.context_windows.len() < 2)
}

/// Apply `_x.ai/models/update`. A partial menu adopts `currentModelId`
/// only when `adopt_announced` is set, which is a new session before
/// `set_model`: on 1.0.62 that id is the model the session is actually
/// using, and it was missing from `session/new`. A loaded session, a
/// later notice, and a menu that already lists two window sizes keep the
/// selected model, so another conversation on the process does not move
/// it. Returns whether `params` was this notice.
fn take_grok_model_catalog(
    params: &Value,
    models: &mut Vec<GrokModelConfig>,
    options: &mut Vec<SessionConfigOption>,
    adopt_announced: bool,
) -> bool {
    let Some(available) = params.get("availableModels").and_then(Value::as_array) else {
        return false;
    };
    if available.is_empty() {
        return true;
    }
    let (_, next) = parse_grok_config(&json!({
        "models": {
            "availableModels": available,
            "currentModelId": params.get("currentModelId").cloned().unwrap_or(Value::Null),
        }
    }));
    if next.is_empty() {
        return true;
    }
    let partial = grok_catalog_is_partial(models);
    let current = config_string_value(options, "model").map(str::to_owned);
    let known = |id: &str| next.iter().any(|model| model.id == id);
    let announced = params
        .get("currentModelId")
        .and_then(Value::as_str)
        .filter(|id| known(id))
        .map(str::to_owned);
    let current_known = current.filter(|id| known(id));
    let model_id = if partial && adopt_announced {
        announced
            .or(current_known)
            .unwrap_or_else(|| next[0].id.clone())
    } else if let Some(current) = current_known {
        current
    } else {
        announced.unwrap_or_else(|| next[0].id.clone())
    };
    let effort = config_string_value(options, "reasoning_effort").map(str::to_owned);
    // The partial list's single size is not the window in use. The real
    // catalog's `totalContextTokens` is.
    let window = if partial {
        None
    } else {
        config_string_value(options, "context_window").and_then(|value| value.parse().ok())
    };
    let Ok(rebuilt) = rebuild_grok_config(&next, options, &model_id, effort.as_deref(), window)
    else {
        return true;
    };
    if grok_menu_changed(options, &rebuilt) {
        *options = rebuilt;
    }
    *models = next;
    true
}

/// Keep a saved model, effort, or context window when `session/load` did not
/// report it. A value the payload does report wins. `replaced` is a load that
/// failed and started a new native session: that payload is the fresh
/// default, not this conversation's choice.
fn restore_omitted_grok_choices(
    models: &[GrokModelConfig],
    loaded: &[SessionConfigOption],
    restored: &[SessionConfigOption],
    payload: &Value,
    replaced: bool,
) -> Result<Vec<SessionConfigOption>, Box<dyn std::error::Error + Send + Sync>> {
    let loaded_model = config_string_value(loaded, "model").unwrap_or("");
    let saved_model = config_string_value(restored, "model")
        .filter(|id| models.iter().any(|model| model.id == *id));
    let model_id = if replaced {
        saved_model.unwrap_or(loaded_model)
    } else if !loaded_model.is_empty() {
        loaded_model
    } else {
        saved_model.unwrap_or(loaded_model)
    };
    if model_id.is_empty() {
        return Ok(loaded.to_vec());
    }
    let model = models.iter().find(|model| model.id == model_id);
    let saved_effort = config_string_value(restored, "reasoning_effort");
    let requested_effort = (replaced || !payload_reports_effort(payload, model_id))
        .then_some(saved_effort)
        .flatten();
    let reported_window = model.and_then(|model| model.reported_context_window);
    let saved_window =
        config_string_value(restored, "context_window").and_then(|value| value.parse().ok());
    let requested_window = (replaced || reported_window.is_none())
        .then_some(saved_window)
        .flatten();
    rebuild_grok_config(models, loaded, model_id, requested_effort, requested_window)
}

fn rebuild_grok_config(
    models: &[GrokModelConfig],
    current_options: &[SessionConfigOption],
    model_id: &str,
    requested_effort: Option<&str>,
    requested_window: Option<u64>,
) -> Result<Vec<SessionConfigOption>, Box<dyn std::error::Error + Send + Sync>> {
    let model = models
        .iter()
        .find(|model| model.id == model_id)
        .ok_or_else(|| format!("unknown Grok model: {model_id}"))?;
    let previous_effort = current_options
        .iter()
        .find(|option| option.id == "reasoning_effort")
        .and_then(|option| match &option.current_value {
            SessionConfigValue::String(value) => Some(value.as_str()),
            SessionConfigValue::Boolean(_) => None,
        });
    let effort = requested_effort
        .or(previous_effort)
        .filter(|effort| {
            model
                .reasoning_efforts
                .iter()
                .any(|choice| choice.value == **effort)
        })
        .unwrap_or(&model.reasoning_effort);
    let previous_window =
        config_string_value(current_options, "context_window").and_then(|value| value.parse().ok());
    let window = requested_window.or(previous_window);
    let mut rebuilt = grok_config_options(models, model_id, effort, window);
    // Carry forward anything this rebuild does not own. The permission mode is
    // decided when the session starts, so a model change must not quietly drop
    // it from the composer. Grok's `yolo` field is not this option.
    let carried: Vec<SessionConfigOption> = current_options
        .iter()
        .filter(|option| {
            option.id != "context_window" && !rebuilt.iter().any(|kept| kept.id == option.id)
        })
        .cloned()
        .collect();
    rebuilt.extend(carried);
    Ok(rebuilt)
}

fn config_string_value<'a>(options: &'a [SessionConfigOption], config_id: &str) -> Option<&'a str> {
    options
        .iter()
        .find(|option| option.id == config_id)
        .and_then(|option| match &option.current_value {
            SessionConfigValue::String(value) => Some(value.as_str()),
            SessionConfigValue::Boolean(_) => None,
        })
}

fn config_bool_value(options: &[SessionConfigOption], config_id: &str) -> Option<bool> {
    options
        .iter()
        .find(|option| option.id == config_id)
        .and_then(|option| match option.current_value {
            SessionConfigValue::Boolean(value) => Some(value),
            SessionConfigValue::String(_) => None,
        })
}

pub(crate) fn validate_config_value(
    option: &SessionConfigOption,
    value: &SessionConfigValue,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    match (&option.current_value, value) {
        (SessionConfigValue::String(_), SessionConfigValue::String(value)) => {
            if !option.choices.is_empty()
                && !option.choices.iter().any(|choice| choice.value == *value)
            {
                return Err(format!("invalid value for {}: {value}", option.name).into());
            }
        }
        (SessionConfigValue::Boolean(_), SessionConfigValue::Boolean(_)) => {}
        _ => return Err(format!("invalid value type for {}", option.name).into()),
    }
    Ok(())
}

fn finish_is_live(
    views: &crate::subagent_views::Views<grok_subagents::Source>,
    params: &Value,
) -> bool {
    let Some(update) = params.get("update") else {
        return false;
    };
    ["child_session_id", "subagent_id"].iter().any(|key| {
        update
            .get(*key)
            .and_then(Value::as_str)
            .is_some_and(|id| grok_subagents::is_live(views, id))
    })
}

fn turn_status(stop_reason: &str, cancel_requested: bool) -> TurnStatus {
    if cancel_requested || stop_reason == "cancelled" {
        TurnStatus::Cancelled
    } else {
        TurnStatus::Completed
    }
}

/// A queued prompt Grok 1.0.40 begins when a background task or subagent
/// finishes: `task-completed-<id>` or `subagent-completed-<id>`, whose text is
/// a reminder whose first line says what finished.
fn grok_prompt_origin(prompt_id: &str, text: Option<&str>) -> Option<TurnOrigin> {
    if !["task-completed-", "subagent-completed-"]
        .iter()
        .any(|prefix| prompt_id.starts_with(prefix))
    {
        return None;
    }
    let summary = text
        .and_then(|text| {
            text.lines()
                .map(str::trim)
                .find(|line| !line.is_empty() && !line.starts_with('<'))
        })
        .map(|line| line.chars().take(240).collect());
    Some(TurnOrigin::BackgroundTask { summary })
}

async fn run_acp_inbox(
    session: AcpSession,
    held: Vec<RpcInbound>,
    mut inbox: crate::shared_host::Inbox,
) {
    for inbound in held {
        handle_inbound(&session, inbound).await;
    }
    while let Some(inbound) = inbox.recv().await {
        handle_inbound(&session, inbound).await;
    }
}

async fn handle_inbound(session: &AcpSession, inbound: RpcInbound) {
    // Grok's subagents -- a workflow's agents among them -- are sessions of
    // their own on the same process, which can reach this conversation's
    // inbox; what they report is theirs, not this conversation's. Their
    // questions still reach the person.
    if session.agent.id == AgentKind::Grok
        && let RpcInbound::Notification(notification) = &inbound
        && notification
            .params
            .get("sessionId")
            .and_then(Value::as_str)
            .is_some_and(|id| id != session.acp_session_id.as_ref())
    {
        // Kept for `session.subagents.list` / `read`. A request, such as a
        // question, is not a notification and still reaches the person.
        if notification.method == "session/update" {
            let params = notification.params.clone();
            let session_id = params
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            session
                .retain_grok_subagents(|views| {
                    let before = grok_subagents::is_live(views, &session_id);
                    let changed = grok_subagents::note_update(views, &params);
                    let after = grok_subagents::is_live(views, &session_id);
                    grok_subagents::Retention {
                        changed,
                        adopt: Vec::new(),
                        tasks: changed && before != after,
                    }
                })
                .await;
            session.project_child_file_diff(&params).await;
        }
        return;
    }
    match inbound {
        RpcInbound::Notification(notification) if notification.method == "session/update" => {
            map_session_update(session, notification.params).await;
        }
        RpcInbound::Notification(notification)
            if notification.method == "_x.ai/sessions/changed"
                && session.agent.id == AgentKind::Grok =>
        {
            // This conversation's model and effort, when the notice names it.
            // The roster is the list. A delete on 1.0.62 was
            // `{upserted: [], removed: [id]}` with no session id, which the
            // old mapper treated as handled and then dropped.
            let _ = map_grok_session_change(session, &notification.params).await;
            if !session.refresh_grok_roster().await {
                let current = session.snapshot.lock().await.resident_sessions.clone();
                if let Some(current) = current
                    && let Some(next) = grok_roster::apply_change(&current, &notification.params)
                {
                    session.publish_grok_roster(next).await;
                }
            }
        }
        RpcInbound::Notification(notification)
            if notification.method == "_x.ai/queue/changed"
                && session.agent.id == AgentKind::Grok =>
        {
            session.grok_queue_changed(&notification.params).await;
        }
        // Grok's echo of a message interjected, recorded as the steer.
        RpcInbound::Notification(notification)
            if notification.method == "_x.ai/session/interjection"
                && session.agent.id == AgentKind::Grok => {}
        RpcInbound::Notification(notification)
            if notification.method == "_x.ai/announcements/update"
                && session.agent.id == AgentKind::Grok =>
        {
            session.note_grok_announcements(&notification.params).await;
        }
        RpcInbound::Notification(notification)
            if notification.method == "_x.ai/fs_notify" && session.agent.id == AgentKind::Grok =>
        {
            if let Some(event) = grok_fs::files_changed(&notification.params) {
                // No turn: a transcript row would repeat the tool row that
                // wrote the file. The Files panel refreshes from this.
                session.emit(None, event).await;
            }
        }
        // 1.0.62 sends the account catalog here, after `session/new`'s
        // partial list. It names no session, so every conversation on the
        // process hears it. A menu that already has two window sizes keeps
        // its selected model.
        RpcInbound::Notification(notification)
            if notification.method == "_x.ai/models/update"
                && session.agent.id == AgentKind::Grok =>
        {
            if !session.history_deleted.load(Ordering::Relaxed) {
                session.apply_live_grok_catalog(&notification.params).await;
            }
        }
        RpcInbound::Notification(notification)
            if notification.method == "_x.ai/session_notification"
                && session.agent.id == AgentKind::Grok
                && session
                    .grok_session_notification(&notification.params)
                    .await => {}
        RpcInbound::Notification(notification)
            if notification.method == "_x.ai/task_completed"
                && session.agent.id == AgentKind::Grok
                && session.grok_task_completed(&notification.params).await => {}
        // Status Grok sends beside the transcript. Each was an `unknown` line
        // on 1.0.46, and the fact it names is already recorded another way.
        RpcInbound::Notification(notification)
            if session.agent.id == AgentKind::Grok
                && grok_status_is_unrecorded(&notification.method) => {}
        RpcInbound::Notification(notification)
            if notification.method.starts_with("_x.ai/scheduled_task_")
                && session.agent.id == AgentKind::Grok
                && notification.params.get("sessionId").and_then(Value::as_str)
                    == Some(session.acp_session_id.as_ref())
                && session
                    .grok_control_update(&notification.params["update"])
                    .await => {}
        RpcInbound::Notification(notification)
            if notification.method == grok_oauth::COMPLETE
                && session.agent.id == AgentKind::Grok =>
        {
            session.grok_elicit_complete(&notification.params);
        }
        RpcInbound::Notification(notification) if notification.method == "$/cancel_request" => {
            if let Some(id) = notification.params.get("requestId") {
                session
                    .inputs
                    .cancel(&serde_json::to_string(id).unwrap_or_default())
                    .await;
            }
        }
        RpcInbound::Notification(notification) => {
            let turn_id = session.current_turn.lock().await.clone();
            session
                .emit(
                    turn_id,
                    SessionEventKind::Unknown {
                        name: notification.method,
                        payload: notification.params,
                    },
                )
                .await;
        }
        RpcInbound::Request(request)
            if session.agent.id == AgentKind::Grok
                && let Some(result) = crate::shared_host::grok_client_hook_result(
                    &request.method,
                    &request.params,
                ) =>
        {
            // Measured on 1.0.52: answering this with method-not-found lets
            // the tool run. `decision: deny` stops it, and Grok writes
            // `Hook denied: <reason>` on the tool row.
            let _ = session.acp.respond_success(request.id, result).await;
        }
        RpcInbound::Request(request) if request.method == "session/request_permission" => {
            // The record is emitted here so its sequence keeps the reader's
            // order, and the answer is awaited off the loop. Awaiting the
            // Desktop inline stalled every later message from this Agent
            // for as long as the dialog was open, and the ACP schema says
            // the opposite is expected of a client: "Clients SHOULD
            // continue accepting tool call updates even after sending a
            // session/cancel notification".
            let pending = announce_permission(session, request).await;
            let session = session.clone();
            tokio::spawn(async move { answer_permission(session, pending).await });
        }
        RpcInbound::Request(request)
            if request.method == grok_trust::METHOD && session.agent.id == AgentKind::Grok =>
        {
            session.grok_folder_trust(request).await;
        }
        RpcInbound::Request(request) if request.method == "elicitation/create" => {
            let parsed = crate::user_input::form(&request.params);
            let turn = session.current_turn.lock().await.clone();
            let valid_session = request.params.get("sessionId").and_then(Value::as_str)
                == Some(session.acp_session_id.as_ref());
            let pending =
                if let (Some((title, fields)), Some(turn), true) = (parsed, turn, valid_session) {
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
                } else {
                    None
                };
            let session = session.clone();
            tokio::spawn(async move {
                let response = match pending {
                    Some(pending) => session.inputs.ask(&session.desktop, pending).await,
                    None => crate::user_input::cancelled(),
                };
                let content = if response.action == synchord_protocol::UserInputAction::Accept {
                    serde_json::to_value(response.values).ok()
                } else {
                    None
                };
                let _ = session
                    .acp
                    .respond_success(
                        request.id,
                        json!({"action": response.action, "content": content}),
                    )
                    .await;
            });
        }
        RpcInbound::Request(request)
            if request.method == grok_questions::METHOD && session.agent.id == AgentKind::Grok =>
        {
            session.grok_ask_user_question(request).await;
        }
        RpcInbound::Request(request)
            if request.method == grok_plan::METHOD && session.agent.id == AgentKind::Grok =>
        {
            session.grok_exit_plan_mode(request).await;
        }
        RpcInbound::Request(request)
            if request.method == grok_oauth::METHOD && session.agent.id == AgentKind::Grok =>
        {
            session.grok_mcp_elicit(request).await;
        }
        RpcInbound::Request(request) => {
            let _ = session
                .acp
                .respond_error(
                    request.id,
                    METHOD_NOT_FOUND,
                    format!("unsupported ACP callback: {}", request.method),
                )
                .await;
        }
        RpcInbound::ProtocolError(error) => {
            let turn_id = session.current_turn.lock().await.clone();
            session
                .emit(
                    turn_id,
                    SessionEventKind::ProtocolError {
                        message: format!("ACP protocol error: {error}"),
                    },
                )
                .await;
        }
    }
}

/// Grok status that names a fact already recorded another way.
///
/// Observed on 1.0.46: `_x.ai/mcp_initialized` is a tool count at startup,
/// `_x.ai/session/prompt_complete` repeats `turn_completed`, and
/// `_x.ai/task_backgrounded` repeats the command the tool row and
/// `background_tasks` already carry.
fn grok_status_is_unrecorded(method: &str) -> bool {
    matches!(
        method,
        "_x.ai/mcp_initialized" | "_x.ai/session/prompt_complete" | "_x.ai/task_backgrounded"
    )
}

async fn map_session_update(session: &AcpSession, params: Value) {
    let update = params.get("update").cloned().unwrap_or(Value::Null);
    let name = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_owned();
    // An empty message chunk is no text; recorded, it could never be named
    // by a feedback range and would void any passage chosen across it.
    if name == "agent_message_chunk"
        && update.pointer("/content/text").and_then(Value::as_str) == Some("")
    {
        return;
    }
    let turn_id = session.current_turn.lock().await.clone();
    let kind = match name.as_str() {
        "agent_message_chunk" | "agent_thought_chunk" => update
            .pointer("/content/text")
            .and_then(Value::as_str)
            .map(|text| {
                if name == "agent_thought_chunk" {
                    SessionEventKind::AgentThoughtChunk {
                        text: text.to_owned(),
                    }
                } else {
                    SessionEventKind::AgentMessageChunk {
                        text: text.to_owned(),
                    }
                }
            })
            .unwrap_or_else(|| SessionEventKind::Unknown {
                name,
                payload: update,
            }),
        "tool_call" | "tool_call_update" => {
            let id = update
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("unknown-tool-call");
            let status = match update.get("status").and_then(Value::as_str) {
                Some("in_progress") => ToolCallStatus::InProgress,
                Some("completed") => ToolCallStatus::Completed,
                Some("failed") => ToolCallStatus::Failed,
                _ => ToolCallStatus::Pending,
            };
            match ToolCallId::parse(id) {
                Ok(tool_call_id) => {
                    // The title the call already has here, if any.
                    let running = session
                        .active_tools
                        .lock()
                        .await
                        .get(&tool_call_id)
                        .cloned();
                    let known = match running {
                        Some(title) => Some(title),
                        None => session
                            .tool_owners
                            .lock()
                            .await
                            .get(&tool_call_id)
                            .map(|(_, title)| title.clone()),
                    };
                    let title = match update.get("title").and_then(Value::as_str) {
                        // Synchord's desktop tools, as the other Agents show
                        // them. Grok 1.0.41 wraps the arguments (`variant:
                        // UseTool`, `tool_input`), and ends the call by its
                        // name alone.
                        Some(title)
                            if crate::desktop_tools::DesktopTool::of_call(title).is_some() =>
                        {
                            let tool = crate::desktop_tools::DesktopTool::of_call(title)
                                .expect("matched above");
                            let raw = &update["rawInput"];
                            let input = raw.get("tool_input").unwrap_or(raw);
                            if input.get("action").is_some() {
                                tool.call_title(input)
                            } else {
                                known.unwrap_or_else(|| title.to_owned())
                            }
                        }
                        Some(title) => title.to_owned(),
                        None => known.unwrap_or_else(|| id.to_owned()),
                    };
                    let mut event =
                        SessionEventKind::tool_call(tool_call_id.clone(), title, status.clone());
                    if let SessionEventKind::ToolCall { detail, kind, .. } = &mut event {
                        *detail = acp_tool_detail(&update);
                        // Grok's opening call names the tool and leaves ACP
                        // `kind` off; a later update may say `other` for a
                        // directory listing. The name is the kind the summary
                        // counts. Other ACP agents are not classified here.
                        if session.agent.id == AgentKind::Grok {
                            *kind = grok_tool_kind(&update);
                        }
                    }
                    if session.agent.id == AgentKind::Grok {
                        grok_media::attach(
                            &mut event,
                            &update,
                            &mut *session.grok_media_prompts.lock().await,
                            &session.event_journal.tool_images(),
                        );
                    }
                    event
                }
                Err(_) => SessionEventKind::Unknown {
                    name,
                    payload: update,
                },
            }
        }
        // Grok reports every mode change, including the model entering or
        // leaving Plan with its own tools.
        "current_mode_update" if session.agent.id == AgentKind::Grok => {
            let current = session.snapshot.lock().await.config_options.clone();
            match update
                .get("currentModeId")
                .and_then(Value::as_str)
                .and_then(|mode| with_grok_mode(&current, mode))
            {
                Some(config_options) => SessionEventKind::ConfigOptionsChanged { config_options },
                None => return,
            }
        }
        "config_option_update" => {
            let config_options = parse_acp_config_options(&update);
            if session.agent.id == AgentKind::Grok
                && let Some(reported) = config_string_value(&config_options, "model")
            {
                let current = session.snapshot.lock().await;
                if session.turn_model.ignore_model(
                    reported,
                    config_string_value(&current.config_options, "model"),
                ) {
                    return;
                }
            }
            if config_options.is_empty() {
                SessionEventKind::Unknown {
                    name,
                    payload: update,
                }
            } else if session.agent.id == AgentKind::Grok {
                let current = session.snapshot.lock().await.config_options.clone();
                SessionEventKind::ConfigOptionsChanged {
                    config_options: with_synchord_grok_options(
                        config_options,
                        &current,
                        &session.grok_models.lock().await,
                    ),
                }
            } else {
                SessionEventKind::ConfigOptionsChanged { config_options }
            }
        }
        // ACP's own context-window update. Codex ACP 1.6.2 builds it from
        // `lastTokenUsage.totalTokens` and `modelContextWindow`, and Claude ACP
        // 0.70.0 from `lastAssistantTotalUsage` and `contextWindowSize`; both
        // send it after a turn. It used to fall through to `Unknown`, so the
        // one number a context control needs was arriving and being discarded.
        //
        // A missing or zero `size` is dropped rather than reported: Codex's own
        // wrapper returns nothing instead of guessing, and an occupancy with no
        // window is not a reading.
        "usage_update" => {
            let used = update.get("used").and_then(Value::as_u64);
            if session.agent.id == AgentKind::Grok {
                let snapshot = session.snapshot().await;
                session
                    .event_journal
                    .context()
                    .update(&session.desktop, &snapshot, |r| {
                        if r.used_tokens != used {
                            r.categories.clear();
                        }
                        r.used_tokens = used;
                        r.window_tokens = update
                            .get("size")
                            .and_then(Value::as_u64)
                            .filter(|n| *n > 0);
                    })
                    .await;
            }
            let size = update.get("size").and_then(Value::as_u64);
            match (used, size) {
                (Some(used), Some(size)) if size > 0 => {
                    SessionEventKind::ContextUsage { used, size }
                }
                _ => SessionEventKind::Unknown {
                    name,
                    payload: update,
                },
            }
        }
        "plan" => match acp_plan(&update) {
            Some(entries) => SessionEventKind::PlanUpdated {
                entries,
                explanation: None,
            },
            None => SessionEventKind::Unknown {
                name,
                payload: update,
            },
        },
        "available_commands_update" => {
            let commands = parse_available_commands(&update);
            if session.agent.id == AgentKind::Grok {
                // An empty catalog is not a change. Overlaying the client
                // commands onto nothing would replace the list the
                // conversation already holds.
                if commands.is_empty() {
                    return;
                }
                let commands = with_grok_client_commands(commands);
                if commands == session.snapshot.lock().await.commands {
                    return;
                }
                SessionEventKind::CommandsChanged { commands }
            } else if commands.is_empty() {
                SessionEventKind::Unknown {
                    name,
                    payload: update,
                }
            } else {
                SessionEventKind::CommandsChanged { commands }
            }
        }
        // Grok's title for its own history. The update carries `title` and
        // nothing else (1.0.46, 1.0.50), and the transcript does not show
        // it. It cannot say who named it; the record can, so the title is
        // published from `summary.json`: at a turn's end (`native_title`),
        // and here once the record holds what was announced, because a
        // title can come after its turn has ended and a rename at any time.
        "session_info_update" if session.agent.id == AgentKind::Grok => {
            if let Some(title) = update.get("title").and_then(Value::as_str) {
                session.title_announced(title).await;
            }
            return;
        }
        _ => SessionEventKind::Unknown {
            name,
            payload: update,
        },
    };
    let mut turn_id = turn_id;
    // Grok clears a finished turn's plan once the turn has ended: the plan
    // is that turn's still.
    if turn_id.is_none() && matches!(kind, SessionEventKind::PlanUpdated { .. }) {
        turn_id = session
            .snapshot
            .lock()
            .await
            .turns
            .last()
            .map(|turn| turn.turn_id.clone());
    }
    if let SessionEventKind::ToolCall {
        tool_call_id,
        title,
        ..
    } = &kind
    {
        let mut owners = session.tool_owners.lock().await;
        match owners.get_mut(tool_call_id) {
            // A command Grok moved to the background reports after its turn.
            Some((owner, known)) => {
                turn_id = Some(owner.clone());
                known.clone_from(title);
            }
            None => {
                if let Some(current) = &turn_id {
                    if owners.len() >= TOOL_OWNERS_KEPT {
                        owners.clear();
                    }
                    owners.insert(tool_call_id.clone(), (current.clone(), title.clone()));
                }
            }
        }
    }
    if let SessionEventKind::ToolCall {
        tool_call_id,
        title,
        status,
        ..
    } = &kind
    {
        let mut active_tools = session.active_tools.lock().await;
        match status {
            ToolCallStatus::Pending | ToolCallStatus::InProgress => {
                active_tools.insert(tool_call_id.clone(), title.clone());
            }
            ToolCallStatus::Completed | ToolCallStatus::Cancelled | ToolCallStatus::Failed => {
                active_tools.remove(tool_call_id);
            }
        }
    }
    session.emit(turn_id, kind).await;
}

async fn map_grok_session_change(session: &AcpSession, params: &Value) -> bool {
    // `_x.ai/sessions/changed.yolo` stayed true after `/always-approve off` in
    // the 1.0.24 capture. Refresh model/effort from this notification; never
    // take the permission mode from `yolo`.
    let Some(upserted) = params.get("upserted").and_then(Value::as_array) else {
        return false;
    };
    let Some(changed) = upserted.iter().find(|changed| {
        changed.get("sessionId").and_then(Value::as_str) == Some(session.acp_session_id.as_ref())
    }) else {
        // Another conversation on the process this one shares.
        return true;
    };
    let current_options = session.snapshot.lock().await.config_options.clone();
    let Some(model_id) = changed
        .get("modelId")
        .and_then(Value::as_str)
        .or_else(|| config_string_value(&current_options, "model"))
    else {
        return false;
    };
    let requested_effort = changed
        .get("reasoningEffort")
        .and_then(Value::as_str)
        .or_else(|| config_string_value(&current_options, "reasoning_effort"));
    let models = session.grok_models.lock().await.clone();
    let Ok(config_options) =
        rebuild_grok_config(&models, &current_options, model_id, requested_effort, None)
    else {
        return false;
    };
    if config_options != current_options {
        session
            .emit(
                None,
                SessionEventKind::ConfigOptionsChanged { config_options },
            )
            .await;
    }
    true
}

/// A permission request the Agent is waiting on, recorded in the reader's order.
struct PendingPermission {
    request_id: synchord_protocol::RpcId,
    approval_id: ApprovalId,
    turn_id: TurnId,
    title: String,
    options: Vec<ApprovalOption>,
    detail: Option<ApprovalDetail>,
}

/// One path in an approval, bounded before it is recorded.
const ACP_PATH_LIMIT: usize = 512;

/// What an ACP permission request is asking for, beyond its title.
///
/// `session/request_permission` carries the whole tool call: its `rawInput`,
/// the files its `content` diffs touch, and the `locations` it names. The
/// dialog used only `title`, which for an edit is a sentence and for a command
/// may be a summary rather than the argv that will run.
///
/// File display patches use only ACP's reported `oldText`/`newText`.
/// ACP's `plan` update: the Agent's to-do list, whole each time. Grok Build
/// sends it whenever its to-do tool writes, and marks a dropped item
/// `completed` with `cancelled` in its metadata (1.0.41 source,
/// `plan_entry_from_todo_item`). `None`: not a list Synchord can read.
fn acp_plan(update: &Value) -> Option<Vec<synchord_protocol::PlanEntry>> {
    use synchord_protocol::{PlanEntry, PlanEntryStatus};
    let entries = update.get("entries")?.as_array()?;
    Some(
        entries
            .iter()
            .filter_map(|entry| {
                let content = entry.get("content")?.as_str()?.trim();
                if content.is_empty() {
                    return None;
                }
                let cancelled = entry
                    .pointer("/_meta/cancelled")
                    .or_else(|| entry.pointer("/meta/cancelled"))
                    .and_then(Value::as_bool)
                    == Some(true);
                let status = match entry.get("status")?.as_str()? {
                    _ if cancelled => PlanEntryStatus::Cancelled,
                    "pending" => PlanEntryStatus::Pending,
                    "in_progress" => PlanEntryStatus::InProgress,
                    "completed" => PlanEntryStatus::Completed,
                    _ => return None,
                };
                Some(PlanEntry {
                    content: tool_text::truncate_line(content, 1024),
                    status,
                })
            })
            .take(100)
            .collect(),
    )
}

fn acp_str<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a str> {
    value
        .and_then(|value| value.get(key))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

pub(crate) fn acp_tool_call_detail(call: &Value) -> Option<ApprovalDetail> {
    let raw = call.get("rawInput");
    let command = acp_str(raw, "command").map(|command| ToolDetail::Command {
        command: tool_text::truncate_line(command, tool_text::TEXT_LIMIT),
        description: tool_text::description(acp_str(raw, "description")),
        cwd: acp_str(raw, "cwd").map(|cwd| tool_text::truncate_line(cwd, ACP_PATH_LIMIT)),
        output: None,
        exit_code: None,
        duration_ms: None,
        git_operation: None,
    });
    let tool = command
        .or_else(|| {
            let changes = acp_file_changes(call);
            (!changes.is_empty()).then_some(ToolDetail::FileChanges { changes })
        })
        .or_else(|| {
            raw.and_then(|raw| tool_text::json_described(raw, tool_text::TEXT_LIMIT))
                .map(|input| ToolDetail::Text {
                    input: Some(input),
                    output: None,
                    images: None,
                })
        })
        .or_else(|| {
            // Locations describe referenced files, including read-only calls.
            // Without diff content they do not establish a file modification.
            call.get("locations")
                .and_then(|locations| tool_text::json_described(locations, tool_text::TEXT_LIMIT))
                .map(|input| ToolDetail::Text {
                    input: Some(input),
                    output: None,
                    images: None,
                })
        });
    ApprovalDetail {
        tool,
        ..ApprovalDetail::default()
    }
    .into_option()
}

/// What a `tool_call` / `tool_call_update` reported, for the transcript.
///
/// Command output arrives on these updates and used to be dropped. Approvals
/// already read `rawInput` and the diff paths; this fills command output from
/// `content` and `rawOutput`, and classifies file creates vs edits. ACP does
/// sends before/after text, which becomes a display patch. An update that
/// named no command, diff or text keeps `detail` unset, as before.
/// A replayed `tool_call` or `tool_call_update` as native history shows it:
/// the live mapping without a running session to name an untitled call.
pub(crate) fn acp_history_tool_event(update: &Value) -> Option<SessionEventKind> {
    let id = update.get("toolCallId").and_then(Value::as_str)?;
    let status = match update.get("status").and_then(Value::as_str) {
        Some("in_progress") => ToolCallStatus::InProgress,
        Some("completed") => ToolCallStatus::Completed,
        Some("failed") => ToolCallStatus::Failed,
        _ => ToolCallStatus::Pending,
    };
    let tool_call_id = ToolCallId::parse(id).ok()?;
    let title = update
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(id)
        .to_owned();
    let mut event = SessionEventKind::tool_call(tool_call_id, title, status);
    if let SessionEventKind::ToolCall { detail, kind, .. } = &mut event {
        *detail = acp_tool_detail(update);
        *kind = grok_tool_kind(update);
    }
    Some(event)
}

/// What kind of work a Grok Build tool does, when the update names it.
///
/// Measured on Grok Build 1.0.50 as installed and on a scratch 1.0.52 (one
/// `grok-4.5` turn at `low`):
/// the opening `tool_call` carries `_meta["x.ai/tool"].name` and no top-level
/// `kind`. The following `tool_call_update` adds ACP's `kind` (`read`,
/// `search`, `execute`, `edit`, `fetch`) plus `other` for `list_dir` and
/// `think` for `todo_write`. Later updates omit both. A display title such
/// as `Read \`path\`` is not the tool name. Unknown tools stay unset, so a
/// step summary keeps calling them other rather than a guessed kind.
pub(crate) fn grok_tool_kind(update: &Value) -> Option<ToolKind> {
    let named = update
        .pointer("/_meta/x.ai/tool/name")
        .and_then(Value::as_str)
        .and_then(grok_named_kind)
        .or_else(|| {
            update
                .get("title")
                .and_then(Value::as_str)
                .and_then(grok_named_kind)
        });
    if named.is_some() {
        return named;
    }
    if let Some(kind) = update
        .pointer("/rawInput/variant")
        .and_then(Value::as_str)
        .and_then(grok_variant_kind)
    {
        return Some(kind);
    }
    match update.get("kind").and_then(Value::as_str) {
        Some("execute") => Some(ToolKind::Execute),
        Some("edit") => Some(ToolKind::Edit),
        Some("read") => Some(ToolKind::Read),
        Some("search") => Some(ToolKind::Search),
        Some("fetch") => Some(ToolKind::Fetch),
        _ => None,
    }
}

/// A tool name stored as a journal title, and nothing that only looks like one.
///
/// Grok's opening `tool_call` titles itself with the tool name. Synchord
/// keeps that title and does not keep `_meta`. A later update uses a display
/// title or the search text, and omits the kind. Hydration keeps the first
/// kind it saw, so only an exact tool name is filled in.
fn grok_journal_title_kind(title: &str) -> Option<ToolKind> {
    if title.is_empty()
        || !title
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':'))
    {
        return None;
    }
    grok_named_kind(title)
}

/// Fill kinds on Grok events that were journaled before the live classifier,
/// when the title is still the tool name. An event that already has a kind,
/// and a display title, stay as stored. This does not write the journal.
pub(crate) fn fill_grok_journaled_kinds(events: &mut [synchord_protocol::SessionEvent]) {
    for event in events {
        if let SessionEventKind::ToolCall { kind, title, .. } = &mut event.event
            && kind.is_none()
            && let Some(filled) = grok_journal_title_kind(title)
        {
            *kind = Some(filled);
        }
    }
}

fn grok_named_kind(name: &str) -> Option<ToolKind> {
    if crate::desktop_tools::DesktopTool::of_call(name).is_some() || name.contains("__") {
        return Some(ToolKind::Mcp);
    }
    Some(match name {
        "read_file" | "list_dir" => ToolKind::Read,
        "grep" | "web_search" | "search_tool" => ToolKind::Search,
        "run_terminal_command"
        | "kill_command_or_subagent"
        | "get_command_or_subagent_output"
        | "wait_commands_or_subagents"
        | "monitor" => ToolKind::Execute,
        "search_replace" | "write" => ToolKind::Edit,
        "web_fetch" | "open_page" | "open_page_with_find" => ToolKind::Fetch,
        "spawn_subagent" | "workflow" => ToolKind::Agent,
        "use_tool" => ToolKind::Mcp,
        _ => return None,
    })
}

/// `rawInput.variant` on the update that follows the opening call, when the
/// tool name was not repeated. Measured variants are the 1.0.50 names above.
fn grok_variant_kind(variant: &str) -> Option<ToolKind> {
    Some(match variant {
        "ReadFile" | "ListDir" => ToolKind::Read,
        "Grep" | "WebSearch" => ToolKind::Search,
        "Bash" | "TaskOutput" => ToolKind::Execute,
        "SearchReplace" | "Write" => ToolKind::Edit,
        "WebFetch" => ToolKind::Fetch,
        "UseTool" => ToolKind::Mcp,
        _ => return None,
    })
}

fn acp_tool_detail(update: &Value) -> Option<ToolDetail> {
    let changes = acp_file_changes(update);
    if !changes.is_empty() {
        return Some(ToolDetail::FileChanges { changes });
    }
    let output = acp_command_output(update);
    let raw_output = update.get("rawOutput");
    let exit_code = raw_output
        .and_then(|raw| raw.get("exit_code"))
        .and_then(Value::as_i64)
        .and_then(|code| i32::try_from(code).ok());
    match acp_tool_call_detail(update).and_then(|detail| detail.tool) {
        Some(ToolDetail::Command {
            command,
            description,
            cwd,
            ..
        }) => Some(ToolDetail::Command {
            command,
            description: description
                .or_else(|| tool_text::description(acp_str(raw_output, "description"))),
            cwd: cwd.or_else(|| {
                acp_str(raw_output, "current_dir")
                    .map(|cwd| tool_text::truncate_line(cwd, ACP_PATH_LIMIT))
            }),
            output,
            exit_code,
            duration_ms: None,
            git_operation: None,
        }),
        Some(ToolDetail::Text { input, images, .. }) => Some(ToolDetail::Text {
            input,
            output: acp_text_output(update),
            images,
        }),
        Some(other) => Some(other),
        None => acp_str(raw_output, "command")
            .map(|command| ToolDetail::Command {
                command: tool_text::truncate_line(command, tool_text::TEXT_LIMIT),
                description: tool_text::description(acp_str(raw_output, "description")),
                cwd: acp_str(raw_output, "current_dir")
                    .map(|cwd| tool_text::truncate_line(cwd, ACP_PATH_LIMIT)),
                output,
                exit_code,
                duration_ms: None,
                git_operation: None,
            })
            .or_else(|| {
                acp_text_output(update).map(|output| ToolDetail::Text {
                    input: None,
                    output: Some(output),
                    images: None,
                })
            }),
    }
}

fn acp_command_output(update: &Value) -> Option<ToolText> {
    // Opening execute updates put the description in `content` and have no
    // `rawOutput`. Output is only the text that arrived with the result.
    // A hook deny is the exception: 1.0.52 sends `status: failed`, the
    // sentence `Hook denied: …` in `content`, and often `rawInput` with no
    // `rawOutput`. Dropping that sentence left the tool row with no line.
    if update.get("rawOutput").is_none() {
        return (update.get("status").and_then(Value::as_str) == Some("failed"))
            .then(|| acp_content_text(update))
            .filter(|text| !text.is_empty())
            .map(|text| tool_text::head(&text, tool_text::TEXT_LIMIT));
    }
    let text = acp_content_text(update);
    let truncated = update
        .pointer("/rawOutput/truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let total_bytes = update
        .pointer("/rawOutput/total_bytes")
        .and_then(Value::as_u64);
    if text.is_empty() && !truncated {
        return None;
    }
    let mut output = tool_text::head_and_tail(&text, tool_text::COMMAND_OUTPUT_LIMIT);
    let kept = (text.len() as u64).saturating_sub(output.omitted_bytes.unwrap_or(0));
    let original = if truncated {
        total_bytes
            .unwrap_or(text.len() as u64)
            .max(text.len() as u64)
    } else {
        text.len() as u64
    };
    let omitted = original.saturating_sub(kept);
    output.omitted_bytes = (omitted > 0).then_some(omitted);
    if truncated && output.omitted_bytes.is_none() {
        output.omitted_bytes = total_bytes.filter(|bytes| *bytes > 0).or(Some(1));
    }
    Some(output)
}

fn acp_text_output(update: &Value) -> Option<ToolText> {
    let text = acp_content_text(update);
    (!text.is_empty()).then(|| tool_text::head(&text, tool_text::TEXT_LIMIT))
}

fn acp_content_text(update: &Value) -> String {
    update
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|entry| entry.get("type").and_then(Value::as_str) == Some("content"))
        .filter_map(|entry| entry.pointer("/content/text").and_then(Value::as_str))
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Only diff content establishes changes. Locations alone can describe reads.
/// Render the supplied before/after text; never read the workspace to fill
/// missing evidence or infer changes from locations alone.
fn acp_file_changes(call: &Value) -> Vec<ToolFileChange> {
    let mut changes: Vec<ToolFileChange> = Vec::new();
    let mut budget = tool_text::FILE_DIFF_BUDGET;
    for entry in call
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|entry| entry.get("type").and_then(Value::as_str) == Some("diff"))
    {
        if let Some(path) = entry.get("path").and_then(Value::as_str) {
            // An absent, null, or empty `oldText` is ACP's way of saying the
            // file is new. Grok Build sends `oldText: ""` for a create.
            let change = match entry.get("oldText") {
                None | Some(Value::Null) => FileChangeKind::Added,
                Some(Value::String(old)) if old.is_empty() => FileChangeKind::Added,
                _ => FileChangeKind::Modified,
            };
            let old = match entry.get("oldText") {
                None | Some(Value::Null) => Some(""),
                Some(value) => value.as_str(),
            };
            let diff = old
                .zip(entry.get("newText").and_then(Value::as_str))
                .map(|(old, new)| crate::file_diffs::from_text(path, &change, old, new))
                .map(|diff| {
                    let mut shown = tool_text::head(&diff.text, budget);
                    let omitted = shown
                        .omitted_bytes
                        .unwrap_or(0)
                        .saturating_add(diff.omitted_bytes.unwrap_or(0));
                    shown.omitted_bytes = (omitted > 0).then_some(omitted);
                    budget = budget.saturating_sub(shown.text.len());
                    shown
                });
            let next = ToolFileChange {
                path: tool_text::truncate_line(path, ACP_PATH_LIMIT),
                change,
                move_path: None,
                diff,
            };
            if let Some(old) = changes.iter_mut().find(|old| old.path == next.path) {
                *old = next;
            } else if changes.len() < tool_text::FILE_CHANGES_MAX {
                changes.push(next);
            }
        }
    }
    changes
}

async fn announce_permission(
    session: &AcpSession,
    request: synchord_protocol::RpcRequest,
) -> PendingPermission {
    let approval_id = ApprovalId::new();
    let turn_id = session
        .current_turn
        .lock()
        .await
        .clone()
        .unwrap_or_default();
    let title = request
        .params
        .pointer("/toolCall/title")
        .and_then(Value::as_str)
        .unwrap_or("Tool permission")
        .to_owned();
    let detail = request
        .params
        .get("toolCall")
        .and_then(acp_tool_call_detail);
    let options: Vec<ApprovalOption> = request
        .params
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|option| {
            Some(ApprovalOption {
                option_id: option.get("optionId")?.as_str()?.to_owned(),
                label: option
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("Select")
                    .to_owned(),
            })
        })
        .collect();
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
    PendingPermission {
        request_id: request.id,
        approval_id,
        turn_id,
        title,
        options,
        detail,
    }
}

async fn answer_permission(session: AcpSession, pending: PendingPermission) {
    let PendingPermission {
        request_id,
        approval_id,
        turn_id,
        title,
        options,
        detail,
    } = pending;
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
    session
        .pending_permissions
        .lock()
        .await
        .insert(approval_id.clone(), cancel_tx);

    let ask = session.desktop.call(
        "approval.request",
        serde_json::to_value(ApprovalRequest {
            session_id: session.id().await,
            turn_id,
            approval_id: approval_id.clone(),
            title,
            options: options.clone(),
            detail,
        })
        .expect("approval requests serialize"),
    );
    let outcome = tokio::select! {
        // Biased so the cancel wins a tie: the ACP client MUST answer a pending
        // permission with `cancelled` once it has sent `session/cancel`, and
        // refusing a tool call the user stopped is the safe end of that race
        // either way.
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
                eprintln!("failed to dismiss a cancelled ACP approval: {error}");
            }
            json!({"outcome": {"outcome": "cancelled"}})
        }
        response = ask => response
            .ok()
            .and_then(|value| serde_json::from_value::<ApprovalResponse>(value).ok())
            .and_then(|response| response.option_id)
            .filter(|selected| options.iter().any(|option| option.option_id == *selected))
            .map_or_else(
                || json!({"outcome": {"outcome": "cancelled"}}),
                |option_id| json!({"outcome": {"outcome": "selected", "optionId": option_id}}),
            ),
    };
    session
        .pending_permissions
        .lock()
        .await
        .remove(&approval_id);
    if let Err(error) = session.acp.respond_success(request_id, outcome).await {
        eprintln!("failed to answer ACP permission request: {error}");
    }
}

/// Tell the conversation its Agent exited when the shared process ends,
/// unless it closed first.
async fn monitor_host(session: AcpSession) {
    let mut exit = session.hold.host().exit();
    loop {
        let exited = *exit.borrow_and_update();
        match exited {
            Some(exit_code) => {
                if !session.closing.load(Ordering::Relaxed) {
                    session.event_journal.composer_shell.cancel(None);
                    let mut current = session.current_turn.lock().await;
                    let turn_id = current.clone();
                    if let Some(turn_id) = &turn_id {
                        session.restore_grok_model(turn_id).await;
                        session
                            .finish_active_tools(turn_id, ToolCallStatus::Failed)
                            .await;
                        session
                            .emit(
                                Some(turn_id.clone()),
                                SessionEventKind::ProtocolError {
                                    message: "ACP Agent process exited during the active turn"
                                        .to_owned(),
                                },
                            )
                            .await;
                        session
                            .emit(
                                Some(turn_id.clone()),
                                SessionEventKind::TurnCompleted {
                                    status: TurnStatus::Failed,
                                    stop_reason: "agent_exited".to_owned(),
                                },
                            )
                            .await;
                        current.take();
                    }
                    drop(current);
                    session
                        .emit(turn_id, SessionEventKind::AgentExited { exit_code })
                        .await;
                    crate::side_questions::process_ended(&session, exit_code).await;
                }
                break;
            }
            None => {
                tokio::select! {
                    changed = exit.changed() => if changed.is_err() { break },
                    _ = session.stopped.notified() => break,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ACP's `title` is prose the Agent writes. For an execute call the argv
    /// is in `rawInput`, and the argv is what the decision is about.
    #[test]
    fn an_execute_permission_carries_the_argv_and_its_directory() {
        let detail = acp_tool_call_detail(&json!({
            "toolCallId": "call-1",
            "title": "Run the test suite",
            "kind": "execute",
            "rawInput": {"command": "pytest -q", "cwd": "/home/user/project"},
        }))
        .expect("detail");
        let Some(ToolDetail::Command { command, cwd, .. }) = detail.tool else {
            panic!("an execute permission is a command: {detail:?}");
        };
        assert_eq!(command, "pytest -q");
        assert_eq!(cwd.as_deref(), Some("/home/user/project"));
    }

    /// Grok Build says what each command is for (`description`, recorded on
    /// 1.0.52): in `rawInput` while the command runs and in `rawOutput` when
    /// it ends, an update that carries no `rawInput`. Either way it stays.
    #[test]
    fn a_grok_command_keeps_its_description_to_the_end() {
        let running = acp_tool_detail(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-1",
            "kind": "execute",
            "title": "Execute `git fetch origin`",
            "content": [{"type": "content", "content": {"type": "text", "text": "Fetch origin"}}],
            "rawInput": {"variant": "Bash", "command": "git fetch origin", "description": "Fetch origin", "is_background": false},
        }));
        let Some(ToolDetail::Command {
            description,
            output,
            ..
        }) = running
        else {
            panic!("{running:?}")
        };
        assert_eq!(description.as_deref(), Some("Fetch origin"));
        assert!(output.is_none(), "the sentence is not output");
        let ended = acp_tool_detail(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-1",
            "status": "completed",
            "content": [{"type": "content", "content": {"type": "text", "text": "fetched"}}],
            "rawOutput": {"type": "bash", "command": "git fetch origin", "description": "Fetch origin",
                "exit_code": 0, "current_dir": "/w", "output": "fetched"},
        }));
        let Some(ToolDetail::Command {
            command,
            description,
            exit_code,
            ..
        }) = ended
        else {
            panic!("{ended:?}")
        };
        assert_eq!(command, "git fetch origin");
        assert_eq!(description.as_deref(), Some("Fetch origin"));
        assert_eq!(exit_code, Some(0));
    }

    /// ACP before/after evidence renders as patches on approvals and tools.
    #[test]
    fn an_edit_permission_shows_only_its_reported_file_changes() {
        let detail = acp_tool_call_detail(&json!({
            "toolCallId": "call-2",
            "title": "Update two files",
            "kind": "edit",
            "content": [
                {"type": "diff", "path": "/repo/src/main.rs", "oldText": "a", "newText": "b"},
                {"type": "diff", "path": "/repo/NEW.md", "newText": "created"},
                {"type": "diff", "path": "/repo/EMPTY.md", "oldText": "", "newText": "also created"},
                {"type": "content", "content": {"type": "text", "text": "ignored"}},
            ],
        }))
        .expect("detail");
        let Some(ToolDetail::FileChanges { changes }) = detail.tool else {
            panic!("an edit permission is a file change: {detail:?}");
        };
        assert_eq!(changes.len(), 3);
        assert_eq!(changes[0].path, "/repo/src/main.rs");
        assert_eq!(changes[0].change, FileChangeKind::Modified);
        // No `oldText` is ACP's way of saying the file does not exist yet.
        assert_eq!(changes[1].change, FileChangeKind::Added);
        // Grok Build sends `oldText: ""` for a create (edit.ndjson:68).
        assert_eq!(changes[2].change, FileChangeKind::Added);
        assert!(
            changes[0]
                .diff
                .as_ref()
                .unwrap()
                .text
                .contains("-a\n\\ No newline at end of file\n+b")
        );
        assert!(changes[1].diff.as_ref().unwrap().text.contains("+created"));
        assert!(
            changes[2]
                .diff
                .as_ref()
                .unwrap()
                .text
                .contains("+also created")
        );
    }

    /// A location is a reference, not evidence of a pending modification.
    #[test]
    fn permission_locations_do_not_invent_file_changes() {
        for kind in ["read", "edit"] {
            let detail = acp_tool_call_detail(&json!({
                "toolCallId": "call-3",
                "kind": kind,
                "locations": [{"path": "/repo/a.rs", "line": 4}],
            }))
            .expect("detail");
            let Some(ToolDetail::Text {
                input: Some(input), ..
            }) = detail.tool
            else {
                panic!("locations alone do not identify a change: {detail:?}");
            };
            assert!(input.text.contains("/repo/a.rs"));
            assert!(input.text.contains("4"));
        }
    }

    /// Anything else still has its input, which beats a title alone.
    #[test]
    fn an_unclassified_permission_falls_back_to_its_input() {
        let detail = acp_tool_call_detail(&json!({
            "toolCallId": "call-4",
            "title": "Fetch a page",
            "kind": "fetch",
            "rawInput": {"url": "https://example.test/page"},
        }))
        .expect("detail");
        let Some(ToolDetail::Text { input, .. }) = detail.tool else {
            panic!("an unclassified permission shows its input: {detail:?}");
        };
        assert!(
            input
                .expect("input")
                .text
                .contains("https://example.test/page")
        );
    }

    /// A call that reported nothing gets no card. An empty one beside an allow
    /// button reads as "nothing to worry about" rather than "not reported",
    /// and an input of `{}` is the same absence wearing a card.
    #[test]
    fn a_permission_that_reports_nothing_carries_no_detail() {
        assert!(acp_tool_call_detail(&json!({"toolCallId": "call-5", "title": "Think"})).is_none());
        assert!(
            acp_tool_call_detail(&json!({"toolCallId": "call-6", "rawInput": {}})).is_none(),
            "an empty input is nothing described, not a described nothing"
        );
    }

    /// `edit.ndjson:68` — a create arrives as `oldText: ""`, not as a missing
    /// field, and must not read as a change from an empty file.
    #[test]
    fn a_created_file_tool_update_is_an_addition() {
        let detail = acp_tool_detail(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-012c642f-3b55-4347-88d9-faaa97de7fce-0",
            "kind": "edit",
            "title": "Write `/home/person/grok-acp/ws/app.py`",
            "content": [{
                "type": "diff",
                "path": "/home/person/grok-acp/ws/app.py",
                "oldText": "",
                "newText": "def add(a, b):\n    return a + b\n"
            }],
            "rawInput": {
                "variant": "Write",
                "file_path": "/home/person/grok-acp/ws/app.py",
                "content": "def add(a, b):\n    return a + b\n"
            }
        }))
        .expect("a create reports file changes");
        let ToolDetail::FileChanges { changes } = detail else {
            panic!("a file create is file changes: {detail:?}");
        };
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].path, "/home/person/grok-acp/ws/app.py");
        assert_eq!(changes[0].change, FileChangeKind::Added);
        assert!(
            changes[0]
                .diff
                .as_ref()
                .unwrap()
                .text
                .contains("+def add(a, b):")
        );
    }

    /// `edit.ndjson:84` — a replacement is a modification, not a create, and
    /// before/after text establishes the replacement patch.
    #[test]
    fn an_edited_file_tool_update_is_a_modification() {
        let detail = acp_tool_detail(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-f6c1dc6f-c0b0-44f4-b2f6-cc86beb92066-1",
            "kind": "edit",
            "title": "Edit `/home/person/grok-acp/ws/app.py`",
            "content": [{
                "type": "diff",
                "path": "/home/person/grok-acp/ws/app.py",
                "oldText": "def add(a, b):\n    return a + b",
                "newText": "def add(a, b):\n    return a + b\n\n\ndef sub(a, b):\n    return a - b\n"
            }],
            "rawInput": {
                "variant": "SearchReplace",
                "file_path": "/home/person/grok-acp/ws/app.py",
                "old_string": "def add(a, b):\n    return a + b",
                "new_string": "def add(a, b):\n    return a + b\n\n\ndef sub(a, b):\n    return a - b\n",
                "replace_all": false
            }
        }))
        .expect("an edit reports file changes");
        let ToolDetail::FileChanges { changes } = detail else {
            panic!("a file edit is file changes: {detail:?}");
        };
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].path, "/home/person/grok-acp/ws/app.py");
        assert_eq!(changes[0].change, FileChangeKind::Modified);
        let diff = &changes[0].diff.as_ref().unwrap().text;
        assert!(diff.contains("+def sub(a, b):"));
        assert!(diff.contains("\\ No newline at end of file"));
    }

    /// 1.0.52 file-hook and client-hook deny: `status: failed`, the sentence
    /// in `content`, and `rawInput` with no `rawOutput`. The sentence is the
    /// line on the tool. A content-only update is the same sentence.
    #[test]
    fn a_hook_deny_stays_on_the_tool_row() {
        let denied = "Hook denied: probe denies shell";
        let with_input = acp_tool_detail(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-hook",
            "status": "failed",
            "title": "run_terminal_command",
            "rawInput": {"command": "echo HOOKPROBE", "description": "probe"},
            "content": [{"type": "content", "content": {"type": "text", "text": denied}}]
        }))
        .expect("rawInput does not drop the deny");
        let ToolDetail::Command {
            command, output, ..
        } = with_input
        else {
            panic!("a shell deny stays a command: {with_input:?}");
        };
        assert_eq!(command, "echo HOOKPROBE");
        assert_eq!(output.expect("deny line").text, denied);

        let content_only = acp_tool_detail(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-hook-2",
            "status": "failed",
            "content": [{"type": "content", "content": {"type": "text", "text": denied}}]
        }))
        .expect("content-only deny");
        let ToolDetail::Text { output, .. } = content_only else {
            panic!("a deny with no command is text: {content_only:?}");
        };
        assert_eq!(output.expect("deny line").text, denied);

        // An opening call's description is not output.
        let opening = acp_tool_detail(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call-open",
            "status": "pending",
            "rawInput": {"command": "echo ok"},
            "content": [{"type": "content", "content": {"type": "text", "text": "List the files"}}]
        }))
        .expect("opening call");
        let ToolDetail::Command { output, .. } = opening else {
            panic!("opening call is a command: {opening:?}");
        };
        assert!(output.is_none());
    }

    /// `command.ndjson:51` — completed `seq 1 5000` with `truncated: true`
    /// and `total_bytes: 23893`. Content is trimmed to the recorded head,
    /// marker and tail; the mapping must still say the view is partial.
    #[test]
    fn a_truncated_command_tool_update_does_not_look_complete() {
        let text = "1\n2\n3\n\n... (output truncated) ...\n\n4998\n4999\n5000\n";
        let detail = acp_tool_detail(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-f4402f78-b4bf-41df-81f7-37cb62f54fba-3",
            "status": "completed",
            "content": [{
                "type": "content",
                "content": {"type": "text", "text": text}
            }],
            "rawOutput": {
                "exit_code": 0,
                "command": "seq 1 5000",
                "truncated": true,
                "total_bytes": 23893
            }
        }))
        .expect("a finished command reports detail");
        let ToolDetail::Command {
            command,
            output,
            exit_code,
            ..
        } = detail
        else {
            panic!("an execute update is a command: {detail:?}");
        };
        assert_eq!(command, "seq 1 5000");
        assert_eq!(exit_code, Some(0));
        let output = output.expect("content text is the output");
        assert!(output.text.contains("1\n"));
        assert!(output.text.contains("5000"));
        let omitted = output.omitted_bytes.expect("truncated output is partial");
        assert!(
            omitted >= 23893 - text.len() as u64,
            "omitted_bytes must reflect total_bytes minus the fragment, not look complete: {output:?}"
        );
    }

    fn journal_tool(title: &str, kind: Option<ToolKind>) -> synchord_protocol::SessionEvent {
        synchord_protocol::SessionEvent {
            session_id: SessionId::parse("00000000-0000-4000-8000-000000000001").expect("id"),
            seq: 1,
            turn_id: None,
            event: SessionEventKind::ToolCall {
                tool_call_id: ToolCallId::parse("call-1").expect("tool id"),
                title: title.to_owned(),
                status: ToolCallStatus::Pending,
                kind,
                detail: None,
            },
        }
    }

    /// Shapes from installed 1.0.50: the opening call names the tool and
    /// omits ACP `kind`; the update may say `other` or `think`.
    #[test]
    fn grok_tool_names_become_summary_kinds() {
        let open = |name: &str, meta_kind: &str| {
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call-1",
                "title": name,
                "rawInput": {"path": "note.txt"},
                "_meta": {"x.ai/tool": {"name": name, "kind": meta_kind}}
            })
        };
        assert_eq!(
            grok_tool_kind(&open("read_file", "read")),
            Some(ToolKind::Read)
        );
        assert_eq!(
            grok_tool_kind(&open("grep", "search")),
            Some(ToolKind::Search)
        );
        assert_eq!(
            grok_tool_kind(&open("run_terminal_command", "execute")),
            Some(ToolKind::Execute)
        );
        assert_eq!(
            grok_tool_kind(&open("search_replace", "edit")),
            Some(ToolKind::Edit)
        );
        assert_eq!(
            grok_tool_kind(&open("write", "write")),
            Some(ToolKind::Edit)
        );
        assert_eq!(
            grok_tool_kind(&open("web_fetch", "web_fetch")),
            Some(ToolKind::Fetch)
        );
        // ACP's update says `other`. The tool is a directory read.
        assert_eq!(
            grok_tool_kind(&json!({
                "sessionUpdate": "tool_call_update",
                "kind": "other",
                "title": "List `workspace`",
                "_meta": {"x.ai/tool": {"name": "list_dir", "kind": "list"}},
                "rawInput": {"variant": "ListDir"}
            })),
            Some(ToolKind::Read)
        );
        assert_eq!(
            grok_tool_kind(&open("spawn_subagent", "subagent")),
            Some(ToolKind::Agent)
        );
        assert_eq!(
            grok_tool_kind(&open("use_tool", "mcp")),
            Some(ToolKind::Mcp)
        );
        assert_eq!(
            grok_tool_kind(&open("synchord_browser__synchord_browser", "mcp")),
            Some(ToolKind::Mcp)
        );
        assert_eq!(
            grok_tool_kind(&open(
                "get_command_or_subagent_output",
                "background_task_action"
            )),
            Some(ToolKind::Execute)
        );
        // A plan list is not one of the summary kinds.
        assert_eq!(
            grok_tool_kind(&json!({
                "kind": "think",
                "title": "Updating plan",
                "_meta": {"x.ai/tool": {"name": "todo_write", "kind": "plan"}},
                "rawInput": {"variant": "TodoWrite"}
            })),
            None
        );
        // A finished update that only carries the variant and a display title.
        assert_eq!(
            grok_tool_kind(&json!({
                "kind": "execute",
                "title": "Execute `echo ok`",
                "rawInput": {"variant": "Bash", "command": "echo ok"}
            })),
            Some(ToolKind::Execute)
        );
        assert_eq!(
            grok_tool_kind(&json!({
                "kind": "search",
                "title": "Web search: docs",
                "rawInput": {"variant": "WebSearch", "query": "docs"}
            })),
            Some(ToolKind::Search)
        );
        // A later status update names nothing. The reader keeps the earlier kind.
        assert_eq!(
            grok_tool_kind(&json!({"status": "completed", "toolCallId": "call-1"})),
            None
        );
        assert_eq!(
            grok_tool_kind(&json!({"title": "Read `note.txt`", "kind": "other"})),
            None
        );

        let mut journaled = vec![
            journal_tool("read_file", None),
            journal_tool("Read `note.txt`", None),
            journal_tool("fn map_session_update|grok_tool_kind", None),
            journal_tool("todo_write", None),
            journal_tool("server__tool", None),
            journal_tool("grep", Some(ToolKind::Execute)),
        ];
        fill_grok_journaled_kinds(&mut journaled);
        let kinds: Vec<_> = journaled
            .iter()
            .map(|event| match &event.event {
                SessionEventKind::ToolCall { kind, .. } => *kind,
                _ => panic!("tool"),
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                Some(ToolKind::Read),
                None,
                None,
                None,
                Some(ToolKind::Mcp),
                Some(ToolKind::Execute),
            ]
        );

        let event = acp_history_tool_event(&json!({
            "toolCallId": "call-1",
            "title": "read_file",
            "status": "in_progress",
            "_meta": {"x.ai/tool": {"name": "read_file", "kind": "read"}}
        }))
        .expect("history row");
        let SessionEventKind::ToolCall { kind, .. } = event else {
            panic!("tool");
        };
        assert_eq!(kind, Some(ToolKind::Read));
    }

    #[test]
    fn a_tool_update_that_reports_nothing_carries_no_detail() {
        assert!(
            acp_tool_detail(&json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call-none",
                "title": "Think"
            }))
            .is_none()
        );
    }

    #[test]
    fn turn_steering_follows_the_advertisement_not_the_agent_name() {
        // Both shapes are the ones the installed wrappers really send: Codex
        // ACP 1.6.2 and Claude ACP 0.70.0 each set `_meta.steering.supported`
        // in their initialize response, alongside other `_meta` extensions.
        let codex = json!({
            "protocolVersion": 1,
            "_meta": {"steering": {"supported": true}, "goal": {"version": 1}}
        });
        let claude = json!({
            "protocolVersion": 1,
            "_meta": {"steering": {"supported": true}, "goal": {"version": 1}}
        });
        assert!(advertises_turn_steering(&codex));
        assert!(advertises_turn_steering(&claude));

        // Grok and Antigravity speak ACP without the steering extension, so an
        // absent key must not be read as support.
        assert!(!advertises_turn_steering(&json!({"protocolVersion": 1})));
        assert!(!advertises_turn_steering(&json!({"_meta": {}})));
        assert!(!advertises_turn_steering(
            &json!({"_meta": {"steering": {}}})
        ));
        assert!(!advertises_turn_steering(
            &json!({"_meta": {"steering": {"supported": false}}})
        ));
        // A non-bool must not be coerced into support.
        assert!(!advertises_turn_steering(
            &json!({"_meta": {"steering": {"supported": "yes"}}})
        ));
    }

    #[test]
    fn accepted_cancel_request_overrides_inaccurate_agent_stop_reason() {
        assert_eq!(turn_status("end_turn", true), TurnStatus::Cancelled);
        assert_eq!(turn_status("cancelled", false), TurnStatus::Cancelled);
        assert_eq!(turn_status("end_turn", false), TurnStatus::Completed);
    }

    #[test]
    fn maps_standard_acp_select_and_boolean_config_options() {
        let options = parse_acp_config_options(&json!({
            "configOptions": [
                {
                    "type": "select",
                    "id": "mode",
                    "name": "Mode",
                    "currentValue": "agent",
                    "category": "mode",
                    "options": [{"value": "agent", "name": "Agent"}, {"value": "plan", "name": "Plan"}]
                },
                {
                    "type": "boolean",
                    "id": "thinking",
                    "name": "Thinking",
                    "currentValue": true
                }
            ]
        }));

        assert_eq!(options.len(), 2);
        assert_eq!(options[0].id, "mode");
        assert_eq!(
            options[0].current_value,
            SessionConfigValue::String("agent".to_owned())
        );
        assert_eq!(
            options[0].change_behavior,
            SessionConfigChangeBehavior::Live
        );
        assert_eq!(options[1].current_value, SessionConfigValue::Boolean(true));
    }

    #[test]
    fn maps_grok_models_and_supports_live_reasoning_effort() {
        let (options, models) = parse_grok_config(&json!({
            "models": {
                "currentModelId": "grok-4.6",
                "availableModels": [
                    {
                        "modelId": "grok-4.6",
                        "name": "Grok 4.6",
                        "_meta": {
                            "reasoningEffort": "xhigh",
                            "reasoningEfforts": [
                                {"value": "xhigh", "label": "Extra High Effort"},
                                {"value": "high", "label": "High Effort"}
                            ]
                        }
                    },
                    {
                        "modelId": "grok-4.5",
                        "name": "Grok 4.5",
                        "_meta": {
                            "reasoningEffort": "high",
                            "reasoningEfforts": [
                                {"value": "high", "label": "High Effort"},
                                {"value": "low", "label": "Low Effort"}
                            ]
                        }
                    }
                ]
            },
            "_meta": {"x.ai/sessionConfig": {"options": [
                {"id": "xhigh", "category": "mode", "selected": true}
            ]}}
        }));

        assert_eq!(options[0].id, "model");
        assert_eq!(
            options[0].change_behavior,
            SessionConfigChangeBehavior::Live
        );
        assert_eq!(options[1].id, "reasoning_effort");
        assert_eq!(
            options[1].current_value,
            SessionConfigValue::String("xhigh".to_owned())
        );
        // Grok reports them highest first; the scale reads lowest first, so
        // that its last tier, and no other, is the one drawn as the top.
        let tiers = |option: &SessionConfigOption| -> Vec<String> {
            option
                .choices
                .iter()
                .map(|choice| choice.value.clone())
                .collect()
        };
        assert_eq!(tiers(&options[1]), ["high", "xhigh"]);
        assert_eq!(
            options[1].change_behavior,
            SessionConfigChangeBehavior::Live
        );

        let switched = rebuild_grok_config(&models, &options, "grok-4.5", None, None).unwrap();
        assert_eq!(
            switched[0].current_value,
            SessionConfigValue::String("grok-4.5".to_owned())
        );
        assert_eq!(
            switched[1].current_value,
            SessionConfigValue::String("high".to_owned())
        );
        assert_eq!(tiers(&switched[1]), ["low", "high"]);

        let low = rebuild_grok_config(&models, &switched, "grok-4.5", Some("low"), None).unwrap();
        assert_eq!(
            low[1].current_value,
            SessionConfigValue::String("low".to_owned())
        );
    }

    #[test]
    fn grok_commands_merge_client_config_actions_with_agent_commands() {
        let commands = session_commands(
            AgentKind::Grok,
            &json!({"_meta": {"availableCommands": [
                {"name": "compact", "description": "Compact", "input": null},
                {"name": "always-approve", "description": "Permissions", "input": null},
                {"name": "context", "description": "Show usage", "input": null},
                {"name": "session-info", "description": "Show session", "input": null},
                {"name": "loop", "description": "Schedule", "input": {"hint": "<prompt>"}},
                {"name": "goal", "description": "Run a goal", "input": {"hint": "<objective>"}},
                {"name": "agents", "description": "Native agents", "input": null},
                {"name": "agent", "description": "Native agent", "input": null},
                {"name": "subagents", "description": "Native subagents", "input": null}
            ]}}),
        );

        assert_eq!(commands[0].name, "model");
        assert_eq!(commands[0].aliases, ["m"]);
        assert_eq!(
            commands[0].action,
            SessionCommandAction::SetConfigOption {
                config_id: "model".to_owned()
            }
        );
        assert_eq!(commands[1].name, "effort");
        assert_eq!(commands[2].name, "context-window");
        assert_eq!(
            commands[2].action,
            SessionCommandAction::SetConfigOption {
                config_id: "context_window".to_owned()
            }
        );
        assert_eq!(commands[3].name, "usage");
        assert_eq!(commands[3].aliases, ["cost"]);
        assert_eq!(commands[3].action, SessionCommandAction::ShowUsage);
        assert_eq!(commands[4].name, "remember");
        assert_eq!(commands[4].action, SessionCommandAction::Prompt);
        assert_eq!(commands[5].action, SessionCommandAction::CompactSession);
        assert!(matches!(
            commands[6].action,
            SessionCommandAction::Unavailable { .. }
        ));
        assert_eq!(commands[7].action, SessionCommandAction::ShowSessionContext);
        assert_eq!(commands[8].aliases, ["status", "info"]);
        // `/loop` stays Grok's prompt; `/goal` is the goal strip's (C9).
        assert_eq!(commands[9].action, SessionCommandAction::Prompt);
        let fork = commands
            .iter()
            .find(|command| command.name == "fork")
            .unwrap();
        assert_eq!(fork.action, SessionCommandAction::ForkSession);
        assert_eq!(commands[10].action, SessionCommandAction::ManageGoal);
        assert_eq!(
            commands[10].input_hint.as_deref(),
            Some("<objective> [--budget <tokens>] | pause | resume | clear")
        );
        let names: Vec<&str> = commands
            .iter()
            .map(|command| command.name.as_str())
            .collect();
        // `/cd` and `/pwd` close every Agent's list (session.changeDirectory).
        assert_eq!(
            names[names.len() - 12..],
            [
                "settings",
                "permissions",
                "btw",
                "rewind",
                "fork",
                "imagine",
                "imagine-video",
                "agents",
                "doctor",
                "import-claude",
                "cd",
                "pwd",
            ]
        );
        let imagine = commands
            .iter()
            .find(|command| command.name == "imagine-video")
            .unwrap();
        assert_eq!(
            (imagine.input_hint.as_deref(), &imagine.action),
            (Some("<description>"), &SessionCommandAction::Prompt)
        );
        assert_eq!(
            commands
                .iter()
                .filter(|command| command.name == "agents")
                .count(),
            1
        );
        assert!(
            commands
                .iter()
                .all(|command| command.name != "agent" && command.name != "subagents")
        );
        let agents = commands
            .iter()
            .find(|command| command.name == "agents")
            .unwrap();
        assert_eq!(agents.aliases, ["agent", "subagents"]);
        assert_eq!(agents.action, SessionCommandAction::ShowSubagents);
        assert_eq!(
            commands
                .iter()
                .find(|command| command.name == "doctor")
                .unwrap()
                .action,
            SessionCommandAction::ManageGrokMaintenance
        );
        assert_eq!(
            commands
                .iter()
                .find(|command| command.name == "import-claude")
                .unwrap()
                .action,
            SessionCommandAction::ImportGrokClaude
        );
    }

    #[test]
    fn grok_settings_command_is_the_config_page() {
        let commands = session_commands(AgentKind::Grok, &json!({}));
        let settings = commands
            .iter()
            .find(|command| command.name == "settings")
            .unwrap();
        assert_eq!(settings.action, SessionCommandAction::ManageGrokSettings);
        // Grok 1.0.89's guide names `/config`, `/preferences` and `/prefs`
        // as this command's aliases; they open the same page.
        assert_eq!(settings.aliases, ["config", "preferences", "prefs"]);
        assert_eq!(
            commands
                .iter()
                .filter(|command| command.name == "settings")
                .count(),
            1
        );
        assert!(
            commands.iter().all(|command| !matches!(
                command.name.as_str(),
                "config" | "preferences" | "prefs"
            ))
        );
    }

    /// The to-do list Grok 1.0.41 sends as an ACP `plan`, a dropped item
    /// among them.
    #[test]
    fn acp_plans_become_the_turns_plan_with_grok_cancelled_items() {
        use synchord_protocol::PlanEntryStatus;
        let plan = acp_plan(&json!({"sessionUpdate": "plan", "entries": [
            {"content": "Read the parser", "priority": "high", "status": "completed"},
            {"content": "Fix the bug", "priority": "medium", "status": "in_progress"},
            {"content": "Rewrite it in Go", "priority": "low", "status": "completed", "_meta": {"cancelled": true}},
            {"content": "Run the tests", "priority": "medium", "status": "pending"},
            {"content": " ", "priority": "low", "status": "pending"},
            {"content": "Unknown", "priority": "low", "status": "blocked"}
        ]}))
        .unwrap();
        let statuses: Vec<_> = plan
            .iter()
            .map(|entry| (entry.content.as_str(), entry.status))
            .collect();
        assert_eq!(
            statuses,
            [
                ("Read the parser", PlanEntryStatus::Completed),
                ("Fix the bug", PlanEntryStatus::InProgress),
                ("Rewrite it in Go", PlanEntryStatus::Cancelled),
                ("Run the tests", PlanEntryStatus::Pending),
            ]
        );
        // An emptied list is a plan too; no list is not.
        assert_eq!(acp_plan(&json!({"entries": []})), Some(Vec::new()));
        assert_eq!(acp_plan(&json!({"sessionUpdate": "plan"})), None);
    }

    #[test]
    fn parses_grok_slash_command_names_without_treating_prose_as_commands() {
        assert_eq!(slash_command_name(" /compact keep tests "), Some("compact"));
        assert_eq!(slash_command_name("/session-info"), Some("session-info"));
        assert!(unavailable_grok_command_reason("/always-approve").is_none());
        let always_approve = unavailable_grok_command_reason("ALWAYS-APPROVE").expect("catalog");
        assert!(!always_approve.to_ascii_lowercase().contains("unverified"));
        assert!(
            always_approve.to_ascii_lowercase().contains("approval"),
            "the slash points at the live Approval control: {always_approve}"
        );
        assert_eq!(slash_command_name("please /compact"), None);
    }

    #[test]
    fn formats_grok_context_as_rich_command_output() {
        let output = format_grok_context(&json!({
            "model": "grok-4.6",
            "modelDisplayName": "Grok 4.6",
            "turns": 2,
            "context": {
                "used": 3536,
                "total": 500000,
                "freeTokens": 496464,
                "usagePct": 1,
                "messageCount": 2,
                "toolCallCount": 0,
                "compactionCount": 0,
                "autoCompactThresholdPercent": 80,
                "usageCategories": [
                    {"label": "Skills", "tokens": 2011, "detail": "20 skills"}
                ]
            }
        }))
        .unwrap();

        assert!(output.contains("### Session context"));
        assert!(output.contains("3,536 / 500,000 tokens (1%)"));
        assert!(output.contains("| Turns | 2 |"));
        assert!(output.contains("| Skills | 2,011 | 20 skills |"));
    }

    #[test]
    fn formats_grok_billing_and_context_as_usage_output() {
        let billing = json!({"config": {
            "creditUsagePercent": 25.0,
            "currentPeriod": {
                "type": "USAGE_PERIOD_TYPE_WEEKLY",
                "start": "2026-08-18T18:52:32Z",
                "end": "2026-08-25T18:52:32Z"
            },
            "subscription_tier": "X Premium+"
        }});
        let context = json!({"result": {
            "model": "grok-4.6",
            "turns": 1,
            "context": {
                "used": 3536,
                "total": 500000,
                "freeTokens": 496464,
                "usagePct": 1
            }
        }});
        let output = format_grok_usage(&billing, &context).unwrap();
        assert!(output.contains("### Grok usage and limits"));
        assert!(output.contains("| Subscription | X Premium+ |"));
        assert!(output.contains("| weekly limit used | 25% |"));
        assert!(output.contains("### Session context"));
        assert!(!output.contains("On-demand"));
    }

    /// The measured 1.0.46 body, plus the same body with the used share left
    /// out. `/usage` still renders; it does not invent 0%.
    #[test]
    fn formats_grok_credit_usage_or_says_the_share_was_not_reported() {
        let context = json!({"context": {
            "used": 0, "total": 256000, "freeTokens": 256000, "usagePct": 0
        }});
        let measured = json!({
            "config": {
                "creditUsagePercent": 2.0,
                "currentPeriod": {
                    "type": "USAGE_PERIOD_TYPE_WEEKLY",
                    "start": "2026-10-06T18:52:32.792759+00:00",
                    "end": "2026-10-13T18:52:32.792759+00:00"
                },
                "onDemandCap": {"val": 0},
                "onDemandUsed": {"val": 0},
                "prepaidBalance": {"val": 1.5}
            },
            "subscription_tier": "SuperGrok"
        });
        let output = format_grok_usage(&measured, &context).unwrap();
        assert!(output.contains("| Subscription | SuperGrok |"));
        assert!(output.contains("| weekly limit used | 2% |"));
        assert!(output.contains("| On-demand cap | 0 |"));
        assert!(output.contains("| On-demand used | 0 |"));
        assert!(output.contains("| Prepaid balance | 1.50 |"));

        let mut omitted = measured;
        omitted["config"]
            .as_object_mut()
            .expect("config")
            .remove("creditUsagePercent");
        // Left out at zero while the period is named (`grok_used_share`).
        let unused = format_grok_usage(&omitted, &context).unwrap();
        assert!(unused.contains("| weekly limit used | 0% |"));
        omitted["config"]
            .as_object_mut()
            .expect("config")
            .remove("currentPeriod");
        let unknown = format_grok_usage(&omitted, &context).unwrap();
        assert!(unknown.contains("limit used | not reported |"), "{unknown}");
    }

    /// `/usage` on 2.x reads the plan from `_x.ai/account/usage` as 2.0.9
    /// answered it signed in on a Free plan, and says nothing it
    /// cannot read.
    #[test]
    fn grok_2x_usage_reads_the_plan() {
        let measured = json!({
            "kind": "planUsage", "plan": "Free", "period": null, "usedPercent": 1.5,
            "resetsAtMs": 1_797_353_661_692_u64, "onDemand": {"mode": "disabled"},
            "partialFailure": null
        });
        let output = format_grok_plan_usage(Ok(measured.clone()));
        assert!(output.contains("| Subscription | Free |"), "{output}");
        assert!(output.contains("| Account limit used | 2% |"), "{output}");
        assert!(
            output.contains("| Resets at | 2026-12-15T16:54:21Z |"),
            "{output}"
        );
        assert!(output.contains("| On-demand | disabled |"), "{output}");
        let mut partial = measured;
        partial["partialFailure"] = json!({"reason": "unavailable"});
        partial["onDemand"] = json!({"mode": "<b>on</b>"});
        let partial = format_grok_plan_usage(Ok(partial));
        assert!(
            partial.contains("| Account limit used | not reported |"),
            "{partial}"
        );
        assert!(!partial.contains("On-demand"), "{partial}");
        assert!(format_grok_plan_usage(Ok(json!({"kind": "modelEndpoint"}))).contains("API key"));
        for unread in [
            Ok(json!({"kind": "creditBalance"})),
            Err(RpcTransportError::ResponseDropped),
        ] {
            assert_eq!(format_grok_plan_usage(unread), GROK_2X_ALLOWANCE_NOT_READ);
        }
    }
}

#[cfg(test)]
mod grok_permission_mode_tests {
    use super::*;

    /// Persisted option IDs stay `default` and `always-approve`; the sandboxed
    /// automatic mode is the third. Asking is the recorded `/always-approve
    /// off` setup. The fresh default comes first, because the new-session
    /// dialog shows the first mode as the one it will use.
    #[test]
    fn the_modes_are_the_launch_flag_and_sandbox_profiles_grok_has() {
        let values: Vec<&str> = GROK_PERMISSION_MODES
            .iter()
            .map(|(value, ..)| *value)
            .collect();
        assert_eq!(
            values,
            [
                "always-approve",
                "always-approve-sandboxed",
                "default",
                "auto-review",
                "read-only",
                "strict",
                "minimal"
            ]
        );
        for mode in ["read-only", "strict", "minimal"] {
            let sentence = GROK_PERMISSION_MODES
                .iter()
                .find(|(value, ..)| *value == mode)
                .map(|(_, _, sentence)| *sentence)
                .unwrap();
            assert!(
                sentence.starts_with("Blocks "),
                "{mode} must say what it blocks: {sentence}"
            );
        }
        let review = GROK_PERMISSION_MODES
            .iter()
            .find(|(value, ..)| *value == "auto-review")
            .unwrap();
        assert_eq!(review.1, "Auto-review");
        assert!(review.2.contains("classifier"), "{}", review.2);
        assert_eq!(
            Ok(values[0]),
            resolve_grok_permission_mode(None, None),
            "the dialog's first mode is the one an omitted choice starts"
        );
        assert_eq!(grok_permission_choices().len(), GROK_PERMISSION_MODES.len());
        let asking = grok_permission_choices()
            .into_iter()
            .find(|choice| choice.value == "default")
            .expect("asking option");
        let description = asking.description.expect("asking must describe the policy");
        assert!(
            description.to_ascii_lowercase().contains("file"),
            "asking must say it follows the observed file-edit policy: {description}"
        );
        assert!(
            !description.to_ascii_lowercase().contains("every"),
            "asking must not promise approval for every command: {description}"
        );
        let auto = GROK_PERMISSION_MODES
            .iter()
            .find(|(value, ..)| *value == "always-approve")
            .expect("auto-approve option");
        assert!(
            !auto.2.to_ascii_lowercase().contains("cannot turn"),
            "always-approve must not claim the setter cannot turn it off: {}",
            auto.2
        );
    }

    /// `initialize` as 1.0.97 and 2.0.6 answer it. A Grok Build that does not
    /// say, as before 1.0.70, is taken to load them.
    #[test]
    fn only_a_grok_that_says_it_loads_no_plugin_folder_is_taken_at_its_word() {
        let answer = |loads: Value| json!({"_meta": {"x.ai/pluginDirs": loads}});
        assert!(loads_plugin_dirs(&answer(json!(true))));
        assert!(!loads_plugin_dirs(&answer(json!(false))));
        assert!(loads_plugin_dirs(&json!({"_meta": {}})));
        assert!(loads_plugin_dirs(&json!({})));
        assert!(plugin_dir_left_out("/plugins").contains("without /plugins"));
    }

    /// `_meta` as 1.0.97 and 2.0.6 sent it, for the command and for a message
    /// the model answered.
    #[test]
    fn a_policy_command_is_told_from_a_model_turn_on_1x_and_2x() {
        let usage = json!({"inputTokens": 11, "outputTokens": 3, "totalTokens": 14});
        let is_command = |meta: Value| {
            grok_policy_is_a_command(&json!({"stopReason": "end_turn", "_meta": meta})).is_ok()
        };
        assert!(is_command(json!({
            "sessionId": "s", "requestId": "p", "promptId": "p",
            "totalTokens": 0, "modelId": "grok-4.7"
        })));
        assert!(is_command(json!({"promptId": "p"})));
        for (what, meta) in [
            (
                "a model turn",
                json!({
                    "sessionId": "s", "requestId": "p", "promptId": "p", "totalTokens": 14,
                    "modelId": "grok-4.7", "usage": usage, "numTurns": 1
                }),
            ),
            ("tokens", json!({"promptId": "p", "totalTokens": 1})),
            (
                "unread tokens",
                json!({"promptId": "p", "totalTokens": null}),
            ),
            ("a usage", json!({"promptId": "p", "usage": usage})),
            ("a model", json!({"promptId": "p", "modelId": "grok-4.7"})),
            ("no prompt", json!({})),
            ("no name for the prompt", json!({"promptId": null})),
            ("nothing", Value::Null),
        ] {
            assert!(!is_command(meta), "{what}");
        }
        assert!(grok_policy_is_a_command(&json!({"stopReason": "end_turn"})).is_err());
    }

    #[test]
    fn only_always_approve_reaches_the_command_line() {
        assert_eq!(grok_permission_flag(None), None);
        assert_eq!(grok_permission_flag(Some("default")), None);
        assert_eq!(
            grok_permission_flag(Some("always-approve")),
            Some("--always-approve")
        );
        assert_eq!(
            grok_permission_flag(Some("always-approve-sandboxed")),
            Some("--always-approve")
        );
        // Full access turns a configured sandbox off; asking keeps whatever
        // the user configured.
        assert_eq!(grok_sandbox_profile(Some("always-approve")), Some("off"));
        assert_eq!(
            grok_sandbox_profile(Some("always-approve-sandboxed")),
            Some("workspace")
        );
        assert_eq!(grok_sandbox_profile(Some("default")), None);
        assert_eq!(grok_sandbox_profile(None), None);
        assert_eq!(grok_sandbox_profile(Some("auto-review")), None);
        assert!(session_auto_mode(Some("auto-review")));
        assert!(!session_auto_mode(Some("default")));
        assert!(!session_auto_mode(Some("read-only")));
        for mode in ["read-only", "strict", "minimal"] {
            assert_eq!(grok_permission_flag(Some(mode)), None, "{mode}");
            assert_eq!(grok_sandbox_profile(Some(mode)), Some(mode), "{mode}");
            assert_eq!(approval_for_launch(mode), GROK_APPROVAL_ASK, "{mode}");
            assert_eq!(
                grok_approval_prompt(Some(mode), Some(GROK_APPROVAL_ASK)),
                Some(GROK_ASKING_SETUP_PROMPT),
                "{mode}"
            );
            assert_eq!(
                grok_approval_prompt(Some(mode), Some(GROK_APPROVAL_AUTO)),
                Some(GROK_AUTO_SETUP_PROMPT),
                "{mode}"
            );
        }
        assert_eq!(approval_for_launch("auto-review"), "auto-review");
        assert_eq!(
            grok_approval_prompt(Some("auto-review"), Some("auto-review")),
            None
        );
        assert_eq!(
            grok_approval_prompt(Some("default"), Some("auto-review")),
            None
        );
        assert!(grok_approval::approval_change_refused("auto-review", "ask"));
        assert!(grok_approval::approval_change_refused("ask", "auto-review"));
        assert!(!grok_approval::approval_change_refused("ask", "auto"));
        assert!(!grok_approval::saved_approval_to_restore(
            Some("auto-review"),
            "ask"
        ));
        assert!(grok_approval::saved_approval_to_restore(
            Some("default"),
            "auto"
        ));
        let review = grok_approval_option("auto-review");
        assert_eq!(review.choices.len(), 1);
        assert_eq!(review.choices[0].value, "auto-review");
        let spec = grok_host_spec(
            "grok".into(),
            "/work",
            Some("read-only"),
            true,
            None,
            GrokToolFlags::default(),
        );
        assert_eq!(
            spec.args,
            [
                "--sandbox".to_owned(),
                "read-only".to_owned(),
                "agent".to_owned(),
                "stdio".to_owned()
            ]
        );
        assert_eq!(
            spec.key,
            "grok --sandbox read-only agent GROK_SANDBOX=read-only in /work"
        );
        assert_eq!(
            spec.env,
            [
                ("GROK_SANDBOX".to_owned(), "read-only".to_owned()),
                ("GROK_ACTIVE_AGENT_MESSAGES".to_owned(), "1".to_owned()),
                ("GROK_DISABLE_AUTOUPDATER".to_owned(), "1".to_owned()),
            ]
        );
        assert_eq!(
            grok_host_spec(
                "grok".into(),
                "/work",
                Some("auto-review"),
                true,
                None,
                GrokToolFlags::default()
            )
            .key,
            grok_host_spec(
                "grok".into(),
                "/work",
                Some("default"),
                true,
                None,
                GrokToolFlags::default()
            )
            .key
        );
    }

    #[test]
    fn fresh_defaults_to_auto_but_a_missing_restored_mode_asks() {
        assert_eq!(
            resolve_grok_permission_mode(None, None),
            Ok(GROK_AUTO_APPROVE_PERMISSION_MODE)
        );
        assert_eq!(
            resolve_grok_permission_mode(Some("default"), None),
            Ok(GROK_ASKING_PERMISSION_MODE)
        );
        assert_eq!(
            resolve_grok_permission_mode(Some("always-approve"), Some("default")),
            Ok(GROK_AUTO_APPROVE_PERMISSION_MODE)
        );
        assert_eq!(
            resolve_grok_permission_mode(None, Some("default")),
            Ok(GROK_ASKING_PERMISSION_MODE)
        );
        assert_eq!(
            resolve_grok_permission_mode(None, Some("always-approve")),
            Ok(GROK_AUTO_APPROVE_PERMISSION_MODE)
        );
        assert_eq!(
            resolve_grok_permission_mode(None, Some("always-approve-sandboxed")),
            Ok(super::grok_approval::GROK_SANDBOXED_AUTO_APPROVE_PERMISSION_MODE)
        );
        assert_eq!(restored_grok_permission_mode(None), None);
        assert_eq!(
            restored_grok_permission_mode(Some(&SessionSnapshot {
                session_id: SessionId::new(),
                workspace_root: synchord_protocol::WorkspaceRootId::new(),
                workspace_path: crate::test_paths::agent_path("tmp"),
                transport: synchord_protocol::SessionTransport::Acp,
                seq: 0,
                runtime: synchord_protocol::SessionRuntimeState::Ready,
                config_options: Vec::new(),
                commands: Vec::new(),
                accepts_image_prompts: false,
                image_input_supported: None,
                file_input_media_types: Vec::new(),
                accepts_turn_steering: false,
                rewinds_conversation: false,
                rewinds_files_with_conversation: false,
                context_usage: None,
                tasks: None,
                goal: None,
                pending_plan: None,
                messages_closed: None,
                resident_sessions: None,
                turns: Vec::new(),
            })),
            Some(GROK_ASKING_PERMISSION_MODE)
        );
        let asking = SessionSnapshot {
            session_id: SessionId::new(),
            workspace_root: synchord_protocol::WorkspaceRootId::new(),
            workspace_path: crate::test_paths::agent_path("tmp"),
            transport: synchord_protocol::SessionTransport::Acp,
            seq: 1,
            runtime: synchord_protocol::SessionRuntimeState::Ready,
            config_options: vec![grok_permission_option("default")],
            commands: Vec::new(),
            accepts_image_prompts: false,
            image_input_supported: None,
            file_input_media_types: Vec::new(),
            accepts_turn_steering: false,
            rewinds_conversation: false,
            rewinds_files_with_conversation: false,
            context_usage: None,
            tasks: None,
            goal: None,
            pending_plan: None,
            messages_closed: None,
            resident_sessions: None,
            turns: Vec::new(),
        };
        assert_eq!(
            restored_grok_permission_mode(Some(&asking)),
            Some("default")
        );
    }

    #[test]
    fn a_mode_no_agent_can_take_is_refused_rather_than_ignored() {
        assert_eq!(
            validated_permission_mode(AgentKind::Grok, Some("always-approve")),
            Ok(Some("always-approve".to_owned()))
        );
        assert_eq!(validated_permission_mode(AgentKind::Grok, None), Ok(None));
        assert!(validated_permission_mode(AgentKind::Grok, Some("yolo")).is_err());
        // Muse has `--yolo` but takes it per turn, not at launch.
        // Accepting the field would report a policy the process is not
        // running under.
        assert!(validated_permission_mode(AgentKind::Muse, Some("yolo")).is_err());
        assert_eq!(validated_permission_mode(AgentKind::Muse, None), Ok(None));
    }

    /// The composer has to show which policy the session is running under --
    /// a session whose approvals are off must say so where the user is about to
    /// send -- but `Live` would offer a change the flag cannot make.
    #[test]
    fn the_composer_shows_the_mode_and_cannot_change_it() {
        let option = grok_permission_option("always-approve");
        assert_eq!(option.id, "permission_mode");
        assert_eq!(option.category.as_deref(), Some("mode"));
        assert_eq!(
            option.change_behavior,
            SessionConfigChangeBehavior::NewSession
        );
        assert_eq!(
            option.current_value,
            SessionConfigValue::String("always-approve".to_owned())
        );
    }

    /// 1.0.62 sends `_x.ai/fs_notify` only when the client asks. Reads stay off.
    #[test]
    fn grok_asks_for_workspace_file_notices() {
        let spec = grok_host_spec(
            "grok".into(),
            "/work",
            Some("default"),
            true,
            None,
            GrokToolFlags::default(),
        );
        assert_eq!(
            spec.initialize["clientCapabilities"]["_meta"]["x.ai/fs_notify"],
            json!(true)
        );
        assert_eq!(
            spec.initialize["clientCapabilities"]["fs"]["readTextFile"],
            json!(false)
        );
        assert_eq!(
            spec.initialize["clientCapabilities"]["fs"]["writeTextFile"],
            json!(false)
        );
    }

    /// 1.0.52: `--disable-web-search` before `agent` removes web_search and
    /// web_fetch. Search on keeps the historical process key, so a conversation
    /// that still has those tools is not reused for one that does not.
    #[test]
    fn web_search_off_is_before_agent_and_splits_the_process_key() {
        let on = grok_host_spec(
            "grok".into(),
            "/work",
            Some("always-approve"),
            true,
            None,
            GrokToolFlags::default(),
        );
        let off = grok_host_spec(
            "grok".into(),
            "/work",
            Some("always-approve"),
            false,
            None,
            GrokToolFlags::default(),
        );
        assert_eq!(
            on.args,
            [
                "--sandbox".to_owned(),
                "off".to_owned(),
                "agent".to_owned(),
                "--always-approve".to_owned(),
                "stdio".to_owned()
            ]
        );
        assert_eq!(
            off.args,
            [
                "--sandbox".to_owned(),
                "off".to_owned(),
                "--disable-web-search".to_owned(),
                "agent".to_owned(),
                "--always-approve".to_owned(),
                "stdio".to_owned()
            ]
        );
        assert_eq!(
            on.key,
            "grok --sandbox off agent --always-approve GROK_SANDBOX=off"
        );
        assert_eq!(
            off.key,
            "grok --sandbox off --disable-web-search agent --always-approve GROK_SANDBOX=off"
        );
        assert_eq!(
            grok_host_spec(
                "grok".into(),
                "/work",
                Some("always-approve-sandboxed"),
                true,
                None,
                GrokToolFlags::default()
            )
            .key,
            "grok --sandbox workspace agent --always-approve GROK_SANDBOX=workspace in /work"
        );
        assert_eq!(
            grok_host_spec(
                "grok".into(),
                "/work",
                Some("default"),
                true,
                None,
                GrokToolFlags::default()
            )
            .key,
            "grok agent in /work"
        );
        let asking_off = grok_host_spec(
            "grok".into(),
            "/work",
            Some("default"),
            false,
            None,
            GrokToolFlags::default(),
        );
        assert_eq!(
            asking_off.args,
            [
                "--disable-web-search".to_owned(),
                "agent".to_owned(),
                "stdio".to_owned()
            ]
        );
        assert_eq!(asking_off.key, "grok --disable-web-search agent in /work");
        assert!(grok_web_search_enabled(None, None));
        assert!(grok_web_search_enabled(Some(true), Some(false)));
        assert!(!grok_web_search_enabled(Some(false), Some(true)));
        assert!(!grok_web_search_enabled(None, Some(false)));
        assert_eq!(config_bool_value(&[], "web_search"), None);
        let option = grok_web_search_option(false);
        assert_eq!(option.id, "web_search");
        assert!(option.category.is_none());
        assert!(option.choices.is_empty());
        assert_eq!(
            option.change_behavior,
            SessionConfigChangeBehavior::NewSession
        );
        assert_eq!(option.current_value, SessionConfigValue::Boolean(false));
        assert_eq!(config_bool_value(&[option], "web_search"), Some(false));
        let reported = parse_acp_config_options(&json!({"configOptions": [
            {"id": "model", "name": "Model", "currentValue": "grok-4.5",
             "options": [{"value": "grok-4.5", "name": "Grok 4.5"}]}
        ]}));
        let kept = with_synchord_grok_options(reported, &[grok_web_search_option(false)], &[]);
        assert_eq!(config_bool_value(&kept, "web_search"), Some(false));
    }

    /// A sandbox takes the folder its process started in for the workspace
    /// (1.0.97 and 2.0.6). Full access turns it off, and is the one
    /// mode whose process folders share. Asking and auto-review keep whatever
    /// sandbox the person set up, so they may be confined too.
    #[test]
    fn a_process_that_may_be_confined_is_one_folders_alone() {
        let spec = |folder: &str, mode: Option<&str>| {
            grok_host_spec(
                "grok".into(),
                folder,
                mode,
                true,
                None,
                GrokToolFlags::default(),
            )
        };
        for mode in GROK_PERMISSION_MODES
            .iter()
            .map(|(mode, ..)| Some(*mode))
            .chain([None])
        {
            let (one, other) = (spec("/a/one", mode), spec("/a/other", mode));
            if mode == Some(GROK_AUTO_APPROVE_PERMISSION_MODE) {
                assert_eq!(one.key, other.key);
                assert_eq!((one.cwd, other.cwd), (None, None));
            } else {
                assert_ne!(one.key, other.key, "{mode:?}");
                assert_eq!(one.cwd.as_deref(), Some(std::path::Path::new("/a/one")));
                assert_eq!(spec("/a/one", mode).key, one.key, "{mode:?}");
            }
        }
    }

    #[test]
    fn restricted_grok_tools_use_a_separate_native_host() {
        let ordinary = grok_host_spec(
            "grok".into(),
            "/work",
            None,
            false,
            None,
            GrokToolFlags::default(),
        );
        let limited = grok_host_spec(
            "grok".into(),
            "/work",
            None,
            false,
            None,
            GrokToolFlags {
                disable_subagents: true,
                disable_web_tools: true,
            },
        );
        assert_ne!(ordinary.key, limited.key);
        assert_eq!(
            limited.args,
            [
                "--disable-web-search",
                "--no-subagents",
                "agent",
                "--no-leader",
                "stdio"
            ]
        );
    }

    #[test]
    fn a_plugin_directory_is_sent_on_new_and_load_and_only_for_grok() {
        let path = crate::test_paths::absolute("plugins");
        let workspace = crate::test_paths::absolute("workspace");
        let params: synchord_protocol::CreateSessionParams = serde_json::from_value(json!({
            "workspacePath": workspace,
            "agent": "grok",
            "pluginDir": path,
        }))
        .unwrap();
        assert_eq!(
            params.plugin_dir.as_ref().map(AgentPath::as_str),
            Some(path.as_str())
        );
        assert!(
            serde_json::from_value::<synchord_protocol::CreateSessionParams>(json!({
                "workspacePath": workspace,
                "agent": "grok",
                "pluginDir": "relative/plugins",
            }))
            .is_err()
        );
        let chosen = params.plugin_dir.as_ref();
        assert_eq!(
            validated_plugin_dir(AgentKind::Grok, chosen)
                .unwrap()
                .as_deref(),
            Some(path.as_str())
        );
        assert_eq!(validated_plugin_dir(AgentKind::Grok, None).unwrap(), None);
        assert_eq!(
            validated_plugin_dir(AgentKind::Claude, chosen)
                .unwrap()
                .as_deref(),
            Some(path.as_str())
        );
        for agent in [AgentKind::Muse, AgentKind::Codex, AgentKind::Antigravity] {
            assert_eq!(validated_plugin_dir(agent, None).unwrap(), None);
            let error = validated_plugin_dir(agent, chosen).unwrap_err();
            assert!(
                error.contains("no per-conversation plugin directory"),
                "{agent:?}: {error}"
            );
        }
        let bare = session_start_params(&workspace, None, &[], None, false, None);
        assert!(bare.get("_meta").is_none());
        assert!(bare.get("sessionId").is_none());
        let started = session_start_params(
            &workspace,
            Some("native"),
            &[],
            Some(path.as_str()),
            false,
            None,
        );
        assert_eq!(started["cwd"], workspace);
        assert_eq!(started["sessionId"], "native");
        assert_eq!(started["_meta"]["pluginDirs"], json!([path]));
        assert!(started["_meta"].get("autoMode").is_none());
        assert!(started["_meta"].get("agentProfile").is_none());
        let review = session_start_params(&workspace, None, &[], None, true, Some(""));
        assert_eq!(review["_meta"]["autoMode"], true);
        assert!(review["_meta"].get("pluginDirs").is_none());
        assert!(review["_meta"].get("agentProfile").is_none());
        let both = session_start_params(
            &workspace,
            None,
            &[],
            Some(path.as_str()),
            true,
            Some("probe"),
        );
        assert_eq!(both["_meta"]["pluginDirs"], json!([path]));
        assert_eq!(both["_meta"]["autoMode"], true);
        assert_eq!(both["_meta"]["agentProfile"], "probe");
        let option = grok_plugin_dir_option(&path);
        assert_eq!(option.id, "plugin_dir");
        assert!(option.category.is_none());
        assert!(option.choices.is_empty());
        assert_eq!(
            option.change_behavior,
            SessionConfigChangeBehavior::NewSession
        );
        let description = option.description.as_deref().unwrap_or("");
        assert!(
            description.to_lowercase().contains("hooks"),
            "{description}"
        );
        assert!(description.contains("MCP"), "{description}");
        let kept = with_synchord_grok_options(Vec::new(), &[option], &[]);
        assert_eq!(
            config_string_value(&kept, "plugin_dir"),
            Some(path.as_str())
        );
        assert_eq!(
            resolved_grok_plugin_dir(None, Some(path.clone())).as_deref(),
            Some(path.as_str())
        );
        let requested = crate::test_paths::absolute("other-plugins");
        assert_eq!(
            resolved_grok_plugin_dir(Some(requested.clone()), Some(path.clone())).as_deref(),
            Some(requested.as_str())
        );
        assert!(resolved_grok_plugin_dir(None, Some("relative/plugins".to_owned())).is_none());
        assert!(resolved_grok_plugin_dir(None, None).is_none());
        let plain = grok_host_spec(
            "grok".into(),
            "/work",
            Some("default"),
            true,
            None,
            GrokToolFlags::default(),
        );
        assert!(
            plain
                .env
                .iter()
                .any(|(key, value)| { key == "GROK_ACTIVE_AGENT_MESSAGES" && value == "1" })
        );
        assert!(!plain.key.contains("GROK_ACTIVE_AGENT_MESSAGES"));
        let with_plugin = grok_host_spec(
            "grok".into(),
            "/work",
            Some("default"),
            true,
            Some(path.as_str()),
            GrokToolFlags::default(),
        );
        assert_eq!(
            with_plugin.args,
            [
                "agent".to_owned(),
                "--plugin-dir".to_owned(),
                path.clone(),
                "stdio".to_owned()
            ]
        );
        assert_eq!(
            with_plugin.key,
            format!("grok agent --plugin-dir {path} in /work")
        );
        assert_ne!(plain.key, with_plugin.key);
        assert!(!plain.args.iter().any(|arg| arg == "--plugin-dir"));
    }

    #[test]
    fn web_search_off_is_only_a_grok_launch_choice() {
        assert_eq!(validated_web_search(AgentKind::Grok, None), Ok(None));
        assert_eq!(
            validated_web_search(AgentKind::Grok, Some(true)),
            Ok(Some(true))
        );
        assert_eq!(
            validated_web_search(AgentKind::Grok, Some(false)),
            Ok(Some(false))
        );
        for agent in [
            AgentKind::Muse,
            AgentKind::Codex,
            AgentKind::Claude,
            AgentKind::Antigravity,
        ] {
            assert_eq!(validated_web_search(agent, None), Ok(None));
            assert_eq!(validated_web_search(agent, Some(true)), Ok(Some(true)));
            let error = validated_web_search(agent, Some(false)).unwrap_err();
            assert!(error.contains("no web search switch"), "{agent:?}: {error}");
        }
    }

    #[test]
    fn an_announcement_keeps_id_title_message_severity_and_dismissible() {
        let events = grok_announcement_events(&json!({
            "announcements": [
                {"id": "kept", "title": "Title", "message": "Body", "severity": "info", "dismissible": true, "cta": "https://example.invalid/cta"},
                {"id": "kept", "title": "Title", "message": "again"},
                {"id": "", "title": "no id", "message": "skipped"},
                {"title": "missing id", "message": "skipped"},
                {"id": "empty", "title": " ", "message": ""},
                {"id": "plain", "title": "Plain", "message": "No flag", "dismissible": null, "severity": ""}
            ]
        }));
        assert_eq!(events.len(), 3);
        assert_eq!(
            events[0],
            SessionEventKind::Announcement {
                id: "kept".to_owned(),
                title: "Title".to_owned(),
                message: "Body".to_owned(),
                severity: "info".to_owned(),
                dismissible: Some(true),
            }
        );
        assert!(matches!(
            &events[2],
            SessionEventKind::Announcement { id, dismissible: None, severity, .. }
                if id == "plain" && severity == "info"
        ));
        let encoded = serde_json::to_string(&events[0]).unwrap();
        assert!(!encoded.contains("example.invalid"));
        assert!(
            serde_json::to_value(&events[2])
                .unwrap()
                .get("dismissible")
                .is_none()
        );
    }

    #[test]
    fn changing_the_model_does_not_drop_the_permission_mode() {
        let models = vec![
            GrokModelConfig {
                id: "grok-4.6".to_owned(),
                name: "Grok 4.6".to_owned(),
                description: None,
                reasoning_effort: "high".to_owned(),
                reasoning_efforts: vec![SessionConfigChoice {
                    value: "high".to_owned(),
                    name: "High".to_owned(),
                    description: None,
                }],
                context_windows: Vec::new(),
                default_context_window: None,
                reported_context_window: None,
            },
            GrokModelConfig {
                id: "grok-4.5".to_owned(),
                name: "Grok 4.5".to_owned(),
                description: None,
                reasoning_effort: "low".to_owned(),
                reasoning_efforts: vec![SessionConfigChoice {
                    value: "low".to_owned(),
                    name: "Low".to_owned(),
                    description: None,
                }],
                context_windows: Vec::new(),
                default_context_window: None,
                reported_context_window: None,
            },
        ];
        let mut current = grok_config_options(&models, "grok-4.6", "high", None);
        current.push(grok_permission_option("always-approve"));

        let rebuilt = rebuild_grok_config(&models, &current, "grok-4.5", None, None)
            .expect("the other model is in the catalogue");

        let mode = rebuilt
            .iter()
            .find(|option| option.id == "permission_mode")
            .expect("switching model must not leave approvals off with nothing saying so");
        assert_eq!(
            mode.current_value,
            SessionConfigValue::String("always-approve".to_owned())
        );
        assert!(rebuilt.iter().any(|option| option.id == "model"));
    }

    #[test]
    fn groks_own_list_of_options_keeps_the_two_that_are_synchords() {
        let current = vec![
            grok_permission_option("always-approve-sandboxed"),
            grok_mode_option("plan"),
        ];
        // As Grok 1.0.46 lists them after a model change: the model and the effort.
        let reported = parse_acp_config_options(&json!({"configOptions": [
            {"id": "model", "name": "Model", "category": "model", "currentValue": "grok-4.7",
             "options": [{"value": "grok-4.7", "name": "Grok 4.7"}]},
            {"id": "reasoning_effort", "name": "Reasoning Effort", "category": "thought_level",
             "currentValue": "low", "options": [{"value": "low", "name": "Low"}]},
        ]}));
        let ids = |options: &[SessionConfigOption]| -> Vec<String> {
            options.iter().map(|option| option.id.clone()).collect()
        };

        let kept = with_synchord_grok_options(reported.clone(), &current, &[]);
        assert_eq!(
            ids(&kept),
            ["model", "reasoning_effort", "permission_mode", "mode"]
        );
        assert_eq!(
            config_string_value(&kept, "permission_mode"),
            Some("always-approve-sandboxed")
        );
        assert_eq!(config_string_value(&kept, "mode"), Some("plan"));
        // One Grok names itself is Grok's, and nothing is made up for a
        // conversation that had neither.
        let mut named = reported.clone();
        named.push(grok_mode_option("default"));
        let named = with_synchord_grok_options(named, &current, &[]);
        assert_eq!(config_string_value(&named, "mode"), Some("default"));
        assert_eq!(named.len(), 4);
        assert_eq!(
            ids(&with_synchord_grok_options(reported, &[], &[])),
            ["model", "reasoning_effort"]
        );
    }

    /// Measured on Grok Build 1.0.46, 2026-10-10. The choice is not an ACP
    /// config id. `session/set_model` takes `_meta.contextWindow` as a number.
    /// A fresh model reports `totalContextTokens`; after a selection,
    /// `contextWindow` is that selection and `totalContextTokens` stays the
    /// default. One size is not a choice. Grok's own option list does not
    /// include the window, so Synchord keeps the one it added.
    #[test]
    fn grok_context_window_is_a_live_session_option() {
        let fresh = json!({
            "models": {
                "currentModelId": "grok-4.7",
                "availableModels": [{
                    "modelId": "grok-4.7",
                    "name": "Grok 4.7",
                    "_meta": {
                        "reasoningEffort": "low",
                        "reasoningEfforts": [{"value": "low", "label": "Low"}],
                        "totalContextTokens": 256000,
                        "contextWindows": [256000, 500000]
                    }
                }]
            }
        });
        let (options, models) = parse_grok_config(&fresh);
        let window = options
            .iter()
            .find(|option| option.id == "context_window")
            .unwrap();
        assert_eq!(window.change_behavior, SessionConfigChangeBehavior::Live);
        assert_eq!(
            window.current_value,
            SessionConfigValue::String("256000".to_owned())
        );
        assert_eq!(
            window
                .choices
                .iter()
                .map(|choice| choice.value.as_str())
                .collect::<Vec<_>>(),
            ["256000", "500000"]
        );
        assert_eq!(
            window
                .choices
                .iter()
                .map(|choice| choice.name.as_str())
                .collect::<Vec<_>>(),
            ["256k", "500k"]
        );

        let loaded = json!({
            "models": {
                "currentModelId": "probe-window",
                "availableModels": [
                    {
                        "modelId": "probe-window",
                        "name": "Probe",
                        "_meta": {
                            "reasoningEffort": "low",
                            "reasoningEfforts": [{"value": "low", "label": "Low"}],
                            "totalContextTokens": 256000,
                            "contextWindows": [256000, 500000],
                            "contextWindow": 500000
                        }
                    },
                    {
                        "modelId": "plain",
                        "name": "Plain",
                        "_meta": {
                            "reasoningEffort": "low",
                            "reasoningEfforts": [{"value": "low", "label": "Low"}],
                            "totalContextTokens": 500000
                        }
                    }
                ]
            }
        });
        let (loaded_options, loaded_models) = parse_grok_config(&loaded);
        assert_eq!(
            config_string_value(&loaded_options, "context_window"),
            Some("500000")
        );
        assert!(
            loaded_options
                .iter()
                .all(|option| option.id != "context_window"
                    || option.category.as_deref() == Some("context"))
        );

        let narrowed =
            rebuild_grok_config(&loaded_models, &loaded_options, "plain", None, None).unwrap();
        assert!(narrowed.iter().all(|option| option.id != "context_window"));

        let other = json!({
            "models": {
                "currentModelId": "wide",
                "availableModels": [{
                    "modelId": "wide",
                    "name": "Wide",
                    "_meta": {
                        "reasoningEffort": "low",
                        "reasoningEfforts": [{"value": "low", "label": "Low"}],
                        "totalContextTokens": 100000,
                        "contextWindows": [100000, 200000]
                    }
                }]
            }
        });
        let (_, other_models) = parse_grok_config(&other);
        let mut catalogue = loaded_models.clone();
        catalogue.extend(other_models);
        let dropped = rebuild_grok_config(&catalogue, &loaded_options, "wide", None, None).unwrap();
        assert_eq!(
            config_string_value(&dropped, "context_window"),
            Some("100000")
        );

        let kept = with_synchord_grok_options(
            parse_acp_config_options(&json!({"configOptions": [
                {"id": "model", "name": "Model", "category": "model", "currentValue": "probe-window",
                 "options": [{"value": "probe-window", "name": "Probe"}]},
                {"id": "reasoning_effort", "name": "Reasoning Effort", "category": "thought_level",
                 "currentValue": "low", "options": [{"value": "low", "name": "Low"}]}
            ]})),
            &loaded_options,
            &loaded_models,
        );
        assert_eq!(config_string_value(&kept, "context_window"), Some("500000"));

        let meta = grok_set_model_meta("low", Some(500_000));
        assert_eq!(meta["contextWindow"], json!(500_000));
        assert!(meta["contextWindow"].is_number());
        assert!(
            grok_set_model_meta("low", None)
                .get("contextWindow")
                .is_none()
        );

        let mut bare = models;
        bare[0].context_windows.clear();
        bare[0].default_context_window = None;
        bare[0].reported_context_window = None;
        supplement_grok_context_windows(
            &mut bare,
            &json!({"_meta": {"modelState": {"availableModels": [{
                "modelId": "grok-4.7",
                "_meta": {"totalContextTokens": 256000, "contextWindows": [256000, 500000]}
            }]}}}),
        );
        let supplemented = refresh_grok_options(&bare, &options);
        assert_eq!(
            config_string_value(&supplemented, "context_window"),
            Some("256000")
        );
    }

    /// Measured on Grok Build 1.0.62, 2026-10-17. `session/new` lists
    /// `grok-4.6` and `grok-4.5` with no `contextWindows`. `_x.ai/models/update`
    /// then names `grok-4.7` as current and lists four models, each with
    /// `[256000, 500000]`. A new session adopts that current model. A later
    /// copy, and a session that already chose a model, do not move.
    #[test]
    fn a_partial_catalog_adopts_the_announced_model_once() {
        let entry = |id: &str, efforts: &[&str], windows: bool| {
            let mut meta = json!({
                "reasoningEffort": "high",
                "totalContextTokens": if windows { 256000 } else { 500000 },
                "reasoningEfforts": efforts
                    .iter()
                    .map(|value| json!({"value": value, "label": value}))
                    .collect::<Vec<_>>()
            });
            if windows {
                meta["contextWindows"] = json!([256000, 500000]);
            }
            json!({"modelId": id, "name": id, "_meta": meta})
        };
        let four = vec![
            entry("grok-4.7", &["xhigh", "high", "medium", "low"], true),
            entry(
                "grok-4.7-build-fast",
                &["xhigh", "high", "medium", "low"],
                true,
            ),
            entry("grok-4.6", &["xhigh", "high", "medium", "low"], true),
            entry("grok-4.5", &["high", "medium", "low"], true),
        ];
        let update = |current: &str| {
            json!({
                "availableModels": four.clone(),
                "currentModelId": current,
            })
        };
        let (mut options, mut models) = parse_grok_config(&json!({
            "models": {
                "currentModelId": "grok-4.6",
                "availableModels": [
                    entry("grok-4.6", &["xhigh", "high", "medium", "low"], false),
                    entry("grok-4.5", &["high", "medium", "low"], false),
                ]
            }
        }));
        options.push(grok_permission_option("always-approve"));
        options.push(grok_mode_option("plan"));
        options.push(grok_approval_option(GROK_APPROVAL_ASK));
        options.push(grok_web_search_option(false));
        options.push(grok_plugin_dir_option("/tmp/plugins"));
        assert!(grok_catalog_is_partial(&models));
        assert!(options.iter().all(|option| option.id != "context_window"));

        assert!(take_grok_model_catalog(
            &update("grok-4.7"),
            &mut models,
            &mut options,
            true
        ));
        assert!(!grok_catalog_is_partial(&models));
        assert_eq!(config_string_value(&options, "model"), Some("grok-4.7"));
        assert_eq!(
            config_string_value(&options, "reasoning_effort"),
            Some("high")
        );
        assert_eq!(
            config_string_value(&options, "context_window"),
            Some("256000")
        );
        let owned = |values: &[&str]| {
            values
                .iter()
                .map(|value| (*value).to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            grok_choice_values(&options, "model").unwrap(),
            owned(&["grok-4.7", "grok-4.7-build-fast", "grok-4.6", "grok-4.5"])
        );
        assert_eq!(
            grok_choice_values(&options, "context_window").unwrap(),
            owned(&["256000", "500000"])
        );
        assert!(
            grok_choice_values(&options, "reasoning_effort")
                .unwrap()
                .iter()
                .any(|value| value == "xhigh")
        );
        assert_eq!(
            config_string_value(&options, "permission_mode"),
            Some("always-approve")
        );
        assert_eq!(config_string_value(&options, "mode"), Some("plan"));
        assert_eq!(
            config_string_value(&options, "approval"),
            Some(GROK_APPROVAL_ASK)
        );
        assert_eq!(config_bool_value(&options, "web_search"), Some(false));
        assert_eq!(
            config_string_value(&options, "plugin_dir"),
            Some("/tmp/plugins")
        );

        let settled = options.clone();
        assert!(take_grok_model_catalog(
            &update("grok-4.5"),
            &mut models,
            &mut options,
            true
        ));
        assert_eq!(options, settled);

        let mut chosen =
            rebuild_grok_config(&models, &options, "grok-4.5", Some("low"), Some(500_000)).unwrap();
        assert!(take_grok_model_catalog(
            &update("grok-4.7"),
            &mut models,
            &mut chosen,
            true
        ));
        assert_eq!(config_string_value(&chosen, "model"), Some("grok-4.5"));
        assert_eq!(
            config_string_value(&chosen, "reasoning_effort"),
            Some("low")
        );
        assert_eq!(
            config_string_value(&chosen, "context_window"),
            Some("500000")
        );
        assert!(
            grok_choice_values(&chosen, "reasoning_effort")
                .unwrap()
                .iter()
                .all(|value| value != "xhigh")
        );

        let (mut kept, mut partial) = parse_grok_config(&json!({
            "models": {
                "currentModelId": "grok-4.6",
                "availableModels": [
                    entry("grok-4.6", &["xhigh", "high", "medium", "low"], false),
                    entry("grok-4.5", &["high", "medium", "low"], false),
                ]
            }
        }));
        assert!(take_grok_model_catalog(
            &update("grok-4.7"),
            &mut partial,
            &mut kept,
            false
        ));
        assert_eq!(config_string_value(&kept, "model"), Some("grok-4.6"));
        assert_eq!(config_string_value(&kept, "context_window"), Some("256000"));
        assert!(
            grok_choice_values(&kept, "model")
                .unwrap()
                .iter()
                .any(|id| id == "grok-4.7")
        );

        let frozen_options = kept.clone();
        let frozen_models = partial.clone();
        assert!(take_grok_model_catalog(
            &json!({"availableModels": [], "currentModelId": "grok-4.5"}),
            &mut partial,
            &mut kept,
            true
        ));
        assert_eq!(kept, frozen_options);
        assert_eq!(partial, frozen_models);
        assert!(!take_grok_model_catalog(
            &json!({"currentModelId": "grok-4.5"}),
            &mut partial,
            &mut kept,
            true
        ));
    }

    /// The start page reads the catalog kept from the last complete notice.
    /// A new conversation whose handshake is still the short list offers that
    /// catalog, keeps the model the handshake named, and does not send a
    /// window size the server has not announced. Another installed version's
    /// catalog is not offered. A menu that already has two sizes is left alone.
    #[test]
    fn remembered_grok_catalog_fills_a_partial_menu_without_a_window() {
        let root = tempfile::tempdir().unwrap();
        let fast = "Fast variant. 2x the price.";
        let entry = |id: &str, description: &str| {
            json!({
                "modelId": id,
                "name": id,
                "description": description,
                "_meta": {
                    "reasoningEffort": "low",
                    "reasoningEfforts": [
                        {"value": "high", "label": "High"},
                        {"value": "low", "label": "Low"}
                    ],
                    "totalContextTokens": 256000,
                    "contextWindows": [256000, 500000]
                }
            })
        };
        let stored = vec![
            entry("grok-4.7", "Frontier"),
            entry("grok-4.7-build-fast", fast),
            entry("grok-4.6", ""),
            entry("grok-4.5", ""),
        ];
        crate::grok_model_catalog::remember(root.path(), "grok 1.0.70 (hash) [stable]", &stored);
        let (mut options, mut models) = parse_grok_config(&json!({
            "models": {
                "currentModelId": "grok-4.6",
                "availableModels": [
                    {"modelId": "grok-4.6", "name": "grok-4.6", "_meta": {"reasoningEffort": "high"}},
                    {"modelId": "grok-4.5", "name": "grok-4.5", "_meta": {"reasoningEffort": "low"}}
                ]
            }
        }));
        assert!(grok_catalog_is_partial(&models));
        offer_remembered_grok_models(root.path(), "1.0.70", &mut models, &mut options);
        assert_eq!(config_string_value(&options, "model"), Some("grok-4.6"));
        assert!(options.iter().all(|option| option.id != "context_window"));
        let model = options.iter().find(|option| option.id == "model").unwrap();
        assert_eq!(
            model
                .choices
                .iter()
                .map(|choice| choice.value.as_str())
                .collect::<Vec<_>>(),
            ["grok-4.7", "grok-4.7-build-fast", "grok-4.6", "grok-4.5"]
        );
        assert_eq!(
            model
                .choices
                .iter()
                .find(|choice| choice.value == "grok-4.7-build-fast")
                .and_then(|choice| choice.description.as_deref()),
            Some(fast)
        );
        let settled = options.clone();
        let settled_models = models.clone();
        offer_remembered_grok_models(root.path(), "1.0.62", &mut models, &mut options);
        assert_eq!(options, settled);
        assert_eq!(models, settled_models);

        let (_, mut complete) = parse_grok_config(&json!({
            "models": {
                "currentModelId": "grok-4.5",
                "availableModels": [entry("grok-4.5", ""), entry("grok-4.6", "")]
            }
        }));
        assert!(!grok_catalog_is_partial(&complete));
        let (mut wide, _) = parse_grok_config(&json!({
            "models": {
                "currentModelId": "grok-4.5",
                "availableModels": [entry("grok-4.5", "")]
            }
        }));
        // One model with two sizes is already a menu. Memory must not add to it.
        offer_remembered_grok_models(root.path(), "1.0.70", &mut complete, &mut wide);
        assert_eq!(
            grok_choice_values(&wide, "model").unwrap(),
            vec!["grok-4.5".to_owned()]
        );
        remember_grok_models(root.path(), "1.0.70", &complete);
        let kept = crate::grok_model_catalog::load(root.path(), "1.0.70").unwrap();
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0]["description"], "");
    }

    fn catalog(current: &str, effort: Option<&str>, window: Option<u64>) -> Value {
        let entry = |id: &str| {
            let mut meta = json!({
                "totalContextTokens": 256000,
                "contextWindows": [256000, 500000],
                "reasoningEfforts": [
                    {"value": "low", "label": "Low"},
                    {"value": "high", "label": "High"}
                ]
            });
            if id == current {
                if let Some(effort) = effort {
                    meta["reasoningEffort"] = json!(effort);
                }
                if let Some(window) = window {
                    meta["contextWindow"] = json!(window);
                }
            } else {
                meta["reasoningEffort"] = json!("low");
            }
            json!({"modelId": id, "name": id, "_meta": meta})
        };
        json!({
            "models": {
                "currentModelId": current,
                "availableModels": [entry("grok-4.5"), entry("grok-4.6")]
            }
        })
    }

    #[test]
    fn an_omitted_window_keeps_the_saved_size_and_a_reported_one_wins() {
        let saved_payload = catalog("grok-4.6", Some("high"), Some(500_000));
        let (saved, _) = parse_grok_config(&saved_payload);
        let omitted = catalog("grok-4.6", None, None);
        let (loaded, models) = parse_grok_config(&omitted);
        assert_eq!(
            config_string_value(&loaded, "context_window"),
            Some("256000")
        );
        assert_eq!(config_string_value(&loaded, "reasoning_effort"), Some(""));
        let merged =
            restore_omitted_grok_choices(&models, &loaded, &saved, &omitted, false).unwrap();
        assert_eq!(config_string_value(&merged, "model"), Some("grok-4.6"));
        assert_eq!(
            config_string_value(&merged, "reasoning_effort"),
            Some("high")
        );
        assert_eq!(
            config_string_value(&merged, "context_window"),
            Some("500000")
        );

        let (reported_options, reported_models) = parse_grok_config(&saved_payload);
        let other = catalog("grok-4.5", Some("low"), None);
        let (other_options, _) = parse_grok_config(&other);
        let kept = restore_omitted_grok_choices(
            &reported_models,
            &reported_options,
            &other_options,
            &saved_payload,
            false,
        )
        .unwrap();
        assert_eq!(config_string_value(&kept, "model"), Some("grok-4.6"));
        assert_eq!(config_string_value(&kept, "reasoning_effort"), Some("high"));
        assert_eq!(config_string_value(&kept, "context_window"), Some("500000"));

        let fresh = catalog("grok-4.5", Some("low"), None);
        let (fresh_options, fresh_models) = parse_grok_config(&fresh);
        let replaced =
            restore_omitted_grok_choices(&fresh_models, &fresh_options, &saved, &fresh, true)
                .unwrap();
        assert_eq!(config_string_value(&replaced, "model"), Some("grok-4.6"));
        assert_eq!(
            config_string_value(&replaced, "reasoning_effort"),
            Some("high")
        );
        assert_eq!(
            config_string_value(&replaced, "context_window"),
            Some("500000")
        );

        // A window the payload names wins, including the smaller default.
        // Zero is not a window: proto3 omits it, and it must not clear 500000.
        let explicit = catalog("grok-4.6", Some("low"), Some(256_000));
        let (explicit_options, explicit_models) = parse_grok_config(&explicit);
        let named = restore_omitted_grok_choices(
            &explicit_models,
            &explicit_options,
            &saved,
            &explicit,
            false,
        )
        .unwrap();
        assert_eq!(config_string_value(&named, "reasoning_effort"), Some("low"));
        assert_eq!(
            config_string_value(&named, "context_window"),
            Some("256000")
        );
        let mut zero = catalog("grok-4.6", Some("high"), None);
        let grok_46 = zero["models"]["availableModels"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|model| model["modelId"] == "grok-4.6")
            .unwrap();
        grok_46["_meta"]["contextWindow"] = json!(0);
        let (zero_options, zero_models) = parse_grok_config(&zero);
        let kept_zero =
            restore_omitted_grok_choices(&zero_models, &zero_options, &saved, &zero, false)
                .unwrap();
        assert_eq!(
            config_string_value(&kept_zero, "context_window"),
            Some("500000")
        );
    }

    #[test]
    fn unknown_saved_policy_is_not_silently_replaced_by_auto_approval() {
        assert!(resolve_grok_permission_mode(None, Some("future-policy")).is_err());
    }
}

#[cfg(test)]
mod context_usage_tests {
    use super::*;

    fn update(value: Value) -> SessionEventKind {
        let name = value
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        match name.as_str() {
            "usage_update" => {
                let used = value.get("used").and_then(Value::as_u64);
                let size = value.get("size").and_then(Value::as_u64);
                match (used, size) {
                    (Some(used), Some(size)) if size > 0 => {
                        SessionEventKind::ContextUsage { used, size }
                    }
                    _ => SessionEventKind::Unknown {
                        name,
                        payload: value,
                    },
                }
            }
            _ => SessionEventKind::Unknown {
                name,
                payload: value,
            },
        }
    }

    /// The shape Codex ACP 1.6.2 and Claude ACP 0.70.0 both send. Before this,
    /// it fell through to `Unknown` and the one number a context control needs
    /// was arriving and being discarded.
    #[test]
    fn an_acp_usage_update_becomes_a_reading() {
        assert_eq!(
            update(json!({"sessionUpdate": "usage_update", "used": 53_000, "size": 200_000})),
            SessionEventKind::ContextUsage {
                used: 53_000,
                size: 200_000
            }
        );
    }

    #[test]
    fn a_window_that_is_absent_or_zero_is_not_a_reading() {
        // Codex's own wrapper returns nothing rather than guessing when the
        // model has not reported a window, and a ring divided by zero is worse
        // than no ring. Kept as `Unknown` so the payload survives in the
        // journal for anyone investigating.
        for value in [
            json!({"sessionUpdate": "usage_update", "used": 10}),
            json!({"sessionUpdate": "usage_update", "used": 10, "size": 0}),
            json!({"sessionUpdate": "usage_update", "size": 200}),
        ] {
            assert!(
                matches!(update(value), SessionEventKind::Unknown { .. }),
                "a partial usage update must not become a reading"
            );
        }
    }

    #[test]
    fn grok_reports_the_same_two_numbers_its_context_command_renders() {
        let response = json!({"result": {"context": {
            "used": 12_345, "total": 131_072, "freeTokens": 118_727, "usagePct": 9
        }}});
        assert_eq!(
            grok_context_usage(&response),
            Some(SessionEventKind::ContextUsage {
                used: 12_345,
                size: 131_072
            })
        );
        // Same refusal as everywhere else, and a response with no context at
        // all is silence rather than a zero reading.
        assert_eq!(
            grok_context_usage(&json!({"result": {"context": {"used": 1, "total": 0}}})),
            None
        );
        assert_eq!(grok_context_usage(&json!({"result": {}})), None);
    }

    /// The refresh is per-turn and Grok-only. Every other ACP Agent either
    /// pushes `usage_update` or reports nothing, so calling `_x.ai/session/info`
    /// for them would be an RPC to an agent that does not implement it.
    #[test]
    fn only_grok_is_polled_for_its_context() {
        let source = include_str!("acp_session.rs");
        let start = source
            .find("async fn refresh_grok_context_usage")
            .expect("the refresh");
        let end = source[start..].find("\n    async fn ").expect("its end") + start;
        let body = &source[start..end];
        assert!(
            body.contains("if self.agent.id != AgentKind::Grok"),
            "the refresh would call _x.ai/session/info on agents that have no such method"
        );
        assert!(
            body.contains("_x.ai/session/info"),
            "the refresh no longer asks for anything"
        );
    }
}
