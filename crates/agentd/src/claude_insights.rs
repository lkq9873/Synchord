//! Locate the HTML report Claude Code writes during its own /insights turn.

use std::{fs, io, time::UNIX_EPOCH};

use synchord_protocol::{
    AgentKind, AgentPath, ClaudeInsightsReport, RpcClient, RpcRequest, SnapshotParams,
};

use crate::{ServerState, session::SessionHandle};

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &ServerState,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    match report(state, request.params).await {
        Ok(report) => {
            client
                .respond_success(request.id, serde_json::to_value(report)?)
                .await?
        }
        Err(message) => client.respond_error(request.id, -32602, message).await?,
    }
    Ok(true)
}

async fn report(
    state: &ServerState,
    value: serde_json::Value,
) -> Result<ClaudeInsightsReport, String> {
    let params: SnapshotParams =
        serde_json::from_value(value).map_err(|error| error.to_string())?;
    let live_claude = matches!(
        state.sessions.lock().await.get(&params.session_id),
        Some(SessionHandle::Claude(_))
    );
    if !live_claude
        && state
            .durable_store
            .lock()
            .await
            .session(&params.session_id)
            .is_none_or(|session| session.agent != AgentKind::Claude)
    {
        return Err("Choose a Claude Code conversation to look up its usage report.".into());
    }
    let root = crate::claude_settings::config_dir()
        .ok_or("Claude Code's configuration folder could not be found.")?;
    let folder = root.join("usage-data");
    let path = folder.join("report.html");
    let empty = ClaudeInsightsReport {
        path: None,
        modified_at_ms: None,
    };
    match fs::symlink_metadata(&folder) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => {
            return Err("Claude Code's usage report folder is not a regular directory.".into());
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(empty),
        Err(error) => return Err(error.to_string()),
    }
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => metadata,
        Ok(_) => return Err("Claude Code's usage report is not a regular HTML file.".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(empty),
        Err(error) => return Err(error.to_string()),
    };
    let modified_at_ms = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .and_then(|duration| u64::try_from(duration.as_millis()).ok());
    let path =
        AgentPath::new(path.to_string_lossy().into_owned()).map_err(|error| error.to_string())?;
    Ok(ClaudeInsightsReport {
        path: Some(path),
        modified_at_ms,
    })
}
