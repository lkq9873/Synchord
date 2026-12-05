//! Read-only Muse Session Protocol (MSP) adapter helpers for reading
//! session catalog and history.
//!
//! Provides read-only access to:
//! - `session/list`: catalog listing with pagination and optional filters
//! - `session/read`: point-in-time session read with explicit history inclusion
//! - `view/page`: cursor-paged reading of the session view
//!
//! Never mutates sessions, never modifies approval or store state, and bounds
//! all RPC calls with timeouts.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use synchord_protocol::{RpcClient, RpcTransportError};
use tokio::time::timeout;

pub const SESSION_LIST_METHOD: &str = "session/list";
pub const SESSION_READ_METHOD: &str = "session/read";
pub const VIEW_PAGE_METHOD: &str = "view/page";

/// A read of a long record takes Muse a while: 16 s for one of 100 MB on
/// 1.4.6, past the 15 s this waited.
pub const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(90);
pub const MAX_SESSION_LIST_LIMIT: u32 = 200;
pub const MIN_VIEW_PAGE_LIMIT: u32 = 1;
pub const MAX_VIEW_PAGE_LIMIT: u32 = 1000;

/// Errors arising during read-only Muse history operations.
#[derive(Debug, thiserror::Error)]
pub enum MuseHistoryError {
    #[error("MSP request to {method} timed out after {timeout:?}")]
    Timeout {
        method: &'static str,
        timeout: Duration,
    },
    #[error("MSP method {method} not found: {message}")]
    MethodNotFound {
        method: &'static str,
        message: String,
    },
    #[error("MSP vendor error on {method} (code {code}): {message}")]
    Vendor {
        method: &'static str,
        code: i32,
        message: String,
    },
    #[error("MSP transport error on {method}: {source}")]
    Transport {
        method: &'static str,
        #[source]
        source: RpcTransportError,
    },
    #[error("Malformed MSP response on {method}: {message}")]
    MalformedResponse {
        method: &'static str,
        message: String,
    },
    #[error("Session identity mismatch on {method}: expected {expected}, got {actual}")]
    SessionIdMismatch {
        method: &'static str,
        expected: String,
        actual: String,
    },
    #[error("Invalid parameter for {method}: {message}")]
    InvalidParameter {
        method: &'static str,
        message: String,
    },
}

/// Helper deserializer enforcing that a field must be present in the JSON
/// (i.e. not omitted), but allows `null` as `None`.
fn deserialize_required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// Parameters for `session/list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MuseSessionListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_after: Option<String>,
    #[serde(skip)]
    pub timeout: Option<Duration>,
}

impl MuseSessionListParams {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_cursor(mut self, cursor: impl Into<String>) -> Self {
        self.cursor = Some(cursor.into());
        self
    }

    pub fn with_workspace_root(mut self, root: impl Into<String>) -> Self {
        self.workspace_root = Some(root.into());
        self
    }

    pub fn with_limit(mut self, limit: u32) -> Self {
        self.limit = Some(limit);
        self
    }

    pub fn with_updated_after(mut self, after: impl Into<String>) -> Self {
        self.updated_after = Some(after.into());
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }
}

/// A stored session item in the catalog returned by `session/list` or `session/read`.
/// Matches `$defs.Session` in the MSP schema.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MuseSessionMetadata {
    pub session_id: String,
    pub status: String,
    pub turn_count: u64,
    pub created_at: String,
    pub updated_at: String,
    pub path: String,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub active_turn_id: Option<String>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub forked_from: Option<Value>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub model_id: Option<String>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub provider_id: Option<String>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub workspace_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_user_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_mode: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention: Option<Vec<Value>>,
}

/// Result of `session/list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MuseSessionListResult {
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub next_cursor: Option<String>,
    pub sessions: Vec<MuseSessionMetadata>,
}

impl MuseSessionListResult {
    /// Returns true if pagination has more pages. A `null` next cursor ends pagination.
    pub fn has_more(&self) -> bool {
        self.next_cursor.is_some()
    }
}

/// Parameters for `session/read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MuseSessionReadParams {
    pub session_id: String,
    pub exclude_items: bool,
    #[serde(skip)]
    pub timeout: Option<Duration>,
}

impl MuseSessionReadParams {
    pub fn new(session_id: impl Into<String>, exclude_items: bool) -> Self {
        Self {
            session_id: session_id.into(),
            exclude_items,
            timeout: None,
        }
    }

    /// Explicitly request history items (`excludeItems: false`).
    pub fn with_history(session_id: impl Into<String>) -> Self {
        Self::new(session_id, false)
    }

