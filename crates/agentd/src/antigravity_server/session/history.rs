//! Fork and rewind use durable step coordinates, never text matching.
use super::{ServerSession, config, idle, policy, resolve_model, shared, trajectory};
use crate::session::{ForkCut, NativeFork};
use serde_json::{Value, json};
use synchord_protocol::{
    RewindConversationResponse, RewindFilesResponse, SessionEventKind, TurnId, TurnStatus,
};

const MAX_REVERT_FILES: usize = 512;

struct RewindTarget {
    prompt: String,
    start: u32,
    before: i32,
    current_len: u32,
    position: Option<usize>,
    model: String,
    session_id: synchord_protocol::SessionId,
}

impl ServerSession {
    /// Loading a trajectory after restart does not initialize native run state.
    /// StartCascade on that *same* existing UUID does, without generating a turn.
    async fn idle_history(&self, client: &super::Client, model: &str) -> Result<Value, String> {
        let before = trajectory(client, &self.native_id).await?;
        if !idle(&before) {
            return Err("Wait for the Antigravity invocation to finish".into());
        }
        let directories = self.directories.lock().await.clone();
        policy::resume_with_directories(
            client,
            &self.native_id,
            &self.workspace,
            &directories,
            &self.mode.lock().await,
            &before,
        )
        .await?;
        let result = client
            .call(
                "StartCascade",
                &json!({"cascadeId":&*self.native_id,
            "projectEnvConfig":{"projectId":&*self.native_id,"defaultProjectEnvironment":{}},
            "source":"CORTEX_TRAJECTORY_SOURCE_CASCADE_CLIENT","requestedModel":model}),
            )
            .await;
        // Normal loaded cascades report "already exists" here, while an
        // uninitialized clone needs this call. In either case admit only the
        // unchanged original history and project, then let the requested
        // history operation report its own error.
        if result
            .as_ref()
            .is_ok_and(|result| result["cascadeId"].as_str() != Some(&self.native_id))
        {
            return Err("Antigravity did not initialize the original conversation".into());
        }
        let after = trajectory(client, &self.native_id).await?;
        if !idle(&after)
            || length(&before)? != length(&after)?
            || !same_prefix(&before, &after, length(&before)? as usize)
            || after.pointer("/trajectory/metadata/projectId")
                != before.pointer("/trajectory/metadata/projectId")
        {
            return Err("Antigravity history changed while it was initialized".into());
        }
        Ok(after)
    }

