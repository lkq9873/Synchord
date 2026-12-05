//! Restoring files from Claude Code's file checkpoints (`rewind_files`).
//!
//! Measured on Claude Code 2.1.280 (a loopback model writing a
//! file, empty HOME, no network): with `CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING`
//! set at launch, the CLI backs a file up before a message's first edit of it,
//! keyed by that user message's uuid -- which is Synchord's turn id.
//! `rewind_files {user_message_id, dry_run: true}` answers `{canRewind,
//! filesChanged, insertions, deletions}`; without `dry_run` it restores every
//! tracked file to how it was before that message and answers `{canRewind,
//! skippedLinks}`. A message with no checkpoint is `canRewind: false` with an
//! error on a dry run, a control error otherwise. The checkpoints outlive the
//! process: a new one started with `--resume` restored them too.

use std::path::Path;
use std::sync::atomic::Ordering;

use serde_json::{Value, json};
use synchord_protocol::{AgentPath, RewindFilesResponse, SessionEventKind, TurnId, TurnStatus};

use super::ClaudeSession;

const WAIT: &str = "Wait for the turn to end before restoring files.";

impl ClaudeSession {
    /// What restoring the files to before `turn_id` changes (`dry_run`), or
    /// the restore itself, recorded as a turn of its own saying which files
    /// went back.
    pub(crate) async fn rewind_files(
        &self,
        turn_id: &TurnId,
        dry_run: bool,
    ) -> Result<RewindFilesResponse, String> {
        let _actions = self.turn_actions.lock().await;
        if self.closing.load(Ordering::Relaxed) {
            return Err("Reopen this conversation before restoring files.".into());
        }
        if self.current_turn.lock().await.is_some() {
            return Err(WAIT.to_owned());
        }
        let (workspace, position) = {
            let snapshot = self.snapshot.lock().await;
            let position = snapshot
                .turns
                .iter()
                .position(|turn| &turn.turn_id == turn_id)
                .map(|index| index + 1);
            (snapshot.workspace_path.clone(), position)
        };
        if let Some(refusal) = self
            .workspace_refusal(turn_id, &workspace, position.is_some())
            .await
        {
            return Ok(refusal);
        }
        let reply = self.ask(turn_id, true).await;
        // The wire file list is bounded for display. Compare skips with the
        // full preview count so a long list cannot look like a full refusal.
        let file_count = reply
            .as_ref()
            .ok()
            .map_or(0, |reply| preview_paths(reply).count()) as u64;
        let preview = answer(reply, workspace.as_str());
        if dry_run {
            return Ok(preview);
        }
        // Asked to restore, with nothing to restore from: said as a failure,
        // so nothing goes on as if the files were back.
        if !preview.can_rewind {
            return Err(preview
                .error
                .unwrap_or_else(|| "Claude Code has no checkpoint for that message.".to_owned()));
        }
        if preview.files_changed.is_empty() {
            return Ok(preview);
        }
        // A turn of its own: it holds the conversation while files change,
        // and its record says what went back.
        let turn = self
            .begin_turn("/rewind".to_owned(), Vec::new(), None, None)
            .await
            .map_err(|_| WAIT.to_owned())?;
        let restored = self.ask(turn_id, false).await.and_then(|reply| {
            if reply.get("canRewind").and_then(Value::as_bool) == Some(false) {
                Err(reply
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("it has no checkpoint for that message")
                    .to_owned())
            } else {
                Ok(reply)
            }
        });
        match restored {
            Ok(reply) => {
                let mut done = RewindFilesResponse {
                    skipped: reply
                        .get("skippedLinks")
                        .and_then(Value::as_u64)
                        .filter(|count| *count > 0),
                    ..preview
                };
                let (text, status) = match done.skipped {
                    Some(skipped) => {
                        // The real response has a count without filenames or
                        // line totals. The preview cannot identify what went back.
                        done.insertions = None;
                        done.deletions = None;
                        let note = skipped_note(skipped);
                        if skipped >= file_count {
                            let text = format!("No files were confirmed restored. {note}");
                            done.can_rewind = false;
                            done.error = Some(text.clone());
                            (text, TurnStatus::Failed)
                        } else {
                            (note, TurnStatus::Completed)
                        }
                    }
                    None => (
                        crate::file_rewind::restored(&done, position),
                        TurnStatus::Completed,
                    ),
                };
                self.emit(Some(turn.clone()), SessionEventKind::CommandOutput { text })
                    .await;
                self.finish_turn_locked(&turn, status, "client_command".to_owned())
                    .await;
                Ok(done)
            }
            Err(error) => {
                self.finish_turn_locked(&turn, TurnStatus::Failed, error.clone())
                    .await;
                Err(format!("Claude Code did not restore the files: {error}"))
            }
        }
    }

