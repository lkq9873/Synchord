mod advisor;
mod autocompact;
mod composer_shell;
mod context;
mod fallback;
use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::process_tree::OwnedChild as Child;
use serde_json::{Value, json};
use synchord_protocol::{
    AgentImplementation, AgentKind, AgentPath, ApprovalDetail, ApprovalDismissNotification,
    ApprovalId, ApprovalOption, ApprovalRequest, ApprovalResponse, FileChangeKind, RpcClient,
    SessionCommand, SessionCommandAction, SessionConfigChangeBehavior, SessionConfigChoice,
    SessionConfigOption, SessionConfigValue, SessionEventKind, SessionId, SessionSnapshot,
    SessionStartChoices, ToolCallId, ToolCallStatus, ToolDetail, ToolFileChange, ToolKind, TurnId,
    TurnStatus,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{Mutex, MutexGuard, oneshot};
use tokio::time::timeout;

use crate::agent_registry::{launch_for, read_version};
use crate::event_journal::EventJournal;
use crate::model_catalog::ClaudeModel;
use crate::session::{SessionIdentity, replacement_offer, slash_command_name};
use crate::tool_text;

pub(crate) mod choices;
mod conversation_rewind;
mod directories;
mod git_operations;
mod goal;
mod hooks;
pub(crate) mod loop_command;
mod mcp_auth;
pub(crate) mod memory;
mod plan;
mod plan_approval;
mod plugin_dir;
mod reload;
mod rewind;
mod side;
mod status_feedback;
pub(crate) mod subagents;
#[cfg(all(test, unix))]
mod thought_order_tests;
mod tool_outputs;
mod usage;

/// Thinking deltas arrive a few characters at a time (538 events for one
/// turn of the person's). They are held this long, or until the
/// buffer holds this much, and journaled as one thought chunk; a block's end
/// and any other event of the turn flush what is held first.
const THOUGHT_FLUSH_DELAY: Duration = Duration::from_millis(100);
const THOUGHT_BUFFER_LIMIT: usize = 4096;

const CONTROL_TIMEOUT: Duration = Duration::from_secs(20);
/// A title is a short request of Claude Code's own helper model.
const TITLE_TIMEOUT: Duration = Duration::from_secs(60);
const CLIENT_COMMAND_TIMEOUT: Duration = Duration::from_secs(20);
type ControlReply = oneshot::Sender<Result<Value, String>>;
type PendingControls = Arc<Mutex<HashMap<String, ControlReply>>>;

/// What a steered turn is waiting for.
///
/// A follow-up written with `priority: "now"` pre-empts the generation that is
/// running, and the CLI closes that cycle with a `result` of its own before it
/// answers the follow-up. Finishing on that result would end the user's turn in
/// the middle of it, so while a turn is steered every result is held and the
/// turn settles on the session going idle after every follow-up was echoed.
/// `echoes` are the ids of follow-ups whose replay
/// has not come back yet: the CLI's own record that the message entered the
/// conversation.
#[derive(Default)]
struct Steering {
    native_turn: Option<TurnId>,
    turn: Option<TurnId>,
    echoes: std::collections::VecDeque<String>,
    held: Option<Value>,
    /// Normal results settle immediately, but their trailing idle can arrive
    /// after the next turn starts. It must never settle that later turn.
    owed_idles: u64,
}

impl Steering {
    fn clear(&mut self) {
        self.native_turn = None;
        self.turn = None;
        self.echoes.clear();
        self.held = None;
    }
}

/// Thinking text held before it is journaled as one thought chunk.
struct PendingThought {
    turn_id: TurnId,
    text: String,
    started: Instant,
}

#[derive(Clone)]
pub struct ClaudeSession {
    command: Arc<std::ffi::OsString>,
    stdin: Arc<Mutex<ChildStdin>>,
    child: Arc<Mutex<Child>>,
    pending_controls: PendingControls,
    usage: Arc<Mutex<usage::UsageObserver>>,
    native_session_id: Arc<str>,
    agent: AgentImplementation,
    snapshot: Arc<Mutex<SessionSnapshot>>,
    event_delivery: Arc<Mutex<()>>,
    approval_delivery: Arc<Mutex<()>>,
    pending_approvals: Arc<Mutex<HashMap<String, ApprovalId>>>,
    cancelled_controls: Arc<Mutex<HashSet<String>>>,
    current_turn: Arc<Mutex<Option<TurnId>>>,
    turn_model: Arc<crate::turn_model::Restoration>,
    cancel_requested: Arc<Mutex<Option<TurnId>>>,
    steering: Arc<Mutex<Steering>>,
    turn_actions: Arc<Mutex<()>>,
    /// Configuration exchanges may await stdout control replies, so they use
    /// a separate lock from stdout delivery; prompt admission takes it first.
    config_actions: Arc<Mutex<()>>,
    pending_interactions: Arc<Mutex<HashSet<String>>>,
    native_task_ids: Arc<Mutex<HashSet<String>>>,
    background_reply: Arc<AtomicBool>,
    /// The turn Claude began on its own after a task notification, while it is
    /// the current turn.
    background_turn: Arc<Mutex<Option<TurnId>>>,
    /// A task notification Claude has not answered yet, with its summary when
    /// it gave one: the reason for the reply it prompts.
    pending_notification: Arc<Mutex<Option<Option<String>>>>,
    active_tools: Arc<Mutex<HashMap<String, (ToolCallId, String)>>>,
    /// Each running tool's name and input, for the detail of its result.
    tool_inputs: Arc<Mutex<HashMap<String, (String, Value)>>>,
    saw_text: Arc<AtomicBool>,
    /// Thinking deltas held for one journaled thought chunk.
    pending_thought: Arc<Mutex<Option<PendingThought>>>,
    /// Text arrived and a new model message began since: the next text starts
    /// a paragraph of its own rather than running on from the last message.
    message_break: Arc<AtomicBool>,
    closing: Arc<AtomicBool>,
    desktop: RpcClient,
    inputs: crate::user_input::Inputs,
    models: Arc<Mutex<Vec<ClaudeModel>>>,
    skill_catalog: Arc<Mutex<Result<Vec<crate::skills::ResolvedSkill>, String>>>,
    reported_extensions: Arc<Mutex<synchord_protocol::ExtensionSection>>,
    model: Arc<Mutex<String>>,
    effort: Arc<Mutex<Option<String>>>,
    /// Ultracode as Claude reports it in effect.
    ultracode: Arc<Mutex<bool>>,
    /// The CLI knows Ultracode as a setting of its own (2.1.329), read as it
    /// starts; an older one knows it only as an effort.
    knows_ultracode: Arc<AtomicBool>,
    /// Fast mode as initialize reported it and Synchord last applied it.
    fast: Arc<Mutex<Option<ClaudeFast>>>,
    permission_mode: Arc<Mutex<String>>,
    conversation_choices: Arc<Mutex<choices::Choices>>,
    /// A plugin directory chosen when it started (`plugin_dir`).
    plugin_dir: Option<String>,
    /// The advisors Claude Code offers here (`/advisor`'s hint), and this
    /// conversation's, in effect (`advisor`).
    advisors: Arc<Mutex<Vec<String>>>,
    advisor: Arc<Mutex<Option<String>>>,
    /// Whether `/autocompact` is offered, and this conversation's window (`autocompact`).
    knows_compact_window: Arc<AtomicBool>,
    compact_window: Arc<Mutex<Option<u64>>>,
    /// This conversation's fallback model, and the one its process started
    /// with, which Claude Code keeps until it starts again (`fallback`).
    fallback: Arc<Mutex<Option<String>>>,
    fallback_started: Option<String>,
    /// What of the transcript has been read for `/goal`, and the goal it says (`goal`).
    goal_record: Arc<Mutex<goal::GoalRecord>>,
    /// The native setter replaces the whole flag layer, so keep our layer.
    flag_settings: Arc<Mutex<Value>>,
    event_journal: EventJournal,
    /// Synchord's desktop tools (the browser; other apps' windows on
    /// Windows), each an MCP server of its own.
    desktop_mcp: Option<crate::desktop_mcp::DesktopMcp>,
    /// This turn's desktop tool calls in progress, with their input.
    desktop_calls: Arc<Mutex<HashMap<ToolCallId, (crate::desktop_tools::DesktopTool, Value)>>>,
    /// Synchord's team server, while this conversation leads.
    team: Option<crate::team::mcp::TeamMcp>,
    /// The `/btw` side conversation open on this one (`side`).
    side_questions: crate::side_questions::SideQuestions,
    /// The model's task list, shown as the plan (`plan`).
    tasks: Arc<Mutex<plan::Tasks>>,
    /// The uuid of the person's latest message Synchord sent, which a rewind
    /// names as the last it saw (`conversation_rewind`).
    last_prompt: Arc<Mutex<Option<String>>>,
    subagents: Arc<Mutex<subagents::Children>>,
}

/// Claude Code's native permission modes, as its CLI and control protocol
/// spell them.
const CLAUDE_PERMISSION_MODES: [(&str, &str, &str); 6] = [
    (
        "default",
        "Default",
        "Use Claude Code's normal rules and ask when native policy requires approval.",
    ),
    (
        "plan",
        "Plan",
        "Plan and inspect without making project changes.",
    ),
    (
        "acceptEdits",
        "Accept edits",
        "Allow native file-edit operations while retaining other permission checks.",
    ),
    (
        "auto",
        "Auto",
        "Use Claude's safety classifier without prompts; requires an eligible account, model, and provider.",
    ),
    (
        "dontAsk",
        "Don't ask",
        "Do not open new permission prompts; unapproved operations remain unavailable.",
    ),
    (
        "bypassPermissions",
        "Bypass permissions",
        "Run tools without Claude's permission checks. Use only in an isolated environment.",
    ),
];

/// Automatic approval, every Agent's default.
const CLAUDE_DEFAULT_PERMISSION: &str = "bypassPermissions";

/// Claude Code's Ultracode: dynamic workflows, which Claude then plans for
/// every substantive task. From 2.1.329 it is a switch of its own at any
/// effort (the `ultracode` setting, live only while workflows are on for the
/// session); before, and still as `/effort ultracode`, it was set like an
/// effort and ran at xhigh. No model lists it: it is offered wherever `xhigh`
/// is, and the catalog marks such a model by listing it among its efforts.
pub(crate) const ULTRACODE: &str = "ultracode";

/// The `ultracode` option's id, beside the effort.
pub(crate) const ULTRACODE_OPTION: &str = "ultracode";

const ULTRACODE_DESCRIPTION: &str = "Dynamic workflows at any effort, for this conversation only: Claude plans multi-agent workflows for substantive tasks and uses much more of your plan.";

const ULTRACODE_UNAVAILABLE: &str = "Ultracode is not available for this session, even with dynamic workflows turned on for it: an organization policy or managed setting may disable workflows, or the model does not support it.";

/// The flag settings that choose an effort: the level alone. Ultracode stays
/// as it was, since the session's layer carries it (`ultracode_settings`).
fn effort_settings(requested: Option<&str>) -> Value {
    json!({"effortLevel": requested})
}

/// The flag settings that turn Ultracode on or off. On is choosing dynamic
/// workflows, so it turns them on for this session's flag layer: on Pro they
/// default off, and the user's own Claude settings stay untouched. Off gives
/// them back to the plan's default (measured on 2.1.329).
fn ultracode_settings(on: bool) -> Value {
    if on {
        json!({"ultracode": true, "enableWorkflows": true})
    } else {
        json!({"ultracode": false, "enableWorkflows": null})
    }
}

/// An older Claude Code knows Ultracode only as an effort: xhigh plus
/// workflows. Sent without the `ultracode` key, which would outweigh it.
fn legacy_ultracode_settings() -> Value {
    json!({"effortLevel": ULTRACODE, "enableWorkflows": true})
}

/// A model's efforts as Claude reports them, plus ultracode where the model
/// has the `xhigh` it needs: the catalog's mark that the model can run it.
pub(crate) fn with_ultracode(mut efforts: Vec<String>) -> Vec<String> {
    if efforts.iter().any(|effort| effort == "xhigh")
        && !efforts.iter().any(|effort| effort == ULTRACODE)
    {
        efforts.push(ULTRACODE.to_owned());
    }
    efforts
}

/// What the CLI actually runs at, from `get_settings`: whatever was asked for,
/// an environment override or an effort cap can leave something else in effect.
struct AppliedEffort {
    effort: Option<String>,
    ultracode: bool,
    /// The CLI reports `ultracodeRequested`: it knows Ultracode as a setting
    /// of its own (2.1.329), not only as an effort.
    knows_ultracode: bool,
}

/// The effort a session shows: the Agent's default when none was asked for,
/// and otherwise the level in effect -- xhigh where Ultracode was asked for
/// as an effort. Ultracode itself is shown by its own switch.
fn shown_effort(requested: Option<&str>, applied: &AppliedEffort) -> Option<String> {
    requested.map(|requested| {
        applied.effort.clone().unwrap_or_else(|| {
            if requested == ULTRACODE {
                "xhigh".to_owned()
            } else {
                requested.to_owned()
            }
        })
    })
}

/// Whether a conversation starts in Ultracode, and whether it was asked for
/// now rather than saved: a reopened conversation whose Ultracode cannot run
/// opens without it, a new one asked to start in it fails with the reason.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct UltracodeAsk {
    on: bool,
    explicit: bool,
}

/// The Ultracode a process starts with: the start choice, or `ultracode` as an
/// effort (a client from before the switch), else the conversation's saved
/// switch -- or, saved before the switch existed, its effort `ultracode`.
fn initial_ultracode(
    choice: Option<bool>,
    requested_effort: Option<&str>,
    restored: Option<&SessionSnapshot>,
) -> UltracodeAsk {
    if let Some(on) = choice.or_else(|| (requested_effort == Some(ULTRACODE)).then_some(true)) {
        return UltracodeAsk { on, explicit: true };
    }
    let saved = |id: &str| {
        restored?
            .config_options
            .iter()
            .find(|option| option.id == id)
            .and_then(|option| match &option.current_value {
                SessionConfigValue::String(value) => Some(value.clone()),
                _ => None,
            })
    };
    let on = saved(ULTRACODE_OPTION).as_deref() == Some("on")
        || (requested_effort.is_none() && saved("reasoning_effort").as_deref() == Some(ULTRACODE));
    UltracodeAsk {
        on,
        explicit: false,
    }
}

fn claude_permission_mode(value: &str) -> bool {
    CLAUDE_PERMISSION_MODES
        .iter()
        .any(|(mode, ..)| *mode == value)
}

fn permission_choice((value, name, description): (&str, &str, &str)) -> SessionConfigChoice {
    SessionConfigChoice {
        value: value.to_owned(),
        name: name.to_owned(),
        description: Some(description.to_owned()),
    }
}

/// The modes a new Claude Code conversation can start in, the default first.
pub(crate) fn permission_choices() -> Vec<SessionConfigChoice> {
    let default = CLAUDE_PERMISSION_MODES
        .into_iter()
        .filter(|(mode, ..)| *mode == CLAUDE_DEFAULT_PERMISSION);
    let others = CLAUDE_PERMISSION_MODES
        .into_iter()
        .filter(|(mode, ..)| *mode != CLAUDE_DEFAULT_PERMISSION);
    default.chain(others).map(permission_choice).collect()
}

/// The mode a Claude Code process starts in: the one asked for, else the one
/// the conversation had when it was last open, else ask for a restored one. A restart
/// therefore neither widens nor narrows a conversation's approvals.
fn initial_permission(
    requested: Option<&str>,
    restored: Option<&SessionSnapshot>,
) -> Result<String, String> {
    if let Some(mode) = requested {
        return if claude_permission_mode(mode) {
            Ok(mode.to_owned())
        } else {
            Err(format!("unknown Claude Code permission mode: {mode}"))
        };
    }
    let saved = restored
        .and_then(|snapshot| {
            snapshot
                .config_options
                .iter()
                .find(|option| option.id == "permission_mode")
        })
        .and_then(|option| match &option.current_value {
            SessionConfigValue::String(mode) if claude_permission_mode(mode) => Some(mode.clone()),
            _ => None,
        });
    Ok(saved.unwrap_or_else(|| {
        if restored.is_some() {
            "default"
        } else {
            CLAUDE_DEFAULT_PERMISSION
        }
        .to_owned()
    }))
}

/// The model a process starts on: the one asked for, else the one its
/// record holds -- a copy continued with a chosen model keeps it there, and
/// a reopened conversation shows the alias it last ran on. `default` and
/// `auto` name no model: the CLI keeps the resumed conversation's own then, as with effort below.
fn initial_model(requested: Option<String>, restored: Option<&SessionSnapshot>) -> Option<String> {
    let selected = requested.or_else(|| {
        let option = restored?
            .config_options
            .iter()
            .find(|option| option.id == "model")?;
        match &option.current_value {
            SessionConfigValue::String(value)
                if option.choices.iter().any(|choice| choice.value == *value) =>
            {
                Some(value.clone())
            }
            _ => None,
        }
    });
    selected.filter(|model| !model.is_empty() && !matches!(model.as_str(), "default" | "auto"))
}

/// Native resume keeps the model, but 2.1.289 resets effort without an
/// explicit flag. Restore the last offered choice; default stays native.
fn initial_effort(requested: Option<String>, restored: Option<&SessionSnapshot>) -> Option<String> {
    let selected = requested.or_else(|| {
        let option = restored?
            .config_options
            .iter()
            .find(|option| option.id == "reasoning_effort")?;
        match &option.current_value {
            SessionConfigValue::String(value)
                if option.choices.iter().any(|choice| choice.value == *value) =>
            {
                Some(value.clone())
            }
            _ => None,
        }
    });
    selected
        .filter(|effort| !effort.is_empty() && !matches!(effort.as_str(), "default" | "auto"))
        // Ultracode asked for as an effort is its switch at the level it ran at.
        .map(|effort| {
            if effort == ULTRACODE {
                "xhigh".to_owned()
            } else {
                effort
            }
        })
}

