//! Set the standing posture before Codex begins work of its own. Unlike
//! turn/start this also covers goal continuations, steer and inline review.
use super::*;

impl CodexSession {
    pub(super) async fn apply_current_permission(&self) -> Result<(), String> {
        let permission = self.permission.lock().await;
        self.apply_permission(&permission).await
    }

    pub(super) fn permission_params(
        &self,
        mode: &str,
        directories: &[String],
    ) -> Result<Map<String, Value>, String> {
        let mut params =
            Map::from_iter([("threadId".into(), json!(self.native_thread_id.as_ref()))]);
        if self.event_journal.is_run_reader() {
            params.extend([
                ("approvalPolicy".into(), json!("never")),
                ("approvalsReviewer".into(), json!("user")),
                ("sandboxPolicy".into(), json!({"type":"readOnly"})),
            ]);
        } else if let Some(permission) = codex_permission(mode) {
            if permission.full_access
                && self.web_search_mode == Some(synchord_protocol::CodexWebSearchMode::Cached)
            {
                return Err(crate::session_tool_restrictions::CODEX_CACHED_SANDBOX_REQUIRED.into());
            }
            params
                .extend(codex_turn_policy(permission).map(|(key, value)| (key.to_owned(), value)));
        } else if let Some(native) = self
            .native_permission
            .as_ref()
            .filter(|p| p.mode_id == mode)
        {
            params.extend(native.policy.clone());
        } else {
            return Err(format!("unknown Codex permission mode: {mode}"));
        }
        add_writable_roots(&mut params, directories);
        Ok(params)
    }

    pub(super) async fn apply_permission(&self, mode: &str) -> Result<(), String> {
        let directories = self.directories.lock().await;
        let params = self.permission_params(mode, directories.as_deref().unwrap_or_default())?;
        let result = timeout(
            Duration::from_secs(20),
            self.rpc
                .call("thread/settings/update", Value::Object(params.clone())),
        )
        .await
        .map_err(|_| "Codex permission update timed out; retry before continuing".to_owned())?;
        match result {
            Ok(_) => Ok(()),
            Err(synchord_protocol::RpcTransportError::Remote {
                code: METHOD_NOT_FOUND,
                ..
            }) => {
                // Older app-servers lack the settings endpoint. Resume can
                // carry the three built-in postures, without starting a turn.
                let sandbox = match params["sandboxPolicy"]["type"].as_str() {
                    Some("dangerFullAccess") => "danger-full-access",
                    Some("workspaceWrite") => "workspace-write",
                    Some("readOnly") => "read-only",
                    _ => return Err("This Codex version cannot update this native permission policy; reopen the conversation first".into()),
                };
                let policy = &params["sandboxPolicy"];
                let mut resume = json!({
                    "threadId": self.native_thread_id.as_ref(), "excludeTurns": true,
                    "approvalPolicy": params["approvalPolicy"], "approvalsReviewer": params["approvalsReviewer"],
                    "sandbox": sandbox,
                });
                instructions::set(&mut resume, self.developer_instructions.as_deref());
                if sandbox == "workspace-write" {
                    resume["config"] = json!({
                        "sandbox_workspace_write.writable_roots": policy["writableRoots"],
                        "sandbox_workspace_write.network_access": policy["networkAccess"],
                        "sandbox_workspace_write.exclude_tmpdir_env_var": policy["excludeTmpdirEnvVar"],
                        "sandbox_workspace_write.exclude_slash_tmp": policy["excludeSlashTmp"],
                    });
                }
                if let Some(mode) = self.web_search_mode {
                    resume["config"]["web_search"] = json!(mode);
                }
                if let Some(directories) = directories.as_deref() {
                    resume["runtimeWorkspaceRoots"] = json!(workspace_roots(
                        &self.snapshot.lock().await.workspace_path,
                        directories
                    ));
                }
                timeout(
                    Duration::from_secs(20),
                    self.rpc.call("thread/resume", resume),
                )
                .await
                .map_err(|_| {
                    "Codex permission update timed out; retry before continuing".to_owned()
                })?
                .map_err(|error| format!("Codex refused the permission update: {error}"))?;
                Ok(())
            }
            Err(error) => Err(format!("Codex refused the permission update: {error}")),
        }
    }
}
