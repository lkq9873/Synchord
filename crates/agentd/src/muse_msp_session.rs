//! Muse Code over the Muse Session Protocol.
//!
//! `muse serve` is a long-lived session host on stdio, which is the transport
//! shape `agentd` already speaks. That is the whole reason this adapter exists:
//! `muse exec` runs one process per turn, so there was never a live session to
//! steer into, approve into, or ask for usage, and every "Muse cannot do this"
//! claim in this repository followed from that one fact rather than from
//! anything Muse lacked.
//!
//! MSP is not ACP and is deliberately not folded into it. Its acks are
//! admission only -- `status: "accepted"` means the command was taken, and the
//! authoritative outcome arrives on the view stream -- its command ids must be
//! UUIDv7, and its handshake is not closed until the client sends
//! `initialized`. Each of those refused a probe before it was satisfied.

mod context;
mod rewind;
mod turn_model;

pub(crate) use rewind::kept_a_command;
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::process_tree::OwnedChild as Child;
use serde_json::{Value, json};
use synchord_protocol::{
    AgentImplementation, AgentKind, AgentModel, AgentPath, ApprovalId, ApprovalOption,
    ApprovalRequest, ApprovalResponse, RpcClient, SessionConfigChangeBehavior, SessionConfigChoice,
    SessionConfigOption, SessionConfigValue, SessionId, SessionSnapshot, TurnId, TurnStatus,
    connect_rpc,
};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio::time::timeout;

use crate::agent_registry::{launch_for, read_version};
use crate::event_journal::EventJournal;
use crate::session::SessionIdentity;

/// The envelope version this adapter was written against. The host echoes its
/// own in `initialize`; a mismatch is reported rather than assumed harmless.
const MSP_SCHEMA_VERSION: u32 = 1;

/// MSP's `ApprovalMode` is a closed enum: the schema says a client "selects a
/// preconfigured mode and can never construct one". So these four are quoted
/// from it rather than composed here, and an unknown value is refused instead
/// of forwarded -- the host would reject it anyway, later and less clearly.
/// The names are Synchord's reading of those descriptions; MSP defines none.
const MSP_APPROVAL_MODES: &[(&str, &str, &str)] = &[
    (
        "allowAll",
        "Allow all in sandbox",
        "Run every tool call without asking, inside Muse's sandbox.",
    ),
    (
        "promptUnmatched",
        "Ask unless a rule allows",
        "Ask when no configured rule already allows the call.",
    ),
    (
        "onRequest",
        "Ask on request",
        "Ask only when the Agent requests approval.",
    ),
    (
        "denyUnmatched",
        "Deny unless a rule allows",
        "Refuse anything no configured rule already allows.",
    ),
];

/// Synchord's own mode, `muse --yolo` for a hosted conversation: `allowAll`
/// in a host started without its sandbox, trusting the workspace. MSP fixes a
/// host's sandbox when the host starts and selects approval on the wire, so
/// this is the one mode that is not a wire value, and moving into or out of it
/// restarts the conversation's host.
pub(crate) const MUSE_FULL_ACCESS: &str = "full-access";

/// New Muse conversations start the way `muse --yolo` does: no approvals and
/// no sandbox.
const MUSE_DEFAULT_PERMISSION_MODE: &str = MUSE_FULL_ACCESS;

/// Missing saved settings are not evidence of permission to auto-approve.
const MUSE_RESTORED_PERMISSION_MODE: &str = "promptUnmatched";

fn msp_approval_mode(value: &str) -> bool {
    MSP_APPROVAL_MODES.iter().any(|(mode, ..)| *mode == value)
}

fn muse_permission_mode(value: &str) -> bool {
    value == MUSE_FULL_ACCESS || msp_approval_mode(value)
}

/// The modes a new Muse conversation can start in, the default first.
pub(crate) fn permission_choices() -> Vec<SessionConfigChoice> {
    std::iter::once(SessionConfigChoice {
        value: MUSE_FULL_ACCESS.to_owned(),
        name: "Full access".to_owned(),
        description: Some(
            "Run every tool call without asking and without Muse's sandbox, as muse --yolo does."
                .to_owned(),
        ),
    })
    .chain(
        MSP_APPROVAL_MODES
            .iter()
            .map(|(value, name, description)| SessionConfigChoice {
                value: (*value).to_owned(),
                name: (*name).to_owned(),
                description: Some((*description).to_owned()),
            }),
    )
    .collect()
}

/// The effort a conversation had when it was last open, if it named one:
/// the fallback when a launch asks for none. Empty is Muse's default,
/// which needs no restoring.
/// Said in place of the composer when Muse serves a conversation no live view.
pub(crate) const VIEW_UNAVAILABLE: &str = "Muse Code is not sending this conversation's progress (its live view is unavailable), so a message would run without Synchord seeing it. Start a new conversation to go on; this one stays readable.";
/// Said in a turn when Muse stops sending its progress while it runs.
pub(crate) const VIEW_LOST: &str = "Muse Code stopped sending this conversation's progress (its live view became unavailable). Its turn may still be running in Muse: stop it if it should not go on unseen.";
/// The end Synchord gives a stopped turn whose own end Muse will not send.
const STOPPED_UNSEEN: &str =
    "Stopped; Muse Code sent no end for this turn, its live view being unavailable.";

/// Whether a resume left this connection without Muse's live view, and why.
/// Muse folds a session to serve it; when it cannot, it answers `history`
/// "none" with a reason and no view cursor, and then pushes nothing of the
/// session's turns to this connection (1.4.6, measured 2026-10-13 on a
/// conversation of 100 MB: `noneReason` "projectionUnavailable", an empty
/// `viewCursor`, and a turn that ran for half an hour unseen). History this
/// client chose not to take, or that did not fit the budget, still comes
/// with a view cursor, and the connection is subscribed after it.
fn live_view_unavailable(started: &Value) -> Option<String> {
    let history = started.get("history")?;
    let reason = history
        .get("noneReason")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let no_cursor = started
        .get("viewCursor")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty);
    let unfolded = history.get("mode").and_then(Value::as_str) == Some("none")
        && matches!(reason, "projectionUnavailable" | "projectionReadLimit");
    (no_cursor || unfolded).then(|| reason.to_owned())
}

const CONTRIBUTOR: &str = "-contributor";

/// The contributor mode this conversation's host is held to for its whole
/// life (`muse serve --contributor-mode on|off`, 1.4.8: "this host only;
/// never persisted"): on for a conversation started on a model's
/// `-contributor` twin, off for one started on a plain
/// model. Measured on 1.4.8: with the mode off, a twin's id reached the
/// provider as its base model, so the twin alone does not make a
/// contributor conversation; with it on, the base model's id reached the
/// provider as its twin -- so a plain model left to Muse's own setting ran
/// as its twin while that setting was on (muse-wonder
/// chosen without contributor, shown as Contributor). `None` leaves the
/// mode to Muse's setting: an older Muse has no override, and a conversation
/// that names no model runs Muse's default as Muse is set.
fn contributor_override(version: &str, model: Option<&str>) -> Option<bool> {
    let model = model?;
    offers_contributor_override(version).then(|| model.ends_with(CONTRIBUTOR))
}

/// `muse --version` prints "Muse Code 1.4.8 (1.4.8-R6256.1)"; the override
/// arrived in 1.4.8.
fn offers_contributor_override(version: &str) -> bool {
    version
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .find_map(|word| {
            let parts = word
                .split('.')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            (parts.len() >= 3).then(|| (parts[0], parts[1], parts[2]))
        })
        .is_some_and(|version| version >= (1, 4, 8))
}

/// The id a contributor host is told: its base model, which the host's mode
/// sends to the provider as the twin.
fn wire_model(model: &str, contributor: bool) -> &str {
    if contributor {
        model.strip_suffix(CONTRIBUTOR).unwrap_or(model)
    } else {
        model
    }
}

/// The id a contributor conversation shows and keeps: the twin, which is
/// what runs, so a reopen starts its host the same way.
fn shown_model(model: &str, contributor: bool) -> String {
    if contributor && !model.ends_with(CONTRIBUTOR) {
        format!("{model}{CONTRIBUTOR}")
    } else {
        model.to_owned()
    }
}

/// The model a conversation had when it was last open, as the person chose it.
///
/// A contributor conversation keeps its twin. One saved while a contributor
/// host's `session/modelChanged` was taken as said kept the base model's id
/// instead (Muse names the base there), beside the menu of twins that only a
/// contributor host offers: that menu says which kind it was, so it is read
/// back as the twin and reopens as the kind it was started as.
fn restored_model(restored: Option<&SessionSnapshot>) -> Option<String> {
    let option = restored?
        .config_options
        .iter()
        .find(|option| option.id == "model")?;
    let SessionConfigValue::String(model) = &option.current_value else {
        return None;
    };
    if model.is_empty() {
        return None;
    }
    let contributor_menu = !option.choices.is_empty()
        && option
            .choices
            .iter()
            .all(|choice| choice.value.ends_with(CONTRIBUTOR));
    Some(shown_model(model, contributor_menu))
}

fn restored_reasoning_effort(restored: Option<&SessionSnapshot>) -> Option<String> {
    restored.and_then(|restored| {
        restored
            .config_options
            .iter()
            .find(|option| option.id == "reasoning_effort")
            .and_then(|option| match &option.current_value {
                SessionConfigValue::String(effort) if !effort.is_empty() => Some(effort.clone()),
                _ => None,
            })
    })
}

/// The mode a conversation should run in: the one asked for, else the one it
/// had when it was last open, else the default for a new conversation --
/// whatever the host's own configuration would have picked.
fn desired_permission_mode(requested: Option<&str>, restored: Option<&SessionSnapshot>) -> String {
    if let Some(requested) = requested {
        return requested.to_owned();
    }
    let Some(restored) = restored else {
        return MUSE_DEFAULT_PERMISSION_MODE.to_owned();
    };
    restored
        .config_options
        .iter()
        .find(|option| option.id == "permission_mode")
        .and_then(|option| match &option.current_value {
            SessionConfigValue::String(mode) if muse_permission_mode(mode) => Some(mode.clone()),
            _ => None,
        })
        .unwrap_or_else(|| MUSE_RESTORED_PERMISSION_MODE.to_owned())
}

/// The approval mode to ask the host for, and whether the host keeps its
/// sandbox.
fn host_posture(permission_mode: &str) -> (&str, bool) {
    if permission_mode == MUSE_FULL_ACCESS {
        ("allowAll", false)
    } else {
        (permission_mode, true)
    }
}

/// What the person must be told when this host cannot enforce its
/// sandbox, from `initialize`'s `sandboxAvailability` (MSP schema:
/// `available`/`unavailable`, open; probed once per host process and
/// identical for every session it serves). `None` says nothing: the
/// sandbox works, or the host predates the field and its absence reads
/// as unknown rather than as an answer (the schema's own rule, and no
/// reason is ever inferred where none was sent). Measured on Windows: a sandboxed host there reports `unavailable` until
/// Muse's one-time elevated setup has run, and then every shell call
/// fails `windows_elevated setup_required` without starting; the file
/// tools keep working in the workspace. Synchord never runs that
/// setup for the person -- it may ask Windows for administrator
/// approval -- so the state is surfaced for the interface to show.
fn sandbox_note(
    availability: Option<&str>,
    reason: Option<&str>,
    platform_os: Option<&str>,
) -> Option<String> {
    if availability != Some("unavailable") {
        return None;
    }
    if platform_os == Some("windows") {
        return Some(
            "Muse reports its sandbox is unavailable on this host, so shell commands cannot run in this conversation until Muse Code's own elevated sandbox setup has run once: run `muse sandbox windows setup` outside Synchord (Windows may ask for administrator approval); Synchord does not run it for you. File tools inside the workspace are unaffected, and Full access runs without the sandbox."
                .to_owned(),
        );
    }
    let why = match reason {
        Some("userNamespacesDenied") => " (user namespaces are denied on this host)",
        Some("bubblewrapUnavailable") => " (bubblewrap is unavailable on this host)",
        _ => "",
    };
    Some(format!(
        "Muse reports its sandbox is unavailable on this host{why}, so shell commands cannot run in this conversation. File tools inside the workspace are unaffected, and Full access runs without the sandbox."
    ))
}

/// The mode the settings show: full access is `allowAll` in an unsandboxed
/// host. Any other mode in such a host -- another client can change it -- is
/// shown as itself, and the option's description says the sandbox is off.
fn shown_permission_mode(approval_mode: &str, sandboxed: bool) -> &str {
    if !sandboxed && approval_mode == "allowAll" {
        MUSE_FULL_ACCESS
    } else {
        approval_mode
    }
}

/// Ask the host for a mode and return the one that took effect, which need
/// not be the one asked for: the host folds its own configuration in.
/// Reported, not overwritten.
async fn set_approval_mode(
    msp: &RpcClient,
    session_id: &str,
    mode: &str,
) -> Result<String, String> {
    let applied = msp
        .call(
            "session/setApprovalMode",
            json!({
                "commandId": command_id(),
                "sessionId": session_id,
                "mode": mode,
            }),
        )
        .await
        .map_err(|error| format!("Muse refused approval mode {mode}: {error}"))?;
    Ok(applied
        .pointer("/effectiveMode/mode")
        .and_then(Value::as_str)
        .unwrap_or(mode)
        .to_owned())
}

/// What Muse reports this model accepts, against what was asked for.
///
/// `reported` is the model's row in Muse's own catalog: `Some` is an answer,
/// including `Some([])` for a model that reports no tier at all, and `None`
/// means the catalog does not describe this model. This adapter used to hold a
/// seven-value constant instead, quoted from the 1.0.3 wire enum that rejected
/// `max`. Muse is now 1.3.0, its enum spells eight, and its catalog reports
/// `max` for the Spark 1.3 pair and `ultra` for nobody -- so the constant hid
/// a tier two installed models take and offered one no installed model takes.
///
/// A protocol enum is not the answer to this question either: it says which
/// spellings the boundary parses, never which model accepts them, which is why
/// an unknown model is forwarded to Muse rather than measured against a list
/// here. `max` and `ultra` are distinct wire values and neither is ever
/// substituted for the other.
fn validate_reasoning_effort(
    effort: &str,
    model: Option<&str>,
    reported: Option<&[String]>,
) -> Result<(), String> {
    // Not described: Muse is the judge. The value goes over the wire unchanged
    // and its refusal is shown, rather than being refused here against a list
    // that was never asked.
    let Some(reported) = reported else {
        return Ok(());
    };
    if reported.iter().any(|tier| tier == effort) {
        return Ok(());
    }
    let model = model.unwrap_or("the selected model");
    if reported.is_empty() {
        return Err(format!(
            "Muse's model catalog reports no reasoning tier for {model}, so {effort} cannot be selected for it."
        ));
    }
    Err(format!(
        "Muse's model catalog does not report the reasoning tier {effort} for {model}; it reports {}.",
        reported.join(", ")
    ))
}

/// A conversation's ordered root set for Muse (`workspaceRoots`, measured on
/// 1.4.6): the workspace first, as `workspaceRoot` names it, then the
/// project's other folders frozen with the conversation. Empty where there
/// are none: a conversation of one folder says nothing new to Muse.
fn workspace_roots(workspace: &str, extra: &[String]) -> Vec<String> {
    if extra.is_empty() {
        return Vec::new();
    }
    std::iter::once(workspace.to_owned())
        .chain(
            extra
                .iter()
                .filter(|path| path.as_str() != workspace)
                .cloned(),
        )
        .collect()
}

/// A root as Muse Code names it in `workspaceRoots`: the real path,
/// with every link resolved. It refuses a whole turn for a root named
/// any other way (`expected a canonical path`, 1.4.24), though it takes
/// the same path as `session/start.workspaceRoot`; a path that cannot
/// be resolved is named as it stands.
fn canonical_path(path: &str) -> String {
    std::fs::canonicalize(path)
        .map(|real| real.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_owned())
}

/// The roots Muse will take now. It refuses a whole session or turn for one
/// root that is not an existing directory, so a folder gone since the
/// conversation began is left out rather than ending the conversation.
/// Every root, the workspace first, is named by its real path: Muse
/// refuses the set otherwise, and a workspace reached through a link
/// would refuse every turn once a folder is added. None when only the
/// workspace is left.
fn present_roots(roots: &[String]) -> Option<Vec<String>> {
    let (workspace, extra) = roots.split_first()?;
    let workspace = canonical_path(workspace);
    let mut present = vec![workspace.clone()];
    for path in extra {
        let Ok(canonical) = std::fs::canonicalize(path) else {
            continue;
        };
        let canonical = canonical.to_string_lossy().into_owned();
        if canonical != workspace && canonical_dir(&canonical) && !present.contains(&canonical) {
            present.push(canonical);
        }
    }
    (present.len() > 1).then_some(present)
}

fn canonical_dir(path: &str) -> bool {
    std::fs::metadata(path).is_ok_and(|found| found.is_dir())
}

/// Muse's own conversation title in a `session/read` result: the durable
/// allocated `name` (set by `session/rename`, normalized by Muse) is the
/// person's title; the derived `title` is the first prompt verbatim and
/// stays derived, never an Agent summary. Blank values are no title. A name
/// Muse allocated itself (`automatic`) is no title of the person's.
fn muse_native_title(
    read: &Value,
    automatic: impl Fn(&str) -> bool,
) -> Option<(String, synchord_protocol::SessionTitleSource)> {
    let session = read.get("session")?;
    let text = |field: &str| {
        session
            .get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    if let Some(name) = text("name").filter(|name| !automatic(name)) {
        return Some((name, synchord_protocol::SessionTitleSource::User));
    }
    text("title").map(|title| (title, synchord_protocol::SessionTitleSource::Derived))
}

/// Whether Muse allocated `name` itself. A session begun in Muse's terminal
/// is named at random ("maple-umbriel"; its record says
/// `session.name.changed` with `source: automatic`), and so is
/// none that MSP starts; a rename is the person's. Read from the last change
/// to that name in Muse's own record, once per name: a record can be large.
fn name_is_automatic(native: &str, name: &str) -> bool {
    static SEEN: std::sync::LazyLock<std::sync::Mutex<HashMap<(String, String), bool>>> =
        std::sync::LazyLock::new(Default::default);
    let key = (native.to_owned(), name.to_owned());
    if let Some(known) = SEEN.lock().expect("name sources").get(&key) {
        return *known;
    }
    let automatic = crate::muse_msp_subagents::muse_home()
        .and_then(|home| crate::muse_msp_subagents::sessions_file(&home, native).ok())
        .and_then(|path| last_name_source(&path, name))
        .is_some_and(|source| source == "automatic");
    SEEN.lock().expect("name sources").insert(key, automatic);
    automatic
}

/// The `source` of the record's last `session.name.changed` to `name`.
fn last_name_source(path: &std::path::Path, name: &str) -> Option<String> {
    use std::io::BufRead;
    let file = std::fs::File::open(path).ok()?;
    let mut source = None;
    for line in std::io::BufReader::new(file).lines() {
        let Ok(line) = line else { break };
        if !line.contains("\"session.name.changed\"") {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let payload = &record["payload"];
        if payload["new_name"].as_str() == Some(name) {
            source = payload["source"].as_str().map(str::to_owned);
        }
    }
    source
}

/// MSP requires UUIDv7 for every command id and rejects v4 at the boundary.
/// A turn's input parts (SS3.2): its text or skill, then its images. A turn
/// of images alone has no text part, which would be empty.
fn msp_input(
    prompt: &str,
    skill: Option<&crate::skills::ResolvedSkill>,
    images: &[crate::attachments::NativeImage],
) -> Value {
    let mut parts = match skill {
        Some(skill) => skill.muse_input(prompt),
        None if images.is_empty() || !prompt.trim().is_empty() => {
            json!([{"type": "text", "text": prompt}])
        }
        None => json!([]),
    };
    if let Some(parts) = parts.as_array_mut() {
        parts.extend(images.iter().map(|image| {
            json!({"type": "image", "mediaType": image.media_type, "base64Data": image.data_base64})
        }));
    }
    parts
}

pub(crate) fn command_id() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let mut bytes = [0u8; 16];
    bytes[..6].copy_from_slice(&ms.to_be_bytes()[2..]);
    let random = uuid::Uuid::new_v4();
    bytes[6..].copy_from_slice(&random.as_bytes()[6..]);
    bytes[6] = 0x70 | (bytes[6] & 0x0F);
    bytes[8] = 0x80 | (bytes[8] & 0x3F);
    uuid::Uuid::from_bytes(bytes).to_string()
}

/// Set the session's standing default, reporting what the host answered.
///
/// A refusal fails startup or the requested live change, so the selection
/// Synchord shows is one the host accepted.
async fn send_reasoning_effort(
    msp: &RpcClient,
    session_id: &str,
    effort: &str,
) -> Result<(), String> {
    msp.call(
        "session/setReasoningEffort",
        json!({
            "commandId": command_id(),
            "sessionId": session_id,
            "reasoningEffort": effort,
        }),
    )
    .await
    .map(|_| ())
    .map_err(|error| format!("Muse refused reasoning effort {effort}: {error}"))
}

#[derive(Clone)]
pub struct MuseMspSession {
    agent: AgentImplementation,
    snapshot: Arc<Mutex<SessionSnapshot>>,
    event_delivery: Arc<Mutex<()>>,
    current_turn: Arc<Mutex<Option<TurnId>>>,
    turn_model: Arc<crate::turn_model::Restoration>,
    /// Whether Muse began the current turn itself -- the next step toward its
    /// goal -- rather than Synchord submitting it. Written only while
    /// `current_turn` is held, so the two always agree.
    begun_by_muse: Arc<std::sync::atomic::AtomicBool>,
    cancel_requested: Arc<Mutex<Option<TurnId>>>,
    msp: RpcClient,
    child: Arc<Mutex<Child>>,
    closing: Arc<std::sync::atomic::AtomicBool>,
    desktop: RpcClient,
    inputs: crate::user_input::Inputs,
    // Request and view notification are two deliveries of one native question.
    // Keep recent IDs after an answer as well, so a fast answer cannot reopen it.
    announced_inputs: Arc<Mutex<std::collections::VecDeque<(TurnId, String)>>>,
    /// Tools sent to the background, which outlive their turn: followed per
    /// turn until each ends, their records journaled under that turn.
    late_tools: Arc<Mutex<Vec<(TurnId, crate::muse_msp_tools::MspToolStream)>>>,
    /// A background task that ended, in words, for the turn Muse begins
    /// about it (`TaskNotice`).
    task_notice: Arc<std::sync::Mutex<Option<TaskNotice>>>,
    msp_session_id: Arc<str>,
    /// Reasoning effort is sent with every `turn/start`, as well as sent as
    /// `session/setReasoningEffort` for the session's standing default.
    reasoning_effort: Arc<Mutex<Option<String>>>,
    /// Muse's own per-model capability source. Read once from the catalog file
    /// Muse maintains, because MSP has no per-model capability call and
    /// running the `muse` launcher to ask could install a new CLI.
    catalog: Arc<crate::muse_catalog::MuseCatalog>,
    /// The provider this session routes to, as the host reported it. A row
    /// belonging to another provider is not an answer about this model.
    provider: Arc<Mutex<Option<String>>>,
    /// The live selections. MSP changes both on the running session, so unlike
    /// the exec transport these are what the host currently has, not what the
    /// next process will be told.
    model: Arc<Mutex<Option<String>>>,
    approval_mode: Arc<Mutex<String>>,
    /// Whether this host runs with Muse's contributor mode on, fixed when it
    /// started (`contributor_override`).
    contributor: bool,
    /// The mode it was started with, where Synchord held it
    /// (`contributor_override`); `None` where Muse's setting decides.
    contributor_mode: Option<bool>,
    /// Whether this host runs with Muse's sandbox, fixed when it started.
    sandboxed: bool,
    /// Said beside the approval mode when this host cannot enforce its
    /// sandbox (`sandbox_note` on `initialize`'s answer): a host
    /// property, fixed when it started, like the sandbox itself.
    sandbox_note: Option<String>,
    /// Whether the host granted `userShell`, which runs `!command`.
    user_shell: bool,
    /// Whether the host granted `feedback`, which alone takes a confirmed
    /// `/feedback` submit (asked for at `initialize`; 1.4.24 refuses the
    /// call itself without it).
    feedback: bool,
    /// The `!command` running, by its command id, with the turn that shows it.
    shell_turn: Arc<Mutex<Option<(String, TurnId)>>>,
    available_models: Arc<Vec<String>>,
    /// Muse's own `displayLabel` and `description` for each listed model.
    model_words: Arc<Vec<AgentModel>>,
    /// The tiers each listed model names on its own row (`variants`,
    /// 1.4.7): the host's live answer, preferred over the cached catalog
    /// wherever the two disagree. Empty until `model/list` has answered.
    listed_efforts: Arc<HashMap<String, Vec<String>>>,
    /// The host's last-observed plan allowance, from `usage/read` and
    /// `usage/changed`, or before it has observed any the last reading any
    /// Muse conversation received (`muse_allowance`). Never journaled.
    usage: Arc<Mutex<synchord_protocol::SessionQuota>>,
    pending_approvals: crate::session::PendingPermissions,
    /// Approvals and questions the open reconciled away, by their native
    /// ids. Filled before the inbox starts, so the resume's re-issued
    /// requests -- which arrive buffered right after -- are recognised as
    /// already settled instead of announced as new dialogs.
    settled_orphans: Arc<Mutex<HashSet<String>>>,
    /// Turns Muse accepted but has not started (`turn/start` answered
    /// `disposition: queued`), by turn id with the queueing command id
    /// `turn/unqueued` names. Withdrawing one is `turn/unqueue`, not the
    /// interrupt a running turn takes (measured on 1.4.24).
    native_queued: Arc<Mutex<HashMap<TurnId, String>>>,
    /// Why Muse is sending this conversation no live view, once it says so:
    /// its turns would run unseen, so none is started (see `VIEW_UNAVAILABLE`).
    live_view_lost: Arc<Mutex<Option<String>>>,
    /// The conversation's root set: the workspace first, then the folders
    /// besides it (see `workspace_roots`). Changed mid-conversation by
    /// `/add-dir`, which the next turn then names.
    workspace_roots: Arc<Mutex<Vec<String>>>,
    /// Whether the next turn must name the roots: `session/resume` admits
    /// none, and `turn/start.workspaceRoots` sets them for the turns after.
    roots_pending: Arc<std::sync::atomic::AtomicBool>,
    /// Whether `/add-dir` changed the set mid-conversation: the next turn
    /// names it even when it shrank to the workspace alone.
    roots_changed: Arc<std::sync::atomic::AtomicBool>,
    /// The `muse` executable. `/usage` and `/skills` are answered by Muse's own
    /// CLI on both transports -- the export and the skill list are the same
    /// files whichever protocol the conversation is using.
    command: Arc<std::ffi::OsString>,
    event_journal: EventJournal,
    /// Synchord's desktop tools (the browser; other apps' windows on
    /// Windows), each given to the session as an MCP server of its own.
    desktop_mcp: Option<crate::desktop_mcp::DesktopMcp>,
    team: Option<crate::team::mcp::TeamMcp>,
    /// What Muse said besides its reply: shown, or waiting for a turn.
    notices: Arc<Mutex<crate::notice_queue::NoticeQueue>>,
    /// The whole outputs Muse keeps for tools whose rows show less: item id
    /// to `outputRef` id, the latest few hundred (`read_tool_output`).
    stored_outputs: Arc<Mutex<std::collections::VecDeque<(String, String)>>>,
    /// Read-only child conversations, projected from the parent's own
    /// session record (`session.subagents.list/read`).
    subagents: Arc<Mutex<crate::muse_msp_subagents::Children>>,
    /// Each workflow run's latest children, by run id: what a retry names.
    /// The task view keeps counts, not control ids.
    workflow_children: Arc<Mutex<HashMap<String, Vec<crate::muse_msp_workflows::Child>>>>,
    /// When a run's child was last retried: a second retry lands on the new
    /// attempt, and a rapid one may complete it with no work (1.4.4), so repeats wait out `RETRY_COOLDOWN`. Recorded
    /// before the retry is sent, so the fold's task updates always see
    /// it however the inbox loop interleaves with the retry call.
    retried_workflows: Arc<Mutex<HashMap<String, Instant>>>,
    /// When a held run was last resumed: a second resume would drive a
    /// second turn on the same run, so repeats wait out
    /// `RESUME_COOLDOWN`, recorded before the resume is sent like a retry.
    resumed_workflows: Arc<Mutex<HashMap<String, Instant>>>,
    /// The side conversation open beside this one (`session/sideChat`,
    /// 1.4.8): a second native session on this same host connection. Its
    /// view is kept with the parent (`side_store`) and its native session
    /// is durable in Muse's own store, resumed by a later host.
    side: Arc<Mutex<Option<MuseSide>>>,
    /// Muse's permission-profile catalog for this host
    /// (`permissionProfile/list`, experimental; 1.4.8): read once at
    /// launch, empty where the host does not serve it.
    profiles: Arc<Vec<MuseProfile>>,
    /// The profile the session currently runs on
    /// (`session/setPermissionProfile`): `None` where the host serves no
    /// profile state, or its committed state names none (a launch
    /// override pins no id).
    permission_profile: Arc<Mutex<Option<String>>>,
    /// Subagents the person owner-closed here (`subagent/close`): the
    /// close folds nothing into the live view, so the session remembers
    /// it to stop offering the child's controls. The ids are kept with
    /// the session's own subagent record and restored when it opens.
    closed_subagents: Arc<Mutex<HashSet<String>>>,
    /// Ready subagent results already consumed here
    /// (`subagent/readResult`), by child and result: reading a result in
    /// Synchord is the consume the wire names, once per result.
    read_results: Arc<Mutex<HashSet<String>>>,
}

/// One row of Muse's permission-profile catalog: its stable id, its own
/// label and description, and whether this host allows selecting it.
#[derive(Clone, Debug)]
pub(crate) struct MuseProfile {
    id: String,
    label: String,
    description: Option<String>,
    available: bool,
}

/// The catalog rows in a `permissionProfile/list` answer. A row without
/// an id or label is not a selection; an answer without rows is none.
fn profile_rows(value: &Value) -> Vec<MuseProfile> {
    value
        .get("profiles")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = row.get("profileId")?.as_str()?.trim().to_owned();
            if id.is_empty() {
                return None;
            }
            let label = row
                .get("label")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|label| !label.is_empty())
                .unwrap_or(&id)
                .to_owned();
            Some(MuseProfile {
                id,
                label,
                description: row
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned),
                available: row
                    .get("available")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .collect()
}

/// One Muse side conversation: its native session, its Synchord view and
/// the bounded replay the desktop reads back. Kept with its parent
/// (`side_store`); its native session is Muse's own durable one, resumed
/// by a later host where Muse still has it.
pub(crate) struct MuseSide {
    native_id: String,
    parent: SessionId,
    snapshot: SessionSnapshot,
    events: std::collections::VecDeque<synchord_protocol::SessionEvent>,
    bytes: usize,
    omitted_through: u64,
    current_turn: Option<TurnId>,
    approval_ids: HashSet<String>,
    question_ids: HashSet<String>,
    /// Whether this host holds the native session (opened or resumed
    /// here). A side restored from its record resumes lazily, when it is
    /// next asked in.
    native_live: bool,
}

/// Side replay bounds, as Codex's side conversations keep.
const SIDE_MAX_EVENTS: usize = 512;
const SIDE_MAX_BYTES: usize = 1024 * 1024;

impl MuseSide {
    fn view(&self, after: u64) -> synchord_protocol::SideConversation {
        synchord_protocol::SideConversation {
            retention: None,
            parent_session_id: self.parent.clone(),
            snapshot: self.snapshot.clone(),
            events: self
                .events
                .iter()
                .filter(|event| event.seq > after)
                .cloned()
                .collect(),
            events_omitted: self.omitted_through > after,
        }
    }

    /// The answered exchanges in order, from the replay itself: each
    /// turn's question and the answer text it completed with.
    fn exchanges(&self) -> Vec<(String, String)> {
        let mut exchanges = Vec::new();
        let mut question: Option<(TurnId, String)> = None;
        let mut answer = String::new();
        for event in &self.events {
            match &event.event {
                synchord_protocol::SessionEventKind::TurnStarted { prompt, .. } => {
                    question = event.turn_id.clone().map(|turn| (turn, prompt.clone()));
                    answer.clear();
                }
                synchord_protocol::SessionEventKind::AgentMessageChunk { text } => {
                    if question
                        .as_ref()
                        .is_some_and(|(turn, _)| event.turn_id.as_ref() == Some(turn))
                    {
                        answer.push_str(text);
                    }
                }
                synchord_protocol::SessionEventKind::TurnCompleted {
                    status: TurnStatus::Completed,
                    ..
                } => {
                    if let Some((turn, asked)) = question.take()
                        && event.turn_id.as_ref() == Some(&turn)
                        && !answer.trim().is_empty()
                    {
                        exchanges.push((asked, std::mem::take(&mut answer)));
                    }
                }
                _ => {}
            }
        }
        exchanges
    }

    fn record(&self) -> crate::side_store::SideRecord {
        crate::side_store::SideRecord::new(
            self.parent.clone(),
            "muse",
            Some(self.native_id.clone()),
            self.snapshot.clone(),
            self.events.iter().cloned().collect(),
            self.omitted_through,
            self.exchanges(),
        )
    }

    fn restored(record: crate::side_store::SideRecord) -> Option<Self> {
        let native_id = record.native_id.clone()?;
        let bytes = record
            .events
            .iter()
            .map(|event| serde_json::to_vec(event).map_or(usize::MAX, |v| v.len()))
            .sum();
        Some(Self {
            native_id,
            parent: record.parent_session_id,
            snapshot: record.snapshot,
            events: record.events.into(),
            bytes,
            omitted_through: record.omitted_through,
            current_turn: None,
            approval_ids: HashSet::new(),
            question_ids: HashSet::new(),
            native_live: false,
        })
    }

    /// Record one side event in the view and the bounded replay.
    fn push(
        &mut self,
        turn_id: Option<TurnId>,
        kind: synchord_protocol::SessionEventKind,
    ) -> synchord_protocol::SessionEvent {
        let event = synchord_protocol::SessionEvent {
            session_id: self.snapshot.session_id.clone(),
            seq: self.snapshot.seq + 1,
            turn_id,
            event: kind,
        };
        self.snapshot.apply_event(&event);
        let excess = self.snapshot.turns.len().saturating_sub(SIDE_MAX_EVENTS);
        self.snapshot.turns.drain(..excess);
        self.bytes += serde_json::to_vec(&event).map_or(SIDE_MAX_BYTES + 1, |v| v.len());
        self.events.push_back(event.clone());
        while self.bytes > SIDE_MAX_BYTES || self.events.len() > SIDE_MAX_EVENTS {
            let Some(dropped) = self.events.pop_front() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(
                serde_json::to_vec(&dropped).map_or(SIDE_MAX_BYTES + 1, |v| v.len()),
            );
            self.omitted_through = dropped.seq;
        }
        event
    }
}

/// A retry restarts the run's live child; one 10 s after the previous
/// completed the new attempt in 3 s with no tool calls, while one 35 s
/// later re-ran fully (1.4.4, one run each). Repeats within
/// this long are refused, with words.
const RETRY_COOLDOWN: Duration = Duration::from_secs(30);

/// A resume drives a turn, so a repeat within this long is refused with
/// words rather than driving a second turn on the same run.
const RESUME_COOLDOWN: Duration = Duration::from_secs(30);

/// The host's Muse Code triplet, if its version carries one. The
/// version is `serverInfo/version` (`1.4.6`) or, when the handshake
/// omits it, the CLI's first `--version` line
/// (`Muse Code 1.4.6 (1.4.6-R6000.1)`): the first
/// `major.minor.patch` triplet wins.
fn host_triplet(version: &str) -> Option<(u64, u64, u64)> {
    version
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .find_map(|part| {
            let mut numbers = part.split('.');
            match (
                numbers.next(),
                numbers.next(),
                numbers.next(),
                numbers.next(),
            ) {
                (Some(major), Some(minor), Some(patch), None) => Some((
                    major.parse::<u64>().ok()?,
                    minor.parse::<u64>().ok()?,
                    patch.parse::<u64>().ok()?,
                )),
                _ => None,
            }
        })
}

/// Whether the host speaks `workflow/resume`: Muse Code 1.4.6 or newer
/// (absent from 1.4.4's schemas, present in 1.4.6's; 1.4.5 unmeasured,
/// so it refuses). Anything unparseable refuses: an unknown host is
/// not assumed to hold a resume.
fn host_supports_resume(version: &str) -> bool {
    host_triplet(version).is_some_and(|triplet| triplet >= (1, 4, 6))
}

pub(crate) const DIRECTORY_CHANGE_UNAVAILABLE: &str = "This Muse Code version does not support changing the working directory of an existing conversation.";

fn supports_directory_change(version: &str) -> bool {
    host_triplet(version).is_some_and(|triplet| triplet >= (1, 4, 24))
}

pub(crate) async fn check_directory_change() -> Result<(), String> {
    let launch = launch_for(AgentKind::Muse);
    if read_version(std::path::Path::new(&launch.command))
        .await
        .as_deref()
        .is_some_and(supports_directory_change)
    {
        Ok(())
    } else {
        Err(DIRECTORY_CHANGE_UNAVAILABLE.into())
    }
}

/// What a skill switches to: fully on, the middle state the call
/// spells `userInvocableOnly` (the CLI lists it `user-invocable-only`),
/// or off. What the middle state changes for the model is unmeasured.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SkillActivation {
    On,
    UserInvocableOnly,
    Off,
}

