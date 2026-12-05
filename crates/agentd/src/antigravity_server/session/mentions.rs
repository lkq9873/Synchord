//! Structured `@` context mentions for Antigravity (`session.mentions.list`
//! and `turn.start.mentions`).
//!
//! Verified on `language_server` 2.34.0:
//! - `SendUserCascadeMessage.items` natively accepts `ContextScopeItem` objects
//!   for `conversation` (`ConversationScopeItem`), `terminal`
//!   (`TerminalScopeItem`), `rule` (`RuleScopeItem`), `mcpResource`
//!   (`McpResourceItem`), and `mcpPrompt` (`McpPromptScopeItem`).
//! - `ContextScopeItem` has no native `mcpTool` variant, so MCP tool mentions
//!   from `GetMcpServerStates` are emitted as structured text references.
//! - `utils.conversationDetailsFromScopeItem` injects the referenced
//!   conversation's ID, title, and `transcript.jsonl` path; because reading a
//!   huge past transcript can exhaust context budget, Synchord measures each
//!   candidate's `transcript.jsonl` bytes, surfaces size warnings above
//!   `CONVERSATION_WARN_BYTES` (128 KiB), and refuses attaching conversations
//!   above `CONVERSATION_MAX_BYTES` (512 KiB).

use std::{collections::HashSet, fs, path::Path, sync::Arc};

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use synchord_protocol::{
    ContextMention, ContextMentionCandidate, ContextMentionKind, ContextMentionSummary,
    ListContextMentionsParams, ListContextMentionsResponse, RpcClient, RpcRequest,
};

use super::{ServerSession, policy, shared};
use crate::{ServerState, session::SessionHandle};

pub(crate) const CONVERSATION_WARN_BYTES: u64 = 128 * 1024;
pub(crate) const CONVERSATION_MAX_BYTES: u64 = 512 * 1024;
pub(crate) const TERMINAL_MAX_BYTES: u64 = 32 * 1024;
pub(crate) const MAX_MENTIONS_PER_TURN: usize = 16;

pub(super) struct ResolvedMentions {
    pub(super) items: Vec<Value>,
    pub(super) summaries: Vec<ContextMentionSummary>,
}

type RpcOutcome = Result<bool, Box<dyn std::error::Error + Send + Sync>>;

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> RpcOutcome {
    match dispatch(state, &request.method, request.params).await {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err((code, message)) => client.respond_error(request.id, code, message).await?,
    }
    Ok(false)
}

fn parse_params<T: DeserializeOwned>(params: Value) -> Result<T, (i32, String)> {
    serde_json::from_value(params).map_err(|e| (-32602, format!("Invalid parameters: {e}")))
}

async fn antigravity_session(
    state: &Arc<ServerState>,
    session_id: &synchord_protocol::SessionId,
) -> Result<ServerSession, (i32, String)> {
    let sessions = state.sessions.lock().await;
    let Some(handle) = sessions.get(session_id) else {
        return Err((-32004, "Conversation is not open".into()));
    };
    match handle {
        SessionHandle::AntigravityServer(session) => Ok(session.clone()),
        _ => Err((
            -32600,
            "Structured @ context mentions are currently supported only for Antigravity server sessions."
                .into(),
        )),
    }
}

async fn dispatch(
    state: &Arc<ServerState>,
    method: &str,
    params: Value,
) -> Result<Value, (i32, String)> {
    match method {
        "session.mentions.list" => {
            let p: ListContextMentionsParams = parse_params(params)?;
            let session = antigravity_session(state, &p.session_id).await?;
            let response = session.list_mentions(p).await.map_err(|e| (-32000, e))?;
            serde_json::to_value(response).map_err(|e| (-32000, e.to_string()))
        }
        _ => Err((-32601, format!("Unknown method: {method}"))),
    }
}

fn transcript_bytes(brain_folder: &Path) -> Option<u64> {
    let path = brain_folder
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl");
    let meta = fs::symlink_metadata(&path).ok()?;
    meta.is_file().then_some(meta.len())
}

fn estimate_tokens(bytes: u64) -> u64 {
    bytes.div_ceil(4)
}

fn conversation_size_assessment(
    bytes: Option<u64>,
) -> (Option<u64>, Option<u64>, bool, Option<String>) {
    let Some(bytes) = bytes else {
        return (None, None, false, None);
    };
    let tokens = estimate_tokens(bytes);
    let kib = bytes.div_ceil(1024);
    if bytes > CONVERSATION_MAX_BYTES {
        let max_kib = CONVERSATION_MAX_BYTES / 1024;
        let max_tokens = estimate_tokens(CONVERSATION_MAX_BYTES);
        return (
            Some(bytes),
            Some(tokens),
            true,
            Some(format!(
                "Too large to attach ({kib} KiB, ~{tokens} tokens; limit is {max_kib} KiB / ~{max_tokens} tokens). Compact that conversation or quote a specific artifact instead."
            )),
        );
    }
    if bytes > CONVERSATION_WARN_BYTES {
        return (
            Some(bytes),
            Some(tokens),
            false,
            Some(format!(
                "Large conversation ({kib} KiB, ~{tokens} tokens if read in full)."
            )),
        );
    }
    (Some(bytes), Some(tokens), false, None)
}

