//! Claude Code's `/goal` (2.1.329), bridged to Synchord's `SessionGoal`.
//!
//! Claude Code has no method for a goal and says nothing of one on its
//! stream: `/goal <condition>` and `/goal clear` are its own commands, and a
//! session-scoped Stop hook judges the condition after each turn and keeps
//! working until it is met or found impossible. What it decided is in its
//! transcript as `goal_status` attachments -- a sentinel when a goal is set
//! (`met: false`) or ends without a verdict (`met: true`); after each
//! judgement whether it is met, failed (impossible) or not yet, with its
//! reason, and on an ending its iterations, time and tokens. Claude Code
//! restores a goal from that same record when a conversation is resumed, so
//! agentd reads it there: after each turn, and once as the conversation opens.
//! Measured on 2026-11-22 in an isolated HOME
//! (a local measurement) and read from the CLI.
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use synchord_protocol::{GoalStatus, SessionEventKind, SessionGoal, SessionGoalAction, SessionId};

/// Claude Code takes a condition of any length; a goal strip shows one line.
const MAX_CONDITION_BYTES: usize = 8 * 1024;
const WAIT_FOR_TURN: &str = "Wait for the current turn to end, or stop it, first.";

/// An ended goal the person cleared from the strip. Claude Code writes
/// nothing for that clear, so the transcript still says the goal ended;
/// this is kept (and saved, below) so reading it again does not bring the
/// ended goal back.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct DismissedGoal {
    objective: String,
    /// The byte offset of the transcript line that ended the goal.
    offset: u64,
}

/// One transcript line the goal is read from: its place in the
/// `parentUuid` chain, and the verdict it carries if it is one.
struct TranscriptEntry {
    uuid: Option<String>,
    parent: Option<String>,
    logical_parent: Option<String>,
    kind: String,
    sidechain: bool,
    leaf: Option<String>,
    status: Option<Value>,
    offset: u64,
}

#[derive(Deserialize)]
struct TranscriptHeader {
    #[serde(default)]
    uuid: Option<String>,
    #[serde(rename = "parentUuid", default)]
    parent_uuid: Option<String>,
    #[serde(rename = "logicalParentUuid", default)]
    logical_parent_uuid: Option<String>,
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(rename = "isSidechain", default)]
    is_sidechain: bool,
    #[serde(rename = "leafUuid", default)]
    leaf_uuid: Option<String>,
    #[serde(default)]
    attachment: Option<Value>,
}

/// What has been read of the transcript, and the goal it says.
#[derive(Default)]
pub(super) struct GoalRecord {
    /// Bytes read so far: the transcript only grows.
    offset: u64,
    goal: Option<SessionGoal>,
    entries: Vec<TranscriptEntry>,
    /// The offset of the line that last decided `goal`.
    goal_offset: u64,
    dismissed: Option<DismissedGoal>,
}

/// The goal after one `goal_status` attachment.
pub(super) fn apply(goal: &mut Option<SessionGoal>, status: &Value) {
    let condition = status
        .get("condition")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let met = status.get("met").and_then(Value::as_bool) == Some(true);
    let failed = status.get("failed").and_then(Value::as_bool) == Some(true);
    let sentinel = status.get("sentinel").and_then(Value::as_bool) == Some(true);
    let reason = status
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|reason| !reason.is_empty())
        .map(str::to_owned);
    let objective = if condition.is_empty() {
        goal.as_ref()
            .map(|goal| goal.objective.clone())
            .unwrap_or_default()
    } else {
        condition.to_owned()
    };
    if sentinel {
        // Set, or ended without a verdict (cleared, or an unrecoverable error).
        *goal = (!met).then_some(SessionGoal {
            objective,
            status: GoalStatus::Active,
            tokens_used: None,
            token_budget: None,
            time_used_seconds: None,
            percent_complete: None,
            current_work: None,
            next_work: None,
        });
        return;
    }
    let ended = met || failed;
    *goal = Some(SessionGoal {
        objective,
        status: if met {
            GoalStatus::Complete
        } else if failed {
            GoalStatus::Blocked
        } else {
            GoalStatus::Active
        },
        tokens_used: status
            .get("tokens")
            .and_then(Value::as_u64)
            .filter(|_| ended),
        token_budget: None,
        time_used_seconds: status
            .get("durationMs")
            .and_then(Value::as_u64)
            .filter(|_| ended)
            .map(|ms| ms / 1000),
        percent_complete: None,
        // Why it is not met yet, or why it cannot be: the evaluator's words.
        current_work: if met { None } else { reason },
        next_work: None,
    });
}

