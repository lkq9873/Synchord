use std::collections::HashMap;
use std::path::Path;

use synchord_protocol::{
    ConversationMatchRange, FeedbackDiffSide, FeedbackTarget, SessionEventKind, SessionId, TurnId,
};

use crate::event_journal::{EventJournal, EventJournalError};

fn invalid(message: &str) -> EventJournalError {
    EventJournalError::Search(message.into())
}

/// Do not split a surrogate pair. Coordinates agree with conversation search.
fn utf16_slice(text: &str, offset: u32, length: u32) -> Option<&str> {
    let end = offset.checked_add(length)?;
    let mut position = 0;
    let mut start_byte = None;
    for (byte, ch) in text.char_indices() {
        if position == offset {
            start_byte = Some(byte);
        }
        if position == end {
            return start_byte.map(|start| &text[start..byte]);
        }
        position += ch.len_utf16() as u32;
    }
    if position == end {
        start_byte.map(|start| &text[start..])
    } else {
        None
    }
}

pub(super) fn answer(
    root: &Path,
    session: &SessionId,
    turn: &TurnId,
    ranges: &[ConversationMatchRange],
) -> Result<String, String> {
    if ranges.is_empty()
        || ranges.len() > 128
        || ranges.iter().any(|r| r.seq == 0 || r.length == 0)
        || ranges.windows(2).any(|pair| pair[0].seq >= pair[1].seq)
    {
        return Err("Select 1–128 ordered answer event ranges".into());
    }
    EventJournal::with_passive_history(root, session, |history| {
        let mut starts = HashMap::new();
        let mut started = None;
        let mut ended = false;
        let mut stale = false;
        let mut count = 0;
        let mut quote = String::new();
        let mut previous_selected_seq = None;
        history.visit(1, history.last_seq, |e| {
            if e.seq >= ranges[0].seq && e.seq <= ranges.last().expect("range").seq {
                if previous_selected_seq.is_some_and(|seq: u64| seq.checked_add(1) != Some(e.seq)) {
                    stale = true;
                }
                previous_selected_seq = Some(e.seq);
            }
            match &e.event {
                SessionEventKind::TurnStarted { .. } => {
                    starts.insert(e.turn_id.clone(), e.seq);
                    if e.turn_id.as_ref() == Some(turn) {
                        started = Some(e.seq);
                    }
                }
                SessionEventKind::ConversationRewound { to_before } => {
                    if let Some(start) = started
                        && starts
                            .get(&Some(to_before.clone()))
                            .is_none_or(|cut| *cut <= start)
                    {
                        stale = true;
                    }
                }
                _ => {}
            }
            if starts.len() > 100_000 {
                stale = true;
                return false;
            }
            if e.turn_id.as_ref() != Some(turn) {
                return true;
            }
            match &e.event {
                SessionEventKind::TurnCompleted { .. } => ended = true,
                SessionEventKind::TurnRetracted { .. } => stale = true,
                SessionEventKind::AgentMessageSnapshot { .. } if e.seq > ranges[0].seq => {
                    stale = true;
                }
                _ => {}
            }
            let (text, snapshot) = match &e.event {
                SessionEventKind::AgentMessageChunk { text } => (text, false),
                SessionEventKind::AgentMessageSnapshot { text } => (text, true),
                _ => return true,
            };
            // A chunk holding no words gets no range from the interface, so
            // one recorded between two named chunks is passed over. An empty
            // snapshot is a revision, never passed over.
            if !snapshot && text.is_empty() {
                return true;
            }
            if e.seq < ranges[0].seq || e.seq > ranges.last().expect("range").seq {
                return true;
            }
            let Some(range) = ranges.get(count).filter(|r| r.seq == e.seq) else {
                stale = true;
                return false;
            };
            if (count > 0 && range.offset != 0)
                || (count + 1 < ranges.len()
                    && range.offset.checked_add(range.length)
                        != u32::try_from(text.encode_utf16().count()).ok())
            {
                stale = true;
                return false;
            }
            let Some(selected) = utf16_slice(text, range.offset, range.length) else {
                stale = true;
                return false;
            };
            if quote.len() + selected.len() > 16 * 1024 {
                stale = true;
                return false;
            }
            quote.push_str(selected);
            count += 1;
            true
        })?;
        if stale || started.is_none() || !ended || count != ranges.len() {
            return Err(invalid(
                "Answer selection is unavailable, unfinished or changed; select it again",
            ));
        }
        Ok(quote)
    })
    .map_err(|e| e.to_string())
}

