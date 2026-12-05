//! Muse Code's health for one open conversation
//! (`session.museMaintenance.read`): its version, the enterprise
//! configuration's state and the conversation's model profile. Every
//! command is read-only and runs without a model.
//!
//! Measured on 1.4.24 in an isolated home: `muse config status --json`
//! answers the configuration generation and each plane's source;
//! `muse config validate` only checks an enterprise plane file a person
//! names, so with no plane present (both sources `absent`) there is
//! nothing to validate and the page says so. `muse model-profile show
//! <model>` answers what that model resolves to. There is no `doctor`
//! command and no MSP health method in 1.4.24 (the terminal's `/doctor`
//! has no print or wire shape), so none is invented here.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use synchord_protocol::{
    AgentKind, AgentMuseMaintenance, MuseConfigSource, MuseConfigStatus, MuseMaintenance,
    MuseMaintenanceParams, MuseModelProfile, RpcClient, RpcRequest,
};

use crate::ServerState;
use crate::session::SessionHandle;

const READ_TIMEOUT: Duration = Duration::from_secs(15);
const NOTE: &str = "Read only, from Muse Code's own CLI with no model call: `muse config status --json` for the enterprise configuration and `muse model-profile show` for the conversation's model. `muse config validate` checks an enterprise plane file by path; it is run only when such a document exists, and Muse Code 1.4.24 offers no doctor outside its own terminal, so this page has no doctor section and no action that changes anything.";

type Error = (i32, String);

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    match dispatch(state, request.params).await {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err((code, message)) => client.respond_error(request.id, code, message).await?,
    }
    Ok(true)
}

async fn dispatch(state: &ServerState, params: Value) -> Result<Value, Error> {
    let params: MuseMaintenanceParams = serde_json::from_value(params)
        .map_err(|error| (-32602, format!("invalid params: {error}")))?;
    let (workspace, model) = match state.sessions.lock().await.get(&params.session_id) {
        Some(SessionHandle::MuseMsp(session)) => {
            let snapshot = session.snapshot().await;
            let model =
                snapshot
                    .config_options
                    .iter()
                    .find_map(|option| match &option.current_value {
                        synchord_protocol::SessionConfigValue::String(value)
                            if option.id == "model" =>
                        {
                            Some(value.clone())
                        }
                        _ => None,
                    });
            (snapshot.workspace_path, model)
        }
        Some(_) => {
            return Err((
                -32602,
                "Muse Code's health belongs to a Muse Code conversation.".to_owned(),
            ));
        }
        None => {
            return Err((
                -32001,
                "Live conversation not found; open it first.".to_owned(),
            ));
        }
    };
    let health = read_health(
        Some(workspace.as_str()),
        model.as_deref(),
        " This conversation has no model to profile yet.",
    )
    .await;
    let page = MuseMaintenance {
        session_id: params.session_id,
        version: health.version,
        config: health.config,
        model_profile: health.model_profile,
        note: health.note,
    };
    serde_json::to_value(page).map_err(|error| (-32603, error.to_string()))
}

/// Muse Code's health as its own CLI reads it: run in `workspace` when one is
/// named, with `model`'s profile when one is named, and `no_model` said
/// otherwise.
pub(crate) async fn read_health(
    workspace: Option<&str>,
    model: Option<&str>,
    no_model: &str,
) -> AgentMuseMaintenance {
    let launch = crate::agent_registry::launch_for(AgentKind::Muse);
    let program = Path::new(&launch.command);
    let version = crate::agent_registry::read_version(program).await;
    let mut notes = String::new();
    let config = match run_muse(program, workspace, &["config", "status", "--json"]).await {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(value) => Some(config_status(&value)),
            Err(_) => {
                notes.push_str(" Muse Code's configuration status was not JSON.");
                None
            }
        },
        Err(reason) => {
            notes.push_str(&format!(" {reason}"));
            None
        }
    };
    let model_profile = match model.filter(|model| !model.is_empty()) {
        Some(model) => {
            match run_muse(program, workspace, &["model-profile", "show", model]).await {
                Ok(text) => Some(MuseModelProfile {
                    model: model.to_owned(),
                    text,
                }),
                Err(reason) => {
                    notes.push_str(&format!(" {reason}"));
                    None
                }
            }
        }
        None => {
            notes.push_str(no_model);
            None
        }
    };
    // An enterprise document exists only when a plane's source is present;
    // validate names it by path, so absent planes leave nothing to run.
    if let Some(config) = &config
        && config.sources.iter().all(|source| source.state == "absent")
    {
        notes.push_str(" No enterprise configuration document is present, so `muse config validate` has nothing to check.");
    }
    AgentMuseMaintenance {
        version,
        config,
        model_profile,
        note: format!("{}{}", NOTE, notes.trim_end()),
    }
}

fn config_status(value: &Value) -> MuseConfigStatus {
    MuseConfigStatus {
        generation: value
            .get("generation")
            .and_then(Value::as_str)
            .map(str::to_owned),
        schema_version: value.get("schema_version").and_then(Value::as_u64),
        sources: value
            .get("sources")
            .and_then(Value::as_array)
            .map(|sources| {
                sources
                    .iter()
                    .map(|source| MuseConfigSource {
                        plane: source
                            .get("plane")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        source_class: source
                            .get("source_class")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        state: source
                            .get("state")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

struct Ran {
    status: Option<i32>,
    stdout: String,
    stderr: String,
}

async fn run_muse(
    program: &Path,
    workspace: Option<&str>,
    args: &[&str],
) -> Result<String, String> {
    let ran = run(program, workspace, args).await?;
    if ran.status != Some(0) {
        let detail = if ran.stderr.is_empty() {
            ran.stdout.clone()
        } else {
            ran.stderr.clone()
        };
        return Err(format!(
            "Muse Code's `{}` did not run: {}",
            args.join(" "),
            crate::tool_text::truncate_line(detail.trim(), 300)
        ));
    }
    Ok(ran.stdout.trim_end().to_owned())
}

async fn run(program: &Path, workspace: Option<&str>, args: &[&str]) -> Result<Ran, String> {
    let mut command = tokio::process::Command::new(program);
    if let Some(workspace) = workspace {
        command.current_dir(workspace);
    }
    command
        .args(args)
        .env("MUSE_NO_AUTO_UPDATE", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let child = command
        .spawn()
        .map_err(|error| format!("Muse Code could not be started. {error}"))?;
    match tokio::time::timeout(READ_TIMEOUT, child.wait_with_output()).await {
        Ok(Ok(output)) => Ok(Ran {
            status: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }),
        Ok(Err(error)) => Err(format!("Muse Code could not be read. {error}")),
        Err(_) => Err("Muse Code did not finish in time.".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn config_status_keeps_each_plane() {
        // `muse config status --json` on 1.4.24 in an isolated home.
        let status = config_status(&json!({
            "generation": "sha256:a0cf",
            "pinned_at": "runtime_open",
            "schema_version": 1,
            "sources": [
                {"plane": "defaults", "source_class": "system_file", "state": "absent"},
                {"plane": "policy", "source_class": "system_file", "state": "present"},
            ],
        }));
        assert_eq!(status.generation.as_deref(), Some("sha256:a0cf"));
        assert_eq!(status.schema_version, Some(1));
        assert_eq!(status.sources.len(), 2);
        assert_eq!(status.sources[1].plane, "policy");
        assert_eq!(status.sources[1].state, "present");
        assert!(config_status(&json!({})).sources.is_empty());
    }
}