/// The goal the lines say, from what came before them.
#[cfg(test)]
pub(super) fn read_lines(goal: &mut Option<SessionGoal>, text: &str) {
    for line in text.lines().filter(|line| line.contains("\"goal_status\"")) {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if entry.get("type").and_then(Value::as_str) != Some("attachment") {
            continue;
        }
        let Some(status) = entry.get("attachment") else {
            continue;
        };
        if status.get("type").and_then(Value::as_str) == Some("goal_status") {
            apply(goal, status);
        }
    }
}

impl GoalRecord {
    /// The record for one conversation, with any ended goal the person
    /// already cleared from its strip.
    pub(super) fn for_session(root: &Path, session: &SessionId) -> Self {
        Self {
            dismissed: read_dismissal(root, session),
            ..Self::default()
        }
    }

    /// Clear an ended goal from the strip alone: Claude Code has none left
    /// to clear and writes nothing, so Synchord remembers it was cleared.
    pub(super) fn dismiss_ended(&mut self) -> Option<DismissedGoal> {
        let goal = self.goal.as_ref()?;
        if !matches!(goal.status, GoalStatus::Complete | GoalStatus::Blocked) {
            return None;
        }
        let dismissed = DismissedGoal {
            objective: goal.objective.clone(),
            offset: self.goal_offset,
        };
        self.dismissed = Some(dismissed.clone());
        self.goal = None;
        Some(dismissed)
    }