fn parse_conversation_candidates(
    trajectories: &Value,
    self_cascade_id: &str,
    folder_for: impl Fn(&str) -> std::path::PathBuf,
) -> Vec<ContextMentionCandidate> {
    let Some(map) = trajectories
        .get("trajectorySummaries")
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for (id, entry) in map {
        if id == self_cascade_id || id.trim().is_empty() {
            continue;
        }
        if entry.get("trajectoryType").and_then(Value::as_str)
            == Some("CORTEX_TRAJECTORY_TYPE_SIDE_QUESTION")
        {
            continue;
        }
        let title = entry
            .get("summary")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Untitled conversation")
            .to_owned();
        let step_count = entry
            .get("stepCount")
            .and_then(Value::as_u64)
            .map(|n| n.min(u32::MAX as u64) as u32);
        let updated_at = entry
            .get("lastModifiedTime")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let bytes = transcript_bytes(&folder_for(id));
        let (size_bytes, estimated_tokens, oversized, size_warning) =
            conversation_size_assessment(bytes);
        rows.push(ContextMentionCandidate {
            kind: ContextMentionKind::Conversation,
            id: id.clone(),
            label: title,
            description: step_count.map(|n| format!("{n} step(s)")),
            server_name: None,
            last_command: None,
            mime_type: None,
            updated_at,
            step_count,
            size_bytes,
            estimated_tokens,
            oversized,
            size_warning,
        });
    }
    rows.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.label.cmp(&b.label)));
    rows
}

