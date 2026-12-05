//! Memory controls save Codex user defaults; they are not conversation turns.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::SessionId;

/// `session.memories.read` and `session.memories.enable`. Requires a live Codex
/// session; neither call starts or resumes one.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionMemoriesParams {
    pub session_id: SessionId,
}

/// Effective defaults for future threads in this workspace, resolved by Codex.
/// These do not describe memory already in the current thread's context or its
/// generation eligibility (Codex exposes no read method for that eligibility).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionMemorySettings {
    pub enabled: bool,
    pub use_memories: bool,
    pub generate_memories: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionMemoriesResponse {
    pub settings: SessionMemorySettings,
}

/// Save only the specified defaults. An explicit generation setting also
/// updates this thread's eligibility, even if the default already matches.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateSessionMemoriesParams {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub use_memories: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub generate_memories: Option<bool>,
}

/// `session.memories.enable` and `session.memories.update`. A successful reply
/// means Codex acknowledged saving user config. Readback and the current-thread
/// update can fail independently afterwards: show warnings and allow a retry.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSessionMemoriesResponse {
    pub config_saved: bool,
    /// Absent when readback failed; never substitute the requested values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub settings: Option<SessionMemorySettings>,
    /// Present only for an explicit generation update. This is an acknowledgement
    /// of this operation, not a durable measurement of thread state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub current_thread_generation_applied: Option<bool>,
    pub warnings: Vec<String>,
}

/// `session.memories.reset`: confirm deletion of ALL memories in this Codex
/// home, across conversations. Conversation histories and settings are retained.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResetSessionMemoriesParams {
    pub session_id: SessionId,
    pub confirm: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ResetSessionMemoriesResponse {
    pub reset: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn partial_success_does_not_invent_effective_or_current_thread_state() {
        let response = UpdateSessionMemoriesResponse {
            config_saved: true,
            settings: None,
            current_thread_generation_applied: None,
            warnings: vec!["Readback failed".into()],
        };
        assert_eq!(
            serde_json::to_value(response).unwrap(),
            json!({
                "configSaved":true, "warnings":["Readback failed"]
            })
        );
    }

    #[test]
    fn clients_cannot_supply_native_paths_or_omit_reset_confirmation() {
        assert!(
            serde_json::from_value::<SessionMemoriesParams>(json!({
                "sessionId":"session", "filePath":"another-home/config.toml"
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<ResetSessionMemoriesParams>(json!({
                "sessionId":"session"
            }))
            .is_err()
        );
    }
}

/// Read-only memory context selected for an already running/resumed conversation.
/// `session.memory.read` never starts an Agent or reads another conversation.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadSessionMemoryParams {
    pub session_id: SessionId,
}

/// A missing summary is different from an Agent that cannot provide this read.
/// This is the selected memory summary, not a claim that every line was used
/// by the model, and not the Agent's editable memory files or global settings.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SessionMemory {
    Available { summary: String },
    Empty { reason: String },
    Unsupported { reason: String },
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadSessionMemoryResponse {
    pub memory: SessionMemory,
}