    /// Read what the transcript gained, whole lines only; a shorter file was
    /// written anew and is read from its start.
    pub(super) fn read(&mut self, path: &Path) -> std::io::Result<()> {
        let mut file = std::fs::File::open(path)?;
        let length = file.metadata()?.len();
        if length < self.offset {
            self.entries.clear();
            self.offset = 0;
            self.goal = None;
            self.goal_offset = 0;
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = Vec::new();
        file.take(length - self.offset).read_to_end(&mut bytes)?;
        let Some(end) = bytes.iter().rposition(|byte| *byte == b'\n') else {
            return Ok(());
        };
        let mut line_offset = self.offset;
        for segment in bytes[..=end].split_inclusive(|byte| *byte == b'\n') {
            let line = String::from_utf8_lossy(segment);
            if (line.contains("\"goal_status\"")
                || line.contains("\"last-prompt\"")
                || line.contains("\"leafUuid\"")
                || line.contains("\"uuid\""))
                && let Ok(header) = serde_json::from_str::<TranscriptHeader>(line.trim())
            {
                let status = header.attachment.as_ref().and_then(|attachment| {
                    (attachment.get("type").and_then(Value::as_str) == Some("goal_status"))
                        .then(|| attachment.clone())
                });
                if header.uuid.is_some() || header.leaf_uuid.is_some() || status.is_some() {
                    self.entries.push(TranscriptEntry {
                        uuid: header.uuid,
                        parent: header.parent_uuid,
                        logical_parent: header.logical_parent_uuid,
                        kind: header.kind,
                        sidechain: header.is_sidechain,
                        leaf: header.leaf_uuid,
                        status,
                        offset: line_offset,
                    });
                }
            }
            line_offset += segment.len() as u64;
        }
        self.offset += end as u64 + 1;
        self.recompute();
        Ok(())
    }

    /// The goal on the conversation's current chain, as Claude Code
    /// restores it: after a rewind the lines a later turn wrote are in the
    /// file but not on the chain, and Claude Code does not follow them.
    /// A transcript with no chain ids (a stand-in's) is read in file order.
    fn recompute(&mut self) {
        let mut goal: Option<SessionGoal> = None;
        let mut goal_offset = 0_u64;
        if self.entries.iter().all(|entry| entry.uuid.is_none()) {
            for entry in &self.entries {
                if let Some(status) = &entry.status {
                    apply(&mut goal, status);
                    goal_offset = entry.offset;
                }
            }
        } else {
            let by_id: HashMap<&str, usize> = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| !entry.sidechain)
                .filter_map(|(index, entry)| entry.uuid.as_deref().map(|id| (id, index)))
                .collect();
            let mut leaf_line = None;
            let mut recorded = None;
            for (index, entry) in self.entries.iter().enumerate().rev() {
                if entry.kind == "last-prompt"
                    && let Some(target) =
                        entry.leaf.as_deref().and_then(|id| by_id.get(id).copied())
                {
                    leaf_line = Some(index);
                    recorded = Some(target);
                    break;
                }
            }
            let fallback = self.entries.iter().rposition(|entry| {
                !entry.sidechain
                    && entry.uuid.is_some()
                    && matches!(entry.kind.as_str(), "user" | "assistant" | "system")
            });
            let Some(start) = recorded.or(fallback) else {
                self.goal = None;
                self.goal_offset = 0;
                return;
            };
            let mut chain = Vec::new();
            let mut seen = HashSet::new();
            let mut current = start;
            loop {
                if !seen.insert(current) {
                    break;
                }
                chain.push(current);
                let entry = &self.entries[current];
                let parent = entry.parent.as_deref().or(entry.logical_parent.as_deref());
                let Some(next) = parent.and_then(|id| by_id.get(id).copied()) else {
                    break;
                };
                current = next;
                if chain.len() > self.entries.len() {
                    break;
                }
            }
            chain.reverse();
            // A verdict is not always an ancestor of the leaf: Claude Code
            // hangs a goal's sentinel off the entry it belongs to (the set
            // one off the start, a clear off the leaf it ends at), beside
            // the conversation's own next entry, and a turn's steps after
            // its prompt all follow the last-prompt line that named the
            // prompt. What counts, in file order, is a status on the chain
            // or hung off it, and any status after that line: a rewind
            // writes a later last-prompt naming an older leaf, so what a
            // left branch wrote stays before it and off the chain.
            let on_chain: HashSet<&str> = chain
                .iter()
                .filter_map(|index| self.entries[*index].uuid.as_deref())
                .collect();
            for (index, entry) in self.entries.iter().enumerate() {
                let Some(status) = &entry.status else {
                    continue;
                };
                if entry.sidechain {
                    continue;
                }
                let hung_on_chain = entry
                    .parent
                    .as_deref()
                    .or(entry.logical_parent.as_deref())
                    .is_some_and(|parent| on_chain.contains(parent));
                let is_on_chain = entry
                    .uuid
                    .as_deref()
                    .is_some_and(|id| on_chain.contains(id));
                let after_leaf = leaf_line.is_some_and(|line| index > line);
                if is_on_chain || hung_on_chain || entry.parent.is_none() || after_leaf {
                    apply(&mut goal, status);
                    goal_offset = entry.offset;
                }
            }
        }
        if let Some(dismissed) = self.dismissed.clone() {
            let ended = goal.as_ref().is_some_and(|goal| {
                matches!(goal.status, GoalStatus::Complete | GoalStatus::Blocked)
            });
            if ended
                && goal
                    .as_ref()
                    .is_some_and(|goal| goal.objective == dismissed.objective)
                && goal_offset <= dismissed.offset
            {
                goal = None;
            } else {
                // A later verdict, a new goal, or Claude Code's own clear
                // supersedes the person's clear of the ended one.
                self.dismissed = None;
            }
        }
        self.goal = goal;
        self.goal_offset = goal_offset;
    }
}

