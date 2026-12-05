use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{
    AgentPath, ApprovalDetail, ApprovalId, ApprovalOption, QueuedPrompt, QueuedPromptId, RelPath,
    SessionConfigChoice, SessionConfigOption, SessionConfigValue, SessionEvent, SessionId,
    SessionSnapshot, SessionTransport, TurnId, WorkspaceRootId,
};

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackgroundToolParams {
    pub session_id: SessionId,
    pub tool_call_id: crate::ToolCallId,
}

/// Read a tool's whole output, a page at a time, where the Agent keeps more
/// than its row shows (native output stores and Muse Code's `item/readOutput`).
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadToolOutputParams {
    pub session_id: SessionId,
    pub tool_call_id: crate::ToolCallId,
    /// Bytes of the whole output already read; 0 for the first page.
    #[serde(default)]
    #[ts(type = "number")]
    pub offset: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ToolOutputPage {
    pub text: String,
    /// Where the next page starts.
    #[ts(type = "number")]
    pub next_offset: u64,
    /// This page reached the end of the output.
    pub end: bool,
}

/// Allow one more attempt at an action an automatic reviewer denied: the
/// denied review's tool call. The Agent sees the person's approval in its next
/// step; the new attempt is reviewed again.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AllowDeniedActionParams {
    pub session_id: SessionId,
    pub tool_call_id: crate::ToolCallId,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StopSessionTaskParams {
    pub session_id: SessionId,
    pub task_id: String,
}

/// Hold a running workflow (`task.pause`): a Muse workflow, held by
/// `workflow/pause`. Measured on 1.4.4: the hold folds as the item's `paused`
/// member, and the held run offers no exit yet on that host (no resume;
/// retry, skip and cancel refuse it), so this is a hold, not a stop.
/// Hosts of 1.4.6 and newer resume the held run; see
/// `ResumeSessionTaskParams`.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PauseSessionTaskParams {
    pub session_id: SessionId,
    pub task_id: String,
}

/// Resume a held workflow (`task.resume`): a Muse workflow, by
/// `workflow/resume`, on hosts of 1.4.6 and newer only. Measured on
/// 1.4.6: the accept drives a turn; the held item unpauses without
/// settling, and the run continues under its id in items carrying
/// `resumeFromRunId` -- a reconciler completing at once, then a
/// continuation relaunching the child as the next attempt. Older hosts
/// refuse, since they hold no resume.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResumeSessionTaskParams {
    pub session_id: SessionId,
    pub task_id: String,
}

/// Restart a running workflow's live child (`task.retry`): a Muse workflow,
/// by `workflow/childControl` retry at its latest attempt. Measured on
/// 1.4.4: the accepted retry folds that attempt to `usage` and starts the
/// next; repeats within thirty seconds are refused, since a rapid one
/// completed the new attempt with no work.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RetrySessionTaskParams {
    pub session_id: SessionId,
    pub task_id: String,
}

/// Close a task for good (`task.close`): a Muse subagent whose result
/// is ready, owner-closed by `subagent/close`. Measured on 1.4.8: the
/// close is an owner state on Muse's record, not a fold in the live
/// view; a running child refuses it, and a closed one takes no
/// follow-up, resume or reopen afterwards.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloseSessionTaskParams {
    pub session_id: SessionId,
    pub task_id: String,
}

/// The person's own words for a task that takes them
/// (`SessionTask::accepts_messages`): an Antigravity subagent, which is told
/// to go on, or to do something else, whether it is at work, done or stopped;
/// a Muse subagent, which takes a note while it runs and a follow-up once its
/// result is ready; a Grok Build subagent, which takes one note while it runs.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageSessionTaskParams {
    pub session_id: SessionId,
    pub task_id: String,
    pub prompt: String,
}

