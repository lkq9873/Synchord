//! Multi-turn saved side conversations (`SIDE_QUESTION`, /btw) over the
//! Antigravity server Connect protocol.
use synchord_protocol::{SessionId, SessionTransport, TurnId, TurnStatus};

use super::*;
use crate::event_journal::{EventJournalError, ReplayPage};

const TRAJECTORY_TYPE_SIDE_QUESTION: &str = "CORTEX_TRAJECTORY_TYPE_SIDE_QUESTION";

impl ServerSession {
    pub(crate) async fn side_replay(
        &self,
        after: u64,
    ) -> Result<(SessionSnapshot, ReplayPage), EventJournalError> {
        let _delivery = self.delivery.lock().await;
        let page = self.journal.read_after(after)?;
        Ok((self.snapshot().await, page))
    }

    pub(crate) async fn open_side(&self, side_id: SessionId) -> Result<Self, String> {
        if self.side_parent.is_some() {
            return Err(
                "Side conversations cannot be opened inside another side conversation.".into(),
            );
        }
        if self.closing.load(Ordering::Acquire) {
            return Err("Antigravity conversation is closed.".into());
        }
        let operation = self.operation.lock().await;
        if self.closing.load(Ordering::Acquire) {
            return Err("Antigravity conversation is closed.".into());
        }
        let client = shared().client().await?;
        let status = offered(&client).await?;
        let requested = self.effective_plan_label().await;
        let native_model = resolve_model(&status, &requested)?;
        let mode = self.mode.lock().await.clone();
        let (_, is_idle) = standing(&client, &self.native_id).await?;
        let running = !is_idle || self.active.lock().await.is_some();
        let base_identifier = if running {
            let boundary = self.completed_fork_boundary(&client).await?;
            json!({
                "forkFrom": {
                    "cascadeId": &*self.native_id,
                    "stepIndex": boundary,
                    "referenceType": "CORTEX_TRAJECTORY_REFERENCE_TYPE_FORK"
                }
            })
        } else {
            json!({ "cascadeId": &*self.native_id })
        };
        let side_native_id = uuid::Uuid::new_v4().to_string();
        let directories = self.directories.lock().await.clone();
        policy::create_with_directories(
            &client,
            &side_native_id,
            &self.workspace,
            &directories,
            &mode,
        )
        .await?;
        let created = client
            .call(
                "StartCascade",
                &json!({
                    "cascadeId": &side_native_id,
                    "trajectoryType": TRAJECTORY_TYPE_SIDE_QUESTION,
                    "baseTrajectoryIdentifier": base_identifier,
                    "projectEnvConfig": {
                        "projectId": &side_native_id,
                        "defaultProjectEnvironment": {}
                    },
                    "source": "CORTEX_TRAJECTORY_SOURCE_CASCADE_CLIENT",
                    "requestedModel": native_model
                }),
            )
            .await;
        match created {
            Ok(result) if result["cascadeId"].as_str() == Some(&side_native_id) => {}
            Ok(_) => {
                discard(&client, &side_native_id).await;
                return Err("Antigravity created a different side conversation identity.".into());
            }
            Err(error) => {
                discard(&client, &side_native_id).await;
                return Err(error);
            }
        }
        drop(operation);

        let traj = match trajectory(&client, &side_native_id).await {
            Ok(traj) => traj,
            Err(error) => {
                discard(&client, &side_native_id).await;
                return Err(error);
            }
        };
        if !idle(&traj)
            || traj
                .pointer("/trajectory/metadata/parentConversationId")
                .and_then(Value::as_str)
                .is_some_and(|p| !p.is_empty())
        {
            discard(&client, &side_native_id).await;
            return Err("Antigravity did not return an independent idle side conversation.".into());
        }
        let side_start = match step_count(&traj) {
            Ok(count) => count,
            Err(error) => {
                discard(&client, &side_native_id).await;
                return Err(error);
            }
        };
        let parent_snapshot = self.snapshot().await;
        let side_journal = match EventJournal::open(self.journal.root(), side_id.clone()) {
            Ok(journal) => journal.with_side_parent(parent_snapshot.session_id.clone()),
            Err(error) => {
                discard(&client, &side_native_id).await;
                return Err(format!("Could not save side {side_native_id}: {error}"));
            }
        };
        let anchors = Anchors::new_side(&side_native_id, side_start);
        if let Err(error) = anchors.save(side_journal.root(), &side_id) {
            discard(&client, &side_native_id).await;
            return Err(error);
        }
        if !directories.is_empty()
            && let Err(error) =
                crate::session_directories::write(side_journal.root(), &side_id, &directories)
        {
            super::super::anchors::remove(side_journal.root(), &side_id);
            discard(&client, &side_native_id).await;
            return Err(format!("Could not save side folders: {error}"));
        }
        let side_parent = crate::persistence::StoredSessionParent {
            session_id: parent_snapshot.session_id.clone(),
            native_session_id: self.native_id.to_string(),
            native_history: true,
        };
        let identity = SessionIdentity {
            session_id: side_id.clone(),
            attached_to: Some(side_parent.clone()),
            workspace_root: parent_snapshot.workspace_root,
            native_session_id: Some(side_native_id.clone()),
            transport: SessionTransport::AntigravityServer,
            restored_snapshot: None,
            allow_replacement: false,
        };
        let mut snapshot = initial_session_snapshot(
            &identity,
            self.workspace.clone(),
            options(&status, &requested, &mode),
            Vec::new(),
            session_capabilities(&status, &requested, true),
        );
        snapshot.runtime = synchord_protocol::SessionRuntimeState::Ready;
        if let Err(error) = side_journal.compact(&snapshot) {
            super::super::anchors::remove(side_journal.root(), &side_id);
            discard(&client, &side_native_id).await;
            return Err(format!(
                "Could not checkpoint saved side {side_native_id}: {error}"
            ));
        }
        if let (Ok(usage_from), Ok(usage_to)) = (
            Self::history_snapshot_path(&self.native_id),
            Self::history_snapshot_path(&side_native_id),
        ) {
            let _ = tokio::task::spawn_blocking(move || {
                crate::usage_stats::record_antigravity_copy(&usage_from, &usage_to)
            })
            .await;
        }
        let result = Self::finish_launch(
            &client,
            &status,
            side_native_id.clone(),
            &traj,
            self.workspace.clone(),
            directories,
            requested,
            mode,
            snapshot,
            anchors,
            self.desktop.clone(),
            side_journal.clone(),
            Some(side_parent),
            None,
            None,
            false,
            None,
            None,
            self.launch_options.clone(),
            Vec::new(),
            None,
        )
        .await;
        if result.is_err() {
            super::super::anchors::remove(side_journal.root(), &side_id);
            discard(&client, &side_native_id).await;
        }
        result
    }