impl SkillActivation {
    fn as_msp(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::UserInvocableOnly => "userInvocableOnly",
            Self::Off => "off",
        }
    }
}

/// Why `workflow/childControl` refused a retry, in words: the run ended,
/// or moved on between the view and the send. `None` is any other error,
/// which the caller reports as the vendor's.
fn retry_refusal(error: &synchord_protocol::RpcTransportError) -> Option<String> {
    match crate::muse_msp_goal::rejection(error) {
        Some("missing_run" | "already_terminal") => Some("That workflow has ended.".to_owned()),
        Some("invalid_target" | "stale_attempt") => {
            Some("That workflow already moved on. Refresh the tasks and try again.".to_owned())
        }
        _ => None,
    }
}

/// Whether the vendor's refusal says the run ended: the name the
/// stalled mark goes by. The race that settles a resumed run
/// server-side leaves every later op refusing one of these.
fn run_ended(error: &synchord_protocol::RpcTransportError) -> bool {
    matches!(
        crate::muse_msp_goal::rejection(error),
        Some("missing_run" | "already_terminal")
    )
}

/// Whether a cancelled subagent was interrupted rather than stopped:
/// Muse's own summary of the ending says which (`attempt interrupted`
/// against `attempt stopped`), and the two take different ways back --
/// resume the first, reopen the second (measured on 1.4.8).
fn subagent_interrupted(task: &synchord_protocol::SessionTask) -> bool {
    task.status.as_deref() == Some("cancelled")
        && [task.error.as_deref(), task.summary.as_deref()]
            .into_iter()
            .flatten()
            .any(|text| text.contains("attempt interrupted"))
}

/// A closed subagent offers nothing more (`task.close`, 1.4.8): no
/// follow-up, resume, reopen or second close.
fn withdraw_closed(task: &mut synchord_protocol::SessionTask) {
    task.closable = false;
    task.accepts_messages = false;
    task.resumable = false;
    task.retryable = false;
    task.pausable = false;
}

/// Whether Muse answered that it holds no such session (`-32020`,
/// `sessionNotFound`).
fn session_not_found(error: &synchord_protocol::RpcTransportError) -> bool {
    matches!(
        error,
        synchord_protocol::RpcTransportError::Remote { code: -32020, .. }
    )
}

/// Nothing of Muse's to lose: no turn was ever taken and no native
/// origin is recorded. Such a conversation may start fresh where it now
/// lives when Muse no longer holds its first session (measured on
/// 1.4.24: an empty session resumed under another folder is refused
/// `sessionNotFound`, while one that has taken a turn resumes there).
fn never_used(identity: &SessionIdentity, root: &std::path::Path) -> bool {
    identity
        .restored_snapshot
        .as_ref()
        .is_some_and(|snapshot| snapshot.turns.is_empty())
        && crate::native_history::origin::read(root, &identity.session_id).is_none()
}

/// The `workflow/resume` refusals, in words. A host that misreports its
/// version still refuses cleanly when it holds no resume.
fn resume_refusal(error: &synchord_protocol::RpcTransportError) -> Option<String> {
    if matches!(
        error,
        synchord_protocol::RpcTransportError::Remote { code: -32601, .. }
    ) {
        return Some(
            "This host's Muse Code holds no resume: resuming a held workflow needs 1.4.6 or newer."
                .to_owned(),
        );
    }
    match crate::muse_msp_goal::rejection(error) {
        Some("missing_run" | "already_terminal") => Some("That workflow already ended.".to_owned()),
        _ => None,
    }
}

impl MuseMspSession {
    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_arguments)]
    pub async fn launch(
        desktop: RpcClient,
        desktop_tools: crate::desktop_tools::DesktopTools,
        workspace_path: AgentPath,
        model: Option<String>,
        reasoning_effort: Option<String>,
        permission_mode: Option<String>,
        contributor_choice: Option<bool>,
        identity: SessionIdentity,
        event_journal: EventJournal,
        team: Option<crate::team::LeadLaunch>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        if model.as_deref().is_some_and(str::is_empty) {
            return Err("Muse model cannot be empty".into());
        }
        if let Some(mode) = permission_mode.as_deref()
            && !muse_permission_mode(mode)
        {
            return Err(format!("unsupported Muse approval mode: {mode}").into());
        }
        // Checked before the host exists, the way the exec route checked it:
        // a combination the catalog contradicts never reaches a process. The
        // provider is not known until `session/start` answers, so the check
        // here is by model id alone; the effective model is re-checked below.
        let catalog = Arc::new(crate::muse_catalog::MuseCatalog::read());
        if let (Some(effort), Some(requested)) = (reasoning_effort.as_deref(), model.as_deref()) {
            validate_reasoning_effort(
                effort,
                Some(requested),
                catalog.efforts_for(None, requested),
            )?;
        }
        let launch = launch_for(AgentKind::Muse);
        let version = read_version(std::path::Path::new(&launch.command))
            .await
            .ok_or("Muse Code executable did not return a version")?;
        let directory_changed =
            crate::conversation_directory::was_changed(event_journal.root(), &identity.session_id);
        if directory_changed && !supports_directory_change(&version) {
            return Err(DIRECTORY_CHANGE_UNAVAILABLE.into());
        }

        // A run evaluator is held by the host, not by its prompt (measured
        // on 1.4.7): writes and shell off
        // for the host's whole life, web and workflow host settings off,
        // the native `:read-only` profile and `denyUnmatched` on the wire.
        // The flags alone still served web search, so the settings are
        // part of the restriction, not decoration.
        let run_reader = crate::runs::readonly::journal(&event_journal);
        let desired = if run_reader {
            "denyUnmatched".to_owned()
        } else {
            desired_permission_mode(
                permission_mode.as_deref(),
                identity.restored_snapshot.as_ref(),
            )
        };
        let (wire_mode, sandboxed) = if run_reader {
            ("denyUnmatched", true)
        } else {
            host_posture(&desired)
        };
        let restrictions = crate::session_tool_restrictions::read(
            event_journal.root(),
            &identity.session_id,
            AgentKind::Muse,
        )?;
        if restrictions.sandbox_network.is_some() && !sandboxed {
            return Err(crate::session_tool_restrictions::MUSE_SANDBOX_REQUIRED.into());
        }
        let chosen_model = model.clone().or_else(|| {
            identity
                .native_session_id
                .is_some()
                .then(|| restored_model(identity.restored_snapshot.as_ref()))
                .flatten()
        });
        // The contributor switch is chosen when the conversation starts
        // (`SessionStartChoices.contributor`): a later switch would hand
        // the earlier history to the contributor side on resume (measured
        // on 1.4.24 in an isolated home: a resumed session's snapshot
        // carries every earlier turn into the new host). An explicit
        // choice wins over the model named; without one, a `-contributor`
        // id from an older conversation still names its kind, and no
        // model at all leaves the choice to Muse's own setting.
        let contributor_mode = if run_reader {
            None
        } else if let Some(on) = contributor_choice {
            if !offers_contributor_override(&version) {
                return Err(
                    "This version of Muse Code cannot hold a contributor choice for one conversation; Muse Code 1.4.8 or later can."
                        .into(),
                );
            }
            Some(on)
        } else {
            contributor_override(&version, chosen_model.as_deref())
        };
        let contributor = contributor_mode == Some(true);
        let mut host = Command::new(&launch.command);
        host.env("MUSE_NO_AUTO_UPDATE", "1").arg("serve");
        if let Some(on) = contributor_mode {
            host.args(["--contributor-mode", if on { "on" } else { "off" }]);
        }
        if run_reader {
            // The person's plugins, skills and session store live in the
            // data home; an evaluator gets a scratch one, so an approved
            // plugin hook cannot fire in it (measured on 1.4.7). Sign-in
            // and settings live in the config home and are untouched. One
            // of its own, emptied when its conversation starts, so nothing
            // another put in a shared one loads in it (an installed plugin
            // lists in the data home's `plugins/installed.json`; its hooks'
            // trust is in the config home, measured on 1.4.24).
            let data_home = crate::runs::readonly::muse_data_home(std::path::Path::new(
                workspace_path.as_str(),
            ));
            if identity.native_session_id.is_none() {
                crate::runs::readonly::fresh_muse_data_home(&data_home)
                    .map_err(|e| format!("The evaluator's Muse Code data home: {e}"))?;
            } else {
                std::fs::create_dir_all(&data_home)
                    .map_err(|e| format!("The evaluator's Muse Code data home: {e}"))?;
            }
            host.env("XDG_DATA_HOME", data_home);
        }
        if !sandboxed {
            // `muse --yolo` for this host: `serve` takes the sandbox and
            // workspace trust as flags, and approval on the wire below.
            host.args(["--disable-sandbox", crate::muse_cli::TRUST_WORKSPACE]);
        } else if run_reader {
            host.args([
                "--disable-write",
                "--disable-shell",
                "-c",
                "tools.web_search.mode=\"off\"",
                "-c",
                "tools.web_fetch.enabled=false",
                "-c",
                "run.workflow_trigger_mode=\"off\"",
            ]);
        }
        if !run_reader {
            host.args(crate::session_tool_restrictions::muse_args(&restrictions));
        }
        let mut child = crate::process_tree::spawn_child(
            host.current_dir(workspace_path.as_str())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true),
        )
        .map_err(|error| format!("failed to start `muse serve`: {error}"))?;
        let stdin = child.stdin.take().ok_or("muse serve stdin was not piped")?;
        let stdout = child
            .stdout
            .take()
            .ok_or("muse serve stdout was not piped")?;
        let stderr = child
            .stderr
            .take()
            .ok_or("muse serve stderr was not piped")?;
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                eprintln!("[muse msp] {line}");
            }
        });
        let child = Arc::new(Mutex::new(child));
        let (msp, inbox) = connect_rpc(stdout, stdin);

        // SS1.4.1: the client name is a machine identifier, not a display name.
        // A hyphen is refused, which is why this is not the product name.
        // `sessionMcp` lets a session be given MCP servers of its own.
        // `userShell` runs the person's `!command` in the workspace (SS3.9).
        // `feedback` alone takes a confirmed `/feedback` submit: without it
        // 1.4.24 refuses the call itself, after the person has confirmed.
        let mut hello =
            json!({"clientInfo": {"name": "synchord", "version": env!("CARGO_PKG_VERSION")}});
        let mut requested = vec!["userShell", "feedback"];
        if run_reader {
            // No shell lane and no session MCP for an evaluator.
            requested.clear();
        } else if desktop_tools.any() || team.as_ref().is_some_and(|team| team.enabled) {
            requested.push("sessionMcp");
        }
        // The experimental surface too: `permissionProfile/list` and
        // `session/setPermissionProfile` refuse without it (1.4.8), and
        // the session host is the connection that changes profiles live.
        hello["capabilities"] =
            json!({"requestedCapabilities": requested, "experimentalApi": true});
        let initialized = timeout(Duration::from_secs(20), msp.call("initialize", hello))
            .await
            .map_err(|_| "MSP initialize timed out")??;
        if restrictions.sandbox_network.is_some()
            && initialized["sandboxAvailability"] != "available"
        {
            return Err(
                "Muse Code could not confirm that its sandbox network setting is available.".into(),
            );
        }
        let wire = initialized
            .pointer("/schema/version")
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or("MSP initialize omitted its schema version")?;
        if wire != MSP_SCHEMA_VERSION {
            return Err(format!(
                "Muse serves MSP envelope v{wire}; Synchord speaks v{MSP_SCHEMA_VERSION}"
            )
            .into());
        }
        // SS1.4.2: until this lands, every command answers `notInitialized`.
        msp.notify("initialized", json!({}))
            .await
            .map_err(|error| format!("MSP handshake could not be closed: {error}"))?;

        let host_version = initialized
            .pointer("/serverInfo/version")
            .and_then(Value::as_str)
            .unwrap_or(&version)
            .to_owned();
        // Whether this host can enforce its sandbox at all, and why not:
        // a host property the interface must be able to say beside the
        // approval mode (see `sandbox_note`). Absent reads as unknown.
        let sandbox_note = sandbox_note(
            initialized
                .get("sandboxAvailability")
                .and_then(Value::as_str),
            initialized
                .get("sandboxUnavailableReason")
                .and_then(Value::as_str),
            initialized.get("platformOs").and_then(Value::as_str),
        );
        // Only a host that granted it takes a session's own servers.
        let session_mcp = initialized["grantedCapabilities"]
            .as_array()
            .is_some_and(|granted| granted.iter().any(|name| name == "sessionMcp"));
        let user_shell = initialized["grantedCapabilities"]
            .as_array()
            .is_some_and(|granted| granted.iter().any(|name| name == "userShell"));
        let feedback = initialized["grantedCapabilities"]
            .as_array()
            .is_some_and(|granted| granted.iter().any(|name| name == "feedback"));
        let desktop_mcp = if session_mcp {
            crate::desktop_mcp::DesktopMcp::start(
                desktop.clone(),
                AgentKind::Muse,
                identity.session_id.clone(),
                event_journal.clone(),
                desktop_tools,
            )
            .await?
        } else {
            None
        };
        let team = if session_mcp {
            crate::team::mcp::TeamMcp::for_lead(team).await?
        } else {
            None
        };
        let mut servers = desktop_mcp
            .as_ref()
            .map(crate::desktop_mcp::DesktopMcp::msp_servers)
            .unwrap_or_default();
        if let Some(team) = &team {
            servers.insert(crate::team::TOOL.to_owned(), team.msp_config());
        }
        let config = (!servers.is_empty()).then(|| json!({"mcpServers": servers}));
        let journal_root = event_journal.root().to_path_buf();
        // The roots this launch names, the workspace first. A resumed
        // session is told the current set again with its next turn,
        // whatever it holds: Muse Code resumes with the latest set it
        // recorded, so a folder taken away since -- with no turn to say
        // so -- would otherwise stay with it (1.4.24, measured).
        let stored_roots = {
            let mut roots = workspace_roots(
                workspace_path.as_str(),
                &crate::session_directories::read(event_journal.root(), &identity.session_id),
            );
            if roots.is_empty() {
                roots.push(workspace_path.as_str().into());
            }
            roots
        };
        let resume_names_roots = identity.native_session_id.is_some();
        let session = Self {
            inputs: crate::user_input::Inputs::default(),
            announced_inputs: Arc::new(Mutex::new(std::collections::VecDeque::new())),
            late_tools: Arc::new(Mutex::new(Vec::new())),
            task_notice: Arc::new(std::sync::Mutex::new(None)),
            notices: Arc::default(),
            stored_outputs: Arc::default(),
            subagents: Arc::new(Mutex::new(Err(
                "Muse session has not started yet".to_owned()
            ))),
            workflow_children: Arc::default(),
            retried_workflows: Arc::default(),
            resumed_workflows: Arc::default(),
            side: Arc::default(),
            profiles: Arc::new(Vec::new()),
            permission_profile: Arc::default(),
            closed_subagents: Arc::default(),
            read_results: Arc::default(),
            agent: AgentImplementation {
                id: AgentKind::Muse,
                name: launch.name.to_owned(),
                version: host_version,
                protocol_version: wire,
            },
            // Replaced below, once `session/start` has said which session
            // this is. It exists only so the struct can be built before the
            // call that needs `self.msp`.
            snapshot: Arc::new(Mutex::new(crate::session::initial_session_snapshot(
                &identity,
                workspace_path.clone(),
                Vec::new(),
                Vec::new(),
                crate::session::SessionCapabilities::default(),
            ))),
            event_delivery: Arc::new(Mutex::new(())),
            current_turn: Arc::new(Mutex::new(None)),
            turn_model: Arc::default(),
            begun_by_muse: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            cancel_requested: Arc::new(Mutex::new(None)),
            msp,
            child,
            closing: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            desktop,
            msp_session_id: Arc::from(""),
            reasoning_effort: Arc::new(Mutex::new(reasoning_effort)),
            catalog,
            provider: Arc::new(Mutex::new(None)),
            model: Arc::new(Mutex::new(model.clone())),
            approval_mode: Arc::new(Mutex::new(String::new())),
            contributor,
            contributor_mode,
            sandboxed,
            sandbox_note,
            user_shell,
            feedback,
            shell_turn: Arc::default(),
            available_models: Arc::new(Vec::new()),
            model_words: Arc::new(Vec::new()),
            listed_efforts: Arc::new(HashMap::new()),
            usage: Arc::new(Mutex::new(synchord_protocol::SessionQuota::default())),
            pending_approvals: Arc::new(Mutex::new(std::collections::HashMap::new())),
            settled_orphans: Arc::default(),
            native_queued: Arc::default(),
            live_view_lost: Arc::default(),
            workspace_roots: Arc::new(Mutex::new(stored_roots)),
            // A resumed session is given its roots with its next turn.
            roots_pending: Arc::new(std::sync::atomic::AtomicBool::new(resume_names_roots)),
            roots_changed: Arc::default(),
            command: Arc::new(launch.command.clone()),
            event_journal: event_journal.with_file_diffs(),
            desktop_mcp,
            team,
        };

        // `session/start` returns the session under a `session` object rather
        // than at the top level, and mints the id itself -- unlike `muse exec`,
        // which takes one. A restored identity is resumed instead.
        // Muse folds the whole record to resume it: 17 to 30 s and more for a
        // conversation of 100 MB on 1.4.6, past the 30 s this
        // waited, which refused the reopen.
        let launch_roots = session.workspace_roots.lock().await.clone();
        let fresh_params = || {
            let mut params = json!({
                "commandId": command_id(),
                "workspaceRoot": workspace_path.as_str(),
                "modelId": model.as_deref().map(|model| wire_model(model, contributor)),
            });
            if run_reader {
                params["permissionProfile"] = json!(":read-only");
            }
            if let Some(config) = &config {
                params["config"] = config.clone();
            }
            if let Some(roots) = present_roots(&launch_roots) {
                params["workspaceRoots"] = json!(roots);
            }
            params
        };
        let attempted = timeout(
            Duration::from_secs(if identity.native_session_id.is_some() { 180 } else { 30 }),
            match identity.native_session_id.as_deref() {
                // The folded state rather than the item list: it carries the
                // goal, which the list does not, and nothing here reads the
                // items -- the conversation is this journal's.
                Some(existing) => {
                    let mut params = json!({"commandId": command_id(), "sessionId": existing, "history": "snapshot"});
                    if let Some(config) = &config {
                        params["config"] = config.clone();
                    }
                    if directory_changed {
                        // Experimental on 1.4.24. The resume must bind the
                        // roots before the person can run a shell command.
                        params["workspaceRoot"] = json!(workspace_path.as_str());
                        let roots = present_roots(&launch_roots).unwrap_or_else(|| {
                            vec![canonical_path(workspace_path.as_str())]
                        });
                        params["workspaceRoots"] = json!(roots);
                    }
                    session.msp.call("session/resume", params)
                }
                None => session.msp.call("session/start", fresh_params()),
            },
        )
        .await
        .map_err(|_| "MSP session start timed out")?;
        // An empty conversation Muse no longer holds (an empty session
        // resumed under another folder, above) starts fresh where it now
        // lives: no turn was taken and no native origin is recorded, so
        // nothing is substituted.
        let (started, replaced_empty) = match attempted {
            Ok(started) => (started, false),
            Err(error)
                if identity.native_session_id.is_some()
                    && session_not_found(&error)
                    && never_used(&identity, &journal_root) =>
            {
                let started = timeout(
                    Duration::from_secs(30),
                    session.msp.call("session/start", fresh_params()),
                )
                .await
                .map_err(|_| "MSP session start timed out")??;
                (started, true)
            }
            Err(error) => return Err(error.into()),
        };
        let msp_session_id = started
            .pointer("/session/sessionId")
            .and_then(Value::as_str)
            .ok_or("MSP session start returned no session id")?
            .to_owned();
        if !replaced_empty
            && identity
                .native_session_id
                .as_deref()
                .is_some_and(|expected| expected != msp_session_id)
        {
            return Err(
                "Muse Code resumed a different native session; the original identity was preserved"
                    .into(),
            );
        }
        // A turn running under another client is a genuine conflict. Pending
        // requests alone are orphans of a dead host -- the lease this resume
        // just took proves no other host holds them -- and are reconciled
        // below instead of refusing the reopen.
        if identity.native_session_id.is_some()
            && started
                .pointer("/session/activeTurnId")
                .is_some_and(|value| !value.is_null())
        {
            return Err("The native Muse Code conversation is busy in another client; finish its turn there before reopening".into());
        }
        let resume_has_pending = identity.native_session_id.is_some()
            && started
                .get("pendingRequests")
                .and_then(Value::as_array)
                .is_some_and(|items| !items.is_empty());

        // Both are read back rather than assumed: `session/resume` returns the
        // session as it already is, and a resumed session's model and approval
        // mode are whatever earlier commands left, not what this launch asked
        // for.
        let mut effective_model = started
            .pointer("/session/modelId")
            .and_then(Value::as_str)
            .map(|model| shown_model(model, contributor))
            .or(model.clone());
        let view_lost = identity
            .native_session_id
            .is_some()
            .then(|| live_view_unavailable(&started))
            .flatten();
        let provider = started
            .pointer("/session/providerId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let approval_mode = started
            .pointer("/session/approvalMode/mode")
            .and_then(Value::as_str)
            .unwrap_or("promptUnmatched")
            .to_owned();
        // Present only when Muse served its folded state: a history budget
        // can downgrade that to none, and then the journal's goal stands.
        let resumed_goal = started
            .pointer("/history/snapshot/state")
            .and_then(|state| state.get("goal"))
            .map(crate::muse_msp_goal::muse_goal);

        let mut session = session;
        session.msp_session_id = Arc::from(msp_session_id.as_str());
        *session.live_view_lost.lock().await = view_lost.clone();
        // 1.4.6 reports a resumed session's model as the one it started on,
        // not the one chosen since (a conversation set to
        // muse-spark-1.3-contributor came back on muse-spark-1.3 and ran a
        // turn on it). The conversation's own choice is restored, as its
        // effort is; one the host refuses leaves Muse's.
        let reapply_model = crate::turn_model::recover_on_open(identity.restored_snapshot.as_ref());
        if identity.native_session_id.is_some()
            && let Some(wanted) = model
                .clone()
                .or_else(|| restored_model(identity.restored_snapshot.as_ref()))
            && (reapply_model || effective_model.as_deref() != Some(wanted.as_str()))
        {
            match session.set_native_model(&wanted).await {
                Ok(()) => effective_model = Some(wanted),
                Err(error) if reapply_model => {
                    return Err(format!(
                        "Muse Code could not restore the conversation model to {wanted}: {error}"
                    )
                    .into());
                }
                Err(_) => {}
            }
        }
        let subagents = crate::muse_msp_subagents::load(
            session.event_journal.root(),
            &identity.session_id,
            msp_session_id.as_str(),
        );
        // Owner-closed children stay closed across a restart of the
        // service: their ids ride the subagent record just loaded.
        if let Ok(views) = &subagents {
            *session.closed_subagents.lock().await = views.closed_ids().iter().cloned().collect();
        }
        *session.subagents.lock().await = subagents;
        *session.provider.lock().await = provider.clone();
        // A catalog is a convenience, not a precondition: `model/list` is
        // documented to return an empty list on a build with no bundled models,
        // and a session whose model cannot be listed still runs. Asked before
        // the effort is validated, so the host's own rows (`variants`,
        // 1.4.7) judge it where they name the model.
        let listed_value = session
            .msp
            .call("model/list", json!({"sessionId": msp_session_id}))
            .await
            .ok();
        session.listed_efforts = Arc::new(
            listed_value
                .as_ref()
                .map(listed_efforts)
                .unwrap_or_default(),
        );
        // Validate the model the host actually resolved before applying the
        // requested effort. A refusal must reach the caller before any turn.
        let reported = effective_model
            .as_deref()
            .and_then(|model| session.reported_efforts(provider.as_deref(), model));
        let requested = session.reasoning_effort.lock().await.clone();
        if let Some(effort) = requested.as_deref() {
            validate_reasoning_effort(effort, effective_model.as_deref(), reported.as_deref())?;
            send_reasoning_effort(&session.msp, &session.msp_session_id, effort).await?;
        } else if let Some(effort) = restored_reasoning_effort(identity.restored_snapshot.as_ref())
        {
            // `session/resume` replays the session's model and approval mode
            // but carries no standing effort (measured on 1.4.4), so a
            // reopen or host restart restores the conversation's own
            // selection instead of silently dropping it. Best-effort: a
            // tier the effective model no longer reports, or one the host
            // refuses, leaves the session on Muse's default rather than
            // failing the reopen.
            if validate_reasoning_effort(&effort, effective_model.as_deref(), reported.as_deref())
                .is_ok()
                && send_reasoning_effort(&session.msp, &session.msp_session_id, &effort)
                    .await
                    .is_ok()
            {
                *session.reasoning_effort.lock().await = Some(effort);
            }
        }
        let mut listed = listed_value.as_ref().map(listed_models).unwrap_or_default();
        if listed.is_empty() {
            // 1.4.15's hosts answer `model/list` from the bundled catalog
            // alone, which carries no rows even signed in (measured live:
            // source "bundledCatalog", zero models), so the menu would
            // offer nothing. The cached provider catalog the launch menu
            // already trusts names the same models; offer those instead.
            // A machine with no cached catalog keeps the empty menu.
            listed = catalog_models(&session.catalog);
        }
        if contributor {
            // Its own kind only: changing kind needs another host.
            listed = contributor_models(&listed, &session.catalog);
        }
        let mut seen = std::collections::HashSet::new();
        listed.retain(|model| seen.insert(model.id.clone()));
        session.available_models = Arc::new(listed.iter().map(|model| model.id.clone()).collect());
        session.model_words = Arc::new(listed);
        *session.model.lock().await = effective_model.clone();
        let approval_mode = if approval_mode == wire_mode {
            approval_mode
        } else {
            set_approval_mode(&session.msp, &session.msp_session_id, wire_mode).await?
        };
        *session.approval_mode.lock().await = approval_mode.clone();
        // The profile catalog and the committed profile the session
        // already runs on (experimental, 1.4.8): a convenience beside
        // the approval mode, never a precondition. A host that does not
        // serve them leaves both empty and no profile control is offered.
        if let Ok(listed) = session
            .msp
            .call(
                "permissionProfile/list",
                json!({"sessionId": session.msp_session_id.as_ref()}),
            )
            .await
        {
            session.profiles = Arc::new(profile_rows(&listed));
        }
        *session.permission_profile.lock().await = started
            .pointer("/session/permissionState/profileId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        // An evaluator's conversation is read once and never gone back in.
        let rewinds = !run_reader && session.host_rewinds().await;
        let mut commands = msp_commands();
        if rewinds {
            commands.push(rewind_command());
        }
        let config_options = session.config_options().await;
        session.snapshot = Arc::new(Mutex::new(crate::session::initial_session_snapshot(
            &identity,
            workspace_path,
            config_options,
            commands,
            // The host advertises no capability handshake for steering; MSP
            // defines `turn/steer` in the method table itself, so a session on
            // this transport always has it.
            // `turn/start` takes `image` input parts (SS3.2).
            crate::session::SessionCapabilities {
                accepts_image_prompts: true,
                image_input_supported: Some(true),
                file_input_media_types: &[],
                accepts_turn_steering: true,
                rewinds_conversation: rewinds,
                rewinds_files_with_conversation: false,
            },
        )));
        if let Some(servers) = &session.desktop_mcp {
            servers
                .attach(session.snapshot.clone(), session.event_delivery.clone())
                .await;
        }
        // Journaled from the start rather than first at a turn's checkpoint,
        // so a conversation closed before its first turn reopens in the mode
        // it had -- its sandbox included -- instead of a fallback.
        session.publish_config_options().await;
        if view_lost.is_some() {
            session.close_for_lost_view(None).await;
        }
        // Muse's own record, which can have moved on since this journal last
        // saw it: a step that finished the goal, or another client's change.
        if let Some(goal) = resumed_goal {
            session.goal_reported(goal).await;
        }
        // Before the inbox starts, so the resume's re-issued requests --
        // buffered and read right after -- find their ids already settled.
        if resume_has_pending {
            session.reconcile_pending().await;
        }
        tokio::spawn(run_msp_inbox(session.clone(), inbox));
        let reader = session.clone();
        tokio::spawn(async move { reader.read_usage(false).await });
        Ok(session)
    }
}

impl MuseMspSession {
    pub async fn id(&self) -> synchord_protocol::SessionId {
        self.snapshot.lock().await.session_id.clone()
    }

    pub fn agent(&self) -> AgentImplementation {
        self.agent.clone()
    }