const DISMISSAL_DIRECTORY: &str = "claude-goal-dismissals";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DismissalRecord {
    schema_version: u32,
    session_id: SessionId,
    dismissal: DismissedGoal,
}

fn dismissal_path(root: &Path, session: &SessionId) -> PathBuf {
    root.join(DISMISSAL_DIRECTORY).join(format!(
        "{}.json",
        crate::event_journal::encoded_session_id(session)
    ))
}

fn read_dismissal(root: &Path, session: &SessionId) -> Option<DismissedGoal> {
    let bytes = std::fs::read(dismissal_path(root, session)).ok()?;
    if bytes.len() > 8192 {
        return None;
    }
    let record: DismissalRecord = serde_json::from_slice(&bytes).ok()?;
    (record.schema_version == 1 && record.session_id == *session).then_some(record.dismissal)
}

pub(super) fn save_dismissal(root: &Path, session: &SessionId, dismissed: &DismissedGoal) {
    let record = DismissalRecord {
        schema_version: 1,
        session_id: session.clone(),
        dismissal: dismissed.clone(),
    };
    let Ok(bytes) = serde_json::to_vec(&record) else {
        return;
    };
    let _ = crate::claude_settings::replace_file(&dismissal_path(root, session), &bytes);
}

/// `/goal`'s own words for an action, or why Claude Code takes none.
fn goal_prompt(action: &SessionGoalAction) -> Result<String, String> {
    match action {
        SessionGoalAction::Set { objective } => {
            let objective = objective.trim();
            if objective.is_empty()
                || objective.len() > MAX_CONDITION_BYTES
                || objective.contains('\0')
            {
                return Err("A goal needs a condition of at most 8 KiB.".to_owned());
            }
            Ok(format!("/goal {objective}"))
        }
        SessionGoalAction::Clear => Ok("/goal clear".to_owned()),
        SessionGoalAction::Pause | SessionGoalAction::Resume => Err(
            "Claude Code's goal cannot be paused or resumed: stop the turn, or clear the goal."
                .to_owned(),
        ),
        SessionGoalAction::Edit { .. } => Err(
            "Claude Code cannot change a goal's condition: clear it and set another.".to_owned(),
        ),
    }
}

impl super::ClaudeSession {
    /// Read the transcript for the goal, and say it where it changed.
    pub(super) async fn observe_goal(&self) {
        let record = self.goal_record.clone();
        let native = self.native_session_id.clone();
        // Finding the transcript reads the projects folder: off the runtime too.
        let read = tokio::task::spawn_blocking(move || {
            let path = crate::native_history::claude::transcript_path(&native)?;
            let mut record = record.blocking_lock();
            record.read(&path).ok().map(|()| record.goal.clone())
        })
        .await;
        let Ok(Some(goal)) = read else {
            return;
        };
        if self.snapshot.lock().await.goal == goal {
            return;
        }
        let turn = self.current_turn.lock().await.clone();
        self.emit(turn, SessionEventKind::GoalChanged { goal })
            .await;
    }