    async fn completed_fork_boundary(&self, client: &Client) -> Result<u32, String> {
        let snapshot = self.snapshot().await;
        let anchors = self.anchors.lock().await.clone();
        let (pos, start) = snapshot
            .turns
            .iter()
            .rev()
            .filter(|turn| turn.status == TurnStatus::Completed)
            .find_map(|turn| {
                anchors
                    .turns
                    .iter()
                    .position(|anchor| anchor.turn_id == turn.turn_id)
                    .map(|pos| (pos, anchors.turns[pos].step_index))
            })
            .ok_or(
                "Wait for a turn in the parent conversation to finish before opening a side conversation.",
            )?;
        let traj = trajectory(client, &self.native_id).await?;
        let steps = traj
            .pointer("/trajectory/steps")
            .and_then(Value::as_array)
            .ok_or("Antigravity parent trajectory steps are missing")?;
        let start_idx = usize::try_from(start)
            .map_err(|_| "Antigravity parent turn boundary exceeds its index limit".to_owned())?;
        if start_idx >= steps.len() {
            return Err(
                "Wait for a turn in the parent conversation to finish before opening a side conversation."
                    .into(),
            );
        }
        let anchored_end = anchors
            .turns
            .get(pos + 1)
            .and_then(|next| usize::try_from(next.step_index).ok())
            .filter(|&next_idx| next_idx > start_idx && next_idx <= steps.len())
            .unwrap_or(steps.len());
        let end = steps[start_idx..anchored_end]
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, step)| {
                step["type"].as_str() == Some("CORTEX_STEP_TYPE_USER_INPUT")
                    || step.get("userInput").is_some()
                    || step
                        .pointer("/systemMessage/eventType")
                        .and_then(Value::as_str)
                        .is_some_and(|kind| matches!(kind, "task_notification" | "agent_message"))
            })
            .map_or(anchored_end, |(offset, _)| start_idx + offset);
        let boundary = (start_idx..end)
            .rev()
            .find(|&index| {
                let step = &steps[index];
                step["type"].as_str() != Some("CORTEX_STEP_TYPE_USER_INPUT")
                    && step.get("userInput").is_none()
                    && step["type"].as_str() != Some("CORTEX_STEP_TYPE_SYSTEM_MESSAGE")
                    && step.get("systemMessage").is_none()
                    && step["status"].as_str() == Some("CORTEX_STEP_STATUS_DONE")
            })
            .ok_or("Antigravity parent conversation has no completed turn boundary yet.")?;
        u32::try_from(boundary)
            .map_err(|_| "Antigravity parent turn boundary exceeds its index limit".into())
    }

    pub(crate) async fn send_side_prompt(&self, prompt: String) -> Result<TurnId, String> {
        crate::codex_session::side::validate_prompt(&prompt)?;
        if self.closing.load(Ordering::Acquire) {
            return Err("This side conversation has closed.".into());
        }
        let prepared = crate::attachments::PreparedTurn::with_skill(prompt, Vec::new(), None)?;
        self.start_turn(prepared.into_native()).await
    }

    /// Roll back an unused saved side when its durable index entry failed to write.
    pub(crate) async fn discard_unused_saved_side(&self) -> Result<(), String> {
        if self.side_parent.is_none()
            || !self.snapshot().await.turns.is_empty()
            || self.active.lock().await.is_some()
            || self.local_turn.lock().await.is_some()
        {
            return Err("The side is not an unused saved side; its history was retained.".into());
        }
        self.close().await;
        delete_side_history(&self.native_id).await
    }
}

