//! Codex's experimental features, memory settings and import of Claude
//! Code's setup, with no conversation.
//!
//! Features and memory settings go through the app-server every Codex
//! conversation shares, held for the one call as the project trust check
//! holds it (`codex_project_trust::acquire`): when conversations are open it
//! is their process, so a change reaches them at once as theirs would
//! (`reloadUserConfig`); when none is, the process starts for the call and
//! ends when it is let go. No thread is started, so none is recorded.
//! Measured on 0.171.0 in an isolated home: `experimentalFeature/list`
//! without a thread, `config/read` with or without a `cwd` and
//! `externalAgentConfig/detect` all answered, and no session file was
//! written.
//!
//! An import reports its end as a notification naming no thread, which the
//! shared process would hand to every open conversation; it runs on an
//! app-server of its own (`CodexProbe`), which hears it alone.
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use synchord_protocol::{
    AgentExperimentalFeaturesParams, AgentImportParams, AgentKind, AgentMemoriesParams, AgentPath,
    ImportItem, ResetAgentMemoriesParams, ResetSessionMemoriesResponse, RpcClient,
    RunAgentImportParams, RunImportResponse, SessionExperimentalFeaturesResponse,
    SessionImportItemsResponse, SessionMemoriesResponse, SessionMemorySettings,
    SetAgentExperimentalFeaturesParams, UpdateAgentMemoriesParams, UpdateSessionMemoriesResponse,
};

use super::{Error, folder, only};
use crate::ServerState;
use crate::agent_extensions::probe::CodexProbe;
use crate::codex_session::{experimental, import, memories};
use crate::shared_host::Hold;

const CALL_WAIT: Duration = Duration::from_secs(10);
const DETECT_WAIT: Duration = Duration::from_secs(60);
/// As long as a conversation's import is given.
const IMPORT_WAIT: Duration = Duration::from_secs(180);

/// The last detection's items, as Codex reported them, by folder (empty for
/// none): the only ones an import is made of.
static DETECTED: LazyLock<Mutex<HashMap<String, Vec<Value>>>> = LazyLock::new(Default::default);

async fn shared() -> Result<Arc<Hold>, Error> {
    crate::codex_project_trust::acquire()
        .await
        .map_err(|reason| (-32000, reason))
}

fn failure(message: String) -> Error {
    (-32000, message)
}

pub(super) async fn features(
    params: AgentExperimentalFeaturesParams,
) -> Result<SessionExperimentalFeaturesResponse, Error> {
    only(params.agent, AgentKind::Codex, "Experimental features")?;
    let hold = shared().await?;
    let features = experimental::list(&hold.host().rpc, None).await;
    hold.release().await;
    Ok(SessionExperimentalFeaturesResponse {
        features: features.map_err(failure)?,
    })
}

pub(super) async fn set_features(
    state: &ServerState,
    params: SetAgentExperimentalFeaturesParams,
) -> Result<SessionExperimentalFeaturesResponse, Error> {
    only(params.agent, AgentKind::Codex, "Experimental features")?;
    let hold = shared().await?;
    // Config writes are made one at a time across the shared process.
    let features = {
        let _lifecycle = state.session_lifecycle.lock().await;
        experimental::set(&hold.host().rpc, None, params.enablement).await
    };
    hold.release().await;
    Ok(SessionExperimentalFeaturesResponse {
        features: features.map_err(failure)?,
    })
}

async fn call(rpc: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    tokio::time::timeout(CALL_WAIT, rpc.call(method, params))
        .await
        .map_err(|_| {
            if method == "config/read" {
                "Codex memory settings could not be read: config/read timed out.".to_owned()
            } else {
                format!("Codex {method} timed out. The requested change may already have applied.")
            }
        })?
        .map_err(|error| format!("Codex {method} failed: {error}"))
}

async fn read_memories(
    rpc: &RpcClient,
    workspace: Option<&AgentPath>,
) -> Result<SessionMemorySettings, String> {
    let params = match workspace {
        Some(cwd) => json!({"cwd": cwd}),
        None => json!({}),
    };
    memories::settings(call(rpc, "config/read", params).await?)
}