    pub(crate) async fn fork(&self, cut: ForkCut<'_>) -> Result<NativeFork, String> {
        if self.side_parent.is_some() {
            return Err("Antigravity side conversations cannot be forked.".into());
        }
        let _operation = self.operation.lock().await;
        self.require_idle().await?;
        let client = shared().client().await?;
        let status = client.call("GetUserStatus", &json!({})).await?;
        let model = resolve_model(&status, &self.effective_plan_label().await)?;
        let current = self.idle_history(&client, &model).await?;
        let snapshot = self.snapshot().await;
        let events = crate::event_journal::EventJournal::read_passive_all(
            self.journal.root(),
            &snapshot.session_id,
        )
        .map_err(|e| e.to_string())?
        .events;
        let held = crate::session::held_turns(&events);
        let selected = match cut {
            ForkCut::Whole => held.iter().rev().find(|t| !t.answered_by_synchord()),
            ForkCut::Through { turns, .. } => {
                turns.iter().rev().find(|t| !t.answered_by_synchord())
            }
        }
        .map(|t| &t.id)
        .ok_or("Send and complete a turn before forking Antigravity")?;
        if !snapshot
            .turns
            .iter()
            .any(|t| &t.turn_id == selected && t.status == TurnStatus::Completed)
        {
            return Err("Antigravity forks require a successfully completed turn boundary".into());
        }
        let anchors = self.anchors.lock().await.clone();
        let position = anchors
            .turns
            .iter()
            .position(|a| &a.turn_id == selected)
            .ok_or("This message has no saved Antigravity step boundary")?;
        let end = anchors
            .turns
            .get(position + 1)
            .map(|a| a.step_index)
            .unwrap_or(length(&current)?);
        let last = end
            .checked_sub(1)
            .filter(|last| *last >= anchors.turns[position].step_index)
            .ok_or("Antigravity has no completed history at this boundary")?;
        let last =
            i32::try_from(last).map_err(|_| "Antigravity fork boundary exceeds its index limit")?;
        let workspace = policy::file_uri(self.workspace.as_str())?;
        let result = client
            .call(
                "ForkConversation",
                &json!({"sourceCascadeId":&*self.native_id,"forkAtStepIndex":last,
                "targetForkWorkspace":"FORK_TARGET_CURRENT_WORKSPACE","sourceWorkspaceUris":[workspace.as_str()]}),
            )
            .await
            .map_err(|error| fork_error(&current, &anchors, last as usize, error))?;
        let staged = result["newCascadeId"]
            .as_str()
            .filter(|id| *id != &*self.native_id && uuid::Uuid::parse_str(id).is_ok())
            .ok_or("Antigravity returned an invalid fork identity")?;
        if result["forkedAtStepIndex"].as_i64().unwrap_or(0) != i64::from(last)
            || result["newWorkspaceUri"]
                .as_str()
                .is_some_and(|uri| uri != workspace.as_str())
        {
            return Err(
                "Antigravity fork did not retain the requested workspace and boundary".into(),
            );
        }
        // Native ForkConversation inherits the parent's project. The desktop's
        // StartCascade base-trajectory clone gives the same fork history a new
        // UUID and private project, so a child's mode cannot change its parent.
        let id = uuid::Uuid::new_v4().to_string();
        let mode = self.mode.lock().await.clone();
        let directories = self.directories.lock().await.clone();
        let agent_script = super::super::agents::trajectory_agent_item(&current);
        let cloned = async {
            policy::create_with_directories(&client, &id, &self.workspace, &directories, &mode)
                .await?;
            let mut start_body = json!({
                "cascadeId": id,
                "baseTrajectoryIdentifier": {"cascadeId": staged},
                "projectEnvConfig": {"projectId": id, "defaultProjectEnvironment": {}},
                "source": "CORTEX_TRAJECTORY_SOURCE_CASCADE_CLIENT",
                "requestedModel": model,
            });
            if let Some(item) = &agent_script {
                start_body["agentScriptItem"] = item.clone();
            }
            let created = client.call("StartCascade", &start_body).await?;
            if created["cascadeId"].as_str() != Some(&id) {
                return Err("Antigravity fork clone returned a different identity".to_owned());
            }
            let child = trajectory(&client, &id).await?;
            policy::resume_with_directories(
                &client,
                &id,
                &self.workspace,
                &directories,
                &mode,
                &child,
            )
            .await?;
            if self.is_custom_orchestrator_active().await {
                super::super::orchestrator::set_plan_execute_annotation(&client, &id, true).await?;
            }
            if !idle(&child) || !same_prefix(&current, &child, last as usize + 1) {
                return Err("Antigravity did not preserve the requested fork history".into());
            }
            let from = shared().conversation_folder(&self.native_id);
            let to = shared().conversation_folder(&id);
            let usage_from = Self::history_snapshot_path(&self.native_id)?;
            let usage_to = Self::history_snapshot_path(&id)?;
            tokio::task::spawn_blocking(move || {
                super::super::artifacts::copy(&from, &to)?;
                crate::usage_stats::record_antigravity_copy(&usage_from, &usage_to)
            })
            .await
            .map_err(|e| e.to_string())??;
            Ok(())
        }
        .await;
        // The clone has independent stored steps. Remove only our unpublished
        // staging fork; never the source or the final child identity.
        let _ = client
            .call("DeleteCascadeTrajectory", &json!({"cascadeId":staged}))
            .await;
        if let Err(error) = cloned {
            // A child that was never published leaves nothing behind either.
            super::discard(&client, &id).await;
            return Err(error);
        }
        // No decision or persisted exact-action grant crosses the new identity.
        let state = anchors.fork(&id, last as u32);
        Ok(NativeFork {
            native_session_id: id,
            pending: None,
            state: Some(Box::new(state)),
        })
    }