    /// Explicitly request metadata only (`excludeItems: true`).
    pub fn metadata_only(session_id: impl Into<String>) -> Self {
        Self::new(session_id, true)
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }
}

/// The history envelope returned in `session/read`.
/// Matches `$defs.SessionHistory`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MuseSessionHistory {
    pub mode: String,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub items: Option<Vec<Value>>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub snapshot: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub none_reason: Option<String>,
}

/// Result of `session/read`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MuseSessionReadResult {
    pub session: MuseSessionMetadata,
    pub history: MuseSessionHistory,
    pub pending_requests: Vec<Value>,
    pub view_cursor: String,
}

/// Paging direction for `view/page`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ViewPageDirection {
    Forward,
    Backward,
}

/// Parameters for `view/page`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MuseViewPageParams {
    pub session_id: String,
    pub limit: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<ViewPageDirection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    #[serde(skip)]
    pub timeout: Option<Duration>,
}

impl MuseViewPageParams {
    pub fn new(session_id: impl Into<String>, limit: u32) -> Self {
        Self {
            session_id: session_id.into(),
            limit,
            cursor: None,
            direction: None,
            anchor: None,
            timeout: None,
        }
    }

    pub fn with_cursor(mut self, cursor: impl Into<String>) -> Self {
        self.cursor = Some(cursor.into());
        self
    }

    pub fn with_direction(mut self, direction: ViewPageDirection) -> Self {
        self.direction = Some(direction);
        self
    }

    pub fn with_anchor(mut self, anchor: impl Into<String>) -> Self {
        self.anchor = Some(anchor.into());
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }
}

/// Position of a record in a stream, matching `$defs.RecordPosition`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MuseRecordPosition {
    pub id: String,
    pub sequence: u64,
}

/// Stream reference, matching `$defs.StreamRef`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MuseStreamRef {
    pub id: String,
    pub kind: String,
}

/// Inclusive raw-record range, matching `$defs.SourceRange`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MuseSourceRange {
    pub first: MuseRecordPosition,
    pub last: MuseRecordPosition,
    pub stream: MuseStreamRef,
}

/// Unframed view notification parameters, matching `$defs.UnframedViewNotificationParams`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MuseViewNotificationParams {
    pub session_id: String,
    pub view_cursor: String,
    pub source_range: MuseSourceRange,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

/// One unframed view notification event, matching `$defs.UnframedViewNotification`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MuseUnframedViewNotification {
    pub method: String,
    pub params: MuseViewNotificationParams,
}

/// Resolution echo for anchor paging, matching `$defs.ViewPageResolvedAnchor`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MuseViewPageResolvedAnchor {
    pub boundary_cursor: String,
}

/// Result of `view/page`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MuseViewPageResult {
    pub events: Vec<MuseUnframedViewNotification>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    pub next_cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_anchor: Option<MuseViewPageResolvedAnchor>,
}

impl MuseViewPageResult {
    /// Returns true if pagination has more pages. A `null` next cursor ends pagination.
    pub fn has_more(&self) -> bool {
        self.next_cursor.is_some()
    }
}

/// Internal helper for calling an MSP RPC method with timeout and error classification.
async fn call_msp<T: serde::de::DeserializeOwned>(
    rpc: &RpcClient,
    method: &'static str,
    params: Value,
    timeout_duration: Duration,
) -> Result<T, MuseHistoryError> {
    let call_fut = rpc.call(method, params);
    let raw_result = match timeout(timeout_duration, call_fut).await {
        Ok(res) => res.map_err(|err| match err {
            RpcTransportError::Remote { code, message, .. } => {
                if code == -32601 {
                    MuseHistoryError::MethodNotFound { method, message }
                } else {
                    MuseHistoryError::Vendor {
                        method,
                        code,
                        message,
                    }
                }
            }
            other => MuseHistoryError::Transport {
                method,
                source: other,
            },
        })?,
        Err(_) => {
            return Err(MuseHistoryError::Timeout {
                method,
                timeout: timeout_duration,
            });
        }
    };

    serde_json::from_value::<T>(raw_result).map_err(|err| MuseHistoryError::MalformedResponse {
        method,
        message: err.to_string(),
    })
}