    pub fn native_session_id(&self) -> &str {
        &self.msp_session_id
    }

    /// Muse's own name or derived title for this conversation, read
    /// lease-free with `session/read` (1.4.6): the
    /// durable `name` (`session/rename`'s value) wins as the person's,
    /// the derived `title` (the first prompt, verbatim) is derived.
    /// `session/list` rows omit both until Muse's index settles, so the
    /// folded read is the reliable source.
    pub(crate) async fn native_title(
        &self,
    ) -> Result<Option<(String, synchord_protocol::SessionTitleSource)>, String> {
        let result = timeout(
            Duration::from_secs(5),
            self.msp.call(
                "session/read",
                json!({"sessionId": self.msp_session_id.as_ref(), "excludeItems": true}),
            ),
        )
        .await
        .map_err(|_| "Muse Code title read timed out".to_owned())?
        .map_err(|error| error.to_string())?;
        if result.pointer("/session/sessionId").and_then(Value::as_str)
            != Some(self.msp_session_id.as_ref())
        {
            return Err("Muse Code returned a different title owner".into());
        }
        let native = self.msp_session_id.to_string();
        tokio::task::spawn_blocking(move || {
            muse_native_title(&result, |name| name_is_automatic(&native, name))
        })
        .await
        .map_err(|error| error.to_string())
    }

    pub(crate) async fn extension_commands(&self) -> synchord_protocol::ExtensionSection {
        crate::agent_extensions::muse_commands(&self.msp, &self.msp_session_id).await
    }

    /// The side's two identities (native, Synchord), when one is open.
    pub(crate) async fn side_ids(&self) -> Option<(String, SessionId)> {
        self.side
            .lock()
            .await
            .as_ref()
            .map(|side| (side.native_id.clone(), side.snapshot.session_id.clone()))
    }

    /// Record a side event and hand it to the desktop apart from the
    /// conversation's own events (`session.sideEvent`), as Codex's sides do.
    pub(crate) async fn emit_side(
        &self,
        turn_id: Option<TurnId>,
        kind: synchord_protocol::SessionEventKind,
    ) {
        let settled = matches!(
            kind,
            synchord_protocol::SessionEventKind::TurnCompleted { .. }
        );
        let (parent, event) = {
            let mut slot = self.side.lock().await;
            let Some(side) = slot.as_mut() else { return };
            let parent = side.parent.clone();
            let event = side.push(turn_id, kind);
            (parent, event)
        };
        if settled {
            self.persist_side().await;
        }
        let _ = self
            .desktop
            .notify(
                "session.sideEvent",
                serde_json::to_value(synchord_protocol::SideConversationEventNotification {
                    parent_session_id: parent,
                    event,
                })
                .expect("side event serializes"),
            )
            .await;
    }

    /// A turn Muse began in the side itself (a background task's end):
    /// adopted as a side turn of its own, as the parent's are.
    pub(crate) async fn side_turn_started(&self, native: &str) {
        let Ok(turn_id) = TurnId::parse(native) else {
            return;
        };
        let (parent, event) = {
            let mut slot = self.side.lock().await;
            let Some(side) = slot.as_mut() else { return };
            if side.current_turn.is_some() {
                return;
            }
            side.current_turn = Some(turn_id.clone());
            let parent = side.parent.clone();
            let event = side.push(
                Some(turn_id),
                synchord_protocol::SessionEventKind::TurnStarted {
                    prompt: String::new(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    skill: None,
                    origin: Some(synchord_protocol::TurnOrigin::Agent),
                },
            );
            (parent, event)
        };
        let _ = self
            .desktop
            .notify(
                "session.sideEvent",
                serde_json::to_value(synchord_protocol::SideConversationEventNotification {
                    parent_session_id: parent,
                    event,
                })
                .expect("side event serializes"),
            )
            .await;
    }

    /// The side's running turn, when one runs.
    pub(crate) async fn side_current_turn(&self) -> Option<TurnId> {
        self.side
            .lock()
            .await
            .as_ref()
            .and_then(|side| side.current_turn.clone())
    }

    /// Clear the side's running turn at its end. False when it was not
    /// the running one.
    pub(crate) async fn side_turn_ended(&self, turn_id: &TurnId) -> bool {
        let mut slot = self.side.lock().await;
        let Some(side) = slot.as_mut() else {
            return false;
        };
        if side.current_turn.as_ref() == Some(turn_id) {
            side.current_turn = None;
            true
        } else {
            false
        }
    }

    /// Saves the held side with its parent. A failed save is logged,
    /// never fatal: the next settled side turn saves again.
    async fn persist_side(&self) {
        let record = {
            let slot = self.side.lock().await;
            slot.as_ref().map(|side| side.record())
        };
        if let Some(record) = record
            && let Err(error) = crate::side_store::save(self.event_journal.root(), &record)
        {
            eprintln!("agentd: could not save a Muse Code side conversation: {error}");
        }
    }

    /// Restores the parent's saved side into its empty slot, when Muse
    /// still names it. Its native session resumes lazily on next ask.
    async fn hydrate_side(&self) {
        let mut slot = self.side.lock().await;
        if slot.is_some() {
            return;
        }
        let parent = self.event_journal.session_id().clone();
        let Some(record) = crate::side_store::load(self.event_journal.root(), &parent)
            .filter(|record| record.agent == "muse")
        else {
            return;
        };
        *slot = MuseSide::restored(record);
    }

    /// Opens a fresh native side of this parent (`session/sideChat`).
    async fn open_native_side(&self) -> Result<String, String> {
        let opened = self
            .msp
            .call(
                "session/sideChat",
                json!({
                    "commandId": command_id(),
                    "sessionId": self.msp_session_id.as_ref(),
                }),
            )
            .await
            .map_err(|error| format!("Muse Code could not open a side conversation: {error}"))?;
        let native = opened
            .pointer("/session/sessionId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && *id != self.msp_session_id.as_ref())
            .ok_or("Muse Code did not return a separate side session")?
            .to_owned();
        if opened
            .pointer("/session/sideFrom/sessionId")
            .and_then(Value::as_str)
            != Some(self.msp_session_id.as_ref())
        {
            return Err("Muse Code did not confirm a side of this parent.".to_owned());
        }
        Ok(native)
    }

    /// Gives a native side the parent's model, approval mode and profile,
    /// as `open_side` has since 1.4.8 (a side opens on Muse's defaults).
    async fn configure_native_side(&self, native: &str) -> Result<(), String> {
        if let Some(model) = self.model.lock().await.clone() {
            self.msp
                .call(
                    "session/setModel",
                    json!({
                        "commandId": command_id(),
                        "sessionId": native,
                        "model": {"modelId": wire_model(&model, self.contributor)},
                    }),
                )
                .await
                .map_err(|error| format!("Muse Code did not set the side model: {error}"))?;
        }
        let mode = self.approval_mode.lock().await.clone();
        if !mode.is_empty() {
            self.msp
                .call(
                    "session/setApprovalMode",
                    json!({
                        "commandId": command_id(),
                        "sessionId": native,
                        "mode": mode,
                    }),
                )
                .await
                .map_err(|error| {
                    format!("Muse Code did not set the side approval mode: {error}")
                })?;
        }
        if let Some(profile) = self.permission_profile.lock().await.clone() {
            self.msp
                .call(
                    "session/setPermissionProfile",
                    json!({
                        "commandId": command_id(),
                        "sessionId": native,
                        "profileId": profile,
                    }),
                )
                .await
                .map_err(|error| {
                    format!("Muse Code did not set the side permission profile: {error}")
                })?;
        }
        Ok(())
    }

    /// Makes the held side's native session live on this host: resumed
    /// where Muse still has it (its side sessions are durable in its own
    /// store). One Muse no longer has is refused, never replaced: a fresh
    /// native side under this side's name would be another conversation
    /// passed off as it (say so, never swap in a new one
    /// quietly). Its saved transcript stays, listed and readable, to delete.
    async fn ensure_side_native_live(&self) -> Result<(), String> {
        let (native, live) = {
            let slot = self.side.lock().await;
            let side = slot.as_ref().ok_or_else(Self::side_error_closed)?;
            (side.native_id.clone(), side.native_live)
        };
        if live {
            return Ok(());
        }
        let resumed = self
            .msp
            .call(
                "session/resume",
                json!({
                    "commandId": command_id(),
                    "sessionId": native,
                    "history": "snapshot",
                }),
            )
            .await;
        let resumed_here = matches!(
            &resumed,
            Ok(value) if value.pointer("/session/sessionId").and_then(Value::as_str)
                == Some(native.as_str())
        );
        if resumed_here {
            let mut slot = self.side.lock().await;
            if let Some(side) = slot.as_mut() {
                side.native_live = true;
            }
            return Ok(());
        }
        Err(Self::side_error_native_gone())
    }

    /// A saved side reopened (`session.side.reopen`): its native session is
    /// resumed now, so one Muse no longer has is said at once, not at the
    /// next question.
    pub(crate) async fn resume_saved_side(&self) -> Result<(), String> {
        self.ensure_side_native_live().await
    }

    /// The side open now, for a desktop that reloaded. Never wakes anything.
    pub(crate) async fn current_side(
        &self,
    ) -> Result<Option<synchord_protocol::SideConversation>, String> {
        if self.closing.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(None);
        }
        self.hydrate_side().await;
        Ok(self.side.lock().await.as_ref().map(|side| side.view(0)))
    }

    fn side_error_closed() -> String {
        "This side conversation has closed or was lost when agentd restarted.".to_owned()
    }

    fn side_error_native_gone() -> String {
        "Muse Code no longer has this side's native session. Its saved transcript was retained; no new side was opened in its place. Delete it, or open a new side.".to_owned()
    }

    fn side_error_foreign() -> String {
        "The side conversation does not belong to this parent or has been replaced.".to_owned()
    }

    /// Open the side (`session/sideChat`, measured on 1.4.8): a second
    /// durable native session beside the live one, with `sideFrom`
    /// provenance and the parent's history folded in. It opens on Muse's
    /// default model, so the parent's model and approval mode are applied
    /// before any question is asked in it.
    pub(crate) async fn open_side(
        &self,
        prompt: Option<String>,
    ) -> Result<(synchord_protocol::SideConversation, Option<TurnId>), String> {
        if let Some(prompt) = &prompt {
            crate::side_questions::validate_question(prompt)?;
        }
        if crate::runs::readonly::journal(&self.event_journal) {
            return Err(
                "Side conversations are unavailable in a read-only run evaluator conversation."
                    .to_owned(),
            );
        }
        if self.closing.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("The parent conversation is no longer running.".to_owned());
        }
        self.hydrate_side().await;
        {
            let slot = self.side.lock().await;
            if slot.is_some() {
                return Err(
                    "This parent already has a side conversation; close it before opening another."
                        .to_owned(),
                );
            }
        }
        let native = self.open_native_side().await?;
        let parent = self.snapshot.lock().await.clone();
        let side_id = SessionId::new();
        {
            let mut slot = self.side.lock().await;
            if slot.is_some() {
                return Err(
                    "This parent already has a side conversation; close it before opening another."
                        .to_owned(),
                );
            }
            *slot = Some(MuseSide {
                native_id: native.clone(),
                parent: parent.session_id.clone(),
                snapshot: SessionSnapshot {
                    session_id: side_id.clone(),
                    workspace_root: parent.workspace_root.clone(),
                    workspace_path: parent.workspace_path.clone(),
                    transport: parent.transport,
                    seq: 0,
                    runtime: synchord_protocol::SessionRuntimeState::Ready,
                    config_options: parent.config_options.clone(),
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
                },
                events: std::collections::VecDeque::new(),
                bytes: 0,
                omitted_through: 0,
                current_turn: None,
                approval_ids: HashSet::new(),
                question_ids: HashSet::new(),
                native_live: true,
            });
        }
        // The side opens on Muse's own defaults (measured on 1.4.8: the
        // host's default model, `onRequest`): give it the parent's model
        // and approval mode, as a fork keeps its parent's selections.
        if let Err(error) = self.configure_native_side(&native).await {
            let _ = self.close_side(&side_id).await;
            return Err(error);
        }
        self.persist_side().await;
        let turn = match prompt {
            Some(prompt) => Some(self.start_side_turn(&side_id, prompt).await?),
            None => None,
        };
        let view = self.read_side(&side_id, 0).await?;
        Ok((view, turn))
    }

    /// The side named `id`, as seen after `after`.
    pub(crate) async fn read_side(
        &self,
        id: &SessionId,
        after: u64,
    ) -> Result<synchord_protocol::SideConversation, String> {
        self.hydrate_side().await;
        let slot = self.side.lock().await;
        let side = slot.as_ref().ok_or_else(Self::side_error_closed)?;
        if side.snapshot.session_id != *id {
            return Err(Self::side_error_foreign());
        }
        Ok(side.view(after))
    }

    /// Ask in the side: a `turn/start` on its native session, carrying the
    /// parent's standing effort as its own turns do.
    pub(crate) async fn start_side_turn(
        &self,
        id: &SessionId,
        prompt: String,
    ) -> Result<TurnId, String> {
        crate::side_questions::validate_question(&prompt)?;
        if self.closing.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("This side conversation has closed.".to_owned());
        }
        self.hydrate_side().await;
        {
            let slot = self.side.lock().await;
            let side = slot.as_ref().ok_or_else(Self::side_error_closed)?;
            if side.snapshot.session_id != *id {
                return Err(Self::side_error_foreign());
            }
            if side.current_turn.is_some() {
                return Err("Wait for the answer, or stop it, before asking again.".to_owned());
            }
        }
        // A side restored with its parent resumes its native session (or
        // a recreated one) before it is asked in again.
        self.ensure_side_native_live().await?;
        let mut slot = self.side.lock().await;
        let side = slot.as_mut().ok_or_else(Self::side_error_closed)?;
        if side.snapshot.session_id != *id {
            return Err(Self::side_error_foreign());
        }
        if side.current_turn.is_some() {
            return Err("Wait for the answer, or stop it, before asking again.".to_owned());
        }
        let native = side.native_id.clone();
        // The native session holds the side's history itself (resumed,
        // never recreated), so the question goes as the person wrote it.
        let mut turn = json!({
            "commandId": command_id(),
            "sessionId": native,
            "input": msp_input(&prompt, None, &[]),
            "displayText": prompt.clone(),
            "ifBusy": "steer",
        });
        if let Some(effort) = self.reasoning_effort.lock().await.as_deref() {
            turn["reasoningEffort"] = Value::String(effort.to_owned());
        }
        let started = self
            .msp
            .call("turn/start", turn)
            .await
            .map_err(|error| error.to_string())?;
        let native_turn = started
            .get("turnId")
            .and_then(Value::as_str)
            .ok_or("Muse MSP returned no turn id")?;
        let turn_id = TurnId::parse(native_turn).map_err(|error| error.to_string())?;
        side.current_turn = Some(turn_id.clone());
        let parent = side.parent.clone();
        let event = side.push(
            Some(turn_id.clone()),
            synchord_protocol::SessionEventKind::TurnStarted {
                prompt,
                attachments: Vec::new(),
                mentions: Vec::new(),
                skill: None,
                origin: None,
            },
        );
        drop(slot);
        self.persist_side().await;
        let _ = self
            .desktop
            .notify(
                "session.sideEvent",
                serde_json::to_value(synchord_protocol::SideConversationEventNotification {
                    parent_session_id: parent,
                    event,
                })
                .expect("side event serializes"),
            )
            .await;
        Ok(turn_id)
    }

    /// Stop the side's running turn (`turn/interrupt` on its session).
    pub(crate) async fn cancel_side_turn(
        &self,
        id: &SessionId,
        turn_id: &TurnId,
    ) -> Result<bool, String> {
        let native = {
            let slot = self.side.lock().await;
            let side = slot.as_ref().ok_or_else(Self::side_error_closed)?;
            if side.snapshot.session_id != *id {
                return Err(Self::side_error_foreign());
            }
            if side.current_turn.as_ref() != Some(turn_id) {
                return Ok(false);
            }
            side.native_id.clone()
        };
        let sent = self
            .msp
            .call(
                "turn/interrupt",
                json!({
                    "commandId": command_id(),
                    "sessionId": native,
                    "turnId": turn_id.as_str(),
                }),
            )
            .await;
        Ok(sent.is_ok())
    }

    /// Close the side for good: stop its turn, leave its view and remove
    /// its record. Muse's own side session stays in its history (MSP has
    /// no session delete); Synchord's kept side is gone.
    pub(crate) async fn close_side(&self, id: &SessionId) -> Result<bool, String> {
        self.hydrate_side().await;
        let taken = {
            let mut slot = self.side.lock().await;
            let Some(side) = slot.as_ref() else {
                return Ok(false);
            };
            if side.snapshot.session_id != *id {
                return Err(Self::side_error_foreign());
            }
            slot.take().expect("checked side")
        };
        let parent = taken.parent.clone();
        self.end_side(taken).await;
        if let Err(error) = crate::side_store::remove(self.event_journal.root(), &parent) {
            eprintln!("agentd: could not remove a closed Muse Code side conversation: {error}");
        }
        Ok(true)
    }

    pub(crate) async fn unload_saved_side(&self, id: &SessionId) -> Result<(), String> {
        self.hydrate_side().await;
        if self
            .side
            .lock()
            .await
            .as_ref()
            .is_some_and(|s| s.snapshot.session_id != *id)
        {
            return Err(Self::side_error_foreign());
        }
        self.detach_side_for_parent().await;
        Ok(())
    }

    /// The parent is closing: save its side with it and stop following
    /// its native session on this host. The side reopens (and its native
    /// session resumes) when the parent does.
    async fn detach_side_for_parent(&self) {
        let Some(mut side) = self.side.lock().await.take() else {
            return;
        };
        if let Some(turn) = side.current_turn.clone() {
            side.push(
                Some(turn),
                synchord_protocol::SessionEventKind::TurnCompleted {
                    status: TurnStatus::Cancelled,
                    stop_reason: "cancelled".to_owned(),
                },
            );
        }
        let record = side.record();
        if let Err(error) = crate::side_store::save(self.event_journal.root(), &record) {
            eprintln!("agentd: could not save a Muse Code side conversation: {error}");
        }
        self.end_side(side).await;
    }

    /// End a taken side: interrupt what runs, settle what waits, stop
    /// following its native session.
    async fn end_side(&self, side: MuseSide) {
        if let Some(turn) = &side.current_turn {
            let _ = self
                .msp
                .call(
                    "turn/interrupt",
                    json!({
                        "commandId": command_id(),
                        "sessionId": side.native_id,
                        "turnId": turn.as_str(),
                    }),
                )
                .await;
        }
        for question in &side.question_ids {
            let _ = self
                .msp
                .call(
                    "userInput/cancel",
                    json!({
                        "commandId": command_id(),
                        "sessionId": side.native_id,
                        "userInputId": question,
                        "reason": "The side conversation closed.",
                    }),
                )
                .await;
        }
        if !side.approval_ids.is_empty() {
            let mut pending = self.pending_approvals.lock().await;
            for approval in &side.approval_ids {
                if let Ok(approval_id) = ApprovalId::parse(approval) {
                    pending.remove(&approval_id);
                }
            }
        }
        let _ = self
            .msp
            .call("view/unsubscribe", json!({"sessionId": side.native_id}))
            .await;
    }

    /// The side's host is gone: a question waiting fails in the saved
    /// record, and the live view ends. The `AgentExited` is not saved:
    /// the side reopens with its parent's next host.
    pub(crate) async fn side_process_ended(&self, exit_code: Option<i32>) {
        let Some(mut side) = self.side.lock().await.take() else {
            return;
        };
        let parent = side.parent.clone();
        let mut events = Vec::new();
        if let Some(turn) = side.current_turn.take() {
            events.push(side.push(
                Some(turn.clone()),
                synchord_protocol::SessionEventKind::TurnCompleted {
                    status: TurnStatus::Failed,
                    stop_reason: "agent_exited".to_owned(),
                },
            ));
        }
        if let Err(error) = crate::side_store::save(self.event_journal.root(), &side.record()) {
            eprintln!("agentd: could not save a Muse Code side conversation: {error}");
        }
        events.push(side.push(
            None,
            synchord_protocol::SessionEventKind::AgentExited { exit_code },
        ));
        for event in events {
            let _ = self
                .desktop
                .notify(
                    "session.sideEvent",
                    serde_json::to_value(synchord_protocol::SideConversationEventNotification {
                        parent_session_id: parent.clone(),
                        event,
                    })
                    .expect("side event serializes"),
                )
                .await;
        }
    }

    /// Whether this conversation's host was started trusting its workspace,
    /// as full access starts it: Muse Code reads a workspace's own skills
    /// only in one it trusts.
    pub(crate) fn trusts_workspace(&self) -> bool {
        !self.sandboxed
    }

    /// The contributor mode this conversation's host was held to when it
    /// started; `None` where Muse's own setting decides.
    pub(crate) fn contributor_mode(&self) -> Option<bool> {
        self.contributor_mode
    }

    pub(crate) async fn skills(&self) -> Result<Vec<crate::skills::ResolvedSkill>, String> {
        let snapshot = self.snapshot().await;
        let value = crate::agent_extensions::probe::rpc_call(
            &self.msp,
            "skill/list",
            json!({"sessionId":self.msp_session_id.as_ref()}),
        )
        .await?;
        crate::skills::muse(&snapshot.session_id, &value)
    }

    pub async fn snapshot(&self) -> SessionSnapshot {
        self.snapshot.lock().await.clone()
    }

    async fn keep_stored_output(&self, item: &str, stored: &str) {
        let mut kept = self.stored_outputs.lock().await;
        kept.retain(|(id, _)| id != item);
        kept.push_back((item.to_owned(), stored.to_owned()));
        while kept.len() > STORED_OUTPUTS_KEPT {
            kept.pop_front();
        }
    }

    /// Clear `retryable` on runs retried within `RETRY_COOLDOWN`: the
    /// task view is built without the session's retry clock, so the emit
    /// folds it in. Set again on the next task update past the cooldown.
    async fn apply_retry_cooldown(&self, view: &mut synchord_protocol::SessionTasks) {
        let retried = self.retried_workflows.lock().await;
        for task in &mut view.items {
            if task.retryable
                && retried
                    .get(&task.id)
                    .is_some_and(|accepted| accepted.elapsed() < RETRY_COOLDOWN)
            {
                task.retryable = false;
            }
        }
    }

    /// Clear `pausable` where no resume runs: the host holds no
    /// `workflow/resume`, so a pause there has no way back. The task
    /// view is built without the session's version, so the emit folds
    /// it in, as the resume gate does.
    async fn apply_pause_gate(&self, view: &mut synchord_protocol::SessionTasks) {
        if host_supports_resume(&self.agent.version) {
            return;
        }
        for task in &mut view.items {
            // A subagent's hold is an interrupt, offered on its own
            // wire; the gate is the workflow's one-way hold.
            if task.kind.as_deref() == Some("workflow") {
                task.pausable = false;
            }
        }
    }

    /// Clear `resumable` where no resume runs: the host holds no
    /// `workflow/resume`, or one was just accepted for the run. The task
    /// view is built without the session's version or resume clock, so
    /// the emit folds both in, as the retry cooldown does.
    async fn apply_resume_gate(&self, view: &mut synchord_protocol::SessionTasks) {
        let new_enough = host_supports_resume(&self.agent.version);
        let resumed = self.resumed_workflows.lock().await;
        for task in &mut view.items {
            // A subagent's resume is its own wire verb on an
            // interrupted child, not the workflow's held-run resume.
            if task.kind.as_deref() == Some("subagent") {
                continue;
            }
            if task.resumable
                && (!new_enough
                    || resumed
                        .get(&task.id)
                        .is_some_and(|accepted| accepted.elapsed() < RESUME_COOLDOWN))
            {
                task.resumable = false;
            }
        }
    }

    /// Withhold a closed subagent's controls: the close folds nothing
    /// live, so every later view of the tasks, built from the child's
    /// last fold, would offer them again.
    async fn apply_close_gate(&self, view: &mut synchord_protocol::SessionTasks) {
        let closed = self.closed_subagents.lock().await;
        for task in &mut view.items {
            if task.kind.as_deref() == Some("subagent") && closed.contains(&task.id) {
                withdraw_closed(task);
            }
        }
    }

    /// A workflow item's latest children, by run id: what `task.retry`
    /// names. Never evicted: a conversation holds few runs.
    async fn keep_workflow_children(&self, item: &Value) {
        if crate::muse_msp_workflows::is_reconciler(item) {
            // Its empty children would wipe the run's: the continuation
            // carries them next.
            return;
        }
        let Some(workflow) = crate::muse_msp_workflows::Workflow::read(item) else {
            return;
        };
        self.workflow_children
            .lock()
            .await
            .insert(workflow.run_id, workflow.children);
    }

    /// A page of a tool's whole output, from where `offset` says, as Muse
    /// stores it (`item/readOutput`, Muse Code 1.4).
    pub(crate) async fn read_tool_output(
        &self,
        tool_call_id: &synchord_protocol::ToolCallId,
        offset: u64,
    ) -> Result<synchord_protocol::ToolOutputPage, String> {
        let item = crate::muse_msp_tools::task_id(tool_call_id)
            .ok_or("That is not one of Muse Code's tools.")?
            .to_owned();
        let stored = self
            .stored_outputs
            .lock()
            .await
            .iter()
            .find(|(id, _)| *id == item)
            .map(|(_, stored)| stored.clone())
            .ok_or("Muse Code keeps no whole output for that tool here; it showed everything it has, or the conversation was opened anew since.")?;
        let page = tokio::time::timeout(
            Duration::from_secs(30),
            self.msp.call(
                "item/readOutput",
                json!({
                    "sessionId": self.msp_session_id.as_ref(),
                    "itemId": item,
                    "outputRef": stored,
                    "offsetBytes": offset,
                    "lengthBytes": OUTPUT_PAGE_BYTES,
                }),
            ),
        )
        .await
        .map_err(|_| "Muse Code did not send the output in time.".to_owned())?
        .map_err(|error| format!("Muse Code could not read the output: {error}"))?;
        crate::muse_msp_tools::output_page(&page)
    }

    /// Something Muse says about the conversation: in the running turn, or
    /// in the next one (`crate::notice_queue`).
    async fn notice(&self, level: synchord_protocol::NoticeLevel, text: String) {
        let Some(turn_id) = self.current_turn.lock().await.clone() else {
            self.notices.lock().await.wait(level, text);
            return;
        };
        if !self.notices.lock().await.first_in(&turn_id, &text) {
            return;
        }
        self.emit(
            Some(turn_id),
            synchord_protocol::SessionEventKind::Notice { level, text },
        )
        .await;
    }

    async fn emit(&self, turn_id: Option<TurnId>, mut kind: synchord_protocol::SessionEventKind) {
        if let Some(team) = &self.team {
            team.observe_turn(turn_id.as_ref(), &kind);
        }
        // Muse's result of a desktop tool call names the picture, without it.
        if let Some(servers) = &self.desktop_mcp {
            servers
                .attach_capture(&mut kind, &self.event_journal.tool_images())
                .await;
        }
        match &kind {
            synchord_protocol::SessionEventKind::TurnStarted { .. } => {
                if let Some(turn) = &turn_id {
                    self.inputs.begin(turn.clone()).await;
                    if let Some(servers) = &self.desktop_mcp {
                        servers.begin(turn.clone()).await;
                    }
                }
            }
            synchord_protocol::SessionEventKind::TurnCompleted { .. }
            | synchord_protocol::SessionEventKind::AgentExited { .. } => {
                self.inputs.cancel_all().await;
                if let Some(servers) = &self.desktop_mcp {
                    if matches!(
                        &kind,
                        synchord_protocol::SessionEventKind::AgentExited { .. }
                    ) {
                        servers.close();
                    } else {
                        servers.cancel();
                    }
                }
            }
            _ => {}
        }
        let started = matches!(
            kind,
            synchord_protocol::SessionEventKind::TurnStarted { .. }
        )
        .then(|| turn_id.clone())
        .flatten();
        let _delivery = self.event_delivery.lock().await;
        self.event_journal
            .emit(&self.snapshot, &self.desktop, turn_id, kind)
            .await;
        // What Muse said while no turn ran opens the next one.
        if let Some(turn) = started {
            let waiting = self.notices.lock().await.take_pending(&turn);
            for (level, text) in waiting {
                self.event_journal
                    .emit(
                        &self.snapshot,
                        &self.desktop,
                        Some(turn.clone()),
                        synchord_protocol::SessionEventKind::Notice { level, text },
                    )
                    .await;
            }
        }
    }
}

/// Translate the host's view stream into Synchord's own events.
///
/// MSP separates the ack from the outcome: a command's reply says only that it
/// was admitted, and what actually happened arrives here. So this loop is not a
/// convenience -- it is where every result comes from.
/// What this transport can change on a *running* session.
///
/// Every one of these is `Live` and means it: `session/setModel` and
/// `session/setApprovalMode` act on the session the user is looking at. The
/// exec transport publishes the same three ids with the same meanings, so
/// switching transports does not rename the user's settings -- but there the
/// model and mode could only ever apply to the next process, and the copy says
/// so. Same names, honest descriptions.
/// What the reasoning control shows for the model this session has.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct MspEffortState<'a> {
    /// The tier in effect, or `None` when the session runs on Muse's default.
    /// Never filled in with a plausible value: an unset effort is unset.
    pub current: Option<&'a str>,
    /// The tiers Muse's catalog reports for the selected model. `None` means
    /// the catalog does not describe it, which is not the same as `Some([])`.
    pub reported: Option<&'a [String]>,
}

/// The tiers each `model/list` row names on itself (`variants`, 1.4.7:
/// the complete ordered set). `reasoningEffortVariants` on the same row is
/// only the described subset (empty for most rows) and is never read as
/// the menu. A row that names none -- an older host, or the explicit
/// `"unknown"` -- contributes nothing, so the cached catalog still answers.
fn listed_efforts(value: &Value) -> HashMap<String, Vec<String>> {
    value
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let id = entry.get("modelId")?.as_str()?.to_owned();
            let tiers = crate::muse_title::listed_tiers(entry)?;
            Some((id, tiers))
        })
        .collect()
}

/// `model/list`'s rows, each with Muse's own label and description.
fn listed_models(value: &Value) -> Vec<AgentModel> {
    let text = |entry: &Value, field: &str| {
        entry
            .get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let catalog = crate::muse_catalog::MuseCatalog::read();
    // Muse's release date, from the row or its catalog: newest first, since
    // a version number does not order families (Wonder 1.0 after Spark 1.3).
    let mut models: Vec<_> = value
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let id = entry.get("modelId")?.as_str()?.to_owned();
            let released =
                text(entry, "releaseDate").or_else(|| catalog.release_date(&id).map(str::to_owned));
            Some((
                released,
                AgentModel {
                    aliases: None,
                    name: crate::model_catalog::muse_name(
                        &id,
                        text(entry, "displayLabel").as_deref(),
                    ),
                    id,
                    description: text(entry, "description"),
                },
            ))
        })
        .collect();
    let cached = catalog.model_ids();
    models.sort_by(|(left_date, left), (right_date, right)| {
        let rank = |id: &str| {
            cached
                .iter()
                .position(|known| known == id)
                .unwrap_or(usize::MAX)
        };
        right_date
            .cmp(left_date)
            .then_with(|| {
                crate::model_catalog::newest_first(
                    left.id.strip_suffix("-contributor").unwrap_or(&left.id),
                    right.id.strip_suffix("-contributor").unwrap_or(&right.id),
                )
            })
            .then_with(|| rank(&left.id).cmp(&rank(&right.id)))
            .then_with(|| left.id.cmp(&right.id))
    });
    models.dedup_by(|left, right| left.1.id == right.1.id);
    models.into_iter().map(|(_, model)| model).collect()
}

/// The cached catalog's visible models, in the launch menu's order and
/// words: the fallback when the host's own `model/list` names none.
fn catalog_models(catalog: &crate::muse_catalog::MuseCatalog) -> Vec<AgentModel> {
    let visible: std::collections::HashSet<String> = catalog.model_ids().into_iter().collect();
    catalog
        .model_details()
        .into_iter()
        .filter(|model| visible.contains(&model.id))
        .collect()
}

/// A contributor host's models: each listed model's twin where Muse's
/// catalog keeps one, named and described as Muse words the twin.
fn contributor_models(
    listed: &[AgentModel],
    catalog: &crate::muse_catalog::MuseCatalog,
) -> Vec<AgentModel> {
    listed
        .iter()
        .filter_map(|model| {
            let twin = format!(
                "{}{CONTRIBUTOR}",
                model.id.strip_suffix(CONTRIBUTOR).unwrap_or(&model.id)
            );
            catalog.detail_for(&twin)
        })
        .collect()
}