/// Parse only numbered content in the chosen side of a bounded, real Git hunk.
fn diff_quote(patch: &str, side: FeedbackDiffSide, start: u32, end: u32) -> Result<String, String> {
    let mut old = 0u32;
    let mut new = 0u32;
    let mut selected = Vec::new();
    let mut next = start;
    let mut in_hunk = false;
    for line in patch.lines() {
        if line.starts_with("diff --git ") {
            in_hunk = false;
        }
        if line.starts_with("@@ ") {
            in_hunk = true;
            let mut parts = line.split_whitespace();
            parts.next();
            let parse = |s: Option<&str>| {
                s.and_then(|s| s.get(1..))
                    .and_then(|s| s.split(',').next())
                    .and_then(|s| s.parse::<u32>().ok())
                    .ok_or_else(|| "Invalid diff hunk coordinates".to_owned())
            };
            old = parse(parts.next())?;
            new = parse(parts.next())?;
            continue;
        }
        if !in_hunk {
            continue;
        }
        let Some(prefix) = line.as_bytes().first() else {
            continue;
        };
        let number = match (prefix, side) {
            (b' ', FeedbackDiffSide::Old) | (b'-', FeedbackDiffSide::Old) => Some(old),
            (b' ', FeedbackDiffSide::New) | (b'+', FeedbackDiffSide::New) => Some(new),
            _ => None,
        };
        if let Some(number) = number
            && number >= start
            && number <= end
        {
            if number != next {
                return Err("Select a contiguous range of visible diff lines".into());
            }
            selected.push(&line[1..]);
            next += 1;
        }
        match prefix {
            b' ' => {
                old += 1;
                new += 1;
            }
            b'-' => old += 1,
            b'+' => new += 1,
            _ => {}
        }
    }
    if next != end + 1 {
        return Err("Selected lines are not present on this diff side".into());
    }
    Ok(selected.join("\n"))
}

