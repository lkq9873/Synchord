//! Display patches from native before/after text and reported tool patches.
//! Never inspect the workspace or treat the current Git diff as turn evidence.
use std::collections::VecDeque;

use synchord_protocol::{
    FileChangeKind, SessionEventKind, ToolCallId, ToolCallStatus, ToolDetail, ToolFileChange,
    ToolText, TurnId,
};

use crate::tool_text;

const MAX_TURNS: usize = 8;
const MAX_CALLS: usize = 512;

/// Quote paths so a newline in a file name cannot become a patch header.
pub(crate) fn path_label(path: &str) -> String {
    if path
        .chars()
        .any(|c| c.is_control() || c == '"' || c == '\\')
    {
        serde_json::to_string(path).expect("path serializes")
    } else {
        path.to_owned()
    }
}

pub(crate) fn headers(path: &str, kind: &FileChangeKind, moved: Option<&str>) -> String {
    let old = if *kind == FileChangeKind::Added {
        "/dev/null".into()
    } else {
        path_label(&format!("a/{path}"))
    };
    let new = if *kind == FileChangeKind::Deleted {
        "/dev/null".into()
    } else {
        path_label(&format!("b/{}", moved.unwrap_or(path)))
    };
    format!("--- {old}\n+++ {new}\n")
}