    /// `/goal <condition>` or `/goal clear`, sent as Claude Code's own command.
    pub(crate) async fn set_goal(
        &self,
        action: SessionGoalAction,
    ) -> Result<Option<SessionGoal>, String> {
        let prompt = goal_prompt(&action)?;
        // A turn in flight is pursuing the goal, whatever Synchord's last
        // reading of the transcript said: clearing it then is refused, not
        // answered as though there were nothing to clear.
        let running = self.current_turn.lock().await.clone();
        match &action {
            SessionGoalAction::Set { .. } => {
                if running.is_some() {
                    return Err(WAIT_FOR_TURN.to_owned());
                }
                self.observe_goal().await;
                let goal = self.snapshot.lock().await.goal.clone();
                if goal
                    .as_ref()
                    .is_some_and(|goal| goal.status == GoalStatus::Active)
                {
                    return Err(
                        "Claude Code already has a goal in progress. Clear it first with /goal clear."
                            .to_owned(),
                    );
                }
            }
            SessionGoalAction::Clear => {
                if running.is_some() {
                    return Err(WAIT_FOR_TURN.to_owned());
                }
                self.observe_goal().await;
                let goal = self.snapshot.lock().await.goal.clone();
                // An ended goal is Synchord's to clear: Claude Code removed
                // its hook when the goal ended, so `/goal clear` there finds
                // nothing, writes nothing, and the strip would keep it.
                if goal.as_ref().is_some_and(|goal| {
                    matches!(goal.status, GoalStatus::Complete | GoalStatus::Blocked)
                }) {
                    let dismissed = self.goal_record.lock().await.dismiss_ended();
                    if let Some(dismissed) = &dismissed {
                        save_dismissal(self.event_journal.root(), &self.id().await, dismissed);
                    }
                    let turn = self.current_turn.lock().await.clone();
                    self.emit(turn, SessionEventKind::GoalChanged { goal: None })
                        .await;
                    return Ok(None);
                }
                // Otherwise the clear goes to Claude Code even when Synchord
                // has no goal on record: it, not Synchord's reading, says
                // whether one is in force, and answers "No goal set" if not.
            }
            _ => {}
        }
        self.start_turn(crate::attachments::NativeTurn {
            display_prompt: prompt.clone(),
            skill: None,
            prompt,
            attachments: Vec::new(),
            origin: None,
            allow_commands: true,
            model_for_turn: None,
            images: Vec::new(),
            files: Vec::new(),
            team_context: None,
        })
        .await
        .map_err(|error| {
            if error.contains("already running") {
                WAIT_FOR_TURN.to_owned()
            } else {
                error
            }
        })?;
        if matches!(action, SessionGoalAction::Set { .. }) {
            // Claude Code writes the goal before its first step toward it:
            // read the transcript as that turn gets under way, so the strip
            // shows the goal while the turn pursues it, not only after it.
            for _ in 0..20 {
                self.observe_goal().await;
                if self
                    .snapshot
                    .lock()
                    .await
                    .goal
                    .as_ref()
                    .is_some_and(|goal| goal.status == GoalStatus::Active)
                {
                    break;
                }
                if self.current_turn.lock().await.is_none() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }
        Ok(self.snapshot.lock().await.goal.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn attachment(status: Value) -> String {
        json!({"type": "attachment", "attachment": status}).to_string()
    }

    #[test]
    fn a_goal_is_set_judged_and_ends_as_the_transcript_says() {
        let mut goal = None;
        let lines = [
            attachment(json!({"type": "goal_status", "met": false, "sentinel": true, "condition": "the README has a Usage section"})),
            json!({"type": "user", "message": {"content": "goal_status is a word here"}}).to_string(),
            attachment(json!({"type": "goal_status", "met": false, "condition": "the README has a Usage section", "reason": "It has no Usage heading yet."})),
        ]
        .join("\n");
        read_lines(&mut goal, &lines);
        let active = goal.clone().unwrap();
        assert_eq!(active.objective, "the README has a Usage section");
        assert_eq!(active.status, GoalStatus::Active);
        assert_eq!(
            active.current_work.as_deref(),
            Some("It has no Usage heading yet.")
        );
        assert_eq!(active.tokens_used, None);

        read_lines(
            &mut goal,
            &attachment(
                json!({"type": "goal_status", "met": true, "condition": "the README has a Usage section", "reason": "Done.", "iterations": 2, "durationMs": 65_400, "tokens": 12_000}),
            ),
        );
        let done = goal.clone().unwrap();
        assert_eq!(done.status, GoalStatus::Complete);
        assert_eq!(
            (done.tokens_used, done.time_used_seconds, done.current_work),
            (Some(12_000), Some(65), None)
        );

        // Impossible: blocked, with why.
        let mut failed = None;
        read_lines(
            &mut failed,
            &attachment(
                json!({"type": "goal_status", "met": false, "failed": true, "condition": "x", "reason": "The file is read-only."}),
            ),
        );
        assert_eq!(
            failed.as_ref().map(|goal| goal.status),
            Some(GoalStatus::Blocked)
        );
        assert_eq!(
            failed.unwrap().current_work.as_deref(),
            Some("The file is read-only.")
        );

        // Cleared, or ended by an unrecoverable error: no goal.
        read_lines(
            &mut goal,
            &attachment(
                json!({"type": "goal_status", "met": true, "sentinel": true, "condition": "the README has a Usage section"}),
            ),
        );
        assert_eq!(goal, None);
    }

    #[test]
    fn only_whole_new_lines_are_read_and_a_rewritten_file_from_its_start() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let set = attachment(
            json!({"type": "goal_status", "met": false, "sentinel": true, "condition": "c"}),
        );
        std::fs::write(&path, format!("{set}\n{{\"type\":\"attachment\",\"attach")).unwrap();
        let mut record = GoalRecord::default();
        record.read(&path).unwrap();
        assert_eq!(
            record.goal.as_ref().map(|goal| goal.status),
            Some(GoalStatus::Active)
        );
        let offset = record.offset;
        assert_eq!(offset as usize, set.len() + 1);
        // The half line, finished: a verdict.
        let met = attachment(
            json!({"type": "goal_status", "met": true, "condition": "c", "tokens": 5, "durationMs": 1000}),
        );
        std::fs::write(&path, format!("{set}\n{met}\n")).unwrap();
        record.read(&path).unwrap();
        assert_eq!(
            record.goal.as_ref().map(|goal| goal.status),
            Some(GoalStatus::Complete)
        );
        // Written anew, shorter: read from its start.
        std::fs::write(&path, format!("{set}\n")).unwrap();
        record.read(&path).unwrap();
        assert_eq!(
            record.goal.as_ref().map(|goal| goal.status),
            Some(GoalStatus::Active)
        );
    }

    #[test]
    fn the_goal_is_read_on_the_current_chain_not_in_file_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let entry = |value: Value| value.to_string();
        let lines = [
            entry(json!({"type": "user", "uuid": "u1", "parentUuid": null})),
            entry(json!({"type": "attachment", "uuid": "g1", "parentUuid": "u1", "attachment": {"type": "goal_status", "met": false, "sentinel": true, "condition": "c"}})),
            entry(json!({"type": "assistant", "uuid": "a1", "parentUuid": "g1"})),
            entry(json!({"type": "user", "uuid": "u2", "parentUuid": "a1"})),
            entry(json!({"type": "assistant", "uuid": "a2", "parentUuid": "u2"})),
            entry(json!({"type": "attachment", "uuid": "g2", "parentUuid": "a2", "attachment": {"type": "goal_status", "met": true, "sentinel": true, "condition": "c"}})),
            entry(json!({"type": "assistant", "uuid": "a3", "parentUuid": "g2"})),
            // Rewound to the turn before the clear: its leaf is `a1`.
            entry(json!({"type": "last-prompt", "leafUuid": "a1"})),
        ]
        .join("\n");
        std::fs::write(&path, format!("{lines}\n")).unwrap();
        let mut record = GoalRecord::default();
        record.read(&path).unwrap();
        assert_eq!(
            record.goal.as_ref().map(|goal| goal.status),
            Some(GoalStatus::Active),
            "the cleared branch is later in the file but not on the chain"
        );
    }

    #[test]
    fn a_clear_hung_off_the_leaf_is_the_goal_ending() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let entry = |value: Value| value.to_string();
        // As Claude Code 2.1.329 writes a clear between turns: no new
        // last-prompt, and the sentinel hangs off the leaf it ends at.
        let lines = [
            entry(json!({"type": "user", "uuid": "u1", "parentUuid": null})),
            entry(json!({"type": "attachment", "uuid": "g1", "parentUuid": null, "attachment": {"type": "goal_status", "met": false, "sentinel": true, "condition": "c"}})),
            entry(json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1"})),
            entry(json!({"type": "last-prompt", "leafUuid": "a1"})),
            entry(json!({"type": "attachment", "uuid": "g2", "parentUuid": "a1", "attachment": {"type": "goal_status", "met": true, "sentinel": true, "condition": "c"}})),
        ]
        .join("\n");
        std::fs::write(&path, format!("{lines}\n")).unwrap();
        let mut record = GoalRecord::default();
        record.read(&path).unwrap();
        assert_eq!(record.goal, None);
    }

    #[test]
    fn steps_after_the_last_prompt_line_say_the_goal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let entry = |value: Value| value.to_string();
        // A turn's own steps follow the last-prompt line for its prompt;
        // their verdicts hang off the turn's working entries, and a clear
        // between turns hangs off one of them too.
        let lines = [
            entry(json!({"type": "user", "uuid": "u1", "parentUuid": null})),
            entry(json!({"type": "attachment", "uuid": "g1", "parentUuid": null, "attachment": {"type": "goal_status", "met": false, "sentinel": true, "condition": "c"}})),
            entry(json!({"type": "assistant", "uuid": "a1", "parentUuid": "u1"})),
            entry(json!({"type": "last-prompt", "leafUuid": "a1"})),
            entry(json!({"type": "attachment", "uuid": "g2", "parentUuid": "working", "attachment": {"type": "goal_status", "met": false, "condition": "c", "reason": "not yet"}})),
            entry(json!({"type": "attachment", "uuid": "g3", "parentUuid": "working", "attachment": {"type": "goal_status", "met": true, "sentinel": true, "condition": "c"}})),
        ]
        .join("\n");
        std::fs::write(&path, format!("{lines}\n")).unwrap();
        let mut record = GoalRecord::default();
        record.read(&path).unwrap();
        assert_eq!(record.goal, None);
    }