impl ClaudeSession {
    #[allow(clippy::too_many_arguments)]
    pub async fn launch(
        desktop: RpcClient,
        workspace_path: AgentPath,
        requested_model: Option<String>,
        requested_effort: Option<String>,
        requested_permission: Option<String>,
        requested_choices: Option<SessionStartChoices>,
        requested_plugin_dir: Option<String>,
        identity: SessionIdentity,
        event_journal: EventJournal,
        desktop_tools: crate::desktop_tools::DesktopTools,
        team: Option<crate::team::LeadLaunch>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let plugin_dir =
            plugin_dir::initial(requested_plugin_dir, identity.restored_snapshot.as_ref());
        let permission = initial_permission(
            requested_permission.as_deref(),
            identity.restored_snapshot.as_ref(),
        )?;
        let requested_model = initial_model(requested_model, identity.restored_snapshot.as_ref());
        let ultracode = initial_ultracode(
            requested_choices
                .as_ref()
                .and_then(|choices| choices.ultracode),
            requested_effort.as_deref(),
            identity.restored_snapshot.as_ref(),
        );
        let requested_effort =
            initial_effort(requested_effort, identity.restored_snapshot.as_ref());
        let requested_choices =
            choices::initial(requested_choices, identity.restored_snapshot.as_ref())?;
        let attempted_native_resume = identity.native_session_id.is_some();
        match Self::launch_once(
            desktop.clone(),
            workspace_path.clone(),
            requested_model.clone(),
            requested_effort.clone(),
            ultracode,
            permission.clone(),
            requested_choices.clone(),
            plugin_dir.clone(),
            identity.clone(),
            event_journal.clone(),
            desktop_tools,
            team.clone(),
        )
        .await
        {
            Ok(session) => Ok(session),
            // The native transport had the same silent-substitution
            // shape as the ACP adapters -- a failed --resume started a blank
            // conversation and said nothing. The retry now needs consent.
            Err(error) if attempted_native_resume && !identity.allow_replacement => {
                Err(replacement_offer(
                    "Claude Code",
                    identity.native_session_id.as_deref().unwrap_or("unknown"),
                    format!("native resume failed: {error}"),
                ))
            }
            Err(error) if attempted_native_resume => {
                eprintln!(
                    "Claude Code native resume failed; starting a new native session: {error}"
                );
                let fresh_identity = SessionIdentity {
                    native_session_id: None,
                    ..identity
                };
                Self::launch_once(
                    desktop,
                    workspace_path,
                    requested_model,
                    requested_effort,
                    ultracode,
                    permission,
                    requested_choices,
                    plugin_dir,
                    fresh_identity,
                    event_journal,
                    desktop_tools,
                    team,
                )
                .await
            }
            Err(error) => Err(error),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn launch_once(
        desktop: RpcClient,
        workspace_path: AgentPath,
        requested_model: Option<String>,
        requested_effort: Option<String>,
        ultracode: UltracodeAsk,
        permission_mode: String,
        requested_choices: SessionStartChoices,
        plugin_dir: Option<String>,
        identity: SessionIdentity,
        event_journal: EventJournal,
        desktop_tools: crate::desktop_tools::DesktopTools,
        team: Option<crate::team::LeadLaunch>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let launch = launch_for(AgentKind::Claude);
        let version = read_version(std::path::Path::new(&launch.command))
            .await
            .unwrap_or_else(|| "unknown".to_owned());
        let native_session_id = identity
            .native_session_id
            .clone()
            .unwrap_or_else(|| SessionId::new().to_string());
        let desktop_mcp = crate::desktop_mcp::DesktopMcp::start(
            desktop.clone(),
            AgentKind::Claude,
            identity.session_id.clone(),
            event_journal.clone(),
            desktop_tools,
        )
        .await?;
        // The team server is loaded only while delegation is on: Claude
        // takes its MCP servers when it starts, so switching it on restarts
        // the process.
        let team = crate::team::mcp::TeamMcp::for_lead(team).await?;
        let mut servers = serde_json::Map::new();
        for config in desktop_mcp
            .iter()
            .map(|servers| servers.native_config())
            .chain(team.iter().map(|server| server.native_config()))
        {
            if let Value::Object(entries) = config {
                servers.extend(entries);
            }
        }
        let run_reader = crate::runs::readonly::journal(&event_journal);
        if run_reader {
            servers.clear();
        }
        let mcp_env = crate::mcp_bridge::split_claude_config(&mut servers);
        let mcp_config = json!({"mcpServers":servers}).to_string();
        let launch_options = crate::session_tool_restrictions::read_launch_options(
            event_journal.root(),
            &identity.session_id,
            AgentKind::Claude,
        )?;
        let restrictions = launch_options.tool_restrictions;
        let tools = if run_reader {
            "Read,Glob,Grep".to_owned()
        } else {
            restrictions
                .allow_tools
                .map_or_else(|| "default".to_owned(), |tools| tools.join(","))
        };
        let mut command = Command::new(&launch.command);
        command.args([
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            // Thinking as summaries: in stream-json the CLI otherwise asks
            // the API for `omitted` thinking and Synchord receives empty
            // thinking blocks (measured on 2.1.300: the hidden flag's
            // choices are summarized/omitted/highlights, accepted with
            // stream-json I/O and refused at once otherwise). The display
            // changes what is shown, not what is billed; the person's own
            // `showThinkingSummaries` setting is left alone.
            "--thinking-display",
            "summarized",
            "--include-partial-messages",
            "--forward-subagent-text",
            "--replay-user-messages",
            "--permission-mode",
            permission_mode.as_str(),
            "--allow-dangerously-skip-permissions",
            "--permission-prompt-tool",
            "stdio",
            "--tools",
            &tools,
            "--mcp-config",
            &mcp_config,
        ]);
        if let Some(denied) = restrictions
            .disallow_tools
            .filter(|names| !names.is_empty())
        {
            command.args(["--disallowedTools", &denied.join(",")]);
        }
        // Merge the desktop tools' servers into Claude's own MCP
        // configuration. The user chose native CLI parity: conversations also
        // load user/project servers. Isolated catalog/health probes still use
        // strict config. Each desktop tool still requires the host's concrete
        // allow-once approval unless the conversation is in full access
        // (`full_access.rs`); the team tool's authority is the user's switch.
        let allowed = desktop_mcp
            .iter()
            .flat_map(|servers| servers.claude_names())
            .chain(team.as_ref().map(|_| crate::team::CLAUDE_TOOL))
            .collect::<Vec<_>>();
        let mut flag_settings = serde_json::Map::new();
        if run_reader {
            // The person's own settings only: a project's (the folder's
            // `.claude/settings.json` and `.local`) ran its `apiKeyHelper`
            // under every other flag here (measured on 2.1.329).
            command.args(["--strict-mcp-config", "--setting-sources", "user"]);
            flag_settings.insert("disableAllHooks".into(), json!(true));
        }
        if let Some(style) = &requested_choices.output_style {
            flag_settings.insert("outputStyle".into(), json!(style));
        }
        // This conversation's advisor and window, as it had them; confirmed once it answers.
        let restored_advisor = advisor::saved(identity.restored_snapshot.as_ref());
        let restored_window = autocompact::saved(identity.restored_snapshot.as_ref());
        if let Some(model) = &restored_advisor {
            flag_settings.insert(advisor::SETTING.into(), json!(model));
        }
        if let Some(window) = restored_window {
            flag_settings.insert(autocompact::SETTING.into(), json!(window));
        }
        let restored_fallback = fallback::saved(identity.restored_snapshot.as_ref());
        if let Some(model) = &restored_fallback {
            flag_settings.insert(fallback::SETTING.into(), fallback::setting(model));
        }
        // Started in it, as `--settings` measured on 2.1.329 (any effort).
        if ultracode.on
            && let Value::Object(on) = ultracode_settings(true)
        {
            flag_settings.extend(on);
        }
        let flag_settings = Value::Object(flag_settings);
        if flag_settings
            .as_object()
            .is_some_and(|flags| !flags.is_empty())
        {
            command.args(["--settings", &flag_settings.to_string()]);
        }
        if let Some(agent) = requested_choices
            .agent_variant
            .as_deref()
            .filter(|v| !v.is_empty())
        {
            command.args(["--agent", agent]);
        }
        // The conversation's own plugins, which its hooks and MCP servers come
        // with; a read-only run member takes none.
        if !run_reader && let Some(dir) = &plugin_dir {
            command.args(["--plugin-dir", dir]);
        }
        if !run_reader && !allowed.is_empty() {
            command.args(["--allowedTools", &allowed.join(",")]);
        }
        // A lead's policy belongs in its system prompt, where Droppy Code's
        // Hydra keeps it too: it outweighs a tool's description.
        if let Some(mut prompt) = launch_options.append_system_prompt {
            if team.is_some() {
                prompt.push_str("\n\n");
                prompt.push_str(&crate::team::tool_lead_policy());
            }
            // Use one argument so a prompt beginning with a dash is literal.
            command.arg(format!("--append-system-prompt={prompt}"));
        } else if team.is_some() {
            command.args(["--append-system-prompt", &crate::team::tool_lead_policy()]);
        }
        // A fork is written by the CLI only with its first message. Until its
        // transcript exists the conversation relaunches as that fork; once it
        // does, it resumes as itself and the pending record goes.
        let root = event_journal.root().to_path_buf();
        let pending = match crate::pending_fork::read(&root, &identity.session_id) {
            Some(_)
                if crate::native_history::claude::transcript_path(&native_session_id).is_some() =>
            {
                crate::pending_fork::remove(&root, &identity.session_id);
                None
            }
            pending => pending,
        };
        if let Some(fork) = &pending {
            command.args([
                "--resume",
                &fork.source_native_session_id,
                "--fork-session",
                "--session-id",
                &native_session_id,
            ]);
            if let Some(entry) = &fork.resume_at {
                command.args(["--resume-session-at", entry]);
            }
        } else if identity.native_session_id.is_some()
            && !(identity
                .restored_snapshot
                .as_ref()
                .is_some_and(|view| view.turns.is_empty())
                && (crate::conversation_directory::can_reuse_empty_claude(
                    &root,
                    &identity.session_id,
                    &native_session_id,
                ) || fallback::restarts_unwritten(&identity.session_id, &native_session_id)))
        {
            command.args(["--resume", &native_session_id]);
        } else {
            command.args(["--session-id", &native_session_id]);
        }
        if let Some(model) = requested_model.as_deref() {
            command.args(["--model", model]);
        }
        if let Some(effort) = requested_effort.as_deref() {
            command.args(["--effort", effort]);
        }
        crate::claude_entrypoint::apply(&mut command, &root);
        // Strip any inherited Synchord MCP channel credentials before supplying
        // only this conversation's own channels via Claude Code's environment.
        command
            .env_remove(crate::mcp_bridge::ADDRESS)
            .env_remove(crate::mcp_bridge::TOKEN);
        for (key, _) in std::env::vars_os() {
            if key.to_str().is_some_and(|name| {
                name.to_ascii_uppercase()
                    .starts_with(crate::mcp_bridge::ENV_PREFIX)
            }) {
                command.env_remove(key);
            }
        }
        for (key, value) in &mcp_env {
            command.env(key, value);
        }
        let mut child = crate::process_tree::spawn_child(
            command
                // The official ACP wrapper opts into these same CLI state frames.
                // A result alone cannot establish that a steered turn has ended.
                .env("CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS", "1")
                // Backups of each file a message edits, which `/rewind` restores;
                // Claude Code's own TUI keeps them, an SDK client opts in.
                .env("CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING", "true")
                .current_dir(workspace_path.as_str())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true),
        )?;
        let stdin = child
            .stdin
            .take()
            .ok_or("Claude Code stdin was not piped")?;
        let stdout = child
            .stdout
            .take()
            .ok_or("Claude Code stdout was not piped")?;
        let stderr = child
            .stderr
            .take()
            .ok_or("Claude Code stderr was not piped")?;

        let initial_model = requested_model.unwrap_or_else(|| "default".to_owned());
        let subagents = subagents::load(&root, &identity.session_id, &native_session_id);
        let goal_record = Arc::new(Mutex::new(goal::GoalRecord::for_session(
            &root,
            &identity.session_id,
        )));
        let session = Self {
            inputs: crate::user_input::Inputs::default(),
            command: Arc::new(launch.command),
            stdin: Arc::new(Mutex::new(stdin)),
            child: Arc::new(Mutex::new(child)),
            pending_controls: Arc::new(Mutex::new(HashMap::new())),
            usage: Arc::new(Mutex::new(usage::UsageObserver::default())),
            native_session_id: native_session_id.into(),
            fast: Arc::new(Mutex::new(None)),
            agent: AgentImplementation {
                id: AgentKind::Claude,
                name: "Claude Code".to_owned(),
                version,
                protocol_version: 1,
            },
            snapshot: Arc::new(Mutex::new(crate::session::initial_session_snapshot(
                &identity,
                workspace_path,
                Vec::new(),
                Vec::new(),
                // A follow-up is written into the same stream-json input as
                // `priority: "now"`, which the CLI delivers into the running
                // generation. That is this adapter's own steering, not the ACP
                // wrapper's `_session/steering`.
                // Images go in as the Messages API's content blocks, which
                // stream-json input takes as they are.
                crate::session::SessionCapabilities {
                    accepts_image_prompts: true,
                    // Stream-json user messages carry base64 image blocks
                    // (the official Agent SDK streaming-input contract).
                    image_input_supported: Some(true),
                    file_input_media_types: crate::file_input::native_types(
                        synchord_protocol::AgentKind::Claude,
                    ),
                    accepts_turn_steering: true,
                    // `rewind_conversation`, 2.1.289 on (`conversation_rewind`).
                    rewinds_conversation: true,
                    rewinds_files_with_conversation: false,
                },
            ))),
            event_delivery: Arc::new(Mutex::new(())),
            approval_delivery: Arc::new(Mutex::new(())),
            pending_approvals: Arc::new(Mutex::new(HashMap::new())),
            cancelled_controls: Arc::new(Mutex::new(HashSet::new())),
            current_turn: Arc::new(Mutex::new(None)),
            turn_model: Arc::default(),
            cancel_requested: Arc::new(Mutex::new(None)),
            steering: Arc::new(Mutex::new(Steering::default())),
            turn_actions: Arc::new(Mutex::new(())),
            config_actions: Arc::default(),
            pending_interactions: Arc::new(Mutex::new(HashSet::new())),
            native_task_ids: Arc::new(Mutex::new(HashSet::new())),
            background_reply: Arc::new(AtomicBool::new(false)),
            background_turn: Arc::new(Mutex::new(None)),
            pending_notification: Arc::new(Mutex::new(None)),
            active_tools: Arc::new(Mutex::new(HashMap::new())),
            tool_inputs: Arc::new(Mutex::new(HashMap::new())),
            saw_text: Arc::new(AtomicBool::new(false)),
            pending_thought: Arc::new(Mutex::new(None)),
            message_break: Arc::new(AtomicBool::new(false)),
            closing: Arc::new(AtomicBool::new(false)),
            desktop,
            models: Arc::new(Mutex::new(Vec::new())),
            skill_catalog: Arc::new(Mutex::new(Err(
                "Claude has not reported its commands yet".into()
            ))),
            reported_extensions: Arc::new(Mutex::new(crate::agent_extensions::unavailable(
                synchord_protocol::ExtensionKind::CommandsAndSkills,
                "Claude Code has not reported its command catalog yet.",
            ))),
            model: Arc::new(Mutex::new(initial_model)),
            effort: Arc::new(Mutex::new(requested_effort)),
            ultracode: Arc::new(Mutex::new(false)),
            knows_ultracode: Arc::new(AtomicBool::new(true)),
            permission_mode: Arc::new(Mutex::new(permission_mode)),
            conversation_choices: Arc::default(),
            plugin_dir,
            advisors: Arc::default(),
            advisor: Arc::new(Mutex::new(restored_advisor)),
            knows_compact_window: Arc::new(AtomicBool::new(false)),
            compact_window: Arc::new(Mutex::new(restored_window)),
            fallback: Arc::new(Mutex::new(restored_fallback.clone())),
            fallback_started: restored_fallback,
            goal_record,
            flag_settings: Arc::new(Mutex::new(flag_settings)),
            event_journal: event_journal.with_file_diffs(),
            desktop_mcp,
            desktop_calls: Arc::new(Mutex::new(HashMap::new())),
            team,
            side_questions: crate::side_questions::SideQuestions::default(),
            tasks: Arc::new(Mutex::new(plan::Tasks::default())),
            last_prompt: Arc::default(),
            subagents: Arc::new(Mutex::new(subagents)),
        };
        if let Some(servers) = &session.desktop_mcp {
            servers
                .attach(session.snapshot.clone(), session.event_delivery.clone())
                .await;
        }
        tokio::spawn(read_stdout(session.clone(), stdout));
        tokio::spawn(read_stderr(stderr));

        let initialized = match session.call_control(json!({"subtype": "initialize"})).await {
            Ok(value) => value,
            Err(error) => {
                session.close().await;
                return Err(format!("Claude Code initialize failed: {error}").into());
            }
        };
        match choices::Choices::reported(&initialized, &requested_choices) {
            Ok(choices) => *session.conversation_choices.lock().await = choices,
            Err(error) => {
                session.close().await;
                return Err(error.into());
            }
        }
        *session.advisors.lock().await = advisor::offered(&initialized);
        session
            .knows_compact_window
            .store(autocompact::offered(&initialized), Ordering::SeqCst);
        session.confirm_advisor_and_window().await;
        // A goal of a resumed conversation, as Claude Code restores it: from its transcript.
        session.observe_goal().await;
        // The folders given to this conversation alone (`/add-dir`) outlive
        // its processes. One Claude Code refuses leaves the conversation
        // without them, never unopened: it asks before reaching them.
        let directories = crate::session_directories::read(&root, &identity.session_id);
        if !directories.is_empty()
            && let Err(error) = session.set_session_directories(&directories).await
        {
            eprintln!("agentd: {error}");
        }
        let models = parse_models(&initialized);
        if models.is_empty() {
            session.close().await;
            return Err("Claude Code initialize returned no models".into());
        }
        // An agent can select a model while the menu's default alias still
        // names another one. Reflect the applied model before effort checks.
        if !session.conversation_choices.lock().await.variant.is_empty() {
            let reported = session
                .call_control(json!({"subtype":"get_settings"}))
                .await;
            let preferred = session.model.lock().await.clone();
            let actual = reported
                .as_ref()
                .ok()
                .and_then(|v| v.pointer("/applied/model"))
                .and_then(Value::as_str);
            let alias = actual.and_then(|actual| {
                crate::model_catalog::claude_alias_for_reported(&models, &preferred, actual)
            });
            match alias {
                Some(alias) if preferred == "default" || alias == preferred => {
                    *session.model.lock().await = alias
                }
                _ => {
                    session.close().await;
                    return Err("Claude Code did not confirm the selected agent's requested model from its catalog".into());
                }
            }
        }
        let model = session.model.lock().await.clone();
        let selected = models
            .iter()
            .find(|candidate| candidate.id == model)
            .ok_or_else(|| format!("unknown Claude Code model: {model}"))?;
        if let Some(effort) = session.effort.lock().await.as_deref()
            && !selected.efforts.iter().any(|candidate| candidate == effort)
        {
            session.close().await;
            return Err(format!("unsupported Claude Code effort {effort} for {model}").into());
        }
        // Claude's own settings can start every session in Ultracode, and an
        // override or cap can change the level asked for.
        if let Some(mut applied) = session.applied_effort().await {
            let requested = session.effort.lock().await.clone();
            if ultracode.on && !applied.ultracode {
                // An older Claude Code knows it only as an effort.
                if !applied.knows_ultracode {
                    let _ = session
                        .apply_flag_patch(legacy_ultracode_settings(), &[ULTRACODE_OPTION])
                        .await;
                    if let Some(again) = session.applied_effort().await {
                        applied = again;
                    }
                }
                if !applied.ultracode {
                    if ultracode.explicit {
                        session.close().await;
                        return Err(ULTRACODE_UNAVAILABLE.into());
                    }
                    // Saved on, it opens without it rather than not at all.
                    let _ = session
                        .apply_flag_patch(ultracode_settings(false), &[])
                        .await;
                    if let Some(again) = session.applied_effort().await {
                        applied = again;
                    }
                }
            }
            *session.effort.lock().await = shown_effort(requested.as_deref(), &applied);
            *session.ultracode.lock().await = applied.ultracode;
            session
                .knows_ultracode
                .store(applied.knows_ultracode, Ordering::SeqCst);
        }
        *session.fast.lock().await = claude_fast(&initialized);
        *session.models.lock().await = models;
        // A saved fallback this catalog lacks, or that is now its model, goes.
        session.confirm_fallback().await;
        let options = session.current_options().await?;
        let commands = parse_commands(&initialized);
        *session.skill_catalog.lock().await = crate::skills::claude(
            &session.snapshot().await.session_id,
            &initialized,
            &commands,
        );
        *session.reported_extensions.lock().await =
            crate::agent_extensions::claude_commands(&initialized);
        {
            let mut snapshot = session.snapshot.lock().await;
            snapshot.commands = commands;
        }
        // A conversation can close before its first turn or settings change.
        // Persist the applied launch settings for that reopen as well.
        session
            .emit(
                None,
                SessionEventKind::ConfigOptionsChanged {
                    config_options: options,
                },
            )
            .await;
        let mut tasks = session
            .snapshot
            .lock()
            .await
            .tasks
            .clone()
            .unwrap_or_default();
        tasks.observing = true;
        tasks.live_background.clear();
        session
            .emit(None, SessionEventKind::TasksChanged { tasks })
            .await;
        session.refresh_quota().await;
        Ok(session)
    }

    pub fn agent(&self) -> AgentImplementation {
        self.agent.clone()
    }

    async fn id(&self) -> SessionId {
        self.snapshot.lock().await.session_id.clone()
    }

    pub fn native_session_id(&self) -> &str {
        &self.native_session_id
    }

    /// Whether this process loaded Synchord's team server.
    pub(crate) fn leads_team(&self) -> bool {
        self.team.as_ref().is_some_and(|team| team.is_open())
    }

    pub(crate) async fn skills(&self) -> Result<Vec<crate::skills::ResolvedSkill>, String> {
        self.skill_catalog.lock().await.clone()
    }

    /// Name a fork of this conversation and record where it starts. Claude Code
    /// writes a fork only with its first message (2.1.280), so nothing native
    /// happens here: the new conversation's first launch passes
    /// `--resume <this> --fork-session --session-id <fork>`, cut with
    /// `--resume-session-at` at the entry before the next turn.
    pub(crate) async fn fork(
        &self,
        cut: crate::session::ForkCut<'_>,
    ) -> Result<crate::session::NativeFork, String> {
        let current = self.current_turn.lock().await.clone();
        if crate::session::turn_running(&self.snapshot().await, current.as_ref()) {
            return Err(
                "Wait for the current Claude Code turn to finish before forking.".to_owned(),
            );
        }
        let source = self.native_session_id.to_string();
        if let Some(reason) = background_cut_refusal(&cut) {
            return Err(reason.to_owned());
        }
        let (kept, later) = match cut {
            crate::session::ForkCut::Whole => (Vec::new(), Vec::new()),
            crate::session::ForkCut::Through { turns, later } => (
                turns.iter().map(|turn| turn.id.clone()).collect(),
                later.iter().map(|turn| turn.id.clone()).collect(),
            ),
        };
        let lookup = source.clone();
        let resume_at = tokio::task::spawn_blocking(move || {
            if kept.is_empty() {
                crate::native_history::claude::transcript_path(&lookup).map(|_| None).ok_or_else(|| {
                    "Claude Code has not written this conversation yet; send a message before forking it."
                        .to_owned()
                })
            } else {
                crate::native_history::claude::fork_point(&lookup, &kept, &later)
            }
        })
        .await
        .map_err(|error| error.to_string())??;
        Ok(crate::session::NativeFork {
            native_session_id: SessionId::new().to_string(),
            state: None,
            pending: Some(crate::pending_fork::PendingFork {
                source_native_session_id: source,
                resume_at,
            }),
        })
    }

    pub async fn snapshot(&self) -> SessionSnapshot {
        self.snapshot.lock().await.clone()
    }

    pub(crate) async fn extensions(
        &self,
    ) -> (
        synchord_protocol::ExtensionSection,
        synchord_protocol::ExtensionSection,
    ) {
        let mut commands = self.reported_extensions.lock().await.clone();
        commands.source = "Claude Code conversation initialization".into();
        let mcp = self
            .call_control(json!({"subtype":"mcp_status"}))
            .await
            .map_err(|_| "Claude Code could not report its current MCP connections.".to_owned());
        (commands, crate::agent_extensions::claude_mcp(mcp))
    }

    pub(crate) async fn extension_control(&self, request: Value) -> Result<(), String> {
        self.call_control(request)
            .await
            .map(|_| ())
            .map_err(|_| "Claude Code could not confirm the extension operation.".into())
    }

    pub async fn start_turn(&self, turn: crate::attachments::NativeTurn) -> Result<TurnId, String> {
        let _config = self.config_actions.lock().await;
        let _actions = self.turn_actions.lock().await;
        self.turn_model.check()?;
        if self.background_reply.load(Ordering::Relaxed) {
            return Err("Claude Code is responding to a background task. Try again when that response ends.".to_owned());
        }
        let crate::attachments::NativeTurn {
            display_prompt,
            skill,
            prompt,
            attachments,
            origin,
            images,
            files,
            model_for_turn,
            allow_commands,
            ..
        } = turn;
        if allow_commands
            && skill.is_none()
            && let Some(command) = crate::session::user_shell_command(&display_prompt)
        {
            let command = command.to_owned();
            return self
                .start_composer_shell(display_prompt, command, origin)
                .await;
        }
        let command = allow_commands
            .then(|| slash_command_name(&prompt))
            .flatten();
        if command == Some("agents") {
            return self.start_agents_turn(display_prompt, attachments).await;
        }
        if let Some(command) = command
            && let Some(reason) = unavailable_claude_command_reason(command)
        {
            let turn_id = self
                .begin_turn(
                    display_prompt,
                    attachments,
                    skill.as_ref().map(|s| s.invocation()),
                    None,
                )
                .await?;
            self.emit(
                Some(turn_id.clone()),
                SessionEventKind::CommandOutput {
                    text: format!("**Command unavailable in Synchord:** {reason}"),
                },
            )
            .await;
            self.finish_turn_locked(
                &turn_id,
                TurnStatus::Failed,
                "unsupported_client_command".to_owned(),
            )
            .await;
            return Ok(turn_id);
        }
        match command {
            Some("context") => return self.start_control_turn(prompt, "get_context_usage").await,
            Some("hooks") => {
                if !crate::session::command_argument(&prompt).is_empty() {
                    return Err(
                        "/hooks takes no argument: it lists what this workspace's Claude Code settings hold. Change them in those files."
                            .to_owned(),
                    );
                }
                return self.start_control_turn(prompt, "get_settings").await;
            }
            Some("usage" | "cost" | "stats") => {
                return self.start_control_turn(prompt, "get_usage").await;
            }
            Some("status") => return self.start_control_turn(prompt, "get_status").await,
            Some("feedback" | "bug") => {
                let words = crate::session::command_argument(&prompt).to_owned();
                return self.start_feedback_turn(prompt, words).await;
            }
            _ => {}
        }
        if let Some(model) = &model_for_turn
            && !self
                .models
                .lock()
                .await
                .iter()
                .any(|choice| &choice.id == model)
        {
            return Err(format!("Unknown Claude Code model: {model}"));
        }
        let context = self
            .event_journal
            .composer_shell
            .pending(&self.event_journal, &display_prompt, allow_commands)
            .await;
        let turn_id = self
            .begin_turn(
                display_prompt,
                attachments,
                skill.as_ref().map(|s| s.invocation()),
                origin,
            )
            .await?;
        if command == Some("compact") {
            self.context_compact_started(&turn_id).await;
        }
        self.steering.lock().await.native_turn = Some(turn_id.clone());
        self.saw_text.store(false, Ordering::Relaxed);
        self.message_break.store(false, Ordering::Relaxed);
        if let Some(model) = model_for_turn {
            if model != *self.model.lock().await
                && let Err(error) = self.prepare_turn_model(&model).await
            {
                self.finish_turn_locked(&turn_id, TurnStatus::Failed, error.clone())
                    .await;
                return Err(error);
            }
            self.emit(Some(turn_id.clone()), crate::turn_model::selected(model))
                .await;
        }
        // Everything Synchord sends is what the user typed or explicitly
        // composed, so it is stamped as theirs -- which is also what lets the
        // `ultracode` keyword start a workflow for this one prompt.
        let body = if !allow_commands && skill.is_none() {
            crate::turn_source::forwarded_cli_text(&prompt).unwrap_or(prompt)
        } else {
            prompt
        };
        let body = if let Some(context) = &context {
            format!("{body}\n\n{context}")
        } else {
            body
        };
        let message = json!({
            "type": "user",
            "message": {"role": "user", "content": user_content(body, &images, &files)},
            "parent_tool_use_id": null,
            "session_id": self.native_session_id.as_ref(),
            "uuid": turn_id.as_str(),
            "origin": {"kind": "human"}
        });
        if let Err(error) = self.write_json(&message).await {
            self.finish_turn_locked(&turn_id, TurnStatus::Failed, error.clone())
                .await;
            return Err(error);
        }
        if context.is_some() {
            self.event_journal.composer_shell.delivered().await;
        }
        *self.last_prompt.lock().await = Some(turn_id.as_str().to_owned());
        Ok(turn_id)
    }

    /// Deliver a follow-up into the turn that is running.
    ///
    /// `priority: "now"` is what the CLI reads as "this belongs to the
    /// generation in flight" rather than as the next prompt, which is how the
    /// ACP wrapper steers over this same input. The message carries an id of its
    /// own: the turn keeps its identity, and the replay of that id is what says
    /// the follow-up reached the conversation.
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
            images,
            ..
        } = turn;
        // Serialize admission, writing and the accepted event against result,
        // idle, cancellation and close. A successful write must not race past
        // the turn's completion and silently become a new native turn.
        let _actions = self.turn_actions.lock().await;
        if self.closing.load(Ordering::Relaxed) {
            return Err("this Claude Code session is closing".to_owned());
        }
        // Idle, or a turn that is not the one running: nothing was delivered,
        // and a follow-up must never start a second turn behind the caller's
        // back.
        if self.current_turn.lock().await.as_ref() != Some(turn_id) {
            return Ok(false);
        }
        // A cancelled turn is on its way out; its result is the end, and an
        // input accepted here could not be applied to anything.
        if self.cancel_requested.lock().await.as_ref() == Some(turn_id) {
            return Ok(false);
        }
        if self.steering.lock().await.native_turn.as_ref() != Some(turn_id) {
            return Ok(false);
        }
        // Preserve the exact question/approval the user is answering. Desktop
        // tool calls have their own approval bridge, outside can_use_tool
        // callbacks.
        let priority = if !self.pending_interactions.lock().await.is_empty()
            || !self.desktop_calls.lock().await.is_empty()
        {
            "later"
        } else {
            "now"
        };
        let echo_id = uuid::Uuid::new_v4().to_string();
        let message = json!({
            "type": "user",
            "message": {"role": "user", "content": user_content(prompt.clone(), &images, &[])},
            "parent_tool_use_id": null,
            "session_id": self.native_session_id.as_ref(),
            "uuid": echo_id,
            "priority": priority,
            "origin": {"kind": "human"}
        });
        {
            let mut steering = self.steering.lock().await;
            steering.turn = Some(turn_id.clone());
            steering.echoes.push_back(echo_id.clone());
        }
        if let Err(error) = self.write_json(&message).await {
            // Nothing reached the Agent, so the turn is not steered and no
            // accepted event is recorded for it.
            let mut steering = self.steering.lock().await;
            steering.echoes.retain(|id| id != &echo_id);
            if steering.echoes.is_empty() && steering.held.is_none() {
                steering.turn = None;
            }
            return Err(error);
        }
        *self.last_prompt.lock().await = Some(echo_id);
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

