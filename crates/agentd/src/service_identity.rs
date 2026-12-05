//! The state directory owns a service namespace. Keep it outside schema-1's
//! strict index so old services can still read the index on rollback. A broken
//! identity refuses startup; it is never replaced as part of index recovery.
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read},
    path::Path,
    sync::OnceLock,
};
use synchord_protocol::{
    AgentdInitializeParams, ProjectEnvironment, RpcClient, RpcError, RpcId, SERVICE_SCOPE_MISMATCH,
    ServiceEnvironment, ServiceEnvironmentKind, ServiceId, ServiceIdentity, ServiceInstanceId,
    ServiceScope,
};

const FILE: &str = "service-identity.json";
const MAX_BYTES: u64 = 4096;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    schema_version: u32,
    service_id: ServiceId,
    environment: ServiceEnvironment,
}

pub(crate) fn environment() -> io::Result<ServiceEnvironment> {
    let distribution = std::env::var("WSL_DISTRO_NAME")
        .ok()
        .filter(|s| !s.is_empty());
    let environment = if cfg!(windows) {
        ServiceEnvironment {
            kind: ServiceEnvironmentKind::Windows,
            distribution: None,
        }
    } else if let Some(distribution) = distribution {
        ServiceEnvironment {
            kind: ServiceEnvironmentKind::Wsl,
            distribution: Some(distribution),
        }
    } else {
        ServiceEnvironment {
            kind: ServiceEnvironmentKind::Linux,
            distribution: None,
        }
    };
    validate_environment(&environment)?;
    Ok(environment)
}

fn validate_environment(environment: &ServiceEnvironment) -> io::Result<()> {
    let valid = match (&environment.kind, &environment.distribution) {
        (ServiceEnvironmentKind::Wsl, Some(d)) => {
            !d.is_empty() && d.len() <= 256 && !d.chars().any(char::is_control)
        }
        (ServiceEnvironmentKind::Linux | ServiceEnvironmentKind::Windows, None) => true,
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(io::Error::other("invalid service environment identity"))
    }
}