    async fn rewind_target(
        &self,
        client: &super::Client,
        turn: &TurnId,
    ) -> Result<RewindTarget, String> {
        let snapshot = self.snapshot().await;
        let position = snapshot
            .turns
            .iter()
            .position(|t| &t.turn_id == turn)
            .map(|i| i + 1);
        let events = crate::event_journal::EventJournal::read_passive_all(
            self.journal.root(),
            &snapshot.session_id,
        )
        .map_err(|e| e.to_string())?
        .events;
        let held = crate::session::held_turns(&events);
        let from = held
            .iter()
            .position(|t| &t.id == turn)
            .ok_or("That message is no longer in this conversation's context")?;
        let prompt = events
            .iter()
            .find_map(|e| match &e.event {
                SessionEventKind::TurnStarted { prompt, .. }
                    if e.turn_id.as_ref() == Some(turn) =>
                {
                    Some(prompt.clone())
                }
                _ => None,
            })
            .ok_or("That message is not part of this conversation")?;
        let anchor_turn = held[from..]
            .iter()
            .find(|t| !t.answered_by_synchord())
            .map(|t| &t.id);
        let anchor_start = match anchor_turn {
            Some(target) => Some(
                self.anchors
                    .lock()
                    .await
                    .turns
                    .iter()
                    .find(|a| &a.turn_id == target)
                    .map(|a| a.step_index)
                    .ok_or("This message has no saved Antigravity step boundary")?,
            ),
            None => None,
        };
        let status = client.call("GetUserStatus", &json!({})).await?;
        let model = resolve_model(&status, &self.effective_plan_label().await)?;
        let current = self.idle_history(client, &model).await?;
        let current_len = length(&current)?;
        let start = anchor_start.unwrap_or(current_len);
        let before = i32::try_from(start)
            .map_err(|_| "Antigravity rewind boundary exceeds its index limit")?
            - 1;
        if start > current_len {
            return Err("This message is not in Antigravity's current history".into());
        }
        Ok(RewindTarget {
            prompt,
            start,
            before,
            current_len,
            position,
            model,
            session_id: snapshot.session_id,
        })
    }

    pub(crate) async fn rewind_files(
        &self,
        turn: &TurnId,
        dry_run: bool,
    ) -> Result<RewindFilesResponse, String> {
        if self.side_parent.is_some() {
            return Err("Antigravity side conversations cannot be rewound.".into());
        }
        if !dry_run {
            return Err(
                "Antigravity restores files only together with rewinding the conversation.".into(),
            );
        }
        let _operation = self.operation.lock().await;
        self.require_idle().await?;
        let client = shared().client().await?;
        let target = self.rewind_target(&client, turn).await?;
        if target.start == target.current_len {
            return Ok(RewindFilesResponse {
                required_workspace_path: None,
                can_rewind: true,
                error: None,
                files_changed: Vec::new(),
                insertions: Some(0),
                deletions: Some(0),
                changed_outside: Vec::new(),
                skipped: None,
                with_conversation_only: true,
            });
        }
        let preview = client
            .call(
                "GetRevertPreview",
                &json!({
                    "cascadeId": &*self.native_id,
                    "stepIndex": target.before,
                    "overrideConfig": config(&target.model),
                }),
            )
            .await?;
        Ok(parse_revert_preview(&preview, self.workspace.as_str()))
    }