    pub async fn cancel_turn(&self, turn_id: &TurnId) -> Result<bool, String> {
        let actions = self.turn_actions.lock().await;
        if self.event_journal.composer_shell.cancel(Some(turn_id)) {
            return Ok(true);
        }
        if self.current_turn.lock().await.as_ref() != Some(turn_id) {
            return Ok(false);
        }
        *self.cancel_requested.lock().await = Some(turn_id.clone());
        if let Some(servers) = &self.desktop_mcp {
            servers.cancel();
        }
        if let Some(team) = &self.team {
            team.cancel();
        }
        self.inputs.cancel_all().await;
        // The stdout reader must route the interrupt's control response.
        drop(actions);
        if let Err(error) = self
            .call_control(json!({"subtype": "interrupt", "cancel_queued": true}))
            .await
        {
            crate::session::clear_failed_cancel_request(&self.cancel_requested, turn_id).await;
            return Err(error);
        }
        Ok(true)
    }

    pub async fn background_tool(&self, tool_call_id: &ToolCallId) -> Result<bool, String> {
        let native = {
            let _actions = self.turn_actions.lock().await;
            if self.closing.load(Ordering::Relaxed) {
                return Err("Claude Code process is closed".to_owned());
            }
            let snapshot = self.snapshot.lock().await;
            let registered = snapshot.tasks.as_ref().is_some_and(|tasks| {
                tasks.items.iter().any(|task| {
                    task.tool_call_id.as_ref() == Some(tool_call_id)
                        && task.backgrounded == Some(false)
                })
            });
            if !registered {
                return Err(
                    "This tool has not reported a foreground task that can be backgrounded"
                        .to_owned(),
                );
            }
            self.active_tools
                .lock()
                .await
                .iter()
                .find(|(_, (id, _))| id == tool_call_id)
                .map(|(native, _)| native.clone())
                .ok_or("The tool call is no longer running in this session")?
        };
        let response = self
            .call_control(json!({"subtype":"background_tasks", "tool_use_id":native}))
            .await?;
        response
            .get("backgrounded")
            .and_then(Value::as_bool)
            .ok_or_else(|| {
                "Claude Code did not report whether the tool was backgrounded".to_owned()
            })
    }

    pub async fn stop_task(&self, task_id: &str) -> Result<bool, String> {
        if self.closing.load(Ordering::Relaxed) {
            return Err("Claude Code process is closed".to_owned());
        }
        if !self.native_task_ids.lock().await.contains(task_id) {
            return Err("The task is not owned by this live session".to_owned());
        }
        self.call_control(json!({"subtype":"stop_task", "task_id":task_id}))
            .await?;
        // An empty success is only an acknowledgement. The task event decides
        // whether it stopped; this also succeeds for already-finished tasks.
        Ok(true)
    }

    /// Fast mode through the session's flag layer, where the SDK opt-in lives
    /// (`fastMode`), read back from the effective settings before it is shown.
    async fn set_fast(
        &self,
        value: &str,
    ) -> Result<Vec<SessionConfigOption>, Box<dyn std::error::Error + Send + Sync>> {
        let on = match value {
            "on" => true,
            "off" => false,
            _ => return Err(format!("unsupported Claude Code fast mode: {value}").into()),
        };
        if self.fast.lock().await.is_none() {
            return Err("This Claude Code session does not report fast mode.".into());
        }
        self.apply_flag_patch(json!({"fastMode": on}), &[])
            .await
            .map_err(|error| format!("Claude Code fast mode change failed: {error}"))?;
        let effective = self
            .call_control(json!({"subtype": "get_settings"}))
            .await
            .ok()
            .and_then(|settings| {
                settings
                    .pointer("/effective/fastMode")
                    .and_then(Value::as_bool)
            })
            .unwrap_or(false);
        if effective != on {
            return Err("Claude Code did not apply the fast mode change.".into());
        }
        if let Some(fast) = self.fast.lock().await.as_mut() {
            fast.enabled = effective;
        }
        let options = self.current_options().await?;
        self.emit(
            None,
            SessionEventKind::ConfigOptionsChanged {
                config_options: options.clone(),
            },
        )
        .await;
        Ok(options)
    }

    /// Give Claude Code's session the conversation's name, as the SDK's
    /// `renameSession` does (`rename_session`, `source: "host"`): Claude
    /// Code keeps it in its transcript as the person's `custom-title`,
    /// where its own resume list and Synchord's title readback find it.
    pub async fn rename_native(&self, name: &str) -> Result<(), String> {
        self.call_control(json!({
            "subtype": "rename_session",
            "title": name,
            "source": "host",
            "session_id": self.native_session_id.as_ref(),
        }))
        .await
        .map(|_| ())
        .map_err(|error| format!("Claude Code did not rename its session: {error}"))
    }

