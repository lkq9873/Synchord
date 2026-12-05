//! A copied native history acquires its own UUID, project and turn coordinates.
use super::*;
use crate::session::NativeFork;
use std::path::Path;
use synchord_protocol::{ContinueNativeSessionParams, SessionEvent, SessionId};

pub(crate) struct CopiedHistory {
    pub(crate) fork: NativeFork,
    pub(crate) options: Vec<SessionConfigOption>,
    pub(crate) events: Vec<SessionEvent>,
}

impl ServerSession {
    /// Adopt only a root in its verified private project, preserving its UUID,
    /// artifacts and usage. Older/shared projects require an explicit copy.
    pub(crate) async fn adopt_history(
        workspace: &AgentPath,
        root: &Path,
        session: &SessionId,
        params: &ContinueNativeSessionParams,
    ) -> Result<CopiedHistory, String> {
        let client = shared().client().await?;
        let id = &params.identity.native_session_id;
        let source = trajectory(&client, id).await?;
        if !idle(&source)
            || source
                .pointer("/trajectory/metadata/parentConversationId")
                .and_then(Value::as_str)
                .is_some_and(|p| !p.is_empty())
        {
            return Err("Only an idle root Antigravity conversation can be adopted".into());
        }
        let mode = policy::resolve(
            Some(params.permission_mode.as_deref().unwrap_or("ask")),
            None,
        )?;
        if policy::resume(&client, id, workspace, &mode, &source)
            .await
            .is_err()
        {
            return Self::copy_history(
                id,
                workspace,
                &shared().conversation_folder(id),
                root,
                session,
                params,
            )
            .await;
        }
        let status = offered(&client).await?;
        let label = params
            .model
            .as_deref()
            .and_then(|m| offered_label(&status, m))
            .map(Ok)
            .unwrap_or_else(|| default_label(&status))?;
        if params.model.is_some()
            && params
                .model
                .as_deref()
                .and_then(|m| offered_label(&status, m))
                .is_none()
        {
            return Err("Antigravity does not currently offer the requested model".into());
        }
        let label = super::super::model_menu::with_effort(
            &status,
            &label,
            params.reasoning_effort.as_deref(),
        )?;
        let (events, anchors) = project(
            &source,
            id,
            &shared().conversation_folder(id),
            root,
            session,
        )?;
        Ok(CopiedHistory {
            fork: NativeFork {
                native_session_id: id.clone(),
                pending: None,
                state: Some(Box::new(anchors)),
            },
            options: options(&status, &label, &mode),
            events,
        })
    }
    pub(crate) async fn copy_history(
        base: &str,
        workspace: &AgentPath,
        artifact_source: &Path,
        root: &Path,
        session: &SessionId,
        params: &ContinueNativeSessionParams,
    ) -> Result<CopiedHistory, String> {
        let client = shared().client().await?;
        let status = offered(&client).await?;
        let label = match &params.model {
            Some(model) => offered_label(&status, model)
                .ok_or_else(|| format!("Antigravity does not currently offer model {model}"))?,
            None => default_label(&status)?,
        };
        let label = super::super::model_menu::with_effort(
            &status,
            &label,
            params.reasoning_effort.as_deref(),
        )?;
        let model = resolve_model(&status, &label)?;
        let mode = policy::resolve(
            Some(params.permission_mode.as_deref().unwrap_or("ask")),
            None,
        )?;
        let source = trajectory(&client, base).await?;
        if !idle(&source) {
            return Err("Antigravity's history snapshot is not idle".into());
        }
        let id = uuid::Uuid::new_v4().to_string();
        let result = async {
            policy::create(&client, &id, workspace, &mode).await?;
            let created = client
                .call(
                    "StartCascade",
                    &json!({
                        "cascadeId":id, "baseTrajectoryIdentifier":{"cascadeId":base},
                        "requestedModel":model,
                        "projectEnvConfig":{"projectId":id,"defaultProjectEnvironment":{}},
                        "source":"CORTEX_TRAJECTORY_SOURCE_CASCADE_CLIENT"
                    }),
                )
                .await?;
            if created["cascadeId"].as_str() != Some(id.as_str()) {
                return Err("Antigravity did not create the requested history copy".into());
            }
            let copy = trajectory(&client, &id).await?;
            policy::resume(&client, &id, workspace, &mode, &copy).await?;
            if !idle(&copy)
                || source.pointer("/trajectory/steps") != copy.pointer("/trajectory/steps")
            {
                return Err("Antigravity did not retain the original history prefix".into());
            }
            let destination = shared().conversation_folder(&id);
            let from = artifact_source.to_path_buf();
            let to = destination.clone();
            let usage_from = Self::history_snapshot_path(base)?;
            let usage_to = Self::history_snapshot_path(&id)?;
            tokio::task::spawn_blocking(move || {
                super::super::artifacts::copy(&from, &to)?;
                crate::usage_stats::record_antigravity_copy(&usage_from, &usage_to)
            })
            .await
            .map_err(|e| e.to_string())??;
            let (events, anchors) = project(&copy, &id, &destination, root, session)?;
            Ok(CopiedHistory {
                fork: NativeFork {
                    native_session_id: id.clone(),
                    pending: None,
                    state: Some(Box::new(anchors)),
                },
                options: options(&status, &label, &mode),
                events,
            })
        }
        .await;
        if result.is_err() {
            discard(&client, &id).await;
        }
        result
    }

