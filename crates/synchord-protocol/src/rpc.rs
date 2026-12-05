use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use ts_rs::TS;

pub const JSON_RPC_VERSION: &str = "2.0";
pub const METHOD_NOT_FOUND: i32 = -32601;
pub const INVALID_REQUEST: i32 = -32600;
pub const INTERNAL_ERROR: i32 = -32603;

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize, TS)]
#[serde(untagged)]
pub enum RpcId {
    Number(i32),
    String(String),
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(untagged)]
pub enum RpcMessage {
    Request(RpcRequest),
    Notification(RpcNotification),
    Success(RpcSuccess),
    Error(RpcErrorResponse),
}

impl RpcMessage {
    pub fn service_scope(&self) -> Option<&crate::ServiceScope> {
        match self {
            Self::Request(v) => v.service_scope.as_ref(),
            Self::Notification(v) => v.service_scope.as_ref(),
            Self::Success(v) => v.service_scope.as_ref(),
            Self::Error(v) => v.service_scope.as_ref(),
        }
    }

    pub fn set_service_scope(&mut self, scope: crate::ServiceScope) {
        match self {
            Self::Request(v) => v.service_scope = Some(scope),
            Self::Notification(v) => v.service_scope = Some(scope),
            Self::Success(v) => v.service_scope = Some(scope),
            Self::Error(v) => v.service_scope = Some(scope),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
pub struct RpcRequest {
    pub jsonrpc: String,
    #[serde(
        default,
        rename = "serviceScope",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, rename = "serviceScope")]
    pub service_scope: Option<crate::ServiceScope>,
    pub id: RpcId,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl RpcRequest {
    #[must_use]
    pub fn new(id: RpcId, method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: JSON_RPC_VERSION.to_owned(),
            service_scope: None,
            id,
            method: method.into(),
            params,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
pub struct RpcNotification {
    pub jsonrpc: String,
    #[serde(
        default,
        rename = "serviceScope",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, rename = "serviceScope")]
    pub service_scope: Option<crate::ServiceScope>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl RpcNotification {
    #[must_use]
    pub fn new(method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: JSON_RPC_VERSION.to_owned(),
            service_scope: None,
            method: method.into(),
            params,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
pub struct RpcSuccess {
    pub jsonrpc: String,
    #[serde(
        default,
        rename = "serviceScope",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, rename = "serviceScope")]
    pub service_scope: Option<crate::ServiceScope>,
    pub id: RpcId,
    pub result: Value,
}

impl RpcSuccess {
    #[must_use]
    pub fn new(id: RpcId, result: Value) -> Self {
        Self {
            jsonrpc: JSON_RPC_VERSION.to_owned(),
            service_scope: None,
            id,
            result,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub data: Option<Value>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
pub struct RpcErrorResponse {
    pub jsonrpc: String,
    #[serde(
        default,
        rename = "serviceScope",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, rename = "serviceScope")]
    pub service_scope: Option<crate::ServiceScope>,
    pub id: RpcId,
    pub error: RpcError,
}

impl RpcErrorResponse {
    #[must_use]
    pub fn new(id: RpcId, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: JSON_RPC_VERSION.to_owned(),
            service_scope: None,
            id,
            error: RpcError {
                code,
                message: message.into(),
                data: None,
            },
        }
    }
}

pub fn decode_message(line: &str) -> Result<RpcMessage, RpcDecodeError> {
    let message: RpcMessage = serde_json::from_str(line)?;
    let version = match &message {
        RpcMessage::Request(value) => &value.jsonrpc,
        RpcMessage::Notification(value) => &value.jsonrpc,
        RpcMessage::Success(value) => &value.jsonrpc,
        RpcMessage::Error(value) => &value.jsonrpc,
    };
    if version != JSON_RPC_VERSION {
        return Err(RpcDecodeError::UnsupportedVersion(version.clone()));
    }
    Ok(message)
}

/// Decodes peers that otherwise speak Synchord's JSON-RPC shape but omit the
/// `jsonrpc` member. A present version is still validated. Keep public
/// Synchord transports on [`decode_message`]; this exists for observed native
/// Agent adapters only.
pub fn decode_message_allow_missing_version(line: &str) -> Result<RpcMessage, RpcDecodeError> {
    let mut value: Value = serde_json::from_str(line)?;
    if let Some(object) = value.as_object_mut() {
        object
            .entry("jsonrpc")
            .or_insert_with(|| Value::String(JSON_RPC_VERSION.to_owned()));
    }
    decode_message(&serde_json::to_string(&value)?)
}

pub fn encode_message(message: &RpcMessage) -> Result<String, serde_json::Error> {
    serde_json::to_string(message)
}

#[derive(Debug, Error)]
pub enum RpcDecodeError {
    #[error("invalid JSON-RPC JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported JSON-RPC version: {0}")]
    UnsupportedVersion(String),
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn unknown_fields_do_not_break_requests() {
        let line = r#"{"jsonrpc":"2.0","id":1,"method":"future/method","params":{"x":1},"futureField":true}"#;
        let message = decode_message(line).unwrap();
        assert!(matches!(message, RpcMessage::Request(_)));
    }

    #[test]
    fn request_round_trips() {
        let request = RpcMessage::Request(RpcRequest::new(
            RpcId::Number(4),
            "session.snapshot",
            json!({"sessionId": "opaque"}),
        ));
        let encoded = encode_message(&request).unwrap();
        assert_eq!(decode_message(&encoded).unwrap(), request);
    }

    #[test]
    fn rejects_non_json_rpc_two_messages() {
        let line = r#"{"jsonrpc":"1.0","method":"test","params":{}}"#;
        assert!(matches!(
            decode_message(line),
            Err(RpcDecodeError::UnsupportedVersion(_))
        ));
    }

    #[test]
    fn compatibility_decoder_accepts_an_omitted_version_only() {
        let line = r#"{"id":1,"result":{"ok":true}}"#;
        assert!(matches!(
            decode_message_allow_missing_version(line).unwrap(),
            RpcMessage::Success(_)
        ));
        assert!(matches!(
            decode_message_allow_missing_version(r#"{"jsonrpc":"1.0","id":1,"result":{}}"#),
            Err(RpcDecodeError::UnsupportedVersion(_))
        ));
    }
}