pub(super) async fn memories(
    params: AgentMemoriesParams,
) -> Result<SessionMemoriesResponse, Error> {
    only(params.agent, AgentKind::Codex, "Memory controls")?;
    if let Some(workspace) = &params.workspace_path {
        folder(workspace)?;
    }
    let hold = shared().await?;
    let settings = read_memories(&hold.host().rpc, params.workspace_path.as_ref()).await;
    hold.release().await;
    Ok(SessionMemoriesResponse {
        settings: settings.map_err(failure)?,
    })
}

/// Saved, then read back; a failed reading after a save is a warning, never
/// the requested values in its place.
async fn save(
    state: &ServerState,
    rpc: &RpcClient,
    workspace: Option<&AgentPath>,
    edits: Vec<Value>,
) -> Result<UpdateSessionMemoriesResponse, String> {
    let mut warnings = {
        let _lifecycle = state.session_lifecycle.lock().await;
        let result = call(
            rpc,
            "config/batchWrite",
            json!({"edits": edits, "reloadUserConfig": true}),
        )
        .await?;
        memories::saved(&result)?
    };
    let settings = match read_memories(rpc, workspace).await {
        Ok(settings) => Some(settings),
        Err(error) => {
            warnings.push(format!(
                "Configuration was saved, but its effective settings could not be read: {error}"
            ));
            None
        }
    };
    Ok(UpdateSessionMemoriesResponse {
        config_saved: true,
        settings,
        current_thread_generation_applied: None,
        warnings,
    })
}

pub(super) async fn enable_memories(
    state: &ServerState,
    params: AgentMemoriesParams,
) -> Result<UpdateSessionMemoriesResponse, Error> {
    only(params.agent, AgentKind::Codex, "Memory controls")?;
    if let Some(workspace) = &params.workspace_path {
        folder(workspace)?;
    }
    let hold = shared().await?;
    // As the installed TUI enables them: both features, for new threads.
    let result = save(
        state,
        &hold.host().rpc,
        params.workspace_path.as_ref(),
        vec![
            memories::edit("features.memories", true),
            memories::edit("features.memory_tool", true),
        ],
    )
    .await;
    hold.release().await;
    let mut result = result.map_err(failure)?;
    if result
        .settings
        .as_ref()
        .is_some_and(|settings| !settings.enabled)
    {
        result
            .warnings
            .push("Memories remain disabled in the effective workspace configuration.".into());
    }
    Ok(result)
}

pub(super) async fn update_memories(
    state: &ServerState,
    params: UpdateAgentMemoriesParams,
) -> Result<UpdateSessionMemoriesResponse, Error> {
    only(params.agent, AgentKind::Codex, "Memory controls")?;
    if params.use_memories.is_none() && params.generate_memories.is_none() {
        return Err((-32602, "Choose a memory setting to update.".into()));
    }
    if let Some(workspace) = &params.workspace_path {
        folder(workspace)?;
    }
    let mut edits = Vec::new();
    if let Some(value) = params.use_memories {
        edits.push(memories::edit("memories.use_memories", value));
    }
    if let Some(value) = params.generate_memories {
        edits.push(memories::edit("memories.generate_memories", value));
    }
    let hold = shared().await?;
    let result = save(
        state,
        &hold.host().rpc,
        params.workspace_path.as_ref(),
        edits,
    )
    .await;
    hold.release().await;
    let mut result = result.map_err(failure)?;
    if let Some(settings) = &result.settings
        && (params
            .use_memories
            .is_some_and(|value| value != settings.use_memories)
            || params
                .generate_memories
                .is_some_and(|value| value != settings.generate_memories))
    {
        result.warnings.push("The effective workspace defaults differ from the requested settings; another configuration layer may override them.".into());
    }
    Ok(result)
}

pub(super) async fn reset_memories(
    state: &ServerState,
    params: ResetAgentMemoriesParams,
) -> Result<ResetSessionMemoriesResponse, Error> {
    only(params.agent, AgentKind::Codex, "Memory controls")?;
    if !params.confirm {
        return Err((
            -32602,
            "Confirm resetting all Codex memories across conversations.".into(),
        ));
    }
    let hold = shared().await?;
    let result = {
        let _lifecycle = state.session_lifecycle.lock().await;
        call(&hold.host().rpc, "memory/reset", json!({})).await
    };
    hold.release().await;
    if !result.map_err(failure)?.is_object() {
        return Err(failure(
            "Codex did not confirm resetting memories; the reset may already have applied.".into(),
        ));
    }
    Ok(ResetSessionMemoriesResponse { reset: true })
}

