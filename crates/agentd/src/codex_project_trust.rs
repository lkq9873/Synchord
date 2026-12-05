//! Preflight Codex's native project trust before creating a conversation.
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use serde::Deserialize;
use serde_json::json;
use synchord_protocol::{
    AgentKind, AgentPath, CodexProjectTrustAnswer, CodexProjectTrustDecision, RpcClient, RpcError,
    native_path_identity,
};
use tokio::{sync::Mutex, time::timeout};

use crate::{
    codex_session,
    shared_host::{Hold, SharedHost},
};

const DECISION_REQUIRED: i32 = -32056;
const TRUST_CHECK_FAILED: i32 = -32057;
const ASK: &str = "Do you trust this Codex project? If you trust it, Codex will load its project-local configuration, hooks, and rules when you open the conversation.";
const STALE: &str = "The Codex project trust request is out of date. Open the conversation again to check the current trust setting.";
pub(crate) const PENDING_RULES: &str = "These rules take effect when you open a Codex conversation here and choose to trust the project.";
const PENDING_PREFIX: &str = "To load project-local config, hooks, and exec policies, add ";
const PENDING_SUFFIX: &str = " as a trusted project in ";
const EXPLICIT_UNTRUSTED: &str = " is marked as untrusted in the effective configuration.";
const CALL_LIMIT: Duration = Duration::from_secs(12);
static ADMISSION: Mutex<()> = Mutex::const_new(());

#[derive(Deserialize)]
pub(crate) struct ConfigLayers {
    pub(crate) layers: Vec<ConfigLayer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConfigLayer {
    pub(crate) name: ConfigLayerName,
    pub(crate) disabled_reason: Option<String>,
    version: Option<String>,
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum ConfigLayerName {
    User {
        file: PathBuf,
        profile: Option<String>,
    },
    Project {
        dot_codex_folder: PathBuf,
    },
    System {
        file: PathBuf,
    },
    LegacyManagedConfigTomlFromFile {
        file: PathBuf,
    },
    #[serde(other)]
    Other,
}

impl ConfigLayer {
    // Codex's remote TUI also takes the trust key from the disabled layer
    // reported by config/read. For linked worktrees this can be the main checkout.
    pub(crate) fn pending_project(&self) -> Option<&str> {
        if !matches!(&self.name, ConfigLayerName::Project { .. }) {
            return None;
        }
        self.disabled_reason
            .as_deref()?
            .strip_prefix(PENDING_PREFIX)?
            .rsplit_once(PENDING_SUFFIX)
            .map(|(path, _)| path)
    }
}

impl ConfigLayers {
    fn pending_projects(&self) -> Result<Vec<AgentPath>, String> {
        let mut paths = Vec::new();
        for layer in &self.layers {
            if !matches!(&layer.name, ConfigLayerName::Project { .. }) {
                continue;
            }
            let Some(reason) = &layer.disabled_reason else {
                continue;
            };
            if let Some(path) = layer
                .pending_project()
                .filter(|p| Path::new(p).is_absolute())
            {
                paths.push(AgentPath::new(path).map_err(|error| error.to_string())?);
            } else if !reason.contains(EXPLICIT_UNTRUSTED) {
                return Err("Codex did not report a recognized project trust setting.".into());
            }
        }
        paths.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
        paths.dedup();
        Ok(paths)
    }

    fn user_version(&self) -> Option<&str> {
        self.layers.iter().find_map(|layer| match &layer.name {
            ConfigLayerName::User { profile: None, .. } => layer.version.as_deref(),
            _ => None,
        })
    }

    fn declined(&self, scope: &[AgentPath]) -> bool {
        scope.iter().all(|path| {
            self.layers.iter().any(|layer| {
                matches!(layer.name, ConfigLayerName::Project { .. })
                    && layer.disabled_reason.as_deref().is_some_and(|reason| {
                        reason
                            .split_once(EXPLICIT_UNTRUSTED)
                            .and_then(|(key, _)| AgentPath::new(key).ok())
                            .as_ref()
                            == Some(path)
                    })
            })
        })
    }
}

pub(crate) async fn acquire() -> Result<Arc<Hold>, String> {
    let hold = timeout(CALL_LIMIT, SharedHost::acquire(codex_session::host_spec()))
        .await
        .map_err(|_| "Codex's app-server took too long to open.")?
        .map_err(|error| error.to_string())?;
    hold.launched();
    Ok(hold)
}

pub(crate) async fn config_layers(
    rpc: &RpcClient,
    workspace: &AgentPath,
) -> Result<ConfigLayers, String> {
    let config = timeout(
        CALL_LIMIT,
        rpc.call(
            "config/read",
            json!({"cwd": workspace, "includeLayers": true}),
        ),
    )
    .await
    .map_err(|_| "Codex took too long to read its configuration layers.")?
    .map_err(|error| format!("Codex could not read its configuration layers: {error}"))?;
    serde_json::from_value(config)
        .map_err(|_| "Codex did not report its configuration layers.".into())
}

/// Keep one preflight and launch at a time when project-local settings may
/// apply. Keep the same app-server available from its config read to launch.
pub(crate) struct Admission {
    pub(crate) workspace: AgentPath,
    _lock: tokio::sync::MutexGuard<'static, ()>,
    _hold: Arc<Hold>,
}

pub(crate) struct CreateRefusal(pub(crate) RpcError);

impl From<(i32, String)> for CreateRefusal {
    fn from((code, message): (i32, String)) -> Self {
        Self(RpcError {
            code,
            message,
            data: None,
        })
    }
}

impl CreateRefusal {
    pub(crate) fn into_pair(self) -> (i32, String) {
        (self.0.code, self.0.message)
    }
}

fn failed(message: impl Into<String>) -> CreateRefusal {
    (TRUST_CHECK_FAILED, message.into()).into()
}

fn could_have_project_layers(path: &Path) -> bool {
    path.ancestors()
        .any(|folder| match fs::metadata(folder.join(".codex")) {
            Ok(metadata) => metadata.is_dir(),
            Err(error) => !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory),
        })
}

/// A replacement for a missing native thread can also create a new project
/// trust grant. Opening a replacement cannot grant that separate decision.
pub(crate) async fn check_replacement(
    rpc: &RpcClient,
    workspace: &AgentPath,
) -> Result<(), String> {
    let path = Path::new(workspace.as_str());
    if (could_have_project_layers(path)
        || fs::canonicalize(path).is_ok_and(|path| could_have_project_layers(&path)))
        && !config_layers(rpc, workspace)
            .await?
            .pending_projects()?
            .is_empty()
    {
        return Err("Choose whether to trust this project in Codex before opening a replacement conversation here.".into());
    }
    Ok(())
}

pub(crate) async fn prepare(
    agent: AgentKind,
    workspace: Option<&AgentPath>,
    answer: Option<&CodexProjectTrustAnswer>,
) -> Result<Option<Admission>, CreateRefusal> {
    let Some(workspace) = workspace.filter(|_| agent == AgentKind::Codex) else {
        if answer.is_some() {
            return Err((
                -32602,
                "A Codex project trust decision requires a named Codex workspace.".into(),
            )
                .into());
        }
        return Ok(None);
    };
    let path = Path::new(workspace.as_str());
    let resolved = match fs::canonicalize(path) {
        Ok(resolved) => resolved,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return if answer.is_some() {
                Err(failed(STALE))
            } else {
                Ok(None)
            };
        }
        Err(error) => {
            return Err(failed(format!(
                "Could not check the Codex workspace: {error}"
            )));
        }
    };
    if answer.is_none() && !could_have_project_layers(&resolved) && !could_have_project_layers(path)
    {
        return Ok(None);
    }
    let path = native_path_identity(&resolved);
    let workspace = AgentPath::new(
        path.to_str()
            .ok_or_else(|| failed("The Codex workspace path must be valid Unicode."))?,
    )
    .map_err(|error| failed(error.to_string()))?;
    let lock = ADMISSION.lock().await;
    let hold = acquire().await.map_err(failed)?;
    let rpc = &hold.host().rpc;
    let layers = config_layers(rpc, &workspace).await.map_err(failed)?;
    let pending = layers.pending_projects().map_err(failed)?;
    if !pending.is_empty() {
        let Some(answer) = answer else {
            return Err(CreateRefusal(RpcError {
                code: DECISION_REQUIRED,
                message: ASK.into(),
                data: Some(json!({"workspacePath": workspace, "projectPaths": pending})),
            }));
        };
        if answer.workspace_path != workspace || answer.project_paths != pending {
            return Err(failed(STALE));
        }
        if answer.decision == CodexProjectTrustDecision::Untrusted {
            refuse_trust(rpc, &workspace, &pending, &layers)
                .await
                .map_err(failed)?;
        }
    } else if answer.is_some() {
        return Err(failed(STALE));
    }
    Ok(Some(Admission {
        workspace,
        _lock: lock,
        _hold: hold,
    }))
}

