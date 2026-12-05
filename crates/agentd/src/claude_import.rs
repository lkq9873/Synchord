//! Claude Code 2.1.329's local `/import` in print mode. A nonmatching digest
//! with --dry-run returns the current scan digest without a model call.
//! That digest gives a deterministic dry run and then a confirmed import.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;
use synchord_protocol::{
    ClaudeImportParams, ClaudeImportPreview, ClaudeImportRun, ClaudeImportSource, RpcClient,
    RpcRequest, RunClaudeImportParams, SessionCommandAction, SessionId,
};

use crate::{ServerState, claude_cli, session::SessionHandle};

const PROBE: &str = "00000000000000000000000000000000";
const NO_CONFIG: &str = "No importable agent config found.";
const DRY_RUN: &str = "Dry run — would import ";
pub(crate) const CONFIRM: &str =
    "Review the Claude Code import preview and confirm before importing.";
const STALE: &str = "The Claude Code import preview changed. Preview it again before importing.";
pub(crate) const UNAVAILABLE: &str = "Claude Code does not offer /import in this conversation.";

pub(crate) const COMMAND_REASON: &str = "Preview Claude Code's import through session.claudeImport.preview and confirm it before writing settings.";

// The destination includes user settings shared by every workspace.
static IMPORT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &ServerState,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    match dispatch(state, &request.method, request.params).await {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err(message) => client.respond_error(request.id, -32602, message).await?,
    }
    Ok(true)
}

async fn dispatch(state: &ServerState, method: &str, params: Value) -> Result<Value, String> {
    let response = if method == "session.claudeImport.preview" {
        let params: ClaudeImportParams = serde_json::from_value(params).map_err(invalid)?;
        let workspace = workspace(state, &params.session_id).await?;
        serde_json::to_value(preview(&workspace, source_name(params.source)).await?)
    } else {
        let params: RunClaudeImportParams = serde_json::from_value(params).map_err(invalid)?;
        if !params.confirmed {
            return Err(CONFIRM.into());
        }
        let workspace = workspace(state, &params.session_id).await?;
        serde_json::to_value(
            import(&workspace, source_name(params.source), &params.confirmation).await?,
        )
    };
    response.map_err(invalid)
}

fn invalid(error: serde_json::Error) -> String {
    format!("Invalid Claude Code import data: {error}")
}

async fn workspace(state: &ServerState, id: &SessionId) -> Result<PathBuf, String> {
    let live = match state.sessions.lock().await.get(id) {
        Some(SessionHandle::Claude(session)) => session.clone(),
        Some(_) => return Err("Claude Code import belongs to a Claude Code conversation.".into()),
        None => return Err("Open the Claude Code conversation before importing settings.".into()),
    };
    let snapshot = live.snapshot().await;
    if !snapshot
        .commands
        .iter()
        .any(|cmd| cmd.action == SessionCommandAction::ImportClaudeSetup)
    {
        return Err(UNAVAILABLE.into());
    }
    Ok(PathBuf::from(snapshot.workspace_path.as_str()))
}

pub(crate) fn source_name(source: ClaudeImportSource) -> &'static str {
    match source {
        ClaudeImportSource::Codex => "codex",
        ClaudeImportSource::Gemini => "gemini",
        ClaudeImportSource::Cursor => "cursor",
    }
}

#[derive(Deserialize)]
struct ResultFrame {
    is_error: bool,
    num_turns: u64,
    result: Option<String>,
}

async fn native(dir: &Path, source: &str, digest: &str, dry_run: bool) -> Result<String, String> {
    let option = if dry_run { " --dry-run" } else { "" };
    let prompt = format!("/import {source} --yes={digest}{option}");
    let response = claude_cli::run(
        dir,
        &[
            "-p",
            "--output-format",
            "json",
            "--model",
            "haiku",
            "--effort",
            "low",
            "--max-turns",
            "1",
            "--no-session-persistence",
            "--strict-mcp-config",
            "--tools",
            "",
            "--settings",
            crate::claude_settings::PROBE_LAYER,
            "--",
            &prompt,
        ],
    )
    .await?;
    let response: ResultFrame = serde_json::from_str(&response)
        .map_err(|_| "Claude Code did not return an import result.")?;
    if response.num_turns != 0 {
        return Err(
            "Claude Code sent the import command to a model instead of running it locally.".into(),
        );
    }
    let text = response
        .result
        .filter(|text| !text.trim().is_empty())
        .ok_or("Claude Code did not return an import result.")?;
    if response.is_error {
        return Err(text);
    }
    Ok(text)
}

fn valid_digest(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn current_digest(text: &str) -> Option<&str> {
    if !text.starts_with("Refusing: the config on disk no longer matches the preview") {
        return None;
    }
    let (_, rest) = text.split_once("current scan is `")?;
    let (digest, _) = rest.split_once('`')?;
    valid_digest(digest).then_some(digest)
}

fn candidate_count(text: &str) -> Option<u64> {
    text.strip_prefix(DRY_RUN)?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn confirmation(dir: &Path, source: &str, digest: &str, text: &str) -> String {
    let key = claude_cli::fingerprint(&[&dir.to_string_lossy(), source, digest, text]);
    format!("{digest}.{key}")
}

pub(crate) async fn preview(dir: &Path, source: &str) -> Result<ClaudeImportPreview, String> {
    let initial = native(dir, source, PROBE, true).await?;
    let (digest, text) = match current_digest(&initial) {
        Some(digest) => (digest, native(dir, source, digest, true).await?),
        None => (PROBE, initial),
    };
    let confirmation = match candidate_count(&text) {
        Some(0) => None,
        Some(_) => Some(confirmation(dir, source, digest, &text)),
        None if text.trim() == NO_CONFIG => None,
        None => return Err(text),
    };
    Ok(ClaudeImportPreview { text, confirmation })
}

pub(crate) async fn import(
    dir: &Path,
    source: &str,
    approved: &str,
) -> Result<ClaudeImportRun, String> {
    let (digest, _) = approved
        .split_once('.')
        .filter(|(digest, _)| valid_digest(digest))
        .ok_or(STALE)?;
    let _guard = IMPORT.lock().await;
    let text = native(dir, source, digest, true).await?;
    if !candidate_count(&text).is_some_and(|count| count > 0)
        || confirmation(dir, source, digest, &text) != approved
    {
        return Err(STALE.into());
    }
    let text = native(dir, source, digest, false).await?;
    if !text.starts_with("Imported ") {
        return Err(text);
    }
    Ok(ClaudeImportRun { text })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_a_challenge_only_from_local_scan_and_preview_results() {
        assert_eq!(
            current_digest(
                "Refusing: the config on disk no longer matches the preview this digest came from (given `00000000000000000000000000000000`, current scan is `be850ebe98205e04e32bb8b63b5f8b72`). Run `/import codex` again."
            ),
            Some("be850ebe98205e04e32bb8b63b5f8b72")
        );
        assert_eq!(
            current_digest(
                "A candidate name includes current scan is `be850ebe98205e04e32bb8b63b5f8b72`"
            ),
            None
        );
        assert_eq!(
            candidate_count(
                "Dry run — would import 3 items:\n  ✓ would add MCP server fixture (user)"
            ),
            Some(3)
        );
        assert_eq!(candidate_count(NO_CONFIG), None);
    }
}
