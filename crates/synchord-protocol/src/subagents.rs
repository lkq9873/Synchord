//! Read-only views of Agent child conversations, never live Synchord session handles.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::SessionId;

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListSubagentsParams {
    pub session_id: SessionId,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadSubagentParams {
    pub session_id: SessionId,
    /// Opaque id from this parent's list, not its display path or a session id.
    pub subagent_id: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SubagentStatus {
    Idle,
    Running,
    WaitingForApproval,
    WaitingForInput,
    NotLoaded,
    Error,
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SubagentItemKind {
    UserMessage,
    AssistantMessage,
    ReasoningSummary,
    Tool,
    Notice,
}

/// A display projection, without native arguments, encrypted reasoning or blobs.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SubagentItem {
    pub id: String,
    pub turn_id: String,
    pub kind: SubagentItemKind,
    pub text: String,
    /// Text or unsupported content was omitted from this item.
    pub content_omitted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub started_at_unix_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub completed_at_unix_ms: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SubagentSummary {
    pub id: String,
    /// The child's last observed model; no parent-model substitution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    /// Native effort vocabulary. Missing means the child did not report it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reasoning_effort: Option<String>,
    /// Direct parent identity in this Agent's view; may itself be a child
    /// of the selected conversation.
    pub parent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    /// A native collaboration path such as `/root/counter`, never a file path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_path: Option<String>,
    /// The owning conversation's task id, when its existing task controls
    /// apply to this child. The child view itself remains read-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub task_id: Option<String>,
    /// Runtime state. Idle/not_loaded are not proof that the task completed.
    pub status: SubagentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub created_at_unix_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub updated_at_unix_ms: Option<u64>,
    /// Latest user/assistant message found in the bounded native item tail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_message: Option<SubagentItem>,
    /// A failed or incomplete lookup is distinct from a known empty history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_message_unavailable_reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListSubagentsResponse {
    pub subagents: Vec<SubagentSummary>,
    pub subagents_omitted: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReadSubagentResponse {
    pub subagent: SubagentSummary,
    /// Oldest to newest within the retained tail. Replace on refresh; no live
    /// event subscription or durable sequence is implied.
    pub items: Vec<SubagentItem>,
    pub items_omitted: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn old_child_and_task_rows_keep_unreported_model_fields_absent() {
        let row: SubagentSummary = serde_json::from_value(json!({
            "id":"child","parentId":"parent","status":"idle"}))
        .unwrap();
        let serialized = serde_json::to_value(row).unwrap();
        assert!(serialized.get("model").is_none());
        assert!(serialized.get("reasoningEffort").is_none());
        let mut task: crate::SessionTask = serde_json::from_value(json!({
            "id":"task","description":"Child","ambient":false}))
        .unwrap();
        assert!(task.model.is_none() && task.reasoning_effort.is_none());
        task.model = Some("native-child-model".into());
        task.reasoning_effort = Some("native-effort".into());
        let serialized = serde_json::to_value(task).unwrap();
        assert_eq!(serialized["model"], "native-child-model");
        assert_eq!(serialized["reasoningEffort"], "native-effort");
    }

    #[test]
    fn read_only_requests_do_not_accept_focus_resume_or_native_cursors() {
        for field in ["resume", "focus", "cursor", "threadId"] {
            let mut params = json!({"sessionId":"parent", "subagentId":"child"});
            params[field] = json!(true);
            assert!(serde_json::from_value::<ReadSubagentParams>(params).is_err());
        }
    }

    #[test]
    fn empty_list_and_unknown_runtime_state_remain_distinct() {
        let response = ListSubagentsResponse {
            subagents: vec![],
            subagents_omitted: false,
        };
        assert_eq!(
            serde_json::to_value(response).unwrap(),
            json!({"subagents":[], "subagentsOmitted":false})
        );
        assert_eq!(
            serde_json::to_value(SubagentStatus::Unknown).unwrap(),
            json!("unknown")
        );
    }

    #[test]
    fn replay_wire_fields_preserve_identity_omissions_and_millisecond_times() {
        let item = json!({
            "id":"message", "turnId":"turn", "kind":"assistant_message",
            "text":"A bounded reply", "contentOmitted":true,
            "completedAtUnixMs":1_800_000_000_123_u64
        });
        let wire = json!({
            "subagent":{
                "id":"child", "parentId":"parent", "agentPath":"/root/counter",
                "status":"waiting_for_input", "updatedAtUnixMs":1_800_000_000_000_u64,
                "lastMessage":item
            },
            "items":[item], "itemsOmitted":true
        });
        let decoded: ReadSubagentResponse = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), wire);
        assert_eq!(
            serde_json::to_value(crate::SessionCommandAction::ShowSubagents).unwrap(),
            json!({"type":"show_subagents"})
        );
    }
}
