use std::fmt;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use ts_rs::TS;
use uuid::Uuid;

macro_rules! opaque_id {
    ($name:ident) => {
        #[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, TS)]
        pub struct $name(String);

        impl $name {
            #[must_use]
            pub fn new() -> Self {
                Self(Uuid::new_v4().to_string())
            }

            pub fn parse(value: impl Into<String>) -> Result<Self, DomainTypeError> {
                let value = value.into();
                if value.is_empty() {
                    return Err(DomainTypeError::EmptyId(stringify!($name)));
                }
                Ok(Self(value))
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                let value = String::deserialize(deserializer)?;
                Self::parse(value).map_err(serde::de::Error::custom)
            }
        }
    };
}

opaque_id!(SessionId);
opaque_id!(TurnId);
opaque_id!(WorkspaceRootId);
opaque_id!(ToolCallId);
opaque_id!(ApprovalId);
opaque_id!(InputRequestId);
opaque_id!(TerminalId);
opaque_id!(WorktreeId);
opaque_id!(QueuedPromptId);
opaque_id!(ReviewId);
opaque_id!(RunId);
opaque_id!(SectionId);
opaque_id!(ServiceId);
opaque_id!(ServiceInstanceId);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, TS)]
pub struct AgentPath(String);

impl AgentPath {
    pub fn new(value: impl Into<String>) -> Result<Self, DomainTypeError> {
        let value = crate::path_identity::normalize(value.into());
        if !Path::new(&value).is_absolute() {
            return Err(DomainTypeError::AgentPathNotAbsolute(value));
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for AgentPath {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, TS)]
pub struct RelPath(String);

impl RelPath {
    pub fn new(value: impl Into<String>) -> Result<Self, DomainTypeError> {
        let value = value.into();
        let path = Path::new(&value);
        if value.is_empty() || path.is_absolute() {
            return Err(DomainTypeError::InvalidRelativePath(value));
        }
        if path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(DomainTypeError::InvalidRelativePath(value));
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for RelPath {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "scope", rename_all = "snake_case")]
#[ts(tag = "scope", rename_all = "snake_case")]
pub enum ScopedPath {
    InWorkspace { root: WorkspaceRootId, rel: RelPath },
    Outside { path: AgentPath },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallStatus {
    Pending,
    InProgress,
    Completed,
    Cancelled,
    Failed,
}

/// What a tool call does, for presentation.
///
/// Transports report this differently or not at all. An adapter that cannot
/// tell leaves it out rather than guessing, and the Desktop falls back to a
/// neutral presentation.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Execute,
    Edit,
    Read,
    Search,
    Fetch,
    Mcp,
    Agent,
    Other,
}

/// Text a tool consumed or produced, bounded before it enters the transcript.
///
/// `omitted_bytes` counts what the adapter cut, so a reader knows the view is
/// partial. Absent means the text is complete.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ToolText {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub omitted_bytes: Option<u64>,
    /// The tool has a session-owned whole output available through
    /// `session.readToolOutput`. Absence does not imply omitted text is kept.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub output_readable: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeKind {
    Added,
    Deleted,
    Modified,
    Moved,
}

/// One file a tool call changed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ToolFileChange {
    /// The path as the Agent reported it, in the Agent namespace.
    pub path: String,
    pub change: FileChangeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub move_path: Option<String>,
    /// A unified display diff from the Agent's patch or before/after text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub diff: Option<ToolText>,
}

/// What an approval would actually let the Agent do.
///
/// The decision is the product's safety boundary, and a title alone cannot
/// support it: "Apply file changes" names no file, and a command line says
/// nothing about where it runs or which host it reaches. Adapters fill in what
/// their transport actually reports; an unreported field stays absent rather
/// than being guessed, so an empty detail reads as "the Agent did not say".
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalDetail {
    /// The pending call in the same shape the timeline already renders, so the
    /// dialog and the transcript cannot describe one call two ways.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tool: Option<ToolDetail>,
    /// The Agent's own explanation, when it gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
    /// Additional access or terminal input reported by the request. The
    /// selected decision and vendor determine whether it is granted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub escalations: Vec<ApprovalEscalation>,
    /// Reported access entries omitted from the bounded display list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub omitted_escalations: Option<u64>,
    /// The plan the Agent asks to carry out, as Markdown: Claude Code's plan
    /// mode ends with approving one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plan: Option<String>,
    /// The option whose choice takes the person's own words for the Agent,
    /// such as what a plan should change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub feedback_option: Option<String>,
    /// The subagent that asks, by the name its Agent gave it, when the call
    /// is not the conversation's own Agent's: Antigravity's subagents work in
    /// conversations of their own and ask for themselves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub subagent: Option<String>,
}

impl ApprovalDetail {
    /// Nothing the transport reported, so there is nothing to show.
    pub fn is_empty(&self) -> bool {
        self.tool.is_none()
            && self.reason.is_none()
            && self.escalations.is_empty()
            && self.omitted_escalations.unwrap_or(0) == 0
            && self.plan.is_none()
    }

    /// The detail, or `None` when the adapter learned nothing. Keeping the
    /// absence explicit stops an empty card from implying a harmless call.
    pub fn into_option(self) -> Option<Self> {
        (!self.is_empty()).then_some(self)
    }
}

/// One thing an approval grants beyond the single call it is attached to.
///
/// These are the parts of a request a title never carries and a user cannot
/// infer: the host a sandboxed command would reach, a directory tree the Agent
/// would keep write access to, a path outside the sandbox, or input written
/// into a terminal that is already open.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(tag = "type", rename_all = "snake_case")]
pub enum ApprovalEscalation {
    /// Network access. An absent host means the Agent asked for network access
    /// without naming one, which is the wider request, not the smaller one.
    Network {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        host: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        protocol: Option<String>,
    },
    /// Write access to a whole tree for the rest of the session.
    WriteRoot { path: String },
    /// Access to a path the current sandbox does not already allow.
    FileSystem { path: String, write: bool },
    /// Input written into a terminal the Agent already has running.
    TerminalInput,
}

/// What a tool call was given and what it produced, in Synchord's terms.
///
/// Adapters fill in what their transport actually reports and bound every
/// text before persisting it; nothing here is a vendor type.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(tag = "type", rename_all = "snake_case")]
pub enum ToolDetail {
    Command {
        command: String,
        /// What the Agent said the command is for, in its own words: Claude
        /// Code's and Grok Build's `description`, Antigravity's step summary.
        /// Absent when the Agent gave none; never made from the command.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        output: Option<ToolText>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        exit_code: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional, type = "number")]
        duration_ms: Option<u64>,
        /// Operations explicitly reported by the command result. Absence is
        /// not evidence that Git was unused or that an operation failed.
        #[serde(
            default,
            rename = "gitOperation",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional, rename = "gitOperation")]
        git_operation: Option<crate::GitOperation>,
    },
    FileChanges {
        changes: Vec<ToolFileChange>,
    },
    Mcp {
        server: String,
        tool: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        arguments: Option<ToolText>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        result: Option<ToolText>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        images: Option<Vec<ToolImage>>,
    },
    Text {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        input: Option<ToolText>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        output: Option<ToolText>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        images: Option<Vec<ToolImage>>,
    },
    /// An image or video the Agent generated -- Grok Build's Imagine tools,
    /// Codex's image generation -- shown as the picture itself.
    GeneratedMedia {
        media: GeneratedMediaKind,
        /// What the generator was asked for, as the Agent put it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        prompt: Option<String>,
        /// Where the Agent saved it, in the Agent's own namespace.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        path: Option<String>,
        /// The image as Synchord keeps it; a video has none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        images: Option<Vec<ToolImage>>,
    },
    /// A document the Agent wrote for the person rather than for the
    /// workspace -- Antigravity's implementation plan, walkthrough or task
    /// list -- shown as the document itself.
    Artifact {
        /// The document's file name, as the Agent named it.
        name: String,
        /// What it is, in the Agent's words.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        summary: Option<String>,
        /// Where the Agent keeps it, in the Agent's own namespace.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        path: Option<String>,
        /// Its text as this call left it, in Markdown. Absent while it is
        /// being written, and when it could not be read.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        content: Option<ToolText>,
        /// The Agent asked for the person's word on it before going on.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        review: bool,
    },
    /// An automatic reviewer's judgement of an action the Agent asked to
    /// take, in the person's place: Codex's auto-review ("Approve for me").
    AutoReview {
        /// The action, as a person reads it: a command, files, a host.
        action: String,
        /// Absent while the review runs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        outcome: Option<AutoReviewOutcome>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        risk: Option<AutoReviewRisk>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        authorization: Option<AutoReviewAuthorization>,
        /// The reviewer's reasons, in its own words.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        rationale: Option<String>,
        /// The person allowed one more attempt at this denied action.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        allowed: bool,
    },
}