async fn refuse_trust(
    rpc: &RpcClient,
    workspace: &AgentPath,
    projects: &[AgentPath],
    layers: &ConfigLayers,
) -> Result<(), String> {
    let edits: Vec<_> = projects
        .iter()
        .map(|path| {
            let key = json!(path.as_str());
            json!({
                "keyPath": format!("projects.{key}.trust_level"),
                "value": "untrusted",
                "mergeStrategy": "replace",
            })
        })
        .collect();
    timeout(
        CALL_LIMIT,
        rpc.call(
            "config/batchWrite",
            json!({"edits": edits, "expectedVersion": layers.user_version()}),
        ),
    )
    .await
    .map_err(|_| "Codex took too long to save your project trust decision.")?
    .map_err(|error| format!("Codex could not save your project trust decision: {error}"))?;
    let applied = config_layers(rpc, workspace).await?;
    if applied.declined(projects) && applied.pending_projects()?.is_empty() {
        Ok(())
    } else {
        Err("Codex could not confirm the project as untrusted. Conversation creation was cancelled.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undecided_layers_share_the_native_project_key_and_explicit_denials_are_distinct() {
        let root = tempfile::tempdir().unwrap();
        let path = AgentPath::new(root.path().to_str().unwrap()).unwrap();
        let pending = format!(
            "{PENDING_PREFIX}{}{PENDING_SUFFIX}config.toml.",
            path.as_str()
        );
        let denied = format!("{}{EXPLICIT_UNTRUSTED}", path.as_str());
        let layer = |folder: PathBuf, reason: String| {
            json!({
                "name": {"type": "project", "dotCodexFolder": folder},
                "disabledReason": reason,
            })
        };
        let before: ConfigLayers = serde_json::from_value(json!({"layers": [
            layer(root.path().join("sub/.codex"), pending.clone()),
            layer(root.path().join(".codex"), pending),
        ]}))
        .unwrap();
        let scope = before.pending_projects().unwrap();
        assert_eq!(scope, vec![path]);
        assert!(!before.declined(&scope));

        let after: ConfigLayers = serde_json::from_value(json!({"layers": [
            layer(root.path().join(".codex"), denied),
        ]}))
        .unwrap();
        assert!(after.pending_projects().unwrap().is_empty());
        assert!(after.declined(&scope));
    }
}