pub(super) async fn validate(
    root: &Path,
    session: &SessionId,
    workspace: &Path,
    target: &FeedbackTarget,
    selected: &str,
) -> Result<(), String> {
    let actual = match target {
        FeedbackTarget::Answer { turn_id, ranges } => answer(root, session, turn_id, ranges)?,
        FeedbackTarget::Diff {
            repository,
            path,
            revision,
            layer,
            side,
            start_line,
            end_line,
        } => {
            if *start_line == 0
                || end_line < start_line
                || end_line - start_line >= 512
                || *end_line == u32::MAX
            {
                return Err("Select 1–512 numbered diff lines".into());
            }
            let primary =
                synchord_protocol::AgentPath::new(workspace.to_string_lossy().to_string())
                    .map_err(|e| e.to_string())?;
            let extra_folders = crate::session_directories::read(root, session);
            let expected =
                crate::git::resolve_session_repository_path(&primary, &extra_folders, repository)
                    .await
                    .map_err(|_| String::from("Diff belongs to another repository or worktree"))?;
            let before = crate::git::status(expected.clone())
                .await
                .map_err(|e| e.to_string())?;
            if !before.repository || before.revision != *revision {
                return Err("Diff revision changed; select it again".into());
            }
            let diff = crate::git::read_diff(expected, path.clone())
                .await
                .map_err(|e| e.to_string())?;
            if diff.truncated || diff.revision != *revision {
                return Err(
                    "Diff revision changed or the diff is truncated; select it again".into(),
                );
            }
            let patch = diff
                .hunks
                .iter()
                .filter(|h| h.layer == *layer)
                .map(|h| h.patch.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            diff_quote(&patch, *side, *start_line, *end_line)?
        }
    };
    if actual != selected {
        return Err("Selected text does not match the retained evidence".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_ranges_and_both_diff_sides_are_exact() {
        assert_eq!(utf16_slice("a😀中z", 1, 3), Some("😀中"));
        assert_eq!(utf16_slice("a😀中z", 2, 2), None);
        assert_eq!(utf16_slice("a😀中z", 1, 1), None);
        let patch = "@@ -2,3 +2,3 @@\n context\n-old\n+new\n tail\n\\ No newline at end of file\n";
        assert_eq!(
            diff_quote(patch, FeedbackDiffSide::Old, 2, 4).unwrap(),
            "context\nold\ntail"
        );
        assert_eq!(
            diff_quote(patch, FeedbackDiffSide::New, 3, 3).unwrap(),
            "new"
        );
        assert!(diff_quote(patch, FeedbackDiffSide::New, 1, 2).is_err());
    }

    #[test]
    fn an_empty_answer_chunk_between_the_ranges_does_not_void_a_selection() {
        use synchord_protocol::{SessionEvent, TurnStatus};

        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new();
        let turn = TurnId::new();
        let journal = EventJournal::open(root.path(), session.clone()).unwrap();
        let event = |seq, kind| SessionEvent {
            session_id: session.clone(),
            seq,
            turn_id: Some(turn.clone()),
            event: kind,
        };
        journal
            .append(&event(
                1,
                SessionEventKind::TurnStarted {
                    prompt: "Question".into(),
                    skill: None,
                    attachments: vec![],
                    mentions: vec![],
                    origin: None,
                },
            ))
            .unwrap();
        journal
            .append(&event(
                2,
                SessionEventKind::AgentMessageChunk {
                    text: "a😀".into()
                },
            ))
            .unwrap();
        journal
            .append(&event(
                3,
                SessionEventKind::AgentMessageChunk {
                    text: String::new(),
                },
            ))
            .unwrap();
        journal
            .append(&event(
                4,
                SessionEventKind::AgentMessageChunk {
                    text: "中z".into()
                },
            ))
            .unwrap();
        journal
            .append(&event(
                5,
                SessionEventKind::TurnCompleted {
                    status: TurnStatus::Completed,
                    stop_reason: "done".into(),
                },
            ))
            .unwrap();

        // The interface gives no range to a chunk holding no words, so a
        // passage across one names only the chunks around it.
        let ranges = [
            ConversationMatchRange {
                seq: 2,
                offset: 1,
                length: 2,
            },
            ConversationMatchRange {
                seq: 4,
                offset: 0,
                length: 1,
            },
        ];
        assert_eq!(
            answer(root.path(), &session, &turn, &ranges).unwrap(),
            "😀中"
        );
        // A range still has to run to its chunk's end when another follows.
        let short = [
            ConversationMatchRange {
                seq: 2,
                offset: 0,
                length: 2,
            },
            ConversationMatchRange {
                seq: 4,
                offset: 0,
                length: 1,
            },
        ];
        assert!(answer(root.path(), &session, &turn, &short).is_err());
    }

    #[tokio::test]
    async fn diff_evidence_accepts_attached_secondary_repository_and_rejects_unattached() {
        use std::process::Command as StdCommand;
        use synchord_protocol::{AgentPath, GitDiffLayer, RelPath};

        let temp = tempfile::tempdir().unwrap();
        let store_root = temp.path().join("store");
        let repo_a = temp.path().join("repo-a");
        let repo_b = temp.path().join("repo-b");
        let repo_c = temp.path().join("repo-c");
        std::fs::create_dir_all(&store_root).unwrap();
        std::fs::create_dir_all(&repo_a).unwrap();
        std::fs::create_dir_all(&repo_b).unwrap();
        std::fs::create_dir_all(&repo_c).unwrap();

        for repo in [&repo_a, &repo_b, &repo_c] {
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["config", "user.name", "Synchord Test"][..],
                &["config", "user.email", "synchord@example.invalid"][..],
                &["config", "core.autocrlf", "false"][..],
            ] {
                assert!(
                    StdCommand::new("git")
                        .arg("-C")
                        .arg(repo)
                        .args(args)
                        .output()
                        .unwrap()
                        .status
                        .success()
                );
            }
            std::fs::write(repo.join("lib.rs"), "line 1\n").unwrap();
            assert!(
                StdCommand::new("git")
                    .arg("-C")
                    .arg(repo)
                    .args(["add", "--", "lib.rs"])
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
            assert!(
                StdCommand::new("git")
                    .arg("-C")
                    .arg(repo)
                    .args(["commit", "-q", "-m", "initial"])
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
            std::fs::write(repo.join("lib.rs"), "line 1\nline 2\n").unwrap();
        }

        let session = SessionId::new();
        let repo_b_agent = AgentPath::new(repo_b.to_string_lossy().to_string()).unwrap();
        let repo_c_agent = AgentPath::new(repo_c.to_string_lossy().to_string()).unwrap();
        crate::session_directories::write(
            &store_root,
            &session,
            &[repo_b_agent.as_str().to_owned()],
        )
        .unwrap();

        let status_b = crate::git::status(repo_b.clone()).await.unwrap();
        let target_b = FeedbackTarget::Diff {
            repository: repo_b_agent,
            path: RelPath::new("lib.rs").unwrap(),
            revision: status_b.revision,
            layer: GitDiffLayer::Unstaged,
            side: FeedbackDiffSide::New,
            start_line: 2,
            end_line: 2,
        };
        validate(&store_root, &session, &repo_a, &target_b, "line 2")
            .await
            .unwrap();

        let status_c = crate::git::status(repo_c.clone()).await.unwrap();
        let target_c = FeedbackTarget::Diff {
            repository: repo_c_agent,
            path: RelPath::new("lib.rs").unwrap(),
            revision: status_c.revision,
            layer: GitDiffLayer::Unstaged,
            side: FeedbackDiffSide::New,
            start_line: 2,
            end_line: 2,
        };
        let err = validate(&store_root, &session, &repo_a, &target_c, "line 2")
            .await
            .unwrap_err();
        assert!(err.contains("another repository or worktree"));
    }
}