/// How much a notice asks of the person's attention.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    Info,
    Warning,
}

/// What an Agent generated.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GeneratedMediaKind {
    Image,
    Video,
}

/// How an automatic review ended.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AutoReviewOutcome {
    Approved,
    Denied,
    /// The reviewer did not decide in time; the action was not taken.
    TimedOut,
    /// Stopped before it decided, as when the turn is stopped.
    Aborted,
}

/// How risky the reviewer judged an action.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AutoReviewRisk {
    Low,
    Medium,
    High,
    Critical,
}

/// How directly the reviewer found the person to have asked for an action.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AutoReviewAuthorization {
    Unknown,
    Low,
    Medium,
    High,
}

/// A raster result persisted under its owning session, or an explicit omission.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(tag = "type", rename_all = "snake_case")]
pub enum ToolImage {
    Stored {
        #[serde(rename = "imageId")]
        #[ts(rename = "imageId")]
        image_id: String,
        #[serde(rename = "mimeType")]
        #[ts(rename = "mimeType")]
        mime_type: String,
        #[serde(rename = "byteLen")]
        #[ts(rename = "byteLen", type = "number")]
        byte_len: u64,
    },
    Unavailable {
        reason: ToolImageUnavailableReason,
        count: u32,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ToolImageUnavailableReason {
    UnsupportedFormat,
    InvalidData,
    TooLarge,
    LimitReached,
    StorageFailed,
    RemoteUrl,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum PlanEntryStatus {
    Pending,
    InProgress,
    Completed,
    /// Dropped without being done: Grok Build's cancelled to-dos.
    Cancelled,
    /// Tried and not done: Antigravity's failed steps.
    Failed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PlanEntry {
    pub content: String,
    pub status: PlanEntryStatus,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TurnStatus {
    Running,
    Completed,
    Cancelled,
    Failed,
}

/// Why a turn began when the user did not send a prompt.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(tag = "type", rename_all = "snake_case")]
pub enum TurnOrigin {
    /// A durable wall-clock prompt in this exact conversation.
    Schedule { task_id: String, run_id: String },
    /// A service-owned collaboration turn; its run remains inspectable.
    Run { run_id: crate::RunId, stage: String },
    /// The Agent continued on its own when a background task it had started
    /// finished: Claude Code answers its task notifications with a generation
    /// of its own. `summary` is the notification the Agent reported, if any.
    BackgroundTask {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        summary: Option<String>,
    },
    /// The Agent continued toward the conversation's goal on its own: while a
    /// Codex thread goal is active, Codex begins the next turn itself each
    /// time one ends. `objective` is the goal it was pursuing.
    Goal {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        objective: Option<String>,
    },
    /// The Agent began the turn itself without reporting why.
    Agent,
    /// Synchord began the turn to hand a lead its heads' reports;
    /// `heads` are their handles. The prompt is the reports.
    Team {
        #[serde(default)]
        heads: Vec<String>,
    },
    /// Synchord began the turn to give the implementer a review's findings,
    /// when the user returned them. The prompt is the
    /// findings with the revision they apply to.
    Review {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        review_id: Option<crate::ReviewId>,
        #[serde(default)]
        round: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        reviewer: Option<crate::AgentKind>,
    },
}

/// A goal the Agent pursues across turns on its own until it is complete:
/// Codex's thread goal, Muse Code's session goal. Usage is what the Agent
/// reports for the goal alone; progress is the Agent's own account of it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionGoal {
    pub objective: String,
    pub status: GoalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub tokens_used: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub token_budget: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub time_used_seconds: Option<u64>,
    /// The Agent's estimate, verbatim: Muse Code passes values over 100
    /// through, and clamping is the display's job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub percent_complete: Option<u32>,
    /// What the Agent says it is doing toward the goal now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub current_work: Option<String>,
    /// What the Agent says it will do next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_work: Option<String>,
}

/// Where a goal stands. Only `Active` makes the Agent continue on its own;
/// the limits are the Agent's own stops, not a failure.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    Active,
    Paused,
    Blocked,
    UsageLimited,
    BudgetLimited,
    Complete,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(tag = "type", rename_all = "snake_case")]
pub enum SessionEventKind {
    /// Task activity is session-scoped and never starts or completes a user turn.
    TasksChanged {
        tasks: SessionTasks,
    },
    TurnStarted {
        prompt: String,
        #[serde(default)]
        attachments: Vec<crate::api::AttachmentSummary>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        skill: Option<crate::SkillInvocation>,
        /// Structured `@` context mentions attached to this message.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<crate::ContextMentionSummary>>", optional)]
        mentions: Vec<crate::ContextMentionSummary>,
        /// Absent for a turn the user started, which is every turn but one
        /// the Agent began itself.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        origin: Option<TurnOrigin>,
    },
    /// An explicit model selection for the referenced turn.
    TurnModelSelected {
        #[serde(rename = "modelForTurn")]
        #[ts(rename = "modelForTurn")]
        model_for_turn: String,
    },
    /// A prompt the user injected into the turn that was already running.
    ///
    /// Steering starts no turn, so nothing in the transcript recorded that the
    /// user had said anything: the reply arrived inside the running turn's
    /// output and the message that asked for it was invisible, with no way to
    /// tell a delivered steer from one that silently failed. It is recorded
    /// against the turn it was injected into.
    TurnSteered {
        prompt: String,
        #[serde(default)]
        #[ts(as = "Option<Vec<crate::AttachmentSummary>>", optional)]
        attachments: Vec<crate::AttachmentSummary>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        skill: Option<crate::SkillInvocation>,
        /// Structured `@` context mentions attached to this steered message.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<crate::ContextMentionSummary>>", optional)]
        mentions: Vec<crate::ContextMentionSummary>,
    },
    /// The Agent durably retracted this turn's submission after a stop
    /// (Muse Code's `turn/retracted`). Retired on 2026-10-12: Synchord no
    /// longer asks for a retract, which never landed in time through the
    /// desktop; kept so conversations recorded before then still read.
    TurnRetracted {
        prompt: String,
    },
    AgentMessageChunk {
        text: String,
    },
    AgentThoughtChunk {
        text: String,
    },
    /// Authoritative replacement of this turn's assistant text after a revision.
    AgentMessageSnapshot {
        text: String,
    },
    /// Authoritative replacement of this turn's visible reasoning summaries.
    AgentThoughtSnapshot {
        text: String,
    },
    CommandOutput {
        text: String,
    },
    ToolCall {
        tool_call_id: ToolCallId,
        title: String,
        status: ToolCallStatus,
        /// What the tool does, when the transport says.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        kind: Option<ToolKind>,
        /// What the tool was given and produced. Absent means unchanged since
        /// this tool's previous event, or never reported: a reader keeps the
        /// latest detail it has seen for the id.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        detail: Option<ToolDetail>,
    },
    /// The Agent's current plan for this turn, replacing any earlier one.
    PlanUpdated {
        entries: Vec<PlanEntry>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        explanation: Option<String>,
    },
    /// The latest aggregated diff reported by the Agent for this turn.
    /// Replaces the previous diff, including when its text is empty. This is
    /// recorded turn evidence, not the workspace's current Git diff. Absent
    /// means unchanged (a compacted sequence record carries no old payload).
    TurnDiffUpdated {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        diff: Option<ToolText>,
    },
    /// The Agent asked the user to allow a call. `detail` is what the
    /// transport reported about that call, recorded so the history says what
    /// was approved rather than only that something was.
    ApprovalRequested {
        approval_id: ApprovalId,
        title: String,
        options: Vec<ApprovalOption>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        detail: Option<ApprovalDetail>,
    },
    /// An Agent scheduled another model attempt inside the same running turn.
    /// This reports native backoff; it never authorizes a client-side retry.
    TurnRetryScheduled {
        attempt: u32,
        next_attempt: u32,
        max_attempts: u32,
        #[ts(type = "number")]
        delay_ms: u64,
        reason: String,
    },
    TurnCompleted {
        status: TurnStatus,
        stop_reason: String,
    },
    /// Host-measured wall duration for one turn, including tool and approval
    /// waits. Start time supports a live clock; elapsed time is authoritative
    /// once the host observes completion. Old history has no inferred timing.
    TurnTiming {
        #[ts(type = "number")]
        started_at_unix_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional, type = "number")]
        elapsed_ms: Option<u64>,
    },
    AgentExited {
        exit_code: Option<i32>,
    },
    ProtocolError {
        message: String,
    },
    /// The skills the Agent offers changed (Codex's `skills/changed`, Muse
    /// Code's `skill/changed`): a list read earlier is out of date.
    /// Session-scoped.
    SkillsChanged,
    /// The Agent's conversation was put back to before `to_before`'s message:
    /// that turn and every turn begun before this event that followed it are
    /// no longer in its context. Session-scoped; the record keeps them.
    ConversationRewound {
        to_before: TurnId,
    },
    /// What the Agent says about the turn that is neither its reply nor a
    /// tool's: that a request gets stricter checks and may take longer, a
    /// warning about its setup. Shown where it arrived.
    Notice {
        level: NoticeLevel,
        text: String,
    },
    /// A product announcement from the Agent. Session-scoped: it opens no
    /// turn. `dismissible` is absent when the Agent omitted it or sent null.
    /// Severity stays the Agent's own word (`info`, and whatever else it
    /// sends); it is not folded into `NoticeLevel`.
    Announcement {
        id: String,
        title: String,
        message: String,
        severity: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        dismissible: Option<bool>,
    },
    ConfigOptionsChanged {
        config_options: Vec<SessionConfigOption>,
    },
    /// How much of the model's context window this session is holding.
    ///
    /// ACP defines this as a stable session update (`usage_update`), and Codex
    /// and Claude both push it after a turn; Grok answers it on request. It is
    /// deliberately two numbers rather than prose: everything else a user sees
    /// about usage is `CommandOutput` text, which no control can draw from.
    ///
    /// `size` is the whole window and `used` is what is in it. Cost is not
    /// carried here even though Claude's wrapper offers it -- money is a
    /// separate question, `/usage` already answers it where it can, and a
    /// currency-bearing field on this event would be dead weight for the two
    /// Agents that report a window and no price.
    ContextUsage {
        #[ts(type = "number")]
        used: u64,
        #[ts(type = "number")]
        size: u64,
    },
    /// The conversation's goal as the Agent now reports it; `None` once it is
    /// cleared. Session-scoped, like task activity.
    /// A completed proposed plan awaits a choice; null explicitly dismisses it.
    PlanDecisionChanged {
        plan: Option<crate::PendingSessionPlan>,
    },
    GoalChanged {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        goal: Option<SessionGoal>,
    },
    CommandsChanged {
        commands: Vec<SessionCommand>,
    },
    /// A workspace file changed. Session-scoped: it opens no turn and is not a
    /// transcript row. The Files panel refreshes from it. `kind` is the
    /// Agent's own word (`Create`, `Modify`, `Remove`, `Rename`). `paths` are
    /// absolute. A rename lists the old path, then the new one.
    FilesChanged {
        kind: String,
        paths: Vec<String>,
    },
    /// The resident conversations on this Grok process, replacing the previous
    /// roster. Session-scoped: it opens no turn and is not a transcript row.
    ResidentSessions {
        sessions: Vec<ResidentSession>,
    },
    Unknown {
        name: String,
        payload: Value,
    },
}

impl SessionEventKind {
    /// A tool call with only the fields every transport can report.
    #[must_use]
    pub fn tool_call(tool_call_id: ToolCallId, title: String, status: ToolCallStatus) -> Self {
        Self::ToolCall {
            tool_call_id,
            title,
            status,
            kind: None,
            detail: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalOption {
    pub option_id: String,
    pub label: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionEvent {
    pub session_id: SessionId,
    #[ts(type = "number")]
    pub seq: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub turn_id: Option<TurnId>,
    pub event: SessionEventKind,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurnSnapshot {
    pub turn_id: TurnId,
    pub status: TurnStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model_for_turn: Option<String>,
    /// The Agent durably retracted this turn's submission after a stop
    /// (Muse Code's `turn/retracted`). Retired on 2026-10-12 with
    /// `TurnRetracted`: set only on turns recorded before then.
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub retracted: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SessionRuntimeState {
    Starting,
    Ready,
    Running,
    Exited,
    ProtocolError,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SessionTransport {
    #[default]
    Native,
    Acp,
    /// The Muse Session Protocol, served by `muse serve` over stdio.
    ///
    /// Named for what it is rather than folded into `Acp`: MSP is Meta's own
    /// protocol with its own method table, its own admission-ack semantics and
    /// its own idempotency rules. Calling it ACP would make every reader of a
    /// stored session believe something false about the wire.
    Msp,
    /// Antigravity's desktop language server over local Connect JSON.
    /// Separate from Native, which identifies saved CLI print-mode sessions.
    AntigravityServer,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SessionConfigChangeBehavior {
    Live,
    NewSession,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(untagged)]
#[ts(untagged)]
pub enum SessionConfigValue {
    String(String),
    Boolean(bool),
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionConfigChoice {
    pub value: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionConfigOption {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub category: Option<String>,
    pub current_value: SessionConfigValue,
    pub choices: Vec<SessionConfigChoice>,
    pub change_behavior: SessionConfigChangeBehavior,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(tag = "type", rename_all = "snake_case")]
pub enum SessionCommandAction {
    Prompt,
    SetConfigOption {
        config_id: String,
    },
    ShowSessionContext,
    ShowUsage,
    ShowSkills,
    CompactSession,
    /// Copy this conversation into a new one, through `session.fork`; never a
    /// prompt.
    ForkSession,
    /// Open a side conversation through `session.side.open`.
    /// `/side` and `/btw` never enter the parent's prompt or queue.
    OpenSideConversation,
    /// Switch Codex's experimental features through
    /// `session.experimentalFeatures.*`; never a prompt.
    ManageExperimentalFeatures,
    /// Read or change whether the vendor keeps and trains on the person's
    /// coding data through `session.privacy.*` (Grok Build's `/privacy`);
    /// never a prompt.
    ManagePrivacy,
    /// Read or change the Agent's own settings that Synchord offers (Muse
    /// Code's `/settings`: contributor mode) through `session.agentSettings.*`;
    /// never a prompt.
    ManageAgentSettings,
    /// Read or change Grok Build's `config.toml` through
    /// `session.grokSettings.*` (its `/settings` for compatibility, session,
    /// workflow runtime and feature switches); never a prompt.
    ManageGrokSettings,
    /// Read Grok Build's doctor, inspect summary and disk use through
    /// `session.grokMaintenance.read`. A fix or cleanup is
    /// `session.grokMaintenance.apply` and waits for confirmation. Never a prompt.
    ManageGrokMaintenance,
    /// Preview or copy Claude Code's user settings into Grok Build through
    /// `session.grokImport.*`. The copy waits for confirmation. Never a prompt.
    ImportGrokClaude,
    /// Preview another Agent's settings before importing them into Claude
    /// Code through `session.claudeImport.*`.
    ImportClaudeSetup,
    /// Import another Agent's setup into this one through `session.import.*`
    /// (Codex's `/import`, from Claude Code); never a prompt.
    ImportSetup,
    /// Open Codex memory controls through `session.memories.*`; never a prompt.
    ManageMemories,
    /// Inspect child threads through `session.subagents.*`; never a prompt.
    ShowSubagents,
    /// Set, pause, resume or clear the conversation's goal through
    /// `session.setGoal`; never a prompt.
    ManageGoal,
    /// Open conversation artifact review (plans, walkthroughs, diffs with
    /// line-level comments) through `session.artifacts.*`; never a prompt.
    ReviewArtifacts,
    /// Restore files to how they were before a message, and optionally
    /// continue from there, through `session.rewindFiles`; never a prompt.
    RewindFiles,
    /// Take the conversation back to before a message through
    /// `session.rewindConversation`, files left as they are: an Agent that
    /// keeps no file checkpoints (Codex); never a prompt.
    RewindConversation,
    /// Edit the Agent's permission rules in its settings files through
    /// `agent.permissions.*`; never a prompt.
    ManagePermissions,
    /// Edit the Agent's instruction files and switch its own memory through
    /// `session.memoryFiles.*`; never a prompt.
    ManageMemoryFiles,
    /// Switch the same conversation to a folder through `session.changeDirectory`.
    ChangeDirectory,
    /// Display the current workspace path from the conversation snapshot.
    ShowWorkingDirectory,
    /// Give the Agent a folder beyond its workspace, for this conversation
    /// through `session.directories.change` or in its settings through
    /// `agent.permissions.directory`; never a prompt.
    AddDirectory,
    Unavailable {
        reason: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionCommand {
    pub name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub input_hint: Option<String>,
    pub aliases: Vec<String>,
    pub action: SessionCommandAction,
}

/// A prompt the user submitted while a turn was already running.
///
/// Every adapter refuses a second concurrent turn -- each claims `current_turn`
/// by test-and-set under one lock, and a guard test asserts all six still do --
/// so a message sent mid-turn has to wait somewhere. It waits in the durable
/// session record rather than in the Desktop, because a turn at high reasoning
/// effort runs for tens of minutes and a queued message that vanished when the
/// window closed would be the quiet kind of loss this product avoids.
///
/// Attachment bodies live in session-owned files; this record carries only
/// bounded opaque references and summaries.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QueuedPrompt {
    pub id: QueuedPromptId,
    pub prompt: String,
    #[serde(default)]
    #[ts(as = "Option<Vec<crate::QueuedAttachment>>", optional)]
    pub attachments: Vec<crate::QueuedAttachment>,
    /// Structured `@` context mentions queued with this message. Full mention
    /// payloads live in session-owned files outside `state.json`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<crate::QueuedMention>>", optional)]
    pub mentions: Vec<crate::QueuedMention>,
    #[ts(type = "number")]
    pub queued_at_unix_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub skill: Option<crate::SkillInvocation>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionSnapshot {
    pub session_id: SessionId,
    pub workspace_root: WorkspaceRootId,
    pub workspace_path: AgentPath,
    #[serde(default)]
    pub transport: SessionTransport,
    #[ts(type = "number")]
    pub seq: u64,
    pub runtime: SessionRuntimeState,
    pub config_options: Vec<SessionConfigOption>,
    pub commands: Vec<SessionCommand>,
    /// Whether this Agent process accepts an image attachment, including a
    /// file/resource fallback. This does not establish direct image input;
    /// consult `image_input_supported` for that separate capability.
    ///
    /// Written only when true, like `context_usage`: `SnapshotFileV0` denies
    /// unknown fields, so a key that always appears makes every pre-existing
    /// snapshot fail its migration. Caught by the v0 migration test.
    #[serde(default, skip_serializing_if = "is_false")]
    pub accepts_image_prompts: bool,
    /// Whether the current transport/model declares direct image input.
    /// `true` means images are submitted as image content; `false` means it
    /// explicitly does not support that. Grok Build can still accept an image
    /// as a file/resource (`accepts_image_prompts`); other transports may
    /// refuse it for the selected model. File acceptance alone is not vision.
    /// Absence means unknown, including snapshots saved by older services;
    /// never treat absence as false. This is a declared input capability, not
    /// evidence that a model interpreted a particular image correctly.
    /// Refreshed from the running Agent on reopen and on model changes;
    /// clients should reread the snapshot after changing model configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub image_input_supported: Option<bool>,
    /// The PDF and Office Open XML media types this Agent process takes as
    /// the file itself, measured per Agent: Claude Code a PDF,
    /// Antigravity a PDF, Word and PowerPoint. Written only when there are
    /// some, for the same `SnapshotFileV0` reason as `accepts_image_prompts`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub file_input_media_types: Vec<String>,
    /// Whether this exact Agent process takes a follow-up message injected into
    /// the turn that is already running.
    ///
    /// The ACP steering wire protocol advertises this as
    /// `InitializeResponse._meta.steering.supported` and both the Codex and the
    /// Claude ACP wrappers set it. Synchord used to hard-code the Agent's name
    /// instead, which read a per-transport capability as a per-Agent fact and
    /// so hid steering on every Agent but Codex. Native adapters derive this
    /// from their own supported mechanism, including Claude's priority input
    /// and the Codex and Muse turn/steer methods.
    ///
    /// Written only when true, for the same `SnapshotFileV0` reason as
    /// `accepts_image_prompts`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub accepts_turn_steering: bool,
    /// Whether this Agent puts its conversation back to before a message in
    /// place (`session.rewindConversation`), as its own `/rewind` does.
    /// Written only when true, for the same reason.
    #[serde(default, skip_serializing_if = "is_false")]
    pub rewinds_conversation: bool,
    /// Whether this Agent restores files together with rewinding the
    /// conversation (`session.rewindConversation({restoreFiles: true})` and
    /// `session.rewindFiles({dryRun: true})` preview).
    #[serde(default, skip_serializing_if = "is_false")]
    pub rewinds_files_with_conversation: bool,
    /// The last context reading, so a reopened session shows one immediately
    /// rather than an empty control until the next turn ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub context_usage: Option<ContextUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tasks: Option<SessionTasks>,
    /// The goal the Agent last reported, kept so a reopened conversation
    /// shows it before the Agent reports again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub goal: Option<SessionGoal>,
    /// A proposed plan whose turn completed and which no later input superseded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pending_plan: Option<crate::PendingSessionPlan>,
    /// Set when this conversation no longer accepts messages. The string is
    /// the reason, the same sentence a warning notice uses, so the composer
    /// can stop before the user types. Absence means it still accepts them.
    /// A reopened session keeps it. Grok Build sets it once its own history
    /// delete is accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub messages_closed: Option<String>,
    /// Resident Grok conversations on the process this session shares, as last
    /// listed. Absent until the first list answers. Separate from this
    /// transcript. An empty list is a real answer: nothing is resident.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resident_sessions: Option<Vec<ResidentSession>>,
    pub turns: Vec<TurnSnapshot>,
}

/// One resident Grok Build conversation on a shared process.
///
/// `yolo` is not a field. On 1.0.24 it stayed true after always-approve was
/// turned off, and the 1.0.62 list still carries it without tracking the
/// permission mode.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ResidentSession {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub worktree: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub activity: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub resident: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub changed_at_unix_ms: Option<u64>,
    /// `origin.kind` from the list, such as `local`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub origin: Option<String>,
}

/// A task's last reported state. Missing status is unknown; disappearance from
/// the live set is not evidence of completion. Vendor status strings are kept
/// verbatim so a new status cannot silently become success.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionTask {
    pub id: String,
    pub description: String,
    /// The child's last observed model, as reported by its Agent. Never
    /// inferred from the parent's model or a requested model alias.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    /// The child's reported reasoning effort, in the Agent's own vocabulary.
    /// Missing means unreported, not the parent's setting or a default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reasoning_effort: Option<String>,
    /// What the Agent says this task is, verbatim: Claude Code reports
    /// `local_bash`, `local_agent`, `local_workflow` and others.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub kind: Option<String>,
    /// A dynamic workflow's own name, from its script's `meta.name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workflow_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tool_call_id: Option<ToolCallId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub origin_turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub backgrounded: Option<bool>,
    pub ambient: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub summary: Option<String>,
    /// A completed task's last whole assistant message observed from its Agent,
    /// retained separately from its short summary. The task remains its author;
    /// this is not a new message or turn from the parent. May be bounded with
    /// explicit omitted bytes, and remains readable in passive snapshots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub report: Option<ToolText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_file: Option<AgentPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cwd: Option<AgentPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub usage: Option<SessionTaskUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
    /// The task takes the person's own words (`task.message`), at work or
    /// not: an Antigravity subagent, which is a conversation of its own, or
    /// a Muse subagent while it runs or once its result is ready.
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub accepts_messages: bool,
    /// The task's live child restarts on `task.retry`: a Muse workflow,
    /// running and unheld, with one live child at its latest attempt --
    /// and not within thirty seconds of an accepted retry, while the new
    /// attempt is still starting. The interface offers retry from this
    /// alone. Set again on the next task update once the cooldown passes.
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub retryable: bool,
    /// The held task runs on with `task.resume`: a Muse workflow, held,
    /// on a host of 1.4.6 or newer -- and not within thirty seconds of
    /// an accepted resume, while the continuation is still starting.
    /// The interface offers resume from this alone. Set again on the
    /// next task update once the cooldown passes.
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub resumable: bool,
    /// The running task holds with `task.pause`: a Muse workflow,
    /// running and unheld, on a host of 1.4.6 or newer -- older hosts
    /// hold no resume, so a pause there has no way back. The
    /// interface offers pause from this alone.
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub pausable: bool,
    /// The desktop may close this task for good (`task.close`): a Muse
    /// subagent whose result is ready, owner-closed by `subagent/close`
    /// (measured on 1.4.8). Closing is terminal -- the child takes no
    /// follow-up, resume or reopen afterwards -- and is never offered
    /// while the child runs, which the host refuses in any case.
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub closable: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionTaskUsage {
    #[ts(type = "number")]
    pub tokens: u64,
    #[ts(type = "number")]
    pub tool_calls: u64,
    #[ts(type = "number")]
    pub duration_ms: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundTaskReference {
    pub id: String,
    pub description: String,
    pub ambient: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionTasks {
    pub items: Vec<SessionTask>,
    /// An authoritative replacement set, independent of event ordering.
    pub live_background: Vec<BackgroundTaskReference>,
    /// False after process exit. Old task history is retained without claiming
    /// that the desktop is still observing those processes.
    pub observing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_message: Option<String>,
    /// A failed observation is not an empty live set or a task failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub observation_error: Option<String>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsage {
    #[ts(type = "number")]
    pub used: u64,
    #[ts(type = "number")]
    pub size: u64,
}

impl SessionSnapshot {
    pub fn apply_event(&mut self, event: &SessionEvent) {
        if event.session_id != self.session_id {
            return;
        }
        self.seq = event.seq;
        match &event.event {
            SessionEventKind::TasksChanged { tasks } => self.tasks = Some(tasks.clone()),
            SessionEventKind::GoalChanged { goal } => self.goal.clone_from(goal),
            SessionEventKind::PlanDecisionChanged { plan } => self.pending_plan.clone_from(plan),
            SessionEventKind::ConversationRewound { .. } => self.pending_plan = None,
            SessionEventKind::TurnStarted { .. } => {
                self.pending_plan = None;
                self.runtime = SessionRuntimeState::Running;
                if let Some(turn_id) = &event.turn_id
                    && !self.turns.iter().any(|turn| &turn.turn_id == turn_id)
                {
                    self.turns.push(TurnSnapshot {
                        turn_id: turn_id.clone(),
                        status: TurnStatus::Running,
                        model_for_turn: None,
                        retracted: false,
                    });
                }
            }
            SessionEventKind::TurnModelSelected { model_for_turn } => {
                if let Some(turn) = self
                    .turns
                    .iter_mut()
                    .find(|turn| Some(&turn.turn_id) == event.turn_id.as_ref())
                {
                    turn.model_for_turn = Some(model_for_turn.clone());
                }
            }
            SessionEventKind::TurnCompleted { status, .. } => {
                self.runtime = SessionRuntimeState::Ready;
                if let Some(turn) = self
                    .turns
                    .iter_mut()
                    .find(|turn| Some(&turn.turn_id) == event.turn_id.as_ref())
                {
                    turn.status = status.clone();
                }
            }
            SessionEventKind::TurnRetracted { .. } => {
                // The retract lands before the turn's cancelled completion,
                // which then only sets the status: the mark survives it.
                if let Some(turn) = self
                    .turns
                    .iter_mut()
                    .find(|turn| Some(&turn.turn_id) == event.turn_id.as_ref())
                {
                    turn.retracted = true;
                }
            }
            SessionEventKind::AgentExited { .. } => {
                self.runtime = SessionRuntimeState::Exited;
                if let Some(tasks) = &mut self.tasks {
                    tasks.observing = false;
                    tasks.live_background.clear();
                }
            }
            SessionEventKind::ProtocolError { .. } => {
                self.runtime = SessionRuntimeState::ProtocolError;
            }
            SessionEventKind::ConfigOptionsChanged { config_options } => {
                self.config_options.clone_from(config_options);
            }
            SessionEventKind::CommandsChanged { commands } => {
                self.commands.clone_from(commands);
            }
            SessionEventKind::ResidentSessions { sessions } => {
                self.resident_sessions = Some(sessions.clone());
            }
            // Steering starts no turn and ends none: the snapshot's runtime and
            // turn list are already what this event's turn made them.
            SessionEventKind::TurnSteered { .. }
            | SessionEventKind::TurnRetryScheduled { .. }
            | SessionEventKind::AgentMessageChunk { .. }
            | SessionEventKind::AgentThoughtChunk { .. }
            | SessionEventKind::AgentMessageSnapshot { .. }
            | SessionEventKind::AgentThoughtSnapshot { .. }
            | SessionEventKind::CommandOutput { .. }
            | SessionEventKind::ToolCall { .. }
            | SessionEventKind::PlanUpdated { .. }
            | SessionEventKind::TurnDiffUpdated { .. }
            | SessionEventKind::TurnTiming { .. }
            | SessionEventKind::ApprovalRequested { .. }
            | SessionEventKind::Notice { .. }
            | SessionEventKind::Announcement { .. }
            | SessionEventKind::SkillsChanged
            | SessionEventKind::FilesChanged { .. }
            | SessionEventKind::Unknown { .. } => {}
            SessionEventKind::ContextUsage { used, size } => {
                // A window of zero is not a reading. Codex's own wrapper
                // returns nothing rather than guessing when the model has not
                // reported one, and a ring divided by zero is worse than none.
                self.context_usage = (*size > 0).then_some(ContextUsage {
                    used: *used,
                    size: *size,
                });
            }
        }
    }

    pub fn apply_events<'a, I>(&mut self, events: I)
    where
        I: IntoIterator<Item = &'a SessionEvent>,
    {
        for event in events {
            if event.seq > self.seq {
                self.apply_event(event);
            }
        }
    }
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum DomainTypeError {
    #[error("{0} cannot be empty")]
    EmptyId(&'static str),
    #[error("agent path must be absolute: {0}")]
    AgentPathNotAbsolute(String),
    #[error("workspace relative path must be non-empty and contain only normal components: {0}")]
    InvalidRelativePath(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AgentKind, ApprovalRequest, CreateSessionResponse};

    #[test]
    fn ids_are_opaque_non_empty_strings() {
        let id = SessionId::new();
        assert!(!id.as_str().is_empty());
        assert!(SessionId::parse("").is_err());
    }

    /// An absolute path spelled the way this platform spells one.
    ///
    /// `AgentPath::new` defers to `Path::is_absolute`, and the platforms
    /// disagree: on Windows `/workspace` is rooted but names no volume, so it
    /// is not absolute. Four tests here wrote the POSIX form and had never
    /// passed on Windows. `agentd` keeps its own copy of this in
    /// `test_paths.rs` -- a crate cannot see another crate's `cfg(test)` items,
    /// and neither wants a feature flag for two lines of test support.
    fn absolute(relative: &str) -> String {
        if cfg!(windows) {
            format!(
                "C:\\{}",
                relative.trim_start_matches('/').replace('/', "\\")
            )
        } else {
            format!("/{}", relative.trim_start_matches('/'))
        }
    }

    #[test]
    fn the_test_path_helper_is_absolute_on_this_platform() {
        assert!(Path::new(&absolute("workspace")).is_absolute());
        assert!(AgentPath::new(absolute("workspace")).is_ok());
    }

    #[test]
    fn agent_and_workspace_paths_use_separate_types() {
        assert!(AgentPath::new(absolute("workspace/src/main.rs")).is_ok());
        assert!(AgentPath::new("src/main.rs").is_err());
        assert!(RelPath::new("src/main.rs").is_ok());
        assert!(RelPath::new("../secret").is_err());
        assert!(RelPath::new("/etc/passwd").is_err());
        assert!(serde_json::from_str::<AgentPath>(r#""relative""#).is_err());
        assert!(serde_json::from_str::<RelPath>(r#""../escape""#).is_err());
    }

    #[test]
    fn snapshot_serialization_uses_camel_case_and_seq() {
        let snapshot = SessionSnapshot {
            session_id: SessionId::parse("session-1").unwrap(),
            workspace_root: WorkspaceRootId::parse("root-1").unwrap(),
            workspace_path: AgentPath::new(absolute("workspace")).unwrap(),
            transport: SessionTransport::Native,
            seq: 7,
            runtime: SessionRuntimeState::Ready,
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
        };

        let value = serde_json::to_value(snapshot).unwrap();
        assert_eq!(value["seq"], 7);
        assert_eq!(value["workspacePath"], absolute("workspace"));
        assert!(
            value.get("messagesClosed").is_none(),
            "a conversation that still accepts messages omits the reason"
        );
        assert!(
            value.get("residentSessions").is_none(),
            "a session that has not listed a roster omits it"
        );
    }

    #[test]
    fn image_input_capability_keeps_unknown_distinct_from_false() {
        let legacy = serde_json::json!({
            "sessionId":"image-input", "workspaceRoot":"root", "workspacePath":absolute("workspace"),
            "seq":0, "runtime":"ready", "configOptions":[], "commands":[], "turns":[],
            "acceptsImagePrompts":true
        });
        let mut snapshot: SessionSnapshot = serde_json::from_value(legacy).unwrap();
        assert_eq!(snapshot.image_input_supported, None);
        for declared in [None, Some(false), Some(true)] {
            snapshot.image_input_supported = declared;
            let wire = serde_json::to_value(&snapshot).unwrap();
            assert_eq!(wire["acceptsImagePrompts"], true);
            assert_eq!(
                wire.get("imageInputSupported"),
                declared.map(serde_json::Value::Bool).as_ref()
            );
            let read: SessionSnapshot = serde_json::from_value(wire).unwrap();
            assert_eq!(read.image_input_supported, declared);
        }
        assert!(
            SessionSnapshot::decl(&ts_rs::Config::default())
                .contains("imageInputSupported?: boolean")
        );
    }

    #[test]
    fn a_resident_roster_replaces_the_snapshot_and_starts_no_turn() {
        let mut snapshot: SessionSnapshot = serde_json::from_value(serde_json::json!({
            "sessionId":"roster", "workspaceRoot":"workspace", "workspacePath":absolute("workspace"),
            "seq":0, "runtime":"ready", "configOptions":[], "commands":[], "turns":[]
        }))
        .unwrap();
        assert!(snapshot.resident_sessions.is_none());
        let sessions = vec![ResidentSession {
            id: "native".to_owned(),
            title: None,
            cwd: Some(absolute("workspace")),
            worktree: false,
            model: Some("grok-4.5".to_owned()),
            reasoning_effort: Some("low".to_owned()),
            activity: Some("idle".to_owned()),
            resident: true,
            changed_at_unix_ms: Some(1),
            origin: Some("local".to_owned()),
        }];
        snapshot.apply_event(&SessionEvent {
            session_id: snapshot.session_id.clone(),
            seq: 1,
            turn_id: None,
            event: SessionEventKind::ResidentSessions {
                sessions: sessions.clone(),
            },
        });
        assert_eq!(snapshot.runtime, SessionRuntimeState::Ready);
        assert!(snapshot.turns.is_empty());
        assert_eq!(
            snapshot.resident_sessions.as_deref(),
            Some(sessions.as_slice())
        );
        snapshot.apply_event(&SessionEvent {
            session_id: snapshot.session_id.clone(),
            seq: 2,
            turn_id: None,
            event: SessionEventKind::ResidentSessions {
                sessions: Vec::new(),
            },
        });
        assert_eq!(snapshot.resident_sessions.as_deref(), Some([].as_slice()));
    }

    #[test]
    fn task_snapshots_replace_activity_without_completing_turns() {
        let mut snapshot: SessionSnapshot = serde_json::from_value(serde_json::json!({
            "sessionId":"tasks", "workspaceRoot":"workspace", "workspacePath":absolute("workspace"),
            "seq":0, "runtime":"running", "configOptions":[], "commands":[], "turns":[]
        }))
        .unwrap();
        assert!(snapshot.tasks.is_none());
        let tasks = SessionTasks {
            observing: true,
            live_background: vec![BackgroundTaskReference {
                id: "one".to_owned(),
                description: "Watch".to_owned(),
                ambient: true,
            }],
            ..Default::default()
        };
        let event = SessionEvent {
            session_id: snapshot.session_id.clone(),
            seq: 1,
            turn_id: None,
            event: SessionEventKind::TasksChanged { tasks },
        };
        snapshot.apply_event(&event);
        assert_eq!(snapshot.runtime, SessionRuntimeState::Running);
        assert!(snapshot.turns.is_empty());
        let replacement = SessionEvent {
            seq: 2,
            event: SessionEventKind::TasksChanged {
                tasks: SessionTasks {
                    observing: true,
                    ..Default::default()
                },
            },
            ..event.clone()
        };
        snapshot.apply_event(&replacement);
        assert!(snapshot.tasks.as_ref().unwrap().live_background.is_empty());
        snapshot.apply_event(&SessionEvent {
            seq: 3,
            event: SessionEventKind::AgentExited { exit_code: None },
            ..event
        });
        assert!(!snapshot.tasks.as_ref().unwrap().observing);
        let round_trip: SessionSnapshot =
            serde_json::from_value(serde_json::to_value(&snapshot).unwrap()).unwrap();
        assert_eq!(round_trip, snapshot);
    }

    #[test]
    fn key_types_have_typescript_declarations() {
        let config = ts_rs::Config::default();
        assert!(SessionSnapshot::decl(&config).contains("seq: number"));
        assert!(ScopedPath::decl(&config).contains("in_workspace"));
        assert!(SessionEvent::decl(&config).contains("SessionEventKind"));
        assert!(CreateSessionResponse::decl(&config).contains("SessionSnapshot"));
        assert!(ApprovalRequest::decl(&config).contains("ApprovalOption"));
        assert!(AgentKind::decl(&config).contains("grok"));
        assert!(AgentKind::decl(&config).contains("muse"));
        assert!(AgentKind::decl(&config).contains("claude"));
        assert!(AgentKind::decl(&config).contains("antigravity"));
        assert!(SessionCommand::decl(&config).contains("SessionCommandAction"));
    }

    #[test]
    fn thought_chunks_remain_distinct_from_final_agent_text() {
        let thought = serde_json::to_value(SessionEventKind::AgentThoughtChunk {
            text: "considering".to_owned(),
        })
        .unwrap();
        let message = serde_json::to_value(SessionEventKind::AgentMessageChunk {
            text: "answer".to_owned(),
        })
        .unwrap();
        assert_eq!(thought["type"], "agent_thought_chunk");
        assert_eq!(message["type"], "agent_message_chunk");
    }

    #[test]
    fn turn_started_carries_the_prompt_for_replay() {
        let started = serde_json::to_value(SessionEventKind::TurnStarted {
            skill: None,
            prompt: "restore me".to_owned(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            origin: None,
        })
        .unwrap();
        assert_eq!(started["type"], "turn_started");
        assert_eq!(started["prompt"], "restore me");
        // A user turn says nothing about an origin or mentions when absent, so
        // journals written before those fields existed and after read the same.
        assert!(started.get("origin").is_none());
        assert!(started.get("mentions").is_none());
    }

    #[test]
    fn turn_started_round_trips_mentions_and_reads_legacy_events_without_them() {
        let with_mentions = SessionEventKind::TurnStarted {
            skill: None,
            prompt: "check this".to_owned(),
            attachments: Vec::new(),
            mentions: vec![crate::ContextMentionSummary {
                kind: crate::ContextMentionKind::Terminal,
                id: "term-1".to_owned(),
                label: "bash".to_owned(),
                description: Some("cargo test".to_owned()),
                server_name: None,
                mime_type: None,
                selection_bytes: Some(12),
            }],
            origin: None,
        };
        let encoded = serde_json::to_value(&with_mentions).unwrap();
        assert_eq!(encoded["mentions"][0]["kind"], "terminal");
        assert_eq!(encoded["mentions"][0]["id"], "term-1");
        assert_eq!(encoded["mentions"][0]["label"], "bash");
        assert_eq!(encoded["mentions"][0]["description"], "cargo test");
        assert_eq!(encoded["mentions"][0]["selectionBytes"], 12);
        assert!(encoded["mentions"][0].get("serverName").is_none());
        let decoded: SessionEventKind = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, with_mentions);

        let old: SessionEventKind = serde_json::from_value(
            serde_json::json!({"type":"turn_started","prompt":"hello","attachments":[]}),
        )
        .unwrap();
        assert!(matches!(
            old,
            SessionEventKind::TurnStarted { ref mentions, .. } if mentions.is_empty()
        ));
    }

    #[test]
    fn queued_prompt_omits_empty_mentions_and_round_trips_queued_mentions() {
        let plain = QueuedPrompt {
            id: QueuedPromptId::new(),
            prompt: "later".to_owned(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            queued_at_unix_ms: 42,
            skill: None,
        };
        let encoded_plain = serde_json::to_value(&plain).unwrap();
        assert!(encoded_plain.get("mentions").is_none());
        let decoded_plain: QueuedPrompt = serde_json::from_value(encoded_plain).unwrap();
        assert_eq!(decoded_plain, plain);

        let with_mention = QueuedPrompt {
            mentions: vec![crate::QueuedMention {
                id: "m-1".to_owned(),
                summary: crate::ContextMentionSummary {
                    kind: crate::ContextMentionKind::Rule,
                    id: "file:///w/.agent/rules/style.md".to_owned(),
                    label: "style.md".to_owned(),
                    description: Some("Style".to_owned()),
                    server_name: None,
                    mime_type: None,
                    selection_bytes: None,
                },
            }],
            ..plain
        };
        let encoded = serde_json::to_value(&with_mention).unwrap();
        assert_eq!(encoded["mentions"][0]["id"], "m-1");
        assert_eq!(encoded["mentions"][0]["summary"]["label"], "style.md");
        let decoded: QueuedPrompt = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, with_mention);
    }

    #[test]
    fn turn_steered_round_trips_mentions_and_omits_when_empty() {
        let plain = serde_json::to_value(SessionEventKind::TurnSteered {
            prompt: "also check tests".to_owned(),
            attachments: Vec::new(),
            skill: None,
            mentions: Vec::new(),
        })
        .unwrap();
        assert_eq!(plain["type"], "turn_steered");
        assert!(plain.get("mentions").is_none());

        let with_mentions = SessionEventKind::TurnSteered {
            prompt: "use this rule".to_owned(),
            attachments: Vec::new(),
            skill: None,
            mentions: vec![crate::ContextMentionSummary {
                kind: crate::ContextMentionKind::Rule,
                id: "file:///w/.agent/rules/style.md".to_owned(),
                label: "style.md".to_owned(),
                description: Some("Style".to_owned()),
                server_name: None,
                mime_type: None,
                selection_bytes: None,
            }],
        };
        let encoded = serde_json::to_value(&with_mentions).unwrap();
        assert_eq!(encoded["mentions"][0]["kind"], "rule");
        assert_eq!(encoded["mentions"][0]["label"], "style.md");
        let decoded: SessionEventKind = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, with_mentions);

        let old: SessionEventKind = serde_json::from_value(
            serde_json::json!({"type":"turn_steered","prompt":"mid-turn","attachments":[]}),
        )
        .unwrap();
        assert!(matches!(
            old,
            SessionEventKind::TurnSteered { ref mentions, .. } if mentions.is_empty()
        ));
    }

    #[test]
    fn a_turn_the_agent_began_says_why_and_old_journals_still_read() {
        let begun = serde_json::to_value(SessionEventKind::TurnStarted {
            skill: None,
            prompt: String::new(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            origin: Some(TurnOrigin::BackgroundTask {
                summary: Some("Background command completed".to_owned()),
            }),
        })
        .unwrap();
        assert_eq!(
            begun["origin"],
            serde_json::json!({"type":"background_task","summary":"Background command completed"})
        );
        let old: SessionEventKind = serde_json::from_value(
            serde_json::json!({"type":"turn_started","prompt":"hello","attachments":[]}),
        )
        .unwrap();
        assert!(matches!(
            old,
            SessionEventKind::TurnStarted { origin: None, .. }
        ));
    }

    #[test]
    fn terminal_events_remain_distinct_on_the_wire() {
        let exited =
            serde_json::to_value(SessionEventKind::AgentExited { exit_code: Some(7) }).unwrap();
        let protocol_error = serde_json::to_value(SessionEventKind::ProtocolError {
            message: "bad frame".to_owned(),
        })
        .unwrap();
        let completed = serde_json::to_value(SessionEventKind::TurnCompleted {
            status: TurnStatus::Completed,
            stop_reason: "end_turn".to_owned(),
        })
        .unwrap();

        assert_eq!(exited["type"], "agent_exited");
        assert_eq!(protocol_error["type"], "protocol_error");
        assert_eq!(completed["type"], "turn_completed");
    }

    #[test]
    fn client_command_output_is_distinct_from_agent_text() {
        let output = serde_json::to_value(SessionEventKind::CommandOutput {
            text: "context report".to_owned(),
        })
        .unwrap();

        assert_eq!(output["type"], "command_output");
        assert_eq!(output["text"], "context report");
    }

    #[test]
    fn a_tool_call_journaled_before_details_existed_still_reads() {
        let old =
            r#"{"type":"tool_call","tool_call_id":"t1","title":"cargo test","status":"completed"}"#;
        let event: SessionEventKind = serde_json::from_str(old).unwrap();
        assert_eq!(
            event,
            SessionEventKind::tool_call(
                ToolCallId::parse("t1").unwrap(),
                "cargo test".to_owned(),
                ToolCallStatus::Completed,
            )
        );
        // And a detail-less event writes no empty keys a reader would have
        // to tell apart from "unchanged".
        let written = serde_json::to_value(&event).unwrap();
        assert!(written.get("kind").is_none());
        assert!(written.get("detail").is_none());
    }

    #[test]
    fn tool_detail_serializes_with_its_own_tag_and_bounded_text() {
        let event = SessionEventKind::ToolCall {
            tool_call_id: ToolCallId::parse("t2").unwrap(),
            title: "cargo test".to_owned(),
            status: ToolCallStatus::Failed,
            kind: Some(ToolKind::Execute),
            detail: Some(ToolDetail::Command {
                command: "cargo test".to_owned(),
                cwd: None,
                output: Some(ToolText {
                    text: "error".to_owned(),
                    output_readable: false,
                    omitted_bytes: Some(42),
                }),
                exit_code: Some(101),
                duration_ms: Some(1200),
                description: None,
                git_operation: None,
            }),
        };
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["kind"], "execute");
        assert_eq!(value["detail"]["type"], "command");
        assert_eq!(value["detail"]["exit_code"], 101);
        assert_eq!(value["detail"]["output"]["omittedBytes"], 42);
        assert!(value["detail"].get("cwd").is_none());
        let back: SessionEventKind = serde_json::from_value(value).unwrap();
        assert_eq!(back, event);
    }

    #[test]
    fn a_plan_update_carries_every_entry_and_its_status() {
        let event = SessionEventKind::PlanUpdated {
            entries: vec![
                PlanEntry {
                    content: "Read the adapter".to_owned(),
                    status: PlanEntryStatus::Completed,
                },
                PlanEntry {
                    content: "Map the items".to_owned(),
                    status: PlanEntryStatus::InProgress,
                },
            ],
            explanation: None,
        };
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["type"], "plan_updated");
        assert_eq!(value["entries"][1]["status"], "in_progress");
        assert!(value.get("explanation").is_none());
    }

    #[test]
    fn the_last_event_decides_the_runtime_after_a_process_exit() {
        // Adapters that finish an interrupted turn *and* announce the exit have
        // to emit them in that order. Reversed, `TurnCompleted` resets the
        // runtime to `Ready` and the handle claims a process it no longer has.
        let mut snapshot = SessionSnapshot {
            session_id: SessionId::new(),
            workspace_root: WorkspaceRootId::new(),
            workspace_path: AgentPath::new(absolute("w")).unwrap(),
            transport: SessionTransport::Native,
            seq: 0,
            runtime: SessionRuntimeState::Ready,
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
        };
        let turn_id = TurnId::new();
        let session_id = snapshot.session_id.clone();
        let event = |seq: u64, turn: Option<TurnId>, event: SessionEventKind| SessionEvent {
            session_id: session_id.clone(),
            seq,
            turn_id: turn,
            event,
        };
        snapshot.apply_event(&event(
            1,
            Some(turn_id.clone()),
            SessionEventKind::TurnStarted {
                skill: None,
                prompt: "go".to_owned(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                origin: None,
            },
        ));
        assert_eq!(snapshot.runtime, SessionRuntimeState::Running);

        snapshot.apply_event(&event(
            2,
            Some(turn_id.clone()),
            SessionEventKind::TurnCompleted {
                status: TurnStatus::Failed,
                stop_reason: "agent_exited".to_owned(),
            },
        ));
        assert_eq!(
            snapshot.runtime,
            SessionRuntimeState::Ready,
            "finishing the turn alone cannot say the process is gone"
        );

        snapshot.apply_event(&event(
            3,
            None,
            SessionEventKind::AgentExited { exit_code: Some(1) },
        ));
        assert_eq!(snapshot.runtime, SessionRuntimeState::Exited);
    }

    #[test]
    fn applying_later_events_reconstructs_an_equivalent_session_view() {
        let session_id = SessionId::parse("session-1").unwrap();
        let turn_id = TurnId::parse("turn-1").unwrap();
        let mut expected = SessionSnapshot {
            session_id: session_id.clone(),
            workspace_root: WorkspaceRootId::parse("root-1").unwrap(),
            workspace_path: AgentPath::new(absolute("workspace")).unwrap(),
            transport: SessionTransport::Native,
            seq: 0,
            runtime: SessionRuntimeState::Ready,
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
        };
        let events = [
            SessionEvent {
                session_id: session_id.clone(),
                seq: 1,
                turn_id: Some(turn_id.clone()),
                event: SessionEventKind::TurnStarted {
                    skill: None,
                    prompt: "hello".to_owned(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    origin: None,
                },
            },
            SessionEvent {
                session_id: session_id.clone(),
                seq: 2,
                turn_id: Some(turn_id.clone()),
                event: SessionEventKind::AgentMessageChunk {
                    text: "ignored in the view".to_owned(),
                },
            },
            SessionEvent {
                session_id: session_id.clone(),
                seq: 3,
                turn_id: Some(turn_id.clone()),
                event: SessionEventKind::TurnCompleted {
                    status: TurnStatus::Completed,
                    stop_reason: "end_turn".to_owned(),
                },
            },
            SessionEvent {
                session_id: session_id.clone(),
                seq: 4,
                turn_id: None,
                event: SessionEventKind::ConfigOptionsChanged {
                    config_options: vec![SessionConfigOption {
                        id: "model".to_owned(),
                        name: "Model".to_owned(),
                        description: None,
                        category: Some("model".to_owned()),
                        current_value: SessionConfigValue::String("grok-4.5".to_owned()),
                        choices: Vec::new(),
                        change_behavior: SessionConfigChangeBehavior::Live,
                    }],
                },
            },
        ];
        expected.apply_events(&events);

        let mut from_snapshot = expected.clone();
        from_snapshot.seq = 2;
        from_snapshot.runtime = SessionRuntimeState::Running;
        from_snapshot.turns = vec![TurnSnapshot {
            turn_id,
            status: TurnStatus::Running,
            model_for_turn: None,
            retracted: false,
        }];
        from_snapshot.config_options.clear();
        from_snapshot.apply_events(&events);

        assert_eq!(from_snapshot, expected);
        assert_eq!(expected.seq, 4);
        assert_eq!(expected.runtime, SessionRuntimeState::Ready);
        assert_eq!(expected.turns[0].status, TurnStatus::Completed);
        assert_eq!(
            expected.config_options[0].current_value,
            SessionConfigValue::String("grok-4.5".to_owned())
        );
    }
}