/// Read only the output belonging to a recorded task, including after its
/// Agent has been released. The client never supplies a filesystem path.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadSessionTaskParams {
    pub session_id: SessionId,
    pub task_id: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionTaskOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output: Option<crate::ToolText>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionTaskControlResponse {
    /// Acknowledgement of the request, not a fabricated task status.
    pub accepted: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentdCapabilities {
    pub bidirectional_rpc: bool,
    /// Service-scoped JSON-RPC envelopes, including responses and notifications.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub service_scope_v1: Option<bool>,
    /// Supports usageStats.reset for record-based Agents on this service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub usage_stats_reset: Option<bool>,
    /// Catalog readers implemented by this service. An older service omits it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<AgentKind>>", optional)]
    pub native_history_agents: Vec<AgentKind>,
    /// What each of those offers beyond its catalog. An older service omits
    /// it: each then previews and continues, and none searches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<crate::NativeHistoryOffer>>", optional)]
    pub native_history: Vec<crate::NativeHistoryOffer>,
    /// Agents whose conversations can lead a team. An older service
    /// omits it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<AgentKind>>", optional)]
    pub team_leads: Vec<AgentKind>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentdInitializeResponse {
    pub protocol_version: u32,
    pub capabilities: AgentdCapabilities,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub service: Option<crate::ServiceIdentity>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct PingParams {
    pub nonce: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct PingResponse {
    pub pong: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ShutdownResponse {
    pub shutting_down: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    Grok,
    Muse,
    Codex,
    Claude,
    Antigravity,
}

/// The verified native Grok Build updater. Other installers are not implied.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AgentUpdatePhase {
    Idle,
    Checking,
    Current,
    Available,
    Installing,
    Verifying,
    Succeeded,
    Failed,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AgentUpdateIssue {
    NotFound,
    UnsupportedInstallation,
    UnsupportedChannel,
    /// The update is another major version, which an update here does not
    /// install: Grok Build 2.x takes the place of 1.x and has a sign-in of
    /// its own.
    MajorVersion,
    InvalidReport,
    CheckFailed,
    BusySessions,
    BusyUpdate,
    BusyAuth,
    StaleCheck,
    UpdateFailed,
    VerificationFailed,
    TimedOut,
    Interrupted,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GrokUpdateSnapshot {
    pub phase: AgentUpdatePhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub check_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub current_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub target_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub executable_path: Option<AgentPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub automatic_updates: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub issue: Option<AgentUpdateIssue>,
    /// A native install was launched; refresh discovery even if it failed.
    pub installation_attempted: bool,
    /// The official install script reviewed for a computer without Grok
    /// Build, and what it needs that is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub installation: Option<AgentInstallationOffer>,
    /// Where that script will put it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub install_location: Option<AgentInstallLocation>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, TS)]
#[serde(deny_unknown_fields)]
pub struct GrokUpdateParams {}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyGrokUpdateParams {
    /// An opaque, short-lived server plan. Never a caller-supplied version/path.
    pub check_id: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AgentCapability {
    StreamingMessages,
    /// Synchord can render and answer structured questions on this route.
    UserQuestions,
    ToolCalls,
    Approvals,
    Cancellation,
    ModelSelection,
    ReasoningEffort,
    /// A new conversation can start in a chosen approval mode, applied before
    /// the session is exposed. Whether it can change later is the session's own
    /// mode option: live for Codex, Claude Code and Muse Code, a new session for
    /// Grok Build and Antigravity, whose CLIs take it at launch.
    LaunchPermissionMode,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(tag = "type", rename_all = "snake_case")]
pub enum TurnAttachment {
    Text {
        name: String,
        media_type: String,
        text: String,
    },
    Image {
        name: String,
        media_type: String,
        data_base64: String,
    },
    WorkspaceFile {
        path: RelPath,
        media_type: String,
        size_bytes: u64,
    },
    /// A PDF, Word, Excel or PowerPoint file carried by value. The
    /// conversation's Agent gets it as the file where it reads that type
    /// (`SessionSnapshot.file_input_media_types`); an Office file otherwise
    /// goes as the text Synchord reads from it, and a PDF otherwise is
    /// refused with the reason, never dropped.
    File {
        name: String,
        media_type: String,
        data_base64: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentSummary {
    pub name: String,
    pub media_type: String,
    pub size_bytes: u64,
    /// A picture sent with the turn, kept with the conversation so that its
    /// message can show it; read like a tool's image, by this id. Absent for
    /// anything else, and for a picture sent before they were kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub image: Option<crate::domain::ToolImage>,
    /// A PDF or Office file whose Agent does not read that type, sent as the
    /// text Synchord read from it; its name, type and size are the file's.
    #[serde(default, skip_serializing_if = "is_false")]
    pub read_as_text: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentTransportDescriptor {
    pub id: SessionTransport,
    pub name: String,
    pub available: bool,
    pub preferred: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<AgentPath>,
    pub capabilities: Vec<AgentCapability>,
    pub models: Vec<String>,
    pub reasoning_efforts: Vec<String>,
    /// Per-model efforts, for Agents that report which model supports what.
    ///
    /// `reasoning_efforts` is the union across models, which is the right list
    /// for an Agent whose models all accept the same scale and the wrong one
    /// for Claude: it reports `supportedEffortLevels` per model and `haiku`
    /// returns none, so the union offered a launch combination the Agent
    /// rejects. A model absent from this list has no per-model answer and falls
    /// back to the union.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_reasoning_efforts: Vec<ModelReasoningEfforts>,
    /// The Agent's own name and description for each of `models`, where it
    /// gives them. See `AgentModel`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_details: Vec<AgentModel>,
    pub description: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentDescriptor {
    pub id: AgentKind,
    pub name: String,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<AgentPath>,
    pub capabilities: Vec<AgentCapability>,
    pub models: Vec<String>,
    pub reasoning_efforts: Vec<String>,
    /// Per-model efforts, when the Agent reports them. See the transport
    /// descriptor's copy: the launch dialog reads whichever of the two
    /// describes the transport it is about to start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_reasoning_efforts: Vec<ModelReasoningEfforts>,
    /// The Agent's own name and description for each of `models`, where it
    /// gives them. See `AgentModel`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_details: Vec<AgentModel>,
    /// Present only when `available` is false. See `AgentDiscovery`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub discovery: Option<AgentDiscovery>,
    /// Non-empty only for Agents carrying `LaunchPermissionMode`. The first
    /// entry is the default the Agent starts in when nothing is chosen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permission_modes: Vec<SessionConfigChoice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transports: Vec<AgentTransportDescriptor>,
    /// Claude Code's built-in tools, for its installed version; absent for
    /// the other Agents and when Claude Code is not installed. See
    /// `AgentBuiltinTools`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub builtin_tools: Option<AgentBuiltinTools>,
}

/// The built-in tools an Agent gives its model, as the installed version
/// reports them under Synchord's launch.
///
/// Claude Code's `--tools` and `--disallowedTools` take these names, and a
/// name the version does not know is dropped without a word. A list written
/// down for one version was wrong for the next: a new tool was missing from a
/// conversation whose tools had been limited. The service measures the list
/// once per installed version, from the `system/init` the CLI reports when it
/// starts with Synchord's tool flags (no account, no network), and keeps it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentBuiltinTools {
    /// The Agent version the list describes, as it reported itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version: Option<String>,
    /// The names, in the order the Agent reported them. Empty when
    /// `unavailable` says why.
    #[serde(default)]
    pub tools: Vec<String>,
    /// Why the list could not be measured, in English. A client then keeps
    /// whatever list it has of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unavailable: Option<String>,
}

/// Why an Agent could not be found, in terms the user can act on.
///
/// `Not found` named neither what was looked for, where, nor how to fix it, so
/// a reinstall that landed outside `agentd`'s `PATH` needed a hand-written
/// diagnosis. Every other failure in this product carries a title and an
/// action; this one carried neither.
///
/// Populated only for an Agent that is unavailable. Absolute paths are the
/// user's own machine, shown back to them; nothing here is persisted.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentDiscovery {
    /// The executable name that was looked for.
    pub command: String,
    /// The environment variable that names an explicit path instead.
    pub path_override: String,
    /// The directories that were searched, in order.
    pub searched_path: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ModelReasoningEfforts {
    pub model: String,
    pub efforts: Vec<String>,
}

/// How the Agent itself presents one model.
///
/// The ID is what launches the model and stays the selection; the name and
/// description are shown. An alias names no version: Claude's `opus[1m]` is
/// "Opus (1M context)", and only its description says "Opus 5.5 with 1M
/// context". Showing the bare ID hid which model an alias pointed at, so the
/// Agent's own words travel with it. Absent fields mean the Agent gave none.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentModel {
    pub id: String,
    /// Other accepted selections represented by this menu row. Existing
    /// preferences keep these identities rather than silently becoming `id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub aliases: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct ListAgentsParams {
    /// Answer with the last discovery this service version saved, when there
    /// is one, instead of asking every Agent again. Discovery takes seconds
    /// (Antigravity lists its models over the network), so the desktop shows
    /// the saved answer at startup and asks again behind it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cached: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListAgentsResponse {
    pub agents: Vec<AgentDescriptor>,
    /// When the saved discovery this answer comes from was made. Absent when
    /// the Agents were asked just now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub cached_at_unix_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AgentAuthState {
    SignedIn,
    SignedOut,
    Unknown,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AgentAuthActionId {
    SignIn,
    SignOut,
    InspectAccount,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthAction {
    pub id: AgentAuthActionId,
    pub label: String,
    pub description: String,
    pub destructive: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentQuotaWindow {
    pub label: String,
    /// Model selection IDs covered by this reading, including effort variants.
    /// Absent means coverage is unknown; an empty list means no offered model
    /// could be assigned unambiguously. These are IDs, not display families.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub models: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub used_percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub remaining_percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resets_at: Option<String>,
}

/// A process-local reading, never written to conversation history. The time is
/// when Synchord received the reading; the Agent may itself use cached data.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionQuota {
    pub revision: u64,
    pub status: SessionQuotaStatus,
    pub windows: Vec<AgentQuotaWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub read_at_ms: Option<u64>,
    /// Why the latest refresh has no new reading. Older windows/readAtMs, if
    /// present, remain stale evidence; this field is not a claim of zero use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unavailable_reason: Option<QuotaUnavailableReason>,
}

/// Normalized evidence only. The interface supplies words/actions; native
/// messages, account data and HTTP bodies are never carried in this reason.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum QuotaUnavailableReason {
    /// Native rate_limits_available=false: auth/provider/profile scope does
    /// not make plan windows available. Does not prove which of these applies.
    UnavailableForAuth,
    /// Native returned no rate-limit body, without exposing the fetch cause.
    NativeUnavailable,
    /// A rate-limit object contained no recognized windows.
    NoWindows,
    TimedOut,
    OutputTooLarge,
    InvalidResponse,
    ControlError,
    ProcessFailed,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SessionQuotaStatus {
    #[default]
    Loading,
    Ready,
    Unavailable,
    Error,
    Closed,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadSessionQuotaParams {
    pub session_id: SessionId,
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
pub struct ReadSessionQuotaResponse {
    pub quota: Option<SessionQuota>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionQuotaNotification {
    pub session_id: SessionId,
    pub quota: SessionQuota,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentHealth {
    pub id: AgentKind,
    pub available: bool,
    pub auth: AgentAuthState,
    /// Identity reported during this health check. Ephemeral: never copied
    /// into session snapshots, events, exports or durable account history.
    /// Absent means this Agent/check did not report a signed-in identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account: Option<AgentAccountIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub auth_method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub subscription: Option<String>,
    pub quotas: Vec<AgentQuotaWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub quotas_unavailable_reason: Option<QuotaUnavailableReason>,
    /// When the Agent reported `quotas`, when that was not during this check:
    /// Muse Code reports its plan only with a model call, so its card shows
    /// the last reading Synchord received, from any Muse conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub quotas_observed_at_ms: Option<u64>,
    pub detail: String,
    pub actions: Vec<AgentAuthAction>,
    /// Resets of this Agent's allowance the account holds, where the Agent
    /// reports them (Codex's earned rate-limit resets). Absent: not reported,
    /// which is not "none".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub allowance_resets: Option<AllowanceResets>,
}

/// `agent.health`, sent by the service: one Agent's card changed with no
/// check asked for. A Muse Code conversation kept a newer allowance reading
/// (`usage/changed` at a turn's end, or the reading its refresh minted), and
/// this service has checked Muse Code since it started: the card is that
/// check's, with the newer reading's windows, time and plan. A request of the
/// same name still answers a check, as `session.quota` is both too.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentHealthNotification {
    /// The service whose Agent it is (`ServiceScope.service_id`): a desktop
    /// with two services files the card under the one that sent it.
    pub service_id: crate::ServiceId,
    pub health: AgentHealth,
}

/// Public account identity only; never credentials or an API-key fingerprint.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentAccountIdentity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub email: Option<String>,
    /// The Agent's own public name/label when it reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub display_name: Option<String>,
    /// Public user/account id, only when the native account method reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub id: Option<String>,
}

/// Provenance of a conversation's current title; a user title wins over all
/// automatic suggestions, including suggestions finishing after an edit.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SessionTitleSource {
    User,
    Agent,
    Generated,
    Derived,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionTitleChangedNotification {
    pub session_id: SessionId,
    pub title: String,
    pub title_source: SessionTitleSource,
}

/// The allowance resets an account holds, as its Agent reports them.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AllowanceResets {
    /// How many can be used now. The Agent may list fewer rows than this.
    pub available: u32,
    pub resets: Vec<AllowanceReset>,
}

/// One reset of an Agent's allowance, earned and not yet used.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AllowanceReset {
    /// The Agent's own identifier: what `agent.useAllowanceReset` names.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub expires_at_unix_ms: Option<u64>,
}

/// Use one of the account's allowance resets. It spends what cannot be given
/// back: sent only on the person's own word, never by Synchord of itself.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UseAllowanceResetParams {
    pub agent: AgentKind,
    /// The one to use (`AllowanceReset.id`); absent, the Agent takes its next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reset_id: Option<String>,
}

/// What the Agent said of the attempt, in its own distinctions.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AllowanceResetOutcome {
    /// One was used and the windows it covers were reset.
    Reset,
    /// No window can be reset now; none was used.
    NothingToReset,
    /// The account has none to use.
    NoneAvailable,
    /// This same attempt had already been carried out.
    AlreadyUsed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct UseAllowanceResetResponse {
    pub outcome: AllowanceResetOutcome,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct CheckAgentsHealthParams {
    /// Only these Agents. Each check starts its Agent's CLI and the slowest
    /// sets the answer's time, so a page reads them one by one and shows each
    /// as it arrives. Absent: every Agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agents: Option<Vec<AgentKind>>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct CheckAgentsHealthResponse {
    pub agents: Vec<AgentHealth>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StartAgentAuthParams {
    pub agent: AgentKind,
    pub action: AgentAuthActionId,
    pub cols: u16,
    pub rows: u16,
    /// The browser step happens on another device (the phone): a flow whose
    /// browser would come back to this computer gives instead a page with a
    /// code, which is typed into the terminal. Only Antigravity's differs;
    /// the others' device codes and Claude Code's own code prompt already
    /// work from another device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub paste_code: Option<bool>,
    /// After all authentication preflight checks pass, close this Agent's live
    /// conversations under the same lifecycle gate, then start authentication.
    /// Omitted/false preserves the refusal while any conversation is live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub close_live: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StartAgentAuthResponse {
    pub terminal_id: crate::TerminalId,
    pub title: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentImplementation {
    pub id: AgentKind,
    pub name: String,
    pub version: String,
    pub protocol_version: u32,
}

/// Which model names a conversation, and at what effort, for one Agent that
/// is asked for titles. No model is automatic: the Agent's least model at
/// its lowest effort, which is also what a model the Agent no longer lists
/// falls to. An effort is the chosen model's; one the model does not have,
/// or none, is the lowest it has.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TitleModelChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub effort: Option<String>,
}

/// The title model of each Agent that names no conversation itself.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TitleModels {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub codex: Option<TitleModelChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub muse: Option<TitleModelChoice>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UserSettings {
    /// Generate a missing Codex conversation title with one short, cheap
    /// request after its first completed coding turn. Missing means enabled.
    /// Native titles remain readable without an extra generation request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub generate_session_titles: Option<bool>,
    /// The same for Muse Code, which names no conversation either: its own
    /// title is the first prompt. Missing means enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub generate_muse_titles: Option<bool>,
    /// The model and effort those requests use. Reported whole; a request
    /// without it leaves the choice as it is, and one with it replaces it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title_models: Option<TitleModels>,
    /// The name Claude Code's requests go out under. In the non-interactive
    /// mode Synchord runs it in, Claude Code names them `sdk-cli`, which
    /// Anthropic currently counts at about twice the interactive CLI's share
    /// of the five-hour allowance (anthropics/claude-code#97074). True sends
    /// them as `synchord` (`CLAUDE_CODE_ENTRYPOINT`), false leaves Claude
    /// Code's own name; missing means not chosen yet, which also leaves it and
    /// lets the desktop ask once. Reported whole like the title choices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub claude_requests_as_synchord: Option<bool>,
    /// Whether the commands with which Synchord changes a repository at the
    /// person's word -- a commit, a push, a branch switch, a merge, a new
    /// worktree -- run that repository's own Git hooks, as the person's own
    /// git would. Missing means not chosen, which runs none; a request
    /// without it leaves the choice as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run_repository_hooks: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub preferred_agent: Option<AgentKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub preferred_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub preferred_reasoning_effort: Option<String>,
    /// The cap on live conversations, retired with it: taken from a
    /// state file or a desktop that still carries it, and never written.
    #[serde(default, rename = "maxLiveSessions", skip_serializing)]
    #[ts(skip)]
    pub retired_max_live_sessions: Option<u8>,
    #[serde(default)]
    pub hidden_builtin_agents: Vec<AgentKind>,
    #[serde(default)]
    pub builtin_agent_order: Vec<AgentKind>,
}

/// Opt-in setup command run inside a newly created managed worktree for this
/// project. Because it runs arbitrary shell commands, it only executes
/// after the user explicitly enables it for the project.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectWorktreeSetup {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub timeout_seconds: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DurableProject {
    pub workspace_root: WorkspaceRootId,
    /// Stable owner, supplied also for projects saved before dual services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub environment: Option<crate::ProjectEnvironment>,
    pub workspace_path: AgentPath,
    #[ts(type = "number")]
    pub last_opened_at_unix_ms: u64,
    /// The saved project label; old clients can keep using workspacePath.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    /// Ordered Agent directories, with workspacePath always first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub folders: Option<Vec<AgentPath>>,
    /// Per-project worktree setup command, run only when `enabled`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub worktree_setup: Option<ProjectWorktreeSetup>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DurableSession {
    pub session_id: SessionId,
    pub workspace_root: WorkspaceRootId,
    pub workspace_path: AgentPath,
    pub agent: AgentKind,
    pub agent_version: String,
    pub transport: SessionTransport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub native_origin: Option<crate::NativeSessionIdentity>,
    /// A saved side conversation belongs under this conversation, across Agents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub attached_to_session_id: Option<SessionId>,
    /// The lead that started this conversation as one of its heads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub team_lead: Option<crate::TeamLink>,
    #[serde(default)]
    pub title: String,
    /// How this title was obtained. Missing is legacy/unreported provenance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title_source: Option<SessionTitleSource>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub archived: bool,
    /// The project this conversation is listed under in the sidebar, apart
    /// from where it runs: `workspace_root`/`workspace_path` say where its
    /// Agent works and stay with its native identity, while this says which
    /// project heading it sits under. Absent in records written before the
    /// two were separated; the service then lists it under its execution
    /// project, which is where older records already put it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<WorkspaceRootId>,
    /// The custom sidebar section holding this conversation, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub section_id: Option<crate::SectionId>,
    /// Its manual place inside that section, from 0. Absent when it is in
    /// no section; a section's members always carry dense places.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub section_position: Option<u64>,
    /// This conversation runs in a folder Synchord owns
    /// (`workspace_path`), not in any project's folder. While `project_id`
    /// is absent it lists under no project; filed under a project later,
    /// `project_id` names it and the folder still does not move. Absent
    /// (false) for every conversation running in a project folder, which
    /// is every record written before projectless chats.
    #[serde(default, skip_serializing_if = "is_false")]
    pub projectless: bool,
    /// Prompts waiting for the running turn to finish.
    ///
    /// Omitted when empty, which is almost every session, and defaulted on the
    /// way in. That also keeps the Desktop honest about version skew: it reads
    /// the installed `agentd`, which can predate this field, and a type that
    /// promised the key was always there would be lying to that build.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<QueuedPrompt>>", optional)]
    pub queued_prompts: Vec<QueuedPrompt>,
    #[ts(type = "number")]
    pub created_at_unix_ms: u64,
    #[ts(type = "number")]
    pub updated_at_unix_ms: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct GetDurableStateParams {}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GetDurableStateResponse {
    pub schema_version: u32,
    pub settings: UserSettings,
    pub projects: Vec<DurableProject>,
    pub sessions: Vec<DurableSession>,
    /// Custom sidebar sections in sidebar order. Omitted when there are
    /// none, which is every state written before sections existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<crate::SidebarSection>>", optional)]
    pub sections: Vec<crate::SidebarSection>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadSessionEventsParams {
    pub session_id: SessionId,
    #[ts(type = "number")]
    pub after_seq: u64,
    /// Only the newest this many turns, from that turn's `turn_started`.
    /// Counts retained turn starts after `afterSeq`; ordinary page limits
    /// still apply. Absent keeps the historical page and wire shape unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub latest_turns: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadSessionEventsResponse {
    pub events: Vec<SessionEvent>,
    pub has_more: bool,
    #[ts(type = "number")]
    pub snapshot_seq: u64,
    pub compacted_prefix_omitted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub snapshot: Option<SessionSnapshot>,
    /// Turns before the returned window. Present only when a `latestTurns`
    /// read applied, including zero when nothing was left out. Absent means
    /// the read was the historical page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub earlier_turns_omitted: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct UpdateUserSettingsParams {
    pub settings: UserSettings,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct UpdateUserSettingsResponse {
    pub settings: UserSettings,
}

/// The person's answer to a Codex trust prompt from `session.create`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CodexProjectTrustAnswer {
    /// Both paths and scope come from the trust request's error data.
    pub workspace_path: AgentPath,
    pub project_paths: Vec<AgentPath>,
    pub decision: CodexProjectTrustDecision,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum CodexProjectTrustDecision {
    Trusted,
    Untrusted,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionParams {
    /// The project folder the conversation runs in. Absent only with
    /// `projectless`: a conversation that runs in a folder of its own (see
    /// there) names no folder. A client from before projectless chats
    /// always sends one, which reads as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_path: Option<AgentPath>,
    pub agent: AgentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub transport: Option<SessionTransport>,
    /// Chosen at creation because the Agent takes it as a process flag. Sending
    /// it to an Agent that has no launch permission modes is an error rather
    /// than a silently ignored field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub permission_mode: Option<String>,
    /// Lead a team from the start. Codex takes Synchord's team tool
    /// only when its thread starts, so a Codex lead is chosen here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub team: Option<crate::TeamSettings>,
    /// Web search and fetch for a new Grok conversation. Omitted or true
    /// leaves them on. False passes `--disable-web-search` before `agent`
    /// and does not share a process that still has those tools. Sending
    /// false to an Agent that has no such switch is an error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub web_search: Option<bool>,
    /// One plugin directory for a new Grok Build or Claude Code
    /// conversation: for Grok, the directory that contains `skills/`,
    /// `hooks/`, and `.mcp.json` (`_meta.pluginDirs`); for Claude Code, a
    /// plugin or a folder of plugins (`--plugin-dir`). Omitted sends none.
    /// Sending one to another Agent is an error. Supplying the path trusts
    /// that directory's hooks and MCP servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plugin_dir: Option<AgentPath>,
    /// Agent-reported choices for a new conversation: Claude Code's agent and
    /// output style, Antigravity's Orchestrator models, and Grok Build's
    /// agent profile. A field meant for another Agent is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub start_choices: Option<crate::SessionStartChoices>,
    /// Agent-specific restrictions fixed when the conversation is created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tool_restrictions: Option<crate::SessionToolRestrictions>,
    /// Additional system instructions for Claude Code, Codex, and Antigravity,
    /// fixed at creation and supplied again when the conversation or a fork starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub append_system_prompt: Option<String>,
    /// Answer a Codex folder trust prompt. Omit on the initial request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub codex_project_trust: Option<CodexProjectTrustAnswer>,
    /// List the new conversation under this project instead of the project
    /// of the folder it runs in. The folder still decides where it runs.
    /// The project must already be listed; absent lists it where it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<WorkspaceRootId>,
    /// Put the new conversation in this custom sidebar section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub section_id: Option<crate::SectionId>,
    /// Start with no project chosen: the conversation runs in a folder
    /// Synchord allocates for it alone under its own state directory --
    /// never the person's home -- and lists under no project
    /// (`projectId` absent). It can be listed under a project later
    /// without its folder or native identity moving. Naming a
    /// `workspacePath` or a `projectId` alongside this is refused: say
    /// where it is listed, or that it is listed nowhere, not both.
    #[serde(default, skip_serializing_if = "is_false")]
    pub projectless: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionResponse {
    /// History is readable, but no Agent process was launched for this route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unavailable_reason: Option<String>,
    pub snapshot: SessionSnapshot,
    pub agent: AgentImplementation,
    #[serde(default)]
    pub opened_existing: bool,
    #[serde(default)]
    pub native_resumed: bool,
    #[serde(default)]
    pub interrupted_turn: bool,
    #[serde(default)]
    pub pending_approvals_dropped: bool,
    /// Read from its record, with no Agent process: `session.open` with
    /// `deferStart`, for a conversation that was not live. The Agent
    /// starts on an open without it, when the conversation is used.
    #[serde(default, skip_serializing_if = "is_false")]
    pub dormant: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OpenSessionParams {
    pub session_id: SessionId,
    /// Opt in to continuing under a fresh Agent conversation when the Agent
    /// cannot recover the stored one. Defaults to false so a replacement is
    /// never silent: agentd refuses the open and the Desktop asks first.
    #[serde(default)]
    pub allow_replacement: bool,
    /// Show the conversation without starting its Agent: a live one
    /// answers as live, any other from its record, `dormant`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub defer_start: bool,
}

/// The conversation the desktop shows, or none. A conversation out of view
/// and idle for ten minutes gives up its Agent process.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FocusSessionParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub session_id: Option<SessionId>,
}

/// `session.markRead`: the person has seen this conversation -- it is in view
/// in a window that has the focus. A Codex conversation is marked read in
/// Codex's own read state, which Codex Desktop shows; the other Agents keep
/// none. Nothing is started, focused or kept alive by it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MarkSessionReadParams {
    pub session_id: SessionId,
}

/// Whether a mark was made: not where the Agent keeps no read state, the
/// conversation was read already, or it changed before the mark.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MarkSessionReadResponse {
    pub marked: bool,
}

/// `session.released`: a conversation's Agent process was closed because it
/// sat idle out of view. The conversation stays; its Agent starts
/// again when it is used.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionReleasedNotification {
    pub session_id: SessionId,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDurableSessionParams {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    /// Whose `title` is. Missing, it is the person's: a rename, kept against
    /// every later suggestion and given to the Agent's own session. `derived`
    /// is the one other thing a client may say: words taken from the first
    /// prompt so that a new conversation has a name at once. It names only a
    /// conversation that has none, is not given to the Agent, and gives way
    /// to a title the Agent or a model gives later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title_source: Option<SessionTitleSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub favorite: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub archived: Option<bool>,
    /// List this conversation under another project. Where it runs does
    /// not change. Absent leaves its project as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<WorkspaceRootId>,
    /// Put this conversation in a custom sidebar section, after its
    /// current members. Absent leaves its section as it is; give
    /// `clear_section` instead to take it out of its section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub section_id: Option<crate::SectionId>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear_section: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DeleteSessionParams {
    pub session_id: SessionId,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct DeleteSessionResponse {
    pub deleted: bool,
    /// Native history outside the saved Synchord record that this request
    /// did not remove. Does not assert that an original still exists.
    #[serde(default)]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub retained: Vec<String>,
    /// Best-effort native cleanup failures; local deletion still succeeded.
    #[serde(default)]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub warnings: Vec<String>,
}

/// A project folder the user opened, listed before it has a conversation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AddProjectParams {
    pub workspace_path: AgentPath,
    /// Optional owner assertion; mismatches refuse before creating a project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub environment: Option<crate::ProjectEnvironment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub folders: Option<Vec<AgentPath>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub worktree_setup: Option<ProjectWorktreeSetup>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct AddProjectResponse {
    pub project: DurableProject,
}

/// Take a project without conversations off the list. Its folder is not
/// touched.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RemoveProjectParams {
    pub workspace_path: AgentPath,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct RemoveProjectResponse {
    pub removed: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CloseSessionParams {
    pub session_id: SessionId,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct CloseSessionResponse {
    pub closed: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ExportSessionParams {
    pub session_id: SessionId,
    /// An absolute file path on the service running this conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<AgentPath>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(tag = "kind", rename_all = "snake_case")]
pub enum ExportSessionResponse {
    Text {
        markdown: String,
        #[serde(rename = "historyComplete")]
        #[ts(rename = "historyComplete")]
        history_complete: bool,
    },
    File {
        path: AgentPath,
        #[ts(type = "number")]
        bytes: u64,
        #[serde(rename = "historyComplete")]
        #[ts(rename = "historyComplete")]
        history_complete: bool,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StartTurnParams {
    pub session_id: SessionId,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model_for_turn: Option<String>,
    #[serde(default)]
    pub attachments: Vec<TurnAttachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub skill: Option<crate::SkillReference>,
    /// Optional structured `@` context references (past conversations,
    /// terminals, rules, MCP tools/resources/prompts).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<crate::ContextMention>>", optional)]
    pub mentions: Vec<crate::ContextMention>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StartTurnResponse {
    pub turn_id: TurnId,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EnqueuePromptParams {
    pub session_id: SessionId,
    pub prompt: String,
    #[serde(default)]
    #[ts(as = "Option<Vec<TurnAttachment>>", optional)]
    pub attachments: Vec<TurnAttachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub skill: Option<crate::SkillReference>,
    /// Optional structured `@` context references for the queued message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<crate::ContextMention>>", optional)]
    pub mentions: Vec<crate::ContextMention>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UnqueuePromptParams {
    pub session_id: SessionId,
    pub queued_id: QueuedPromptId,
}

/// The queue after the call, so the caller never has to re-read it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PromptQueueResponse {
    pub queued: Vec<QueuedPrompt>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum QueueMove {
    Up,
    Down,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MoveQueuedPromptParams {
    pub session_id: SessionId,
    pub queued_id: QueuedPromptId,
    pub direction: QueueMove,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EditQueuedPromptParams {
    pub session_id: SessionId,
    pub queued_id: QueuedPromptId,
    pub prompt: String,
    /// Absent keeps the existing bodies; an empty array removes them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub attachments: Option<Vec<TurnAttachment>>,
    /// Absent keeps the existing mentions; an empty array removes them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mentions: Option<Vec<crate::ContextMention>>,
}

/// Promote a queued prompt into the turn that is running.
///
/// One call for the reason `StartNextQueuedPromptResponse` records: a client
/// that steered and then failed to remove the entry would send it twice, once
/// into this turn and again after it. The removal is committed first, and a
/// steer that fails puts the entry back.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SteerQueuedPromptParams {
    pub session_id: SessionId,
    pub turn_id: TurnId,
    pub queued_id: QueuedPromptId,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StartNextQueuedPromptParams {
    pub session_id: SessionId,
}

/// Popping the head and starting it is one call because splitting it is what
/// sends a message twice: a client that started the turn and then failed to
/// dequeue would replay the same prompt on its next attempt.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StartNextQueuedPromptResponse {
    /// Absent when the queue was empty or a turn was still running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub turn_id: Option<TurnId>,
    pub queued: Vec<QueuedPrompt>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CancelTurnParams {
    pub session_id: SessionId,
    pub turn_id: TurnId,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct CancelTurnResponse {
    pub cancelled: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SteerTurnParams {
    pub session_id: SessionId,
    pub turn_id: TurnId,
    pub prompt: String,
    #[serde(default)]
    #[ts(as = "Option<Vec<TurnAttachment>>", optional)]
    pub attachments: Vec<TurnAttachment>,
    /// Reuse opaque attachment handles owned by this session's queue.
    #[serde(default)]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub attachment_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub skill: Option<crate::SkillReference>,
    /// Optional structured `@` context references (past conversations,
    /// terminals, rules, MCP tools/resources/prompts).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<crate::ContextMention>>", optional)]
    pub mentions: Vec<crate::ContextMention>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct SteerTurnResponse {
    pub accepted: bool,
}

/// Copy a live conversation into a new Synchord conversation with its own
/// native branch. Without a turn, everything so far is copied; with one, the
/// history through that turn. The source conversation is left unchanged.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ForkSessionParams {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub turn_id: Option<TurnId>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ForkSessionResponse {
    pub session: DurableSession,
}

/// Restore the workspace's files to how they were before one of this
/// conversation's messages, from the Agent's own file checkpoints. `dry_run`
/// only says what would change. A restore is recorded as a turn of its own;
/// continuing the conversation from before the message is a fork.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RewindFilesParams {
    pub session_id: SessionId,
    pub turn_id: TurnId,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RewindFilesResponse {
    /// Whether the checkpoint can be used here. A restore that skipped every
    /// file in its preview also answers false.
    pub can_rewind: bool,
    /// Why the restore is unavailable or failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
    /// The folder the conversation must return to before trying this
    /// message's checkpoint again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub required_workspace_path: Option<AgentPath>,
    /// The files in the preview, relative to the workspace when inside it.
    /// After a restore with skips, the Agent may only name the previewed files.
    #[serde(default)]
    pub files_changed: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub insertions: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub deletions: Option<u64>,
    /// Those of `files_changed` changed since the Agent last wrote them,
    /// which a restore overwrites; only Grok Build reports them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub changed_outside: Vec<String>,
    /// After a Claude Code restore, how many paths it skipped after checking
    /// the file, its parent directory or its backup. Absent when none were reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub skipped: Option<u64>,
    /// True when the Agent can restore files only together with rewinding
    /// the conversation (`session.rewindConversation` with `restoreFiles`),
    /// so `session.rewindFiles` only supports `dryRun: true` previews.
    #[serde(default, skip_serializing_if = "is_false")]
    pub with_conversation_only: bool,
}

/// Put the conversation back to before one of its messages, in place: the
/// Agent forgets that message and everything after it, as its own `/rewind`
/// does, and the record marks those turns rewound (`conversation_rewound`).
/// Files are restored separately (`session.rewindFiles`), unless
/// `restore_files` is set for Agents that restore files together with the
/// conversation (Antigravity).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RewindConversationParams {
    pub session_id: SessionId,
    pub turn_id: TurnId,
    #[serde(default, skip_serializing_if = "is_false")]
    pub restore_files: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RewindConversationResponse {
    /// The message that was rewound, to send again or edit first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub prefill: Option<String>,
    /// Files restored or removed when `restore_files` was requested.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub restored_files: Vec<String>,
}

/// Change the conversation's goal. The Agent reports the result as a
/// `goal_changed` event too; the response carries the same goal.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetSessionGoalParams {
    pub session_id: SessionId,
    pub action: SessionGoalAction,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(tag = "type", rename_all = "snake_case")]
pub enum SessionGoalAction {
    /// Start a new goal. A goal still in progress is not replaced silently:
    /// clear it first.
    Set {
        objective: String,
    },
    Pause,
    /// Let the Agent continue on its own again, including after a stopped
    /// turn left the goal active.
    Resume,
    Clear,
    /// Change an unfinished goal's objective, keeping what it has done and
    /// how far it has come (Codex's and Muse Code's `/goal edit`).
    Edit {
        objective: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetSessionGoalResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub goal: Option<crate::SessionGoal>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetSessionConfigOptionParams {
    pub session_id: SessionId,
    pub config_id: String,
    pub value: SessionConfigValue,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetSessionConfigOptionResponse {
    pub config_options: Vec<SessionConfigOption>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotParams {
    pub session_id: SessionId,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceEntryKind {
    File,
    Directory,
    Symlink,
    Other,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceEntry {
    pub name: String,
    pub path: RelPath,
    pub kind: WorkspaceEntryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub byte_len: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListWorkspaceDirectoryParams {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub directory: Option<RelPath>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListWorkspaceDirectoryResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub directory: Option<RelPath>,
    pub entries: Vec<WorkspaceEntry>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SearchWorkspaceFilesParams {
    pub session_id: SessionId,
    pub query: String,
}

/// Files and folders for an `@` mention in the composer, best match first:
/// `workspace.suggestFiles`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SuggestWorkspaceFilesParams {
    pub session_id: SessionId,
    pub query: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FileSuggestion {
    pub path: RelPath,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub directory: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SuggestWorkspaceFilesResponse {
    pub suggestions: Vec<FileSuggestion>,
    /// The workspace was larger than what was looked through.
    pub truncated: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SearchWorkspaceFilesResponse {
    pub paths: Vec<RelPath>,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum WorkspacePathStatus {
    File,
    Directory,
    Missing,
    Unavailable,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspacePathState {
    pub path: RelPath,
    pub status: WorkspacePathStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub byte_len: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct InspectWorkspacePathsParams {
    pub session_id: SessionId,
    pub paths: Vec<RelPath>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct InspectWorkspacePathsResponse {
    pub paths: Vec<WorkspacePathState>,
}

/// `folder.list`: the folders directly inside one folder on the service's own
/// side, to choose a project's folder there without the desktop's file
/// dialog (WSL's folders, from the desktop's New project card).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListFoldersParams {
    /// The folder to list; absent, the home of the user the service runs as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<AgentPath>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListFoldersResponse {
    /// The folder listed.
    pub path: AgentPath,
    /// The folder above it; absent at a root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent: Option<AgentPath>,
    /// Its folders by name, a link to a folder among them; never its files.
    pub folders: Vec<FolderEntry>,
    /// It holds more folders than were listed.
    pub truncated: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FolderEntry {
    pub name: String,
    pub path: AgentPath,
    /// Its name starts with a dot.
    pub hidden: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadWorkspaceFileParams {
    pub session_id: SessionId,
    pub path: RelPath,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub offset_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub start_line: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadWorkspaceFileResponse {
    pub path: RelPath,
    pub content: String,
    #[ts(type = "number")]
    pub byte_len: u64,
    #[ts(type = "number")]
    pub offset_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub start_line: Option<u32>,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub next_offset_bytes: Option<u64>,
}

/// Read a persisted tool result without reopening the native Agent.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadToolImageParams {
    pub session_id: SessionId,
    pub image_id: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadToolImageResponse {
    pub image_id: String,
    pub mime_type: String,
    pub data_base64: String,
    #[ts(type = "number")]
    pub byte_len: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadWorkspaceImageParams {
    pub session_id: SessionId,
    pub path: RelPath,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadWorkspaceImageResponse {
    pub path: RelPath,
    pub mime_type: String,
    pub data_base64: String,
    #[ts(type = "number")]
    pub byte_len: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GitChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    Untracked,
    Conflicted,
    Other,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitFileChange {
    pub path: RelPath,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub old_path: Option<RelPath>,
    pub kind: GitChangeKind,
    pub staged: bool,
    pub unstaged: bool,
    pub status: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitRepositoryStatus {
    pub repository: AgentPath,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub root_path: Option<AgentPath>,
    #[serde(default)]
    pub attached_folders: Vec<AgentPath>,
    pub name: String,
    pub primary: bool,
    pub is_repository: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub head: Option<String>,
    pub revision: String,
    pub changes: Vec<GitFileChange>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GetGitStatusParams {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository: Option<AgentPath>,
}

/// Optional JSON-RPC error data for a Git operation, alongside the native diagnostic.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GitErrorData {
    DubiousOwnership,
}

/// Why a registered worktree's Git status could not be read.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct GitWorktreeStatusError {
    pub message: String,
    pub data: GitErrorData,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GetGitStatusResponse {
    pub repository: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub target_repository: Option<AgentPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub head: Option<String>,
    pub revision: String,
    pub changes: Vec<GitFileChange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<GitRepositoryStatus>>", optional)]
    pub repositories: Vec<GitRepositoryStatus>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadGitDiffParams {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository: Option<AgentPath>,
    pub path: RelPath,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadGitDiffResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository: Option<AgentPath>,
    pub path: RelPath,
    pub revision: String,
    pub patch: String,
    pub truncated: bool,
    pub hunks: Vec<GitDiffHunk>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GitDiffLayer {
    Staged,
    Unstaged,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffHunk {
    pub id: String,
    pub layer: GitDiffLayer,
    pub header: String,
    pub patch: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GitHunkAction {
    Stage,
    Unstage,
    Discard,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MutateGitHunkParams {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository: Option<AgentPath>,
    pub expected_revision: String,
    pub path: RelPath,
    pub layer: GitDiffLayer,
    pub hunk_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub action: Option<GitHunkAction>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiscardGitHunkParams {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository: Option<AgentPath>,
    pub expected_revision: String,
    pub path: RelPath,
    pub hunk_id: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitBranchSummary {
    pub name: String,
    pub head: String,
    pub current: bool,
    /// The checkout that has it, when one has: this one (`current`) or
    /// another worktree, where it cannot be switched to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub checked_out_at: Option<AgentPath>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitSummary {
    pub id: String,
    pub short_id: String,
    pub author: String,
    pub authored_at: String,
    pub subject: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GetGitHistoryParams {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository: Option<AgentPath>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GetGitHistoryResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository: Option<AgentPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub revision: Option<String>,
    pub branches: Vec<GitBranchSummary>,
    pub commits: Vec<GitCommitSummary>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GitMutationKind {
    Stage,
    Unstage,
    Commit,
    RestoreWorktree,
    RemoveUntracked,
    CreateBranch,
    SwitchBranch,
    HardReset,
    ForceCheckout,
    RemoveUntrackedDir,
    UndoDestructive,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MutateGitParams {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository: Option<AgentPath>,
    pub expected_revision: String,
    pub kind: GitMutationKind,
    #[serde(default)]
    pub paths: Vec<RelPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub branch: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MutateGitResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository: Option<AgentPath>,
    pub status: GetGitStatusResponse,
    pub summary: String,
    #[serde(default)]
    pub undo_available: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitRemoteSummary {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fetch_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub push_url: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitUpstreamSummary {
    pub remote: String,
    pub branch: String,
    pub ref_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub head: Option<String>,
    #[ts(type = "number")]
    pub ahead: u32,
    #[ts(type = "number")]
    pub behind: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GitPullRequestUnavailableReason {
    NotARepository,
    NoRemote,
    DetachedHead,
    NoBaseBranch,
    OnBaseBranch,
    NoOutgoingCommits,
    GhNotInstalled,
    GhNotAuthenticated,
    GhCheckFailed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GitPullRequestPreparation {
    pub available: bool,
    pub gh_available: bool,
    pub gh_authenticated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unavailable_reason: Option<GitPullRequestUnavailableReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unavailable_detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub remote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub head_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub base_branch: Option<String>,
    pub needs_push: bool,
    pub title: String,
    pub body: String,
    pub commits: Vec<GitCommitSummary>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetGitRemoteStatusParams {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub remote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub base_branch: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GetGitRemoteStatusResponse {
    pub repository: bool,
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub head: Option<String>,
    pub dirty: bool,
    pub remotes: Vec<GitRemoteSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub selected_remote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub upstream: Option<GitUpstreamSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub base_branch: Option<String>,
    pub outgoing_commits: Vec<GitCommitSummary>,
    pub pull_request: GitPullRequestPreparation,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PushGitParams {
    pub session_id: SessionId,
    pub expected_revision: String,
    pub remote: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub branch: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PushGitResponse {
    pub status: GetGitStatusResponse,
    pub remote_status: GetGitRemoteStatusResponse,
    pub remote: String,
    pub branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub upstream: Option<String>,
    pub set_upstream: bool,
    pub summary: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateGitPullRequestParams {
    pub session_id: SessionId,
    pub expected_revision: String,
    pub remote: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub base_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub head_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub body: Option<String>,
    #[serde(default)]
    pub draft: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CreateGitPullRequestResponse {
    pub status: GetGitStatusResponse,
    pub remote_status: GetGitRemoteStatusResponse,
    pub remote: String,
    pub head_branch: String,
    pub base_branch: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub number: Option<u64>,
    pub pushed: bool,
    pub set_upstream: bool,
    pub summary: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TurnFileAttributionScope {
    ManagedWorktreeWindow,
    WorkspaceWindow,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnFileChange {
    pub path: RelPath,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub before_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub after_status: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GetTurnFileAttributionParams {
    pub session_id: SessionId,
    pub turn_id: TurnId,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GetTurnFileAttributionResponse {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scope: Option<TurnFileAttributionScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub baseline_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub final_revision: Option<String>,
    #[serde(default)]
    pub changes: Vec<TurnFileChange>,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ManagedWorktreeSource {
    #[default]
    Ref,
    CurrentChanges,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeSetupStatus {
    Passed,
    Failed,
    TimedOut,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeSetupResult {
    pub command: String,
    pub status: WorktreeSetupStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub exit_code: Option<i32>,
    pub stdout_tail: String,
    pub stderr_tail: String,
    #[ts(type = "number")]
    pub output_bytes: u64,
    pub output_truncated: bool,
    #[ts(type = "number")]
    pub elapsed_ms: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ManagedWorktree {
    pub id: crate::WorktreeId,
    pub repository_path: AgentPath,
    pub workspace_path: AgentPath,
    pub branch: String,
    pub head: String,
    pub revision: String,
    pub dirty: bool,
    pub locked: bool,
    pub prunable: bool,
    /// When present, the checkout could not be inspected and `prunable`
    /// includes the legacy fallback for an unknown state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub status_error: Option<GitWorktreeStatusError>,
    pub source_dirty_at_creation: bool,
    #[serde(default)]
    pub source: ManagedWorktreeSource,
    #[serde(default)]
    pub carried_paths: Vec<RelPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub setup: Option<WorktreeSetupResult>,
    #[serde(default)]
    pub session_ids: Vec<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cleanup_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub archive: Option<crate::WorktreeArchiveInfo>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListManagedWorktreesParams {
    pub workspace_path: AgentPath,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListManagedWorktreesResponse {
    pub repository_path: AgentPath,
    /// A digest of HEAD and the status, to tie an action to what was shown;
    /// not a commit.
    pub repository_revision: String,
    /// The commit checked out in the listed workspace, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_head: Option<String>,
    /// The branch checked out there; none when its HEAD is detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_branch: Option<String>,
    pub repository_dirty: bool,
    #[serde(default)]
    pub staged_paths: Vec<RelPath>,
    #[serde(default)]
    pub unstaged_paths: Vec<RelPath>,
    #[serde(default)]
    pub untracked_paths: Vec<RelPath>,
    #[serde(default)]
    pub worktreeinclude_rules: Vec<RelPath>,
    #[serde(default)]
    pub worktreeinclude_paths: Vec<RelPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub worktreeinclude_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub worktree_setup: Option<ProjectWorktreeSetup>,
    pub worktrees: Vec<ManagedWorktree>,
    /// The repository's local branches, for the start page's branch menu;
    /// none where they could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub branches: Option<Vec<GitBranchSummary>>,
}

/// Switches the branch of a project's checkout before a conversation starts
/// there (the start page's branch menu); a conversation's own
/// switch is `git.mutate`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SwitchWorkspaceBranchParams {
    pub workspace_path: AgentPath,
    /// `repositoryRevision` of the `git.worktree.list` the branch was chosen from.
    pub expected_repository_revision: String,
    pub branch: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SwitchWorkspaceBranchResponse {
    pub branch: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CreateManagedWorktreeParams {
    pub workspace_path: AgentPath,
    pub expected_repository_revision: String,
    pub branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub start_point: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source: Option<ManagedWorktreeSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub include_ignored_paths: Option<Vec<RelPath>>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CreateManagedWorktreeResponse {
    pub worktree: ManagedWorktree,
    #[serde(default)]
    pub source: ManagedWorktreeSource,
    #[serde(default)]
    pub carried_paths: Vec<RelPath>,
    #[serde(default)]
    pub carried_staged_paths: Vec<RelPath>,
    #[serde(default)]
    pub carried_unstaged_paths: Vec<RelPath>,
    #[serde(default)]
    pub carried_untracked_paths: Vec<RelPath>,
    #[serde(default)]
    pub carried_ignored_paths: Vec<RelPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub setup: Option<WorktreeSetupResult>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetupManagedWorktreeParams {
    pub id: crate::WorktreeId,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetupManagedWorktreeResponse {
    pub worktree: ManagedWorktree,
    pub setup: WorktreeSetupResult,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RemoveManagedWorktreeParams {
    pub id: crate::WorktreeId,
    pub expected_revision: String,
    #[serde(default)]
    pub delete_branch: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RemoveManagedWorktreeResponse {
    pub removed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cleanup_error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PlanManagedWorktreeIntegrationParams {
    pub id: crate::WorktreeId,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PlanManagedWorktreeIntegrationResponse {
    pub id: crate::WorktreeId,
    pub source_branch: String,
    pub source_head: String,
    pub target_branch: String,
    pub target_head: String,
    pub repository_revision: String,
    pub worktree_revision: String,
    pub changed_paths: Vec<RelPath>,
    pub conflict_paths: Vec<RelPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub conflict_preview: Option<String>,
    pub conflict_preview_truncated: bool,
    pub blocked_reasons: Vec<String>,
    pub can_merge: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct IntegrateManagedWorktreeParams {
    pub id: crate::WorktreeId,
    pub expected_repository_revision: String,
    pub expected_worktree_revision: String,
    #[serde(default)]
    pub remove_after_merge: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct IntegrateManagedWorktreeResponse {
    pub merged: bool,
    pub removed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cleanup_error: Option<String>,
    pub repository_revision: String,
    pub summary: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TerminalProfile {
    DefaultShell,
    Bash,
    Sh,
    Zsh,
    Fish,
    #[serde(rename = "powershell")]
    PowerShell,
}

/// Who a terminal belongs to, and therefore when it closes.
///
/// Every terminal needs an owner: they are counted per owner, and closed with
/// it. A session supplied both facts -- a working directory and an end -- which
/// is why opening one used to require a session. A workspace supplies the same
/// two, so a terminal can be opened before any Agent is running in it: the
/// directory is the workspace, and the end is the workspace being left.
///
/// One of the two, never both and never neither, which is what the tagged shape
/// says. Two optional fields would have allowed all four combinations and left
/// the handler to reject three of them.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(tag = "type", rename_all = "snake_case")]
pub enum TerminalOwner {
    Session { session_id: SessionId },
    Workspace { workspace_path: AgentPath },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OpenTerminalParams {
    pub owner: TerminalOwner,
    pub cols: u16,
    pub rows: u16,
    pub profile: TerminalProfile,
}

/// Close every terminal a workspace owns, when the workspace is left.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CloseWorkspaceTerminalsParams {
    pub workspace_path: AgentPath,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CloseWorkspaceTerminalsResponse {
    #[ts(type = "number")]
    pub closed: usize,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OpenTerminalResponse {
    pub terminal_id: crate::TerminalId,
    pub title: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WriteTerminalParams {
    pub terminal_id: crate::TerminalId,
    pub data: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct WriteTerminalResponse {
    pub written: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ResizeTerminalParams {
    pub terminal_id: crate::TerminalId,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct ResizeTerminalResponse {
    pub resized: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CloseTerminalParams {
    pub terminal_id: crate::TerminalId,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
pub struct CloseTerminalResponse {
    pub closed: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TerminalOutputNotification {
    pub terminal_id: crate::TerminalId,
    #[ts(type = "Array<number>")]
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TerminalExitNotification {
    pub terminal_id: crate::TerminalId,
    #[ts(type = "number")]
    pub exit_code: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub signal: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequest {
    pub session_id: SessionId,
    pub turn_id: TurnId,
    pub approval_id: ApprovalId,
    pub title: String,
    pub options: Vec<ApprovalOption>,
    /// What the transport reported about the pending call. Absent means the
    /// Agent described nothing beyond the title, not that the call is trivial.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<ApprovalDetail>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub option_id: Option<String>,
    /// The person's words, when the option chosen takes them (the detail's
    /// `feedback_option`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub feedback: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalDismissNotification {
    pub approval_id: ApprovalId,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
pub struct SessionEventNotification {
    pub event: SessionEvent,
}

/// Built-in components with a verified maintenance source. No arbitrary packages.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AgentUpdateTarget {
    CodexCli,
    ClaudeCli,
    AntigravityServer,
    MuseCli,
}

/// Where a component that is not on this computer yet will be put, said
/// before anything is fetched: the program a conversation starts, and the
/// directory that holds its files. Both are in the Agent's own system, at
/// the place its vendor's installer uses; neither is a caller's to choose.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentInstallLocation {
    pub entry: AgentPath,
    pub files: AgentPath,
}

/// The fixed official native method reviewed for a missing or native Agent.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentInstallationOffer {
    pub installer_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub installer_sha256: Option<String>,
    pub missing_prerequisites: Vec<String>,
    pub requires_node: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentUpdateSnapshot {
    pub target: AgentUpdateTarget,
    pub phase: AgentUpdatePhase,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub check_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub current_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub target_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub executable_path: Option<AgentPath>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub issue: Option<AgentUpdateIssue>,
    pub installation_attempted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub installation: Option<AgentInstallationOffer>,
    /// Where a component that is not there yet will be put; absent for one
    /// that is installed, whose place is `executable_path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub install_location: Option<AgentInstallLocation>,
    /// Previous verified version retained on disk that can be restored in one
    /// click (`agent.update.rollback`). Absent when no rollback version is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rollback_version: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentUpdateParams {
    pub target: AgentUpdateTarget,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyAgentUpdateParams {
    pub target: AgentUpdateTarget,
    pub check_id: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum InputFieldKind {
    Text,
    SingleSelect,
    MultiSelect,
    Boolean,
    Number,
    Integer,
}
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
pub struct InputChoice {
    pub value: String,
    pub label: String,
    pub description: String,
    /// Text the Agent shows while this choice is focused. Absent when it
    /// sent none. Grok Build 1.0.77 puts a code snippet here on a
    /// single-choice question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub preview: Option<String>,
}
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct InputField {
    pub id: String,
    pub label: String,
    pub description: String,
    pub kind: InputFieldKind,
    pub required: bool,
    pub choices: Vec<InputChoice>,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub min_length: Option<usize>,
    pub max_length: Option<usize>,
    pub alternative_to: Option<String>,
    pub min_items: Option<usize>,
    pub max_items: Option<usize>,
}
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UserInputRequest {
    pub input_id: crate::InputRequestId,
    pub session_id: SessionId,
    /// The turn that asks; none for a question about the conversation itself,
    /// such as Grok Build's whether to trust its folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub turn_id: Option<TurnId>,
    pub title: String,
    pub fields: Vec<InputField>,
    /// Who asks, when not the Agent itself: an MCP server, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub asked_by: Option<String>,
    /// The subagent that asks, by the name its Agent gave it, when the
    /// question is not the conversation's own Agent's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub subagent: Option<String>,
    /// A page to visit -- an MCP server's sign-in, say -- opened in the
    /// person's browser only once they choose to, and answered (accepted)
    /// once they are done there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    /// The Agent also takes a reply in the person's own words instead of
    /// answers, and decides again from it (Muse Code's `userInput/clarify`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub clarifies: bool,
}
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum UserInputAction {
    Accept,
    Decline,
    Cancel,
}
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UserInputResponse {
    pub action: UserInputAction,
    pub values: std::collections::BTreeMap<String, serde_json::Value>,
    /// The person's own words instead of answers, where the request
    /// `clarifies`; accepted with no values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub clarification: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UserInputDismissNotification {
    pub input_id: crate::InputRequestId,
}

/// Edit supplementary project metadata; existing conversation folders are unchanged.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateProjectParams {
    pub workspace_root: WorkspaceRootId,
    /// An assertion, never a request to migrate or rebind the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub environment: Option<crate::ProjectEnvironment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub folders: Option<Vec<AgentPath>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub worktree_setup: Option<ProjectWorktreeSetup>,
}
