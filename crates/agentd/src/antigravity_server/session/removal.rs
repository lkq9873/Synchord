//! Native removal is checked against live status and verified project ownership.
use super::*;

impl ServerSession {
    pub(crate) async fn check_history_removal(id: &str) -> Result<(), String> {
        let client = shared().client().await?;
        let rows = crate::native_history::antigravity::removal_tree(id).await?;
        let listing = client.call("GetAllCascadeTrajectories", &json!({})).await?;
        if listing
            .pointer(&format!("/trajectorySummaries/{id}/notFullyIdle"))
            .and_then(Value::as_bool)
            == Some(true)
        {
            return Err(
                "Antigravity's conversation has running subagents; finish them before deleting"
                    .into(),
            );
        }
        for child in rows {
            let value = trajectory(&client, &child).await?;
            if !idle(&value)
                || value["notFullyIdle"].as_bool() == Some(true)
                || value
                    .pointer("/trajectory/steps")
                    .and_then(Value::as_array)
                    .is_some_and(|steps| {
                        steps.iter().any(|s| {
                            s.get("requestedInteraction").is_some_and(|v| !v.is_null())
                                && !matches!(
                                    s["status"].as_str(),
                                    Some(
                                        "CORTEX_STEP_STATUS_DONE"
                                            | "CORTEX_STEP_STATUS_ERROR"
                                            | "CORTEX_STEP_STATUS_CANCELED"
                                            | "CORTEX_STEP_STATUS_CANCELLED"
                                            | "CORTEX_STEP_STATUS_CLEARED"
                                    )
                                )
                        })
                    })
            {
                return Err("Antigravity's conversation or a subagent is running or awaiting a decision; finish it before deleting".into());
            }
        }
        Ok(())
    }

    pub(crate) async fn remove_history(id: &str) -> Result<(), String> {
        Self::check_history_removal(id).await?;
        let client = shared().client().await?;
        let value = trajectory(&client, id).await?;
        if value
            .pointer("/trajectory/metadata/parentConversationId")
            .and_then(Value::as_str)
            .is_some_and(|p| !p.is_empty())
        {
            return Err(
                "Delete the parent conversation; a subagent is not independent history".into(),
            );
        }
        // Remove verified private projects. Legacy roots delete only their
        // own trajectory tree, leaving their shared project intact.
        let project = value
            .pointer("/trajectory/metadata/projectId")
            .and_then(Value::as_str);
        let rows = crate::native_history::antigravity::removal_tree(id).await?;
        let exclusive_project = if project == Some(id) {
            let project = match client.call("ReadProject", &json!({"id":id})).await {
                Ok(project) => project,
                Err(error) if error == "Antigravity local server returned not_found" => json!({}),
                Err(error) => return Err(error),
            };
            project.pointer("/project/name").and_then(Value::as_str)
                == Some(format!("Synchord conversation {id}").as_str())
                && project
                    .pointer("/project/projectConversations/conversations")
                    .and_then(Value::as_array)
                    .is_some_and(|members| {
                        members.iter().all(|member| {
                            member["conversationId"]
                                .as_str()
                                .is_some_and(|id| rows.iter().any(|owned| owned == id))
                        })
                    })
                && !crate::native_history::antigravity::other_project_roots(id, &rows).await?
        } else {
            false
        };
        if exclusive_project {
            policy::delete(&client, id).await?;
        } else {
            for child in rows.iter().rev() {
                client
                    .call("DeleteCascadeTrajectory", &json!({"cascadeId":child}))
                    .await?;
            }
        }
        if Self::history_snapshot_path(id)?.exists() {
            return Err("Antigravity acknowledged deletion but its conversation database remains; the saved record was retained".into());
        }
        for child in &rows {
            if let Ok(path) = Self::history_snapshot_path(child) {
                let _ = std::fs::remove_file(crate::usage_stats::antigravity_copy_path(&path));
            }
        }
        Ok(())
    }
}
