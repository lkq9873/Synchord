//! Update the loaded thread's local environment for subsequent turns. The
//! settings RPC takes roots inside an environment, while start/resume/turn
//! also accept a top-level `runtimeWorkspaceRoots`.
use std::path::Path;

use super::*;

const READ_LIMIT: Duration = Duration::from_secs(5);
const UPDATE_LIMIT: Duration = Duration::from_secs(10);

pub(crate) struct WorkingDirectoryError {
    pub(crate) message: String,
    pub(crate) needs_reopen: bool,
}

impl From<String> for WorkingDirectoryError {
    fn from(message: String) -> Self {
        Self {
            message,
            needs_reopen: false,
        }
    }
}

impl CodexSession {
    /// App-server 0.171.0 uses both the flat cwd and the local environment.
    /// Rebuilding its roots keeps the attached folders while replacing the
    /// primary one. A transport error may arrive after the mutation took effect.
    pub(crate) async fn change_working_directory(
        &self,
        cwd: &AgentPath,
    ) -> Result<(), WorkingDirectoryError> {
        let permission = self.permission.lock().await;
        let directories = self.directories.lock().await;
        let directories = directories.as_deref().unwrap_or_default();
        let previous = self.local_workspace_environment().await?;
        let previous_cwd = previous["cwd"]
            .as_str()
            .ok_or_else(|| "Codex did not report the previous working directory.".to_owned())?;
        let mut environment = previous.clone();
        environment["cwd"] = json!(cwd.as_str());
        environment["runtimeWorkspaceRoots"] = json!(workspace_roots(cwd, directories));
        let policy = self.permission_params(&permission, directories)?;
        if let Err(reason) = self
            .bind_working_directory(cwd.as_str(), &environment, policy.clone())
            .await
        {
            return match self
                .bind_working_directory(previous_cwd, &previous, policy)
                .await
            {
                Ok(()) => Err(reason.into()),
                Err(restore) => Err(WorkingDirectoryError {
                    message: format!(
                        "{reason} Codex could not restore the previous directory. Reopen this conversation to continue. {restore}"
                    ),
                    needs_reopen: true,
                }),
            };
        }
        Ok(())
    }

    async fn bind_working_directory(
        &self,
        cwd: &str,
        local: &Value,
        mut policy: Map<String, Value>,
    ) -> Result<(), String> {
        policy.insert("cwd".into(), json!(cwd));
        policy.insert("environments".into(), json!([local]));
        self.update_workspace_settings(policy).await?;
        let actual = self.local_workspace_environment().await?;
        let same_path = |path: &Value| {
            path.as_str().is_some_and(|value| {
                synchord_protocol::native_path_identity(Path::new(value))
                    == synchord_protocol::native_path_identity(Path::new(cwd))
            })
        };
        // 0.171.0 can report the last turn's cwd at the thread level. Its
        // local environment is the setting behind the next tool execution.
        if !same_path(&actual["cwd"]) || environment_roots(&actual) != environment_roots(local) {
            return Err(
                "Codex did not confirm the working directory and its extra folders.".to_owned(),
            );
        }
        Ok(())
    }

    pub(crate) async fn record_working_directory(
        &self,
        root: &synchord_protocol::WorkspaceRootId,
        path: &AgentPath,
    ) {
        let mut snapshot = self.snapshot.lock().await;
        snapshot.workspace_root = root.clone();
        snapshot.workspace_path = path.clone();
    }

    pub(crate) async fn set_session_directories(
        &self,
        directories: &[String],
    ) -> Result<(), String> {
        let permission = self.permission.lock().await;
        let mut current = self.directories.lock().await;
        let previous = self.local_workspace_environment().await?;
        let cwd = previous["cwd"]
            .as_str()
            .and_then(|cwd| AgentPath::new(cwd.to_owned()).ok())
            .ok_or("Codex did not report the local workspace path.")?;
        let mut environment = previous.clone();
        environment["runtimeWorkspaceRoots"] = json!(workspace_roots(&cwd, directories));
        let expected = environment_roots(&environment);
        let mut params = self.permission_params(&permission, directories)?;
        params.insert("environments".into(), json!([environment]));
        let changed = async {
            self.update_workspace_settings(params).await?;
            let actual = self.local_workspace_environment().await?;
            if environment_roots(&actual) != expected {
                return Err("Codex did not confirm the conversation's folders.".to_owned());
            }
            Ok(())
        }
        .await;
        if let Err(reason) = changed {
            let mut restore =
                self.permission_params(&permission, current.as_deref().unwrap_or_default())?;
            restore.insert("environments".into(), json!([previous]));
            return match self.update_workspace_settings(restore).await {
                Ok(()) => Err(reason),
                Err(restore_error) => Err(format!(
                    "{reason} Codex could not restore the previous folders. {restore_error}"
                )),
            };
        }
        *current = Some(directories.to_vec());
        Ok(())
    }

    async fn local_workspace_environment(&self) -> Result<Value, String> {
        let response = timeout(
            READ_LIMIT,
            self.rpc.call(
                "thread/read",
                json!({"threadId": self.native_thread_id.as_ref(), "includeTurns": false}),
            ),
        )
        .await
        .map_err(|_| "Codex timed out reading the conversation's workspace.")?
        .map_err(|error| format!("Codex could not read the conversation's workspace. {error}"))?;
        let thread = &response["thread"];
        let Some([local]) = thread["environments"].as_array().map(Vec::as_slice) else {
            return Err(
                "Codex did not report a single local workspace environment for this conversation."
                    .into(),
            );
        };
        if thread["id"] != self.native_thread_id.as_ref()
            || local["environmentId"] != "local"
            || environment_roots(local).is_none()
        {
            return Err(
                "Codex did not report a single local workspace environment for this conversation."
                    .into(),
            );
        }
        Ok(local.clone())
    }

    async fn update_workspace_settings(&self, params: Map<String, Value>) -> Result<(), String> {
        let response = timeout(
            UPDATE_LIMIT,
            self.rpc
                .call("thread/settings/update", Value::Object(params)),
        )
        .await
        .map_err(|_| "Codex timed out updating the conversation's folders.")?
        .map_err(|error| format!("Codex refused the conversation's folders. {error}"))?;
        if !response.is_object() {
            return Err("Codex did not acknowledge the conversation's folders.".into());
        }
        Ok(())
    }
}

fn environment_roots(environment: &Value) -> Option<HashSet<std::path::PathBuf>> {
    environment["runtimeWorkspaceRoots"]
        .as_array()?
        .iter()
        .map(|root| {
            root.as_str()
                .map(Path::new)
                .map(synchord_protocol::native_path_identity)
        })
        .collect()
}