    pub(crate) async fn rewind_conversation(
        &self,
        turn: &TurnId,
        restore_files: bool,
    ) -> Result<RewindConversationResponse, String> {
        if self.side_parent.is_some() {
            return Err("Antigravity side conversations cannot be rewound.".into());
        }
        let _operation = self.operation.lock().await;
        self.require_idle().await?;
        let client = shared().client().await?;
        let target = self.rewind_target(&client, turn).await?;
        let mut restored_files = Vec::new();
        if target.start < target.current_len {
            let reply = client
                .call(
                    "RevertToCascadeStep",
                    &json!({
                        "cascadeId": &*self.native_id,
                        "stepIndex": target.before,
                        "overrideConfig": config(&target.model),
                        "conversationOnly": !restore_files,
                    }),
                )
                .await?;
            if restore_files {
                restored_files = parse_reverted_uris(&reply, self.workspace.as_str());
            }
        }
        let after = trajectory(&client, &self.native_id).await?;
        if !idle(&after) || length(&after)? != target.start {
            return Err("Antigravity returned an unexpected rewind boundary".into());
        }
        if let Some(id) = after
            .pointer("/trajectory/trajectoryId")
            .and_then(Value::as_str)
        {
            *self.trajectory_id.lock().await = id.into();
        }
        *self.frontier.lock().await = target.start;
        self.trailing
            .lock()
            .await
            .retain(|turn| turn.end <= target.start);
        let mut anchors = self.anchors.lock().await;
        anchors.turns.retain(|a| a.step_index < target.start);
        let saved = anchors.save(self.journal.root(), &target.session_id);
        drop(anchors);
        self.emit(
            None,
            SessionEventKind::ConversationRewound {
                to_before: turn.clone(),
            },
        )
        .await;
        if restore_files && !restored_files.is_empty() {
            let summary = RewindFilesResponse {
                required_workspace_path: None,
                can_rewind: true,
                error: None,
                files_changed: restored_files.clone(),
                insertions: None,
                deletions: None,
                changed_outside: Vec::new(),
                skipped: None,
                with_conversation_only: true,
            };
            let record_turn = TurnId::new();
            self.emit(
                Some(record_turn.clone()),
                SessionEventKind::TurnStarted {
                    prompt: "/rewind".to_owned(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    skill: None,
                    origin: None,
                },
            )
            .await;
            self.emit(
                Some(record_turn.clone()),
                SessionEventKind::CommandOutput {
                    text: crate::file_rewind::restored(&summary, target.position),
                },
            )
            .await;
            self.emit(
                Some(record_turn),
                SessionEventKind::TurnCompleted {
                    status: TurnStatus::Completed,
                    stop_reason: "client_command".to_owned(),
                },
            )
            .await;
        }
        if let Err(error) = saved {
            self.emit(None,SessionEventKind::Notice { level:synchord_protocol::NoticeLevel::Warning,
                text:format!("The conversation was rewound, but its saved positions could not be updated: {error}") }).await;
        }
        Ok(RewindConversationResponse {
            prefill: Some(target.prompt).filter(|s| !s.trim().is_empty()),
            restored_files,
        })
    }

    async fn require_idle(&self) -> Result<(), String> {
        if self.closing.load(std::sync::atomic::Ordering::Acquire) {
            return Err("Antigravity conversation is closed".into());
        }
        if self.active.lock().await.is_some() || self.local_turn.lock().await.is_some() {
            return Err("Wait for the Antigravity turn to finish".into());
        }
        Ok(())
    }

    pub(crate) async fn steer_turn_with_mentions(
        &self,
        turn: &TurnId,
        input: crate::attachments::NativeTurn,
        mentions: Vec<synchord_protocol::ContextMention>,
    ) -> Result<bool, String> {
        if self.side_parent.is_some() {
            return Err("Antigravity side conversations do not support turn steering.".into());
        }
        let _operation = self.operation.lock().await;
        if self.closing.load(std::sync::atomic::Ordering::Acquire) {
            return Ok(false);
        }
        if input.prompt.trim().is_empty() && input.images.is_empty() {
            return Err("Turn steering requires a message".into());
        }
        if !mentions.is_empty() {
            crate::followups::validate_prompt_with_mentions(
                &input.display_prompt,
                input.skill.is_some(),
            )?;
        }
        let active = self.active.lock().await;
        if !active
            .as_ref()
            .is_some_and(|a| &a.id == turn && !a.cancelled)
        {
            return Ok(false);
        }
        let client = shared().client().await?;
        let current = trajectory(&client, &self.native_id).await?;
        if idle(&current) {
            return Ok(false);
        }
        let status = client.call("GetUserStatus", &json!({})).await?;
        let label = self.effective_plan_label().await;
        if !input.images.is_empty() && !super::takes_images(&status, &label) {
            return Err(format!("{label} does not take pictures"));
        }
        let media: Vec<Value> = input
            .images
            .iter()
            .map(|i| json!({"mimeType":i.media_type,"inlineData":i.data_base64}))
            .collect();
        let (mut items, skill) = self
            .items(&input.prompt, input.skill.as_ref(), true)
            .await?;
        let resolved_mentions = self.resolve_mentions(&client, &mentions).await?;
        if !resolved_mentions.items.is_empty() {
            let mut combined = resolved_mentions.items;
            combined.append(&mut items);
            items = combined;
        }
        let (mut cascade_config, custom_spec) = self.build_turn_request_configs(&status).await?;
        let turn_settings = crate::antigravity_server::settings::turn_settings(&client).await;
        if turn_settings.use_ai_credits {
            cascade_config["plannerConfig"]["useAiCredits"] = json!(true);
        }
        if let Some(review_mode) = turn_settings.artifact_review_mode {
            cascade_config["plannerConfig"]["toolConfig"]["notifyUser"]["artifactReviewMode"] =
                json!(review_mode);
        }
        let delivery_strategy = turn_settings.queued_delivery_strategy;
        let mut request = json!({
            "cascadeId": &*self.native_id,
            "items": items,
            "media": media,
            "cascadeConfig": cascade_config,
            "deliveryStrategy": delivery_strategy,
            "continueAfterInjection": false,
        });
        if let Some(spec) = custom_spec {
            request["customAgentSpec"] = spec;
        }
        client.call("SendUserCascadeMessage", &request).await?;
        self.emit(
            Some(turn.clone()),
            SessionEventKind::TurnSteered {
                prompt: input.display_prompt,
                skill,
                attachments: input.attachments,
                mentions: resolved_mentions.summaries,
            },
        )
        .await;
        drop(active);
        Ok(true)
    }
}

fn length(value: &Value) -> Result<u32, String> {
    let count = if let Some(count) = value.get("numTotalSteps") {
        count.as_u64().ok_or("Invalid Antigravity history length")?
    } else if let Some(steps) = value.pointer("/trajectory/steps") {
        steps
            .as_array()
            .ok_or("Invalid Antigravity history steps")?
            .len() as u64
    } else {
        0
    };
    u32::try_from(count).map_err(|_| "Antigravity history exceeds its index limit".into())
}
fn same_prefix(source: &Value, child: &Value, count: usize) -> bool {
    if count == 0 {
        return true;
    }
    match (
        source
            .pointer("/trajectory/steps")
            .and_then(Value::as_array),
        child.pointer("/trajectory/steps").and_then(Value::as_array),
    ) {
        (Some(source), Some(child)) if source.len() >= count && child.len() >= count => source
            .iter()
            .zip(child)
            .take(count)
            .all(|(a, b)| a["type"] == b["type"] && a.get("userInput") == b.get("userInput")),
        _ => false,
    }
}

fn first_subagent_step(trajectory: &Value, through: usize) -> Option<usize> {
    trajectory
        .pointer("/trajectory/steps")
        .and_then(Value::as_array)?
        .iter()
        .take(through.saturating_add(1))
        .position(|step| {
            step["type"].as_str() == Some("CORTEX_STEP_TYPE_INVOKE_SUBAGENT")
                || step.get("invokeSubagent").is_some()
        })
}

fn fork_error(
    trajectory: &Value,
    anchors: &super::super::anchors::Anchors,
    through: usize,
    error: String,
) -> String {
    let Some(first_subagent) = first_subagent_step(trajectory, through) else {
        return error;
    };
    if anchors
        .turns
        .first()
        .is_some_and(|first| (first.step_index as usize) < first_subagent)
    {
        "Antigravity cannot fork a conversation after a subagent has run. Fork from a message before the subagent, or start a new conversation.".into()
    } else {
        "Antigravity cannot fork a conversation that has run a subagent. Start a new conversation instead.".into()
    }
}

fn relative_uri_path(uri: &str, workspace: &str) -> String {
    let path = policy::uri_path(uri).unwrap_or_else(|| uri.to_owned());
    let trimmed = workspace.trim_end_matches(['/', '\\']);
    for sep in ['/', '\\'] {
        let prefix = format!("{trimmed}{sep}");
        if let Some(rest) = path.strip_prefix(&prefix) {
            return rest.to_owned();
        }
    }
    path
}

fn parse_revert_preview(reply: &Value, workspace: &str) -> RewindFilesResponse {
    let previews = reply
        .get("codeEditPreviews")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut files_changed = Vec::new();
    let mut insertions: u64 = 0;
    let mut deletions: u64 = 0;
    for preview in previews.iter().take(MAX_REVERT_FILES) {
        if let Some(uri) = preview.get("fileUri").and_then(Value::as_str) {
            let path = relative_uri_path(uri, workspace);
            if !files_changed.contains(&path) {
                files_changed.push(path);
            }
        }
        if let Some(lines) = preview.pointer("/diff/lines").and_then(Value::as_array) {
            for line in lines {
                match line.get("type").and_then(Value::as_str) {
                    Some("UNIFIED_DIFF_LINE_TYPE_INSERT") => insertions += 1,
                    Some("UNIFIED_DIFF_LINE_TYPE_DELETE") => deletions += 1,
                    _ => {}
                }
            }
        }
    }
    RewindFilesResponse {
        required_workspace_path: None,
        can_rewind: true,
        error: None,
        files_changed,
        insertions: Some(insertions),
        deletions: Some(deletions),
        changed_outside: Vec::new(),
        skipped: None,
        with_conversation_only: true,
    }
}

fn parse_reverted_uris(reply: &Value, workspace: &str) -> Vec<String> {
    let mut restored = Vec::new();
    for uri in reply
        .pointer("/metadata/revertedUris")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        .take(MAX_REVERT_FILES)
    {
        let path = relative_uri_path(uri, workspace);
        if !restored.contains(&path) {
            restored.push(path);
        }
    }
    restored
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::antigravity_server::anchors::{Anchor, Anchors};

    #[test]
    fn protobuf_json_omits_zero_lengths_and_empty_step_arrays() {
        let empty = json!({"trajectory":{"cascadeId":"owned","trajectoryId":"trajectory"},"status":"CASCADE_RUN_STATUS_IDLE"});
        assert_eq!(length(&empty).unwrap(), 0);
        assert!(length(&json!({"numTotalSteps":-1})).is_err());
        assert!(same_prefix(&empty, &empty, 0));
        assert!(!same_prefix(&empty, &empty, 1));
    }

    #[test]
    fn fork_error_explains_subagent_precondition_and_earlier_turn_option() {
        let trajectory = json!({
            "trajectory": {
                "steps": [
                    {"type": "CORTEX_STEP_TYPE_USER_INPUT"},
                    {"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE"},
                    {"type": "CORTEX_STEP_TYPE_USER_INPUT"},
                    {"type": "CORTEX_STEP_TYPE_INVOKE_SUBAGENT", "invokeSubagent": {}},
                    {"type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE"}
                ]
            }
        });
        let mut two_turns = Anchors::new("cascade-1");
        two_turns.turns.push(Anchor {
            turn_id: TurnId::parse("turn-1").unwrap(),
            step_index: 0,
        });
        two_turns.turns.push(Anchor {
            turn_id: TurnId::parse("turn-2").unwrap(),
            step_index: 2,
        });
        assert_eq!(
            fork_error(
                &trajectory,
                &two_turns,
                1,
                "Antigravity local server returned internal".into()
            ),
            "Antigravity local server returned internal"
        );
        assert_eq!(
            fork_error(
                &trajectory,
                &two_turns,
                4,
                "Antigravity local server returned failed_precondition".into()
            ),
            "Antigravity cannot fork a conversation after a subagent has run. Fork from a message before the subagent, or start a new conversation."
        );

        let mut first_turn_subagent = Anchors::new("cascade-2");
        first_turn_subagent.turns.push(Anchor {
            turn_id: TurnId::parse("turn-2").unwrap(),
            step_index: 3,
        });
        assert_eq!(
            fork_error(
                &trajectory,
                &first_turn_subagent,
                4,
                "Antigravity local server returned internal".into()
            ),
            "Antigravity cannot fork a conversation that has run a subagent. Start a new conversation instead."
        );
    }

    #[test]
    fn revert_preview_and_reverted_uris_normalize_workspace_paths_and_diff_counts() {
        let workspace = if cfg!(windows) {
            r"C:\work\proj"
        } else {
            "/tmp/proj"
        };
        let uri = |rel: &str| {
            if cfg!(windows) {
                format!("file:///C:/work/proj/{rel}")
            } else {
                format!("file:///tmp/proj/{rel}")
            }
        };
        let preview = parse_revert_preview(
            &json!({
                "codeEditPreviews": [
                    {
                        "fileUri": uri("notes.txt"),
                        "actionType": "CODE_REVERT_ACTION_TYPE_MODIFY",
                        "diff": {
                            "lines": [
                                {"text": "v2", "type": "UNIFIED_DIFF_LINE_TYPE_DELETE"},
                                {"text": "v1", "type": "UNIFIED_DIFF_LINE_TYPE_INSERT"},
                                {"text": "same", "type": "UNIFIED_DIFF_LINE_TYPE_UNCHANGED"}
                            ]
                        }
                    },
                    {
                        "fileUri": uri("created.txt"),
                        "actionType": "CODE_REVERT_ACTION_TYPE_DELETE",
                        "diff": {
                            "lines": [
                                {"text": "line1", "type": "UNIFIED_DIFF_LINE_TYPE_DELETE"},
                                {"text": "line2", "type": "UNIFIED_DIFF_LINE_TYPE_DELETE"}
                            ]
                        }
                    }
                ]
            }),
            workspace,
        );
        assert!(preview.can_rewind);
        assert!(preview.with_conversation_only);
        assert_eq!(preview.files_changed, vec!["notes.txt", "created.txt"]);
        assert_eq!(preview.insertions, Some(1));
        assert_eq!(preview.deletions, Some(3));

        let reverted = parse_reverted_uris(
            &json!({
                "metadata": {
                    "revertedUris": [uri("created.txt"), uri("notes.txt"), uri("created.txt")]
                }
            }),
            workspace,
        );
        assert_eq!(reverted, vec!["created.txt", "notes.txt"]);
    }
}