/// A linear, bounded display diff. Common prefix/suffix have three lines of
/// context; the changed middle is a single replacement hunk, avoiding a
/// quadratic diff algorithm on vendor-supplied text.
pub(crate) fn from_text(path: &str, kind: &FileChangeKind, old: &str, new: &str) -> ToolText {
    if old.len().saturating_add(new.len()) > 4 * 1024 * 1024 {
        return ToolText {
            text: format!(
                "{}# Before/after text exceeds the display capacity\n",
                headers(path, kind, None)
            ),
            omitted_bytes: Some(old.len() as u64 + new.len() as u64),
            output_readable: false,
        };
    }
    if old == new {
        // Creating/deleting an empty file still reports a file change. Only
        // its headers are known; do not invent a file mode or Git object id.
        let text = if matches!(kind, FileChangeKind::Added | FileChangeKind::Deleted) {
            headers(path, kind, None)
        } else {
            String::new()
        };
        return tool_text::head(&text, tool_text::FILE_DIFF_LIMIT);
    }
    let before: Vec<_> = old.split_inclusive('\n').collect();
    let after: Vec<_> = new.split_inclusive('\n').collect();
    let common = before
        .iter()
        .zip(&after)
        .take_while(|(a, b)| a == b)
        .count();
    let suffix = before[common..]
        .iter()
        .rev()
        .zip(after[common..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let start = common.saturating_sub(3);
    let before_end = (before.len() - suffix + 3).min(before.len());
    let after_end = (after.len() - suffix + 3).min(after.len());
    let old_count = before_end - start;
    let new_count = after_end - start;
    let mut body = headers(path, kind, None);
    body.push_str(&format!(
        "@@ -{},{} +{},{} @@\n",
        if old_count == 0 { start } else { start + 1 },
        old_count,
        if new_count == 0 { start } else { start + 1 },
        new_count
    ));
    let mut line = |prefix: char, text: &str| {
        body.push(prefix);
        body.push_str(text);
        if !text.ends_with('\n') {
            body.push_str("\n\\ No newline at end of file\n");
        }
    };
    for text in &before[start..common] {
        line(' ', text);
    }
    for text in &before[common..before.len() - suffix] {
        line('-', text);
    }
    for text in &after[common..after.len() - suffix] {
        line('+', text);
    }
    for text in &after[after.len() - suffix..after_end] {
        line(' ', text);
    }
    tool_text::head(&body, tool_text::FILE_DIFF_LIMIT)
}

#[derive(Default)]
pub(crate) struct ReportedDiffs {
    turns: VecDeque<Turn>,
}

struct Turn {
    id: TurnId,
    calls: Vec<(ToolCallId, ToolText)>,
    calls_omitted: bool,
    last: Option<ToolText>,
}

impl ReportedDiffs {
    pub(crate) fn observe(
        &mut self,
        id: Option<&TurnId>,
        event: &SessionEventKind,
    ) -> Option<SessionEventKind> {
        let id = id?;
        let SessionEventKind::ToolCall {
            tool_call_id,
            status: ToolCallStatus::Completed,
            detail: Some(ToolDetail::FileChanges { changes }),
            ..
        } = event
        else {
            return None;
        };
        if !self.turns.iter().any(|turn| &turn.id == id) {
            if self.turns.len() == MAX_TURNS {
                self.turns.pop_front();
            }
            self.turns.push_back(Turn {
                id: id.clone(),
                calls: vec![],
                calls_omitted: false,
                last: None,
            });
        }
        let turn = self.turns.iter_mut().find(|turn| &turn.id == id)?;
        let mut body = combine(changes);
        let held: usize = turn
            .calls
            .iter()
            .filter(|(call, _)| call != tool_call_id)
            .map(|(_, body)| body.text.len())
            .sum();
        let shown = tool_text::head(&body.text, tool_text::TURN_DIFF_LIMIT.saturating_sub(held));
        let omitted = body
            .omitted_bytes
            .unwrap_or(0)
            .saturating_add(shown.omitted_bytes.unwrap_or(0));
        body = ToolText {
            omitted_bytes: (omitted > 0).then_some(omitted),
            ..shown
        };
        if let Some((_, old)) = turn.calls.iter_mut().find(|(call, _)| call == tool_call_id) {
            *old = body;
        } else if turn.calls.len() < MAX_CALLS {
            turn.calls.push((tool_call_id.clone(), body));
        } else {
            turn.calls_omitted = true;
        }
        let mut text = String::new();
        let mut omitted = 0u64;
        for (_, body) in &turn.calls {
            let remaining = tool_text::TURN_DIFF_LIMIT.saturating_sub(text.len());
            let shown = tool_text::head(&body.text, remaining);
            text.push_str(&shown.text);
            omitted = omitted
                .saturating_add(body.omitted_bytes.unwrap_or(0))
                .saturating_add(shown.omitted_bytes.unwrap_or(0));
        }
        if turn.calls_omitted {
            let notice = "# Further reported tool patches omitted (capacity reached)\n";
            let room = tool_text::TURN_DIFF_LIMIT - notice.len();
            let shown = tool_text::head(&text, room);
            omitted = omitted.saturating_add(shown.omitted_bytes.unwrap_or(0));
            text = shown.text + notice;
        }
        let diff = ToolText {
            text,
            omitted_bytes: (omitted > 0).then_some(omitted),
            output_readable: false,
        };
        if turn.last.as_ref() == Some(&diff) {
            return None;
        }
        turn.last = Some(diff.clone());
        Some(SessionEventKind::TurnDiffUpdated { diff: Some(diff) })
    }
}

pub(crate) fn combine(changes: &[ToolFileChange]) -> ToolText {
    let mut text = String::new();
    let mut omitted = 0u64;
    for change in changes {
        let body = match &change.diff {
            Some(diff) => {
                omitted = omitted.saturating_add(diff.omitted_bytes.unwrap_or(0));
                if diff.text.is_empty() {
                    continue;
                }
                if diff.text.starts_with("--- ") || diff.text.starts_with("diff --git ") {
                    diff.text.clone()
                } else {
                    headers(&change.path, &change.change, change.move_path.as_deref()) + &diff.text
                }
            }
            None => format!("# Diff unavailable for {}\n", path_label(&change.path)),
        };
        let shown = tool_text::head(&body, tool_text::TURN_DIFF_LIMIT.saturating_sub(text.len()));
        text.push_str(&shown.text);
        omitted = omitted.saturating_add(shown.omitted_bytes.unwrap_or(0));
        if !text.ends_with('\n') && text.len() < tool_text::TURN_DIFF_LIMIT {
            text.push('\n');
        }
    }
    ToolText {
        text,
        omitted_bytes: (omitted > 0).then_some(omitted),
        output_readable: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(id: &ToolCallId, path: &str, body: Option<&str>) -> SessionEventKind {
        SessionEventKind::ToolCall {
            tool_call_id: id.clone(),
            title: "Edit".into(),
            status: ToolCallStatus::Completed,
            kind: None,
            detail: Some(ToolDetail::FileChanges {
                changes: vec![ToolFileChange {
                    path: path.into(),
                    change: FileChangeKind::Modified,
                    move_path: None,
                    diff: body.map(|body| tool_text::head(body, tool_text::FILE_DIFF_LIMIT)),
                }],
            }),
        }
    }
    fn text(event: Option<SessionEventKind>) -> ToolText {
        let Some(SessionEventKind::TurnDiffUpdated { diff: Some(diff) }) = event else {
            panic!("no diff")
        };
        diff
    }
    #[test]
    fn revisions_replace_and_turns_keep_their_own_evidence() {
        assert!(
            from_text("empty.txt", &FileChangeKind::Added, "", "")
                .text
                .contains("+++ b/empty.txt")
        );
        assert!(
            from_text("empty.txt", &FileChangeKind::Modified, "", "")
                .text
                .is_empty()
        );
        let mut diffs = ReportedDiffs::default();
        let a = TurnId::new();
        let b = TurnId::new();
        let call = ToolCallId::new();
        let first = edit(&call, "a.txt", Some("@@ -1 +1 @@\n-one\n+two\n"));
        assert!(text(diffs.observe(Some(&a), &first)).text.contains("+two"));
        assert!(
            diffs.observe(Some(&a), &first).is_none(),
            "duplicate native update"
        );
        let changed = edit(&call, "a.txt", Some("@@ -1 +1 @@\n-one\n+three\n"));
        let revised = text(diffs.observe(Some(&a), &changed));
        assert!(revised.text.contains("+three") && !revised.text.contains("+two"));
        let other = text(diffs.observe(Some(&b), &edit(&call, "b.txt", None)));
        assert!(other.text.contains("Diff unavailable for b.txt"));
        assert!(!other.text.contains("a.txt"));
        assert!(
            text(diffs.observe(Some(&a), &edit(&call, "a.txt", Some(""))))
                .text
                .is_empty(),
            "explicit empty replacement clears old evidence"
        );
        let mut pending = first;
        if let SessionEventKind::ToolCall { status, .. } = &mut pending {
            *status = ToolCallStatus::Pending;
        }
        assert!(
            diffs.observe(Some(&a), &pending).is_none(),
            "approval is not an applied edit"
        );
    }

    #[test]
    fn large_unicode_patches_have_bounded_state_and_keep_omission_counts() {
        let mut diffs = ReportedDiffs::default();
        let turn = TurnId::new();
        for _ in 0..20 {
            let patch = format!("@@ -1 +1 @@\n-old\n+{}\n", "漢".repeat(30_000));
            let diff = text(diffs.observe(
                Some(&turn),
                &edit(&ToolCallId::new(), "file.txt", Some(&patch)),
            ));
            assert!(diff.text.len() <= tool_text::TURN_DIFF_LIMIT);
            assert!(diff.omitted_bytes.unwrap() > 0);
        }
        let held: usize = diffs.turns[0]
            .calls
            .iter()
            .map(|(_, diff)| diff.text.len())
            .sum();
        assert!(held <= tool_text::TURN_DIFF_LIMIT);
        assert_eq!(path_label("odd\nname"), "\"odd\\nname\"");
    }

    #[tokio::test]
    async fn before_after_patches_apply_to_the_reported_before_image() {
        use std::{process::Stdio, time::Duration};
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            process::Command,
        };
        for (old, new) in [
            ("one\ntwo\n", "one\n三\n"),
            ("old", "new"),
            ("1\n2\n3\n4\n5\n6\n7\n8\n", "1\n2\n3\nnew\n5\n6\n7\n8\n"),
            ("one\r\ntwo\r\n", "one\r\nthree\r\n"),
            ("one\n", ""),
            ("", "new\n"),
        ] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("file.txt");
            std::fs::write(&path, old).unwrap();
            let patch = from_text("file.txt", &FileChangeKind::Modified, old, new);
            let mut command = Command::new("git");
            command
                .args(["apply", "--no-index", "--whitespace=nowarn", "-"])
                .current_dir(root.path())
                .env("HOME", root.path())
                .env("USERPROFILE", root.path())
                .env("GIT_CONFIG_GLOBAL", root.path().join("no-global-config"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            let output = tokio::time::timeout(Duration::from_secs(20), async {
                let mut process = crate::process_tree::ProcessTree::spawn(&mut command).unwrap();
                process
                    .stdin()
                    .unwrap()
                    .write_all(patch.text.as_bytes())
                    .await
                    .unwrap();
                let mut stderr = process.stderr().unwrap();
                let mut bytes = Vec::new();
                let (status, _) =
                    tokio::try_join!(process.wait(), stderr.read_to_end(&mut bytes)).unwrap();
                std::process::Output {
                    status,
                    stdout: Vec::new(),
                    stderr: bytes,
                }
            })
            .await
            .expect("bounded patch application");
            assert!(
                output.status.success(),
                "{}\n{}",
                patch.text,
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(std::fs::read_to_string(path).unwrap(), new);
        }
    }
}