    /// Claude Code's own title for this conversation, asked for as its
    /// desktop app asks (`generate_session_title`). Print mode names no
    /// session by itself: none of the fifteen `sdk-cli` transcripts on the
    /// user's computer had a title, against fourteen of the desktop app's and
    /// all five of the TypeScript SDK's, so Synchord's Claude
    /// conversations kept their first words. With `persist`, Claude Code
    /// keeps the title in its transcript as `ai-title`, where its own resume
    /// list and `native_history::claude::conversation_title` find it.
    pub(crate) async fn generate_title(&self, description: &str) -> Result<Option<String>, String> {
        let reply = self
            .call_control_as(
                SessionId::new().to_string(),
                json!({"subtype": "generate_session_title", "description": description, "persist": true}),
                TITLE_TIMEOUT,
            )
            .await?;
        Ok(reply
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_owned))
    }

    pub async fn set_config_option(
        &self,
        config_id: String,
        value: SessionConfigValue,
    ) -> Result<Vec<SessionConfigOption>, Box<dyn std::error::Error + Send + Sync>> {
        let _config = self.config_actions.lock().await;
        if self.current_turn.lock().await.is_some() {
            return Err("session configuration cannot change while a turn is running".into());
        }
        let SessionConfigValue::String(value) = value else {
            return Err("Claude Code configuration values must be strings".into());
        };
        if config_id == "agent_variant" {
            return Err("Choose the Claude Code agent in a new conversation.".into());
        }
        if config_id == "output_style" {
            return self.set_output_style(value).await;
        }
        if config_id == "reasoning_effort" {
            return self.set_effort(value).await;
        }
        if config_id == ULTRACODE_OPTION {
            return self.set_ultracode(&value).await;
        }
        if config_id == "fast_mode" {
            return self.set_fast(&value).await;
        }
        if config_id == advisor::OPTION_ID {
            return self.set_advisor(value).await;
        }
        if config_id == autocompact::OPTION_ID {
            return self.set_compact_window(value).await;
        }
        if config_id == fallback::OPTION_ID {
            return self.set_fallback(value).await;
        }
        if config_id == "permission_mode" {
            if !claude_permission_mode(&value) {
                return Err(format!("unsupported Claude Code permission mode: {value}").into());
            }
            self.call_control(json!({"subtype": "set_permission_mode", "mode": value}))
                .await
                .map_err(|error| format!("Claude Code permission mode change failed: {error}"))?;
            *self.permission_mode.lock().await = value;
            let options = self.current_options().await?;
            self.emit(
                None,
                SessionEventKind::ConfigOptionsChanged {
                    config_options: options.clone(),
                },
            )
            .await;
            return Ok(options);
        }
        if config_id != "model" {
            return Err(format!("unsupported Claude Code configuration: {config_id}").into());
        }
        let models = self.models.lock().await.clone();
        let selected = models
            .iter()
            .find(|candidate| candidate.id == value)
            .ok_or_else(|| format!("unknown Claude Code model: {value}"))?;
        let mut effort = self.effort.lock().await;
        if effort
            .as_ref()
            .is_some_and(|current| !selected.efforts.iter().any(|item| item == current))
        {
            *effort = None;
        }
        self.set_native_model(&value)
            .await
            .map_err(|error| format!("Claude Code model change failed: {error}"))?;
        *self.model.lock().await = value.clone();
        // A model that cannot run Ultracode leaves it off while it is chosen
        // (2.1.329 keeps it asked for, and on again on a model that can).
        if let Some(applied) = self.applied_effort().await {
            *effort = shown_effort(effort.as_deref(), &applied);
            *self.ultracode.lock().await = applied.ultracode;
        }
        drop(effort);
        // An advisor weaker than the new model, or a window it cannot hold, goes.
        self.confirm_advisor_and_window().await;
        // A fallback that is now the conversation's own model goes.
        self.confirm_fallback().await;
        let options = self.current_options().await?;
        self.emit(
            None,
            SessionEventKind::ConfigOptionsChanged {
                config_options: options.clone(),
            },
        )
        .await;
        Ok(options)
    }

    async fn set_native_model(&self, model: &str) -> Result<(), String> {
        self.call_control(json!({"subtype": "set_model", "model": model}))
            .await
            .map(|_| ())
    }

    async fn prepare_turn_model(&self, model: &str) -> Result<(), String> {
        self.turn_model.begin(model)?;
        self.set_native_model(model)
            .await
            .map_err(|error| format!("Claude Code could not select {model} for this turn: {error}"))
    }

    async fn applied_effort(&self) -> Option<AppliedEffort> {
        let settings = self
            .call_control(json!({"subtype": "get_settings"}))
            .await
            .ok()?;
        let applied = settings.get("applied")?;
        Some(AppliedEffort {
            effort: applied
                .get("effort")
                .and_then(Value::as_str)
                .map(str::to_owned),
            ultracode: applied
                .get("ultracode")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            knows_ultracode: applied.get("ultracodeRequested").is_some(),
        })
    }

    /// Ultracode on or off for the following turns, at the effort chosen. On
    /// where it cannot run leaves it off and says why; an older Claude Code,
    /// which knows it only as an effort, gets it at xhigh.
    async fn set_ultracode(
        &self,
        value: &str,
    ) -> Result<Vec<SessionConfigOption>, Box<dyn std::error::Error + Send + Sync>> {
        let on = match value {
            "on" => true,
            "off" => false,
            other => return Err(format!("unsupported Ultracode value: {other}").into()),
        };
        let model = self.model.lock().await.clone();
        if on
            && !self
                .models
                .lock()
                .await
                .iter()
                .find(|candidate| candidate.id == model)
                .is_some_and(|selected| selected.efforts.iter().any(|item| item == ULTRACODE))
        {
            return Err(ULTRACODE_UNAVAILABLE.into());
        }
        let level = self.effort.lock().await.clone();
        // An older Claude Code knows it only as an effort: xhigh with
        // workflows on, and off again with any other level -- the one it had.
        let legacy = !self.knows_ultracode.load(Ordering::SeqCst);
        let off = || {
            if legacy {
                json!({"effortLevel": level, "enableWorkflows": null})
            } else {
                ultracode_settings(false)
            }
        };
        let patch = if !on {
            off()
        } else if legacy {
            legacy_ultracode_settings()
        } else {
            ultracode_settings(true)
        };
        let remove: &[&str] = if legacy { &[ULTRACODE_OPTION] } else { &[] };
        self.apply_flag_patch(patch, remove)
            .await
            .map_err(|error| format!("Claude Code Ultracode change failed: {error}"))?;
        let applied = self.applied_effort().await;
        let running = applied.as_ref().is_some_and(|applied| applied.ultracode);
        if on && !running {
            let _ = self.apply_flag_patch(off(), remove).await;
            *self.ultracode.lock().await = false;
            return Err(ULTRACODE_UNAVAILABLE.into());
        }
        *self.ultracode.lock().await = running;
        if let Some(applied) = &applied {
            let shown = shown_effort(level.as_deref(), applied);
            *self.effort.lock().await = shown;
        }
        let options = self.current_options().await?;
        self.emit(
            None,
            SessionEventKind::ConfigOptionsChanged {
                config_options: options.clone(),
            },
        )
        .await;
        Ok(options)
    }

    /// Change effort for the following turns; Ultracode stays as it was. The
    /// level shown is the one Claude reports in effect afterwards. `ultracode`
    /// as an effort (`/effort ultracode`, a client from before the switch) is
    /// xhigh with Ultracode on, as Claude Code's own command has it.
    async fn set_effort(
        &self,
        value: String,
    ) -> Result<Vec<SessionConfigOption>, Box<dyn std::error::Error + Send + Sync>> {
        if value == ULTRACODE {
            self.set_level("xhigh".to_owned()).await?;
            return self.set_ultracode("on").await;
        }
        self.set_level(value).await
    }

    /// An effort level for the following turns, as `set_effort` asks for it.
    async fn set_level(
        &self,
        value: String,
    ) -> Result<Vec<SessionConfigOption>, Box<dyn std::error::Error + Send + Sync>> {
        let requested = (value != "default").then_some(value);
        let models = self.models.lock().await.clone();
        let model = self.model.lock().await.clone();
        if let Some(effort) = requested.as_deref()
            && !models
                .iter()
                .find(|candidate| candidate.id == model)
                .is_some_and(|selected| selected.efforts.iter().any(|item| item == effort))
        {
            return Err(format!("unsupported Claude Code effort {effort} for {model}").into());
        }
        self.apply_flag_patch(effort_settings(requested.as_deref()), &[])
            .await
            .map_err(|error| format!("Claude Code effort change failed: {error}"))?;
        let applied = self.applied_effort().await;
        let shown = match &applied {
            Some(applied) => shown_effort(requested.as_deref(), applied),
            None => requested,
        };
        *self.effort.lock().await = shown;
        if let Some(applied) = &applied {
            *self.ultracode.lock().await = applied.ultracode;
        }
        let options = self.current_options().await?;
        self.emit(
            None,
            SessionEventKind::ConfigOptionsChanged {
                config_options: options.clone(),
            },
        )
        .await;
        Ok(options)
    }

    /// Claude Code reports the mode it actually runs in with each `init`, and
    /// that report -- not the flag Synchord passed -- is what the session shows.
    async fn observe_permission_mode(&self, mode: &str) {
        if !claude_permission_mode(mode) {
            return;
        }
        {
            let mut current = self.permission_mode.lock().await;
            if *current == mode {
                return;
            }
            *current = mode.to_owned();
        }
        let options = self.current_options().await;
        if let Ok(config_options) = options {
            self.emit(
                None,
                SessionEventKind::ConfigOptionsChanged { config_options },
            )
            .await;
        }
    }

    pub async fn close(&self) {
        self.event_journal.composer_shell.cancel(None);
        crate::side_questions::end(self).await;
        let _actions = self.turn_actions.lock().await;
        if let Some(servers) = &self.desktop_mcp {
            servers.close();
        }
        if let Some(team) = &self.team {
            team.close();
        }
        self.inputs.cancel_all().await;
        self.closing.store(true, Ordering::Relaxed);
        self.close_quota().await;
        self.native_task_ids.lock().await.clear();
        let tasks = self.snapshot.lock().await.tasks.clone();
        if let Some(mut tasks) = tasks {
            tasks.observing = false;
            tasks.live_background.clear();
            self.emit(None, SessionEventKind::TasksChanged { tasks })
                .await;
        }
        let _ = self.child.lock().await.start_kill();
    }

    async fn write_json(&self, value: &Value) -> Result<(), String> {
        let mut line = serde_json::to_vec(value).map_err(|error| error.to_string())?;
        line.push(b'\n');
        let mut stdin = self.stdin.lock().await;
        stdin
            .write_all(&line)
            .await
            .map_err(|error| error.to_string())?;
        stdin.flush().await.map_err(|error| error.to_string())
    }

    async fn call_control(&self, request: Value) -> Result<Value, String> {
        self.call_control_as(SessionId::new().to_string(), request, CONTROL_TIMEOUT)
            .await
    }

    /// A control request under an id of the caller's, which can cancel it,
    /// waiting as long as `wait`.
    async fn call_control_as(
        &self,
        request_id: String,
        request: Value,
        wait: Duration,
    ) -> Result<Value, String> {
        let (sender, receiver) = oneshot::channel();
        self.pending_controls
            .lock()
            .await
            .insert(request_id.clone(), sender);
        let envelope = json!({
            "type": "control_request",
            "request_id": request_id,
            "request": request
        });
        if let Err(error) = self.write_json(&envelope).await {
            self.pending_controls.lock().await.remove(&request_id);
            return Err(error);
        }
        match timeout(wait, receiver).await {
            Ok(Ok(response)) => response,
            Ok(Err(_)) => Err("Claude Code control response channel closed".to_owned()),
            Err(_) => {
                self.pending_controls.lock().await.remove(&request_id);
                Err("Claude Code control request timed out".to_owned())
            }
        }
    }

    /// Claude answered a task notification with a generation of its own while
    /// no turn was running: record it as a turn the Agent began, so the reply,
    /// its tools and its end reach the conversation rather than only the task
    /// strip's last message.
    async fn begin_background_turn(&self) {
        let turn_id = TurnId::new();
        {
            let mut current = self.current_turn.lock().await;
            if current.is_some() {
                return;
            }
            *current = Some(turn_id.clone());
        }
        *self.background_turn.lock().await = Some(turn_id.clone());
        self.saw_text.store(false, Ordering::Relaxed);
        self.message_break.store(false, Ordering::Relaxed);
        // Without a notification to answer, Claude began for a reason it did
        // not report; the turn is not claimed for a background task.
        let origin = match self.pending_notification.lock().await.take() {
            Some(summary) => synchord_protocol::TurnOrigin::BackgroundTask { summary },
            None => synchord_protocol::TurnOrigin::Agent,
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
            *current = Some(turn_id.clone());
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

    async fn start_control_turn(
        &self,
        prompt: String,
        subtype: &'static str,
    ) -> Result<TurnId, String> {
        let turn_id = self.begin_turn(prompt, Vec::new(), None, None).await?;
        let returned = turn_id.clone();
        let session = self.clone();
        tokio::spawn(async move {
            let mut request = json!({"subtype": subtype});
            if subtype == "get_usage" {
                request["skip_behaviors"] = json!(true);
            }
            match session.call_control(request).await {
                Ok(value) => {
                    if subtype == "get_usage" {
                        session.record_quota(Some(&value)).await;
                    }
                    if subtype == "get_context_usage"
                        && let Some(usage) = context_usage_from(&value)
                    {
                        session.emit(Some(turn_id.clone()), usage).await;
                    }
                    let text = match subtype {
                        "get_context_usage" => format_context(&value),
                        "get_settings" => hooks::format_hooks(&value),
                        "get_status" => status_feedback::format_status(&value),
                        _ => format_usage(&value),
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
                    if subtype == "get_usage" {
                        session.record_quota(None).await;
                    }
                    session
                        .finish_turn(&turn_id, TurnStatus::Failed, error)
                        .await
                }
            }
        });
        Ok(returned)
    }

    async fn start_agents_turn(
        &self,
        prompt: String,
        attachments: Vec<synchord_protocol::AttachmentSummary>,
    ) -> Result<TurnId, String> {
        let turn_id = self.begin_turn(prompt, attachments, None, None).await?;
        let session = self.clone();
        let returned = turn_id.clone();
        tokio::spawn(async move {
            let workspace = session.snapshot.lock().await.workspace_path.clone();
            let mut command = Command::new(session.command.as_ref());
            command
                .args(["agents", "--json", "--all", "--cwd", workspace.as_str()])
                .stdin(Stdio::null())
                .kill_on_drop(true);
            let output = timeout(
                CLIENT_COMMAND_TIMEOUT,
                crate::process_tree::capture(&mut command),
            )
            .await;
            match output {
                Ok(Ok(output)) if output.status.success() => {
                    let values: Vec<Value> =
                        serde_json::from_slice(&output.stdout).unwrap_or_default();
                    let rows = values
                        .iter()
                        .take(64)
                        .map(|value| {
                            let name = value
                                .get("name")
                                .or_else(|| value.get("agent"))
                                .and_then(Value::as_str)
                                .unwrap_or("Background agent");
                            let status = value
                                .get("status")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown");
                            format!(
                                "- **{}** · {}",
                                sanitize_label(name),
                                sanitize_label(status)
                            )
                        })
                        .collect::<Vec<_>>();
                    let text = if rows.is_empty() {
                        "### Claude Code background agents\n\nNo active or completed background agents were reported for this workspace.".to_owned()
                    } else {
                        format!("### Claude Code background agents\n\n{}", rows.join("\n"))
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
                Ok(Ok(output)) => {
                    session
                        .finish_turn(
                            &turn_id,
                            TurnStatus::Failed,
                            bounded_error_text(&String::from_utf8_lossy(&output.stderr)),
                        )
                        .await
                }
                Ok(Err(error)) => {
                    session
                        .finish_turn(&turn_id, TurnStatus::Failed, error.to_string())
                        .await
                }
                Err(_) => {
                    session
                        .finish_turn(
                            &turn_id,
                            TurnStatus::Failed,
                            "Claude Code background-agent query timed out after 20 seconds"
                                .to_owned(),
                        )
                        .await
                }
            }
        });
        Ok(returned)
    }

    async fn finish_turn(&self, turn_id: &TurnId, status: TurnStatus, reason: String) {
        let _actions = self.turn_actions.lock().await;
        self.finish_turn_locked(turn_id, status, reason).await;
    }

    async fn finish_turn_locked(&self, turn_id: &TurnId, status: TurnStatus, reason: String) {
        // Held until the slot is free, as in every adapter: `turn_actions`
        // already keeps a start waiting, but a configuration change reads the
        // slot on its own once the snapshot reads `ready`.
        let mut current = self.current_turn.lock().await;
        if current.as_ref() != Some(turn_id) {
            return;
        }
        if self.turn_model.pending() {
            let model = self.model.lock().await.clone();
            let result = if self.closing.load(Ordering::Relaxed) {
                Err("The Claude Code process closed.".into())
            } else {
                self.set_native_model(&model).await
            };
            if let Some(event) = self.turn_model.finish("Claude Code", &model, result) {
                self.emit(Some(turn_id.clone()), event).await;
            }
        }
        {
            let mut background = self.background_turn.lock().await;
            if background.as_ref() == Some(turn_id) {
                *background = None;
            }
        }
        // The turn is over however it ended, so nothing held for it may settle
        // it a second time or reach the next turn.
        self.steering.lock().await.clear();
        self.pending_interactions.lock().await.clear();
        let approvals = std::mem::take(&mut *self.pending_approvals.lock().await);
        for (_, approval_id) in approvals {
            let _ = self
                .desktop
                .notify("approval.dismiss", json!({"approvalId": approval_id}))
                .await;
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
        current.take();
        drop(current);
        self.context_turn_settled(turn_id, &status, &reason).await;
        self.cancel_requested.lock().await.take();
        // What `/goal`'s Stop hook decided in the turn is in the transcript alone.
        self.observe_goal().await;
    }

    async fn finish_active_tools(&self, turn_id: &TurnId, status: ToolCallStatus) {
        self.tool_inputs.lock().await.clear();
        let tools: Vec<_> = self
            .active_tools
            .lock()
            .await
            .drain()
            .map(|(_, value)| value)
            .collect();
        for (tool_call_id, title) in tools {
            self.emit(
                Some(turn_id.clone()),
                SessionEventKind::tool_call(tool_call_id, title, status.clone()),
            )
            .await;
        }
    }

    /// Hold one thinking delta with what came before it. A different turn,
    /// a held span older than the flush delay, or a full buffer is journaled
    /// first, so a long thought still arrives a few chunks a second. The
    /// delivery lock is held across taking what is flushed and journaling
    /// it, as in `emit`: taken first and journaled when the lock next
    /// frees, held thinking could land behind an event from another task.
    async fn buffer_thought(&self, turn_id: TurnId, text: &str) {
        let delivery = self.event_delivery.lock().await;
        let stale = {
            let mut pending = self.pending_thought.lock().await;
            match pending.as_mut() {
                Some(held)
                    if held.turn_id != turn_id || held.started.elapsed() >= THOUGHT_FLUSH_DELAY =>
                {
                    pending.take()
                }
                _ => None,
            }
        };
        if let Some(held) = stale
            && !held.text.is_empty()
        {
            self.emit_recorded_locked(
                Some(held.turn_id),
                SessionEventKind::AgentThoughtChunk { text: held.text },
                &delivery,
            )
            .await;
        }
        let full = {
            let mut pending = self.pending_thought.lock().await;
            match pending.as_mut() {
                Some(held) => {
                    held.text.push_str(text);
                    held.text.len() >= THOUGHT_BUFFER_LIMIT
                }
                None => {
                    *pending = Some(PendingThought {
                        turn_id,
                        text: text.to_owned(),
                        started: Instant::now(),
                    });
                    text.len() >= THOUGHT_BUFFER_LIMIT
                }
            }
        };
        if full {
            self.flush_thought_locked(&delivery).await;
        }
    }

    /// Journal the held thinking text, if any, as one thought chunk.
    async fn flush_thought(&self) {
        let delivery = self.event_delivery.lock().await;
        self.flush_thought_locked(&delivery).await;
    }

    async fn flush_thought_locked(&self, delivery: &MutexGuard<'_, ()>) {
        let held = self.pending_thought.lock().await.take();
        if let Some(held) = held
            && !held.text.is_empty()
        {
            self.emit_recorded_locked(
                Some(held.turn_id),
                SessionEventKind::AgentThoughtChunk { text: held.text },
                delivery,
            )
            .await;
        }
    }

    /// Flush held thinking once it has waited the flush delay. The event
    /// loop's timer calls this while no stream event is arriving.
    async fn flush_thought_if_stale(&self) {
        let delivery = self.event_delivery.lock().await;
        let stale = {
            let mut pending = self.pending_thought.lock().await;
            match pending.as_ref() {
                Some(held) if held.started.elapsed() >= THOUGHT_FLUSH_DELAY => pending.take(),
                _ => None,
            }
        };
        if let Some(held) = stale
            && !held.text.is_empty()
        {
            self.emit_recorded_locked(
                Some(held.turn_id),
                SessionEventKind::AgentThoughtChunk { text: held.text },
                &delivery,
            )
            .await;
        }
    }

    async fn emit(&self, turn_id: Option<TurnId>, kind: SessionEventKind) {
        // Held thinking precedes anything else of its turn in the record:
        // a reply, a tool call, the turn's end. The delivery lock is held
        // from taking what is held until this event is journaled, so an
        // event from another task cannot land between the two.
        let delivery = self.event_delivery.lock().await;
        if !matches!(kind, SessionEventKind::AgentThoughtChunk { .. }) {
            self.flush_thought_locked(&delivery).await;
        }
        self.emit_recorded_locked(turn_id, kind, &delivery).await;
    }

    async fn emit_recorded_locked(
        &self,
        turn_id: Option<TurnId>,
        kind: SessionEventKind,
        _delivery: &MutexGuard<'_, ()>,
    ) {
        if let Some(team) = &self.team {
            team.observe_turn(turn_id.as_ref(), &kind);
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
                let exited = matches!(&kind, SessionEventKind::AgentExited { .. });
                if let Some(servers) = &self.desktop_mcp {
                    if exited {
                        servers.close();
                    } else {
                        servers.cancel();
                    }
                }
                self.desktop_calls.lock().await.clear();
                self.inputs.cancel_all().await
            }
            _ => {}
        }
        self.event_journal
            .emit(&self.snapshot, &self.desktop, turn_id, kind)
            .await;
    }
}

async fn read_stdout(session: ClaudeSession, stdout: tokio::process::ChildStdout) {
    // Controls can complete while the turn holds its slot (for example
    // restoring its model), including when a result is being processed.
    let (send, receive) = tokio::sync::mpsc::channel(128);
    let events = tokio::spawn(read_events(session.clone(), receive));
    let mut lines = BufReader::new(stdout).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let value = serde_json::from_str::<Value>(&line).map_err(|error| error.to_string());
        if let Ok(value) = &value
            && value.get("type").and_then(Value::as_str) == Some("control_response")
        {
            route_control(&session, value).await;
        } else if send.send(value).await.is_err() {
            break;
        }
    }
    let pending = std::mem::take(&mut *session.pending_controls.lock().await);
    for (_, sender) in pending {
        let _ = sender.send(Err("Claude Code process closed its output".to_owned()));
    }
    drop(send);
    let _ = events.await;
}

async fn read_events(
    session: ClaudeSession,
    mut receive: tokio::sync::mpsc::Receiver<Result<Value, String>>,
) {
    // Held thinking is journaled once it has waited the flush delay, even
    // while the stream pauses (the short timer beside the block-end flush).
    let mut flush_timer = tokio::time::interval(Duration::from_millis(25));
    flush_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let value = tokio::select! {
            received = receive.recv() => match received {
                Some(value) => value,
                None => break,
            },
            _ = flush_timer.tick() => {
                session.flush_thought_if_stale().await;
                continue;
            }
        };
        let _actions = session.turn_actions.lock().await;
        if session.closing.load(Ordering::Relaxed) {
            break;
        }
        let value = match value {
            Ok(value) => value,
            Err(error) => {
                session
                    .emit(
                        current_turn(&session).await,
                        SessionEventKind::ProtocolError {
                            message: format!("Claude Code emitted invalid stream JSON: {error}"),
                        },
                    )
                    .await;
                continue;
            }
        };
        if matches!(
            value.get("type").and_then(Value::as_str),
            Some("assistant" | "user" | "stream_event" | "result")
        ) && session.forwarded_subagent(&value).await
        {
            continue;
        }
        match value.get("type").and_then(Value::as_str) {
            Some("control_request") => route_control_request(&session, value).await,
            Some("control_cancel_request") => cancel_control_request(&session, &value).await,
            Some("stream_event") => map_stream_event(&session, &value).await,
            Some("assistant") => map_assistant(&session, &value).await,
            Some("user") => {
                // `--replay-user-messages` returns our own follow-ups with the
                // id they were written with, which is how a steered turn knows
                // the Agent took it.
                note_steer_echo(&session, &value).await;
                map_tool_results(&session, &value).await;
                map_stop_hook_feedback(&session, &value).await;
            }
            Some("result") => map_result(&session, &value).await,
            Some("system") => map_system(&session, &value).await,
            Some("permission_denied") => {}
            _ => {}
        }
    }
    let _actions = session.turn_actions.lock().await;
    crate::side_questions::process_ended(&session, None).await;
    if !session.closing.swap(true, Ordering::Relaxed) {
        if let Some(turn_id) = current_turn(&session).await
            && (session.turn_model.pending()
                || session.event_journal.composer_shell.cancel(Some(&turn_id)))
        {
            session
                .finish_turn_locked(&turn_id, TurnStatus::Failed, "agent_exited".into())
                .await;
        }
        session.close_quota().await;
        session
            .emit(
                current_turn(&session).await,
                SessionEventKind::AgentExited { exit_code: None },
            )
            .await;
    }
    session.steering.lock().await.clear();
}

/// A user message's content: the text alone, or with images, the images
/// first, as the Messages API's content blocks (the order Anthropic
/// recommends), which stream-json input takes as they are.
fn user_content(
    prompt: String,
    images: &[crate::attachments::NativeImage],
    files: &[crate::attachments::NativeFile],
) -> Value {
    if images.is_empty() && files.is_empty() {
        return Value::String(prompt);
    }
    let mut blocks = images
        .iter()
        .map(|image| {
            json!({"type": "image", "source": {
                "type": "base64", "media_type": image.media_type, "data": image.data_base64
            }})
        })
        .collect::<Vec<_>>();
    // A PDF as a `document` block titled by its name, read by 2.1.300 (`file_input`; the title measured reaching the model the same day).
    blocks.extend(files.iter().map(|file| {
        json!({"type": "document", "source": {
            "type": "base64", "media_type": file.media_type, "data": file.data_base64
        }, "title": file.name})
    }));
    if !prompt.trim().is_empty() {
        blocks.push(json!({"type": "text", "text": prompt}));
    }
    Value::Array(blocks)
}

async fn read_stderr(stderr: tokio::process::ChildStderr) {
    let mut lines = BufReader::new(stderr).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        eprintln!("[claude stream-json] {line}");
    }
}

async fn route_control(session: &ClaudeSession, value: &Value) {
    let Some(response) = value.get("response") else {
        return;
    };
    let Some(request_id) = response.get("request_id").and_then(Value::as_str) else {
        return;
    };
    let Some(sender) = session.pending_controls.lock().await.remove(request_id) else {
        return;
    };
    let result = if response.get("subtype").and_then(Value::as_str) == Some("success") {
        Ok(response.get("response").cloned().unwrap_or(Value::Null))
    } else {
        Err(response
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Claude Code control request failed")
            .to_owned())
    };
    let _ = sender.send(result);
}

async fn route_control_request(session: &ClaudeSession, value: Value) {
    let Some(request_id) = value
        .get("request_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return;
    };
    let request = value.get("request").cloned().unwrap_or(Value::Null);
    // Register before spawning: steering must also see callbacks waiting for
    // the previous approval to finish, not only already-visible dialogs.
    session
        .pending_interactions
        .lock()
        .await
        .insert(request_id.clone());
    if request.get("subtype").and_then(Value::as_str) == Some("can_use_tool")
        && request.get("tool_name").and_then(Value::as_str) == Some("AskUserQuestion")
    {
        let input = request.get("input").cloned().unwrap_or(Value::Null);
        let pending = if let (Some((title, fields)), Some(turn)) = (
            crate::user_input::questions(&input, true),
            current_turn(session).await,
        ) {
            session
                .inputs
                .prepare(request_id.clone(), session.id().await, turn, title, fields)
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
            let result = if response.action == synchord_protocol::UserInputAction::Cancel {
                json!({"behavior":"deny","message":"User question cancelled","interrupt":true})
            } else {
                let mut updated = input.clone();
                updated["answers"] = crate::user_input::answer_map(&input, &response, true);
                json!({"behavior":"allow","updatedInput":updated})
            };
            answer_permission(&session, request_id, result).await;
        });
        return;
    }
    // An MCP server's form, or the page it asks the person to visit
    // (2.1.287: URL prompts, such as a sign-in). Before, every one was refused
    // here and Claude Code cancelled it unseen.
    if request.get("subtype").and_then(Value::as_str) == Some("elicitation") {
        answer_elicitation(session, request_id, &request).await;
        return;
    }
    let session = session.clone();
    tokio::spawn(async move {
        if request.get("subtype").and_then(Value::as_str) == Some("can_use_tool") {
            handle_permission(&session, request_id, request).await;
        } else {
            let _ = session
                .write_json(&json!({
                    "type": "control_response",
                    "response": {
                        "subtype": "error",
                        "request_id": request_id,
                        "error": "Synchord does not implement this Claude Code callback"
                    }
                }))
                .await;
            session
                .pending_interactions
                .lock()
                .await
                .remove(&request_id);
        }
    });
}