    #[test]
    fn an_ended_goal_the_person_cleared_stays_cleared_when_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let set = attachment(
            json!({"type": "goal_status", "met": false, "sentinel": true, "condition": "c"}),
        );
        let met = attachment(
            json!({"type": "goal_status", "met": true, "condition": "c", "tokens": 5, "durationMs": 1000}),
        );
        std::fs::write(&path, format!("{set}\n{met}\n")).unwrap();
        let mut record = GoalRecord::default();
        record.read(&path).unwrap();
        let dismissed = record.dismiss_ended().expect("a complete goal");
        assert_eq!(record.goal, None);
        // Read again from the start, as a reopened conversation does.
        let mut reopened = GoalRecord {
            dismissed: Some(dismissed),
            ..GoalRecord::default()
        };
        reopened.read(&path).unwrap();
        assert_eq!(reopened.goal, None);
        // A goal set afterwards is a new one, not the cleared ending.
        let next = attachment(
            json!({"type": "goal_status", "met": false, "sentinel": true, "condition": "next"}),
        );
        std::fs::write(&path, format!("{set}\n{met}\n{next}\n")).unwrap();
        reopened.read(&path).unwrap();
        assert_eq!(
            reopened.goal.as_ref().map(|goal| goal.objective.as_str()),
            Some("next")
        );
    }

    #[test]
    fn claude_code_takes_set_and_clear_and_says_why_not_the_rest() {
        assert_eq!(
            goal_prompt(&SessionGoalAction::Set {
                objective: " tests pass ".into()
            })
            .unwrap(),
            "/goal tests pass"
        );
        assert_eq!(
            goal_prompt(&SessionGoalAction::Clear).unwrap(),
            "/goal clear"
        );
        assert!(
            goal_prompt(&SessionGoalAction::Set {
                objective: " ".into()
            })
            .is_err()
        );
        assert!(
            goal_prompt(&SessionGoalAction::Pause)
                .unwrap_err()
                .contains("cannot be paused")
        );
        assert!(
            goal_prompt(&SessionGoalAction::Edit {
                objective: "y".into()
            })
            .unwrap_err()
            .contains("clear it")
        );
    }
}
