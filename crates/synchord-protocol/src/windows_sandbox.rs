use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum CodexWindowsSandboxReadiness {
    Ready,
    NotConfigured,
    UpdateRequired,
    /// The connected Synchord service runs outside native Windows.
    Unsupported,
}

/// `agent.codexSandbox.readiness` with an empty request.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadCodexWindowsSandboxResponse {
    pub status: CodexWindowsSandboxReadiness,
}

/// `agent.codexSandbox.setupStart` with an empty request. Completion follows
/// in a notification once Windows and Codex have handled the request.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StartCodexWindowsSandboxResponse {
    pub started: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum CodexWindowsSandboxSetupOutcome {
    Succeeded,
    Failed,
    /// The service did not receive a conclusive completion from Codex.
    Unknown,
}

/// `agent.codexSandbox.setupCompleted` on the Windows service connection.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CodexWindowsSandboxSetupCompletedNotification {
    pub outcome: CodexWindowsSandboxSetupOutcome,
    /// The original error from Codex when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}