/// Claude Code's `elicitation` control request, `{mcp_server_name, message,
/// mode, url, elicitation_id, requested_schema}` (2.1.289), asked of the person
/// and answered `{action, content?}`; anything not shown is cancelled, as
/// Claude Code does with a host that cannot answer.
async fn answer_elicitation(session: &ClaudeSession, request_id: String, request: &Value) {
    let asked = crate::user_input::elicitation(&json!({
        "mode": request.get("mode").and_then(Value::as_str).unwrap_or("form"),
        "message": request.get("message"),
        "requestedSchema": request.get("requested_schema"),
        "url": request.get("url"),
    }));
    let server = request
        .get("display_name")
        .or_else(|| request.get("mcp_server_name"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let pending = match (asked, current_turn(session).await) {
        (Some(asked), Some(turn)) => {
            let page = asked.url.clone();
            session
                .inputs
                .prepare(
                    request_id.clone(),
                    session.id().await,
                    turn,
                    asked.title,
                    asked.fields,
                )
                .await
                .map(|pending| pending.asked_by_server(server, page))
        }
        _ => None,
    };
    let page = pending.as_ref().is_some_and(|pending| pending.is_page());
    let session = session.clone();
    tokio::spawn(async move {
        let response = match pending {
            Some(pending) => session.inputs.ask(&session.desktop, pending).await,
            None => crate::user_input::cancelled(),
        };
        let answer = match response.action {
            synchord_protocol::UserInputAction::Accept if page => json!({"action": "accept"}),
            synchord_protocol::UserInputAction::Accept => {
                json!({"action": "accept", "content": response.values})
            }
            synchord_protocol::UserInputAction::Decline => json!({"action": "decline"}),
            synchord_protocol::UserInputAction::Cancel => json!({"action": "cancel"}),
        };
        answer_permission(&session, request_id, answer).await;
    });
}

async fn handle_permission(session: &ClaudeSession, request_id: String, request: Value) {
    let _approval_delivery = session.approval_delivery.lock().await;
    if session.cancelled_controls.lock().await.remove(&request_id) {
        return;
    }
    let tool_name = request
        .get("tool_name")
        .and_then(Value::as_str)
        .unwrap_or("Tool");
    let tool_use_id = request
        .get("tool_use_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    // Its approval is the plan itself, shown and answered in the dialog.
    if tool_name == "ExitPlanMode" {
        plan_approval::approve_plan(session, request_id, &request).await;
        return;
    }
    if request
        .get("requires_user_interaction")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        answer_permission(
            session,
            request_id,
            json!({
                "behavior": "deny",
                "message": "This Claude Code tool requires a dedicated user-interaction surface that Synchord has not mapped yet",
                "interrupt": false,
                "toolUseID": tool_use_id
            }),
        )
        .await;
        return;
    }

    let input = request.get("input").cloned().unwrap_or_else(|| json!({}));
    if desktop_tool(session, tool_name).is_some()
        || (session.team.is_some() && tool_name == crate::team::CLAUDE_TOOL)
    {
        answer_permission(
            session,
            request_id,
            json!({"behavior":"allow","updatedInput":input,"toolUseID":tool_use_id}),
        )
        .await;
        return;
    }
    let title = permission_title(&request, tool_name, &input);
    let preview = crate::claude_edit_preview::read(tool_name, &input).await;
    let detail = claude_approval_detail(&request, tool_name, &input, preview);
    let suggestions = request
        .get("permission_suggestions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let allow_session = !suggestions.is_empty()
        && !request
            .get("suppress_always_allow_rule")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let mut options = vec![ApprovalOption {
        option_id: "allow_once".to_owned(),
        label: "Allow once".to_owned(),
    }];
    if allow_session {
        options.push(ApprovalOption {
            option_id: "allow_session".to_owned(),
            label: "Allow for session".to_owned(),
        });
    }
    options.push(ApprovalOption {
        option_id: "deny".to_owned(),
        label: "Deny".to_owned(),
    });
    let Some(response) =
        ask_desktop(session, &request_id, tool_use_id, title, options, detail).await
    else {
        return;
    };
    let selected = response.option_id.unwrap_or_else(|| "deny".to_owned());
    let response = match selected.as_str() {
        "allow_once" => json!({
            "behavior": "allow",
            "updatedInput": input,
            "toolUseID": tool_use_id
        }),
        "allow_session" if allow_session => json!({
            "behavior": "allow",
            "updatedInput": input,
            "updatedPermissions": suggestions,
            "toolUseID": tool_use_id
        }),
        _ => json!({
            "behavior": "deny",
            "message": "Denied by the user in Synchord",
            "interrupt": false,
            "toolUseID": tool_use_id
        }),
    };
    answer_permission(session, request_id, response).await;
}

/// One approval shown in the desktop, and the person's answer; `None` when
/// the request was cancelled meanwhile, or no turn owns it (then it has been
/// answered with a denial already). An unanswered dialog reads as no option.
async fn ask_desktop(
    session: &ClaudeSession,
    request_id: &str,
    tool_use_id: &str,
    title: String,
    options: Vec<ApprovalOption>,
    detail: Option<ApprovalDetail>,
) -> Option<ApprovalResponse> {
    let approval_id = ApprovalId::new();
    session
        .pending_approvals
        .lock()
        .await
        .insert(request_id.to_owned(), approval_id.clone());
    if session.cancelled_controls.lock().await.remove(request_id) {
        session.pending_approvals.lock().await.remove(request_id);
        return None;
    }
    let Some(turn_id) = current_turn(session).await else {
        session.pending_approvals.lock().await.remove(request_id);
        answer_permission(
            session,
            request_id.to_owned(),
            json!({
                "behavior": "deny",
                "message": "Synchord has no active turn for this tool request",
                "interrupt": false,
                "toolUseID": tool_use_id
            }),
        )
        .await;
        return None;
    };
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
    let response = session
        .desktop
        .call(
            "approval.request",
            serde_json::to_value(ApprovalRequest {
                session_id: session.id().await,
                turn_id,
                approval_id,
                title,
                options,
                detail,
            })
            .expect("Claude Code approval serializes"),
        )
        .await
        .ok()
        .and_then(|value| serde_json::from_value::<ApprovalResponse>(value).ok())
        .unwrap_or(ApprovalResponse {
            option_id: None,
            feedback: None,
        });
    session.pending_approvals.lock().await.remove(request_id);
    Some(response)
}

async fn cancel_control_request(session: &ClaudeSession, value: &Value) {
    let Some(request_id) = value.get("request_id").and_then(Value::as_str) else {
        return;
    };
    session.pending_interactions.lock().await.remove(request_id);
    session.inputs.cancel(request_id).await;
    let Some(approval_id) = session.pending_approvals.lock().await.remove(request_id) else {
        let mut cancelled = session.cancelled_controls.lock().await;
        if cancelled.len() >= 64 {
            cancelled.clear();
        }
        cancelled.insert(request_id.to_owned());
        return;
    };
    if let Err(error) = session
        .desktop
        .notify(
            "approval.dismiss",
            serde_json::to_value(ApprovalDismissNotification { approval_id })
                .expect("approval dismiss notification serializes"),
        )
        .await
    {
        eprintln!("failed to dismiss cancelled Claude Code approval: {error}");
    }
}

async fn answer_permission(session: &ClaudeSession, request_id: String, response: Value) {
    let _actions = session.turn_actions.lock().await;
    if !session
        .pending_interactions
        .lock()
        .await
        .remove(&request_id)
    {
        // A cancelled callback or completed turn no longer owns a response.
        return;
    }
    if let Err(error) = session
        .write_json(&json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request_id,
                "response": response
            }
        }))
        .await
    {
        eprintln!("failed to answer Claude Code permission request: {error}");
    }
}

/// What a `can_use_tool` request is actually asking for.
///
/// The control request carries the tool's whole input, and until now all of it
/// was reduced to one title line. A user deciding on `Bash` needs the command,
/// and on `Edit`/`Write` the path -- neither survives a title that another
/// field may have replaced. Claude Code proposes an edit without a patch: the
/// change is shown as its `preview` works it out from the file as it stands
/// (`claude_edit_preview`), and where that cannot be done exactly the file is
/// named and no diff is claimed.
fn claude_approval_detail(
    request: &Value,
    tool_name: &str,
    input: &Value,
    preview: Option<crate::claude_edit_preview::EditPreview>,
) -> Option<ApprovalDetail> {
    let previewed = preview.map(|preview| ToolDetail::FileChanges {
        changes: vec![ToolFileChange {
            path: tool_text::truncate_line(&preview.path, CLAUDE_PATH_LIMIT),
            change: preview.change,
            move_path: None,
            diff: Some(preview.diff),
        }],
    });
    let string = |key: &str| {
        input
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    let tool = previewed.or_else(|| match tool_name {
        "Bash" | "BashOutput" | "KillShell" => {
            string("command").map(|command| ToolDetail::Command {
                command: tool_text::truncate_line(command, tool_text::TEXT_LIMIT),
                description: tool_text::description(string("description")),
                cwd: string("cwd").map(|cwd| tool_text::truncate_line(cwd, CLAUDE_PATH_LIMIT)),
                output: None,
                exit_code: None,
                duration_ms: None,
                git_operation: None,
            })
        }
        "Edit" | "NotebookEdit" => string("file_path")
            .or_else(|| string("path"))
            .or_else(|| string("notebook_path"))
            .map(|path| ToolDetail::FileChanges {
                changes: vec![ToolFileChange {
                    path: tool_text::truncate_line(path, CLAUDE_PATH_LIMIT),
                    change: FileChangeKind::Modified,
                    move_path: None,
                    diff: None,
                }],
            }),
        other => match other
            .strip_prefix("mcp__")
            .and_then(|rest| rest.split_once("__"))
        {
            Some((server, tool)) => Some(ToolDetail::Mcp {
                server: server.to_owned(),
                tool: tool.to_owned(),
                arguments: tool_text::json_described(input, tool_text::TEXT_LIMIT),
                result: None,
                error: None,
                images: None,
            }),
            None => tool_text::json_described(input, tool_text::TEXT_LIMIT).map(|input| {
                ToolDetail::Text {
                    input: Some(input),
                    output: None,
                    images: None,
                }
            }),
        },
    });
    let title = permission_title(request, tool_name, input);
    let reason = request
        .get("decision_reason")
        .or_else(|| request.get("description"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|reason| !reason.is_empty() && *reason != title)
        .map(|reason| sanitize_label(&tool_text::truncate_line(reason, tool_text::TEXT_LIMIT)));
    ApprovalDetail {
        tool,
        reason,
        ..ApprovalDetail::default()
    }
    .into_option()
}

/// One path in an approval, bounded before it is recorded.
const CLAUDE_PATH_LIMIT: usize = 512;

/// The verb a file approval names, from the tool the CLI names. Multi-file
/// and notebook edits are still edits to the user deciding on them, matching
/// the ACP titles that read `Edit` or `Write`.
fn file_approval_verb(tool_name: &str) -> Option<&'static str> {
    match tool_name {
        "Write" => Some("Write"),
        "Edit" | "MultiEdit" | "NotebookEdit" => Some("Edit"),
        _ => None,
    }
}

/// The file name a file approval keeps: the input path's last component when
/// the tool names one, so a prose title never replaces the file being changed.
fn file_approval_name(input: &Value) -> Option<&str> {
    let path = input
        .get("file_path")
        .or_else(|| input.get("path"))
        .or_else(|| input.get("notebook_path"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty())?;
    let base = path
        .rsplit(['/', '\\'])
        .next()
        .map(str::trim)
        .filter(|base| !base.is_empty())?;
    Some(base)
}

fn permission_title(request: &Value, tool_name: &str, input: &Value) -> String {
    let native = request
        .get("title")
        .or_else(|| request.get("description"))
        .or_else(|| request.get("decision_reason"))
        .and_then(Value::as_str);
    // Native file approvals arrive titled with the bare file name, while the
    // same approval over ACP names the action too. Prefix the verb the tool
    // implies and keep the file name; unknown tools keep today's title.
    if let Some(verb) = file_approval_verb(tool_name)
        && let Some(file) = file_approval_name(input)
            .or_else(|| native.map(str::trim).filter(|name| !name.is_empty()))
    {
        if file == verb || file.starts_with(&format!("{verb} ")) {
            return sanitize_label(file);
        }
        return sanitize_label(&format!("{verb} {file}"));
    }
    let fallback = match tool_name {
        "Bash" => input.get("command").and_then(Value::as_str).map_or_else(
            || "Run command".to_owned(),
            |command| format!("Run: {command}"),
        ),
        "Read" | "Edit" | "Write" => input
            .get("file_path")
            .or_else(|| input.get("path"))
            .and_then(Value::as_str)
            .map_or_else(
                || tool_name.to_owned(),
                |path| format!("{tool_name}: {path}"),
            ),
        _ => request
            .get("display_name")
            .and_then(Value::as_str)
            .unwrap_or(tool_name)
            .to_owned(),
    };
    sanitize_label(native.unwrap_or(&fallback))
}

fn sanitize_label(value: &str) -> String {
    let mut output = value
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .take(512)
        .collect::<String>();
    if output.trim().is_empty() {
        output = "Tool permission".to_owned();
    }
    output
}

async fn map_assistant(session: &ClaudeSession, value: &Value) {
    let Some(content) = value.pointer("/message/content").and_then(Value::as_array) else {
        return;
    };
    let turn_id = current_turn(session).await;
    // A local command's own output ("Goal set: ..." before `/goal`'s first
    // step) is a synthetic message with no stream: it was lost whenever a
    // model reply followed, because only a textless turn fell back on the
    // result. Model errors are synthetic too, but carry no command source.
    if value.get("local_command_source").is_some() && turn_id.is_some() {
        let text = content
            .iter()
            .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n");
        if !text.is_empty() {
            let text = if session.saw_text.swap(true, Ordering::Relaxed) {
                format!("\n\n{text}")
            } else {
                text
            };
            session.message_break.store(true, Ordering::Relaxed);
            session
                .emit(
                    turn_id.clone(),
                    SessionEventKind::AgentMessageChunk {
                        text: bounded_error_text(&text),
                    },
                )
                .await;
        }
        // "Goal set: …" is written with the goal itself, before its first
        // step: the strip has the goal while that turn pursues it.
        session.observe_goal().await;
        return;
    }
    for block in content {
        if block.get("type").and_then(Value::as_str) != Some("tool_use") {
            continue;
        }
        let Some(native_id) = block.get("id").and_then(Value::as_str) else {
            continue;
        };
        let name = block.get("name").and_then(Value::as_str).unwrap_or("Tool");
        let input = block.get("input").unwrap_or(&Value::Null);
        let title = tool_title(name, input);
        let tool_call_id = ToolCallId::new();
        let mut active_tools = session.active_tools.lock().await;
        if active_tools.contains_key(native_id) {
            continue;
        }
        active_tools.insert(native_id.to_owned(), (tool_call_id.clone(), title.clone()));
        drop(active_tools);
        session
            .tool_inputs
            .lock()
            .await
            .insert(native_id.to_owned(), (name.to_owned(), input.clone()));
        if matches!(name, "Agent" | "Task") {
            session
                .subagent_started(native_id, &tool_call_id, input)
                .await;
        }
        if let Some(tool) = desktop_tool(session, name) {
            session
                .desktop_calls
                .lock()
                .await
                .insert(tool_call_id.clone(), (tool, block["input"].clone()));
        }
        session
            .emit(
                turn_id.clone(),
                SessionEventKind::ToolCall {
                    tool_call_id,
                    title,
                    status: ToolCallStatus::InProgress,
                    kind: Some(claude_tool_kind(name)),
                    detail: claude_tool_start(name, input),
                },
            )
            .await;
    }
}

async fn map_tool_results(session: &ClaudeSession, value: &Value) {
    let Some(content) = value.pointer("/message/content").and_then(Value::as_array) else {
        return;
    };
    let turn_id = current_turn(session).await;
    for block in content {
        if block.get("type").and_then(Value::as_str) != Some("tool_result") {
            continue;
        }
        let Some(native_id) = block.get("tool_use_id").and_then(Value::as_str) else {
            continue;
        };
        let Some((tool_call_id, title)) = session.active_tools.lock().await.remove(native_id)
        else {
            continue;
        };
        let status = if block
            .get("is_error")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            ToolCallStatus::Failed
        } else {
            ToolCallStatus::Completed
        };
        let call = session.tool_inputs.lock().await.remove(native_id);
        session
            .subagent_result(native_id, value.get("tool_use_result"), block)
            .await;
        // The task list after one of the model's task tools, if it changed.
        let plan = match &call {
            Some((name, input)) if status == ToolCallStatus::Completed => {
                let mut tasks = session.tasks.lock().await;
                tasks
                    .apply(name, input, value.get("tool_use_result"))
                    .then(|| tasks.plan())
            }
            _ => None,
        };
        let mut event = match call {
            Some((name, input)) => SessionEventKind::ToolCall {
                tool_call_id: tool_call_id.clone(),
                title,
                status,
                kind: Some(claude_tool_kind(&name)),
                detail: claude_tool_finish(&name, &input, block, value.get("tool_use_result")),
            },
            None => SessionEventKind::tool_call(tool_call_id.clone(), title, status),
        };
        session.retain_tool_output(&mut event, value.get("tool_use_result"));
        if let Some((tool, input)) = session.desktop_calls.lock().await.remove(&tool_call_id) {
            crate::desktop_mcp::attach_result(
                &mut event,
                tool,
                &input,
                &block["content"],
                &session.event_journal.tool_images(),
            );
        }
        session.emit(turn_id.clone(), event).await;
        if let Some(entries) = plan {
            session
                .emit(
                    turn_id.clone(),
                    SessionEventKind::PlanUpdated {
                        entries,
                        explanation: None,
                    },
                )
                .await;
        }
    }
}

/// The desktop tool a Claude Code tool name is, when this conversation was
/// given it: only that exact MCP tool, never a same-named one of the user's.
fn desktop_tool(session: &ClaudeSession, name: &str) -> Option<crate::desktop_tools::DesktopTool> {
    let servers = session.desktop_mcp.as_ref()?;
    crate::desktop_tools::DesktopTool::of_call(name)
        .filter(|tool| tool.claude_name() == name && servers.serves(*tool))
}

fn tool_title(name: &str, input: &Value) -> String {
    if let Some(tool) = crate::desktop_tools::DesktopTool::of_call(name) {
        return sanitize_label(&tool.call_title(input));
    }
    let detail = match name {
        "Bash" => input.get("command").and_then(Value::as_str),
        "Read" | "Edit" | "Write" => input
            .get("file_path")
            .or_else(|| input.get("path"))
            .and_then(Value::as_str),
        "Glob" => input.get("pattern").and_then(Value::as_str),
        "Grep" => input.get("pattern").and_then(Value::as_str),
        _ => None,
    };
    sanitize_label(&detail.map_or_else(|| name.to_owned(), |detail| format!("{name}: {detail}")))
}

/// What kind of work a Claude Code tool does. 2.1.280 sessions search with
/// Bash; Grep and Glob remain for older builds and other settings.
fn claude_tool_kind(name: &str) -> ToolKind {
    match name {
        "Bash" | "BashOutput" | "KillShell" | "PowerShell" => ToolKind::Execute,
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => ToolKind::Edit,
        "Read" | "NotebookRead" | "LS" => ToolKind::Read,
        "Glob" | "Grep" | "WebSearch" | "ToolSearch" => ToolKind::Search,
        "WebFetch" => ToolKind::Fetch,
        "Task" | "Agent" => ToolKind::Agent,
        name if name.starts_with("mcp__") => ToolKind::Mcp,
        _ => ToolKind::Other,
    }
}

fn claude_mcp_name(name: &str) -> Option<(&str, &str)> {
    name.strip_prefix("mcp__")
        .and_then(|rest| rest.split_once("__"))
}

/// What a tool was asked to do as its call begins: the command a shell runs,
/// the task an agent was given, an MCP tool's arguments.
fn claude_tool_start(name: &str, input: &Value) -> Option<ToolDetail> {
    let string = |key: &str| {
        input
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    match name {
        "Bash" | "PowerShell" => string("command").map(|command| ToolDetail::Command {
            command: tool_text::truncate_line(command, tool_text::TEXT_LIMIT),
            description: tool_text::description(string("description")),
            cwd: None,
            output: None,
            exit_code: None,
            duration_ms: None,
            git_operation: None,
        }),
        "Task" | "Agent" => string("prompt")
            .or_else(|| string("description"))
            .map(|prompt| ToolDetail::Text {
                input: Some(tool_text::head(prompt, tool_text::TEXT_LIMIT)),
                output: None,
                images: None,
            }),
        _ => claude_mcp_name(name).map(|(server, tool)| ToolDetail::Mcp {
            server: server.to_owned(),
            tool: tool.to_owned(),
            arguments: tool_text::json_described(input, tool_text::TEXT_LIMIT),
            result: None,
            error: None,
            images: None,
        }),
    }
}

/// The text of a `tool_result`: a string, or the text blocks of a list.
fn tool_result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// A `structuredPatch` as unified diff hunks.
fn claude_patch(hunks: &Value) -> Option<String> {
    let mut diff = String::new();
    for hunk in hunks.as_array()? {
        let number = |key: &str| hunk.get(key).and_then(Value::as_u64).unwrap_or(0);
        diff.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            number("oldStart"),
            number("oldLines"),
            number("newStart"),
            number("newLines")
        ));
        for line in hunk
            .get("lines")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            diff.push_str(line);
            diff.push('\n');
        }
    }
    (!diff.is_empty()).then_some(diff)
}