pub(crate) fn msp_config_options(
    model: Option<&str>,
    effort: MspEffortState<'_>,
    current_approval_mode: &str,
    sandboxed: bool,
    available_models: &[String],
    sandbox_note: Option<&str>,
) -> Vec<SessionConfigOption> {
    vec![
        SessionConfigOption {
            id: "permission_mode".to_owned(),
            name: "Approval mode".to_owned(),
            description: Some({
                let mut description = if sandboxed {
                    "Applied to the running session. Muse enforces the mode itself and asks Synchord when a call needs a decision. Full access also turns Muse's sandbox off, which restarts this conversation's Muse host."
                } else {
                    "Applied to the running session. Muse enforces the mode itself and asks Synchord when a call needs a decision. This conversation's Muse host runs without its sandbox; any other mode restarts it inside the sandbox."
                }
                .to_owned();
                // A host that cannot enforce its sandbox leaves sandboxed
                // shell calls unable to start (see `sandbox_note`): said
                // here, where the mode is picked, not discovered mid-turn.
                // An unsandboxed host needs no such note.
                if sandboxed && let Some(note) = sandbox_note {
                    description.push(' ');
                    description.push_str(note);
                }
                description
            }),
            category: Some("mode".to_owned()),
            current_value: SessionConfigValue::String(
                shown_permission_mode(current_approval_mode, sandboxed).to_owned(),
            ),
            choices: permission_choices(),
            change_behavior: SessionConfigChangeBehavior::Live,
        },
        SessionConfigOption {
            id: "model".to_owned(),
            name: "Model".to_owned(),
            description: Some(
                "Read from Muse's provider catalog for this session. Applied to the running session."
                    .to_owned(),
            ),
            category: Some("model".to_owned()),
            current_value: SessionConfigValue::String(model.unwrap_or_default().to_owned()),
            choices: available_models
                .iter()
                .map(|model| SessionConfigChoice {
                    value: model.clone(),
                    name: model.clone(),
                    description: None,
                })
                .collect(),
            change_behavior: SessionConfigChangeBehavior::Live,
        },
        SessionConfigOption {
            id: "reasoning_effort".to_owned(),
            name: "Reasoning effort".to_owned(),
            description: Some(effort_description(model, effort)),
            category: Some("model".to_owned()),
            current_value: SessionConfigValue::String(
                effort.current.unwrap_or_default().to_owned(),
            ),
            // Exactly the tiers Muse reports for this model, in the order its
            // protocol declares them, so the control's low-to-high scale is the
            // vendor's own. An undescribed model offers no menu rather than a
            // guessed one; `/effort <tier>` still reaches the host from there.
            choices: effort
                .reported
                .unwrap_or_default()
                .iter()
                .map(|tier| SessionConfigChoice {
                    value: tier.clone(),
                    name: tier.clone(),
                    description: None,
                })
                .collect(),
            change_behavior: SessionConfigChangeBehavior::Live,
        },
    ]
}

/// The contract the control carries, stated rather than implied.
fn effort_description(model: Option<&str>, effort: MspEffortState<'_>) -> String {
    let mut description = String::from("Applied to the next turn. ");
    match effort.reported {
        Some(reported) if !reported.is_empty() => {
            description.push_str("These are the reasoning tiers Muse's model catalog reports for ");
            description.push_str(model.unwrap_or("this model"));
            description.push('.');
        }
        Some(_) => {
            description.push_str("Muse's model catalog reports no reasoning tier for ");
            description.push_str(model.unwrap_or("this model"));
            description.push_str(", so this session runs on Muse's own default.");
        }
        None => description.push_str(
            "Muse's model catalog does not describe this model, so Synchord offers no menu; a tier named with /effort is sent to Muse unchanged and its answer is shown.",
        ),
    }
    description
}

fn cancel_user_input(session: &MuseMspSession, native: String, id: String, reason: &'static str) {
    let session = session.clone();
    tokio::spawn(async move {
        let _=tokio::time::timeout(Duration::from_secs(10),session.msp.call("userInput/cancel",json!({"commandId":command_id(),"sessionId":native,"userInputId":id,"reason":reason}))).await;
    });
}

/// Stop through a waiting question: `userInput/interrupt` settles the prompt
/// as interrupted and stops its turn. False when the prompt already settled
/// (answered, aborted, or a racing stop) -- then the plain cancel applies.
async fn interrupt_user_input(session: &MuseMspSession, id: &str) -> bool {
    let result = timeout(
        Duration::from_secs(10),
        session.msp.call(
            "userInput/interrupt",
            json!({"commandId":command_id(),"sessionId":session.msp_session_id.as_ref(),"userInputId":id}),
        ),
    )
    .await;
    matches!(result, Ok(Ok(_)))
}

/// Announce one native question, in the parent (`target: None`) or in
/// the side (`Some((native, Synchord))`): the dialog carries the owning
/// conversation's id, as the desktop's side approvals already expect.
async fn announce_user_input(
    session: &MuseMspSession,
    params: Value,
    target: Option<(String, SessionId)>,
) {
    let Some(id) = params
        .get("userInputId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .map(str::to_owned)
    else {
        return;
    };
    let (native, owner) = match &target {
        Some((native, synchord)) => (native.clone(), synchord.clone()),
        None => (session.msp_session_id.to_string(), session.id().await),
    };
    // Settled by the open's reconcile; the re-issue is recognised, not new.
    if target.is_none() && session.settled_orphans.lock().await.contains(&id) {
        return;
    }
    let turn = match &target {
        Some(_) => session.side_current_turn().await,
        None => session.current_turn.lock().await.clone(),
    };
    if params.get("sessionId").and_then(Value::as_str) != Some(native.as_str())
        || !crate::muse_msp_text::matches_turn(&params, turn.as_ref().map(TurnId::as_str))
    {
        return;
    }
    let Some(turn) = turn else {
        return;
    };
    match &target {
        Some(_) => {
            let mut slot = session.side.lock().await;
            let Some(side) = slot.as_mut() else { return };
            if !side.question_ids.insert(id.clone()) {
                return;
            }
        }
        None => {
            let mut seen = session.announced_inputs.lock().await;
            if seen.contains(&(turn.clone(), id.clone())) {
                return;
            }
            if seen.len() >= 128 {
                seen.pop_front();
            }
            seen.push_back((turn.clone(), id.clone()));
        }
    }
    let Some((title, fields)) = crate::user_input::muse_questions(&params) else {
        cancel_user_input(
            session,
            native,
            id,
            "This question shape is not supported by Synchord",
        );
        return;
    };
    // Muse Code 1.4 takes a reply in the person's own words instead
    // (`userInput/clarify`), and the model decides again from it.
    let Some(pending) = session
        .inputs
        .prepare(id.clone(), owner, turn.clone(), title, fields)
        .await
        .map(crate::user_input::Pending::clarifiable)
    else {
        let still = match &target {
            Some(_) => session.side_current_turn().await.as_ref() == Some(&turn),
            None => session.current_turn.lock().await.as_ref() == Some(&turn),
        };
        if still
            && session.cancel_requested.lock().await.is_none()
            && !session.closing.load(std::sync::atomic::Ordering::Relaxed)
        {
            cancel_user_input(
                session,
                native,
                id,
                "Too many pending questions in Synchord",
            );
        }
        return;
    };
    let session = session.clone();
    let side = target.is_some();
    tokio::spawn(async move {
        let Some(response) = session
            .inputs
            .ask_if_active(&session.desktop, pending)
            .await
        else {
            return;
        };
        let answers = crate::user_input::muse_answers(&params, &response);
        let mut request = json!({"commandId":command_id(),"sessionId":native,"userInputId":id});
        let method = if let Some(words) = &response.clarification {
            request["clarification"] = json!({"content": words, "format": "text"});
            "userInput/clarify"
        } else if let Some(answers) = answers {
            request["answers"] = answers;
            "userInput/answer"
        } else {
            "userInput/cancel"
        };
        // A late response can lose the native settlement race. Never retry a
        // mutation with a new command id or log its potentially private answer.
        let result =
            tokio::time::timeout(Duration::from_secs(15), session.msp.call(method, request)).await;
        if !matches!(result, Ok(Ok(_))) {
            let message = "Muse Code did not confirm the answer. The question may have expired or remain pending; cancel the turn before retrying.".to_owned();
            if side {
                session
                    .emit_side(
                        Some(turn),
                        synchord_protocol::SessionEventKind::ProtocolError { message },
                    )
                    .await;
            } else {
                session
                    .emit(
                        Some(turn),
                        synchord_protocol::SessionEventKind::ProtocolError { message },
                    )
                    .await;
            }
        }
    });
}

/// MSP retry events are progress, not terminal failures. Keep the vendor's
/// scheduled delay and attempt numbers without starting another request here.
fn msp_retry_event(params: &Value) -> Option<synchord_protocol::SessionEventKind> {
    let number = |name| u32::try_from(params.get(name)?.as_u64()?).ok();
    let attempt = number("attempt")?;
    let next_attempt = number("nextAttempt")?;
    let max_attempts = number("maxAttempts")?;
    let delay_ms = params.get("retryDelayMs")?.as_u64()?;
    let reason = params.get("reason")?.as_str()?.trim();
    if attempt == 0 || next_attempt <= attempt || next_attempt > max_attempts || reason.is_empty() {
        return None;
    }
    Some(synchord_protocol::SessionEventKind::TurnRetryScheduled {
        attempt,
        next_attempt,
        max_attempts,
        delay_ms,
        reason: reason.chars().take(512).collect(),
    })
}

/// An admitted turn can fail later. The terminal enum, not an acknowledgement
/// or the fact that Cancel was clicked, is the host's authoritative outcome.
fn msp_terminal(params: &Value) -> (TurnStatus, String) {
    let terminal = params.get("terminal").and_then(Value::as_str);
    let status = match terminal {
        Some("completed") => TurnStatus::Completed,
        Some("cancelled") => TurnStatus::Cancelled,
        _ => TurnStatus::Failed,
    };
    let detail = if status == TurnStatus::Failed {
        params
            .pointer("/error/message")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
    } else {
        None
    };
    let reason = detail
        .or_else(|| {
            params
                .get("reason")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
        })
        .map(str::to_owned)
        .unwrap_or_else(|| match terminal {
            Some("failed") => "Muse Code model turn failed without an error message".to_owned(),
            Some("completed") => "completed".to_owned(),
            Some("cancelled") => "cancelled".to_owned(),
            other => format!(
                "Muse Code protocol error: unknown turn terminal {}",
                other.unwrap_or("<missing>")
            ),
        });
    (status, reason.chars().take(4096).collect())
}

/// Follow the side session's word on the shared connection, in its own
/// view: the parent's stream handling, narrowed to what a side shows.
#[allow(clippy::too_many_arguments)]
async fn handle_side_notification(
    session: &MuseMspSession,
    native: &str,
    synchord: &SessionId,
    method: &str,
    params: &Value,
    text_stream: &mut crate::muse_msp_text::MspTextStream,
    tool_stream: &mut crate::muse_msp_tools::MspToolStream,
    text_turn: &mut Option<TurnId>,
    tasks: &mut crate::muse_msp_tasks::MspTasks,
    patches: &mut crate::muse_msp_patches::Patches,
    late: &mut Vec<(TurnId, crate::muse_msp_tools::MspToolStream)>,
) {
    use synchord_protocol::SessionEventKind;
    let side_turn = session.side_current_turn().await;
    if method == "turn/started" {
        if let Some(native_turn) = params.get("turnId").and_then(Value::as_str) {
            session.side_turn_started(native_turn).await;
        }
        return;
    }
    // A tool that outlived its side turn updates that turn's record.
    if let Some(id) = match method {
        "item/delta" => params.get("itemId"),
        "item/started" | "item/updated" | "item/completed" => params.pointer("/item/itemId"),
        _ => None,
    }
    .and_then(Value::as_str)
        && let Some(index) = late.iter().position(|(_, stream)| stream.follows(id))
    {
        let (turn, stream) = &mut late[index];
        if let Some(event) = stream.apply(method, params) {
            session.emit_side(Some(turn.clone()), event).await;
        }
        if !stream.running() {
            late.remove(index);
        }
        return;
    }
    match method {
        "item/started" | "item/updated" | "item/completed" | "item/delta" => {
            let Some(turn) = side_turn.clone() else {
                return;
            };
            if side_turn != *text_turn {
                *text_stream = crate::muse_msp_text::MspTextStream::default();
                *tool_stream = crate::muse_msp_tools::MspToolStream::default();
                *text_turn = side_turn.clone();
            }
            if let Some(item) = params.get("item") {
                let applied = tasks.apply(item);
                if applied.changed {
                    session
                        .emit_side(
                            None,
                            SessionEventKind::TasksChanged {
                                tasks: tasks.view(),
                            },
                        )
                        .await;
                }
            }
            if method != "item/delta"
                && let Some(mut event) = tool_stream.apply(method, params)
            {
                if let Some(item) = params.get("item") {
                    match patches.read(&session.msp, native, item).await {
                        Ok(Some(changes)) => {
                            if let Some(id) = item.get("itemId").and_then(Value::as_str) {
                                tool_stream.retain_patch(id, changes.clone());
                                if let SessionEventKind::ToolCall { detail, .. } = &mut event {
                                    *detail = Some(synchord_protocol::ToolDetail::FileChanges {
                                        changes,
                                    });
                                }
                            }
                        }
                        Ok(None) => {}
                        Err(error) => {
                            session
                                .emit_side(
                                    Some(turn.clone()),
                                    SessionEventKind::Notice {
                                        level: synchord_protocol::NoticeLevel::Warning,
                                        text: format!(
                                            "The tool's file diff is unavailable: {error}"
                                        ),
                                    },
                                )
                                .await;
                        }
                    }
                }
                session.emit_side(Some(turn.clone()), event).await;
            }
            match text_stream.apply(method, params) {
                Ok(Some(event)) => session.emit_side(Some(turn), event).await,
                Ok(None) => {}
                Err(message) => {
                    session
                        .emit_side(Some(turn), SessionEventKind::ProtocolError { message })
                        .await;
                }
            }
        }
        "turn/completed" => {
            let Some(turn) = side_turn else { return };
            if params.get("turnId").and_then(Value::as_str) != Some(turn.as_str()) {
                return;
            }
            let (status, stop_reason) = msp_terminal(params);
            let (closed, kept) = tool_stream.finish(status == TurnStatus::Cancelled);
            for event in closed {
                session.emit_side(Some(turn.clone()), event).await;
            }
            if kept.running() {
                if late.len() >= 64 {
                    late.remove(0);
                }
                late.push((turn.clone(), kept));
            }
            if status == TurnStatus::Failed {
                session
                    .emit_side(
                        Some(turn.clone()),
                        SessionEventKind::ProtocolError {
                            message: stop_reason.clone(),
                        },
                    )
                    .await;
            }
            session
                .emit_side(
                    Some(turn.clone()),
                    SessionEventKind::TurnCompleted {
                        status,
                        stop_reason,
                    },
                )
                .await;
            session.side_turn_ended(&turn).await;
        }
        "approval/requested" => {
            tokio::spawn(answer_approval(
                session.clone(),
                params.clone(),
                Some((native.to_owned(), synchord.clone())),
            ));
        }
        "userInput/requested" => {
            announce_user_input(
                session,
                params.clone(),
                Some((native.to_owned(), synchord.clone())),
            )
            .await;
        }
        "userInput/settled" => {
            if let Some(id) = params.get("userInputId").and_then(Value::as_str) {
                session.inputs.cancel(id).await;
                let mut slot = session.side.lock().await;
                if let Some(side) = slot.as_mut() {
                    side.question_ids.remove(id);
                }
            }
        }
        "session/todoListChanged" => {
            if let Some(entries) = todo_plan(params) {
                let turn = side_turn;
                session
                    .emit_side(
                        turn,
                        SessionEventKind::PlanUpdated {
                            entries,
                            explanation: None,
                        },
                    )
                    .await;
            }
        }
        "session/contextUsage" => {
            if let (Some(used), Some(size)) = (
                params.get("usedTokens").and_then(Value::as_u64),
                params.get("windowTokens").and_then(Value::as_u64),
            ) {
                session
                    .emit_side(side_turn, SessionEventKind::ContextUsage { used, size })
                    .await;
            }
        }
        "session/viewHealthChanged" => {
            session
                .emit_side(
                    side_turn,
                    SessionEventKind::Notice {
                        level: synchord_protocol::NoticeLevel::Warning,
                        text: VIEW_LOST.to_owned(),
                    },
                )
                .await;
        }
        "view/gap" => {
            session
                .emit_side(
                    side_turn,
                    SessionEventKind::Notice {
                        level: synchord_protocol::NoticeLevel::Warning,
                        text: crate::muse_msp_text::VIEW_GAP.to_owned(),
                    },
                )
                .await;
        }
        "turn/retryScheduled" | "turn/modelRetryScheduled" => {
            if let Some(turn) = side_turn
                && params.get("turnId").and_then(Value::as_str) == Some(turn.as_str())
                && let Some(event) = msp_retry_event(params)
            {
                session.emit_side(Some(turn), event).await;
            }
        }
        _ => {}
    }
}

async fn run_msp_inbox(session: MuseMspSession, mut inbox: synchord_protocol::RpcInbox) {
    use synchord_protocol::{RpcInbound, SessionEventKind};

    let mut text_stream = crate::muse_msp_text::MspTextStream::default();
    let mut tool_stream = crate::muse_msp_tools::MspToolStream::default();
    let mut patches = crate::muse_msp_patches::Patches::default();
    let mut text_turn = None;
    let mut tasks =
        crate::muse_msp_tasks::MspTasks::resume(session.snapshot.lock().await.tasks.clone());
    // The side conversation on this connection, followed in parallel.
    let mut side_text_stream = crate::muse_msp_text::MspTextStream::default();
    let mut side_tool_stream = crate::muse_msp_tools::MspToolStream::default();
    let mut side_text_turn: Option<TurnId> = None;
    let mut side_tasks = crate::muse_msp_tasks::MspTasks::resume(None);
    let mut side_late: Vec<(TurnId, crate::muse_msp_tools::MspToolStream)> = Vec::new();
    // A running tool's streamed output is sent at most this often.
    let mut output_tick = tokio::time::interval(Duration::from_millis(200));
    output_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let inbound = tokio::select! {
            inbound = inbox.recv() => match inbound {
                Some(inbound) => inbound,
                None => break,
            },
            _ = output_tick.tick() => {
                for event in tool_stream.flush() {
                    session.emit(text_turn.clone(), event).await;
                }
                let mut late = session.late_tools.lock().await;
                for (turn, stream) in late.iter_mut() {
                    for event in stream.flush() {
                        session.emit(Some(turn.clone()), event).await;
                    }
                }
                for event in side_tool_stream.flush() {
                    session.emit_side(side_text_turn.clone(), event).await;
                }
                for (turn, stream) in side_late.iter_mut() {
                    for event in stream.flush() {
                        session.emit_side(Some(turn.clone()), event).await;
                    }
                }
                continue;
            }
        };
        if let RpcInbound::Request(request) = &inbound {
            if request.method == "userInput/request" {
                // MSP acknowledges delivery first. Answers are separate idempotent commands.
                let _ = session
                    .msp
                    .respond_success(request.id.clone(), json!({}))
                    .await;
                let side = match request.params.get("sessionId").and_then(Value::as_str) {
                    Some(sid) if Some(sid) != Some(session.msp_session_id.as_ref()) => {
                        session.side_ids().await.filter(|(native, _)| native == sid)
                    }
                    _ => None,
                };
                match side {
                    Some((native, synchord)) => {
                        announce_user_input(
                            &session,
                            request.params.clone(),
                            Some((native, synchord)),
                        )
                        .await;
                    }
                    None => {
                        // A question for a session this connection does not
                        // hold as parent or side is not announced.
                        if request
                            .params
                            .get("sessionId")
                            .and_then(Value::as_str)
                            .is_none_or(|sid| sid == session.msp_session_id.as_ref())
                        {
                            announce_user_input(&session, request.params.clone(), None).await;
                        }
                    }
                }
            } else {
                let _ = session
                    .msp
                    .respond_error(
                        request.id.clone(),
                        synchord_protocol::METHOD_NOT_FOUND,
                        "Unsupported Muse callback",
                    )
                    .await;
            }
            continue;
        }
        let RpcInbound::Notification(notification) = inbound else {
            continue;
        };
        let params = &notification.params;
        // Host-level, with no session or turn: the payload is the host's whole
        // last observation, the shape `usage/read` returns under `usage`.
        if notification.method == "usage/changed" {
            session.record_usage(Some(params)).await;
            continue;
        }
        // Another session's word on this connection: the side's, followed
        // in its own view, or a stranger's, dropped as before.
        if let Some(sid) = params.get("sessionId").and_then(Value::as_str)
            && sid != session.msp_session_id.as_ref()
        {
            let Some((native, synchord)) =
                session.side_ids().await.filter(|(native, _)| native == sid)
            else {
                continue;
            };
            handle_side_notification(
                &session,
                &native,
                &synchord,
                &notification.method,
                params,
                &mut side_text_stream,
                &mut side_tool_stream,
                &mut side_text_turn,
                &mut side_tasks,
                &mut patches,
                &mut side_late,
            )
            .await;
            continue;
        }
        session.observe_context(&notification.method, params).await;
        let turn_id = session.current_turn.lock().await.clone();
        // A `!command` runs outside Muse's turns: its item names no turn.
        if let ("item/started" | "item/updated" | "item/completed", Some(item)) =
            (notification.method.as_str(), params.get("item"))
            && item.get("kind").and_then(Value::as_str) == Some("userShell")
        {
            session.user_shell_item(item).await;
            continue;
        }
        if let ("item/started" | "item/updated" | "item/completed", Some(item)) =
            (notification.method.as_str(), params.get("item"))
        {
            if let (Some(id), Some((stored, _))) = (
                item.get("itemId").and_then(Value::as_str),
                crate::muse_msp_tools::stored_output(item),
            ) {
                session.keep_stored_output(id, stored).await;
            }
            let applied = tasks.apply(item);
            if item.get("kind").and_then(Value::as_str) == Some("workflow") {
                session.keep_workflow_children(item).await;
            }
            if applied.changed {
                let mut view = tasks.view();
                session.apply_retry_cooldown(&mut view).await;
                session.apply_resume_gate(&mut view).await;
                session.apply_pause_gate(&mut view).await;
                session.apply_close_gate(&mut view).await;
                session
                    .emit(None, SessionEventKind::TasksChanged { tasks: view })
                    .await;
            }
            if let Some(ended) = applied.ended {
                session.task_ended(ended).await;
            }
        }
        // A tool that outlived its turn updates that turn's record, not the
        // current one's. Its deltas name no turn, only the item.
        if let Some(id) = match notification.method.as_str() {
            "item/delta" => params.get("itemId"),
            "item/started" | "item/updated" | "item/completed" => params.pointer("/item/itemId"),
            _ => None,
        }
        .and_then(Value::as_str)
        {
            let mut late = session.late_tools.lock().await;
            if let Some(index) = late.iter().position(|(_, stream)| stream.follows(id)) {
                let (turn, stream) = &mut late[index];
                if let Some(event) = stream.apply(&notification.method, params) {
                    session.emit(Some(turn.clone()), event).await;
                }
                if !stream.running() {
                    late.remove(index);
                }
                continue;
            }
        }
        match notification.method.as_str() {
            "turn/started" => {
                if let Some(native) = params.get("turnId").and_then(Value::as_str) {
                    session.turn_started(native).await;
                }
                continue;
            }
            // A queued message withdrawn before it started: the note names
            // the queueing command, not the turn (measured on 1.4.24).
            "turn/unqueued" => {
                let queued = session.native_queued.lock().await.clone();
                if let Some(command) = params.get("commandId").and_then(Value::as_str)
                    && let Some(turn) = queued
                        .iter()
                        .find(|(_, queued_by)| queued_by.as_str() == command)
                        .map(|(turn, _)| turn.clone())
                {
                    session.queued_turn_withdrawn(&turn).await;
                }
                continue;
            }
            // Muse Code 1.4: a sign-in that cannot serve the session's model
            // leaves the model chosen; a routable one repairs it.
            "session/modelRouteUnserved" => {
                if let Some(text) = crate::muse_msp_text::route_unserved(params) {
                    session
                        .notice(synchord_protocol::NoticeLevel::Warning, text)
                        .await;
                }
                continue;
            }
            // Push delivery dropped events between two cursors (SS4.8).
            "view/gap" => {
                session
                    .notice(
                        synchord_protocol::NoticeLevel::Warning,
                        crate::muse_msp_text::VIEW_GAP.to_owned(),
                    )
                    .await;
                continue;
            }
            // The live view became unavailable (v1 sends only that): nothing
            // more of this session will be pushed here.
            "session/viewHealthChanged" => {
                let reason = params
                    .get("noneReason")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_owned();
                let first = session
                    .live_view_lost
                    .lock()
                    .await
                    .replace(reason)
                    .is_none();
                if first {
                    session.close_for_lost_view(turn_id.clone()).await;
                }
                continue;
            }
            // The user-invocable skills changed; a list read earlier is stale.
            "skill/changed" => {
                session.emit(None, SessionEventKind::SkillsChanged).await;
                continue;
            }
            // Replaced wholesale; `null` clears (SS4.6.2).
            "session/goalChanged" => {
                session
                    .goal_reported(params.get("goal").and_then(crate::muse_msp_goal::muse_goal))
                    .await;
                continue;
            }
            // The whole to-do list each time; an empty one clears it
            // (SS4.6.3). The turn's plan, or the last turn's once it ended.
            "session/todoListChanged" => {
                if let Some(entries) = todo_plan(params) {
                    let turn = match turn_id.clone() {
                        Some(turn) => Some(turn),
                        None => session
                            .snapshot
                            .lock()
                            .await
                            .turns
                            .last()
                            .map(|turn| turn.turn_id.clone()),
                    };
                    session
                        .emit(
                            turn,
                            SessionEventKind::PlanUpdated {
                                entries,
                                explanation: None,
                            },
                        )
                        .await;
                }
                continue;
            }
            _ => {}
        }
        if !crate::muse_msp_text::matches_turn(params, turn_id.as_ref().map(TurnId::as_str)) {
            continue;
        }
        if turn_id != text_turn {
            text_stream = crate::muse_msp_text::MspTextStream::default();
            tool_stream = crate::muse_msp_tools::MspToolStream::default();
            text_turn = turn_id.clone();
        }
        if notification.method == "userInput/settled" {
            if let Some(id) = params.get("userInputId").and_then(Value::as_str) {
                session.inputs.cancel(id).await;
            }
            continue;
        }
        match notification.method.as_str() {
            "userInput/requested" => {
                announce_user_input(&session, params.clone(), None).await;
            }

            "item/delta" | "item/started" | "item/updated" | "item/completed" => {
                if turn_id.is_some() {
                    if let Some(mut event) = tool_stream.apply(&notification.method, params) {
                        if let Some(item) = params.get("item") {
                            match patches
                                .read(&session.msp, &session.msp_session_id, item)
                                .await
                            {
                                Ok(Some(changes)) => {
                                    if let Some(id) = item.get("itemId").and_then(Value::as_str) {
                                        tool_stream.retain_patch(id, changes.clone());
                                        if let SessionEventKind::ToolCall { detail, .. } =
                                            &mut event
                                        {
                                            *detail =
                                                Some(synchord_protocol::ToolDetail::FileChanges {
                                                    changes,
                                                });
                                        }
                                    }
                                }
                                Ok(None) => {}
                                Err(error) => {
                                    session
                                        .emit(
                                            turn_id.clone(),
                                            SessionEventKind::Notice {
                                                level: synchord_protocol::NoticeLevel::Warning,
                                                text: format!(
                                                    "The tool's file diff is unavailable: {error}"
                                                ),
                                            },
                                        )
                                        .await
                                }
                            }
                        }
                        session.emit(turn_id.clone(), event).await;
                    }
                    match text_stream.apply(&notification.method, params) {
                        Ok(Some(event)) => session.emit(turn_id, event).await,
                        Ok(None) => {}
                        Err(message) => {
                            session
                                .emit(turn_id, SessionEventKind::ProtocolError { message })
                                .await
                        }
                    }
                }
            }
            "turn/retryScheduled" => {
                if turn_id.as_ref().is_some_and(|id| {
                    params.get("turnId").and_then(Value::as_str) == Some(id.as_str())
                }) && let Some(event) = msp_retry_event(params)
                {
                    session.emit(turn_id, event).await;
                }
            }
            "turn/completed" => {
                if !turn_id.as_ref().is_some_and(|id| {
                    params.get("turnId").and_then(Value::as_str) == Some(id.as_str())
                }) {
                    continue;
                }
                let (status, stop_reason) = msp_terminal(params);
                let (closed, kept) = tool_stream.finish(status == TurnStatus::Cancelled);
                for event in closed {
                    session.emit(turn_id.clone(), event).await;
                }
                if let Some(turn) = turn_id.clone().filter(|_| kept.running()) {
                    let mut late = session.late_tools.lock().await;
                    // Bounded: the oldest is let go, not the newest.
                    if late.len() >= 64 {
                        late.remove(0);
                    }
                    late.push((turn, kept));
                }
                // Held while the end is journaled, so a start sent once the
                // snapshot reads `ready` waits for the slot to be freed rather
                // than being refused as a turn still running.
                let mut current = session.current_turn.lock().await;
                if let Some(id) = turn_id.as_ref() {
                    session.restore_turn_model(Some(id)).await;
                }
                if status == TurnStatus::Failed {
                    session
                        .emit(
                            turn_id.clone(),
                            SessionEventKind::ProtocolError {
                                message: stop_reason.clone(),
                            },
                        )
                        .await;
                }
                session
                    .emit(
                        turn_id.clone(),
                        SessionEventKind::TurnCompleted {
                            status,
                            stop_reason,
                        },
                    )
                    .await;
                if *current == turn_id {
                    current.take();
                    session
                        .begun_by_muse
                        .store(false, std::sync::atomic::Ordering::Relaxed);
                    session.turn_ended();
                }
                let mut requested = session.cancel_requested.lock().await;
                if *requested == turn_id {
                    requested.take();
                }
            }
            "session/contextUsage" => {
                if let (Some(used), Some(size)) = (
                    params.get("usedTokens").and_then(Value::as_u64),
                    params.get("windowTokens").and_then(Value::as_u64),
                ) {
                    session
                        .emit(turn_id, SessionEventKind::ContextUsage { used, size })
                        .await;
                }
            }
            // Approvals arrive as a notification and are answered with a
            // separate command, so unlike ACP there is no request to hold open
            // and the pump must not block on the user. Spawned.
            "approval/requested" => {
                tokio::spawn(answer_approval(session.clone(), params.clone(), None));
            }
            // The host is the authority on both, and either can change without
            // Synchord having asked: another client, or the host folding in its
            // own configuration. Mirrored so the settings panel is not stale.
            // Reported, not corrected: if the new model does not report the
            // standing tier, the menu becomes that model's and the control
            // keeps showing the value the host actually holds.
            "session/modelChanged" => {
                if let Some(model) = params.get("modelId").and_then(Value::as_str) {
                    let model = shown_model(model, session.contributor);
                    if session
                        .turn_model
                        .ignore_model(&model, session.model.lock().await.as_deref())
                    {
                        continue;
                    }
                    if let Some(provider) = params.get("providerId").and_then(Value::as_str) {
                        *session.provider.lock().await = Some(provider.to_owned());
                    }
                    // A contributor host names the base model here, and does
                    // so on `session/start` itself (1.4.24, signed in). Kept
                    // as said, the conversation read as plain from its first
                    // moment: a reopen or a change of sandbox started its
                    // host with the mode off, and `/new` began a plain one.
                    // It keeps the twin it runs as, as its start does.
                    *session.model.lock().await = Some(model);
                    session.publish_config_options().await;
                }
            }
            // The committed profile rides the status fold (1.4.8): a
            // change made elsewhere, or Muse folding its own, is shown
            // as it now stands rather than as last picked here. Republished
            // only when the profile actually changed.
            "session/statusChanged" => {
                if let Some(state) = params.get("permissionState") {
                    let profile = state
                        .get("profileId")
                        .and_then(Value::as_str)
                        .filter(|id| !id.is_empty())
                        .map(str::to_owned);
                    let changed = {
                        let mut current = session.permission_profile.lock().await;
                        if *current != profile {
                            *current = profile;
                            true
                        } else {
                            false
                        }
                    };
                    if changed {
                        session.publish_config_options().await;
                    }
                }
            }
            // The notification carries the new mode at the top level; only the
            // `session/setApprovalMode` ack nests it under `effectiveMode`
            // (Muse Code 1.3.0 schema export and wire capture).
            "session/approvalModeChanged" => {
                if let Some(mode) = params.get("mode").and_then(Value::as_str) {
                    *session.approval_mode.lock().await = mode.to_owned();
                    session.publish_config_options().await;
                }
            }
            "session/reasoningEffortChanged" => {
                if let Some(effort) = params.get("reasoningEffort").and_then(Value::as_str) {
                    *session.reasoning_effort.lock().await = Some(effort.to_owned());
                    session.publish_config_options().await;
                }
            }
            _ => {}
        }
    }
    if !session.closing.load(std::sync::atomic::Ordering::Relaxed) {
        session.end_background_tools(false).await;
        // Freed once its end is journaled, so no turn can begin before it.
        let mut current = session.current_turn.lock().await;
        let turn_id = current.clone();
        session.restore_turn_model(turn_id.as_ref()).await;
        let message = "Muse Code process exited: the MSP connection closed".to_owned();
        session
            .emit(
                turn_id.clone(),
                SessionEventKind::ProtocolError {
                    message: message.clone(),
                },
            )
            .await;
        if turn_id.is_some() {
            session
                .emit(
                    turn_id,
                    SessionEventKind::TurnCompleted {
                        status: TurnStatus::Failed,
                        stop_reason: message,
                    },
                )
                .await;
        }
        current.take();
        session
            .begun_by_muse
            .store(false, std::sync::atomic::Ordering::Relaxed);
        drop(current);
        session.inputs.cancel_all().await;
        crate::session::cancel_pending_permissions(&session.pending_approvals).await;
        let mut child = session.child.lock().await;
        let exit_code = child
            .try_wait()
            .ok()
            .flatten()
            .and_then(|status| status.code());
        // Losing the sole protocol channel also makes a still-running host unusable.
        let _ = child.kill().await;
        drop(child);
        session.side_process_ended(exit_code).await;
        session
            .emit(None, SessionEventKind::AgentExited { exit_code })
            .await;
    }
}

