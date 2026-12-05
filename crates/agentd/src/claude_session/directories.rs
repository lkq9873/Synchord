//! `/add-dir` for Claude Code, "for this session": folders one conversation
//! reaches besides its workspace, given as flag settings. On 2.1.284 `apply_flag_settings` with `permissions.additionalDirectories`
//! put them in the running process's working directories at once. Native
//! 2.1.300 replaces the flag settings layer on every call, so merge this
//! choice with style, effort, fast mode and any read-only hooks guard. These
//! folders last as long as the process; every new process receives them
//! again from `session_directories`.
use serde_json::json;

use super::ClaudeSession;

impl ClaudeSession {
    /// `directories` as the folders this conversation reaches besides its
    /// workspace, in place of those given before; its settings files' folders
    /// stay Claude Code's to read.
    pub(crate) async fn set_session_directories(
        &self,
        directories: &[String],
    ) -> Result<(), String> {
        self.apply_flag_patch(
            json!({"permissions": {"additionalDirectories": directories}}),
            &[],
        )
        .await
        .map(|_| ())
        .map_err(|error| format!("Claude Code did not take the folders: {error}"))
    }
}