    pub(crate) fn history_snapshot_path(id: &str) -> Result<std::path::PathBuf, String> {
        uuid::Uuid::parse_str(id).map_err(|_| "Antigravity history identity must be a UUID")?;
        let folder = shared().conversation_folder(id);
        Ok(folder
            .parent()
            .and_then(Path::parent)
            .ok_or("Missing Antigravity store")?
            .join("conversations")
            .join(format!("{id}.db")))
    }

    /// Only unpublished copies created by this operation are rolled back.
    pub(crate) async fn discard_copy(id: &str) {
        if let Ok(client) = shared().client().await {
            discard(&client, id).await;
        }
        if let Ok(path) = Self::history_snapshot_path(id) {
            let _ = std::fs::remove_file(crate::usage_stats::antigravity_copy_path(&path));
        }
    }

    pub(crate) async fn discard_history_snapshot(id: &str) -> Result<(), String> {
        shared()
            .client()
            .await?
            .call("DeleteCascadeTrajectory", &json!({"cascadeId":id}))
            .await?;
        Ok(())
    }
}

/// Native JSON has the same typed artifact projection as live turns. Unknown
/// vendor fields are never exposed; the complete raw prefix remains native.
fn project(
    value: &Value,
    id: &str,
    folder: &Path,
    root: &Path,
    session: &SessionId,
) -> Result<(Vec<SessionEvent>, Anchors), String> {
    let empty = Vec::new();
    let steps = value
        .pointer("/trajectory/steps")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    // Native context remains complete. Only the replay/artifact projection
    // uses a bounded suffix with original step coordinates.
    let mut selected = Vec::new();
    let mut display_bytes = 0;
    let mut display_cut = false;
    for (index, step) in steps.iter().enumerate().rev() {
        if selected.len() >= 4096 || display_bytes >= 2 * 1024 * 1024 {
            display_cut = true;
            break;
        }
        let mut step = step.clone();
        display_cut |= crate::native_history::tail::clip(&mut step);
        display_bytes += serde_json::to_vec(&step).map_err(|e| e.to_string())?.len();
        selected.push((index, step));
    }
    selected.reverse();
    let earliest = selected.first().map_or(0, |(index, _)| *index);
    let mut events = Vec::new();
    let mut anchors = Anchors::new(id);
    let starts = steps
        .iter()
        .enumerate()
        .filter(|(_, s)| s.get("userInput").is_some())
        .map(|(i, _)| i)
        .collect::<Vec<_>>();

    for (n, &start) in starts.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(steps.len());
        if end <= earliest {
            continue;
        }
        let input = &steps[start]["userInput"];
        let prompt = input["userResponse"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| input["query"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                input["items"]
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|i| i["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default()
            });
        let turn = TurnId::parse(format!("antigravity-history-turn-{start}"))
            .map_err(|e| e.to_string())?;
        let mut kinds = vec![SessionEventKind::TurnStarted {
            prompt,
            skill: None,
            attachments: Vec::new(),
            mentions: mentions::summaries_from_user_input_items(&input["items"]),
            origin: None,
        }];
        let mut projection = Projection::reading(Outputs {
            folder: folder.to_path_buf(),
            images: crate::tool_images::ToolImageStore::new(root, session),
        });
        let retained = selected
            .iter()
            .filter(|(i, _)| *i > start && *i < end)
            .collect::<Vec<_>>();
        let indices = retained.iter().map(|(i, _)| json!(i)).collect::<Vec<_>>();
        let display = retained
            .iter()
            .map(|(_, step)| step.clone())
            .collect::<Vec<_>>();
        kinds.extend(projection.update(id, start as u32, &indices, &display)?);
        if projection.running(id) || end == start + 1 {
            return Err("Copied history contains an unfinished native turn".into());
        }
        let cancelled = steps[start + 1..end].iter().any(|s| {
            s.pointer("/plannerResponse/stopReason")
                .and_then(Value::as_str)
                == Some("STOP_REASON_CLIENT_CANCELED")
        });
        kinds.push(SessionEventKind::TurnCompleted {
            status: if projection.ended_in_error() {
                TurnStatus::Failed
            } else if cancelled {
                TurnStatus::Cancelled
            } else {
                TurnStatus::Completed
            },
            stop_reason: "Antigravity copied native history".into(),
        });
        anchors.turns.push(Anchor {
            turn_id: turn.clone(),
            step_index: start as u32,
        });
        for event in kinds {
            events.push(SessionEvent {
                session_id: session.clone(),
                turn_id: Some(turn.clone()),
                seq: events.len() as u64 + 1,
                event,
            });
        }
    }
    if starts.is_empty() && !steps.is_empty() {
        return Err("Antigravity history has no readable user turns".into());
    }
    let (events, event_cut) = crate::native_history::tail::events(events)?;
    Ok((
        crate::native_history::preview_events(events, display_cut || event_cut),
        anchors,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_copy_keeps_latest_replay_and_original_native_turn_coordinates() {
        let root = tempfile::tempdir().unwrap();
        let mut steps = Vec::new();
        for i in 0..3000 {
            steps.push(json!({"type":"CORTEX_STEP_TYPE_USER_INPUT","status":"CORTEX_STEP_STATUS_DONE","userInput":{"userResponse":format!("question-{i}")}}));
            steps.push(json!({"type":"CORTEX_STEP_TYPE_PLANNER_RESPONSE","status":"CORTEX_STEP_STATUS_DONE","plannerResponse":{"response":format!("answer-{i}")}}));
        }
        let value = json!({"trajectory":{"steps":steps}});
        let before = value.clone();
        let (events, anchors) = project(
            &value,
            "native-copy",
            root.path(),
            root.path(),
            &SessionId::new(),
        )
        .unwrap();
        assert_eq!(value, before);
        assert!(events.iter().any(|e| matches!(&e.event, SessionEventKind::AgentMessageChunk { text } if text.contains("answer-2999"))));
        assert!(events.iter().any(|e| matches!(&e.event, SessionEventKind::Notice { text, .. } if text.contains("newest bounded"))));
        assert_eq!(anchors.turns.last().unwrap().step_index, 5998);
        assert_eq!(
            anchors.turns.last().unwrap().turn_id.as_str(),
            "antigravity-history-turn-5998"
        );
    }

    #[test]
    fn native_copy_projects_structured_mentions_into_turn_started() {
        let root = tempfile::tempdir().unwrap();
        let value = json!({
            "trajectory": {
                "steps": [
                    {
                        "type": "CORTEX_STEP_TYPE_USER_INPUT",
                        "status": "CORTEX_STEP_STATUS_DONE",
                        "userInput": {
                            "userResponse": "Check these",
                            "items": [
                                {"item": {"conversation": {"id": "past-1", "title": "Prior thread", "source": "hub"}}},
                                {"item": {"terminal": {"processId": "term-42", "name": "bash", "lastCommand": "cargo test", "selectionContent": "ok 12"}}},
                                {"item": {"rule": {"rulePath": "file:///w/.agent/rules/style.md", "ruleName": "style.md", "description": "Style"}}},
                                {"item": {"mcpResource": {"uri": "mcp://demo/spec", "name": "spec", "serverName": "demo", "mimeType": "text/markdown"}}},
                                {"item": {"mcpPrompt": {"serverName": "demo", "name": "review_pr", "description": "Review"}}},
                                {"text": "Check these"}
                            ]
                        }
                    },
                    {
                        "type": "CORTEX_STEP_TYPE_PLANNER_RESPONSE",
                        "status": "CORTEX_STEP_STATUS_DONE",
                        "plannerResponse": {"response": "Checked."}
                    }
                ]
            }
        });
        let (events, _) = project(
            &value,
            "native-copy-mentions",
            root.path(),
            root.path(),
            &SessionId::new(),
        )
        .unwrap();
        let started = events
            .iter()
            .find_map(|e| match &e.event {
                SessionEventKind::TurnStarted { mentions, .. } => Some(mentions),
                _ => None,
            })
            .expect("turn_started emitted");
        assert_eq!(started.len(), 5);
        assert_eq!(
            started[0].kind,
            synchord_protocol::ContextMentionKind::Conversation
        );
        assert_eq!(started[0].label, "Prior thread");
        assert_eq!(
            started[1].kind,
            synchord_protocol::ContextMentionKind::Terminal
        );
        assert_eq!(started[1].selection_bytes, Some(5));
        assert_eq!(started[2].kind, synchord_protocol::ContextMentionKind::Rule);
        assert_eq!(
            started[3].kind,
            synchord_protocol::ContextMentionKind::McpResource
        );
        assert_eq!(started[3].server_name.as_deref(), Some("demo"));
        assert_eq!(
            started[4].kind,
            synchord_protocol::ContextMentionKind::McpPrompt
        );
        assert_eq!(started[4].id, "demo/review_pr");
    }
}