fn parse_terminal_candidates(listed: &Value) -> Vec<ContextMentionCandidate> {
    let Some(items) = listed.get("terminals").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for item in items {
        let Some(process_id) = item
            .get("processId")
            .or_else(|| item.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(process_id);
        let last_command = item
            .get("lastCommand")
            .or_else(|| item.get("command"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        rows.push(ContextMentionCandidate {
            kind: ContextMentionKind::Terminal,
            id: process_id.to_owned(),
            label: name.to_owned(),
            description: last_command.clone(),
            server_name: None,
            last_command,
            mime_type: None,
            updated_at: None,
            step_count: None,
            size_bytes: None,
            estimated_tokens: None,
            oversized: false,
            size_warning: None,
        });
    }
    rows
}

fn parse_rule_candidates(listed: &Value) -> Vec<ContextMentionCandidate> {
    let Some(memories) = listed.get("memories").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for entry in memories {
        let scope = entry
            .pointer("/scope/projectScope")
            .or_else(|| entry.pointer("/scope/globalScope"));
        let uri = scope
            .and_then(|s| s.get("absoluteFilePath"))
            .and_then(Value::as_str)
            .filter(|s| s.starts_with("file://"))
            .map(str::to_owned)
            .or_else(|| {
                entry
                    .get("absolutePath")
                    .or_else(|| entry.get("memoryId"))
                    .and_then(Value::as_str)
                    .and_then(|p| policy::file_uri(p).ok())
            });
        let Some(uri) = uri else {
            continue;
        };
        let name = scope
            .and_then(|s| s.get("filePath"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                entry
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("rule")
            .to_owned();
        let description = scope
            .and_then(|s| s.get("description"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        rows.push(ContextMentionCandidate {
            kind: ContextMentionKind::Rule,
            id: uri,
            label: name,
            description,
            server_name: None,
            last_command: None,
            mime_type: None,
            updated_at: None,
            step_count: None,
            size_bytes: None,
            estimated_tokens: None,
            oversized: false,
            size_warning: None,
        });
    }
    rows
}

fn parse_mcp_tool_candidates(states: &Value) -> Vec<ContextMentionCandidate> {
    let Some(list) = states.get("states").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for state in list {
        let spec = &state["spec"];
        if spec.get("disabled") == Some(&Value::Bool(true)) {
            continue;
        }
        let Some(server) = spec
            .get("serverName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(tools) = state.get("tools").and_then(Value::as_array) else {
            continue;
        };
        for tool in tools {
            let Some(name) = tool
                .get("originalName")
                .or_else(|| tool.get("name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let description = tool
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            rows.push(ContextMentionCandidate {
                kind: ContextMentionKind::McpTool,
                id: format!("{server}/{name}"),
                label: name.to_owned(),
                description,
                server_name: Some(server.to_owned()),
                last_command: None,
                mime_type: None,
                updated_at: None,
                step_count: None,
                size_bytes: None,
                estimated_tokens: None,
                oversized: false,
                size_warning: None,
            });
        }
    }
    rows
}

fn parse_mcp_resource_candidates(listed: &Value) -> Vec<ContextMentionCandidate> {
    let Some(resources) = listed.get("resources").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for res in resources {
        let Some(uri) = res
            .get("uri")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(server) = res
            .get("serverName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let name = res
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(uri);
        rows.push(ContextMentionCandidate {
            kind: ContextMentionKind::McpResource,
            id: uri.to_owned(),
            label: name.to_owned(),
            description: res
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            server_name: Some(server.to_owned()),
            last_command: None,
            mime_type: res
                .get("mimeType")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            updated_at: None,
            step_count: None,
            size_bytes: None,
            estimated_tokens: None,
            oversized: false,
            size_warning: None,
        });
    }
    rows
}

fn parse_mcp_prompt_candidates(listed: &Value) -> Vec<ContextMentionCandidate> {
    let Some(prompts) = listed.get("prompts").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for prompt in prompts {
        let Some(server) = prompt
            .get("serverName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(name) = prompt
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        rows.push(ContextMentionCandidate {
            kind: ContextMentionKind::McpPrompt,
            id: format!("{server}/{name}"),
            label: name.to_owned(),
            description: prompt
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            server_name: Some(server.to_owned()),
            last_command: None,
            mime_type: None,
            updated_at: None,
            step_count: None,
            size_bytes: None,
            estimated_tokens: None,
            oversized: false,
            size_warning: None,
        });
    }
    rows
}

fn matches_query(candidate: &ContextMentionCandidate, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    [
        Some(candidate.label.as_str()),
        Some(candidate.id.as_str()),
        candidate.description.as_deref(),
        candidate.server_name.as_deref(),
        candidate.last_command.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|field| field.to_ascii_lowercase().contains(needle))
}

fn clean_text(raw: &str, max_len: usize, label: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{label} cannot be empty."));
    }
    if trimmed.len() > max_len {
        return Err(format!("{label} exceeds {max_len} bytes."));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(format!("{label} contains control characters."));
    }
    Ok(trimmed.to_owned())
}

fn clean_optional_text(
    raw: Option<&str>,
    max_len: usize,
    label: &str,
) -> Result<Option<String>, String> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > max_len {
        return Err(format!("{label} exceeds {max_len} bytes."));
    }
    if trimmed.contains('\0') {
        return Err(format!("{label} contains binary NUL data."));
    }
    Ok(Some(trimmed.to_owned()))
}

fn clamp_summary_text(raw: &str, max_bytes: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.len() <= max_bytes {
        return trimmed.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    trimmed[..end].to_owned()
}

pub(crate) fn is_local_slash_command(prompt: &str) -> bool {
    let Some(raw) = crate::session::slash_command_name(prompt) else {
        return false;
    };
    raw.eq_ignore_ascii_case("context")
        || raw.eq_ignore_ascii_case("status")
        || raw.eq_ignore_ascii_case("usage")
        || raw.eq_ignore_ascii_case("credits")
        || raw.eq_ignore_ascii_case("skills")
        || raw.eq_ignore_ascii_case("feedback")
}

/// Validate the shape and byte limits of one `@` mention without requiring
/// live Antigravity RPC calls, returning its bounded summary for durable records.
pub(crate) fn validate_and_summarize_mention(
    mention: &ContextMention,
) -> Result<ContextMentionSummary, String> {
    match mention {
        ContextMention::Conversation { id, title } => {
            let id = clean_text(id, 256, "Conversation ID")?;
            let title = clean_optional_text(title.as_deref(), 512, "Conversation title")?;
            Ok(ContextMentionSummary {
                kind: ContextMentionKind::Conversation,
                label: title.unwrap_or_else(|| id.clone()),
                id,
                description: None,
                server_name: None,
                mime_type: None,
                selection_bytes: None,
            })
        }
        ContextMention::Terminal {
            process_id,
            name,
            last_command,
            selection_content,
        } => {
            let process_id = clean_text(process_id, 256, "Terminal process ID")?;
            let name = clean_optional_text(name.as_deref(), 256, "Terminal name")?;
            let last_command =
                clean_optional_text(last_command.as_deref(), 1024, "Terminal last command")?;
            let selection_bytes = if let Some(sel) = selection_content.as_deref() {
                if sel.len() as u64 > TERMINAL_MAX_BYTES {
                    return Err(format!(
                        "Terminal selection exceeds {} KiB ({} bytes).",
                        TERMINAL_MAX_BYTES / 1024,
                        sel.len()
                    ));
                }
                (!sel.is_empty()).then_some(sel.len() as u64)
            } else {
                None
            };
            Ok(ContextMentionSummary {
                kind: ContextMentionKind::Terminal,
                label: name.unwrap_or_else(|| process_id.clone()),
                id: process_id,
                description: last_command,
                server_name: None,
                mime_type: None,
                selection_bytes,
            })
        }
        ContextMention::Rule {
            rule_path,
            rule_name,
            description,
        } => {
            let rule_path = clean_text(rule_path, 4096, "Rule path")?;
            let rule_name = clean_text(rule_name, 256, "Rule name")?;
            let description =
                clean_optional_text(description.as_deref(), 1024, "Rule description")?;
            Ok(ContextMentionSummary {
                kind: ContextMentionKind::Rule,
                id: rule_path,
                label: rule_name,
                description,
                server_name: None,
                mime_type: None,
                selection_bytes: None,
            })
        }
        ContextMention::McpResource {
            uri,
            name,
            server_name,
            description,
            mime_type,
        } => {
            let uri = clean_text(uri, 2048, "MCP resource URI")?;
            let name = clean_text(name, 256, "MCP resource name")?;
            let server_name = clean_text(server_name, 256, "MCP server name")?;
            let description =
                clean_optional_text(description.as_deref(), 1024, "MCP resource description")?;
            let mime_type =
                clean_optional_text(mime_type.as_deref(), 256, "MCP resource media type")?;
            Ok(ContextMentionSummary {
                kind: ContextMentionKind::McpResource,
                id: uri,
                label: name,
                description,
                server_name: Some(server_name),
                mime_type,
                selection_bytes: None,
            })
        }
        ContextMention::McpPrompt {
            server_name,
            name,
            description,
        } => {
            let server_name = clean_text(server_name, 256, "MCP server name")?;
            let name = clean_text(name, 256, "MCP prompt name")?;
            let description =
                clean_optional_text(description.as_deref(), 1024, "MCP prompt description")?;
            Ok(ContextMentionSummary {
                kind: ContextMentionKind::McpPrompt,
                id: format!("{server_name}/{name}"),
                label: name,
                description,
                server_name: Some(server_name),
                mime_type: None,
                selection_bytes: None,
            })
        }
        ContextMention::McpTool {
            server_name,
            tool_name,
            description,
        } => {
            let server_name = clean_text(server_name, 256, "MCP server name")?;
            let tool_name = clean_text(tool_name, 256, "MCP tool name")?;
            let description =
                clean_optional_text(description.as_deref(), 1024, "MCP tool description")?;
            Ok(ContextMentionSummary {
                kind: ContextMentionKind::McpTool,
                id: format!("{server_name}/{tool_name}"),
                label: tool_name,
                description,
                server_name: Some(server_name),
                mime_type: None,
                selection_bytes: None,
            })
        }
    }
}

/// Extract bounded `@` mention summaries from Antigravity's native
/// `userInput.items` array when adopting or copying native history.
pub(super) fn summaries_from_user_input_items(items: &Value) -> Vec<ContextMentionSummary> {
    let Some(items) = items.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in items {
        let Some(item) = entry.get("item").and_then(Value::as_object) else {
            continue;
        };
        if let Some(conv) = item.get("conversation").and_then(Value::as_object) {
            let Some(id) = conv
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let label = conv
                .get("title")
                .and_then(Value::as_str)
                .map(|s| clamp_summary_text(s, 512))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| clamp_summary_text(id, 256));
            out.push(ContextMentionSummary {
                kind: ContextMentionKind::Conversation,
                id: clamp_summary_text(id, 256),
                label,
                description: None,
                server_name: None,
                mime_type: None,
                selection_bytes: None,
            });
        } else if let Some(term) = item.get("terminal").and_then(Value::as_object) {
            let Some(process_id) = term
                .get("processId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let label = term
                .get("name")
                .and_then(Value::as_str)
                .map(|s| clamp_summary_text(s, 256))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| clamp_summary_text(process_id, 256));
            let description = term
                .get("lastCommand")
                .and_then(Value::as_str)
                .map(|s| clamp_summary_text(s, 1024))
                .filter(|s| !s.is_empty());
            let selection_bytes = term
                .get("selectionContent")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|s| s.len() as u64);
            out.push(ContextMentionSummary {
                kind: ContextMentionKind::Terminal,
                id: clamp_summary_text(process_id, 256),
                label,
                description,
                server_name: None,
                mime_type: None,
                selection_bytes,
            });
        } else if let Some(rule) = item.get("rule").and_then(Value::as_object) {
            let Some(rule_path) = rule
                .get("rulePath")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let label = rule
                .get("ruleName")
                .and_then(Value::as_str)
                .map(|s| clamp_summary_text(s, 256))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| clamp_summary_text(rule_path, 256));
            let description = rule
                .get("description")
                .and_then(Value::as_str)
                .map(|s| clamp_summary_text(s, 1024))
                .filter(|s| !s.is_empty());
            out.push(ContextMentionSummary {
                kind: ContextMentionKind::Rule,
                id: clamp_summary_text(rule_path, 4096),
                label,
                description,
                server_name: None,
                mime_type: None,
                selection_bytes: None,
            });
        } else if let Some(res) = item.get("mcpResource").and_then(Value::as_object) {
            let Some(uri) = res
                .get("uri")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let label = res
                .get("name")
                .and_then(Value::as_str)
                .map(|s| clamp_summary_text(s, 256))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| clamp_summary_text(uri, 256));
            let server_name = res
                .get("serverName")
                .and_then(Value::as_str)
                .map(|s| clamp_summary_text(s, 256))
                .filter(|s| !s.is_empty());
            let description = res
                .get("description")
                .and_then(Value::as_str)
                .map(|s| clamp_summary_text(s, 1024))
                .filter(|s| !s.is_empty());
            let mime_type = res
                .get("mimeType")
                .and_then(Value::as_str)
                .map(|s| clamp_summary_text(s, 256))
                .filter(|s| !s.is_empty());
            out.push(ContextMentionSummary {
                kind: ContextMentionKind::McpResource,
                id: clamp_summary_text(uri, 2048),
                label,
                description,
                server_name,
                mime_type,
                selection_bytes: None,
            });
        } else if let Some(prompt) = item.get("mcpPrompt").and_then(Value::as_object) {
            let Some(name) = prompt
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let server_name = prompt
                .get("serverName")
                .and_then(Value::as_str)
                .map(|s| clamp_summary_text(s, 256))
                .filter(|s| !s.is_empty());
            let id = match server_name.as_deref() {
                Some(server) => format!("{server}/{}", clamp_summary_text(name, 256)),
                None => clamp_summary_text(name, 256),
            };
            let description = prompt
                .get("description")
                .and_then(Value::as_str)
                .map(|s| clamp_summary_text(s, 1024))
                .filter(|s| !s.is_empty());
            out.push(ContextMentionSummary {
                kind: ContextMentionKind::McpPrompt,
                id,
                label: clamp_summary_text(name, 256),
                description,
                server_name,
                mime_type: None,
                selection_bytes: None,
            });
        }
    }
    out
}

impl ServerSession {
    pub(crate) async fn list_mentions(
        &self,
        params: ListContextMentionsParams,
    ) -> Result<ListContextMentionsResponse, String> {
        let client = shared().client().await?;
        let wanted: HashSet<ContextMentionKind> = if params.kinds.is_empty() {
            [
                ContextMentionKind::Conversation,
                ContextMentionKind::Terminal,
                ContextMentionKind::Rule,
                ContextMentionKind::McpTool,
                ContextMentionKind::McpResource,
                ContextMentionKind::McpPrompt,
            ]
            .into_iter()
            .collect()
        } else {
            params.kinds.into_iter().collect()
        };

        let directories = self.directories.lock().await.clone();
        let workspace_uris = policy::workspace_uris(&self.workspace, &directories)?;
        let empty = json!({});
        let rules_body = json!({ "workspaceUris": workspace_uris });

        let (conv_res, term_res, rule_res, mcp_states_res, mcp_res_res, mcp_prompts_res) = tokio::join!(
            async {
                if wanted.contains(&ContextMentionKind::Conversation) {
                    client.call("GetAllCascadeTrajectories", &empty).await.ok()
                } else {
                    None
                }
            },
            async {
                if wanted.contains(&ContextMentionKind::Terminal) {
                    client.call("ListTerminals", &empty).await.ok()
                } else {
                    None
                }
            },
            async {
                if wanted.contains(&ContextMentionKind::Rule) {
                    client.call("GetAllRules", &rules_body).await.ok()
                } else {
                    None
                }
            },
            async {
                if wanted.contains(&ContextMentionKind::McpTool) {
                    client.call("GetMcpServerStates", &empty).await.ok()
                } else {
                    None
                }
            },
            async {
                if wanted.contains(&ContextMentionKind::McpResource) {
                    client.call("ListMcpResources", &empty).await.ok()
                } else {
                    None
                }
            },
            async {
                if wanted.contains(&ContextMentionKind::McpPrompt) {
                    client.call("ListMcpPrompts", &empty).await.ok()
                } else {
                    None
                }
            },
        );

        let runtime = shared();
        let mut candidates = Vec::new();
        if let Some(conv) = conv_res {
            candidates.extend(parse_conversation_candidates(
                &conv,
                &self.native_id,
                |id| runtime.conversation_folder(id),
            ));
        }
        if let Some(terms) = term_res {
            candidates.extend(parse_terminal_candidates(&terms));
        }
        if let Some(rules) = rule_res {
            candidates.extend(parse_rule_candidates(&rules));
        }
        if let Some(states) = mcp_states_res {
            candidates.extend(parse_mcp_tool_candidates(&states));
        }
        if let Some(resources) = mcp_res_res {
            candidates.extend(parse_mcp_resource_candidates(&resources));
        }
        if let Some(prompts) = mcp_prompts_res {
            candidates.extend(parse_mcp_prompt_candidates(&prompts));
        }

        let needle = params
            .query
            .as_deref()
            .map(str::trim)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let limit = params.limit.unwrap_or(50).clamp(1, 200) as usize;
        candidates.retain(|c| matches_query(c, &needle));
        candidates.truncate(limit);

        Ok(ListContextMentionsResponse {
            candidates,
            conversation_warn_bytes: CONVERSATION_WARN_BYTES,
            conversation_max_bytes: CONVERSATION_MAX_BYTES,
            terminal_max_bytes: TERMINAL_MAX_BYTES,
        })
    }

    pub(crate) async fn validate_mentions(
        &self,
        mentions: &[ContextMention],
    ) -> Result<(), String> {
        if mentions.is_empty() {
            return Ok(());
        }
        let client = shared().client().await?;
        self.resolve_mentions(&client, mentions).await.map(|_| ())
    }

    pub(super) async fn resolve_mentions(
        &self,
        client: &super::super::connect::Client,
        mentions: &[ContextMention],
    ) -> Result<ResolvedMentions, String> {
        if mentions.is_empty() {
            return Ok(ResolvedMentions {
                items: Vec::new(),
                summaries: Vec::new(),
            });
        }
        if mentions.len() > MAX_MENTIONS_PER_TURN {
            return Err(format!(
                "At most {MAX_MENTIONS_PER_TURN} @ context mentions may be attached to one message."
            ));
        }
        let need_conversations = mentions
            .iter()
            .any(|m| matches!(m, ContextMention::Conversation { .. }));
        let need_rules = mentions
            .iter()
            .any(|m| matches!(m, ContextMention::Rule { .. }));

        let trajectories = if need_conversations {
            Some(client.call("GetAllCascadeTrajectories", &json!({})).await?)
        } else {
            None
        };
        let allowed_rules: HashSet<String> = if need_rules {
            let directories = self.directories.lock().await.clone();
            let workspace_uris = policy::workspace_uris(&self.workspace, &directories)?;
            let listed = client
                .call("GetAllRules", &json!({ "workspaceUris": workspace_uris }))
                .await?;
            parse_rule_candidates(&listed)
                .into_iter()
                .map(|r| r.id)
                .collect()
        } else {
            HashSet::new()
        };

        let runtime = shared();
        let mut items = Vec::with_capacity(mentions.len());
        let mut summaries = Vec::with_capacity(mentions.len());
        for mention in mentions {
            let mut summary = validate_and_summarize_mention(mention)?;
            match mention {
                ContextMention::Conversation { title, .. } => {
                    if summary.id == self.native_id.as_ref() {
                        return Err("Cannot @ mention the current conversation itself.".into());
                    }
                    let traj_summary = trajectories
                        .as_ref()
                        .and_then(|t| t.pointer(&format!("/trajectorySummaries/{}", summary.id)))
                        .ok_or_else(|| {
                            format!(
                                "Referenced conversation `{}` was not found in Antigravity.",
                                summary.id
                            )
                        })?;
                    let bytes = transcript_bytes(&runtime.conversation_folder(&summary.id));
                    if let Some(bytes) = bytes
                        && bytes > CONVERSATION_MAX_BYTES
                    {
                        let kib = bytes.div_ceil(1024);
                        let tokens = estimate_tokens(bytes);
                        let max_kib = CONVERSATION_MAX_BYTES / 1024;
                        let max_tokens = estimate_tokens(CONVERSATION_MAX_BYTES);
                        let label = title
                            .as_deref()
                            .or_else(|| traj_summary.get("summary").and_then(Value::as_str))
                            .unwrap_or(&summary.id);
                        return Err(format!(
                            "Past conversation \"{label}\" is too large to attach ({kib} KiB, ~{tokens} tokens; limit is {max_kib} KiB / ~{max_tokens} tokens). Compact it or quote a specific artifact instead."
                        ));
                    }
                    let user_title =
                        clean_optional_text(title.as_deref(), 512, "Conversation title")?;
                    let resolved_title = user_title
                        .or_else(|| {
                            traj_summary
                                .get("summary")
                                .and_then(Value::as_str)
                                .map(|s| clamp_summary_text(s, 512))
                                .filter(|s| !s.is_empty())
                        })
                        .unwrap_or_else(|| "Past conversation".to_owned());
                    summary.label = resolved_title;
                    items.push(json!({
                        "item": {
                            "conversation": {
                                "id": summary.id,
                                "title": summary.label,
                                "source": "hub"
                            }
                        }
                    }));
                }
                ContextMention::Terminal {
                    name,
                    selection_content,
                    ..
                } => {
                    let mut term = Map::new();
                    term.insert("processId".to_owned(), Value::String(summary.id.clone()));
                    if let Some(name) = name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        term.insert("name".to_owned(), Value::String(name.to_owned()));
                    }
                    if let Some(cmd) = &summary.description {
                        term.insert("lastCommand".to_owned(), Value::String(cmd.clone()));
                    }
                    if let Some(sel) = selection_content.as_deref().filter(|s| !s.is_empty()) {
                        term.insert("selectionContent".to_owned(), Value::String(sel.to_owned()));
                    }
                    items.push(json!({ "item": { "terminal": Value::Object(term) } }));
                }
                ContextMention::Rule { .. } => {
                    if !allowed_rules.contains(&summary.id) {
                        return Err(format!(
                            "Referenced rule `{}` is not an active rule for this workspace.",
                            summary.id
                        ));
                    }
                    let mut rule = Map::new();
                    rule.insert("rulePath".to_owned(), Value::String(summary.id.clone()));
                    rule.insert("ruleName".to_owned(), Value::String(summary.label.clone()));
                    if let Some(desc) = &summary.description {
                        rule.insert("description".to_owned(), Value::String(desc.clone()));
                    }
                    items.push(json!({ "item": { "rule": Value::Object(rule) } }));
                }
                ContextMention::McpResource { .. } => {
                    let mut res = Map::new();
                    res.insert("uri".to_owned(), Value::String(summary.id.clone()));
                    res.insert("name".to_owned(), Value::String(summary.label.clone()));
                    res.insert(
                        "serverName".to_owned(),
                        Value::String(summary.server_name.clone().unwrap_or_default()),
                    );
                    if let Some(desc) = &summary.description {
                        res.insert("description".to_owned(), Value::String(desc.clone()));
                    }
                    if let Some(mime) = &summary.mime_type {
                        res.insert("mimeType".to_owned(), Value::String(mime.clone()));
                    }
                    items.push(json!({ "item": { "mcpResource": Value::Object(res) } }));
                }
                ContextMention::McpPrompt { .. } => {
                    let mut prompt = Map::new();
                    prompt.insert(
                        "serverName".to_owned(),
                        Value::String(summary.server_name.clone().unwrap_or_default()),
                    );
                    prompt.insert("name".to_owned(), Value::String(summary.label.clone()));
                    if let Some(desc) = &summary.description {
                        prompt.insert("description".to_owned(), Value::String(desc.clone()));
                    }
                    items.push(json!({ "item": { "mcpPrompt": Value::Object(prompt) } }));
                }
                ContextMention::McpTool { .. } => {
                    let server_name = summary.server_name.as_deref().unwrap_or_default();
                    let tool_name = summary.label.as_str();
                    let text = match &summary.description {
                        Some(desc) => {
                            format!("[Referenced MCP tool: {server_name}/{tool_name} — {desc}]")
                        }
                        None => format!("[Referenced MCP tool: {server_name}/{tool_name}]"),
                    };
                    items.push(json!({ "text": text }));
                }
            }
            summaries.push(summary);
        }
        Ok(ResolvedMentions { items, summaries })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_size_flags_warnings_and_oversized_limits() {
        let (b1, t1, over1, w1) = conversation_size_assessment(Some(1024));
        assert_eq!((b1, t1, over1, w1), (Some(1024), Some(256), false, None));

        let (_, _, over2, w2) = conversation_size_assessment(Some(200 * 1024));
        assert!(!over2);
        assert!(w2.unwrap().contains("Large conversation"));

        let (_, _, over3, w3) = conversation_size_assessment(Some(600 * 1024));
        assert!(over3);
        assert!(w3.unwrap().contains("Too large to attach"));
    }

    #[test]
    fn parses_conversations_terminals_rules_and_mcp_candidates() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("past-1/.system_generated/logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(logs.join("transcript.jsonl"), "a".repeat(2048)).unwrap();

        let convs = parse_conversation_candidates(
            &json!({
                "trajectorySummaries": {
                    "self-id": {"summary": "Current", "stepCount": 1},
                    "past-1": {"summary": "Auth refactor", "stepCount": 12, "lastModifiedTime": "2026-11-22T10:00:00Z"},
                    "side-1": {"summary": "Side", "trajectoryType": "CORTEX_TRAJECTORY_TYPE_SIDE_QUESTION"}
                }
            }),
            "self-id",
            |id| dir.path().join(id),
        );
        assert_eq!(convs.len(), 1);
        assert_eq!(convs[0].id, "past-1");
        assert_eq!(convs[0].size_bytes, Some(2048));
        assert_eq!(convs[0].estimated_tokens, Some(512));
        assert!(!convs[0].oversized);

        let terms = parse_terminal_candidates(&json!({
            "terminals": [{"processId": "p1", "name": "bash", "lastCommand": "cargo test"}]
        }));
        assert_eq!(terms.len(), 1);
        assert_eq!(terms[0].last_command.as_deref(), Some("cargo test"));

        let rules = parse_rule_candidates(&json!({
            "memories": [{
                "memoryId": "/w/.agent/rules/style.md",
                "scope": {"projectScope": {
                    "filePath": "style.md",
                    "absoluteFilePath": "file:///w/.agent/rules/style.md",
                    "description": "Code style"
                }}
            }]
        }));
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].id, "file:///w/.agent/rules/style.md");

        let tools = parse_mcp_tool_candidates(&json!({
            "states": [
                {"spec": {"serverName": "github"}, "tools": [{"originalName": "list_prs", "description": "List PRs"}]},
                {"spec": {"serverName": "off", "disabled": true}, "tools": [{"name": "hidden"}]}
            ]
        }));
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].id, "github/list_prs");

        let resources = parse_mcp_resource_candidates(&json!({
            "resources": [{"uri": "mcp://docs/spec", "name": "spec", "serverName": "docs", "mimeType": "text/markdown"}]
        }));
        assert_eq!(resources.len(), 1);
        assert_eq!(resources[0].mime_type.as_deref(), Some("text/markdown"));

        let prompts = parse_mcp_prompt_candidates(&json!({
            "prompts": [{"serverName": "docs", "name": "summarize", "description": "Summarize doc"}]
        }));
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].id, "docs/summarize");
    }

    #[test]
    fn validates_and_summarizes_all_mention_kinds_without_leaking_terminal_body() {
        let term = ContextMention::Terminal {
            process_id: "term-1".into(),
            name: Some("bash".into()),
            last_command: Some("cargo test".into()),
            selection_content: Some("SECRET_TERM_LINE".into()),
        };
        let summary = validate_and_summarize_mention(&term).unwrap();
        assert_eq!(summary.kind, ContextMentionKind::Terminal);
        assert_eq!(summary.id, "term-1");
        assert_eq!(summary.label, "bash");
        assert_eq!(summary.description.as_deref(), Some("cargo test"));
        assert_eq!(
            summary.selection_bytes,
            Some("SECRET_TERM_LINE".len() as u64)
        );
        assert!(
            !serde_json::to_string(&summary)
                .unwrap()
                .contains("SECRET_TERM_LINE")
        );

        let oversized = ContextMention::Terminal {
            process_id: "term-1".into(),
            name: None,
            last_command: None,
            selection_content: Some("x".repeat(TERMINAL_MAX_BYTES as usize + 1)),
        };
        assert!(validate_and_summarize_mention(&oversized).is_err());

        let from_items = summaries_from_user_input_items(&json!([
            {"item": {"conversation": {"id": "c-1", "title": "Auth refactor"}}},
            {"item": {"terminal": {"processId": "p-1", "name": "zsh", "lastCommand": "ls", "selectionContent": "abc"}}},
            {"item": {"rule": {"rulePath": "file:///w/.agent/rules/r.md", "ruleName": "r.md"}}},
            {"item": {"mcpResource": {"uri": "mcp://s/r", "name": "res", "serverName": "srv", "mimeType": "text/plain"}}},
            {"item": {"mcpPrompt": {"serverName": "srv", "name": "p"}}},
            {"text": "hello"}
        ]));
        assert_eq!(from_items.len(), 5);
        assert_eq!(from_items[0].label, "Auth refactor");
        assert_eq!(from_items[1].selection_bytes, Some(3));
        assert_eq!(from_items[2].id, "file:///w/.agent/rules/r.md");
        assert_eq!(from_items[3].mime_type.as_deref(), Some("text/plain"));
        assert_eq!(from_items[4].id, "srv/p");
    }
}