/// What a finished tool reports, from its `tool_result` and the structured
/// `tool_use_result` beside it (Claude Code 2.1.280): a shell's output and
/// failing exit code, the file a write or edit changed with its patch, an
/// agent's answer, an MCP tool's result. A failure otherwise shows its text.
fn claude_tool_finish(
    name: &str,
    input: &Value,
    block: &Value,
    reported: Option<&Value>,
) -> Option<ToolDetail> {
    let failed = block
        .get("is_error")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let content = tool_result_text(block.get("content").unwrap_or(&Value::Null));
    let string = |value: Option<&Value>, key: &str| {
        value
            .and_then(|value| value.get(key))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let bounded_output = |text: &str| {
        (!text.trim().is_empty())
            .then(|| tool_text::head_and_tail(text, tool_text::COMMAND_OUTPUT_LIMIT))
    };
    match name {
        "Bash" | "PowerShell" => {
            let command = string(Some(input), "command").unwrap_or_default();
            // A failing command is reported as "Exit code N" and its output;
            // a successful one carries no code, so none is claimed.
            let (output, exit_code) = if failed {
                match content.strip_prefix("Exit code ") {
                    Some(rest) => {
                        let (code, output) = rest.split_once('\n').unwrap_or((rest, ""));
                        match code.trim().parse::<i32>() {
                            Ok(code) => (output.to_owned(), Some(code)),
                            Err(_) => (content.clone(), None),
                        }
                    }
                    None => (content.clone(), None),
                }
            } else if let Some(stdout) = string(reported, "stdout") {
                let stderr = string(reported, "stderr").unwrap_or_default();
                if stderr.trim().is_empty() {
                    (stdout, None)
                } else {
                    (format!("{stdout}\n{stderr}"), None)
                }
            } else {
                (content.clone(), None)
            };
            Some(ToolDetail::Command {
                command: tool_text::truncate_line(&command, tool_text::TEXT_LIMIT),
                description: tool_text::description(string(Some(input), "description").as_deref()),
                cwd: None,
                output: bounded_output(&output),
                exit_code,
                duration_ms: None,
                git_operation: git_operations::read(reported),
            })
        }
        "Write" | "Edit" | "MultiEdit" if !failed && reported.is_some_and(Value::is_object) => {
            let path = string(reported, "filePath").or_else(|| string(Some(input), "file_path"))?;
            let created = string(reported, "type").as_deref() == Some("create");
            let diff = if created {
                string(reported, "content").map(|content| {
                    crate::file_diffs::from_text(&path, &FileChangeKind::Added, "", &content)
                })
            } else {
                reported
                    .and_then(|value| claude_patch(value.get("structuredPatch")?))
                    .map(|diff| tool_text::head(&diff, tool_text::FILE_DIFF_LIMIT))
            };
            Some(ToolDetail::FileChanges {
                changes: vec![ToolFileChange {
                    path: tool_text::truncate_line(&path, CLAUDE_PATH_LIMIT),
                    change: if created {
                        FileChangeKind::Added
                    } else {
                        FileChangeKind::Modified
                    },
                    move_path: None,
                    diff,
                }],
            })
        }
        "Task" | "Agent" => {
            // 2.1.280 launches agents in the background: the result is launch
            // metadata the model is told never to quote, and the answer comes
            // later with the task's notification.
            let launched = reported.is_some_and(|value| {
                value.get("isAsync").and_then(Value::as_bool) == Some(true)
                    || value.get("status").and_then(Value::as_str) == Some("async_launched")
            });
            Some(ToolDetail::Text {
                input: string(Some(input), "prompt")
                    .or_else(|| string(Some(input), "description"))
                    .map(|prompt| tool_text::head(&prompt, tool_text::TEXT_LIMIT)),
                output: (!launched).then(|| bounded_output(&content)).flatten(),
                images: None,
            })
        }
        _ => match claude_mcp_name(name) {
            Some((server, tool)) => Some(ToolDetail::Mcp {
                server: server.to_owned(),
                tool: tool.to_owned(),
                arguments: tool_text::json_described(input, tool_text::TEXT_LIMIT),
                result: (!failed).then(|| bounded_output(&content)).flatten(),
                error: failed.then(|| bounded_error_text(&content)),
                images: None,
            }),
            None => (failed && !content.trim().is_empty()).then(|| ToolDetail::Text {
                input: None,
                output: Some(tool_text::head(&content, tool_text::TEXT_LIMIT)),
                images: None,
            }),
        },
    }
}

async fn map_stream_event(session: &ClaudeSession, value: &Value) {
    if current_turn(session).await.is_none() {
        return;
    }
    let event = value.get("event").unwrap_or(&Value::Null);
    // A block's end journals the thinking held for it as one chunk.
    if matches!(
        event.get("type").and_then(Value::as_str),
        Some("content_block_stop" | "message_stop")
    ) {
        session.flush_thought().await;
        return;
    }
    if event.get("type").and_then(Value::as_str) == Some("message_start")
        && session.saw_text.load(Ordering::Relaxed)
    {
        session.message_break.store(true, Ordering::Relaxed);
    }
    let delta = event.get("delta").unwrap_or(&Value::Null);
    match delta.get("type").and_then(Value::as_str) {
        Some("text_delta") => {
            if let Some(text) = delta.get("text").and_then(Value::as_str) {
                session.saw_text.store(true, Ordering::Relaxed);
                let text = if session.message_break.swap(false, Ordering::Relaxed) {
                    format!("\n\n{text}")
                } else {
                    text.to_owned()
                };
                // An empty delta is no text (a pending paragraph break above
                // still makes it one). A recorded empty chunk could never be
                // named by a feedback range.
                if !text.is_empty() {
                    session
                        .emit(
                            current_turn(session).await,
                            SessionEventKind::AgentMessageChunk { text },
                        )
                        .await;
                }
            }
        }
        // Reply chunks keep their own events (their seqs are how feedback
        // names a passage); thinking chunks are held and merged instead.
        Some("thinking_delta") => {
            if let Some(text) = delta
                .get("thinking")
                .or_else(|| delta.get("text"))
                .and_then(Value::as_str)
                && let Some(turn_id) = current_turn(session).await
            {
                session.buffer_thought(turn_id, text).await;
            }
        }
        _ => {}
    }
}

/// What a Stop hook told Claude when it kept the turn going -- for `/goal`,
/// each verdict of the evaluator, which the TUI shows too. Claude feeds it back
/// as a synthetic user message; it is the hook's word, not the user's, so it
/// is quoted in the reply where Claude received it (a command output would
/// mark the whole turn as Synchord's).
async fn map_stop_hook_feedback(session: &ClaudeSession, value: &Value) {
    if value.get("isSynthetic").and_then(Value::as_bool) != Some(true) {
        return;
    }
    let Some(turn_id) = current_turn(session).await else {
        return;
    };
    let Some(text) = value
        .pointer("/message/content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .find_map(|text| text.strip_prefix("Stop hook feedback:"))
    else {
        return;
    };
    // "[<hook>]: <reason>"; for `/goal` the hook is the whole condition,
    // repeated every step, so only the reason is kept.
    let body = text.trim();
    let reason = body
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("]: "))
        .map_or(body, |(_, reason)| reason);
    let quoted = bounded_error_text(reason)
        .lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let lead = if session.saw_text.swap(true, Ordering::Relaxed) {
        "\n\n"
    } else {
        ""
    };
    session.message_break.store(true, Ordering::Relaxed);
    session
        .emit(
            Some(turn_id),
            SessionEventKind::AgentMessageChunk {
                text: format!("{lead}> **Stop hook feedback**\n{quoted}"),
            },
        )
        .await;
    // Each verdict is a goal_status line too: the strip's reason follows it
    // while the goal is pursued, not only once the turn ends.
    session.observe_goal().await;
}

/// A replayed follow-up: the Agent has taken it into the conversation.
async fn note_steer_echo(session: &ClaudeSession, value: &Value) {
    let Some(id) = value.get("uuid").and_then(Value::as_str) else {
        return;
    };
    let mut steering = session.steering.lock().await;
    if steering.echoes.iter().any(|echo| echo == id) {
        steering.echoes.retain(|echo| echo != id);
    }
}

async fn map_task_frame(session: &ClaudeSession, value: &Value) -> bool {
    use synchord_protocol::{BackgroundTaskReference, SessionTask, SessionTaskUsage};
    let subtype = value.get("subtype").and_then(Value::as_str).unwrap_or("");
    if !matches!(
        subtype,
        "task_started"
            | "task_progress"
            | "task_updated"
            | "task_notification"
            | "background_tasks_changed"
    ) {
        return false;
    }
    if value
        .get("session_id")
        .and_then(Value::as_str)
        .is_some_and(|id| id != session.native_session_id.as_ref())
    {
        return true;
    }
    session.subagent_task(value).await;
    let mut tasks = session
        .snapshot
        .lock()
        .await
        .tasks
        .clone()
        .unwrap_or_default();
    if subtype == "background_tasks_changed" {
        let Some(entries) = value.get("tasks").and_then(Value::as_array) else {
            return true;
        };
        let mut references = Vec::new();
        for entry in entries {
            let (Some(id), Some(description)) = (
                entry.get("task_id").and_then(Value::as_str),
                entry.get("description").and_then(Value::as_str),
            ) else {
                return true;
            };
            if id.is_empty()
                || id.len() > 512
                || references
                    .iter()
                    .any(|item: &BackgroundTaskReference| item.id == id)
            {
                return true;
            }
            references.push(BackgroundTaskReference {
                id: id.to_owned(),
                description: sanitize_label(description),
                ambient: entry
                    .get("ambient")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            });
        }
        // The level signal owns activity. Never infer success for a removed id,
        // or rebuild this set from start/completion bookends (their order varies).
        tasks.live_background = references;
        for task in &tasks.live_background {
            session.native_task_ids.lock().await.insert(task.id.clone());
        }
    } else {
        let Some(id) = value
            .get("task_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 512)
        else {
            return true;
        };
        session.native_task_ids.lock().await.insert(id.to_owned());
        let index = if let Some(index) = tasks.items.iter().position(|task| task.id == id) {
            index
        } else {
            tasks.items.push(SessionTask {
                model: None,
                reasoning_effort: None,
                id: id.to_owned(),
                description: String::new(),
                kind: None,
                workflow_name: None,
                tool_call_id: None,
                origin_turn_id: None,
                status: None,
                backgrounded: None,
                ambient: false,
                summary: None,
                report: None,
                output_file: None,
                cwd: None,
                exit_code: None,
                duration_ms: None,
                usage: None,
                error: None,
                accepts_messages: false,
                retryable: false,
                resumable: false,
                pausable: false,
                closable: false,
            });
            tasks.items.len() - 1
        };
        let task = &mut tasks.items[index];
        let fields = if subtype == "task_updated" {
            value.get("patch").unwrap_or(&Value::Null)
        } else {
            value
        };
        if let Some(description) = fields.get("description").and_then(Value::as_str) {
            task.description = sanitize_label(description);
        }
        if let Some(kind) = fields.get("task_type").and_then(Value::as_str) {
            task.kind = Some(kind.chars().take(64).collect());
        }
        if let Some(name) = fields.get("workflow_name").and_then(Value::as_str) {
            task.workflow_name = Some(sanitize_label(name));
        }
        if let Some(status) = fields.get("status").and_then(Value::as_str) {
            task.status = Some(status.chars().take(128).collect());
        }
        if let Some(backgrounded) = fields.get("is_backgrounded").and_then(Value::as_bool) {
            task.backgrounded = Some(backgrounded);
        }
        if let Some(ambient) = fields.get("ambient").and_then(Value::as_bool) {
            task.ambient = ambient;
        }
        if let Some(summary) = fields.get("summary").and_then(Value::as_str) {
            task.summary = Some(bounded_error_text(summary));
        }
        if subtype == "task_notification" {
            // The notification's own summary, not one an earlier progress
            // frame left on the task.
            *session.pending_notification.lock().await = Some(
                fields
                    .get("summary")
                    .and_then(Value::as_str)
                    .map(bounded_error_text),
            );
        }
        if let Some(error) = fields.get("error").and_then(Value::as_str) {
            task.error = Some(bounded_error_text(error));
        }
        if let Some(path) = fields.get("output_file").and_then(Value::as_str) {
            task.output_file = AgentPath::new(path).ok();
        }
        if let Some(usage) = fields.get("usage")
            && let (Some(tokens), Some(tool_calls), Some(duration_ms)) = (
                usage.get("total_tokens").and_then(Value::as_u64),
                usage.get("tool_uses").and_then(Value::as_u64),
                usage.get("duration_ms").and_then(Value::as_u64),
            )
        {
            task.usage = Some(SessionTaskUsage {
                tokens,
                tool_calls,
                duration_ms,
            });
        }
        if subtype == "task_started" {
            if task.origin_turn_id.is_none() {
                task.origin_turn_id = current_turn(session).await;
            }
            if let Some(native) = value.get("tool_use_id").and_then(Value::as_str)
                && let Some((tool, _)) = session.active_tools.lock().await.get(native)
            {
                task.tool_call_id = Some(tool.clone());
            }
        }
        // Keep bounded recent history without discarding any live background task.
        while tasks.items.len() > 128 {
            let remove = tasks.items.iter().position(|item| {
                matches!(
                    item.status.as_deref(),
                    Some("completed" | "failed" | "stopped" | "killed")
                ) && !tasks.live_background.iter().any(|live| live.id == item.id)
            });
            if let Some(index) = remove {
                tasks.items.remove(index);
            } else {
                break;
            }
        }
    }
    session
        .emit(None, SessionEventKind::TasksChanged { tasks })
        .await;
    true
}

/// Idle has no turn identity. Consume older trailers first, then require the
/// echoes of every accepted input and a result from the steered sequence.
async fn map_system(session: &ClaudeSession, value: &Value) {
    // Claude Code took this turn to the fallback model: said where it happened.
    if let Some(notice) = fallback::switched(value) {
        if value
            .get("session_id")
            .and_then(Value::as_str)
            .is_none_or(|id| id == session.native_session_id.as_ref())
        {
            session.emit(current_turn(session).await, notice).await;
        }
        return;
    }
    if value.get("subtype").and_then(Value::as_str) == Some("compact_boundary") {
        session.observe_compaction(value).await;
        return;
    }
    if map_task_frame(session, value).await {
        return;
    }
    // At start, and whenever the mode changes -- an approved plan sets one.
    if matches!(
        value.get("subtype").and_then(Value::as_str),
        Some("init" | "status")
    ) && let Some(mode) = value.get("permissionMode").and_then(Value::as_str)
    {
        session.observe_permission_mode(mode).await;
    }
    if value.get("subtype").and_then(Value::as_str) == Some("init") {
        return;
    }
    if value.get("subtype").and_then(Value::as_str) == Some("session_state_changed") {
        match value.get("state").and_then(Value::as_str) {
            Some("running") if current_turn(session).await.is_none() => {
                session.background_reply.store(true, Ordering::Relaxed);
                session.begin_background_turn().await;
            }
            Some("idle") => session.background_reply.store(false, Ordering::Relaxed),
            _ => {}
        }
    }
    if value.get("subtype").and_then(Value::as_str) != Some("session_state_changed")
        || value.get("state").and_then(Value::as_str) != Some("idle")
    {
        return;
    }
    // A background turn whose generation ended without a result of its own
    // ends here: idle is the Agent's last word about it.
    let background = session.background_turn.lock().await.clone();
    if let Some(turn_id) = background
        && current_turn(session).await.as_ref() == Some(&turn_id)
    {
        let cancelled = session.cancel_requested.lock().await.as_ref() == Some(&turn_id);
        let (status, reason) = if cancelled {
            (TurnStatus::Cancelled, "interrupted")
        } else {
            (TurnStatus::Completed, "idle")
        };
        session
            .finish_turn_locked(&turn_id, status, reason.to_owned())
            .await;
        return;
    }
    let held = {
        let mut steering = session.steering.lock().await;
        if steering.owed_idles > 0 {
            steering.owed_idles -= 1;
            return;
        }
        if !steering.echoes.is_empty() {
            return;
        }
        match (steering.turn.clone(), steering.held.take()) {
            (Some(turn), Some(held)) => Some((turn, held)),
            _ => None,
        }
    };
    if let Some((turn_id, held)) = held
        && current_turn(session).await.as_ref() == Some(&turn_id)
    {
        settle_result(session, &turn_id, &held).await;
    }
}

async fn map_result(session: &ClaudeSession, value: &Value) {
    session.refresh_quota().await;
    if value.pointer("/origin/kind").and_then(Value::as_str) == Some("task-notification") {
        let mut tasks = session
            .snapshot
            .lock()
            .await
            .tasks
            .clone()
            .unwrap_or_default();
        tasks.last_message = value
            .get("result")
            .and_then(Value::as_str)
            .map(bounded_error_text);
        session
            .emit(None, SessionEventKind::TasksChanged { tasks })
            .await;
        {
            let mut steering = session.steering.lock().await;
            steering.owed_idles = steering.owed_idles.saturating_add(1);
        }
        // It ends the turn Claude began for it, never a turn the user started:
        // a notification answered during a user turn leaves that turn alone.
        let background = session.background_turn.lock().await.clone();
        if let Some(turn_id) = background
            && current_turn(session).await.as_ref() == Some(&turn_id)
        {
            settle_result(session, &turn_id, value).await;
        }
        return;
    }
    let Some(turn_id) = current_turn(session).await else {
        return;
    };
    let cancelled = session.cancel_requested.lock().await.as_ref() == Some(&turn_id);
    {
        let mut steering = session.steering.lock().await;
        if !cancelled && steering.turn.as_ref() == Some(&turn_id) {
            // Silence is not completion: the next generation, a slow tool or a
            // human approval can take arbitrarily longer than five seconds.
            steering.held = Some(value.clone());
            return;
        }
        steering.owed_idles = steering.owed_idles.saturating_add(1);
    }
    settle_result(session, &turn_id, value).await;
}

async fn settle_result(session: &ClaudeSession, turn_id: &TurnId, value: &Value) {
    let turn_id = turn_id.clone();
    // Claude's turn result carries the model's context window alongside the
    // token counts, so the reading follows the turn with nothing polled. The
    // detailed categories follow in one control query after completion.
    if let Some(usage) = context_usage_from(value) {
        session.emit(Some(turn_id.clone()), usage).await;
    }
    let cancelled = session.cancel_requested.lock().await.as_ref() == Some(&turn_id);
    let failed = value
        .get("is_error")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || value
            .get("subtype")
            .and_then(Value::as_str)
            .is_some_and(|kind| kind != "success");
    if !session.saw_text.load(Ordering::Relaxed)
        && let Some(text) = value.get("result").and_then(Value::as_str)
        && !text.is_empty()
    {
        let text = bounded_error_text(text);
        session
            .emit(
                Some(turn_id.clone()),
                if failed {
                    SessionEventKind::ProtocolError { message: text }
                } else {
                    SessionEventKind::AgentMessageChunk { text }
                },
            )
            .await;
    }
    let (status, reason) = if cancelled {
        (TurnStatus::Cancelled, "interrupted".to_owned())
    } else if failed {
        (TurnStatus::Failed, failure_reason(value))
    } else {
        (
            TurnStatus::Completed,
            value
                .get("stop_reason")
                .and_then(Value::as_str)
                .unwrap_or("completed")
                .to_owned(),
        )
    };
    let needs_fetch = status == TurnStatus::Completed;
    session.finish_turn_locked(&turn_id, status, reason).await;
    // After the turn, so the reading includes it and a cancelled or failed
    // turn is never left waiting on a number nobody asked for. Spawned: this
    // runs on the stdout pump, and awaiting a control round-trip here would
    // hold the loop that routes its own reply.
    if needs_fetch {
        let session = session.clone();
        tokio::spawn(async move {
            let Ok(reply) = session
                .call_control(json!({"subtype": "get_context_usage"}))
                .await
            else {
                return;
            };
            session.observe_context(&reply).await;
            if let Some(usage) = context_usage_from(&reply) {
                session.emit(Some(turn_id), usage).await;
            }
        });
    }
}

/// Why a turn failed: Claude Code's error kind, or -- when it ends with
/// `success` and `is_error`, as on a usage limit -- the words it ended with,
/// which are the reason. The turn of 2026-11-12 stopped on "You've
/// hit your 5-hour limit · resets 5:20am (Asia/Tokyo)" and its card said
/// "success".
fn failure_reason(value: &Value) -> String {
    match value.get("subtype").and_then(Value::as_str) {
        Some(kind) if kind != "success" => kind.to_owned(),
        _ => value
            .get("result")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(bounded_error_text)
            .unwrap_or_else(|| "error".to_owned()),
    }
}

fn bounded_error_text(value: &str) -> String {
    const MAX_ERROR_BYTES: usize = 4 * 1024;
    if value.len() <= MAX_ERROR_BYTES {
        return value.to_owned();
    }
    let mut end = MAX_ERROR_BYTES;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &value[..end])
}

/// A cut Claude's transcript cannot place: the notification Claude answered
/// and its reply sit between this turn and the next user turn, with nothing to
/// tell a cut where one ends. Forking from the reply keeps both on one side.
fn background_cut_refusal(cut: &crate::session::ForkCut<'_>) -> Option<&'static str> {
    match cut {
        crate::session::ForkCut::Through { later, .. }
            if later.first().is_some_and(|turn| turn.background) =>
        {
            Some(
                "Claude Code answered a background task right after this turn; fork from that reply instead.",
            )
        }
        _ => None,
    }
}

async fn current_turn(session: &ClaudeSession) -> Option<TurnId> {
    session.current_turn.lock().await.clone()
}

fn parse_models(value: &Value) -> Vec<ClaudeModel> {
    crate::model_catalog::claude_models(value)
}

/// Fast mode as Claude Code reports it and Synchord last applied it.
#[derive(Clone, Debug, Eq, PartialEq)]
struct ClaudeFast {
    enabled: bool,
    /// Claude Code's own reason code when it cannot serve fast mode.
    blocked: Option<String>,
}

const CLAUDE_FAST_DESCRIPTION: &str =
    "Faster Opus output. Claude Code decides whether your plan allows it.";

/// Fast mode from initialize. Opting the SDK in is Synchord's to do, through
/// the flag layer, so `sdk_opt_in_required` is not reported as a block.
fn claude_fast(initialized: &Value) -> Option<ClaudeFast> {
    let state = initialized.get("fast_mode_state").and_then(Value::as_str)?;
    Some(ClaudeFast {
        enabled: matches!(state, "on" | "cooldown"),
        blocked: initialized
            .get("fast_mode_disabled_reason")
            .and_then(Value::as_str)
            .filter(|reason| *reason != "sdk_opt_in_required")
            .map(str::to_owned),
    })
}

fn with_fast(
    options: Result<Vec<SessionConfigOption>, String>,
    fast: Option<ClaudeFast>,
) -> Result<Vec<SessionConfigOption>, String> {
    let mut options = options?;
    if let Some(fast) = fast {
        let choice = |value: &str, name: &str| SessionConfigChoice {
            value: value.to_owned(),
            name: name.to_owned(),
            description: None,
        };
        options.push(SessionConfigOption {
            id: "fast_mode".to_owned(),
            name: "Fast mode".to_owned(),
            description: Some(match &fast.blocked {
                Some(reason) => format!(
                    "{CLAUDE_FAST_DESCRIPTION} Claude Code reports it unavailable ({reason})."
                ),
                None => CLAUDE_FAST_DESCRIPTION.to_owned(),
            }),
            category: Some("model".to_owned()),
            current_value: SessionConfigValue::String(
                if fast.enabled { "on" } else { "off" }.to_owned(),
            ),
            choices: vec![choice("off", "Off"), choice("on", "On")],
            change_behavior: SessionConfigChangeBehavior::Live,
        });
    }
    Ok(options)
}

fn claude_config_options(
    models: &[ClaudeModel],
    model: &str,
    effort: Option<&str>,
    ultracode: bool,
    permission_mode: &str,
) -> Result<Vec<SessionConfigOption>, String> {
    let selected = models
        .iter()
        .find(|candidate| candidate.id == model)
        .ok_or_else(|| format!("unknown Claude Code model: {model}"))?;
    let mut options = vec![SessionConfigOption {
        id: "model".to_owned(),
        name: "Model".to_owned(),
        description: Some(
            "Applied to subsequent Claude Code turns through the native control channel."
                .to_owned(),
        ),
        category: Some("model".to_owned()),
        current_value: SessionConfigValue::String(model.to_owned()),
        choices: crate::model_catalog::claude_menu(models, Some(model))
            .into_iter()
            .map(|item| SessionConfigChoice {
                value: item.id.clone(),
                name: item.name.clone(),
                description: item.description.clone(),
            })
            .collect(),
        change_behavior: SessionConfigChangeBehavior::Live,
    }];
    let levels = selected
        .efforts
        .iter()
        .filter(|value| *value != ULTRACODE)
        .collect::<Vec<_>>();
    if !levels.is_empty() {
        options.push(SessionConfigOption {
            id: "reasoning_effort".to_owned(),
            name: "Reasoning effort".to_owned(),
            description: Some(
                "Applied to subsequent Claude Code turns through the native control channel."
                    .to_owned(),
            ),
            category: Some("model".to_owned()),
            current_value: SessionConfigValue::String(
                match effort {
                    Some(ULTRACODE) => "xhigh",
                    Some(effort) => effort,
                    None => "default",
                }
                .to_owned(),
            ),
            choices: std::iter::once(SessionConfigChoice {
                value: "default".to_owned(),
                name: "Agent default".to_owned(),
                description: None,
            })
            .chain(levels.into_iter().map(|value| SessionConfigChoice {
                value: value.clone(),
                name: value.clone(),
                description: None,
            }))
            .collect(),
            change_behavior: SessionConfigChangeBehavior::Live,
        });
    }
    // Ultracode beside the effort, at any of its levels (2.1.329).
    if selected.efforts.iter().any(|value| value == ULTRACODE) {
        let choice = |value: &str, name: &str| SessionConfigChoice {
            value: value.to_owned(),
            name: name.to_owned(),
            description: None,
        };
        options.push(SessionConfigOption {
            id: ULTRACODE_OPTION.to_owned(),
            name: "Ultracode".to_owned(),
            description: Some(ULTRACODE_DESCRIPTION.to_owned()),
            category: Some("model".to_owned()),
            current_value: SessionConfigValue::String(
                if ultracode { "on" } else { "off" }.to_owned(),
            ),
            choices: vec![choice("off", "Off"), choice("on", "On")],
            change_behavior: SessionConfigChangeBehavior::Live,
        });
    }
    options.push(SessionConfigOption {
        id: "permission_mode".to_owned(),
        name: "Permission mode".to_owned(),
        description: Some(
            "Changes Claude Code's native tool policy for subsequent turns. Auto eligibility and bypass safety remain enforced explicitly."
                .to_owned(),
        ),
        category: Some("mode".to_owned()),
        current_value: SessionConfigValue::String(permission_mode.to_owned()),
        choices: CLAUDE_PERMISSION_MODES
            .into_iter()
            .map(permission_choice)
            .collect(),
        change_behavior: SessionConfigChangeBehavior::Live,
    });
    Ok(options)
}

pub(crate) fn parse_commands(value: &Value) -> Vec<SessionCommand> {
    let mut commands: Vec<_> = value
        .get("commands")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let name = row
                .get("name")?
                .as_str()?
                .trim_start_matches('/')
                .to_owned();
            let description = row
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("Claude Code command")
                .to_owned();
            let action = if name == "import" {
                SessionCommandAction::ImportClaudeSetup
            } else {
                unavailable_claude_command_reason(&name).map_or(
                    SessionCommandAction::Prompt,
                    |reason| SessionCommandAction::Unavailable {
                        reason: reason.to_owned(),
                    },
                )
            };
            Some(SessionCommand {
                input_hint: row
                    .get("argumentHint")
                    .or_else(|| row.get("argument_hint"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                aliases: row
                    .get("aliases")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(|alias| alias.trim_start_matches('/').to_owned())
                    .collect(),
                action,
                name,
                description,
            })
        })
        .collect();
    if let Ok(choices) = choices::Choices::reported(value, &SessionStartChoices::default()) {
        choices.route_commands(&mut commands);
    }
    // `/goal` sets and clears the goal strip's goal (`goal`), which Claude
    // Code's own command still carries out.
    for command in commands.iter_mut().filter(|command| command.name == "goal") {
        if matches!(command.action, SessionCommandAction::Prompt) {
            command.action = SessionCommandAction::ManageGoal;
            command.input_hint = Some("<condition> | clear".to_owned());
        }
    }
    for command in [
        SessionCommand {
            name: "model".to_owned(),
            description: "Switch the active Claude Code model".to_owned(),
            input_hint: Some("<model>".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::SetConfigOption {
                config_id: "model".to_owned(),
            },
        },
        // The CLI's own `/effort` would change the level behind the control
        // that shows it; the live setter keeps one reported value.
        SessionCommand {
            name: "effort".to_owned(),
            description: "Set Claude Code reasoning effort for this conversation".to_owned(),
            input_hint: Some("<level>".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::SetConfigOption {
                config_id: "reasoning_effort".to_owned(),
            },
        },
        SessionCommand {
            name: "context".to_owned(),
            description: "Show detailed Claude Code context usage".to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::ShowSessionContext,
        },
        SessionCommand {
            name: "usage".to_owned(),
            description: "Show Claude account and rate-limit usage".to_owned(),
            input_hint: None,
            aliases: vec!["cost".to_owned(), "stats".to_owned()],
            action: SessionCommandAction::ShowUsage,
        },
        SessionCommand {
            name: "compact".to_owned(),
            description: "Ask Claude Code to summarize and compact the current native context"
                .to_owned(),
            input_hint: Some("[instructions]".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::CompactSession,
        },
        SessionCommand {
            name: "agents".to_owned(),
            description: "List Claude Code background agents for this workspace".to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::Prompt,
        },
        SessionCommand {
            name: "subagents".into(), description: "Read this conversation's subagents".into(),
            input_hint: None, aliases: vec!["agent".into()], action: SessionCommandAction::ShowSubagents,
        },
        SessionCommand {
            name: "rewind".to_owned(),
            description:
                "Restore files to how they were before a message, and continue from there if you like"
                    .to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::RewindFiles,
        },
        // Not a command print mode reports: its answer is read from the
        // settings Claude Code resolved, without a model call.
        SessionCommand {
            name: "hooks".to_owned(),
            description: "List the hooks this workspace's Claude Code settings configure"
                .to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::Prompt,
        },
        // Claude Code's own `/config` (`key=value`); Synchord's editor reads
        // the same keys and writes one at a time (`session.claudeSettings.*`).
        SessionCommand {
            name: "config".to_owned(),
            description: "Read or change Claude Code's own settings for this folder".to_owned(),
            input_hint: Some("key=value".to_owned()),
            aliases: vec!["settings".to_owned()],
            action: SessionCommandAction::ManageAgentSettings,
        },
        // Claude Code's own editor is its terminal's; Synchord's edits the same
        // settings files.
        SessionCommand {
            name: "permissions".to_owned(),
            description: "Add or remove Claude Code permission rules".to_owned(),
            input_hint: None,
            aliases: vec!["allowed-tools".to_owned()],
            action: SessionCommandAction::ManagePermissions,
        },
        // Claude Code's own `/memory` opens its files in a terminal editor;
        // Synchord's lists what `get_memory_dialog` lists and edits it.
        SessionCommand {
            name: "memory".to_owned(),
            description: "Edit Claude Code's CLAUDE.md files and switch its auto memory"
                .to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::ManageMemoryFiles,
        },
        // Its terminal's dialog; `get_status` answers what it shows.
        SessionCommand {
            name: "status".to_owned(),
            description: "Show Claude Code's version, model, sign-in and settings".to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::Prompt,
        },
        // Sent with the conversation, once the person has confirmed.
        SessionCommand {
            name: "feedback".to_owned(),
            description: "Send feedback to Anthropic, with this conversation".to_owned(),
            input_hint: Some("<what happened>".to_owned()),
            aliases: vec!["bug".to_owned()],
            action: SessionCommandAction::Prompt,
        },
        SessionCommand {
            name: "add-dir".to_owned(),
            description: "Let Claude Code reach a folder besides the workspace".to_owned(),
            input_hint: Some("[path]".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::AddDirectory,
        },
        SessionCommand {
            name: "fork".to_owned(),
            description: "Copy this conversation into a new one with its own Claude Code session"
                .to_owned(),
            input_hint: None,
            aliases: vec!["branch".to_owned()],
            action: SessionCommandAction::ForkSession,
        },
        // Claude Code answers it with `side_question`, apart from the
        // conversation; the side chat keeps the exchanges.
        SessionCommand {
            name: "btw".to_owned(),
            description: "Ask a side question without adding it to this conversation".to_owned(),
            input_hint: Some("[question]".to_owned()),
            aliases: vec!["side".to_owned()],
            action: SessionCommandAction::OpenSideConversation,
        },
        // The CLI's `/fast` cannot serve an SDK session that has not opted in;
        // the live setter opts in and shows what took effect.
        SessionCommand {
            name: "fast".to_owned(),
            description: "Turn Claude Code fast mode on or off for this conversation".to_owned(),
            input_hint: Some("[on|off]".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::SetConfigOption {
                config_id: "fast_mode".to_owned(),
            },
        },
    ] {
        commands.retain(|item| item.name != command.name && !command.aliases.contains(&item.name));
        commands.push(command);
    }
    let mut commands = crate::conversation_directory::commands(commands, true);
    commands.sort_by(|left, right| left.name.cmp(&right.name));
    commands
}

pub(crate) fn unavailable_claude_command_reason(name: &str) -> Option<&'static str> {
    match name {
        "clear" | "reset" | "new" => Some(
            "Claude Code resets native context for this command; use Synchord New session so durable history and native context stay aligned",
        ),
        "mcp" => Some(
            "MCP connections are managed on the Tools & extensions page, which enables, disables and reconnects this conversation's servers",
        ),
        // `/doctor`, `/checkup`, `/fewer-permission-prompts` and `/auto-mode-setup` run as
        // turns of their own (2.1.329's bundled skills): what
        // they change, they change through the conversation's approvals, in its record.
        "import" => Some(crate::claude_import::COMMAND_REASON),
        // 2.1.329's stream-json reports both commands unavailable and emits
        // no task lifecycle or reply for /subtask.
        "subtask" => Some(
            "Claude Code's /subtask needs its interactive agent view. This stream-json conversation cannot start it or receive its result.",
        ),
        "background" | "bg" => Some(
            "Claude Code's /background needs its interactive agent view. Synchord keeps this stream-json conversation running here.",
        ),
        "usage-credits" | "extra-usage" | "privacy-settings" => Some(
            "This account command remains in Claude Code because Synchord does not own authentication, billing, or privacy settings",
        ),
        "color" | "heapdump" | "powerup" => Some(
            "This command targets Claude Code's terminal UI or writes diagnostics outside the Agent workspace",
        ),
        // `/batch` runs: the desktop asks before it is sent.
        "schedule" | "routines" | "ultrareview" => Some(
            "This command can create recurring, cloud, multi-agent, or separately billed work; Synchord needs explicit quota and cancellation UX before enabling it",
        ),
        "design-sync" | "design" | "design-consent" | "design-revoke" => Some(
            "This command changes or uploads Claude account-scoped Design data and is not enabled in an isolated Synchord session",
        ),
        "__remote-workflow" | "workflow-launch-exec" => Some(
            "This internal server workflow command is not valid for a normal local Synchord session",
        ),
        _ => None,
    }
}

/// A Claude payload as a context reading, or nothing.
///
/// The same candidate paths `format_context` renders, because the turn result
/// and the `get_context_usage` control reply are two shapes for one fact and
/// neither field name is guaranteed across versions. When either number is
/// absent nothing is emitted: `/context` still answers in prose, and a control
/// that shows an occupancy against an unknown window would be inventing one.
fn context_usage_from(value: &Value) -> Option<SessionEventKind> {
    let used = first_u64(
        value,
        &[
            "/total_tokens",
            "/totalTokens",
            "/context_usage/total_tokens",
            "/usage/total_tokens",
        ],
    )?;
    let size = first_u64(
        value,
        &[
            "/max_tokens",
            "/maxTokens",
            "/context_window",
            "/context_usage/max_tokens",
            "/usage/context_window",
        ],
    )
    .filter(|size| *size > 0)?;
    Some(SessionEventKind::ContextUsage { used, size })
}

fn format_context(value: &Value) -> String {
    let total = first_u64(
        value,
        &[
            "/total_tokens",
            "/totalTokens",
            "/context_usage/total_tokens",
        ],
    );
    let maximum = first_u64(
        value,
        &[
            "/max_tokens",
            "/maxTokens",
            "/context_window",
            "/context_usage/max_tokens",
        ],
    );
    let model = value
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("unavailable");
    format!(
        "### Claude Code context\n\n| Metric | Value |\n| --- | ---: |\n| Model | {model} |\n| Used tokens | {} |\n| Context limit | {} |",
        display_number(total),
        display_number(maximum)
    )
}

fn format_usage(value: &Value) -> String {
    let session = value.get("session").unwrap_or(value);
    let cost = session
        .get("total_cost_usd")
        .or_else(|| session.get("totalCostUsd"))
        .and_then(Value::as_f64)
        .map(|value| format!("${value:.4}"))
        .unwrap_or_else(|| "unavailable".to_owned());
    let duration = first_u64(session, &["/total_duration_ms", "/totalDurationMs"])
        .map(|value| format!("{:.1}s", value as f64 / 1_000.0))
        .unwrap_or_else(|| "unavailable".to_owned());
    let limits = value
        .get("rate_limits")
        .or_else(|| value.get("rateLimits"))
        .unwrap_or(&Value::Null);
    let five_hour = format_percent(
        limits
            .pointer("/five_hour/utilization")
            .or_else(|| limits.pointer("/fiveHour/utilization")),
    );
    let seven_day = format_percent(
        limits
            .pointer("/seven_day/utilization")
            .or_else(|| limits.pointer("/sevenDay/utilization")),
    );
    let subscription = value
        .get("subscription_type")
        .or_else(|| value.get("subscriptionType"))
        .and_then(Value::as_str)
        .unwrap_or("unavailable");
    format!(
        "### Claude Code usage\n\n| Metric | Value |\n| --- | ---: |\n| Subscription | {subscription} |\n| Session cost | {cost} |\n| Session duration | {duration} |\n| Five-hour utilization | {five_hour} |\n| Seven-day utilization | {seven_day} |"
    )
}

fn format_percent(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_f64)
        .map(|value| match value.abs() {
            fraction if fraction > 0.0 && fraction < 1.0 => format!("{value:.1}%"),
            _ => format!("{value:.0}%"),
        })
        .unwrap_or_else(|| "unavailable".to_owned())
}

fn first_u64(value: &Value, pointers: &[&str]) -> Option<u64> {
    pointers
        .iter()
        .find_map(|pointer| value.pointer(pointer).and_then(Value::as_u64))
}

fn display_number(value: Option<u64>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "unavailable".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_turn_says_why_not_success() {
        // A usage limit ends Claude Code's turn as `success` with `is_error`.
        let limit = json!({"type":"result","subtype":"success","is_error":true,
            "result":"You've hit your 5-hour limit · resets 5:20am (Asia/Tokyo)"});
        assert_eq!(
            failure_reason(&limit),
            "You've hit your 5-hour limit · resets 5:20am (Asia/Tokyo)"
        );
        let kind = json!({"type":"result","subtype":"error_during_execution","is_error":true,"result":"ignored"});
        assert_eq!(failure_reason(&kind), "error_during_execution");
        let bare = json!({"type":"result","subtype":"success","is_error":true,"result":"  "});
        assert_eq!(failure_reason(&bare), "error");
    }

    /// The shape Claude Code 2.1.284 read an attached PNG from, with Haiku.
    #[test]
    fn images_go_first_as_content_blocks() {
        let image = || crate::attachments::NativeImage {
            media_type: "image/png".to_owned(),
            data_base64: "iVBO".to_owned(),
        };
        assert_eq!(user_content("hi".to_owned(), &[], &[]), json!("hi"));
        assert_eq!(
            user_content("what is this?".to_owned(), &[image()], &[]),
            json!([
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBO"}},
                {"type": "text", "text": "what is this?"}
            ])
        );
        // An image alone has no empty text block, which the API refuses.
        assert_eq!(
            user_content(String::new(), &[image(), image()], &[])
                .as_array()
                .map(Vec::len),
            Some(2)
        );
        // A PDF rides as a document block before the words.
        let file = crate::attachments::NativeFile {
            name: "paper.pdf".to_owned(),
            media_type: "application/pdf".to_owned(),
            data_base64: "JVBERi0=".to_owned(),
        };
        assert_eq!(
            user_content("read this".to_owned(), &[], &[file]),
            json!([
                {"type": "document", "source": {"type": "base64", "media_type": "application/pdf", "data": "JVBERi0="}, "title": "paper.pdf"},
                {"type": "text", "text": "read this"}
            ])
        );
    }

    /// Claude Code writes what each command is for (its Bash `description`),
    /// the line its own desktop shows for the step. It stays with the command
    /// from the call to its result; a call without one claims none.
    #[test]
    fn a_command_keeps_the_sentence_claude_wrote_for_it() {
        let input =
            json!({"command": "cargo test -p agentd", "description": "Run the\n  service's tests"});
        let Some(ToolDetail::Command { description, .. }) = claude_tool_start("Bash", &input)
        else {
            panic!("a command")
        };
        assert_eq!(description.as_deref(), Some("Run the service's tests"));
        let finished = claude_tool_finish(
            "Bash",
            &input,
            &json!({"type":"tool_result","content":"ok","is_error":false}),
            Some(&json!({"stdout":"ok","stderr":"","interrupted":false})),
        );
        let Some(ToolDetail::Command { description, .. }) = finished else {
            panic!("{finished:?}")
        };
        assert_eq!(description.as_deref(), Some("Run the service's tests"));
        let Some(ToolDetail::Command { description, .. }) =
            claude_tool_start("Bash", &json!({"command": "ls", "description": "  "}))
        else {
            panic!("a command")
        };
        assert_eq!(description, None);
    }

    /// The `tool_result` and `tool_use_result` shapes Claude Code 2.1.280
    /// sent offline against a loopback model (a local measurement).
    #[test]
    fn claude_tools_report_output_exit_codes_and_patches() {
        let result = |content: Value, error: bool| json!({"type":"tool_result","content":content,"is_error":error});
        let failed = claude_tool_finish(
            "Bash",
            &json!({"command":"echo claude-bash && exit 2"}),
            &result(json!("Exit code 2\nclaude-bash"), true),
            Some(&json!("Error: Exit code 2\nclaude-bash")),
        );
        let Some(ToolDetail::Command {
            command,
            output,
            exit_code,
            ..
        }) = failed
        else {
            panic!("{failed:?}")
        };
        assert_eq!(command, "echo claude-bash && exit 2");
        assert_eq!(output.unwrap().text, "claude-bash");
        assert_eq!(exit_code, Some(2));
        let fine = claude_tool_finish(
            "Bash",
            &json!({"command":"echo fine"}),
            &result(json!("fine"), false),
            Some(&json!({"stdout":"fine","stderr":"warn","interrupted":false})),
        );
        let Some(ToolDetail::Command {
            output, exit_code, ..
        }) = fine
        else {
            panic!("{fine:?}")
        };
        assert_eq!(output.unwrap().text, "fine\nwarn");
        assert_eq!(exit_code, None, "a success reports no code");

        let created = claude_tool_finish(
            "Write",
            &json!({"file_path":"/w/a.txt","content":"one\n"}),
            &result(json!("File created successfully"), false),
            Some(
                &json!({"type":"create","filePath":"/w/a.txt","content":"one\n","structuredPatch":[]}),
            ),
        );
        let Some(ToolDetail::FileChanges { changes }) = created else {
            panic!("{created:?}")
        };
        assert_eq!(changes[0].path, "/w/a.txt");
        assert_eq!(changes[0].change, FileChangeKind::Added);
        assert_eq!(
            changes[0].diff.as_ref().unwrap().text,
            "--- /dev/null\n+++ b//w/a.txt\n@@ -0,0 +1,1 @@\n+one\n"
        );
        let edited = claude_tool_finish(
            "Edit",
            &json!({"file_path":"/w/a.txt","old_string":"one","new_string":"two"}),
            &result(json!("The file has been updated"), false),
            Some(
                &json!({"filePath":"/w/a.txt","structuredPatch":[{"oldStart":1,"oldLines":1,"newStart":1,"newLines":2,"lines":["-one","+two","+three"]}]}),
            ),
        );
        let Some(ToolDetail::FileChanges { changes }) = edited else {
            panic!("{edited:?}")
        };
        assert_eq!(changes[0].change, FileChangeKind::Modified);
        assert_eq!(
            changes[0].diff.as_ref().unwrap().text,
            "@@ -1,1 +1,2 @@\n-one\n+two\n+three\n"
        );
        // A refused edit claims no change; its reason is shown.
        let refused = claude_tool_finish(
            "Edit",
            &json!({"file_path":"/w/a.txt"}),
            &result(
                json!("<tool_use_error>String to replace not found</tool_use_error>"),
                true,
            ),
            Some(&json!("Error: String to replace not found")),
        );
        assert!(
            matches!(refused, Some(ToolDetail::Text { output: Some(ref text), .. }) if text.text.contains("not found")),
            "{refused:?}"
        );

        let answered = claude_tool_finish(
            "Task",
            &json!({"description":"Count","prompt":"Count the files"}),
            &result(json!([{"type":"text","text":"There are 3 files."}]), false),
            None,
        );
        assert!(
            matches!(answered, Some(ToolDetail::Text { input: Some(ref input), output: Some(ref output), .. })
            if input.text == "Count the files" && output.text == "There are 3 files."),
            "{answered:?}"
        );
        // A background launch's result is metadata, not the agent's answer.
        let launched = claude_tool_finish(
            "Task",
            &json!({"description":"Count","prompt":"Count the files"}),
            &result(
                json!([{"type":"text","text":"Async agent launched successfully. (internal metadata)"}]),
                false,
            ),
            Some(&json!({"isAsync":true,"status":"async_launched","agentId":"a1"})),
        );
        assert!(
            matches!(
                launched,
                Some(ToolDetail::Text {
                    input: Some(_),
                    output: None,
                    ..
                })
            ),
            "{launched:?}"
        );
        let mcp = claude_tool_finish(
            "mcp__docs__search",
            &json!({"query":"cancel"}),
            &result(json!("no route"), true),
            None,
        );
        assert!(
            matches!(mcp, Some(ToolDetail::Mcp { ref server, ref tool, error: Some(ref error), result: None, .. })
            if server == "docs" && tool == "search" && error == "no route"),
            "{mcp:?}"
        );
        assert_eq!(claude_tool_kind("Bash"), ToolKind::Execute);
        assert_eq!(claude_tool_kind("Write"), ToolKind::Edit);
        assert_eq!(claude_tool_kind("Read"), ToolKind::Read);
        assert_eq!(claude_tool_kind("mcp__docs__search"), ToolKind::Mcp);
        assert_eq!(claude_tool_kind("Task"), ToolKind::Agent);
        assert!(
            claude_tool_finish("Read", &json!({}), &result(json!("1\tone"), false), None).is_none()
        );
    }

    /// Only a new conversation gets the default. A reopened one keeps the mode
    /// it had, so a restart neither widens nor narrows its approvals.
    #[test]
    fn a_claude_process_starts_in_the_mode_asked_for_else_the_one_it_had() {
        use crate::session::snapshot_saved_in;
        assert_eq!(initial_permission(None, None).unwrap(), "bypassPermissions");
        assert_eq!(initial_permission(Some("plan"), None).unwrap(), "plan");
        let asking = snapshot_saved_in("default");
        assert_eq!(initial_permission(None, Some(&asking)).unwrap(), "default");
        assert_eq!(
            initial_permission(Some("acceptEdits"), Some(&asking)).unwrap(),
            "acceptEdits"
        );
        let mut unnamed = asking.clone();
        unnamed.config_options.clear();
        assert_eq!(initial_permission(None, Some(&unnamed)).unwrap(), "default");
        assert!(initial_permission(Some("yolo"), None).is_err());
        // The Desktop offers these at creation and reads the first as the default.
        let choices = permission_choices();
        assert_eq!(choices[0].value, CLAUDE_DEFAULT_PERMISSION);
        assert_eq!(choices.len(), CLAUDE_PERMISSION_MODES.len());
    }

    #[test]
    fn model_restores_a_saved_choice_but_default_and_legacy_records_stay_native() {
        let models = parse_models(&json!({"models": [
            {"value":"default","supportedEffortLevels":["low","medium","high"]},
            {"value":"haiku","supportedEffortLevels":["low","medium","high"]}
        ]}));
        let mut saved = crate::session::snapshot_saved_in("default");
        saved.config_options =
            claude_config_options(&models, "haiku", Some("low"), false, "default").unwrap();
        assert_eq!(initial_model(None, Some(&saved)).as_deref(), Some("haiku"));
        assert_eq!(
            initial_model(Some("sonnet".into()), Some(&saved)).as_deref(),
            Some("sonnet")
        );
        assert_eq!(initial_model(Some("default".into()), Some(&saved)), None);
        saved.config_options =
            claude_config_options(&models, "default", Some("low"), false, "default").unwrap();
        assert_eq!(initial_model(None, Some(&saved)), None);
        // A record with no model control at all keeps the native choice.
        saved.config_options.clear();
        assert_eq!(initial_model(None, Some(&saved)), None);
    }

    #[test]
    fn effort_restores_a_saved_choice_but_explicit_default_and_legacy_records_stay_native() {
        let models = parse_models(&json!({"models": [
            {"value":"default","supportedEffortLevels":["low","medium","high"]}
        ]}));
        let mut saved = crate::session::snapshot_saved_in("default");
        assert_eq!(initial_effort(None, Some(&saved)), None);
        saved.config_options =
            claude_config_options(&models, "default", Some("high"), false, "default").unwrap();
        assert_eq!(initial_effort(None, Some(&saved)).as_deref(), Some("high"));
        assert_eq!(
            initial_effort(Some("low".into()), Some(&saved)).as_deref(),
            Some("low")
        );
        assert_eq!(initial_effort(Some("default".into()), Some(&saved)), None);
        let effort_index = saved
            .config_options
            .iter()
            .position(|option| option.id == "reasoning_effort")
            .unwrap();
        for value in [
            SessionConfigValue::String("default".into()),
            SessionConfigValue::String("unoffered".into()),
            SessionConfigValue::Boolean(true),
        ] {
            saved.config_options[effort_index].current_value = value;
            assert_eq!(initial_effort(None, Some(&saved)), None);
        }
    }

    /// The decision is "may this command run", and the command is the only
    /// thing that answers it. `permission_title` prefers Claude Code's own
    /// `title`/`description`, so a request that carries prose reduced the argv
    /// to a sentence -- for the one tool that runs arbitrary code.
    #[test]
    fn a_bash_approval_carries_the_command_the_title_may_have_replaced() {
        let request = json!({
            "tool_name": "Bash",
            "description": "Run the project tests",
            "input": {"command": "cargo test --workspace", "cwd": "/home/user/project"},
        });
        let detail =
            claude_approval_detail(&request, "Bash", &request["input"], None).expect("detail");
        let Some(ToolDetail::Command {
            command,
            cwd,
            output,
            ..
        }) = detail.tool.clone()
        else {
            panic!("a Bash approval is a command: {detail:?}");
        };
        assert_eq!(command, "cargo test --workspace");
        assert_eq!(cwd.as_deref(), Some("/home/user/project"));
        // It has not run, so there is no output to show.
        assert!(output.is_none());
        // The prose became the title; repeating it as the reason would be two
        // lines of the same sentence.
        assert!(detail.reason.is_none(), "{detail:?}");
    }

    /// Claude Code asks before it computes a patch. Without a preview (the
    /// file unreadable, or the text to replace not in it once) the file is
    /// named because the request names it, and no diff is claimed.
    #[test]
    fn an_edit_approval_names_the_file_without_inventing_a_patch() {
        let input = json!({"file_path": "/home/user/project/src/main.rs", "old_string": "a", "new_string": "b"});
        let request = json!({"tool_name": "Edit", "input": input});
        let detail = claude_approval_detail(&request, "Edit", &input, None).expect("detail");
        let Some(ToolDetail::FileChanges { changes }) = detail.tool else {
            panic!("an Edit approval is a file change: {detail:?}");
        };
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].path, "/home/user/project/src/main.rs");
        assert_eq!(changes[0].change, FileChangeKind::Modified);
        assert!(changes[0].diff.is_none());

        let write = json!({"file_path": "/home/user/project/new.txt", "content": "hello"});
        let detail = claude_approval_detail(
            &json!({"tool_name": "Write", "input": write}),
            "Write",
            &write,
            None,
        )
        .expect("detail");
        let Some(ToolDetail::Text {
            input: Some(input), ..
        }) = detail.tool
        else {
            panic!("Write may create or overwrite; show the proposed input: {detail:?}");
        };
        assert!(input.text.contains("/home/user/project/new.txt"));
        assert!(input.text.contains("hello"));
    }

    /// A preview of the edit is what the approval shows: the file, the kind of
    /// change and its diff, in place of the bare path or the raw input.
    #[test]
    fn an_edit_approval_shows_the_previewed_change() {
        let input = json!({"file_path": "/w/new.txt", "content": "hello\n"});
        let preview = crate::claude_edit_preview::EditPreview {
            path: "/w/new.txt".to_owned(),
            change: FileChangeKind::Added,
            diff: crate::file_diffs::from_text("/w/new.txt", &FileChangeKind::Added, "", "hello\n"),
        };
        let detail = claude_approval_detail(
            &json!({"tool_name": "Write", "input": input}),
            "Write",
            &input,
            Some(preview),
        )
        .expect("detail");
        let Some(ToolDetail::FileChanges { changes }) = detail.tool else {
            panic!("a previewed Write is a file change: {detail:?}");
        };
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].path, "/w/new.txt");
        assert_eq!(changes[0].change, FileChangeKind::Added);
        let diff = changes[0].diff.as_ref().expect("the previewed diff");
        assert!(diff.text.contains("+hello\n"), "{}", diff.text);
    }

    /// An MCP tool's arguments are the whole request. Splitting the vendor's
    /// `mcp__server__tool` name keeps the server visible, which is what says
    /// where the call is going.
    #[test]
    fn an_mcp_approval_shows_its_server_and_arguments() {
        let input = json!({"query": "select 1"});
        let detail = claude_approval_detail(
            &json!({"tool_name": "mcp__warehouse__query", "input": input}),
            "mcp__warehouse__query",
            &input,
            None,
        )
        .expect("detail");
        let Some(ToolDetail::Mcp {
            server,
            tool,
            arguments,
            ..
        }) = detail.tool
        else {
            panic!("an MCP approval is an MCP call: {detail:?}");
        };
        assert_eq!(server, "warehouse");
        assert_eq!(tool, "query");
        assert!(arguments.expect("arguments").text.contains("select 1"));
    }

    /// A tool with no input describes nothing, and an empty card next to an
    /// allow button would read as "harmless" rather than "not reported".
    #[test]
    fn a_request_that_describes_nothing_carries_no_detail() {
        let input = json!({});
        assert!(
            claude_approval_detail(
                &json!({"tool_name": "Glob", "input": input}),
                "Glob",
                &input,
                None
            )
            .is_none()
        );
    }

    #[test]
    fn parses_model_specific_catalog() {
        let models = parse_models(&json!({"models": [
            {"value":"default","displayName":"Default","supportedEffortLevels":["low","high"]},
            {"value":"haiku","displayName":"Haiku"}
        ]}));
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "default");
        assert_eq!(models[0].efforts, ["low", "high"]);
        assert!(models[1].efforts.is_empty());
    }

    #[test]
    fn mapped_commands_override_observed_rows_and_safe_sdk_commands_are_forwarded() {
        let commands = parse_commands(&json!({"commands": [
            {"name":"context","description":"native"},
            {"name":"doctor","description":"diagnose"},
            {"name":"ultrareview","description":"cloud review"},
            {"name":"code-review","description":"review","aliases":["review"]}
        ]}));
        assert!(commands.iter().any(|item| item.name == "context"
            && item.action == SessionCommandAction::ShowSessionContext));
        // A setup command runs as a turn of its own; a cloud one stays Claude Code's.
        assert!(
            commands
                .iter()
                .any(|item| item.name == "doctor" && item.action == SessionCommandAction::Prompt)
        );
        assert!(commands.iter().any(|item| item.name == "ultrareview"
            && matches!(item.action, SessionCommandAction::Unavailable { .. })));
        assert!(commands.iter().any(|item| item.name == "code-review"
            && item.aliases == ["review"]
            && item.action == SessionCommandAction::Prompt));
    }

    #[test]
    fn rename_is_forwarded_to_claude_code() {
        let commands = parse_commands(&json!({"commands": [
            {"name":"rename","description":"Rename the session","argumentHint":"[name]","aliases":["name"]}
        ]}));
        let rename: Vec<_> = commands
            .iter()
            .filter(|item| item.name == "rename")
            .collect();
        assert_eq!(rename.len(), 1);
        assert_eq!(rename[0].action, SessionCommandAction::Prompt);
        assert_eq!(unavailable_claude_command_reason("rename"), None);
        assert_eq!(unavailable_claude_command_reason("name"), None);
    }

    #[test]
    fn a_fork_never_cuts_between_a_turn_and_the_reply_claude_began_after_it() {
        use crate::session::{ForkCut, ForkTurn};
        let turn = |background: bool| ForkTurn {
            id: TurnId::new(),
            prompt: String::new(),
            skill: None,
            stop_reason: None,
            background,
        };
        let (user, reply, next) = (turn(false), turn(true), turn(false));
        let before_reply = ForkCut::Through {
            turns: std::slice::from_ref(&user),
            later: &[reply.clone(), next.clone()],
        };
        assert!(background_cut_refusal(&before_reply).is_some());
        let with_reply = [user.clone(), reply.clone()];
        let after_reply = ForkCut::Through {
            turns: &with_reply,
            later: std::slice::from_ref(&next),
        };
        assert!(background_cut_refusal(&after_reply).is_none());
        assert!(background_cut_refusal(&ForkCut::Whole).is_none());
    }

    #[test]
    fn fast_is_the_live_fast_mode_control_and_reports_real_blocks() {
        let commands = parse_commands(&json!({"commands": [
            {"name":"fast","description":"Toggle fast mode (Opus 5.5)","argumentHint":"[on|off]"}
        ]}));
        let fast: Vec<_> = commands.iter().filter(|item| item.name == "fast").collect();
        assert_eq!(fast.len(), 1);
        assert_eq!(
            fast[0].action,
            SessionCommandAction::SetConfigOption {
                config_id: "fast_mode".to_owned()
            }
        );
        assert_eq!(
            claude_fast(
                &json!({"fast_mode_state":"off","fast_mode_disabled_reason":"sdk_opt_in_required"})
            ),
            Some(ClaudeFast {
                enabled: false,
                blocked: None
            })
        );
        assert_eq!(
            claude_fast(
                &json!({"fast_mode_state":"cooldown","fast_mode_disabled_reason":"extra_usage_disabled"})
            ),
            Some(ClaudeFast {
                enabled: true,
                blocked: Some("extra_usage_disabled".to_owned())
            })
        );
        assert_eq!(claude_fast(&json!({})), None);
        let shown = with_fast(Ok(Vec::new()), claude_fast(&json!({"fast_mode_state":"off","fast_mode_disabled_reason":"extra_usage_disabled"}))).unwrap();
        assert!(
            shown[0]
                .description
                .as_deref()
                .unwrap()
                .contains("extra_usage_disabled")
        );
    }

    #[test]
    fn effort_is_the_live_control_and_mcp_points_at_its_manager() {
        let commands = parse_commands(&json!({"commands": [
            {"name":"effort","description":"native","argumentHint":"<low|high|max|ultracode|auto>"},
            {"name":"mcp","description":"Manage MCP servers"}
        ]}));
        let effort: Vec<_> = commands
            .iter()
            .filter(|item| item.name == "effort")
            .collect();
        assert_eq!(effort.len(), 1, "the CLI row is replaced, not duplicated");
        assert_eq!(
            effort[0].action,
            SessionCommandAction::SetConfigOption {
                config_id: "reasoning_effort".to_owned()
            }
        );
        let mcp = commands.iter().find(|item| item.name == "mcp").unwrap();
        assert!(matches!(
            &mcp.action,
            SessionCommandAction::Unavailable { reason } if reason.contains("Tools & extensions")
        ));
    }

    #[test]
    fn effort_changes_live_and_offers_ultracode_where_xhigh_is() {
        let models = parse_models(&json!({"models": [
            {"value":"default","supportedEffortLevels":["low","high"]},
            {"value":"opus","supportedEffortLevels":["high","xhigh","max"]}
        ]}));
        let options =
            claude_config_options(&models, "default", Some("high"), false, "default").unwrap();
        assert_eq!(
            options[0].change_behavior,
            SessionConfigChangeBehavior::Live
        );
        assert_eq!(
            options[1].change_behavior,
            SessionConfigChangeBehavior::Live
        );
        let values = |options: &[SessionConfigOption]| {
            options[1]
                .choices
                .iter()
                .map(|choice| choice.value.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(values(&options), ["default", "low", "high"]);
        assert!(options.iter().all(|option| option.id != ULTRACODE_OPTION));
        // Ultracode is a switch beside the efforts of a model with xhigh, at any of them.
        let options = claude_config_options(&models, "opus", Some("max"), true, "default").unwrap();
        assert_eq!(values(&options), ["default", "high", "xhigh", "max"]);
        assert_eq!(
            options[1].current_value,
            SessionConfigValue::String("max".into())
        );
        let switch = options
            .iter()
            .find(|option| option.id == ULTRACODE_OPTION)
            .unwrap();
        assert_eq!(
            switch.current_value,
            SessionConfigValue::String("on".into())
        );
        assert_eq!(switch.change_behavior, SessionConfigChangeBehavior::Live);
        assert!(switch.description.is_some());
    }

    #[test]
    fn ultracode_starts_from_its_choice_an_old_effort_or_the_saved_switch() {
        let models = parse_models(&json!({"models": [
            {"value":"opus","supportedEffortLevels":["high","xhigh","max"]}
        ]}));
        let mut saved = crate::session::snapshot_saved_in("opus");
        let ask = |on, explicit| UltracodeAsk { on, explicit };
        assert_eq!(
            initial_ultracode(None, None, Some(&saved)),
            ask(false, false)
        );
        assert_eq!(initial_ultracode(Some(true), None, None), ask(true, true));
        assert_eq!(initial_ultracode(Some(false), None, None), ask(false, true));
        // A client from before the switch asks for it as an effort, which runs at xhigh.
        assert_eq!(
            initial_ultracode(None, Some(ULTRACODE), None),
            ask(true, true)
        );
        assert_eq!(
            initial_effort(Some(ULTRACODE.into()), None).as_deref(),
            Some("xhigh")
        );
        saved.config_options =
            claude_config_options(&models, "opus", Some("max"), true, "default").unwrap();
        assert_eq!(
            initial_ultracode(None, None, Some(&saved)),
            ask(true, false)
        );
        assert_eq!(initial_effort(None, Some(&saved)).as_deref(), Some("max"));
        // Saved before the switch: its effort `ultracode`, which ran at xhigh.
        let mut old = crate::session::snapshot_saved_in("opus");
        old.config_options = vec![SessionConfigOption {
            id: "reasoning_effort".into(),
            name: "Reasoning effort".into(),
            description: None,
            category: Some("model".into()),
            current_value: SessionConfigValue::String(ULTRACODE.into()),
            choices: ["default", "high", "xhigh", "max", ULTRACODE]
                .map(|value| SessionConfigChoice {
                    value: value.into(),
                    name: value.into(),
                    description: None,
                })
                .into(),
            change_behavior: SessionConfigChangeBehavior::Live,
        }];
        assert_eq!(initial_ultracode(None, None, Some(&old)), ask(true, false));
        assert_eq!(initial_effort(None, Some(&old)).as_deref(), Some("xhigh"));
        // A new effort asked for now is not the old record's ultracode.
        assert_eq!(
            initial_ultracode(None, Some("high"), Some(&old)),
            ask(false, false)
        );
    }

    #[test]
    fn permission_modes_include_native_auto_and_explicit_bypass() {
        let models =
            parse_models(&json!({"models": [{"value":"default","supportedEffortLevels":["low"]}]}));
        let options = claude_config_options(&models, "default", None, false, "plan").unwrap();
        let permission = options
            .iter()
            .find(|option| option.id == "permission_mode")
            .unwrap();
        assert_eq!(
            permission.current_value,
            SessionConfigValue::String("plan".to_owned())
        );
        assert_eq!(
            permission
                .choices
                .iter()
                .map(|choice| choice.value.as_str())
                .collect::<Vec<_>>(),
            [
                "default",
                "plan",
                "acceptEdits",
                "auto",
                "dontAsk",
                "bypassPermissions"
            ]
        );
    }

    #[test]
    fn formats_missing_usage_without_account_data() {
        let output = format_usage(&json!({
            "session":{"total_cost_usd":0.25},
            "rate_limits":{"five_hour":{"utilization":0.4}}
        }));
        assert!(output.contains("unavailable"));
        assert!(output.contains("$0.2500"));
        assert!(output.contains("0.4%"));
        let already_percent = format_usage(&json!({
            "rate_limits":{"seven_day":{"utilization":97.0}}
        }));
        assert!(already_percent.contains("97%"));
        assert!(!already_percent.contains("9700%"));
    }

    #[test]
    fn tool_and_permission_titles_are_bounded_and_readable() {
        assert_eq!(
            tool_title("Read", &json!({"file_path":"/workspace/README.md"})),
            "Read: /workspace/README.md"
        );
        assert_eq!(
            permission_title(
                &json!({"title":"Run command\nwith disclosure"}),
                "Bash",
                &json!({"command":"cargo test"})
            ),
            "Run command with disclosure"
        );
        assert_eq!(sanitize_label("\n\r"), "Tool permission");
    }

    /// Native file approvals arrived titled with the bare file name; the same
    /// approval over ACP names the action too. Each mapped tool prefixes its
    /// verb and keeps the file name, from the input path when the tool names
    /// one and from the native title otherwise.
    #[test]
    fn file_approval_titles_name_the_action_and_the_file() {
        for (tool, input) in [
            ("Write", json!({"file_path": "/workspace/calc.py"})),
            ("Edit", json!({"file_path": "/workspace/calc.py"})),
            (
                "MultiEdit",
                json!({"file_path": "/workspace/calc.py", "edits": []}),
            ),
            (
                "NotebookEdit",
                json!({"notebook_path": "/workspace/notes.ipynb"}),
            ),
        ] {
            let file = if tool == "NotebookEdit" {
                "notes.ipynb"
            } else {
                "calc.py"
            };
            let verb = if tool == "Write" { "Write" } else { "Edit" };
            assert_eq!(
                permission_title(&json!({"title": file}), tool, &input),
                format!("{verb} {file}"),
                "{tool} keeps the native file name behind its verb"
            );
            assert_eq!(
                permission_title(&json!({}), tool, &input),
                format!("{verb} {file}"),
                "{tool} falls back to the input path without a native title"
            );
        }
        // No input path and a bare native title: the title is the file name.
        assert_eq!(
            permission_title(&json!({"title": "calc.py"}), "Edit", &json!({})),
            "Edit calc.py"
        );
        // An already-prefixed title is not prefixed twice.
        assert_eq!(
            permission_title(&json!({"title": "Edit calc.py"}), "Edit", &json!({})),
            "Edit calc.py"
        );
    }

    /// Tools outside the file mapping keep today's title, and command
    /// approvals are untouched: only the file verbs above are prefixed.
    #[test]
    fn unknown_and_command_approval_titles_are_unchanged() {
        assert_eq!(
            permission_title(&json!({"title": "calc.py"}), "Glob", &json!({})),
            "calc.py"
        );
        assert_eq!(
            permission_title(
                &json!({"title": "Run the test script"}),
                "Bash",
                &json!({"command": "python -m pytest"})
            ),
            "Run the test script"
        );
    }

    #[test]
    fn native_error_text_is_utf8_safely_bounded() {
        assert_eq!(bounded_error_text("quota reached"), "quota reached");
        let oversized = "界".repeat(2_000);
        let bounded = bounded_error_text(&oversized);
        assert!(bounded.len() <= 4 * 1024 + "…".len());
        assert!(bounded.ends_with('…'));
    }
}

#[cfg(test)]
mod claude_context_usage_tests {
    use super::*;

    /// Two shapes for one fact: the turn result and the `get_context_usage`
    /// control reply. Both are read with the same candidate paths, because the
    /// field names are not guaranteed across Claude Code versions and the
    /// alternative is a reading that silently stops working after an update.
    #[test]
    fn either_shape_becomes_the_same_reading() {
        for value in [
            json!({"total_tokens": 88_000, "context_window": 200_000}),
            json!({"totalTokens": 88_000, "maxTokens": 200_000}),
            json!({"context_usage": {"total_tokens": 88_000, "max_tokens": 200_000}}),
            json!({"usage": {"total_tokens": 88_000, "context_window": 200_000}}),
        ] {
            assert_eq!(
                context_usage_from(&value),
                Some(SessionEventKind::ContextUsage {
                    used: 88_000,
                    size: 200_000
                }),
                "one of the documented shapes was not recognised"
            );
        }
    }

    #[test]
    fn a_result_carrying_neither_number_reports_nothing() {
        assert_eq!(context_usage_from(&json!({"subtype": "success"})), None);
        assert_eq!(context_usage_from(&json!({"total_tokens": 10})), None);
        assert_eq!(
            context_usage_from(&json!({"total_tokens": 10, "context_window": 0})),
            None
        );
    }
}
