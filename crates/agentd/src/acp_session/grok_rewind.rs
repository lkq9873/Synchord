//! Grok Build's rewind points as the rewind dialog's file checkpoints (C9).
//!
//! `_x.ai/rewind/points {sessionId}` lists a point for each prompt Grok holds:
//! `prompt_index`, `created_at`, `num_file_snapshots`, `has_file_changes` and
//! `prompt_preview`. `_x.ai/rewind/execute {sessionId, targetPromptIndex,
//! mode, force}` restores to before that prompt (1.0.41, loopback models
//! endpoint; its source, upstream `036a5d83`). Without `force` it
//! only previews: the files that would go back, `clean_files` as Grok left
//! them and `conflicts` changed since. With `force` it restores them, from
//! every point at or after the target. Mode `files_only` leaves the
//! conversation alone; `conversation_only` takes the prompt and everything
//! after it out of Grok's conversation, leaving the files (1.0.46).
//!
//! For the files, a message's point is found by time. A point with file
//! snapshots made once the message's turn began belongs to that turn or a
//! later one, so restoring from the first of them puts every file back as it
//! was before the turn. Counting prompts would not line up: `/goal` prompts
//! make no point, and Synchord's own commands send none. For the
//! conversation, a message's prompt is found among Grok's by its words
//! (`grok_prompts`).
//!
//! 2.x goes back in the conversation only. Its points never have files, so a
//! message that changed some looks like one that changed none, and asked to
//! restore them, a preview included, it answers `-32602`, "this backend
//! rewinds the conversation only; files stay as they are" (2.0.6).

use std::path::Path;

use serde_json::{Value, json};
use synchord_protocol::{
    RewindFilesResponse, RpcTransportError, SessionEventKind, SessionId, TurnId, TurnStatus,
};

use super::AcpSession;
use crate::tool_text::truncate_line;

const WAIT: &str = "Wait for the turn to end before restoring files.";
const FILES_LISTED: usize = 512;
const FILES_STAY: &str =
    "Grok Build 2.x goes back in the conversation only, and leaves the files as they are.";

fn files_stay(error: &RpcTransportError) -> bool {
    matches!(
        error,
        RpcTransportError::Remote { code: -32602, data: Some(Value::String(reason)), .. }
            if reason.contains("rewinds the conversation only")
    )
}

/// When Synchord began `turn`, from the conversation's journal.
fn turn_started_ms(root: &Path, session: &SessionId, turn: &TurnId) -> Option<u64> {
    crate::event_journal::read_turn(root, session, turn)
        .into_iter()
        .find_map(|event| match event.event {
            SessionEventKind::TurnTiming {
                started_at_unix_ms, ..
            } => Some(started_at_unix_ms),
            _ => None,
        })
}

/// The first point with file snapshots made at or after `started_ms`; none
/// when no file changed since. A point with snapshots whose time cannot be
/// read refuses: it could be the turn's.
pub(super) fn rewind_target(points: &Value, started_ms: u64) -> Result<Option<u64>, String> {
    let points = points
        .get("rewind_points")
        .and_then(Value::as_array)
        .ok_or("Grok Build did not list its rewind points.")?;
    let mut target: Option<u64> = None;
    for point in points {
        if point.get("has_file_changes").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let index = point
            .get("prompt_index")
            .and_then(Value::as_u64)
            .ok_or("Grok Build listed a rewind point without its index.")?;
        let made = point
            .get("created_at")
            .and_then(Value::as_str)
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .map(|at| at.timestamp_millis())
            .ok_or("Grok Build did not say when one of its rewind points was made.")?;
        if made >= i64::try_from(started_ms).unwrap_or(i64::MAX) {
            target = Some(target.map_or(index, |target| target.min(index)));
        }
    }
    Ok(target)
}

/// Grok's preview or restore in Synchord's terms, paths relative to the
/// workspace when inside it.
pub(super) fn rewind_answer(reply: &Value, workspace: &str) -> RewindFilesResponse {
    let prefix = format!("{}/", workspace.trim_end_matches(['/', '\\']));
    let paths = |values: Option<&Value>, key: Option<&str>| -> Vec<String> {
        values
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(|value| match key {
                Some(key) => value.get(key).and_then(Value::as_str),
                None => value.as_str(),
            })
            .take(FILES_LISTED)
            .map(|path| path.strip_prefix(&prefix).unwrap_or(path).to_owned())
            .collect()
    };
    let reverted = paths(reply.get("reverted_files"), None);
    let clean = paths(reply.get("clean_files"), None);
    let conflicts = paths(reply.get("conflicts"), Some("path"));
    let mut files = if reverted.is_empty() { clean } else { reverted };
    for path in &conflicts {
        if !files.contains(path) {
            files.push(path.clone());
        }
    }
    // Asking to confirm the conflicts is how a preview reports them.
    let error = reply
        .get("error")
        .and_then(Value::as_str)
        .filter(|_| files.is_empty())
        .map(|error| truncate_line(error, 512));
    RewindFilesResponse {
        required_workspace_path: None,
        can_rewind: error.is_none(),
        error,
        files_changed: files,
        insertions: None,
        deletions: None,
        changed_outside: conflicts,
        skipped: None,
        with_conversation_only: false,
    }
}

