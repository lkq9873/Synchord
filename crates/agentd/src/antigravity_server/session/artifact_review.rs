//! Antigravity artifact review (`session.artifacts.*`): list user-facing
//! plans, walkthroughs, diffs and other conversation artifacts, read line-
//! numbered contents safely inside the conversation's `brain/<cascadeId>/`
//! folder, and submit structured native `artifactComments` (with optional
//! line selections + approve / request-changes status) on
//! `SendUserCascadeMessage`.

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use synchord_protocol::{
    ArtifactReviewDecision, ListSessionArtifactsParams, ListSessionArtifactsResponse,
    ReadSessionArtifactParams, ReadSessionArtifactResponse, RpcClient, RpcRequest, SessionArtifact,
    SessionArtifactKind, SessionEventKind, SubmitArtifactReviewParams,
    SubmitArtifactReviewResponse, TurnId,
};

use super::super::settings;
use super::{Active, Anchor, ServerSession, offered, policy, shared, standing, trajectory};
use crate::{ServerState, session::SessionHandle};

const MAX_ARTIFACT_BYTES: usize = 256 * 1024;
const MAX_COMMENTS: usize = 64;
const MAX_ARTIFACT_URIS: usize = 32;
const MAX_COMMENT_CHARS: usize = 4_000;
const MAX_PROMPT_CHARS: usize = 4_000;

const APPROVAL_APPROVED_WIRE: &str = "ARTIFACT_APPROVAL_STATUS_APPROVED";
const APPROVAL_REQUESTED_CHANGES_WIRE: &str = "ARTIFACT_APPROVAL_STATUS_REQUESTED_CHANGES";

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
            "Native artifact review is currently supported only for Antigravity server sessions."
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
        "session.artifacts.list" => {
            let p: ListSessionArtifactsParams = parse_params(params)?;
            let session = antigravity_session(state, &p.session_id).await?;
            let response = session
                .list_artifacts(p.include_content)
                .await
                .map_err(|e| (-32000, e))?;
            serde_json::to_value(response).map_err(|e| (-32000, e.to_string()))
        }
        "session.artifacts.read" => {
            let p: ReadSessionArtifactParams = parse_params(params)?;
            let session = antigravity_session(state, &p.session_id).await?;
            let response = session
                .read_artifact(&p.uri)
                .await
                .map_err(|e| (-32000, e))?;
            serde_json::to_value(response).map_err(|e| (-32000, e.to_string()))
        }
        "session.artifacts.review" => {
            let p: SubmitArtifactReviewParams = parse_params(params)?;
            let session = antigravity_session(state, &p.session_id).await?;
            let response = session
                .submit_artifact_review(p)
                .await
                .map_err(|e| (-32000, e))?;
            serde_json::to_value(response).map_err(|e| (-32000, e.to_string()))
        }
        _ => Err((-32601, format!("Unknown method: {method}"))),
    }
}

fn infer_kind(proto_type: Option<&str>, name: &str) -> SessionArtifactKind {
    match proto_type {
        Some("ARTIFACT_TYPE_IMPLEMENTATION_PLAN") => {
            return SessionArtifactKind::ImplementationPlan;
        }
        Some("ARTIFACT_TYPE_WALKTHROUGH") => return SessionArtifactKind::Walkthrough,
        Some("ARTIFACT_TYPE_TASK") => return SessionArtifactKind::Task,
        _ => {}
    }
    let lower = name.to_ascii_lowercase();
    if lower.contains("plan") {
        SessionArtifactKind::ImplementationPlan
    } else if lower.contains("walkthrough") {
        SessionArtifactKind::Walkthrough
    } else if lower.contains("task") {
        SessionArtifactKind::Task
    } else if lower.ends_with(".diff") || lower.ends_with(".patch") || lower.contains("diff") {
        SessionArtifactKind::Diff
    } else {
        SessionArtifactKind::Other
    }
}