    async fn workspace_refusal(
        &self,
        turn: &TurnId,
        workspace: &AgentPath,
        known_turn: bool,
    ) -> Option<RewindFilesResponse> {
        let root = self.event_journal.root().to_owned();
        let session_id = self.event_journal.session_id().clone();
        let native_id = self.native_session_id.clone();
        let turn = turn.clone();
        let current = workspace.clone();
        let required = tokio::task::spawn_blocking(move || {
            crate::conversation_directory::claude_checkpoint_workspace(
                &root,
                &session_id,
                &native_id,
                &turn,
                &current,
                known_turn,
            )
        })
        .await
        .ok()
        .flatten();
        match required {
            Some(required) if crate::path_guard::same_folder(
                Path::new(required.as_str()), Path::new(workspace.as_str()),
            ) => None,
            Some(required) => Some(refusal(
                format!(
                    "This message was sent in {}. Return to that folder to restore its files.",
                    required.as_str(),
                ),
                Some(required),
            )),
            None => Some(refusal(
                "Synchord could not determine where this message was sent, so it cannot restore its files.".to_owned(),
                None,
            )),
        }
    }

    async fn ask(&self, turn_id: &TurnId, dry_run: bool) -> Result<Value, String> {
        let mut request = json!({"subtype": "rewind_files", "user_message_id": turn_id.as_str()});
        if dry_run {
            request["dry_run"] = Value::Bool(true);
        }
        self.call_control(request).await
    }
}

fn skipped_note(count: u64) -> String {
    let files = if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{count} files")
    };
    format!(
        "Claude Code skipped {files} during file restore. It skips a path when it is a symlink, \
         hard link, or other non-regular file, its parent now resolves to a different directory, \
         it passes through a link in a directory writable by sandboxed commands, or its backup \
         cannot be read safely."
    )
}

fn refusal(error: String, required_workspace_path: Option<AgentPath>) -> RewindFilesResponse {
    RewindFilesResponse {
        can_rewind: false,
        error: Some(error),
        required_workspace_path,
        files_changed: Vec::new(),
        insertions: None,
        deletions: None,
        changed_outside: Vec::new(),
        skipped: None,
        with_conversation_only: false,
    }
}

fn preview_paths(reply: &Value) -> impl Iterator<Item = &str> {
    reply
        .get("filesChanged")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
}

/// Claude Code's answer in Synchord's terms; a refusal is an answer too.
fn answer(reply: Result<Value, String>, workspace: &str) -> RewindFilesResponse {
    let reply = match reply {
        Ok(reply) => reply,
        Err(error) => return refusal(error, None),
    };
    let prefix = format!("{}/", workspace.trim_end_matches(['/', '\\']));
    RewindFilesResponse {
        can_rewind: reply.get("canRewind").and_then(Value::as_bool) == Some(true),
        error: reply
            .get("error")
            .and_then(Value::as_str)
            .map(|error| crate::tool_text::truncate_line(error, 512)),
        required_workspace_path: None,
        files_changed: preview_paths(&reply)
            .take(512)
            .map(|path| path.strip_prefix(&prefix).unwrap_or(path).to_owned())
            .collect(),
        insertions: reply.get("insertions").and_then(Value::as_u64),
        deletions: reply.get("deletions").and_then(Value::as_u64),
        changed_outside: Vec::new(),
        skipped: None,
        with_conversation_only: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answers Claude Code 2.1.280 gave on 2026-09-26.
    #[test]
    fn a_checkpoint_lists_its_files_inside_the_workspace_and_a_missing_one_says_why() {
        let preview = answer(
            Ok(
                json!({"canRewind": true, "filesChanged": ["/w/ws/notes.txt", "/elsewhere/x.txt"],
                "insertions": 1, "deletions": 1}),
            ),
            "/w/ws",
        );
        assert!(preview.can_rewind);
        assert_eq!(preview.files_changed, ["notes.txt", "/elsewhere/x.txt"]);
        assert_eq!((preview.insertions, preview.deletions), (Some(1), Some(1)));
        let missing = answer(
            Ok(json!({"canRewind": false, "error": "No file checkpoint found for this message."})),
            "/w/ws",
        );
        assert!(!missing.can_rewind);
        assert_eq!(
            missing.error.as_deref(),
            Some("No file checkpoint found for this message.")
        );
        let refused = answer(
            Err("No file checkpoint found for this message.".to_owned()),
            "/w",
        );
        assert!(!refused.can_rewind && refused.error.is_some());
    }
}