/// Whole outputs a conversation keeps the way to, at most.
const STORED_OUTPUTS_KEPT: usize = 512;
/// One page of a whole output.
const OUTPUT_PAGE_BYTES: u64 = 1024 * 1024;
/// The most to send a subagent at once, as for Antigravity's.
const MESSAGE_LIMIT: usize = 100_000;

/// A background task's end, for the turn Muse begins about it.
///
/// Measured on Muse Code 1.3.0: a task that ends while no turn
/// runs is followed at once by a turn Muse begins (under 0.1 s). One that ends
/// during a turn is sometimes answered by a turn of its own the moment that
/// turn ends, and sometimes within that turn, with nothing after. So the
/// notice labels a turn Muse begins within a short while of the task's end,
/// or of the end of the turn it ran over, and is dropped otherwise -- a goal
/// step begun later is not about the task.
struct TaskNotice {
    summary: String,
    /// When the notice stops applying; `None` while the turn it ended in
    /// still runs.
    until: Option<std::time::Instant>,
}

impl TaskNotice {
    const WINDOW: Duration = Duration::from_secs(5);

    fn new(summary: String, during_turn: bool) -> Self {
        Self {
            summary,
            until: (!during_turn).then(|| std::time::Instant::now() + Self::WINDOW),
        }
    }

    fn turn_ended(&mut self) {
        if self.until.is_none() {
            self.until = Some(std::time::Instant::now() + Self::WINDOW);
        }
    }

    fn current(self) -> Option<String> {
        self.until
            .is_some_and(|until| std::time::Instant::now() <= until)
            .then_some(self.summary)
    }
}

/// What this transport can be asked to do outside a prompt.
///
/// Only `compact` -- the other MSP methods Synchord uses are driven by the
/// session's own lifecycle, not by the user typing a command, and a menu entry
/// for each would name capabilities the Desktop already exposes.
/// A command this adapter answers itself rather than sending to the model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MspClientCommand {
    Usage,
    Skills,
    Compact,
    /// `muse init`, with the two flags it documents.
    Init {
        dry_run: bool,
        force: bool,
    },
}

/// `/init` with what `muse init` accepts, or why it cannot be sent: any other
/// argument is not an `/init` Muse knows, and must not reach the model as text.
fn msp_init_command(prompt: &str) -> Option<Result<MspClientCommand, String>> {
    let rest = prompt.trim().strip_prefix("/init")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let (mut dry_run, mut force) = (false, false);
    for flag in rest.split_whitespace() {
        match flag {
            "--dry-run" => dry_run = true,
            "--force" => force = true,
            other => {
                return Some(Err(format!(
                    "/init takes only --dry-run or --force, as `muse init` does; `{other}` is not one of them."
                )));
            }
        }
    }
    Some(Ok(MspClientCommand::Init { dry_run, force }))
}

/// Matched against the bare command word, so `/cost` reaches `/usage` through
/// the alias the command table publishes rather than through a second spelling
/// invented here. Anything with an argument is not one of these -- none take
/// one -- and goes to the model as written.
fn msp_client_command(prompt: &str) -> Option<MspClientCommand> {
    match prompt.trim().strip_prefix('/')? {
        "usage" | "cost" => Some(MspClientCommand::Usage),
        "skills" => Some(MspClientCommand::Skills),
        "compact" => Some(MspClientCommand::Compact),
        _ => None,
    }
}

/// MSP's `forkBoundaryInvalid`: the named turn is not one Muse completed.
const FORK_BOUNDARY_INVALID: i32 = -32023;
/// Bound on earlier turns tried when a cut names one Muse did not complete.
const FORK_CANDIDATES: usize = 64;

impl MuseMspSession {
    pub(crate) fn leads_team(&self) -> bool {
        self.team.as_ref().is_some_and(|team| team.is_open())
    }

    /// Branch this session with `session/fork`, taken in a throwaway host.
    ///
    /// A fork taken in this session's own host stays loaded -- and leased --
    /// there until that host exits, so the new conversation's host was refused
    /// with `sessionInUse`. A separate host forks while this one still holds
    /// the source, and releases the branch when it exits (Muse 1.3.0). Synchord's turn ids are MSP's for every turn Muse ran; a cut
    /// at one it did not complete -- a failed turn, or one Synchord answered
    /// itself -- is refused as `forkBoundaryInvalid`, and so is one of a turn
    /// a branch was given, but its last (1.4.25). Where a message follows, the
    /// branch before it is the same one (`branch_through`); else earlier
    /// turns are tried instead.
    pub(crate) async fn fork(&self, cut: crate::session::ForkCut<'_>) -> Result<String, String> {
        let current = self.current_turn.lock().await.clone();
        if crate::session::turn_running(&self.snapshot.lock().await.clone(), current.as_ref()) {
            return Err("Wait for the current Muse Code turn to finish before forking.".to_owned());
        }
        let workspace = self.snapshot.lock().await.workspace_path.clone();
        let host = ForkHost::start(workspace.as_str()).await?;
        let forked = match cut {
            crate::session::ForkCut::Whole => {
                host.fork(&self.msp_session_id, None)
                    .await
                    .and_then(|forked| {
                        forked.ok_or_else(|| "Muse Code did not fork this session.".to_owned())
                    })
            }
            crate::session::ForkCut::Through { turns, later } => {
                let mut result = Err(
                    "Muse Code has no completed turn at or before this point to fork from."
                        .to_owned(),
                );
                for (back, turn) in turns.iter().rev().take(FORK_CANDIDATES).enumerate() {
                    match host.fork(&self.msp_session_id, Some(&turn.id)).await {
                        Ok(Some(forked)) => {
                            result = Ok(forked);
                            break;
                        }
                        Ok(None) => {
                            if back == 0
                                && let Some(Ok(branch)) = self.branch_through(turns, later).await
                            {
                                result = Ok(branch);
                                break;
                            }
                        }
                        Err(error) => {
                            result = Err(error);
                            break;
                        }
                    }
                }
                result
            }
        };
        // Released before the new conversation's host asks for it.
        host.stop().await;
        forked
    }
}

/// A `muse serve` started only to take one fork.
struct ForkHost {
    child: Child,
    msp: RpcClient,
}

impl ForkHost {
    async fn start(workspace: &str) -> Result<Self, String> {
        let launch = launch_for(AgentKind::Muse);
        let mut child = crate::process_tree::spawn_child(
            Command::new(&launch.command)
                .env("MUSE_NO_AUTO_UPDATE", "1")
                .arg("serve")
                .current_dir(workspace)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true),
        )
        .map_err(|error| format!("failed to start `muse serve` for the fork: {error}"))?;
        let stdin = child.stdin.take().ok_or("muse serve stdin was not piped")?;
        let stdout = child
            .stdout
            .take()
            .ok_or("muse serve stdout was not piped")?;
        let (msp, mut inbox) = connect_rpc(stdout, stdin);
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        timeout(
            Duration::from_secs(20),
            msp.call(
                "initialize",
                json!({"clientInfo": {"name": "synchord", "version": env!("CARGO_PKG_VERSION")}}),
            ),
        )
        .await
        .map_err(|_| "MSP initialize timed out for the fork".to_owned())?
        .map_err(|error| format!("Muse Code could not start a host for the fork: {error}"))?;
        msp.notify("initialized", json!({}))
            .await
            .map_err(|error| format!("MSP handshake could not be closed: {error}"))?;
        Ok(Self { child, msp })
    }

    /// `Ok(None)` when Muse refuses the boundary itself.
    async fn fork(&self, source: &str, turn: Option<&TurnId>) -> Result<Option<String>, String> {
        let mut params = json!({
            "commandId": command_id(),
            "sessionId": source,
            "excludeItems": true,
        });
        if let Some(turn) = turn {
            params["cutPoint"] = json!({"lastTurnId": turn.as_str()});
        }
        match self.msp.call("session/fork", params).await {
            Ok(result) => result
                .pointer("/session/sessionId")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(|id| Some(id.to_owned()))
                .ok_or_else(|| "Muse Code did not report the forked session.".to_owned()),
            Err(synchord_protocol::RpcTransportError::Remote {
                code: FORK_BOUNDARY_INVALID,
                ..
            }) if turn.is_some() => Ok(None),
            Err(error) => Err(format!("Muse Code could not fork this session: {error}")),
        }
    }

    /// The branch stays leased to this host until it has exited.
    async fn stop(mut self) {
        let _ = self.child.start_kill();
        let _ = timeout(Duration::from_secs(10), self.child.wait()).await;
    }
}

/// `session/todoListChanged`'s list as a plan: `{items: [{text, status,
/// activeForm?}]}`, statuses `pending`, `inProgress`, `completed` and
/// `cancelled` (1.4.0 schema). `None`: not a list Synchord can read.
fn todo_plan(params: &Value) -> Option<Vec<synchord_protocol::PlanEntry>> {
    use synchord_protocol::{PlanEntry, PlanEntryStatus};
    let items = params.get("items")?.as_array()?;
    Some(
        items
            .iter()
            .filter_map(|item| {
                let text = item.get("text")?.as_str()?.trim();
                if text.is_empty() {
                    return None;
                }
                let status = match item.get("status")?.as_str()? {
                    "pending" => PlanEntryStatus::Pending,
                    "inProgress" => PlanEntryStatus::InProgress,
                    "completed" => PlanEntryStatus::Completed,
                    "cancelled" => PlanEntryStatus::Cancelled,
                    _ => return None,
                };
                Some(PlanEntry {
                    content: crate::tool_text::truncate_line(text, 1024),
                    status,
                })
            })
            .take(100)
            .collect(),
    )
}

/// Listed where the host goes back to before a message (`host_rewinds`).
fn rewind_command() -> synchord_protocol::SessionCommand {
    synchord_protocol::SessionCommand {
        name: "rewind".to_owned(),
        description: "Take the conversation back to before a message; files stay as they are"
            .to_owned(),
        input_hint: None,
        aliases: Vec::new(),
        action: synchord_protocol::SessionCommandAction::RewindConversation,
    }
}