fn approval_status_wire(decision: ArtifactReviewDecision) -> Option<&'static str> {
    match decision {
        ArtifactReviewDecision::Approve => Some(APPROVAL_APPROVED_WIRE),
        ArtifactReviewDecision::RequestChanges => Some(APPROVAL_REQUESTED_CHANGES_WIRE),
        ArtifactReviewDecision::CommentOnly => None,
    }
}

fn filename_from_path(path: &Path) -> String {
    path.file_name()
        .and_then(|s| s.to_str())
        .map(str::to_owned)
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn read_bounded_utf8(path: &Path) -> Result<(String, u32, bool), String> {
    let mut file = fs::File::open(path).map_err(|e| format!("Cannot read artifact: {e}"))?;
    let mut buf = Vec::new();
    file.by_ref()
        .take((MAX_ARTIFACT_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Cannot read artifact: {e}"))?;
    let truncated = buf.len() > MAX_ARTIFACT_BYTES;
    if truncated {
        buf.truncate(MAX_ARTIFACT_BYTES);
    }
    let text = match String::from_utf8(buf) {
        Ok(s) => s,
        Err(err) if truncated => {
            let valid = err.utf8_error().valid_up_to();
            String::from_utf8_lossy(&err.into_bytes()[..valid]).into_owned()
        }
        Err(_) => return Err("Artifact is not UTF-8 text".into()),
    };
    let line_count = count_lines(&text);
    Ok((text, line_count, truncated))
}

fn count_lines(text: &str) -> u32 {
    if text.is_empty() {
        0
    } else {
        text.lines().count().min(u32::MAX as usize) as u32
    }
}

fn resolve_artifact_uri(uri: &str, brain_folder: &Path) -> Result<PathBuf, String> {
    let raw_path = policy::uri_path(uri)
        .ok_or_else(|| format!("Artifact URI must be a valid file:// URI: {uri}"))?;
    let candidate = PathBuf::from(raw_path);
    super::super::artifacts::resolve(&candidate, brain_folder).ok_or_else(|| {
        "Artifact URI must point to a plain file inside this conversation's artifact folder."
            .to_owned()
    })
}

fn read_companion_metadata(file_path: &Path) -> Option<Value> {
    let file_name = file_path.file_name()?.to_str()?;
    let meta_path = file_path.with_file_name(format!("{file_name}.metadata.json"));
    let meta = fs::symlink_metadata(&meta_path).ok()?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return None;
    }
    serde_json::from_slice(&fs::read(meta_path).ok()?).ok()
}

fn extract_step_artifact_uri(step: &Value) -> Option<String> {
    for ptr in [
        "/codeAction/actionSpec/createFile/path/absoluteUri",
        "/codeAction/actionSpec/editFile/path/absoluteUri",
        "/codeAction/actionResult/edit/absoluteUri",
        "/codeAction/actionResult/path/absoluteUri",
    ] {
        if let Some(uri) = step.pointer(ptr).and_then(Value::as_str)
            && uri.starts_with("file://")
        {
            return Some(uri.to_owned());
        }
    }
    None
}

fn collect_artifacts(
    traj: Option<&Value>,
    brain_folder: &Path,
    include_content: bool,
) -> Vec<SessionArtifact> {
    let mut by_uri: BTreeMap<String, SessionArtifact> = BTreeMap::new();

    // 1. Collect artifacts reported by trajectory codeAction steps.
    if let Some(steps) = traj
        .and_then(|v| v.pointer("/trajectory/steps"))
        .and_then(Value::as_array)
    {
        for (idx, step) in steps.iter().enumerate() {
            let Some(action) = step.get("codeAction") else {
                continue;
            };
            if action.get("isArtifactFile") != Some(&Value::Bool(true)) {
                continue;
            }
            if action.pointer("/artifactMetadata/userFacing") == Some(&Value::Bool(false)) {
                continue;
            }
            let Some(uri) = extract_step_artifact_uri(step) else {
                continue;
            };
            let Ok(resolved) = resolve_artifact_uri(&uri, brain_folder) else {
                continue;
            };
            let Ok(canonical_uri) = policy::file_uri(&resolved.to_string_lossy()) else {
                continue;
            };
            let name = filename_from_path(&resolved);
            let meta = action.get("artifactMetadata");
            let kind = infer_kind(
                meta.and_then(|m| m.get("artifactType"))
                    .and_then(Value::as_str),
                &name,
            );
            let summary = meta
                .and_then(|m| m.get("summary"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let request_feedback = meta
                .and_then(|m| m.get("requestFeedback"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let updated_at = meta
                .and_then(|m| m.get("updatedAt"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let (content, line_count, truncated) = match read_bounded_utf8(&resolved) {
                Ok((text, lines, trunc)) => {
                    if include_content {
                        (Some(text), Some(lines), trunc)
                    } else {
                        (None, Some(lines), trunc)
                    }
                }
                Err(_) => (None, None, false),
            };
            by_uri.insert(
                canonical_uri.clone(),
                SessionArtifact {
                    uri: canonical_uri,
                    name,
                    kind,
                    summary,
                    request_feedback,
                    updated_at,
                    step_index: Some(idx as u32),
                    content,
                    line_count,
                    truncated,
                },
            );
        }
    }

    // 2. Discover any plain user-facing files in `brain/<cascadeId>/` (including
    //    artifacts whose step was compacted or written directly into brain/).
    if let Ok(entries) = fs::read_dir(brain_folder) {
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(name_str) = file_name.to_str() else {
                continue;
            };
            if name_str.starts_with('.')
                || name_str.ends_with(".metadata.json")
                || name_str == "scratch"
            {
                continue;
            }
            let path = entry.path();
            if super::super::artifacts::resolve(&path, brain_folder).is_none() {
                continue;
            }
            let Ok(canonical_uri) = policy::file_uri(&path.to_string_lossy()) else {
                continue;
            };
            let companion = read_companion_metadata(&path);
            if companion
                .as_ref()
                .and_then(|m| m.get("userFacing"))
                .and_then(Value::as_bool)
                == Some(false)
            {
                continue;
            }
            if by_uri.contains_key(&canonical_uri) {
                continue;
            }
            let kind = infer_kind(
                companion
                    .as_ref()
                    .and_then(|m| m.get("artifactType"))
                    .and_then(Value::as_str),
                name_str,
            );
            let summary = companion
                .as_ref()
                .and_then(|m| m.get("summary"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let request_feedback = companion
                .as_ref()
                .and_then(|m| m.get("requestFeedback"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let updated_at = companion
                .as_ref()
                .and_then(|m| m.get("updatedAt"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let (content, line_count, truncated) = match read_bounded_utf8(&path) {
                Ok((text, lines, trunc)) => {
                    if include_content {
                        (Some(text), Some(lines), trunc)
                    } else {
                        (None, Some(lines), trunc)
                    }
                }
                Err(_) => (None, None, false),
            };
            by_uri.insert(
                canonical_uri.clone(),
                SessionArtifact {
                    uri: canonical_uri,
                    name: name_str.to_owned(),
                    kind,
                    summary,
                    request_feedback,
                    updated_at,
                    step_index: None,
                    content,
                    line_count,
                    truncated,
                },
            );
        }
    }

    let mut out: Vec<SessionArtifact> = by_uri.into_values().collect();
    out.sort_by(|a, b| a.step_index.cmp(&b.step_index).then(a.name.cmp(&b.name)));
    out
}

/// Build the native 2.34.0 `ArtifactComment` JSON list from Synchord review
/// parameters, resolving each URI inside `brain_folder` and populating exact
/// line-selection text + surrounding context lines.
fn build_native_artifact_comments(
    params: &SubmitArtifactReviewParams,
    brain_folder: &Path,
) -> Result<(Vec<Value>, String), String> {
    if params.comments.len() > MAX_COMMENTS {
        return Err(format!(
            "At most {MAX_COMMENTS} artifact comments per review."
        ));
    }
    if params.artifact_uris.len() > MAX_ARTIFACT_URIS {
        return Err(format!(
            "At most {MAX_ARTIFACT_URIS} artifact URIs per review."
        ));
    }
    let extra_prompt = params.prompt.as_deref().map(str::trim).unwrap_or_default();
    if extra_prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(format!(
            "Review note exceeds {MAX_PROMPT_CHARS} characters."
        ));
    }
    if params.comments.is_empty() && params.artifact_uris.is_empty() {
        return Err("Provide at least one artifact URI or line comment to submit a review.".into());
    }

    let mut native_comments = Vec::new();
    let mut covered_uris = HashSet::new();
    let mut names = Vec::new();
    let mut seen_names = HashSet::new();

    for entry in &params.comments {
        let resolved = resolve_artifact_uri(&entry.artifact_uri, brain_folder)?;
        let canonical_uri = policy::file_uri(&resolved.to_string_lossy())?;
        let name = filename_from_path(&resolved);
        if seen_names.insert(name.clone()) {
            names.push(name.clone());
        }
        let comment_text = entry.comment.trim();
        if comment_text.chars().count() > MAX_COMMENT_CHARS {
            return Err(format!(
                "Comment on {name} exceeds {MAX_COMMENT_CHARS} characters."
            ));
        }
        let effective_decision = entry.decision.unwrap_or(params.decision);
        if entry.start_line.is_some() && comment_text.is_empty() {
            return Err(format!("Line comment on {name} cannot be empty."));
        }
        if effective_decision == ArtifactReviewDecision::CommentOnly && comment_text.is_empty() {
            return Err(format!("Comment on {name} cannot be empty."));
        }

        let mut obj = Map::new();
        obj.insert(
            "artifactUri".to_owned(),
            Value::String(canonical_uri.clone()),
        );
        obj.insert("pageTitle".to_owned(), Value::String(name.clone()));
        obj.insert("comment".to_owned(), Value::String(comment_text.to_owned()));
        if let Some(status) = approval_status_wire(effective_decision) {
            obj.insert(
                "approvalStatus".to_owned(),
                Value::String(status.to_owned()),
            );
        }

        if let Some(start_line) = entry.start_line {
            let end_line = entry.end_line.unwrap_or(start_line);
            if start_line == 0 || end_line < start_line {
                return Err(format!(
                    "Invalid line range {start_line}..={end_line} on {name}."
                ));
            }
            let (text, line_count, _) = read_bounded_utf8(&resolved)?;
            if line_count == 0 || end_line > line_count {
                return Err(format!(
                    "Line range {start_line}..={end_line} is out of bounds for {name} ({line_count} lines)."
                ));
            }
            let lines: Vec<&str> = text.lines().collect();
            let extracted = lines[(start_line - 1) as usize..end_line as usize].join("\n");
            let content = entry
                .selected_text
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&extracted);
            let mut selection = Map::new();
            selection.insert("content".to_owned(), Value::String(content.to_owned()));
            selection.insert("startLine".to_owned(), json!(start_line));
            selection.insert("endLine".to_owned(), json!(end_line));
            if start_line > 1
                && let Some(before) = lines.get((start_line - 2) as usize)
            {
                selection.insert("beforeText".to_owned(), Value::String((*before).to_owned()));
            }
            if let Some(after) = lines.get(end_line as usize) {
                selection.insert("afterText".to_owned(), Value::String((*after).to_owned()));
            }
            obj.insert(
                "selections".to_owned(),
                json!({ "selections": [{ "textSelection": Value::Object(selection) }] }),
            );
        } else {
            obj.insert("fullFile".to_owned(), json!({}));
        }

        covered_uris.insert(canonical_uri);
        native_comments.push(Value::Object(obj));
    }

    for uri in &params.artifact_uris {
        let resolved = resolve_artifact_uri(uri, brain_folder)?;
        let canonical_uri = policy::file_uri(&resolved.to_string_lossy())?;
        if covered_uris.contains(&canonical_uri) {
            continue;
        }
        let name = filename_from_path(&resolved);
        if seen_names.insert(name.clone()) {
            names.push(name.clone());
        }
        let Some(status) = approval_status_wire(params.decision) else {
            return Err(format!(
                "comment_only review for {name} requires at least one comment."
            ));
        };
        covered_uris.insert(canonical_uri.clone());
        native_comments.push(json!({
            "artifactUri": canonical_uri,
            "fullFile": {},
            "comment": "",
            "approvalStatus": status,
            "pageTitle": name,
        }));
    }

    let action_verb = match params.decision {
        ArtifactReviewDecision::Approve => "Approved",
        ArtifactReviewDecision::RequestChanges => "Requested changes on",
        ArtifactReviewDecision::CommentOnly => "Commented on",
    };
    let target_summary = if names.is_empty() {
        "artifacts".to_owned()
    } else {
        names.join(", ")
    };
    let display = if params.comments.is_empty() {
        if extra_prompt.is_empty() {
            format!("{action_verb} {target_summary}")
        } else {
            format!("{action_verb} {target_summary}: {extra_prompt}")
        }
    } else {
        let noun = if params.comments.len() == 1 {
            "comment"
        } else {
            "comments"
        };
        if extra_prompt.is_empty() {
            format!(
                "{action_verb} {target_summary} ({} {noun})",
                params.comments.len()
            )
        } else {
            format!(
                "{action_verb} {target_summary} ({} {noun}): {extra_prompt}",
                params.comments.len()
            )
        }
    };

    Ok((native_comments, display))
}

impl ServerSession {
    pub(crate) async fn list_artifacts(
        &self,
        include_content: bool,
    ) -> Result<ListSessionArtifactsResponse, String> {
        let client = shared().client().await?;
        let traj = trajectory(&client, &self.native_id).await.ok();
        let brain = shared().conversation_folder(&self.native_id);
        let artifacts = collect_artifacts(traj.as_ref(), &brain, include_content);
        let review_policy = settings::artifact_review_policy(&client).await;
        Ok(ListSessionArtifactsResponse {
            artifacts,
            review_policy,
        })
    }

    pub(crate) async fn read_artifact(
        &self,
        uri: &str,
    ) -> Result<ReadSessionArtifactResponse, String> {
        let brain = shared().conversation_folder(&self.native_id);
        let resolved = resolve_artifact_uri(uri, &brain)?;
        let canonical_uri = policy::file_uri(&resolved.to_string_lossy())?;
        let name = filename_from_path(&resolved);
        let (content, line_count, truncated) = read_bounded_utf8(&resolved)?;

        let mut artifact = SessionArtifact {
            uri: canonical_uri.clone(),
            name: name.clone(),
            kind: infer_kind(None, &name),
            summary: None,
            request_feedback: false,
            updated_at: None,
            step_index: None,
            content: Some(content),
            line_count: Some(line_count),
            truncated,
        };

        if let Some(companion) = read_companion_metadata(&resolved) {
            artifact.kind =
                infer_kind(companion.get("artifactType").and_then(Value::as_str), &name);
            artifact.summary = companion
                .get("summary")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            artifact.request_feedback = companion
                .get("requestFeedback")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            artifact.updated_at = companion
                .get("updatedAt")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }

        Ok(ReadSessionArtifactResponse { artifact })
    }

    pub(crate) async fn submit_artifact_review(
        &self,
        params: SubmitArtifactReviewParams,
    ) -> Result<SubmitArtifactReviewResponse, String> {
        if self.side_parent.is_some() {
            return Err("Review artifacts in the main conversation.".into());
        }
        let _operation = self.operation.lock().await;
        if self.active.lock().await.is_some() || self.local_turn.lock().await.is_some() {
            return Err(
                "Wait for the current turn to finish before submitting artifact review.".into(),
            );
        }
        let brain = shared().conversation_folder(&self.native_id);
        let (artifact_comments, display_prompt) = build_native_artifact_comments(&params, &brain)?;
        let comment_count = artifact_comments.len() as u32;

        let client = shared().client().await?;
        let (start, idle) = standing(&client, &self.native_id).await?;
        if !idle {
            return Err("Antigravity conversation is not idle".into());
        }
        let status = offered(&client).await?;
        let (mut cascade_config, custom_spec) = self.build_turn_request_configs(&status).await?;
        let turn_settings = settings::turn_settings(&client).await;
        if turn_settings.use_ai_credits {
            cascade_config["plannerConfig"]["useAiCredits"] = json!(true);
        }
        if let Some(review_mode) = turn_settings.artifact_review_mode {
            cascade_config["plannerConfig"]["toolConfig"]["notifyUser"]["artifactReviewMode"] =
                json!(review_mode);
        }

        let items = match params
            .prompt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(note) => vec![json!({ "text": note })],
            None => Vec::new(),
        };

        let id = TurnId::new();
        {
            let mut anchors = self.anchors.lock().await;
            anchors.turns.push(Anchor {
                turn_id: id.clone(),
                step_index: start,
            });
            let session_id = self.snapshot.lock().await.session_id.clone();
            if let Err(error) = anchors.save(self.journal.root(), &session_id) {
                anchors.turns.pop();
                return Err(error);
            }
        }
        *self.active.lock().await = Some(Active {
            id: id.clone(),
            start,
            continued: false,
            is_compact: false,
            checkpoint: None,
            seen_running: false,
            cancelled: false,
            protocol_failed: false,
            termination: None,
            projection: self.projection(),
        });
        self.inputs.begin(id.clone()).await;
        self.interactions.lock().await.seen.clear();
        self.emit(
            Some(id.clone()),
            SessionEventKind::TurnStarted {
                prompt: display_prompt,
                attachments: Vec::new(),
                mentions: Vec::new(),
                skill: None,
                origin: None,
            },
        )
        .await;

        let mut request = json!({
            "cascadeId": &*self.native_id,
            "items": items,
            "artifactComments": artifact_comments,
            "cascadeConfig": cascade_config,
        });
        if let Some(spec) = custom_spec {
            request["customAgentSpec"] = spec;
        }
        if let Err(error) = client.call("SendUserCascadeMessage", &request).await {
            self.fail(&id, error.clone()).await;
            return Err(error);
        }
        Ok(SubmitArtifactReviewResponse {
            turn_id: id,
            comment_count,
        })
    }
}

#[cfg(test)]
mod tests {
    use synchord_protocol::ArtifactLineComment;

    use super::*;

    #[test]
    fn builds_line_selection_and_full_file_native_artifact_comments() {
        let dir = tempfile::tempdir().unwrap();
        let brain = dir.path().join("brain");
        fs::create_dir_all(&brain).unwrap();
        let plan = brain.join("plan.md");
        fs::write(&plan, "# Plan\n1. Step ALPHA\n2. Step OMEGA\n").unwrap();
        let walk = brain.join("walkthrough.md");
        fs::write(&walk, "# Walkthrough\nDone.\n").unwrap();
        let plan_uri = policy::file_uri(&plan.to_string_lossy()).unwrap();
        let walk_uri = policy::file_uri(&walk.to_string_lossy()).unwrap();

        let params = SubmitArtifactReviewParams {
            session_id: synchord_protocol::SessionId::new(),
            decision: ArtifactReviewDecision::RequestChanges,
            artifact_uris: vec![plan_uri.clone(), walk_uri.clone()],
            comments: vec![ArtifactLineComment {
                artifact_uri: plan_uri.clone(),
                start_line: Some(2),
                end_line: Some(2),
                selected_text: None,
                comment: "Rename ALPHA to BETA".into(),
                decision: None,
            }],
            prompt: Some("Please apply.".into()),
        };

        let (native, display) = build_native_artifact_comments(&params, &brain).unwrap();
        assert_eq!(native.len(), 2);
        assert_eq!(native[0]["artifactUri"], plan_uri);
        assert_eq!(
            native[0]["approvalStatus"],
            "ARTIFACT_APPROVAL_STATUS_REQUESTED_CHANGES"
        );
        let sel = &native[0]["selections"]["selections"][0]["textSelection"];
        assert_eq!(sel["content"], "1. Step ALPHA");
        assert_eq!(sel["startLine"], 2);
        assert_eq!(sel["endLine"], 2);
        assert_eq!(sel["beforeText"], "# Plan");
        assert_eq!(sel["afterText"], "2. Step OMEGA");

        assert_eq!(native[1]["artifactUri"], walk_uri);
        assert_eq!(native[1]["fullFile"], json!({}));
        assert_eq!(
            native[1]["approvalStatus"],
            "ARTIFACT_APPROVAL_STATUS_REQUESTED_CHANGES"
        );
        assert!(display.contains("Requested changes on plan.md, walkthrough.md (1 comment)"));
    }

    #[test]
    fn rejects_out_of_bounds_lines_and_uris_outside_brain_folder() {
        let dir = tempfile::tempdir().unwrap();
        let brain = dir.path().join("brain");
        fs::create_dir_all(&brain).unwrap();
        let plan = brain.join("plan.md");
        fs::write(&plan, "line 1\nline 2\n").unwrap();
        let outside = dir.path().join("secret.md");
        fs::write(&outside, "outside").unwrap();

        let outside_params = SubmitArtifactReviewParams {
            session_id: synchord_protocol::SessionId::new(),
            decision: ArtifactReviewDecision::Approve,
            artifact_uris: vec![policy::file_uri(&outside.to_string_lossy()).unwrap()],
            comments: Vec::new(),
            prompt: None,
        };
        assert!(build_native_artifact_comments(&outside_params, &brain).is_err());

        let oob_params = SubmitArtifactReviewParams {
            session_id: synchord_protocol::SessionId::new(),
            decision: ArtifactReviewDecision::RequestChanges,
            artifact_uris: Vec::new(),
            comments: vec![ArtifactLineComment {
                artifact_uri: policy::file_uri(&plan.to_string_lossy()).unwrap(),
                start_line: Some(5),
                end_line: Some(5),
                selected_text: None,
                comment: "Too far".into(),
                decision: None,
            }],
            prompt: None,
        };
        assert!(
            build_native_artifact_comments(&oob_params, &brain)
                .unwrap_err()
                .contains("out of bounds")
        );
    }

    #[test]
    fn collects_step_and_brain_artifacts_with_companion_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let brain = dir.path().join("brain");
        fs::create_dir_all(&brain).unwrap();
        let plan = brain.join("plan.md");
        fs::write(&plan, "# Plan\nA\nB\n").unwrap();
        let hidden = brain.join("internal.md");
        fs::write(&hidden, "hidden").unwrap();
        fs::write(
            brain.join("internal.md.metadata.json"),
            r#"{"userFacing": false}"#,
        )
        .unwrap();
        let plan_uri = policy::file_uri(&plan.to_string_lossy()).unwrap();
        let traj = json!({
            "trajectory": {
                "steps": [{
                    "type": "CORTEX_STEP_TYPE_CODE_ACTION",
                    "codeAction": {
                        "isArtifactFile": true,
                        "actionSpec": {"createFile": {"path": {"absoluteUri": plan_uri}}},
                        "artifactMetadata": {
                            "artifactType": "ARTIFACT_TYPE_IMPLEMENTATION_PLAN",
                            "summary": "Core plan",
                            "requestFeedback": true,
                            "userFacing": true
                        }
                    }
                }]
            }
        });
        let found = collect_artifacts(Some(&traj), &brain, true);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "plan.md");
        assert_eq!(found[0].kind, SessionArtifactKind::ImplementationPlan);
        assert_eq!(found[0].summary.as_deref(), Some("Core plan"));
        assert!(found[0].request_feedback);
        assert_eq!(found[0].line_count, Some(3));
        assert_eq!(found[0].content.as_deref(), Some("# Plan\nA\nB\n"));
    }
}