/// Requests one page of stored sessions via `session/list`.
pub async fn list_sessions(
    rpc: &RpcClient,
    params: &MuseSessionListParams,
) -> Result<MuseSessionListResult, MuseHistoryError> {
    if let Some(limit) = params.limit {
        if limit == 0 {
            return Err(MuseHistoryError::InvalidParameter {
                method: SESSION_LIST_METHOD,
                message: "limit must be greater than 0".to_string(),
            });
        }
        if limit > MAX_SESSION_LIST_LIMIT {
            return Err(MuseHistoryError::InvalidParameter {
                method: SESSION_LIST_METHOD,
                message: format!("limit {limit} exceeds maximum allowed {MAX_SESSION_LIST_LIMIT}"),
            });
        }
    }

    let payload =
        serde_json::to_value(params).map_err(|err| MuseHistoryError::InvalidParameter {
            method: SESSION_LIST_METHOD,
            message: err.to_string(),
        })?;

    let timeout_duration = params.timeout.unwrap_or(DEFAULT_READ_TIMEOUT);
    call_msp(rpc, SESSION_LIST_METHOD, payload, timeout_duration).await
}

/// Reads one stored session without attaching via `session/read`.
/// Explicitly sends `excludeItems` to avoid accidental metadata-only responses.
pub async fn read_session(
    rpc: &RpcClient,
    params: &MuseSessionReadParams,
) -> Result<MuseSessionReadResult, MuseHistoryError> {
    if params.session_id.trim().is_empty() {
        return Err(MuseHistoryError::InvalidParameter {
            method: SESSION_READ_METHOD,
            message: "sessionId cannot be empty".to_string(),
        });
    }

    let payload = serde_json::json!({
        "sessionId": params.session_id,
        "excludeItems": params.exclude_items,
    });

    let timeout_duration = params.timeout.unwrap_or(DEFAULT_READ_TIMEOUT);
    let result: MuseSessionReadResult =
        call_msp(rpc, SESSION_READ_METHOD, payload, timeout_duration).await?;

    if result.session.session_id != params.session_id {
        return Err(MuseHistoryError::SessionIdMismatch {
            method: SESSION_READ_METHOD,
            expected: params.session_id.clone(),
            actual: result.session.session_id,
        });
    }

    Ok(result)
}

/// Reads cursor-paged view events for a session via `view/page`.
pub async fn read_view_page(
    rpc: &RpcClient,
    params: &MuseViewPageParams,
) -> Result<MuseViewPageResult, MuseHistoryError> {
    if params.session_id.trim().is_empty() {
        return Err(MuseHistoryError::InvalidParameter {
            method: VIEW_PAGE_METHOD,
            message: "sessionId cannot be empty".to_string(),
        });
    }
    if params.limit < MIN_VIEW_PAGE_LIMIT || params.limit > MAX_VIEW_PAGE_LIMIT {
        return Err(MuseHistoryError::InvalidParameter {
            method: VIEW_PAGE_METHOD,
            message: format!(
                "limit {} is out of range ({}..={})",
                params.limit, MIN_VIEW_PAGE_LIMIT, MAX_VIEW_PAGE_LIMIT
            ),
        });
    }
    if params.cursor.is_some() && params.anchor.is_some() {
        return Err(MuseHistoryError::InvalidParameter {
            method: VIEW_PAGE_METHOD,
            message: "cursor and anchor are mutually exclusive".to_string(),
        });
    }

    let mut map = serde_json::Map::new();
    map.insert(
        "sessionId".to_string(),
        serde_json::json!(params.session_id),
    );
    map.insert("limit".to_string(), serde_json::json!(params.limit));
    if let Some(ref cursor) = params.cursor {
        map.insert("cursor".to_string(), serde_json::json!(cursor));
    }
    if let Some(direction) = params.direction {
        map.insert("direction".to_string(), serde_json::json!(direction));
    }
    if let Some(ref anchor) = params.anchor {
        map.insert("anchor".to_string(), serde_json::json!(anchor));
    }
    let payload = Value::Object(map);

    let timeout_duration = params.timeout.unwrap_or(DEFAULT_READ_TIMEOUT);
    let result: MuseViewPageResult =
        call_msp(rpc, VIEW_PAGE_METHOD, payload, timeout_duration).await?;

    // Validate identity: all returned events must belong to the requested session.
    for event in &result.events {
        if event.params.session_id != params.session_id {
            return Err(MuseHistoryError::SessionIdMismatch {
                method: VIEW_PAGE_METHOD,
                expected: params.session_id.clone(),
                actual: event.params.session_id.clone(),
            });
        }
    }

    Ok(result)
}

/// Alias for `read_view_page`.
pub async fn view_page(
    rpc: &RpcClient,
    params: &MuseViewPageParams,
) -> Result<MuseViewPageResult, MuseHistoryError> {
    read_view_page(rpc, params).await
}