pub(crate) fn msp_commands() -> Vec<synchord_protocol::SessionCommand> {
    use synchord_protocol::{SessionCommand, SessionCommandAction};

    crate::conversation_directory::commands(
        vec![
        SessionCommand {
            name: "model".to_owned(),
            description: "Switch the model on this running Muse session".to_owned(),
            input_hint: Some("<model-id>".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::SetConfigOption {
                config_id: "model".to_owned(),
            },
        },
        SessionCommand {
            name: "effort".to_owned(),
            description: "Set Muse reasoning effort for the next turn".to_owned(),
            input_hint: Some("<level>".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::SetConfigOption {
                config_id: "reasoning_effort".to_owned(),
            },
        },
        SessionCommand {
            name: "mode".to_owned(),
            description: "Set the approval mode on this running Muse session".to_owned(),
            input_hint: Some("<mode>".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::SetConfigOption {
                config_id: "permission_mode".to_owned(),
            },
        },
        crate::muse_cli::muse_usage_command(),
        // Muse's own `/settings`, for every setting Synchord offers
        // (`muse_settings.rs`): the same file its terminal changes.
        SessionCommand {
            name: "settings".to_owned(),
            description: "Change Muse Code's own settings, as its own /settings does"
                .to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::ManageAgentSettings,
        },
        SessionCommand {
            name: "skills".to_owned(),
            description: "List enabled Muse Code skills for this workspace without a model call"
                .to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::ShowSkills,
        },
        SessionCommand {
            name: "compact".to_owned(),
            description: "Compact this Muse session's context".to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::CompactSession,
        },
        SessionCommand {
            name: "agents".into(),
            description: "Read this conversation's subagents".into(),
            input_hint: None,
            aliases: vec!["agent".into(), "subagents".into()],
            action: SessionCommandAction::ShowSubagents,
        },
        SessionCommand {
            name: "init".to_owned(),
            description: "Write AGENTS.md for this workspace with muse init, without a model call"
                .to_owned(),
            input_hint: Some("[--dry-run] [--force]".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::Prompt,
        },
        SessionCommand {
            name: "fork".to_owned(),
            description: "Copy this conversation into a new one with its own Muse session"
                .to_owned(),
            input_hint: None,
            aliases: Vec::new(),
            action: SessionCommandAction::ForkSession,
        },
        SessionCommand {
            name: "goal".to_owned(),
            description:
                "Give Muse a goal to keep working toward on its own, or pause, resume or clear it"
                    .to_owned(),
            input_hint: Some("<objective> | pause | resume | clear".to_owned()),
            aliases: Vec::new(),
            action: SessionCommandAction::ManageGoal,
        },
    ],
        true,
    )
}

/// One of the host's `availableChoices`, with the single fact Synchord needs to
/// judge it: whether picking it refuses the call.
struct MspApprovalChoice {
    option: ApprovalOption,
    denies: bool,
}

fn parse_approval_choices(params: &Value) -> Vec<MspApprovalChoice> {
    params
        .get("availableChoices")
        .and_then(Value::as_array)
        .map(|choices| {
            choices
                .iter()
                .filter_map(|choice| {
                    Some(MspApprovalChoice {
                        option: ApprovalOption {
                            option_id: choice.get("choiceId")?.as_str()?.to_owned(),
                            label: choice.get("label")?.as_str()?.to_owned(),
                        },
                        denies: choice
                            .get("decision")
                            .and_then(Value::as_str)
                            .is_some_and(decision_refuses),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `ApprovalDecision` is an open enum, so this asks what a decision *does*
/// rather than listing the ones that exist. A value added later that refuses is
/// matched by the prefix; one that approves is not, and the default below is to
/// leave the approval pending rather than to guess.
fn decision_refuses(decision: &str) -> bool {
    decision.starts_with("denied") || decision == "abort"
}

/// The path an approval asks to write, where it is a file write that names
/// one. The subject is the host's own account (`fileAccess` with its path,
/// 1.4.24's schema export); the arguments are the fallback for a subject
/// kind this adapter predates.
fn approval_write_path(params: &Value) -> Option<PathBuf> {
    let subject = params.get("subject");
    let file_access = subject
        .and_then(|subject| subject.get("kind"))
        .and_then(Value::as_str)
        == Some("fileAccess");
    if file_access {
        let write = subject
            .and_then(|subject| subject.get("access"))
            .and_then(Value::as_str)
            == Some("write");
        if !write {
            return None;
        }
    }
    let edit_tool = params
        .get("toolName")
        .and_then(Value::as_str)
        .is_some_and(|tool| {
            crate::muse_msp_tools::tool_kind(tool) == synchord_protocol::ToolKind::Edit
        });
    if !file_access && !edit_tool {
        return None;
    }
    subject
        .and_then(|subject| subject.get("path"))
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            let raw = params.get("rawArgs")?.as_str()?;
            let args: Value = serde_json::from_str(raw).ok()?;
            ["path", "file_path"]
                .iter()
                .find_map(|key| args.get(key).and_then(Value::as_str))
                .filter(|path| !path.is_empty())
                .map(str::to_owned)
        })
        .map(PathBuf::from)
}

/// A path with its links resolved as far as the filesystem answers:
/// the deepest existing ancestor by its real path, the rest appended
/// without `.` or `..`, so a write into a folder that does not exist
/// yet is still judged by where it would land.
fn real_path(path: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(path) {
        return real;
    }
    for ancestor in path.ancestors().skip(1) {
        let Ok(mut real) = std::fs::canonicalize(ancestor) else {
            continue;
        };
        if let Ok(rest) = path.strip_prefix(ancestor) {
            for part in rest.components() {
                match part {
                    Component::CurDir => {}
                    Component::ParentDir => {
                        real.pop();
                    }
                    Component::Normal(name) => real.push(name),
                    Component::RootDir | Component::Prefix(_) => {}
                }
            }
        }
        return real;
    }
    path.to_path_buf()
}

/// Whether a write to `path` lands in Synchord's state folder -- its
/// conversations' records and limits among them -- which no Muse
/// conversation writes. `workspace` and `state` are real paths
/// (`real_path`).
fn writes_state(path: &Path, workspace: &Path, state: &Path) -> bool {
    let target = if path.is_absolute() {
        real_path(path)
    } else {
        real_path(&workspace.join(path))
    };
    target.starts_with(state)
}

/// The choice to fall back on when the user made none.
fn refusal_choice(choices: &[MspApprovalChoice]) -> Option<String> {
    choices
        .iter()
        .find(|choice| choice.denies)
        .map(|choice| choice.option.option_id.clone())
}

/// Ask the Desktop, then tell the host.
///
/// The choices are the host's own: MSP sends `availableChoices` per approval,
/// each already carrying the decision and scope it means, so Synchord forwards
/// them and sends back the `choiceId` the user picked rather than mapping them
/// onto a vocabulary of its own. An unrecognised answer, a dismissed dialog and
/// a cancelled turn all end the same way -- the first choice whose decision
/// denies, because refusing a tool call nobody approved is the safe end of
/// every one of those races.
async fn answer_approval(
    session: MuseMspSession,
    params: Value,
    target: Option<(String, SessionId)>,
) {
    use synchord_protocol::SessionEventKind;
    let (native, owner) = match &target {
        Some((native, synchord)) => (native.clone(), synchord.clone()),
        None => (session.msp_session_id.to_string(), session.id().await),
    };

    // `turnId` is required by the schema and required here for a different
    // reason: the Desktop's approval dialog is turn-scoped, so an approval that
    // named no turn could be shown but never attributed.
    let (Ok(approval_id), Some(source_index), Ok(turn_id)) = (
        ApprovalId::parse(
            params
                .get("approvalId")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        ),
        params
            .pointer("/currentRequirementId/sourceIndex")
            .and_then(Value::as_i64),
        TurnId::parse(
            params
                .get("turnId")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        ),
    ) else {
        return;
    };
    // Settled by the open's reconcile; the re-issue is recognised, not new.
    if target.is_none()
        && session
            .settled_orphans
            .lock()
            .await
            .contains(approval_id.as_str())
    {
        return;
    }
    let choices = parse_approval_choices(&params);
    if choices.is_empty() {
        return;
    }
    let refusal = refusal_choice(&choices);
    // An evaluator is held by its host, never by a person's answer: its
    // approvals (a home's own MCP server is the measured case) are refused
    // at once, without a dialog. Approving one would run it.
    if crate::runs::readonly::journal(&session.event_journal) {
        if let Some(choice_id) = refusal
            && let Err(error) = session
                .msp
                .call(
                    "approval/decide",
                    json!({
                        "commandId": command_id(),
                        "sessionId": native,
                        "approvalId": approval_id.as_str(),
                        "choiceId": choice_id,
                        "requirementId": {
                            "approvalId": approval_id.as_str(),
                            "sourceIndex": source_index,
                        },
                    }),
                )
                .await
        {
            eprintln!("failed to refuse a Muse evaluator approval: {error}");
        }
        return;
    }
    // A write into Synchord's state folder is refused here, without a
    // dialog (`writes_state`).
    if let Some(path) = approval_write_path(&params) {
        let workspace = session
            .workspace_roots
            .lock()
            .await
            .first()
            .map(|root| real_path(Path::new(root)));
        if let Some(workspace) = workspace
            && writes_state(&path, &workspace, &real_path(session.event_journal.root()))
        {
            if let Some(choice_id) = refusal
                && let Err(error) = session
                    .msp
                    .call(
                        "approval/decide",
                        json!({
                            "commandId": command_id(),
                            "sessionId": native,
                            "approvalId": approval_id.as_str(),
                            "choiceId": choice_id,
                            "requirementId": {
                                "approvalId": approval_id.as_str(),
                                "sourceIndex": source_index,
                            },
                        }),
                    )
                    .await
            {
                eprintln!("failed to refuse a Muse write to Synchord's state folder: {error}");
            }
            eprintln!("refused a Muse write to Synchord's own state folder");
            return;
        }
    }

    let title = params
        .get("toolName")
        .and_then(Value::as_str)
        .unwrap_or("Muse requests approval")
        .to_owned();
    let options: Vec<ApprovalOption> = choices.iter().map(|choice| choice.option.clone()).collect();
    let requested = SessionEventKind::ApprovalRequested {
        approval_id: approval_id.clone(),
        title: title.clone(),
        options: options.clone(),
        // MSP's `approval/requested` payload has not been read against
        // an exported schema, and an invented argument list on a safety
        // dialog is worse than an honest absence. See STATUS.
        detail: None,
    };
    if target.is_some() {
        session.emit_side(Some(turn_id.clone()), requested).await;
        let mut slot = session.side.lock().await;
        if let Some(side) = slot.as_mut() {
            side.approval_ids.insert(approval_id.to_string());
        }
    } else {
        session.emit(Some(turn_id.clone()), requested).await;
    }

    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
    session
        .pending_approvals
        .lock()
        .await
        .insert(approval_id.clone(), cancel_tx);
    let ask = session.desktop.call(
        "approval.request",
        serde_json::to_value(ApprovalRequest {
            session_id: owner,
            turn_id,
            approval_id: approval_id.clone(),
            title,
            options: options.clone(),
            detail: None,
        })
        .expect("approval requests serialize"),
    );
    let chosen = tokio::select! {
        // Biased so a cancelled turn wins a tie, for the same reason the ACP
        // adapter is: the decision that refuses is the one that is safe to make
        // twice.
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
                eprintln!("failed to dismiss a cancelled Muse approval: {error}");
            }
            refusal.clone()
        }
        response = ask => response
            .ok()
            .and_then(|value| serde_json::from_value::<ApprovalResponse>(value).ok())
            .and_then(|response| response.option_id)
            .filter(|selected| options.iter().any(|option| option.option_id == *selected))
            .or_else(|| refusal.clone()),
    };
    session.pending_approvals.lock().await.remove(&approval_id);
    if target.is_some() {
        let mut slot = session.side.lock().await;
        if let Some(side) = slot.as_mut() {
            side.approval_ids.remove(approval_id.as_str());
        }
    }

    // No choice denies, and the user picked nothing. Leaving the approval
    // pending is the only remaining option: inventing a decision here would
    // approve something on the user's behalf.
    let Some(choice_id) = chosen else {
        return;
    };
    if let Err(error) = session
        .msp
        .call(
            "approval/decide",
            json!({
                "commandId": command_id(),
                "sessionId": native,
                "approvalId": approval_id.as_str(),
                "choiceId": choice_id,
                "requirementId": {
                    "approvalId": approval_id.as_str(),
                    "sourceIndex": source_index,
                },
            }),
        )
        .await
    {
        eprintln!("failed to answer a Muse approval: {error}");
    }
}

impl MuseMspSession {
    /// Submit a prompt.
    ///
    /// Muse begins a goal's next step the moment one ends, so a message sent
    /// then finds that step running. It joins it, as Muse's own
    /// `ifBusy: steer` does -- which is also what `turn/start` is told, for a
    /// step Muse began that this session has not read yet. Any other running
    /// turn is this session's own, and a second submission is refused.
    pub async fn start_turn(&self, turn: crate::attachments::NativeTurn) -> Result<TurnId, String> {
        self.turn_model.check()?;
        if self.live_view_lost.lock().await.is_some() {
            return Err(VIEW_UNAVAILABLE.to_owned());
        }
        let crate::attachments::NativeTurn {
            display_prompt,
            skill,
            prompt,
            attachments,
            origin,
            images,
            model_for_turn,
            allow_commands,
            ..
        } = turn;
        // These reach an adapter as prompt text, because the Agents that own
        // such commands read them out of their own prompt stream. Muse does not:
        // `/compact` is `session/compact`, and `/usage` and `/skills` are its
        // own CLI. Unintercepted, each would be sent to the model as a sentence
        // about itself.
        let allow_commands = allow_commands && skill.is_none();
        let client_command = if allow_commands {
            match msp_init_command(&prompt) {
                Some(Ok(command)) => Some(command),
                Some(Err(reason)) => return Err(reason),
                None => msp_client_command(&prompt),
            }
        } else {
            None
        };
        if allow_commands && let Some(shell) = crate::session::user_shell_command(&prompt) {
            if !images.is_empty() || !attachments.is_empty() {
                return Err("A shell command takes no attachments.".to_owned());
            }
            let shell = shell.to_owned();
            return self.start_shell_turn(display_prompt, shell).await;
        }
        let mut current = self.current_turn.lock().await;
        if let Some(running) = current.clone() {
            if model_for_turn.is_some() {
                return Err("A one-turn model cannot be applied to a running turn.".into());
            }
            if !self
                .begun_by_muse
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                return Err("a turn is already running in this session".to_owned());
            }
            if client_command.is_some() {
                let name = crate::session::slash_command_name(&prompt).unwrap_or("This command");
                return Err(format!(
                    "Muse is working toward its goal on its own. /{name} runs as a turn of its own: queue it, or pause the goal."
                ));
            }
            // Held, so the step's end cannot be read in between: a step that
            // ended first makes Muse refuse the steer rather than start a
            // turn this session would not know of.
            self.msp
                .call(
                    "turn/steer",
                    json!({
                        "commandId": command_id(),
                        "sessionId": self.msp_session_id.as_ref(),
                        "expectedTurnId": running.as_str(),
                        "input": msp_input(&prompt, skill.as_ref(), &images),
                    }),
                )
                .await
                .map_err(|error| {
                    format!("Muse ended its goal step before the message could join it; send it again. ({error})")
                })?;
            self.emit(
                Some(running.clone()),
                synchord_protocol::SessionEventKind::TurnSteered {
                    attachments,
                    prompt: display_prompt,
                    skill: skill.as_ref().map(|s| s.invocation()),
                    mentions: Vec::new(),
                },
            )
            .await;
            return Ok(running);
        }
        if let Some(client_command) = client_command {
            let turn_id = TurnId::new();
            // Held for the round trip, exactly as a prompt turn is. Left unset,
            // the session would admit a second turn while the command it asked
            // for was still in flight.
            *current = Some(turn_id.clone());
            drop(current);
            self.emit(
                Some(turn_id.clone()),
                synchord_protocol::SessionEventKind::TurnStarted {
                    prompt: display_prompt,
                    attachments,
                    skill: None,
                    origin: None,
                    mentions: Vec::new(),
                },
            )
            .await;
            self.run_client_command(&turn_id, client_command).await;
            return Ok(turn_id);
        }
        let queueing_command = command_id();
        let mut turn = json!({
            "commandId": queueing_command.clone(),
            "sessionId": self.msp_session_id.as_ref(),
            "input": msp_input(&prompt, skill.as_ref(), &images),
            "displayText": display_prompt.clone(),
            "ifBusy": "steer",
        });
        // Omitted, not null, when nothing is selected: `reasoningEffort` is a
        // closed string enum with no spelling for "unset", and leaving the
        // field out is how SS3.2 selects the session default.
        if let Some(effort) = self.reasoning_effort.lock().await.as_deref() {
            turn["reasoningEffort"] = Value::String(effort.to_owned());
        }
        // A resumed session holds the latest set Muse Code recorded
        // until a turn names the current one; the set then holds for the
        // turns after it. The same naming carries a mid-conversation
        // `/add-dir` change. Either way the set is named even when it
        // shrank to the workspace alone -- named by its real path, which
        // is the only spelling Muse Code takes here.
        let naming_roots = self
            .roots_pending
            .load(std::sync::atomic::Ordering::Relaxed);
        let changed_roots = self
            .roots_changed
            .load(std::sync::atomic::Ordering::Relaxed);
        if naming_roots || changed_roots {
            let current = self.workspace_roots.lock().await;
            let roots = match present_roots(&current) {
                Some(roots) => Some(roots),
                None if changed_roots || naming_roots => Some(vec![canonical_path(&current[0])]),
                None => None,
            };
            drop(current);
            if let Some(roots) = roots {
                turn["workspaceRoots"] = json!(roots);
                turn["ifBusy"] = json!("queue");
            }
        }
        if let Some(model) = &model_for_turn {
            turn["ifBusy"] = json!("queue");
            self.prepare_turn_model(model).await?;
        }
        let started = match self.msp.call("turn/start", turn).await {
            Ok(response) => response,
            Err(error) => {
                self.restore_turn_model(None).await;
                return Err(error.to_string());
            }
        };
        if naming_roots || changed_roots {
            self.roots_pending
                .store(false, std::sync::atomic::Ordering::Relaxed);
            self.roots_changed
                .store(false, std::sync::atomic::Ordering::Relaxed);
        }
        // Authoritative per SS3.2: take the id from the ack rather than
        // deriving it from the command id, even though the host derives one.
        let turn_id = match started
            .get("turnId")
            .and_then(Value::as_str)
            .and_then(|native| TurnId::parse(native).ok())
        {
            Some(turn_id) => turn_id,
            None => {
                self.restore_turn_model(None).await;
                return Err("Muse MSP returned no valid turn id".into());
            }
        };
        if model_for_turn.is_some()
            && started.get("disposition").and_then(Value::as_str) != Some("started")
        {
            return self.refuse_queued_override(&turn_id).await;
        }
        // Muse queued the message behind work of its own: it has not
        // started, so withdrawing it is `turn/unqueue` (see `cancel_turn`),
        // and `turn/started` later takes it out of this set.
        if started.get("disposition").and_then(Value::as_str) == Some("queued") {
            self.native_queued
                .lock()
                .await
                .insert(turn_id.clone(), queueing_command);
        }
        *current = Some(turn_id.clone());
        if started.get("disposition").and_then(Value::as_str) == Some("steered") {
            // A step Muse had begun toward its goal, whose `turn/started`
            // this session had not read yet: the message joined it.
            self.begun_by_muse
                .store(true, std::sync::atomic::Ordering::Relaxed);
            let origin = self.begun_origin().await;
            self.emit(
                Some(turn_id.clone()),
                synchord_protocol::SessionEventKind::TurnStarted {
                    prompt: String::new(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    skill: None,
                    origin: Some(origin),
                },
            )
            .await;
            self.emit(
                Some(turn_id.clone()),
                synchord_protocol::SessionEventKind::TurnSteered {
                    attachments,
                    prompt: display_prompt,
                    skill: skill.as_ref().map(|s| s.invocation()),
                    mentions: Vec::new(),
                },
            )
            .await;
            return Ok(turn_id);
        }
        // The user's own turn: a task's end is no longer what a later turn
        // Muse begins would be about.
        self.task_notice
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        self.emit(
            Some(turn_id.clone()),
            synchord_protocol::SessionEventKind::TurnStarted {
                prompt: display_prompt,
                attachments,
                skill: skill.as_ref().map(|s| s.invocation()),
                origin,
                mentions: Vec::new(),
            },
        )
        .await;
        if let Some(model) = model_for_turn {
            self.emit(Some(turn_id.clone()), crate::turn_model::selected(model))
                .await;
        }
        drop(current);
        Ok(turn_id)
    }

    /// A turn Muse began itself: the next step toward an active goal, which
    /// follows every step's end. It becomes a turn of its own, under Muse's
    /// id, marked with why it began. A turn Synchord started is already the
    /// current one when its `turn/started` is read, because `start_turn`
    /// holds the slot until the ack.
    async fn turn_started(&self, native: &str) {
        // A queued message Muse now launches is running, no longer
        // withdrawable as queued.
        if let Ok(id) = TurnId::parse(native) {
            self.native_queued.lock().await.remove(&id);
        }
        let mut current = self.current_turn.lock().await;
        if current.is_some() {
            return;
        }
        let Ok(turn_id) = TurnId::parse(native) else {
            return;
        };
        *current = Some(turn_id.clone());
        self.begun_by_muse
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let origin = self.begun_origin().await;
        // Journaled with the slot held, so a message sent now joins a turn
        // that has already started.
        self.emit(
            Some(turn_id),
            synchord_protocol::SessionEventKind::TurnStarted {
                prompt: String::new(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                skill: None,
                origin: Some(origin),
            },
        )
        .await;
        drop(current);
    }

    /// Why Muse began a turn: a background task that just ended, else its
    /// goal while that is active.
    async fn begun_origin(&self) -> synchord_protocol::TurnOrigin {
        let notice = self
            .task_notice
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(summary) = notice.and_then(TaskNotice::current) {
            return synchord_protocol::TurnOrigin::BackgroundTask {
                summary: Some(summary),
            };
        }
        match self.snapshot.lock().await.goal.as_ref() {
            Some(goal) if goal.status == synchord_protocol::GoalStatus::Active => {
                synchord_protocol::TurnOrigin::Goal {
                    objective: Some(goal.objective.clone()),
                }
            }
            _ => synchord_protocol::TurnOrigin::Agent,
        }
    }

    /// A background task ended: the turn Muse begins about it is labelled
    /// with it (`TaskNotice`).
    async fn task_ended(&self, summary: String) {
        let running = self.current_turn.lock().await.is_some();
        *self
            .task_notice
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(TaskNotice::new(summary, running));
    }

    /// A turn ended: a task's end it ran over may be what Muse's next turn is
    /// about.
    fn turn_ended(&self) {
        if let Some(notice) = self
            .task_notice
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
        {
            notice.turn_ended();
        }
    }

    /// End the transcript rows of tools still running in the background: the
    /// conversation closed (`cancelled`) or its host is gone.
    async fn end_background_tools(&self, cancelled: bool) {
        let late = std::mem::take(&mut *self.late_tools.lock().await);
        for (turn, mut stream) in late {
            for event in stream.abandon(cancelled) {
                self.emit(Some(turn.clone()), event).await;
            }
        }
    }

    /// Send a command running in the foreground to the background
    /// (`task/background`), where it keeps running while Muse moves on.
    /// `false`: no such command runs now.
    pub(crate) async fn background_tool(
        &self,
        tool_call_id: &synchord_protocol::ToolCallId,
    ) -> Result<bool, String> {
        let Some(id) = crate::muse_msp_tools::task_id(tool_call_id) else {
            return Ok(false);
        };
        let tasks = self.snapshot.lock().await.tasks.clone();
        if !crate::muse_msp_tasks::MspTasks::backgroundable(tasks.as_ref(), id) {
            return Ok(false);
        }
        self.msp
            .call(
                "task/background",
                json!({
                    "commandId": command_id(),
                    "sessionId": self.msp_session_id.as_ref(),
                    "taskId": id,
                }),
            )
            .await
            .map_err(|error| {
                format!("Muse Code did not move the command to the background: {error}")
            })?;
        Ok(true)
    }

    /// Stop a task running in the background (`task/stop`). The ack only
    /// admits the stop -- Muse accepts one for a finished task too -- so the
    /// task's end is what its item then reports. `false`: none runs as `id`.
    pub(crate) async fn stop_task(&self, id: &str) -> Result<bool, String> {
        use crate::muse_msp_tasks::MspTasks;

        let tasks = self.snapshot.lock().await.tasks.clone();
        if !MspTasks::stoppable(tasks.as_ref(), id) {
            return Ok(false);
        }
        let (method, params) = self.stop_command(MspTasks::kind(tasks.as_ref(), id), id);
        self.msp
            .call(method, params)
            .await
            .map_err(|error| format!("Muse Code did not stop the task: {error}"))?;
        Ok(true)
    }

    /// The person's own words for a subagent: a note into one that runs
    /// (`subagent/sendMessage`), a follow-up for one whose result is ready
    /// (`subagent/followupTask`). Measured on Muse Code 1.4.4:
    /// both acks are admission-only; the note is queued on the running child,
    /// the follow-up runs the finished one again with a new result on the
    /// same item and a turn the parent begins; a stopped child takes neither.
    pub(crate) async fn message_task(&self, id: &str, prompt: &str) -> Result<bool, String> {
        let tasks = self.snapshot.lock().await.tasks.clone();
        let task = tasks
            .as_ref()
            .and_then(|tasks| tasks.items.iter().find(|task| task.id == id));
        let Some(task) = task else {
            return Err("That task does not belong to this conversation.".to_owned());
        };
        if task.kind.as_deref() != Some("subagent") {
            return Err("Only a subagent takes messages.".to_owned());
        }
        // Owner-closed is terminal: no follow-up runs it again.
        if self.closed_subagents.lock().await.contains(id) {
            return Err("That subagent has ended.".to_owned());
        }
        let prompt = prompt.trim();
        if prompt.is_empty() {
            return Err("A message to a subagent needs words".to_owned());
        }
        if prompt.len() > MESSAGE_LIMIT {
            return Err("That is too much to send a subagent at once".to_owned());
        }
        let running = task.status.as_deref() == Some("running");
        let method = if running {
            "subagent/sendMessage"
        } else if task.status.as_deref() == Some("completed") {
            "subagent/followupTask"
        } else {
            return Err("That subagent has ended.".to_owned());
        };
        match self
            .msp
            .call(
                method,
                json!({"commandId": command_id(), "sessionId": self.msp_session_id.as_ref(),
                    "subagentId": id, "body": prompt}),
            )
            .await
        {
            Ok(_) => Ok(true),
            // The child ended, or was stopped, between the view and the send.
            Err(error)
                if crate::muse_msp_goal::rejection(&error) == Some("subagent_state_ineligible") =>
            {
                Err(if running {
                    "That subagent already finished.".to_owned()
                } else {
                    "That subagent has ended.".to_owned()
                })
            }
            Err(error) => Err(format!("Muse Code did not send the message: {error}")),
        }
    }

    /// Hold a running workflow (`workflow/pause`). The ack only admits the
    /// hold: the run's end, or hold, is what its item then reports. `false`:
    /// no running workflow is `id`. Measured on Muse Code 1.4.4: the pause folds as the item's `paused` member with the
    /// in-flight child cancelled, and the held run offers no exit -- no
    /// resume exists, retry and skip are refused, and cancel no longer
    /// finds it -- so this is a hold, not a stop.
    /// A run the host says ended, while its items still show it live:
    /// the race settles a resumed run server-side with no report, and
    /// its task would otherwise show as running for ever. Mark it
    /// stalled, with nothing more offered on it; a later item update,
    /// if one ever comes, folds over this with fresher truth. Only
    /// ever marks a workflow shown as live: anything else is left for
    /// the fold.
    async fn mark_workflow_stalled(&self, id: &str) {
        let stalled = {
            let mut snapshot = self.snapshot.lock().await;
            let Some(tasks) = snapshot.tasks.as_mut() else {
                return;
            };
            let Some(task) = tasks.items.iter_mut().find(|task| task.id == id) else {
                return;
            };
            if task.kind.as_deref() != Some("workflow")
                || !matches!(task.status.as_deref(), Some("running" | "paused"))
            {
                return;
            }
            task.status = Some("stalled".to_owned());
            task.retryable = false;
            task.resumable = false;
            task.pausable = false;
            task.error = Some(
                "Muse Code ended this workflow without reporting it. It will not run on."
                    .to_owned(),
            );
            tasks.live_background.retain(|live| live.id != id);
            tasks.clone()
        };
        self.emit(
            None,
            synchord_protocol::SessionEventKind::TasksChanged { tasks: stalled },
        )
        .await;
    }

    /// One subagent task as the snapshot holds it, for the person's
    /// holds on the child.
    async fn subagent_task(&self, id: &str) -> Option<synchord_protocol::SessionTask> {
        self.snapshot
            .lock()
            .await
            .tasks
            .as_ref()
            .and_then(|tasks| tasks.items.iter().find(|task| task.id == id).cloned())
            .filter(|task| task.kind.as_deref() == Some("subagent"))
    }

    pub(crate) async fn pause_task(&self, id: &str) -> Result<bool, String> {
        use crate::muse_msp_tasks::MspTasks;

        // A subagent's hold is an interrupt (`subagent/interrupt`,
        // 1.4.8): it yields at the next boundary and folds as a
        // cancelled result the session can resume.
        if let Some(task) = self.subagent_task(id).await {
            if task.status.as_deref() != Some("running")
                || self.closed_subagents.lock().await.contains(id)
            {
                return Ok(false);
            }
            return match self
                .msp
                .call(
                    "subagent/interrupt",
                    json!({"commandId": command_id(), "sessionId": self.msp_session_id.as_ref(),
                        "subagentId": id, "reason": "Paused from Synchord"}),
                )
                .await
            {
                Ok(_) => Ok(true),
                Err(error) => {
                    if crate::muse_msp_goal::rejection(&error) == Some("subagent_unknown_child") {
                        Ok(false)
                    } else {
                        Err(format!("Muse Code did not interrupt the subagent: {error}"))
                    }
                }
            };
        }
        let tasks = self.snapshot.lock().await.tasks.clone();
        let pausable = MspTasks::stoppable(tasks.as_ref(), id)
            && MspTasks::kind(tasks.as_ref(), id) == Some("workflow");
        if !pausable {
            return Ok(false);
        }
        match self
            .msp
            .call(
                "workflow/pause",
                json!({"commandId": command_id(), "sessionId": self.msp_session_id.as_ref(),
                    "workflowRunId": id}),
            )
            .await
        {
            Ok(_) => Ok(true),
            Err(error) => {
                if run_ended(&error) {
                    self.mark_workflow_stalled(id).await;
                    return Err("That workflow has ended.".to_owned());
                }
                Err(format!("Muse Code did not pause the workflow: {error}"))
            }
        }
    }

    /// Restart a running workflow's live child (`workflow/childControl`
    /// retry, `task.retry`). The run's single live child at its latest
    /// attempt is resolved here; the accepted retry folds that attempt to
    /// `usage` and starts the next. `false`: no live workflow is `id`.
    /// Measured on Muse Code 1.4.4: a repeat names the new
    /// attempt, so repeats within `RETRY_COOLDOWN` are refused here --
    /// a rapid one completed the new attempt with no work.
    pub(crate) async fn retry_task(&self, id: &str) -> Result<bool, String> {
        // A stopped subagent runs again as a new attempt
        // (`subagent/reopen`, 1.4.8). An interrupted one resumes
        // instead, and a running or finished one refuses natively.
        if let Some(task) = self.subagent_task(id).await {
            let stopped =
                task.status.as_deref() == Some("cancelled") && !subagent_interrupted(&task);
            if !stopped || self.closed_subagents.lock().await.contains(id) {
                return Ok(false);
            }
            return match self
                .msp
                .call(
                    "subagent/reopen",
                    json!({"commandId": command_id(), "sessionId": self.msp_session_id.as_ref(),
                        "subagentId": id}),
                )
                .await
            {
                Ok(_) => Ok(true),
                Err(error) => {
                    if crate::muse_msp_goal::rejection(&error) == Some("subagent_unknown_child") {
                        Ok(false)
                    } else {
                        Err(format!("Muse Code did not reopen the subagent: {error}"))
                    }
                }
            };
        }
        let live = self
            .snapshot
            .lock()
            .await
            .tasks
            .clone()
            .as_ref()
            .and_then(|tasks| tasks.items.iter().find(|task| task.id == id))
            .is_some_and(|task| {
                task.kind.as_deref() == Some("workflow")
                    && task.status.as_deref() == Some("running")
            });
        if !live {
            return Ok(false);
        }
        let children = self
            .workflow_children
            .lock()
            .await
            .get(id)
            .cloned()
            .unwrap_or_default();
        let Some((child, attempt)) = crate::muse_msp_workflows::retry_target(&children) else {
            return Err(
                "That workflow has no single live child to retry. Refresh the tasks and try again."
                    .to_owned(),
            );
        };
        // Checked and recorded under one lock, before the retry is sent:
        // the fold's item notifications are handled on the inbox task,
        // and recording after the reply lost that race -- the one task
        // update the fold emits then kept `retryable` set, with nothing
        // after it to clear the flag. A concurrent retry now reads this
        // retry's fresh stamp and is refused as a rapid repeat.
        {
            let mut retried = self.retried_workflows.lock().await;
            if retried
                .get(id)
                .is_some_and(|accepted| accepted.elapsed() < RETRY_COOLDOWN)
            {
                return Err(
                    "That workflow was just retried. Wait for the new attempt before retrying again."
                        .to_owned(),
                );
            }
            retried.insert(id.to_owned(), Instant::now());
        }
        match self
            .msp
            .call(
                "workflow/childControl",
                json!({"commandId": command_id(), "sessionId": self.msp_session_id.as_ref(),
                    "workflowRunId": id, "childId": child, "attempt": attempt, "action": "retry"}),
            )
            .await
        {
            Ok(_) => Ok(true),
            Err(error) => {
                // Nothing was retried, so no cooldown runs: the next task
                // update may offer the retry again.
                self.retried_workflows.lock().await.remove(id);
                if run_ended(&error) {
                    self.mark_workflow_stalled(id).await;
                }
                match retry_refusal(&error) {
                    Some(words) => Err(words),
                    None => Err(format!("Muse Code did not retry the workflow: {error}")),
                }
            }
        }
    }

    /// Resume a held workflow (`workflow/resume`, `task.resume`). Only a
    /// paused run on a host of 1.4.6 or newer resumes: older hosts hold
    /// no resume and refuse plainly. The ack only admits the resume and
    /// drives a turn; the held item then unpauses without settling, and
    /// the run continues under its id. `false`: no held workflow is `id`.
    /// Measured on Muse Code 1.4.6; absent from 1.4.4.
    pub(crate) async fn resume_task(&self, id: &str) -> Result<bool, String> {
        // An interrupted subagent runs on where it yielded
        // (`subagent/resume`, 1.4.8). A stopped one reopens instead.
        if let Some(task) = self.subagent_task(id).await {
            if !subagent_interrupted(&task) || self.closed_subagents.lock().await.contains(id) {
                return Ok(false);
            }
            return match self
                .msp
                .call(
                    "subagent/resume",
                    json!({"commandId": command_id(), "sessionId": self.msp_session_id.as_ref(),
                        "subagentId": id}),
                )
                .await
            {
                Ok(_) => Ok(true),
                Err(error) => {
                    if crate::muse_msp_goal::rejection(&error) == Some("subagent_unknown_child") {
                        Ok(false)
                    } else {
                        Err(format!("Muse Code did not resume the subagent: {error}"))
                    }
                }
            };
        }
        let held = self
            .snapshot
            .lock()
            .await
            .tasks
            .clone()
            .as_ref()
            .and_then(|tasks| tasks.items.iter().find(|task| task.id == id))
            .is_some_and(|task| {
                task.kind.as_deref() == Some("workflow") && task.status.as_deref() == Some("paused")
            });
        if !held {
            return Ok(false);
        }
        if !host_supports_resume(&self.agent.version) {
            return Err(match host_triplet(&self.agent.version) {
                Some((major, minor, patch)) => format!(
                    "This host is Muse Code {major}.{minor}.{patch}: resuming a held workflow needs 1.4.6 or newer."
                ),
                None => "This host's Muse Code version is unknown: resuming a held workflow needs 1.4.6 or newer.".to_owned(),
            });
        }
        // Recorded under one lock before the resume is sent, like a retry:
        // a repeat would drive a second turn on the same run.
        {
            let mut resumed = self.resumed_workflows.lock().await;
            if resumed
                .get(id)
                .is_some_and(|accepted| accepted.elapsed() < RESUME_COOLDOWN)
            {
                return Err(
                    "That workflow was just resumed. Wait for its continuation before resuming again."
                        .to_owned(),
                );
            }
            resumed.insert(id.to_owned(), Instant::now());
        }
        match self
            .msp
            .call(
                "workflow/resume",
                json!({"commandId": command_id(), "sessionId": self.msp_session_id.as_ref(),
                    "workflowRunId": id}),
            )
            .await
        {
            Ok(_) => Ok(true),
            Err(error) => {
                // Nothing was resumed, so no cooldown runs: the next task
                // update may offer the resume again.
                self.resumed_workflows.lock().await.remove(id);
                if run_ended(&error) {
                    self.mark_workflow_stalled(id).await;
                }
                match resume_refusal(&error) {
                    Some(words) => Err(words),
                    None => Err(format!("Muse Code did not resume the workflow: {error}")),
                }
            }
        }
    }

    /// Close a subagent for good (`subagent/close`, `task.close`,
    /// 1.4.8): terminal on Muse's record. The live view folds nothing
    /// for it, so the session remembers the close, republishes its tasks
    /// without the child's controls and withholds them from every later
    /// view (`apply_close_gate`). `false`: no result-ready subagent is
    /// `id`.
    pub(crate) async fn close_task(&self, id: &str) -> Result<bool, String> {
        let Some(task) = self.subagent_task(id).await else {
            return Ok(false);
        };
        if !matches!(
            task.status.as_deref(),
            Some("completed" | "cancelled" | "failed")
        ) || self.closed_subagents.lock().await.contains(id)
        {
            return Ok(false);
        }
        match self
            .msp
            .call(
                "subagent/close",
                json!({"commandId": command_id(), "sessionId": self.msp_session_id.as_ref(),
                    "subagentId": id, "reason": "Closed from Synchord"}),
            )
            .await
        {
            Ok(_) => {}
            Err(error) => {
                if crate::muse_msp_goal::rejection(&error) == Some("subagent_unknown_child") {
                    return Ok(false);
                }
                // A second close -- one made before this record kept
                // closes, or a concurrent one that won -- is refused
                // `subagent_state_ineligible` by 1.4.8. Keep the gate below instead of reporting
                // a failure that would offer Close for ever.
                if crate::muse_msp_goal::rejection(&error) != Some("subagent_state_ineligible") {
                    return Err(format!("Muse Code did not close the subagent: {error}"));
                }
            }
        }
        self.closed_subagents.lock().await.insert(id.to_owned());
        // Kept with the session's own subagent record, so the close
        // survives a restart of the service. Best-effort beside the live
        // gate: an unreadable record leaves this process remembering.
        {
            let mut state = self.subagents.lock().await;
            if let Ok(views) = state.as_mut()
                && views.mark_closed(id)
            {
                self.persist_subagents(views);
            }
        }
        let view = {
            let mut snapshot = self.snapshot.lock().await;
            let Some(tasks) = snapshot.tasks.as_mut() else {
                return Ok(true);
            };
            if let Some(task) = tasks.items.iter_mut().find(|task| task.id == id) {
                withdraw_closed(task);
            }
            tasks.clone()
        };
        self.emit(
            None,
            synchord_protocol::SessionEventKind::TasksChanged { tasks: view },
        )
        .await;
        Ok(true)
    }

    /// Switch a skill (`skill/setActivation`): what Tools & extensions
    /// flips without the `muse skills enable/user-only/disable` shells,
    /// on a live conversation's host. `scope` is Muse's own (`bundled`,
    /// `user`, `project`); a plugin skill is refused `skillNotFound` and
    /// keeps the shell. The answer echoes the new activation, which
    /// confirms it.
    pub(crate) async fn set_skill_activation(
        &self,
        selector: &str,
        scope: &str,
        activation: SkillActivation,
    ) -> Result<(), String> {
        let activation = activation.as_msp();
        let answer = self
            .msp
            .call(
                "skill/setActivation",
                json!({"commandId": command_id(), "sessionId": self.msp_session_id.as_ref(),
                    "selector": selector, "scope": scope, "activation": activation}),
            )
            .await
            .map_err(|error| {
                // Not this session's, or never flippable: the shell says
                // the same for one that is gone.
                let gone = matches!(error,
                    synchord_protocol::RpcTransportError::Remote { data: Some(ref data), .. }
                    if data.get("kind").and_then(Value::as_str) == Some("skillNotFound"));
                if gone {
                    "That skill is no longer available. Refresh before switching it.".to_owned()
                } else {
                    format!("Muse Code did not switch the skill: {error}")
                }
            })?;
        if answer.get("activation").and_then(Value::as_str) != Some(activation) {
            return Err("The Agent did not confirm the skill setting.".into());
        }
        Ok(())
    }

    /// This conversation's child views, projected from its own session
    /// record. When the live task view names subagents the record does not
    /// have, that is a native gap (a memory-only host keeps no record), not
    /// a successful empty list.
    pub(crate) async fn list_subagents(
        &self,
    ) -> Result<synchord_protocol::ListSubagentsResponse, String> {
        let mut state = self.subagents.lock().await;
        let views = state.as_mut().map_err(|error| error.clone())?;
        crate::muse_msp_subagents::refresh(views, None);
        if views.children.is_empty() && self.has_subagent_tasks().await {
            return Err("Muse Code kept no record of this conversation's subagents".to_owned());
        }
        self.persist_subagents(views);
        Ok(views.list())
    }

    pub(crate) async fn read_subagent(
        &self,
        id: &str,
    ) -> Result<synchord_protocol::ReadSubagentResponse, String> {
        let read = {
            let mut state = self.subagents.lock().await;
            let views = state.as_mut().map_err(|error| error.clone())?;
            views.read(id)?;
            crate::muse_msp_subagents::refresh(views, Some(id));
            self.persist_subagents(views);
            views.read(id)?
        };
        // Reading a ready result is the consume `subagent/readResult`
        // names (1.4.8): the content already stands in the view, so the
        // wire call only tells Muse it was taken. Once per result,
        // best-effort: a refused or unanswered consume changes nothing
        // the person sees.
        if let Some(task) = self.subagent_task(id).await
            && matches!(
                task.status.as_deref(),
                Some("completed" | "cancelled" | "failed")
            )
            && !self.closed_subagents.lock().await.contains(id)
        {
            let key = format!(
                "{id}|{}|{}",
                task.summary.as_deref().unwrap_or_default(),
                task.error.as_deref().unwrap_or_default()
            );
            if self.read_results.lock().await.insert(key) {
                let _ = self
                    .msp
                    .call(
                        "subagent/readResult",
                        json!({"commandId": command_id(), "sessionId": self.msp_session_id.as_ref(),
                            "subagentId": id}),
                    )
                    .await;
            }
        }
        Ok(read)
    }

    fn persist_subagents(
        &self,
        views: &crate::subagent_views::Views<crate::muse_msp_subagents::NativeChild>,
    ) {
        let session = self.event_journal.session_id();
        if let Err(error) = views.save(self.event_journal.root(), session) {
            eprintln!("Cannot retain Muse Code child views: {error}");
        }
    }

    async fn has_subagent_tasks(&self) -> bool {
        self.snapshot
            .lock()
            .await
            .tasks
            .as_ref()
            .is_some_and(|tasks| {
                tasks
                    .items
                    .iter()
                    .any(|task| task.kind.as_deref() == Some("subagent"))
            })
    }

    /// How Muse stops a task of `kind`: a workflow by its run, a subagent by
    /// its id, any other task by its item id.
    fn stop_command(&self, kind: Option<&str>, id: &str) -> (&'static str, Value) {
        let session = self.msp_session_id.as_ref();
        match kind {
            Some("workflow") => (
                "workflow/cancel",
                json!({"commandId": command_id(), "sessionId": session, "workflowRunId": id}),
            ),
            Some("subagent") => (
                "subagent/stop",
                json!({"commandId": command_id(), "sessionId": session, "subagentId": id,
                    "reason": "Stopped from Synchord"}),
            ),
            _ => (
                "task/stop",
                json!({"commandId": command_id(), "sessionId": session, "taskId": id}),
            ),
        }
    }

    /// Record the goal as Muse now reports it, once per change.
    async fn goal_reported(&self, goal: Option<synchord_protocol::SessionGoal>) {
        if self.snapshot.lock().await.goal == goal {
            return;
        }
        self.emit(
            None,
            synchord_protocol::SessionEventKind::GoalChanged { goal },
        )
        .await;
    }

    /// `/goal`: Muse's session goal, which Muse keeps working toward on its
    /// own, one step after another, until its model reports it complete.
    ///
    /// The ack only admits the change: the goal itself arrives as
    /// `session/goalChanged`, and a step it begins as `turn/started`, both
    /// journaled from the view stream. What this returns is the goal as last
    /// reported, which that stream may still be about to replace.
    pub(crate) async fn set_goal(
        &self,
        action: synchord_protocol::SessionGoalAction,
    ) -> Result<Option<synchord_protocol::SessionGoal>, String> {
        self.turn_model.check()?;
        if self.turn_model.pending() {
            return Err("Wait for the one-turn model to finish before changing the goal.".into());
        }
        use crate::muse_msp_goal::{goal_command, goal_refusal, rejection, unfinished};

        let clearing = matches!(action, synchord_protocol::SessionGoalAction::Clear);
        let setting = matches!(action, synchord_protocol::SessionGoalAction::Set { .. });
        let (method, objective) = goal_command(action)?;
        // Muse would replace it; a goal in progress is not replaced silently.
        if setting && unfinished(self.snapshot.lock().await.goal.as_ref()) {
            return Err(
                "Muse already has a goal in progress. Clear it first with /goal clear.".to_owned(),
            );
        }
        let mut params = json!({
            "commandId": command_id(),
            "sessionId": self.msp_session_id.as_ref(),
        });
        if let Some(objective) = objective {
            params["objective"] = Value::String(objective);
        }
        match self.msp.call(method, params).await {
            Ok(_) => {}
            // Already gone, which is what clearing asks for.
            Err(error) if clearing && rejection(&error) == Some("missing_goal") => {
                self.goal_reported(None).await;
                return Ok(None);
            }
            Err(error) => return Err(goal_refusal(method, &error)),
        }
        Ok(self.snapshot.lock().await.goal.clone())
    }

    /// Settle what a dead host left pending, so the reopened conversation
    /// aligns with Muse's own record.
    ///
    /// Measured on 1.4.4: a host killed mid-approval leaves the approval
    /// pending with its turn suspended (`activeTurnId` null); a host killed
    /// mid-question leaves the question pending but its turn already
    /// cancelled by the resume. A fresh turn starts either way, so orphans
    /// block nothing -- but left alone they would sit in Muse's pending
    /// view with no dialog to settle them, and the resume re-issues each
    /// approval (under a NEW id) the moment the inbox starts. Settling here,
    /// before that, keeps one decision point: re-issued ids land in
    /// `settled_orphans` and are never announced.
    ///
    /// Approvals are refused, never approved: the turn they waited on is
    /// shown interrupted, and approving a tool call for a turn Synchord no
    /// longer follows would run it with no transcript. Resend to try again.
    /// Best-effort per item; a failure is noticed, never fatal to the open.
    async fn reconcile_pending(&self) {
        let listed = timeout(
            Duration::from_secs(10),
            self.msp.call(
                "approval/listPending",
                json!({"sessionId": self.msp_session_id.as_ref()}),
            ),
        )
        .await;
        let Ok(Ok(pending)) = listed else {
            return;
        };
        for approval in pending
            .get("approvals")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            self.settle_orphan_approval(approval).await;
        }
        for question in pending
            .get("userInputs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            self.settle_orphan_question(question).await;
        }
    }

    async fn settle_orphan_approval(&self, approval: &Value) {
        let (Ok(approval_id), Some(source_index), Ok(turn_id)) = (
            ApprovalId::parse(
                approval
                    .get("approvalId")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            ),
            approval
                .pointer("/currentRequirementId/sourceIndex")
                .and_then(Value::as_i64),
            TurnId::parse(
                approval
                    .get("turnId")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            ),
        ) else {
            return;
        };
        let Some(refusal) = refusal_choice(&parse_approval_choices(approval)) else {
            self.emit(
                Some(turn_id),
                synchord_protocol::SessionEventKind::Notice {
                    level: synchord_protocol::NoticeLevel::Warning,
                    text: "An approval left over from before the reopen offers no refusal and was left pending.".to_owned(),
                },
            )
            .await;
            return;
        };
        let decided = timeout(
            Duration::from_secs(10),
            self.msp.call(
                "approval/decide",
                json!({
                    "commandId": command_id(),
                    "sessionId": self.msp_session_id.as_ref(),
                    "approvalId": approval_id.as_str(),
                    "choiceId": refusal,
                    "requirementId": {
                        "approvalId": approval_id.as_str(),
                        "sourceIndex": source_index,
                    },
                }),
            ),
        )
        .await;
        // Suppressed either way: decided or not, no dialog is offered for
        // it; a refusal that lost its race only means it settled elsewhere.
        self.settled_orphans
            .lock()
            .await
            .insert(approval_id.as_str().to_owned());
        let tool = approval
            .get("toolName")
            .and_then(Value::as_str)
            .unwrap_or("A tool call");
        let text = if matches!(decided, Ok(Ok(_))) {
            format!(
                "{tool} was waiting for approval when this conversation closed; it was rejected. Resend to try again."
            )
        } else {
            format!(
                "{tool} was waiting for approval when this conversation closed; rejecting it failed and it was left pending."
            )
        };
        self.emit(
            Some(turn_id),
            synchord_protocol::SessionEventKind::Notice {
                level: synchord_protocol::NoticeLevel::Warning,
                text,
            },
        )
        .await;
    }

    async fn settle_orphan_question(&self, question: &Value) {
        let (Some(id), Ok(turn_id)) = (
            question
                .get("userInputId")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty()),
            TurnId::parse(
                question
                    .get("turnId")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            ),
        ) else {
            return;
        };
        cancel_user_input(
            self,
            self.msp_session_id.to_string(),
            id.to_owned(),
            "The turn it waited on ended while this conversation was closed.",
        );
        self.settled_orphans.lock().await.insert(id.to_owned());
        // A label, not the dialog: the first question's own words.
        let title = question
            .get("questions")
            .and_then(Value::as_array)
            .and_then(|questions| questions.first())
            .and_then(|first| {
                first
                    .get("question")
                    .or_else(|| first.get("header"))
                    .and_then(Value::as_str)
            })
            .filter(|text| !text.trim().is_empty())
            .unwrap_or("A question");
        let title: String = title.chars().take(120).collect();
        self.emit(
            Some(turn_id),
            synchord_protocol::SessionEventKind::Notice {
                level: synchord_protocol::NoticeLevel::Warning,
                text: format!(
                    "{title} was waiting for an answer when this conversation closed; it was cancelled."
                ),
            },
        )
        .await;
    }

    /// Withdraw a turn Muse queued but has not started (`turn/unqueue`,
    /// measured on 1.4.24: accepted, `turn/unqueued` follows naming the
    /// queueing command, and the message never runs; an id already
    /// launched is refused, never upgraded into a cancel). False where
    /// this session holds no such queued turn.
    pub(crate) async fn unqueue_native_turn(&self, turn_id: &TurnId) -> Result<bool, String> {
        if !self.native_queued.lock().await.contains_key(turn_id) {
            return Ok(false);
        }
        timeout(
            Duration::from_secs(5),
            self.msp.call(
                "turn/unqueue",
                json!({
                    "commandId": command_id(),
                    "sessionId": self.msp_session_id.as_ref(),
                    "turnId": turn_id.as_str(),
                }),
            ),
        )
        .await
        .map_err(|_| "Muse Code did not answer the withdrawal in time.".to_owned())?
        .map_err(|error| error.to_string())?;
        self.native_queued.lock().await.remove(turn_id);
        Ok(true)
    }

    /// A queued turn was withdrawn (here, or by another client): settle
    /// it as cancelled without a turn of its own ever having run.
    async fn queued_turn_withdrawn(&self, turn_id: &TurnId) {
        self.native_queued.lock().await.remove(turn_id);
        let mut current = self.current_turn.lock().await;
        if current.as_ref() != Some(turn_id) {
            return;
        }
        current.take();
        self.begun_by_muse
            .store(false, std::sync::atomic::Ordering::Relaxed);
        drop(current);
        let mut requested = self.cancel_requested.lock().await;
        if *requested == Some(turn_id.clone()) {
            requested.take();
        }
        drop(requested);
        self.emit(
            Some(turn_id.clone()),
            synchord_protocol::SessionEventKind::TurnCompleted {
                status: TurnStatus::Cancelled,
                stop_reason: "Withdrawn before it started.".to_owned(),
            },
        )
        .await;
    }

    pub async fn cancel_turn(&self, turn_id: &TurnId) -> bool {
        if self.current_turn.lock().await.as_ref() != Some(turn_id) {
            return false;
        }
        // Still only queued in Muse: withdraw it there. One that launched
        // in between is refused by Muse and takes the interrupt below.
        if self.native_queued.lock().await.contains_key(turn_id) {
            match self.unqueue_native_turn(turn_id).await {
                Ok(true) => {
                    self.queued_turn_withdrawn(turn_id).await;
                    return true;
                }
                Ok(false) => {}
                Err(_) => {
                    self.native_queued.lock().await.remove(turn_id);
                }
            }
        }
        *self.cancel_requested.lock().await = Some(turn_id.clone());
        // Read before the host hears of the stop: the turn's end it then
        // reports clears them here, and may be read first.
        let questions = self.inputs.pending_keys().await;
        // A turn stopped at a waiting question goes through the designed
        // gesture: the prompt settles as interrupted and the turn stops
        // with it. Each prompt is independent -- one's refusal (already
        // settled by an answer, an abort, or a racing stop) never blocks
        // the others -- and if none takes, the plain cancel still applies.
        let mut interrupted = HashSet::new();
        for question in &questions {
            if interrupt_user_input(self, question).await {
                interrupted.insert(question.clone());
            }
        }
        if interrupted.is_empty() {
            // The "user pressed stop" gesture on the runtime's priority
            // lane (1.4.4). No retract is paired with it: Muse
            // retracts only within ~70 ms of a turn's start, and a stop
            // through the desktop never arrived that soon -- not even one
            // pressed 3 ms after Send -- so the
            // feature was retired.
            // A shell turn runs outside any turn of Muse's: Muse names it
            // by the command id Synchord gave it, and an interrupt naming
            // Synchord's own turn id is refused `missing_run` while the
            // command runs on (measured on 1.4.24). Naming the command id
            // stops the command itself.
            let shell_command = {
                let shell = self.shell_turn.lock().await;
                shell
                    .as_ref()
                    .filter(|(_, id)| id == turn_id)
                    .map(|(command, _)| command.clone())
            };
            let sent = self
                .msp
                .call(
                    "turn/interrupt",
                    json!({
                        "commandId": command_id(),
                        "sessionId": self.msp_session_id.as_ref(),
                        "turnId": shell_command.as_deref().unwrap_or(turn_id.as_str()),
                    }),
                )
                .await;
            if sent.is_err() {
                crate::session::clear_failed_cancel_request(&self.cancel_requested, turn_id).await;
                return false;
            }
        }
        // The approvals and questions this turn was waiting on will never be
        // answered by the user now. Left pending they would sit in Muse's own
        // pending view and in the Desktop's dialog stack for a turn that has
        // stopped: approvals are denied, questions cancelled -- except the
        // ones the interrupt already settled.
        if let Some(team) = &self.team {
            team.cancel_turn(turn_id);
        }
        self.inputs.cancel_all().await;
        for question in &questions {
            if !interrupted.contains(question) {
                cancel_user_input(
                    self,
                    self.msp_session_id.to_string(),
                    question.clone(),
                    "The user stopped the turn.",
                );
            }
        }
        crate::session::cancel_pending_permissions(&self.pending_approvals).await;
        if self.live_view_lost.lock().await.is_some() {
            let mut current = self.current_turn.lock().await;
            if current.as_ref() == Some(turn_id) {
                self.restore_turn_model(Some(turn_id)).await;
                current.take();
                drop(current);
                self.emit(
                    Some(turn_id.clone()),
                    synchord_protocol::SessionEventKind::TurnCompleted {
                        status: TurnStatus::Cancelled,
                        stop_reason: STOPPED_UNSEEN.to_owned(),
                    },
                )
                .await;
            }
        }
        true
    }

    /// Muse is sending this conversation no live view: no message goes in
    /// unseen, and the composer says why. In a running turn the person is
    /// told the turn may still be going (`VIEW_LOST`), so it can be stopped.
    async fn close_for_lost_view(&self, running: Option<TurnId>) {
        let turn_id = {
            let mut snapshot = self.snapshot.lock().await;
            // Before the notice, so the checkpoint it writes carries the reason.
            snapshot.messages_closed = Some(VIEW_UNAVAILABLE.to_owned());
            running
                .clone()
                .or_else(|| snapshot.turns.last().map(|turn| turn.turn_id.clone()))
        };
        let text = if running.is_some() {
            VIEW_LOST
        } else {
            VIEW_UNAVAILABLE
        };
        self.emit(
            turn_id,
            synchord_protocol::SessionEventKind::Notice {
                level: synchord_protocol::NoticeLevel::Warning,
                text: text.to_owned(),
            },
        )
        .await;
    }

    /// Inject into the turn that is running.
    ///
    /// `expectedTurnId` is the host's race guard: it refuses rather than
    /// letting input meant for one turn land in the next, which is exactly the
    /// failure a client cannot detect on its own.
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
        if self.current_turn.lock().await.as_ref() != Some(turn_id) {
            return Ok(false);
        }
        self.msp
            .call(
                "turn/steer",
                json!({
                    "commandId": command_id(),
                    "sessionId": self.msp_session_id.as_ref(),
                    "expectedTurnId": turn_id.as_str(),
                    "input": msp_input(&prompt, skill.as_ref(), &images),
                }),
            )
            .await
            .map_err(|error| error.to_string())?;
        self.emit(
            Some(turn_id.clone()),
            synchord_protocol::SessionEventKind::TurnSteered {
                attachments,
                prompt: display_prompt,
                skill: skill.as_ref().map(|s| s.invocation()),
                mentions: Vec::new(),
            },
        )
        .await;
        Ok(true)
    }

    /// Answer a command Synchord runs itself, closing the synthetic turn it
    /// opened with what the command said.
    ///
    /// `/usage` and `/skills` reuse the exec transport's readers: they ask
    /// Muse's own CLI about files Muse owns, and the answer does not depend on
    /// which protocol this conversation is speaking. Publishing them only on
    /// exec is how a transport switch quietly costs the user features.
    /// `!command`: the workspace's shell, as Muse Code's terminal runs it
    /// (`session/userShell`, SS3.9). The command runs outside any turn of
    /// Muse's; its `userShell` item, named by this command id, is shown in a
    /// turn of Synchord's, which ends with it.
    async fn start_shell_turn(&self, prompt: String, command: String) -> Result<TurnId, String> {
        if !self.user_shell {
            return Err("Muse Code did not let this connection run shell commands.".to_owned());
        }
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
            synchord_protocol::SessionEventKind::TurnStarted {
                prompt,
                attachments: Vec::new(),
                mentions: Vec::new(),
                skill: None,
                origin: None,
            },
        )
        .await;
        let id = command_id();
        *self.shell_turn.lock().await = Some((id.clone(), turn_id.clone()));
        let started = tokio::time::timeout(
            Duration::from_secs(15),
            self.msp.call(
                "session/userShell",
                json!({"commandId": id, "sessionId": self.msp_session_id.as_ref(), "commandText": command}),
            ),
        )
        .await;
        let failure = match started {
            Ok(Ok(_)) => None,
            Ok(Err(error)) => Some(format!("Muse Code did not run the command: {error}")),
            Err(_) => Some("Muse Code did not take the command in time.".to_owned()),
        };
        if let Some(failure) = failure {
            self.shell_turn.lock().await.take();
            self.end_shell_turn(&turn_id, TurnStatus::Failed, failure)
                .await;
        }
        Ok(turn_id)
    }

    /// A `userShell` item: the row of the `!command` it belongs to, whose
    /// turn ends with it.
    async fn user_shell_item(&self, item: &Value) {
        let pending = self.shell_turn.lock().await.clone();
        let Some((id, turn_id)) = pending
            .filter(|(id, _)| item.get("commandId").and_then(Value::as_str) == Some(id.as_str()))
        else {
            return;
        };
        let Some(row) = crate::muse_msp_tools::user_shell_row(item) else {
            return;
        };
        if let (Some(item_id), Some((stored, _))) = (
            item.get("itemId").and_then(Value::as_str),
            crate::muse_msp_tools::stored_output(item),
        ) {
            self.keep_stored_output(item_id, stored).await;
        }
        let ended = matches!(&row, synchord_protocol::SessionEventKind::ToolCall { status, .. } if *status != synchord_protocol::ToolCallStatus::InProgress);
        let failed = matches!(&row, synchord_protocol::SessionEventKind::ToolCall { status, .. } if *status == synchord_protocol::ToolCallStatus::Failed);
        let cancelled = matches!(&row, synchord_protocol::SessionEventKind::ToolCall { status, .. } if *status == synchord_protocol::ToolCallStatus::Cancelled);
        self.emit(Some(turn_id.clone()), row).await;
        if ended {
            let mut pending = self.shell_turn.lock().await;
            if pending.as_ref().is_some_and(|(kept, _)| *kept == id) {
                pending.take();
            }
            drop(pending);
            let (status, reason) = if failed {
                (
                    TurnStatus::Failed,
                    "Muse Code could not run the command.".to_owned(),
                )
            } else if cancelled {
                (TurnStatus::Cancelled, "cancelled".to_owned())
            } else {
                (TurnStatus::Completed, "user_shell".to_owned())
            };
            self.end_shell_turn(&turn_id, status, reason).await;
        }
    }

    async fn end_shell_turn(&self, turn_id: &TurnId, status: TurnStatus, reason: String) {
        let mut current = self.current_turn.lock().await;
        if status == TurnStatus::Failed {
            self.emit(
                Some(turn_id.clone()),
                synchord_protocol::SessionEventKind::ProtocolError {
                    message: reason.clone(),
                },
            )
            .await;
        }
        self.emit(
            Some(turn_id.clone()),
            synchord_protocol::SessionEventKind::TurnCompleted {
                status,
                stop_reason: reason,
            },
        )
        .await;
        if current.as_ref() == Some(turn_id) {
            *current = None;
        }
    }

    async fn run_client_command(&self, turn_id: &TurnId, command: MspClientCommand) {
        use synchord_protocol::SessionEventKind;

        let workspace = self.snapshot.lock().await.workspace_path.clone();
        let (text, status) = match command {
            MspClientCommand::Usage => match crate::muse_cli::read_usage(
                &self.command,
                &workspace,
                self.msp_session_id.as_ref(),
            )
            .await
            {
                Ok(text) => (text, TurnStatus::Completed),
                Err(error) => (
                    format!("Muse usage query failed: {error}"),
                    TurnStatus::Failed,
                ),
            },
            MspClientCommand::Skills => {
                match crate::muse_cli::read_skills(
                    &self.command,
                    &workspace,
                    self.trusts_workspace(),
                )
                .await
                {
                    Ok(text) => (text, TurnStatus::Completed),
                    Err(error) => (
                        format!("Muse skills query failed: {error}"),
                        TurnStatus::Failed,
                    ),
                }
            }
            MspClientCommand::Compact => self.compact_session().await,
            MspClientCommand::Init { dry_run, force } => {
                match crate::muse_cli::run_init(&self.command, &workspace, dry_run, force).await {
                    Ok(text) => (text, TurnStatus::Completed),
                    Err(error) => (format!("Muse init failed: {error}"), TurnStatus::Failed),
                }
            }
        };
        // Held until the slot is free, as when a prompt turn ends.
        let mut current = self.current_turn.lock().await;
        self.emit(
            Some(turn_id.clone()),
            SessionEventKind::CommandOutput { text },
        )
        .await;
        self.emit(
            Some(turn_id.clone()),
            SessionEventKind::TurnCompleted {
                // The same two stop reasons the exec transport reports for a
                // client-side command, so the transcript reads the same either
                // way.
                stop_reason: match status {
                    TurnStatus::Completed => "client_command".to_owned(),
                    _ => "client_command_failed".to_owned(),
                },
                status,
            },
        )
        .await;
        if current.as_ref() == Some(turn_id) {
            *current = None;
        }
    }

    /// Compaction is admission-only and makes no turn of its own. A `noop` is
    /// reported rather than dressed up as success: "nothing to compact" is the
    /// answer the user needs when the context is still full.
    async fn compact_session(&self) -> (String, TurnStatus) {
        let outcome = self
            .msp
            .call(
                "session/compact",
                json!({
                    "commandId": command_id(),
                    "sessionId": self.msp_session_id.as_ref(),
                }),
            )
            .await;
        match outcome {
            Ok(result) => {
                let status = result.get("status").and_then(Value::as_str).unwrap_or("");
                if status == "noop" {
                    let reason = result
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("the host gave no reason");
                    (
                        format!("Muse compacted nothing: {reason}"),
                        TurnStatus::Completed,
                    )
                } else {
                    (
                        "Muse accepted the compaction request for this session.".to_owned(),
                        TurnStatus::Completed,
                    )
                }
            }
            Err(error) => (
                format!("Muse refused to compact: {error}"),
                TurnStatus::Failed,
            ),
        }
    }

    /// The live settings. `reasoning_effort` is held here and sent with every
    /// `turn/start`, and also sent as `session/setReasoningEffort` to set the
    /// session's standing default. The other two are commands to the host, and
    /// this reports what the host said rather than what was asked for.
    pub async fn set_config_option(
        &self,
        config_id: String,
        value: SessionConfigValue,
    ) -> Result<Vec<SessionConfigOption>, Box<dyn std::error::Error + Send + Sync>> {
        self.turn_model.check()?;
        if self.turn_model.pending() {
            return Err(
                "Wait for the one-turn model to finish before changing conversation settings."
                    .into(),
            );
        }
        let SessionConfigValue::String(value) = value else {
            return Err("Muse configuration values must be strings".into());
        };
        match config_id.as_str() {
            "model" => {
                let model = value.trim();
                if model.is_empty() {
                    // MSP's `ModelSelection` requires a `modelId`; there is no
                    // "unset" command. Refused rather than sent as an empty
                    // string, which the boundary would reject anyway.
                    return Err("MSP has no command to clear the model; pick one instead".into());
                }
                // The host's contributor mode is fixed when it starts.
                if self.contributor != model.ends_with(CONTRIBUTOR) {
                    return Err(if self.contributor {
                        "This conversation runs Muse's contributor models; start a new conversation for the others."
                    } else {
                        "Start a new conversation on a contributor model to use one."
                    }
                    .into());
                }
                // A switch must not carry the old tier into a model that does
                // not report it, and MSP has no way to take a standing default
                // back once it is set -- so the combination is refused before
                // the model moves, instead of being left in place invisibly or
                // quietly replaced by a neighbouring tier.
                if let Some(effort) = self.reasoning_effort.lock().await.as_deref() {
                    let provider = self.provider.lock().await.clone();
                    validate_reasoning_effort(
                        effort,
                        Some(model),
                        self.reported_efforts(provider.as_deref(), model).as_deref(),
                    )
                    .map_err(|reason| {
                        format!("{reason} Choose a tier {model} reports before switching to it.")
                    })?;
                }
                self.turn_model.explicit_change();
                // `SessionSetModelResult` carries only the ack, so the route
                // that took effect arrives on `session/modelChanged`; nothing
                // is read from the ack that the schema does not put there.
                self.set_native_model(model).await?;
                *self.model.lock().await = Some(model.to_owned());
            }
            "permission_mode" => {
                if crate::runs::readonly::journal(&self.event_journal) {
                    return Err(
                        "This is a read-only run evaluator conversation; its approval mode is held by the run.".into(),
                    );
                }
                if !muse_permission_mode(&value) {
                    return Err(format!("unsupported Muse approval mode: {value}").into());
                }
                let (wire_mode, sandboxed) = host_posture(&value);
                if sandboxed != self.sandboxed {
                    // The service restarts the host for this; reaching here
                    // would change approval and silently keep the sandbox.
                    return Err("Muse fixes its sandbox when its host starts; this change needs the conversation's host restarted".into());
                }
                let effective =
                    set_approval_mode(&self.msp, &self.msp_session_id, wire_mode).await?;
                *self.approval_mode.lock().await = effective;
            }
            "reasoning_effort" => {
                let model = self.model.lock().await.clone();
                let provider = self.provider.lock().await.clone();
                validate_reasoning_effort(
                    &value,
                    model.as_deref(),
                    model
                        .as_deref()
                        .and_then(|model| self.reported_efforts(provider.as_deref(), model))
                        .as_deref(),
                )?;
                // Stored only once the host has taken it. Storing first showed
                // a selection the session did not have, and a tier Muse newly
                // supports reaches it unchanged either way.
                send_reasoning_effort(&self.msp, &self.msp_session_id, &value).await?;
                *self.reasoning_effort.lock().await = Some(value);
            }
            "permission_profile" => {
                if crate::runs::readonly::journal(&self.event_journal) {
                    return Err(
                        "This is a read-only run evaluator conversation; its permission profile is held by the run.".into(),
                    );
                }
                let offered = self
                    .profiles
                    .iter()
                    .find(|row| row.available && row.id == value);
                if offered.is_none() {
                    return Err(format!(
                        "Muse Code does not offer the permission profile {value} for this conversation."
                    )
                    .into());
                }
                let applied = self
                    .msp
                    .call(
                        "session/setPermissionProfile",
                        json!({
                            "commandId": command_id(),
                            "sessionId": self.msp_session_id.as_ref(),
                            "profileId": value,
                        }),
                    )
                    .await
                    .map_err(|error| {
                        format!("Muse Code did not set the permission profile: {error}")
                    })?;
                // The committed snapshot is the answer, not the request:
                // a profile the host folded differently is shown as it is.
                *self.permission_profile.lock().await = applied
                    .pointer("/permissionState/profileId")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
                    .or(Some(value));
            }
            _ => return Err(format!("unsupported Muse configuration: {config_id}").into()),
        }
        Ok(self.publish_config_options().await)
    }

    /// The live settings, as the host and Muse's catalog currently describe
    /// them. The effort control used to report `medium` whenever nothing was
    /// selected, which named a tier the session had not been given.
    /// What this model reports, host first: the tiers its `model/list` row
    /// names (`variants`), else its cached catalog row. `None` is unknown,
    /// which forwards the person's value to Muse rather than judging it.
    fn reported_efforts(&self, provider: Option<&str>, model: &str) -> Option<Vec<String>> {
        if let Some(tiers) = self
            .listed_efforts
            .get(model)
            .filter(|tiers| !tiers.is_empty())
        {
            return Some(tiers.clone());
        }
        self.catalog
            .efforts_for(provider, model)
            .map(<[String]>::to_vec)
    }

    async fn config_options(&self) -> Vec<SessionConfigOption> {
        let model = self.model.lock().await.clone();
        let provider = self.provider.lock().await.clone();
        let reported = model
            .as_deref()
            .and_then(|model| self.reported_efforts(provider.as_deref(), model));
        let current = self.reasoning_effort.lock().await.clone();
        let mut options = msp_config_options(
            model.as_deref(),
            MspEffortState {
                current: current.as_deref(),
                reported: reported.as_deref(),
            },
            &self.approval_mode.lock().await,
            self.sandboxed,
            &self.available_models,
            self.sandbox_note.as_deref(),
        );
        crate::agent_registry::name_model_choices(&mut options, &self.model_words);
        // Muse's own profile catalog beside the approval mode (1.4.8):
        // a profile resolves the filesystem, network, approval and
        // reviewer axes at once, where the mode above is one axis of it.
        // Offered only where the host served a catalog at launch.
        if !self.profiles.is_empty() {
            let current = self.permission_profile.lock().await.clone();
            options.push(SessionConfigOption {
                id: "permission_profile".to_owned(),
                name: "Permission profile".to_owned(),
                description: Some(
                    if current.is_some() {
                        "Muse's own permission profiles, applied to the running session. A profile sets Muse's filesystem, network, approval and reviewer behavior together; the approval mode above remains the mode Muse reports separately."
                    } else {
                        "Muse's own permission profiles, applied to the running session. This conversation currently runs under Muse's launch settings with no profile named; picking one applies it from here on."
                    }
                    .to_owned(),
                ),
                category: Some("mode".to_owned()),
                current_value: SessionConfigValue::String(current.unwrap_or_default()),
                choices: self
                    .profiles
                    .iter()
                    .filter(|row| row.available)
                    .map(|row| SessionConfigChoice {
                        value: row.id.clone(),
                        name: row.label.clone(),
                        description: row.description.clone(),
                    })
                    .collect(),
                change_behavior: SessionConfigChangeBehavior::Live,
            });
        }
        options
    }

    async fn publish_config_options(&self) -> Vec<SessionConfigOption> {
        let options = self.config_options().await;
        self.snapshot.lock().await.config_options = options.clone();
        self.emit(
            None,
            synchord_protocol::SessionEventKind::ConfigOptionsChanged {
                config_options: options.clone(),
            },
        )
        .await;
        options
    }

    /// Give Muse's session the conversation's name (`session/rename`). Muse
    /// normalizes it -- 1.3.0 lowercases -- and keeps it in its own history.
    pub async fn rename_native(&self, name: &str) -> Result<(), String> {
        self.msp
            .call(
                "session/rename",
                json!({
                    "commandId": command_id(),
                    "sessionId": self.msp_session_id.as_ref(),
                    "name": name,
                }),
            )
            .await
            .map(|_| ())
            .map_err(|error| format!("Muse did not rename its session: {error}"))
    }

    pub async fn close(&self) {
        // The side is kept with its parent: stop following it here, and
        // it reopens when the parent does.
        self.detach_side_for_parent().await;
        self.inputs.cancel_all().await;
        if let Some(servers) = &self.desktop_mcp {
            servers.close();
        }
        if let Some(team) = &self.team {
            team.close();
        }
        self.stop_work().await;
        self.closing
            .store(true, std::sync::atomic::Ordering::Relaxed);
        // Background commands end with their host.
        self.end_background_tools(true).await;
        let _ = self.child.lock().await.start_kill();
        let mut usage = self.usage.lock().await;
        usage.status = synchord_protocol::SessionQuotaStatus::Closed;
        self.notify_usage(&mut usage).await;
    }

    /// Stop what this conversation runs before its host goes, as closing does
    /// for Codex and Grok Build. Muse starts each command in a session of its
    /// own, so a command still running -- in a turn or in the background --
    /// outlived a killed host (measured, 1.3.0). Muse settles
    /// each stop on the view stream, which is waited for, bounded.
    async fn stop_work(&self) {
        const WAIT: Duration = Duration::from_secs(3);
        let live = |tasks: Option<&synchord_protocol::SessionTasks>| {
            tasks.is_some_and(|tasks| tasks.observing && !tasks.live_background.is_empty())
        };
        let turn = self.current_turn.lock().await.clone();
        if let Some(turn) = &turn {
            let _ = timeout(WAIT, self.cancel_turn(turn)).await;
        }
        let tasks = self.snapshot.lock().await.tasks.clone();
        let background = live(tasks.as_ref());
        if background {
            let _ = timeout(
                WAIT,
                self.msp.call(
                    "task/stopAll",
                    json!({
                        "commandId": command_id(),
                        "sessionId": self.msp_session_id.as_ref(),
                    }),
                ),
            )
            .await;
            // A workflow is cancelled by its run and a subagent stopped by its
            // id, which `task/stopAll` names neither of.
            for task in tasks.iter().flat_map(|tasks| &tasks.live_background) {
                let kind = crate::muse_msp_tasks::MspTasks::kind(tasks.as_ref(), &task.id);
                if matches!(kind, Some("workflow" | "subagent")) {
                    let (method, params) = self.stop_command(kind, &task.id);
                    let _ = timeout(WAIT, self.msp.call(method, params)).await;
                }
            }
        }
        if turn.is_none() && !background {
            return;
        }
        // A stopped task is followed by a turn Muse begins about it: that is
        // stopped too, rather than paying for a reply no one will read.
        let mut cancelled = turn;
        let _ = timeout(WAIT, async {
            loop {
                let current = self.current_turn.lock().await.clone();
                match current {
                    Some(turn) if cancelled.as_ref() != Some(&turn) => {
                        self.cancel_turn(&turn).await;
                        cancelled = Some(turn);
                    }
                    None if !live(self.snapshot.lock().await.tasks.as_ref()) => break,
                    _ => {}
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
    }

    /// Whether this host granted `feedback` at `initialize`: only such a
    /// host takes `feedback/submit` at all, so the preview says so before
    /// the person fills anything in.
    pub(crate) fn feedback_available(&self) -> bool {
        self.feedback
    }

    /// One confirmed `/feedback` submit (`feedback/submit`): the call
    /// itself is the person's confirmation, so nothing here is sent
    /// before `muse_feedback` has shown it whole and been confirmed.
    pub(crate) async fn submit_feedback(&self, params: &Value) -> Result<Value, String> {
        self.msp
            .call("feedback/submit", params.clone())
            .await
            .map_err(|error| format!("Muse Code did not take the feedback: {error}"))
    }

    /// `/add-dir` for Muse Code: the folders this conversation reaches
    /// besides its workspace, in place of those given before. There is no
    /// wire call for the set itself; the next turn names it
    /// (`turn/start.workspaceRoots`, measured on 1.4.24), and a host
    /// started later is given it at `session/start` as before.
    pub(crate) async fn set_session_directories(
        &self,
        directories: &[String],
    ) -> Result<(), String> {
        let workspace = self.snapshot.lock().await.workspace_path.clone();
        let mut roots = workspace_roots(workspace.as_str(), directories);
        if roots.is_empty() {
            roots.push(workspace.as_str().to_owned());
        }
        *self.workspace_roots.lock().await = roots;
        self.roots_changed
            .store(true, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// Whether a change needs this conversation's host restarted: moving into
    /// or out of full access changes the sandbox, which a host fixes when it
    /// starts.
    pub fn needs_host_restart(&self, config_id: &str, mode: &str) -> bool {
        config_id == "permission_mode"
            && muse_permission_mode(mode)
            && host_posture(mode).1 != self.sandboxed
    }

    /// Close, and wait for the host to exit: Muse leases a session to the host
    /// that loaded it until that process is gone, so a host started for the
    /// same session before then is refused it (`sessionInUse`).
    pub async fn close_and_wait(&self) {
        self.close().await;
        let _ = timeout(Duration::from_secs(10), self.child.lock().await.wait()).await;
    }

    /// The plan allowance this session's host last observed. `refresh` mints
    /// a fresh reading on the host, which costs no model call.
    pub async fn quota(&self, refresh: bool) -> synchord_protocol::SessionQuota {
        if refresh {
            self.read_usage(true).await;
        }
        self.usage.lock().await.clone()
    }

    /// The host's allowance, without a model call either way. `usage/read`
    /// only repeats the host's last observation: a host that has not made a
    /// model call yet omits `usage` (a fresh `muse serve` measured on
    /// 2026-09-23 answered `{}`). `usage/refresh` mints a fresh reading
    /// instead (1.4.24: under a second, no model call); any
    /// refusal -- no Meta-account sign-in, a rate limit, an older Muse
    /// without the method -- falls back to `usage/read`. Until the first
    /// reading of either kind, the last reading any Muse conversation
    /// received stands in, with its time.
    async fn read_usage(&self, mint: bool) {
        if mint {
            let minted = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                self.msp.call("usage/refresh", json!({})),
            )
            .await;
            match minted {
                Ok(Ok(value)) => {
                    self.record_usage(value.get("usage")).await;
                    return;
                }
                _ => {
                    if self.closing.load(std::sync::atomic::Ordering::Relaxed) {
                        return;
                    }
                }
            }
        }
        let reply = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            self.msp.call("usage/read", json!({})),
        )
        .await;
        match reply {
            Ok(Ok(value)) => self.record_usage(value.get("usage")).await,
            _ => {
                let mut usage = self.usage.lock().await;
                if self.closing.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                // Keep any previous windows, visibly stale.
                usage.status = synchord_protocol::SessionQuotaStatus::Error;
                self.notify_usage(&mut usage).await;
            }
        }
    }

    async fn record_usage(&self, observed: Option<&Value>) {
        let root = self.event_journal.root();
        // A newer reading also changes Muse's card on Usage and accounts,
        // whether that page is open or not (`agent.health`).
        if observed.is_some_and(|observed| crate::muse_allowance::record(root, observed)) {
            crate::agent_health::announce_muse_reading(&self.desktop, root).await;
        }
        let mut usage = self.usage.lock().await;
        if self.closing.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let now = crate::muse_allowance::now_ms();
        let windows = observed
            .map(|observed| crate::muse_allowance::allowance(observed, now))
            .unwrap_or_default();
        if !windows.is_empty() {
            usage.windows = windows;
            usage.read_at_ms = observed
                .and_then(|value| value.get("observedAtMs"))
                .and_then(Value::as_u64);
            usage.status = synchord_protocol::SessionQuotaStatus::Ready;
        } else if let Some(kept) = crate::muse_allowance::last(root) {
            usage.windows = kept.windows(now);
            usage.read_at_ms = Some(kept.observed_at_ms);
            usage.status = synchord_protocol::SessionQuotaStatus::Ready;
        } else {
            // Nothing observed is not zero use.
            usage.status = synchord_protocol::SessionQuotaStatus::Unavailable;
        }
        self.notify_usage(&mut usage).await;
    }

    async fn notify_usage(&self, usage: &mut synchord_protocol::SessionQuota) {
        usage.revision += 1;
        let notification = synchord_protocol::SessionQuotaNotification {
            session_id: self.snapshot.lock().await.session_id.clone(),
            quota: usage.clone(),
        };
        let _ = self
            .desktop
            .notify("session.quota", serde_json::to_value(notification).unwrap())
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `workflow/childControl` refusals Muse Code sends, in words:
    /// past the end, or moved on. `already_terminal` is what a run the
    /// resume race settled server-side refuses with.
    #[test]
    fn retry_refusals_say_ended_or_moved_on() {
        let refused = |reason: &str| synchord_protocol::RpcTransportError::Remote {
            code: -32030,
            message: format!("workflow/childControl command 01a0 rejected: {reason}"),
            data: Some(json!({"commandId": "01a0", "kind": "commandRejected",
                "reason": reason, "retryable": false})),
        };
        for reason in ["missing_run", "already_terminal"] {
            assert_eq!(
                retry_refusal(&refused(reason)).as_deref(),
                Some("That workflow has ended.")
            );
            assert!(
                run_ended(&refused(reason)),
                "{reason} marks the run stalled"
            );
        }
        for reason in ["invalid_target", "stale_attempt"] {
            assert_eq!(
                retry_refusal(&refused(reason)).as_deref(),
                Some("That workflow already moved on. Refresh the tasks and try again.")
            );
            assert!(!run_ended(&refused(reason)), "{reason} moves on, not ends");
        }
        assert_eq!(
            retry_refusal(&synchord_protocol::RpcTransportError::ResponseDropped),
            None
        );
    }

    #[test]
    fn resume_runs_on_1_4_6_and_newer_only() {
        for version in [
            "1.4.6",
            "1.4.7",
            "1.5.0",
            "2.0.0",
            "1.10.0",
            "Muse Code 1.4.6 (1.4.6-R6000.1)",
        ] {
            assert!(host_supports_resume(version), "{version}");
        }
        for version in [
            "1.4.4",
            "1.4.5",
            "1.3.0",
            "Muse Code 1.4.4 (1.4.4-R5419.1)",
            "1.4",
            "tomorrow",
            "",
        ] {
            assert!(!host_supports_resume(version), "{version}");
        }
        assert_eq!(
            host_triplet("Muse Code 1.4.4 (1.4.4-R5419.1)"),
            Some((1, 4, 4))
        );
        assert_eq!(host_triplet("1.4"), None);
    }

    /// The `workflow/resume` refusals, in words: an ended run, or a host
    /// that misreported its version and holds no resume.
    #[test]
    fn resume_refusals_say_ended_or_too_old() {
        let refused = |reason: &str| synchord_protocol::RpcTransportError::Remote {
            code: -32030,
            message: format!("workflow/resume command 01a0 rejected: {reason}"),
            data: Some(json!({"commandId": "01a0", "kind": "commandRejected",
                "reason": reason, "retryable": false})),
        };
        for reason in ["missing_run", "already_terminal"] {
            assert_eq!(
                resume_refusal(&refused(reason)).as_deref(),
                Some("That workflow already ended.")
            );
        }
        let unknown = synchord_protocol::RpcTransportError::Remote {
            code: -32601,
            message: "Method not found".to_owned(),
            data: None,
        };
        assert_eq!(
            resume_refusal(&unknown).as_deref(),
            Some(
                "This host's Muse Code holds no resume: resuming a held workflow needs 1.4.6 or newer."
            )
        );
        assert_eq!(
            resume_refusal(&synchord_protocol::RpcTransportError::ResponseDropped),
            None
        );
    }

    /// `TurnInputPart` as the 1.4.1 schema defines it: `image` parts carry
    /// `mediaType` and `base64Data`.
    #[test]
    fn images_follow_the_text_as_input_parts() {
        let image = crate::attachments::NativeImage {
            media_type: "image/webp".to_owned(),
            data_base64: "UklG".to_owned(),
        };
        assert_eq!(
            msp_input("hi", None, &[]),
            json!([{"type": "text", "text": "hi"}])
        );
        assert_eq!(
            msp_input("look", None, std::slice::from_ref(&image)),
            json!([
                {"type": "text", "text": "look"},
                {"type": "image", "mediaType": "image/webp", "base64Data": "UklG"}
            ])
        );
        // An image alone, without an empty text part.
        assert_eq!(
            msp_input(" ", None, std::slice::from_ref(&image)),
            json!([{"type": "image", "mediaType": "image/webp", "base64Data": "UklG"}])
        );
    }

    /// `session/todoListChanged` as the 1.4.0 schema defines it.
    #[test]
    fn muse_to_do_lists_become_the_turns_plan() {
        use synchord_protocol::PlanEntryStatus;
        let plan = todo_plan(
            &json!({"sessionId": "s", "revision": 3, "sourceTool": "todo_write",
            "items": [
                {"text": "Read the parser", "status": "completed"},
                {"text": "Fix the bug", "status": "inProgress", "activeForm": "Fixing the bug"},
                {"text": "Rewrite it in Go", "status": "cancelled"},
                {"text": "Run the tests", "status": "pending"},
                {"text": " ", "status": "pending"},
                {"text": "Later", "status": "someday"}
            ]}),
        )
        .unwrap();
        let shown: Vec<_> = plan
            .iter()
            .map(|entry| (entry.content.as_str(), entry.status))
            .collect();
        assert_eq!(
            shown,
            [
                ("Read the parser", PlanEntryStatus::Completed),
                ("Fix the bug", PlanEntryStatus::InProgress),
                ("Rewrite it in Go", PlanEntryStatus::Cancelled),
                ("Run the tests", PlanEntryStatus::Pending),
            ]
        );
        // An emptied list clears the plan.
        assert_eq!(todo_plan(&json!({"items": []})), Some(Vec::new()));
        assert_eq!(todo_plan(&json!({})), None);
    }

    /// Only a new conversation gets the default. A reopened one keeps the mode
    /// it had, so a restart neither widens nor narrows its approvals -- and one
    /// whose saved settings name no mode keeps the sandbox it always had.
    #[test]
    fn a_tasks_end_labels_only_a_turn_muse_begins_soon_after() {
        let idle = TaskNotice::new("Run tests finished in the background".to_owned(), false);
        assert_eq!(
            idle.current().as_deref(),
            Some("Run tests finished in the background")
        );
        // Ended during a turn: it waits for that turn's end.
        let mut during = TaskNotice::new("Build finished in the background".to_owned(), true);
        assert!(during.until.is_none());
        during.turn_ended();
        assert!(during.current().is_some());
        let stale = TaskNotice {
            summary: "Old".to_owned(),
            until: Some(std::time::Instant::now() - Duration::from_secs(1)),
        };
        assert_eq!(stale.current(), None, "a later turn is not about it");
    }

    /// A contributor conversation saved with the base model's id -- as
    /// Muse names it on a contributor host, kept as said before -- beside
    /// the menu of twins only such a host offers, reopens as a contributor
    /// one; a plain conversation stays plain.
    #[test]
    fn a_saved_contributor_conversation_reopens_as_one() {
        let saved = |model: &str, menu: &[&str]| {
            let mut snapshot = crate::session::snapshot_saved_in("full-access");
            snapshot.config_options = msp_config_options(
                Some(model),
                MspEffortState {
                    current: None,
                    reported: None,
                },
                "allowAll",
                false,
                &menu.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>(),
                None,
            );
            snapshot
        };
        let twins = ["muse-wonder-1.0-contributor", "muse-spark-1.2-contributor"];
        let plain = ["muse-wonder-1.0", "muse-spark-1.2"];
        let restored = |model: &str, menu: &[&str]| restored_model(Some(&saved(model, menu)));
        assert_eq!(
            restored("muse-wonder-1.0", &twins).as_deref(),
            Some("muse-wonder-1.0-contributor")
        );
        assert_eq!(
            restored("muse-wonder-1.0-contributor", &twins).as_deref(),
            Some("muse-wonder-1.0-contributor")
        );
        assert_eq!(
            restored("muse-wonder-1.0", &plain).as_deref(),
            Some("muse-wonder-1.0")
        );
        // A menu that names no model says nothing about the kind.
        assert_eq!(
            restored("muse-wonder-1.0", &[]).as_deref(),
            Some("muse-wonder-1.0")
        );
        assert_eq!(restored("", &twins), None);
        assert_eq!(restored_model(None), None);
    }

    #[test]
    fn a_muse_conversation_runs_in_the_mode_asked_for_else_the_one_it_had() {
        use crate::session::snapshot_saved_in;
        assert_eq!(desired_permission_mode(None, None), "full-access");
        assert_eq!(
            desired_permission_mode(Some("onRequest"), None),
            "onRequest"
        );
        let asking = snapshot_saved_in("promptUnmatched");
        assert_eq!(
            desired_permission_mode(None, Some(&asking)),
            "promptUnmatched"
        );
        assert_eq!(
            desired_permission_mode(Some("denyUnmatched"), Some(&asking)),
            "denyUnmatched"
        );
        let unsandboxed = snapshot_saved_in("full-access");
        assert_eq!(
            desired_permission_mode(None, Some(&unsandboxed)),
            "full-access"
        );
        let mut unnamed = snapshot_saved_in("allowAll");
        unnamed.config_options.clear();
        assert_eq!(
            desired_permission_mode(None, Some(&unnamed)),
            "promptUnmatched"
        );
        assert_eq!(permission_choices()[0].value, MUSE_DEFAULT_PERMISSION_MODE);
    }

    /// Full access is `allowAll` in a host without its sandbox, and is shown
    /// only where both hold.
    #[test]
    fn init_takes_only_the_flags_muse_init_documents() {
        assert!(matches!(
            msp_init_command("/init"),
            Some(Ok(MspClientCommand::Init {
                dry_run: false,
                force: false
            }))
        ));
        assert!(matches!(
            msp_init_command(" /init --dry-run --force "),
            Some(Ok(MspClientCommand::Init {
                dry_run: true,
                force: true
            }))
        ));
        let refused = msp_init_command("/init the backend").unwrap().unwrap_err();
        assert!(refused.contains("`the`"), "{refused}");
        // Neither another command nor a word that merely starts like one.
        assert!(msp_init_command("/initialize").is_none());
        assert!(msp_init_command("please /init").is_none());
    }

    /// A conversation started on a contributor twin runs its host with the
    /// mode on and tells it the base model (measured on 1.4.8); one started
    /// on a plain model runs its host with the mode off, so Muse's own
    /// setting cannot turn it into its twin. One that
    /// names no model, and an older Muse, are left to Muse's setting.
    #[test]
    fn a_conversation_holds_its_host_to_the_kind_it_was_started_as() {
        let installed = "Muse Code 1.4.8 (1.4.8-R6256.1)";
        assert!(offers_contributor_override(installed));
        assert!(!offers_contributor_override(
            "Muse Code 1.4.7 (1.4.7-R6100.2)"
        ));
        assert!(!offers_contributor_override("muse"));
        assert_eq!(
            contributor_override(installed, Some("muse-spark-1.2-contributor")),
            Some(true)
        );
        assert_eq!(
            contributor_override(installed, Some("muse-spark-1.2")),
            Some(false)
        );
        assert_eq!(
            contributor_override("Muse Code 1.4.13 (1.4.13-R6996.1)", Some("muse-wonder-1.0")),
            Some(false)
        );
        assert_eq!(contributor_override(installed, None), None);
        assert_eq!(
            contributor_override("Muse Code 1.4.6", Some("muse-spark-1.2-contributor")),
            None
        );
        assert_eq!(
            wire_model("muse-spark-1.2-contributor", true),
            "muse-spark-1.2"
        );
        assert_eq!(
            wire_model("muse-spark-1.2-contributor", false),
            "muse-spark-1.2-contributor"
        );
        assert_eq!(
            shown_model("muse-spark-1.2", true),
            "muse-spark-1.2-contributor"
        );
        assert_eq!(
            shown_model("muse-spark-1.2-contributor", true),
            "muse-spark-1.2-contributor"
        );
        assert_eq!(shown_model("muse-spark-1.2", false), "muse-spark-1.2");
        // Its menu offers the listed models' twins, in Muse's own words.
        let catalog = crate::muse_catalog::MuseCatalog::from_rows(
            crate::muse_catalog::parse_catalog_file(
                r#"{"provider_id":"meta","rows":[
              {"model_id":"muse-spark-1.3","visibility":"visible","release_date":"2026-09-02"},
              {"model_id":"muse-spark-1.3-contributor","visibility":"hidden","release_date":"2026-09-02",
               "description":"Your content, including inter-session messages, may be used for product improvement."},
              {"model_id":"muse-spark-1.2","visibility":"visible","release_date":"2026-08-05"}
            ]}"#,
            ),
        );
        let listed = vec![
            AgentModel {
                id: "muse-spark-1.3".into(),
                aliases: None,
                name: None,
                description: None,
            },
            AgentModel {
                id: "muse-spark-1.2".into(),
                aliases: None,
                name: None,
                description: None,
            },
        ];
        let twins = contributor_models(&listed, &catalog);
        assert_eq!(
            twins
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            ["muse-spark-1.3-contributor"]
        );
        assert_eq!(
            twins[0].name.as_deref(),
            Some("Muse Spark 1.3 (Contributor)")
        );
        assert!(
            twins[0]
                .description
                .as_deref()
                .unwrap()
                .contains("product improvement")
        );
    }

    #[test]
    fn full_access_is_allow_all_without_the_sandbox() {
        assert_eq!(host_posture("full-access"), ("allowAll", false));
        assert_eq!(host_posture("allowAll"), ("allowAll", true));
        assert_eq!(host_posture("onRequest"), ("onRequest", true));
        assert_eq!(shown_permission_mode("allowAll", false), "full-access");
        assert_eq!(shown_permission_mode("allowAll", true), "allowAll");
        // Another client can change the mode of an unsandboxed session; it is
        // shown as itself, with the sandbox's absence in the description.
        assert_eq!(shown_permission_mode("onRequest", false), "onRequest");
        let options = msp_config_options(
            None,
            MspEffortState::default(),
            "onRequest",
            false,
            &[],
            None,
        );
        let description = options[0].description.as_deref().unwrap();
        assert!(description.contains("without its sandbox"), "{description}");
    }

    #[test]
    fn an_unavailable_sandbox_is_said_beside_the_mode_and_nowhere_else() {
        // The host's own answers, as the schema spells them: only
        // `unavailable` speaks, an absent field is unknown, and no reason
        // is invented where none was sent.
        assert_eq!(sandbox_note(Some("available"), None, Some("windows")), None);
        assert_eq!(sandbox_note(None, None, Some("windows")), None);
        assert_eq!(
            sandbox_note(Some("later-value"), None, Some("windows")),
            None
        );
        let windows = sandbox_note(Some("unavailable"), None, Some("windows")).unwrap();
        assert!(windows.contains("muse sandbox windows setup"), "{windows}");
        assert!(windows.contains("does not run it for you"), "{windows}");
        let linux = sandbox_note(
            Some("unavailable"),
            Some("userNamespacesDenied"),
            Some("linux"),
        )
        .unwrap();
        assert!(linux.contains("user namespaces are denied"), "{linux}");
        let bare = sandbox_note(Some("unavailable"), None, Some("linux")).unwrap();
        assert!(!bare.contains("denied"), "{bare}");
        // Said on a sandboxed host's mode, where the person picks it; an
        // unsandboxed host runs no sandbox and carries no such warning.
        let note = sandbox_note(Some("unavailable"), None, Some("windows"));
        let sandboxed = msp_config_options(
            None,
            MspEffortState::default(),
            "onRequest",
            true,
            &[],
            note.as_deref(),
        );
        assert!(
            sandboxed[0]
                .description
                .as_deref()
                .unwrap()
                .contains("muse sandbox windows setup")
        );
        let unsandboxed = msp_config_options(
            None,
            MspEffortState::default(),
            "allowAll",
            false,
            &[],
            note.as_deref(),
        );
        assert!(
            !unsandboxed[0]
                .description
                .as_deref()
                .unwrap()
                .contains("windows setup")
        );
    }

    /// Muse 1.4.6: Wonder 1.0 is newer than Spark 1.3 though its
    /// number is lower, so `releaseDate` orders the menu; Wonder is named.
    #[test]
    fn listed_models_put_the_newest_release_first() {
        let listed = listed_models(&json!({"models": [
            {"modelId": "muse-spark-1.3", "displayLabel": "muse-spark-1.3", "releaseDate": "2026-09-02"},
            {"modelId": "muse-spark-1.2", "displayLabel": "muse-spark-1.2", "releaseDate": "2026-08-05"},
            {"modelId": "muse-wonder-1.0", "displayLabel": "muse-wonder-1.0", "releaseDate": "2026-10-12"}
        ]}));
        let ids: Vec<_> = listed.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ids, ["muse-wonder-1.0", "muse-spark-1.3", "muse-spark-1.2"]);
        assert_eq!(listed[0].name.as_deref(), Some("Muse Wonder 1.0"));
    }

    /// Muse 1.4.7: a row's `variants` is its complete tier
    /// set; `reasoningEffortVariants` beside it is only the described
    /// subset (empty on two of the three real rows) and must not shrink
    /// the menu. An older row naming nothing contributes nothing.
    #[test]
    fn listed_efforts_read_variants_never_the_described_subset() {
        let efforts = listed_efforts(&json!({"models": [
            {"modelId": "muse-wonder-1.0", "variants": ["minimal", "low", "medium", "high", "xhigh", "max"],
             "defaultReasoningEffort": "high", "reasoningEffortVariants": []},
            {"modelId": "muse-spark-1.2", "variants": ["minimal", "low", "medium", "high", "xhigh"],
             "defaultReasoningEffort": "high",
             "reasoningEffortVariants": [{"tier": "xhigh", "description": "deepest"}]},
            {"modelId": "muse-old", "reasoningEffortVariants": [{"tier": "low"}]},
            {"modelId": "muse-unknown", "variants": "unknown"}
        ]}));
        assert_eq!(
            efforts["muse-wonder-1.0"],
            ["minimal", "low", "medium", "high", "xhigh", "max"]
        );
        assert_eq!(
            efforts["muse-spark-1.2"],
            ["minimal", "low", "medium", "high", "xhigh"]
        );
        assert!(!efforts.contains_key("muse-old"));
        assert!(!efforts.contains_key("muse-unknown"));
    }

    /// MSP 1.3.0's `model/list` declares `displayLabel` and `description` on
    /// every row; the menu shows them, and a null description stays absent.
    #[test]
    fn listed_models_keep_the_hosts_label_and_description() {
        let listed = listed_models(&json!({"models": [
            {"modelId": "muse-spark-1.3-contributor", "displayLabel": "muse-spark-1.3-contributor",
             "description": "Your content, including inter-session messages, may be used for product improvement."},
            {"modelId": "muse-spark-1.3", "displayLabel": "muse-spark-1.3", "description": null},
            {"displayLabel": "no id"}
        ]}));
        assert_eq!(listed.len(), 2);
        let contributor = listed
            .iter()
            .find(|model| model.id == "muse-spark-1.3-contributor")
            .unwrap();
        assert_eq!(
            contributor.name.as_deref(),
            Some("Muse Spark 1.3 (Contributor)")
        );
        assert!(
            contributor
                .description
                .as_deref()
                .unwrap()
                .contains("product improvement")
        );
        assert_eq!(
            listed
                .iter()
                .find(|model| model.id == "muse-spark-1.3")
                .unwrap()
                .description,
            None
        );
        let mut options = msp_config_options(
            None,
            MspEffortState::default(),
            "allowAll",
            true,
            &["muse-spark-1.3-contributor".to_owned()],
            None,
        );
        crate::agent_registry::name_model_choices(&mut options, &listed);
        let model = options.iter().find(|option| option.id == "model").unwrap();
        assert!(
            model.choices[0]
                .description
                .as_deref()
                .unwrap()
                .contains("product improvement")
        );
    }

    /// The boundary rejects a v4, and it rejected one of these during the
    /// probe. The check is on the bits the protocol reads rather than on the
    /// string's shape, because a v4 is also 36 characters with hyphens in the
    /// same places.
    #[test]
    fn command_ids_are_uuidv7() {
        for _ in 0..64 {
            let id = command_id();
            let hex: String = id.chars().filter(|character| *character != '-').collect();
            assert_eq!(hex.len(), 32, "{id} is not a UUID");
            assert_eq!(&hex[12..13], "7", "{id} is not version 7");
            let variant = u8::from_str_radix(&hex[16..17], 16).expect("variant nibble is hex");
            assert!((0x8..=0xb).contains(&variant), "{id} has a bad variant");
        }
    }

    /// Two ids minted in the same millisecond must still differ: MSP keys
    /// commands by this, and a collision would misattribute an ack.
    #[test]
    fn command_ids_are_unique_within_a_millisecond() {
        let ids: std::collections::HashSet<String> = (0..500).map(|_| command_id()).collect();
        assert_eq!(ids.len(), 500);
    }

    /// UUIDv7 sorts by mint time, and the host relies on that. A timestamp
    /// written little-endian would still pass the version check above.
    #[test]
    fn command_ids_carry_the_current_time() {
        let id = command_id();
        let hex: String = id.chars().filter(|character| *character != '-').collect();
        let stamp = u64::from_str_radix(&hex[..12], 16).expect("the timestamp is hex");
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after 1970")
            .as_millis() as u64;
        assert!(
            now.abs_diff(stamp) < 5_000,
            "{stamp} is not the current millisecond ({now})"
        );
    }

    fn choices(decisions: &[(&str, &str)]) -> Value {
        json!({
            "availableChoices": decisions
                .iter()
                .map(|(id, decision)| json!({
                    "choiceId": id,
                    "label": format!("choice {id}"),
                    "decision": decision,
                    "scope": "once",
                }))
                .collect::<Vec<_>>(),
        })
    }

    #[test]
    fn a_dismissed_approval_falls_back_to_a_choice_that_refuses() {
        let parsed = parse_approval_choices(&choices(&[
            ("yes", "approved"),
            ("always", "approvedForSession"),
            ("no", "denied"),
        ]));
        assert_eq!(parsed.len(), 3);
        assert_eq!(refusal_choice(&parsed).as_deref(), Some("no"));
    }

    #[test]
    fn an_approvals_write_path_comes_from_its_subject_then_its_arguments() {
        let subject = json!({"toolName": "write_file",
            "subject": {"kind": "fileAccess", "access": "write", "path": "named.txt"},
            "rawArgs": "{}"});
        assert_eq!(
            approval_write_path(&subject),
            Some(PathBuf::from("named.txt"))
        );
        let arguments = json!({"toolName": "edit_file",
            "rawArgs": "{\"path\":\"from-args.txt\",\"content\":\"x\"}"});
        assert_eq!(
            approval_write_path(&arguments),
            Some(PathBuf::from("from-args.txt"))
        );
        let unnamed = json!({"toolName": "write_file", "rawArgs": "not json"});
        assert_eq!(approval_write_path(&unnamed), None);
        let read = json!({"toolName": "read_file",
            "subject": {"kind": "fileAccess", "access": "read", "path": "named.txt"}});
        assert_eq!(approval_write_path(&read), None);
        let shell = json!({"toolName": "bash",
            "subject": {"kind": "shell", "command": "touch held.txt"}});
        assert_eq!(approval_write_path(&shell), None);
    }

    #[test]
    fn a_write_into_the_state_folder_is_told_from_one_in_the_project() {
        let base = std::env::temp_dir().join(format!("muse-state-{}", std::process::id()));
        let workspace = real_path(&base.join("project"));
        let state = real_path(&base.join("state"));
        let writes = |path: PathBuf| writes_state(&path, &workspace, &state);
        assert!(writes(
            state.join("session-tool-restrictions").join("x.json")
        ));
        assert!(writes(
            workspace.join("..").join("state").join("state.json")
        ));
        for path in [
            workspace.join("src").join("main.rs"),
            workspace.join(".git").join("config"),
            workspace.join(".claude").join("settings.json"),
            base.join("outside.txt"),
            PathBuf::from("relative.txt"),
        ] {
            assert!(!writes(path.clone()), "{path:?}");
        }
    }

    /// The failure this guards is the one that matters: if an approving choice
    /// were ever treated as the fallback, dismissing the dialog would run the
    /// tool call. So every decision that approves is asserted not to refuse.
    #[test]
    fn no_approving_decision_is_ever_the_fallback() {
        for decision in ["approved", "approvedForSession", "approvedPolicyAmendment"] {
            assert!(!decision_refuses(decision), "{decision} must not refuse");
        }
        for decision in ["denied", "deniedPolicyAmendment", "abort"] {
            assert!(decision_refuses(decision), "{decision} must refuse");
        }
    }

    /// `ApprovalDecision` is open, so an unknown value must not become the
    /// fallback by accident.
    #[test]
    fn an_unknown_decision_does_not_refuse_on_its_own() {
        assert!(!decision_refuses("someLaterDecision"));
        let parsed = parse_approval_choices(&choices(&[("later", "someLaterDecision")]));
        assert_eq!(refusal_choice(&parsed), None);
    }

    #[test]
    fn choices_without_the_required_fields_are_dropped() {
        let parsed = parse_approval_choices(&json!({
            "availableChoices": [
                {"choiceId": "kept", "label": "Kept", "decision": "denied"},
                {"choiceId": "no label", "decision": "denied"},
                {"label": "no id", "decision": "denied"},
            ],
        }));
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].option.option_id, "kept");
        assert_eq!(parse_approval_choices(&json!({})).len(), 0);
    }

    #[test]
    fn the_approval_mode_choices_are_the_protocols_closed_enum() {
        let options = msp_config_options(
            None,
            MspEffortState::default(),
            "promptUnmatched",
            true,
            &[],
            None,
        );
        let mode = options
            .iter()
            .find(|option| option.id == "permission_mode")
            .expect("the approval mode is published");
        let values: Vec<&str> = mode
            .choices
            .iter()
            .map(|choice| choice.value.as_str())
            .collect();
        // After Synchord's own full access, quoted from `ApprovalMode`, which
        // the schema marks closed: a client "selects a preconfigured mode and
        // can never construct one".
        assert_eq!(
            values,
            [
                "full-access",
                "allowAll",
                "promptUnmatched",
                "onRequest",
                "denyUnmatched"
            ]
        );
        assert_eq!(
            mode.current_value,
            SessionConfigValue::String("promptUnmatched".to_owned())
        );
    }

    /// Configuration uses the shared domain ids without changing identity.
    #[test]
    fn configuration_keeps_the_shared_domain_ids() {
        let options = msp_config_options(
            None,
            MspEffortState::default(),
            "onRequest",
            true,
            &[],
            None,
        );
        let ids: Vec<&str> = options.iter().map(|option| option.id.as_str()).collect();
        assert_eq!(ids, ["permission_mode", "model", "reasoning_effort"]);
    }

    /// `max` and `ultra` are two of the eight spellings the wire enum carries
    /// and they are never each other. Which of them a model takes is the
    /// catalog's answer, per model, and the menu is exactly that answer.
    #[test]
    fn each_model_offers_the_tiers_its_own_catalog_row_reports() {
        let catalog = crate::muse_catalog::tests::installed();
        let menu = |model: &str| {
            let reported = catalog.efforts_for(Some("meta"), model);
            let options = msp_config_options(
                Some(model),
                MspEffortState {
                    current: None,
                    reported,
                },
                "promptUnmatched",
                true,
                &[],
                None,
            );
            options
                .into_iter()
                .find(|option| option.id == "reasoning_effort")
                .unwrap()
        };
        for model in ["muse-spark-1.3", "muse-spark-1.3-contributor"] {
            let effort = menu(model);
            let values: Vec<&str> = effort
                .choices
                .iter()
                .map(|choice| choice.value.as_str())
                .collect();
            // In the protocol's own order, so the control's scale is Muse's.
            assert_eq!(values, ["minimal", "low", "medium", "high", "xhigh", "max"]);
            assert!(
                validate_reasoning_effort("max", Some(model), catalog.efforts_for(None, model))
                    .is_ok()
            );
            assert!(effort.description.as_deref().unwrap().contains(model));
        }
        let older = menu("muse-spark-1.2");
        assert!(!older.choices.iter().any(|choice| choice.value == "max"));
        let refused = validate_reasoning_effort(
            "max",
            Some("muse-spark-1.2"),
            catalog.efforts_for(None, "muse-spark-1.2"),
        )
        .unwrap_err();
        assert!(refused.contains("muse-spark-1.2"), "{refused}");
        assert!(
            refused.contains("minimal, low, medium, high, xhigh"),
            "{refused}"
        );
        // Nothing offers `ultra`, and nothing renames it to `max` either.
        for model in [
            "muse-spark-1.3",
            "muse-spark-1.3-contributor",
            "muse-spark-1.2",
        ] {
            assert!(
                !menu(model)
                    .choices
                    .iter()
                    .any(|choice| choice.value == "ultra")
            );
        }
    }

    /// An undescribed model is unknown, not unsupported: the value goes to
    /// Muse unchanged and the contract says so where the user reads it.
    #[test]
    fn an_undescribed_model_offers_no_menu_and_forwards_what_it_is_given() {
        assert!(validate_reasoning_effort("ultra", Some("muse-spark-9"), None).is_ok());
        assert!(validate_reasoning_effort("anything-later", None, None).is_ok());
        let effort = msp_config_options(
            Some("muse-spark-9"),
            MspEffortState::default(),
            "promptUnmatched",
            true,
            &[],
            None,
        )
        .into_iter()
        .find(|option| option.id == "reasoning_effort")
        .unwrap();
        assert!(effort.choices.is_empty());
        assert_eq!(
            effort.current_value,
            SessionConfigValue::String(String::new())
        );
        let description = effort.description.unwrap();
        assert!(
            description.contains("does not describe this model"),
            "{description}"
        );
        assert!(description.contains("/effort"), "{description}");

        // A model that reports an empty list has answered: it takes none.
        let none = validate_reasoning_effort("high", Some("bare"), Some(&[])).unwrap_err();
        assert!(none.contains("reports no reasoning tier"), "{none}");
    }

    #[test]
    fn the_model_choices_come_from_the_catalog() {
        let catalog = vec!["one".to_owned(), "two".to_owned()];
        let options = msp_config_options(
            Some("two"),
            MspEffortState::default(),
            "allowAll",
            true,
            &catalog,
            None,
        );
        let model = options
            .iter()
            .find(|option| option.id == "model")
            .expect("the model is published");
        assert_eq!(
            model.current_value,
            SessionConfigValue::String("two".to_owned())
        );
        assert_eq!(model.choices.len(), 2);
        // An empty catalog is a supported configuration, not a failure.
        let empty =
            msp_config_options(None, MspEffortState::default(), "allowAll", true, &[], None);
        let model = empty
            .iter()
            .find(|option| option.id == "model")
            .expect("the model is still published");
        assert!(model.choices.is_empty());
        assert_eq!(
            model.current_value,
            SessionConfigValue::String(String::new())
        );
    }

    /// Muse's durable name is the person's title; its derived title is
    /// the first prompt and stays derived. Blanks are no title.
    #[test]
    fn muse_native_title_prefers_the_durable_name() {
        use synchord_protocol::SessionTitleSource as Source;
        let read = |session: Value| muse_native_title(&json!({"session": session}), |_| false);
        assert_eq!(
            read(json!({"name": " probe renamed title ", "title": "First prompt"})),
            Some(("probe renamed title".to_owned(), Source::User))
        );
        assert_eq!(
            read(json!({"title": "Reply with exactly the word PEAR."})),
            Some((
                "Reply with exactly the word PEAR.".to_owned(),
                Source::Derived
            ))
        );
        assert_eq!(read(json!({"name": "  ", "title": ""})), None);
        assert_eq!(read(json!({})), None);
        assert_eq!(muse_native_title(&json!({}), |_| false), None);
        // A name Muse gave a terminal session at random is not the person's:
        // the first prompt stands.
        assert_eq!(
            muse_native_title(
                &json!({"session": {"name": "maple-umbriel", "title": "First prompt"}}),
                |name| name == "maple-umbriel"
            ),
            Some(("First prompt".to_owned(), Source::Derived))
        );
    }

    /// The record says who named a session: Muse at random, or a rename.
    #[test]
    fn a_name_muse_allocated_is_told_from_a_rename_by_its_record() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        let changed = |name: &str, source: &str| {
            json!({"payload_type": "session.name.changed",
                "payload": {"new_name": name, "previous_name": null, "source": source}})
            .to_string()
        };
        std::fs::write(
            &path,
            [
                changed("maple-umbriel", "automatic"),
                r#"{"payload_type":"runtime.session","payload":{"event":{"kind":"started"}}}"#
                    .to_owned(),
                changed("probe renamed title", "user"),
            ]
            .join("\n"),
        )
        .unwrap();
        assert_eq!(
            last_name_source(&path, "maple-umbriel").as_deref(),
            Some("automatic")
        );
        assert_eq!(
            last_name_source(&path, "probe renamed title").as_deref(),
            Some("user")
        );
        assert_eq!(last_name_source(&path, "never named"), None);
    }

    /// Switching transports must not cost the user commands. Reported from
    /// use: an MSP session offered only `/compact`, and `/usage`, `/skills`,
    /// `/model` and `/effort` had silently gone.
    #[test]
    fn the_command_menu_covers_the_supported_cli_and_msp_commands() {
        let commands = msp_commands();
        let names: Vec<&str> = commands
            .iter()
            .map(|command| command.name.as_str())
            .collect();
        for expected in ["model", "effort", "usage", "skills"] {
            assert!(names.contains(&expected), "/{expected} is not published");
        }
        // Plus the two only this transport can answer.
        assert!(names.contains(&"compact"));
        assert!(names.contains(&"mode"));
        let usage = crate::muse_cli::muse_usage_command();
        assert_eq!(
            commands.iter().find(|command| command.name == "usage"),
            Some(&usage)
        );
    }

    /// The child views are only reachable if the command reaches the menu.
    #[test]
    fn subagents_are_published_as_a_command() {
        let agents = msp_commands()
            .into_iter()
            .find(|command| command.name == "agents")
            .expect("subagents are published");
        assert_eq!(
            agents.action,
            synchord_protocol::SessionCommandAction::ShowSubagents
        );
        assert_eq!(agents.aliases, vec!["agent", "subagents"]);
    }

    /// The registry description promises compaction on this transport, and the
    /// promise is only kept if the command reaches the menu.
    #[test]
    fn compaction_is_published_as_a_command() {
        let compact = msp_commands()
            .into_iter()
            .find(|command| command.name == "compact")
            .expect("compaction is published");
        assert_eq!(
            compact.action,
            synchord_protocol::SessionCommandAction::CompactSession
        );
    }

    /// Every published alias must reach the same command the menu entry names,
    /// or the alias sends the model a sentence about itself.
    #[test]
    fn published_names_and_aliases_all_parse() {
        for command in msp_commands() {
            let handled_by_the_adapter = matches!(
                command.action,
                synchord_protocol::SessionCommandAction::ShowUsage
                    | synchord_protocol::SessionCommandAction::ShowSkills
                    | synchord_protocol::SessionCommandAction::CompactSession
            );
            for name in std::iter::once(&command.name).chain(command.aliases.iter()) {
                let parsed = msp_client_command(&format!("/{name}"));
                assert_eq!(
                    parsed.is_some(),
                    handled_by_the_adapter,
                    "/{name} is published but parses to {parsed:?}"
                );
            }
        }
        assert_eq!(msp_client_command("/cost"), Some(MspClientCommand::Usage));
    }

    /// A prompt that merely starts with one of these words is a prompt.
    #[test]
    fn only_the_bare_command_is_intercepted() {
        assert_eq!(
            msp_client_command("/compact"),
            Some(MspClientCommand::Compact)
        );
        assert_eq!(
            msp_client_command("  /skills  "),
            Some(MspClientCommand::Skills)
        );
        assert_eq!(msp_client_command("/compact the log file"), None);
        assert_eq!(msp_client_command("compact"), None);
        assert_eq!(msp_client_command("tell me about /usage"), None);
        assert_eq!(msp_client_command(""), None);
    }

    /// MSP acts on the running session, so nothing here may claim otherwise.
    #[test]
    fn every_option_is_live() {
        for option in msp_config_options(
            None,
            MspEffortState::default(),
            "onRequest",
            true,
            &[],
            None,
        ) {
            assert_eq!(
                option.change_behavior,
                SessionConfigChangeBehavior::Live,
                "{} is not live",
                option.id
            );
        }
    }

    #[test]
    fn native_retry_keeps_attempts_delay_and_reason_without_settling_the_turn() {
        let params = json!({"attempt":1,"nextAttempt":2,"maxAttempts":5,"retryDelayMs":60000,"reason":"HTTP 503 service unavailable"});
        assert_eq!(
            msp_retry_event(&params),
            Some(synchord_protocol::SessionEventKind::TurnRetryScheduled {
                attempt: 1,
                next_attempt: 2,
                max_attempts: 5,
                delay_ms: 60000,
                reason: "HTTP 503 service unavailable".to_owned(),
            })
        );
        for field in [
            "attempt",
            "nextAttempt",
            "maxAttempts",
            "retryDelayMs",
            "reason",
        ] {
            let mut missing = params.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(msp_retry_event(&missing).is_none(), "{field}");
        }
        for (field, value) in [
            ("attempt", json!(0)),
            ("nextAttempt", json!(6)),
            ("retryDelayMs", json!(-1)),
            ("reason", json!("  ")),
        ] {
            let mut invalid = params.clone();
            invalid[field] = value;
            assert!(msp_retry_event(&invalid).is_none());
        }
    }

    #[test]
    fn native_terminal_is_authoritative_and_mid_turn_errors_are_preserved() {
        assert_eq!(
            msp_terminal(
                &json!({"terminal":"failed","reason":"model failed","error":{"kind":"modelError","message":"HTTP 429 too many requests","retryable":true}})
            ),
            (TurnStatus::Failed, "HTTP 429 too many requests".to_owned())
        );
        assert_eq!(
            msp_terminal(&json!({"terminal":"cancelled","reason":"cancelled during model step"})),
            (
                TurnStatus::Cancelled,
                "cancelled during model step".to_owned()
            )
        );
        assert_eq!(
            msp_terminal(&json!({"terminal":"completed"})).0,
            TurnStatus::Completed
        );
        for terminal in [
            json!({}),
            json!({"terminal":"futureTerminal"}),
            json!({"terminal":"failed","error":{"message":""}}),
        ] {
            let (status, reason) = msp_terminal(&terminal);
            assert_eq!(status, TurnStatus::Failed);
            assert!(!reason.is_empty());
        }
    }
}