impl AcpSession {
    /// What restoring the files to before `turn_id` changes (`dry_run`), or
    /// the restore itself, recorded as a turn of its own saying which files
    /// went back.
    pub(crate) async fn rewind_grok_files(
        &self,
        turn_id: &TurnId,
        dry_run: bool,
    ) -> Result<RewindFilesResponse, String> {
        let (session, workspace, position) = {
            let snapshot = self.snapshot.lock().await;
            let position = snapshot
                .turns
                .iter()
                .position(|turn| &turn.turn_id == turn_id)
                .map(|index| index + 1);
            (
                snapshot.session_id.clone(),
                snapshot.workspace_path.as_str().to_owned(),
                position,
            )
        };
        if position.is_none() {
            return Err("That message is not part of this conversation.".to_owned());
        }
        if self.current_turn.lock().await.is_some() {
            return Err(WAIT.to_owned());
        }
        let Some(started) = turn_started_ms(self.event_journal.root(), &session, turn_id) else {
            let unknown = "Synchord has no start time for that message, so it cannot tell which of Grok Build's rewind points follow it.";
            if !dry_run {
                return Err(unknown.to_owned());
            }
            return Ok(RewindFilesResponse {
                required_workspace_path: None,
                can_rewind: false,
                error: Some(
                    "Synchord has no start time for that message, so it cannot tell which of Grok Build's rewind points follow it."
                        .to_owned(),
                ),
                files_changed: Vec::new(),
                insertions: None,
                deletions: None,
                changed_outside: Vec::new(),
                skipped: None,
                with_conversation_only: false,
            });
        };
        let points = self.rewind_call("_x.ai/rewind/points", json!({})).await?;
        let Some(target) = rewind_target(&points, started)? else {
            if self.grok_leaves_files(&points).await {
                if !dry_run {
                    return Err(FILES_STAY.to_owned());
                }
                return Ok(RewindFilesResponse {
                    required_workspace_path: None,
                    can_rewind: false,
                    error: Some(FILES_STAY.to_owned()),
                    files_changed: Vec::new(),
                    insertions: None,
                    deletions: None,
                    changed_outside: Vec::new(),
                    skipped: None,
                    with_conversation_only: false,
                });
            }
            // No file changed since that message.
            return Ok(RewindFilesResponse {
                required_workspace_path: None,
                can_rewind: true,
                error: None,
                files_changed: Vec::new(),
                insertions: None,
                deletions: None,
                changed_outside: Vec::new(),
                skipped: None,
                with_conversation_only: false,
            });
        };
        let preview = rewind_answer(&self.rewind_execute(target, false).await?, &workspace);
        if dry_run {
            return Ok(preview);
        }
        // Asked to restore, with nothing to restore from: said as a failure,
        // so nothing goes on as if the files were back.
        if !preview.can_rewind {
            return Err(preview
                .error
                .unwrap_or_else(|| "Grok Build has no rewind point for that message.".to_owned()));
        }
        if preview.files_changed.is_empty() {
            return Ok(preview);
        }
        // A turn of its own: it holds the conversation while files change,
        // and its record says what went back.
        let turn = TurnId::new();
        {
            let mut current = self.current_turn.lock().await;
            if current.is_some() {
                return Err(WAIT.to_owned());
            }
            *current = Some(turn.clone());
        }
        self.cancel_requested.lock().await.take();
        self.emit(
            Some(turn.clone()),
            SessionEventKind::TurnStarted {
                prompt: "/rewind".to_owned(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                skill: None,
                origin: None,
            },
        )
        .await;
        let restored = self.rewind_execute(target, true).await.and_then(|reply| {
            if reply.get("success").and_then(Value::as_bool) == Some(true) {
                Ok(rewind_answer(&reply, &workspace))
            } else {
                Err(reply.get("error").and_then(Value::as_str).map_or_else(
                    || "Grok Build did not restore the files.".to_owned(),
                    |error| format!("Grok Build did not restore the files: {error}"),
                ))
            }
        });
        let mut current = self.current_turn.lock().await;
        let (output, status) = match &restored {
            Ok(done) => (
                crate::file_rewind::restored(done, position),
                TurnStatus::Completed,
            ),
            Err(error) => (error.clone(), TurnStatus::Failed),
        };
        self.emit(
            Some(turn.clone()),
            SessionEventKind::CommandOutput { text: output },
        )
        .await;
        self.emit(
            Some(turn.clone()),
            SessionEventKind::TurnCompleted {
                status,
                // Synchord's own: no prompt of Grok's, so forks skip it.
                stop_reason: "client_command".to_owned(),
            },
        )
        .await;
        if current.as_ref() == Some(&turn) {
            *current = None;
        }
        restored
    }

    /// Put the conversation back to before `turn_id`'s message, in place, as
    /// Grok's own `/rewind` does: mode `conversation_only`, the files being
    /// the rewind dialog's to restore. The record keeps the turns and marks
    /// them rewound.
    pub(crate) async fn rewind_grok_conversation(
        &self,
        turn_id: &TurnId,
    ) -> Result<synchord_protocol::RewindConversationResponse, String> {
        if self.current_turn.lock().await.is_some() {
            return Err("Wait for the turn to end before rewinding.".to_owned());
        }
        let session = self.snapshot.lock().await.session_id.clone();
        let events = crate::event_journal::read_session(self.event_journal.root(), &session);
        let prompt = events
            .iter()
            .find_map(|event| match &event.event {
                SessionEventKind::TurnStarted { prompt, .. }
                    if event.turn_id.as_ref() == Some(turn_id) =>
                {
                    Some(prompt.clone())
                }
                _ => None,
            })
            .ok_or("That message is not part of this conversation.")?;
        let held = crate::session::held_turns(&events);
        let from = held
            .iter()
            .position(|turn| &turn.id == turn_id)
            .ok_or("That message was taken out of the conversation by an earlier rewind.")?;
        let points = self.rewind_call("_x.ai/rewind/points", json!({})).await?;
        let index = super::grok_prompts::rewind_index(&points, &held[from..])?;
        let reply = self
            .rewind_call(
                "_x.ai/rewind/execute",
                json!({"targetPromptIndex": index, "mode": "conversation_only", "force": true}),
            )
            .await?;
        if reply.get("success").and_then(Value::as_bool) != Some(true) {
            return Err(reply.get("error").and_then(Value::as_str).map_or_else(
                || "Grok Build did not rewind its conversation.".to_owned(),
                |error| format!("Grok Build did not rewind its conversation: {error}"),
            ));
        }
        self.emit(
            None,
            SessionEventKind::ConversationRewound {
                to_before: turn_id.clone(),
            },
        )
        .await;
        Ok(synchord_protocol::RewindConversationResponse {
            prefill: Some(prompt).filter(|prompt| !prompt.trim().is_empty()),
            restored_files: Vec::new(),
        })
    }

    /// Whether this Grok Build restores no files, asked with a preview, which
    /// changes nothing: where no point has files, only its answer tells a
    /// conversation that changed none from a Grok Build that keeps none.
    async fn grok_leaves_files(&self, points: &Value) -> bool {
        let Some(last) = points
            .get("rewind_points")
            .and_then(Value::as_array)
            .and_then(|points| points.last())
            .and_then(|point| point.get("prompt_index"))
            .and_then(Value::as_u64)
        else {
            return false;
        };
        let asked = self.acp.call(
            "_x.ai/rewind/execute",
            json!({
                "sessionId": self.acp_session_id.as_ref(),
                "targetPromptIndex": last, "mode": "files_only", "force": false
            }),
        );
        match tokio::time::timeout(std::time::Duration::from_secs(60), asked).await {
            Ok(Err(error)) => files_stay(&error),
            _ => false,
        }
    }

    async fn rewind_execute(&self, target: u64, force: bool) -> Result<Value, String> {
        self.rewind_call(
            "_x.ai/rewind/execute",
            json!({"targetPromptIndex": target, "mode": "files_only", "force": force}),
        )
        .await
    }

    async fn rewind_call(&self, method: &str, mut params: Value) -> Result<Value, String> {
        params["sessionId"] = json!(self.acp_session_id.as_ref());
        tokio::time::timeout(
            std::time::Duration::from_secs(60),
            self.acp.call(method, params),
        )
        .await
        .map_err(|_| "Grok Build did not answer about its rewind points in time.".to_owned())?
        .map_err(|error| format!("Grok Build could not rewind: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only 2.0.6's own words for it: any other refusal says nothing of files.
    #[test]
    fn only_2xs_own_answer_says_that_files_stay() {
        let refusal = |code, data: Value| RpcTransportError::Remote {
            code,
            message: "Invalid params".into(),
            data: Some(data),
        };
        let words = "this backend rewinds the conversation only; files stay as they are";
        assert!(files_stay(&refusal(-32602, json!(words))));
        assert!(!files_stay(&refusal(-32603, json!(words))));
        assert!(!files_stay(&refusal(-32602, json!("unknown session id"))));
        assert!(!files_stay(&refusal(-32602, json!({"reason": words}))));
        assert!(!files_stay(&RpcTransportError::ResponseDropped));
    }

    /// Grok 1.0.41's points after two prompts that each wrote `note.txt`,
    /// with a third that wrote nothing.
    fn points() -> Value {
        json!({"rewind_points": [
            {"prompt_index": 0, "created_at": "2026-09-27T23:32:11.683830735+00:00",
             "num_file_snapshots": 1, "has_file_changes": true, "prompt_preview": "C9 WRITE FIRST"},
            {"prompt_index": 1, "created_at": "2026-09-27T23:32:12.131743888+00:00",
             "num_file_snapshots": 1, "has_file_changes": true, "prompt_preview": "C9 WRITE SECOND"},
            {"prompt_index": 2, "created_at": "", "num_file_snapshots": 0,
             "has_file_changes": false, "prompt_preview": "C9 READ"}
        ]})
    }

    #[test]
    fn a_message_rewinds_from_the_first_point_made_since_its_turn_began() {
        let millis = |at: &str| {
            chrono::DateTime::parse_from_rfc3339(at)
                .unwrap()
                .timestamp_millis() as u64
        };
        // Begun before the first write: both prompts' files go back.
        assert_eq!(
            rewind_target(&points(), millis("2026-09-27T23:32:11.600+00:00")),
            Ok(Some(0))
        );
        assert_eq!(
            rewind_target(&points(), millis("2026-09-27T23:32:11.683+00:00")),
            Ok(Some(0)),
            "the same millisecond"
        );
        assert_eq!(
            rewind_target(&points(), millis("2026-09-27T23:32:12.000+00:00")),
            Ok(Some(1))
        );
        // Nothing written since.
        assert_eq!(
            rewind_target(&points(), millis("2026-09-27T23:32:13+00:00")),
            Ok(None)
        );
        let mut unreadable = points();
        unreadable["rewind_points"][1]["created_at"] = json!("");
        assert!(rewind_target(&unreadable, 0).is_err());
        assert!(rewind_target(&json!({}), 0).is_err());
    }

    /// The previews and restore 1.0.41 answered.
    #[test]
    fn grok_previews_and_restores_read_as_file_checkpoints() {
        let preview = rewind_answer(
            &json!({"success": false, "target_prompt_index": 1, "mode": "files_only",
                "reverted_files": [], "clean_files": ["note.txt", "/w/ws/src/a.rs", "/elsewhere/b"],
                "conflicts": [], "prompt_text": null, "error": null}),
            "/w/ws",
        );
        assert!(preview.can_rewind);
        assert_eq!(
            preview.files_changed,
            ["note.txt", "src/a.rs", "/elsewhere/b"]
        );
        assert!(preview.changed_outside.is_empty());
        let conflicted = rewind_answer(
            &json!({"success": false, "clean_files": ["a.txt"],
                "conflicts": [{"path": "b.txt", "conflict_type": "modified_externally"}],
                "error": "External modifications detected. Confirm to revert anyway."}),
            "/w/ws",
        );
        assert!(conflicted.can_rewind);
        assert_eq!(conflicted.error, None);
        assert_eq!(conflicted.files_changed, ["a.txt", "b.txt"]);
        assert_eq!(conflicted.changed_outside, ["b.txt"]);
        let restored = rewind_answer(
            &json!({"success": true, "reverted_files": ["note.txt"], "clean_files": [],
                "conflicts": [], "prompt_text": "C9 WRITE SECOND", "error": null}),
            "/w/ws",
        );
        assert_eq!(restored.files_changed, ["note.txt"]);
        let refused = rewind_answer(
            &json!({"success": false, "reverted_files": [], "clean_files": [], "conflicts": [],
                "error": "Cannot rewind to prompt #3"}),
            "/w/ws",
        );
        assert!(!refused.can_rewind);
        assert_eq!(refused.error.as_deref(), Some("Cannot rewind to prompt #3"));
    }
}