/// Caller holds the state directory's owner lock, before loading/pruning its
/// index. Never read a redirect, shared hard link, oversized or partial file.
pub(crate) fn load(root: &Path, environment: ServiceEnvironment) -> io::Result<ProjectEnvironment> {
    validate_environment(&environment)?;
    let file = root.join(FILE);
    let record = match fs::symlink_metadata(&file) {
        Ok(metadata) => {
            if !metadata.is_file()
                || crate::path_guard::is_redirect(&metadata)
                || metadata.len() > MAX_BYTES
            {
                return Err(io::Error::other(
                    "service identity must be a bounded regular private file",
                ));
            }
            crate::path_guard::single_link(&file, &metadata)?;
            let mut bytes = Vec::new();
            fs::File::open(&file)?
                .take(MAX_BYTES + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_BYTES {
                return Err(io::Error::other("service identity exceeds its capacity"));
            }
            let record: Record = serde_json::from_slice(&bytes).map_err(|e| {
                io::Error::other(format!(
                    "service identity is unreadable; original state retained: {e}"
                ))
            })?;
            if record.schema_version != 1
                || record.service_id.as_str().len() > 128
                || record.service_id.as_str().chars().any(char::is_control)
            {
                return Err(io::Error::other(
                    "unsupported or invalid service identity; original state retained",
                ));
            }
            validate_environment(&record.environment)?;
            if record.environment != environment {
                return Err(io::Error::other(
                    "this state belongs to another Agent environment; use its original service and a separate state directory for this environment",
                ));
            }
            record
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let record = Record {
                schema_version: 1,
                service_id: ServiceId::new(),
                environment,
            };
            crate::atomic_file::write(&file, &serde_json::to_vec(&record)?)?;
            record
        }
        Err(e) => return Err(e),
    };
    Ok(ProjectEnvironment {
        service_id: record.service_id,
        kind: record.environment.kind,
        distribution: record.environment.distribution,
    })
}

/// The id `start` gave this service: a notification that names its service
/// is sent from code the service's state does not reach (`agent.health`,
/// from a Muse Code conversation).
static STARTED: OnceLock<ServiceId> = OnceLock::new();

/// This service's durable id, once it has started.
pub(crate) fn service_id() -> Option<ServiceId> {
    STARTED.get().cloned()
}

pub(crate) fn start(project: &ProjectEnvironment) -> ServiceIdentity {
    // One service a process: the first start is the one that serves.
    let _ = STARTED.set(project.service_id.clone());
    ServiceIdentity {
        scope: ServiceScope {
            service_id: project.service_id.clone(),
            instance_id: ServiceInstanceId::new(),
        },
        environment: ServiceEnvironment {
            kind: project.kind,
            distribution: project.distribution.clone(),
        },
    }
}

pub(crate) async fn initialize(
    client: &RpcClient,
    state: &crate::ServerState,
    id: RpcId,
    params: &AgentdInitializeParams,
) -> Result<bool, synchord_protocol::RpcTransportError> {
    let mismatch = params
        .expected_service_id
        .as_ref()
        .is_some_and(|id| id != &state.service.scope.service_id);
    let unavailable = params.require_service_scope == Some(true) && !state.service_scope_available;
    if mismatch || unavailable {
        client.respond_error_object(id, RpcError {
            code: SERVICE_SCOPE_MISMATCH,
            message: if mismatch { "This is a different Synchord service; existing conversations cannot be rebound" } else { "Scoped connections require exclusive ownership of the state directory" }.into(),
            data: Some(serde_json::json!({"kind":if mismatch {"service_identity_mismatch"} else {"service_state_unlocked"}, "service":state.service})),
        }).await?;
        return Ok(false);
    }
    Ok(true)
}

pub(crate) async fn project_request(
    client: &RpcClient,
    state: &crate::ServerState,
    id: RpcId,
    expected: Option<&ProjectEnvironment>,
) -> Result<bool, synchord_protocol::RpcTransportError> {
    let owned = state
        .durable_store
        .lock()
        .await
        .project_environment()
        .cloned();
    if expected.is_some() && expected != owned.as_ref() {
        client.respond_error_object(id, RpcError {
            code: SERVICE_SCOPE_MISMATCH,
            message: "A project's environment is its owning service; create or open it on that service without rebinding existing conversations".into(),
            data: Some(serde_json::json!({"kind":"project_environment_mismatch", "expected":expected,"owner":owned})),
        }).await?;
        return Ok(false);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linux() -> ServiceEnvironment {
        ServiceEnvironment {
            kind: ServiceEnvironmentKind::Linux,
            distribution: None,
        }
    }

    #[test]
    fn namespace_survives_restarts_and_index_damage_but_incarnations_do_not() {
        let root = tempfile::tempdir().unwrap();
        let project = load(root.path(), linux()).unwrap();
        let first = start(&project);
        fs::write(root.path().join("state.json"), b"broken index").unwrap();
        let restored = load(root.path(), linux()).unwrap();
        assert_eq!(project, restored);
        let next = start(&restored);
        assert_eq!(first.scope.service_id, next.scope.service_id);
        assert_ne!(first.scope.instance_id, next.scope.instance_id);
        let other = tempfile::tempdir().unwrap();
        assert_ne!(
            project.service_id,
            load(other.path(), linux()).unwrap().service_id
        );
    }

    #[test]
    fn broken_or_cross_environment_identity_is_never_silently_replaced() {
        let root = tempfile::tempdir().unwrap();
        load(root.path(), linux()).unwrap();
        let bytes = fs::read(root.path().join(FILE)).unwrap();
        assert!(
            load(
                root.path(),
                ServiceEnvironment {
                    kind: ServiceEnvironmentKind::Windows,
                    distribution: None
                }
            )
            .is_err()
        );
        assert_eq!(fs::read(root.path().join(FILE)).unwrap(), bytes);
        fs::write(root.path().join(FILE), b"half written").unwrap();
        assert!(load(root.path(), linux()).is_err());
        assert_eq!(fs::read(root.path().join(FILE)).unwrap(), b"half written");
    }

    #[test]
    fn linked_identity_is_refused_without_reading_or_changing_the_target() {
        let root = tempfile::tempdir().unwrap();
        let sentinel = root.path().join("sentinel");
        fs::write(&sentinel, b"unrelated private file").unwrap();
        fs::hard_link(&sentinel, root.path().join(FILE)).unwrap();
        assert!(
            load(root.path(), linux())
                .unwrap_err()
                .to_string()
                .contains("hard link")
        );
        assert_eq!(fs::read(&sentinel).unwrap(), b"unrelated private file");
    }
}