/// Remove a saved Antigravity side conversation natively before deleting its local record.
pub(crate) async fn delete_side_history(native_id: &str) -> Result<(), String> {
    let client = shared().client().await?;
    match client
        .call("DeleteCascadeTrajectory", &json!({"cascadeId": native_id}))
        .await
    {
        Ok(result) if result.is_object() => {}
        Ok(_) => {
            return Err(
                "Antigravity did not confirm side deletion; its saved record was retained.".into(),
            );
        }
        Err(error)
            if error == "Antigravity local server returned not_found"
                && !ServerSession::history_snapshot_path(native_id)?.exists() => {}
        Err(error) => return Err(error),
    }
    if let Ok(project) = client.call("ReadProject", &json!({"id": native_id})).await {
        let expected_name = format!("Synchord conversation {native_id}");
        let owned = project.pointer("/project/id").and_then(Value::as_str) == Some(native_id)
            && project.pointer("/project/name").and_then(Value::as_str)
                == Some(expected_name.as_str())
            && project
                .pointer("/project/projectConversations/conversations")
                .and_then(Value::as_array)
                .is_none_or(|rows| {
                    rows.iter()
                        .all(|row| row["conversationId"].as_str() == Some(native_id))
                });
        if owned {
            let _ = policy::delete(&client, native_id).await;
        }
    }
    let snapshot = ServerSession::history_snapshot_path(native_id)?;
    if snapshot.exists() {
        return Err(
            "Antigravity acknowledged side deletion but its conversation database remains; its saved record was retained."
                .into(),
        );
    }
    let _ = std::fs::remove_file(crate::usage_stats::antigravity_copy_path(&snapshot));
    Ok(())
}