/// The folder an import's own app-server runs in: the project, or the
/// person's home when none is named.
fn run_in(workspace: Option<&AgentPath>) -> Result<AgentPath, Error> {
    match workspace {
        Some(workspace) => {
            folder(workspace)?;
            Ok(workspace.clone())
        }
        None => crate::old_versions::home()
            .and_then(|home| AgentPath::new(home.to_string_lossy().into_owned()).ok())
            .ok_or_else(|| {
                (
                    -32000,
                    "The person's home folder could not be found.".to_owned(),
                )
            }),
    }
}

fn program() -> Result<std::path::PathBuf, Error> {
    crate::agent_registry::resolve_executable(
        &crate::agent_registry::launch_for(AgentKind::Codex).command,
    )
    .ok_or_else(|| {
        (
            -32000,
            "Codex is not installed where this service runs.".to_owned(),
        )
    })
}

fn detected_key(workspace: Option<&AgentPath>) -> String {
    workspace
        .map(|path| path.as_str().to_owned())
        .unwrap_or_default()
}

pub(super) async fn import_detect(
    params: AgentImportParams,
) -> Result<SessionImportItemsResponse, Error> {
    only(
        params.agent,
        AgentKind::Codex,
        "Imports of Claude Code's setup",
    )?;
    let cwd = run_in(params.workspace_path.as_ref())?;
    let probe = CodexProbe::start(&program()?, &cwd)
        .await
        .map_err(failure)?;
    let cwds: Vec<&str> = params
        .workspace_path
        .iter()
        .map(AgentPath::as_str)
        .collect();
    let detected = tokio::time::timeout(
        DETECT_WAIT,
        probe.rpc.call(
            "externalAgentConfig/detect",
            json!({"includeHome": true, "cwds": cwds}),
        ),
    )
    .await
    .map_err(|_| failure("Codex did not finish looking for Claude Code's setup in time.".into()))?
    .map_err(|error| {
        failure(format!(
            "Codex could not look for Claude Code's setup: {error}"
        ))
    })?;
    drop(probe);
    let raw: Vec<Value> = detected
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let items: Vec<ImportItem> = raw
        .iter()
        .enumerate()
        .filter_map(|(index, value)| import::item(index, value))
        .collect();
    DETECTED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(detected_key(params.workspace_path.as_ref()), raw);
    Ok(SessionImportItemsResponse { items })
}

pub(super) async fn import_run(params: RunAgentImportParams) -> Result<RunImportResponse, Error> {
    only(
        params.agent,
        AgentKind::Codex,
        "Imports of Claude Code's setup",
    )?;
    let chosen: Vec<Value> = {
        let detected = DETECTED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let last = detected.get(&detected_key(params.workspace_path.as_ref()));
        params
            .items
            .iter()
            .map(|index| {
                last.and_then(|items| items.get(*index as usize))
                    .cloned()
                    .ok_or_else(|| {
                        failure("Look for what to import again: that item is gone.".into())
                    })
            })
            .collect::<Result<_, _>>()?
    };
    if chosen.is_empty() {
        return Err(failure("Choose what to import.".into()));
    }
    let cwd = run_in(params.workspace_path.as_ref())?;
    let (probe, completed) =
        CodexProbe::start_observing(&program()?, &cwd, "externalAgentConfig/import/completed")
            .await
            .map_err(failure)?;
    let answer = tokio::time::timeout(
        DETECT_WAIT,
        probe.rpc.call(
            "externalAgentConfig/import",
            json!({"migrationItems": chosen, "source": "synchord"}),
        ),
    )
    .await
    .map_err(|_| failure("Codex did not start the import in time.".into()))?
    .map_err(|error| failure(format!("Codex could not import: {error}")))?;
    let import_id = answer
        .get("importId")
        .and_then(Value::as_str)
        .ok_or_else(|| failure("Codex did not say which import it started.".into()))?
        .to_owned();
    let completed = tokio::time::timeout(IMPORT_WAIT, completed).await;
    drop(probe);
    match completed {
        Ok(Ok(completed))
            if completed.get("importId").and_then(Value::as_str) == Some(&import_id) =>
        {
            Ok(RunImportResponse {
                results: import::results(&completed),
            })
        }
        _ => Err(failure(
            "Codex did not say how the import ended; look in Codex for what was imported.".into(),
        )),
    }
}
