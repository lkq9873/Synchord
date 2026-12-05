//! A durable service namespace and an ephemeral connection incarnation.
//! Resource IDs remain local to their service; paths are never routing keys.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ServiceId, ServiceInstanceId};

pub const SERVICE_SCOPE_MISMATCH: i32 = -32090;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ServiceEnvironmentKind {
    Windows,
    Wsl,
    Linux,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServiceEnvironment {
    pub kind: ServiceEnvironmentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub distribution: Option<String>,
}

/// Must accompany every frame after requireServiceScope is negotiated. An old
/// instance's approvals, terminal actions and queued phone actions expire even
/// when the service's durable namespace and local resource IDs are unchanged.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServiceScope {
    pub service_id: ServiceId,
    pub instance_id: ServiceInstanceId,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServiceIdentity {
    pub scope: ServiceScope,
    pub environment: ServiceEnvironment,
}

/// The project's immutable owner. Derived from the service's durable identity;
/// choosing another environment creates/opens a project on that service and
/// never rebinds existing sessions, native histories or worktrees.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectEnvironment {
    pub service_id: ServiceId,
    pub kind: ServiceEnvironmentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub distribution: Option<String>,
}
