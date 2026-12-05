//! The message that gives a round's findings back to the implementer's
//! conversation (stage 5): what the reviewer reported, the revision it
//! applies to, the brief it answered and the user's note.
use std::fmt::Write as _;

use synchord_protocol::ReviewRevision;

/// The line that begins the message; the desktop shows the turn as
/// Synchord's, with the message folded.
pub(super) const FINDINGS_MARK: &str = "Synchord review findings";

pub(super) struct Returned<'a> {
    pub(super) round: u32,
    pub(super) reviewer_agent: &'a str,
    pub(super) reviewer_title: &'a str,
    pub(super) revision: &'a ReviewRevision,
    pub(super) brief: &'a str,
    pub(super) note: Option<&'a str>,
    pub(super) findings: &'a str,
    /// The work has left the revision since, and the user returns the
    /// findings anyway: the files that differ now, when Git can say.
    pub(super) stale: Option<&'a Stale>,
}

/// How the work differs from a round's revision.
pub(super) struct Stale {
    pub(super) files: Vec<String>,
    pub(super) more: u32,
}

/// The revision a round was sent, in words.
pub(super) fn revision_words(revision: &ReviewRevision) -> String {
    if !revision.repository {
        return "no revision: the workspace is not in a Git repository".to_owned();
    }
    let Some(tree) = &revision.tree else {
        return "no revision: Synchord could not take it".to_owned();
    };
    let place = revision.branch.as_deref().map_or_else(
        || "a detached HEAD".to_owned(),
        |branch| format!("branch {branch}"),
    );
    match &revision.head {
        Some(head) => format!(
            "{place} at commit {head}, with the working tree Synchord recorded as Git tree {tree}"
        ),
        None => format!(
            "{place} before its first commit, with the working tree Synchord recorded as Git tree {tree}"
        ),
    }
}

fn quoted(text: &mut String, body: &str) {
    for line in body.trim().lines() {
        if line.is_empty() {
            text.push_str(">\n");
        } else {
            let _ = writeln!(text, "> {line}");
        }
    }
}

pub(super) fn compose(returned: &Returned<'_>) -> String {
    let mut text = String::new();
    let _ = write!(
        text,
        "{FINDINGS_MARK} · round {round}\n\n{agent} reviewed your work in its conversation \"{title}\" and reported the findings below. They apply to the revision it was sent: {revision}. Check each finding against the code before you act on it: fix what holds, say why for any you decline, then say what you changed and what you checked.\n",
        round = returned.round,
        agent = returned.reviewer_agent,
        title = returned
            .reviewer_title
            .lines()
            .next()
            .unwrap_or_default()
            .trim(),
        revision = revision_words(returned.revision),
    );
    if let Some(stale) = returned.stale {
        if stale.files.is_empty() {
            text.push_str("\nThe work has changed since that revision. Some findings may no longer apply: check each against the current code.\n");
        } else {
            let _ = writeln!(
                text,
                "\nThe work has changed since that revision; these files differ now: {}{}. Some findings may no longer apply: check each against the current code.",
                stale.files.join(", "),
                if stale.more > 0 {
                    format!(" and {} more files", stale.more)
                } else {
                    String::new()
                }
            );
        }
    }
    if let Some(note) = returned.note {
        text.push_str("\nThe user adds:\n");
        quoted(&mut text, note);
    }
    text.push_str("\nThe brief the reviewer was given:\n");
    quoted(&mut text, returned.brief);
    text.push_str("\nThe findings:\n");
    quoted(&mut text, returned.findings);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_says_whose_findings_for_which_revision_and_quotes_them() {
        let revision = ReviewRevision {
            repository: true,
            branch: Some("main".into()),
            head: Some("a".repeat(40)),
            tree: Some("b".repeat(40)),
            workspace_tree: Some("c".repeat(40)),
        };
        let text = compose(&Returned {
            round: 2,
            reviewer_agent: "Claude Code",
            reviewer_title: "Review: Parser work",
            revision: &revision,
            brief: "Check two().",
            note: Some("Only the first one matters."),
            findings: "## High\n\nsrc/lib.rs:2 two() never returns.\n\n# Heading",
            stale: None,
        });
        assert!(text.starts_with("Synchord review findings · round 2\n\nClaude Code reviewed your work in its conversation \"Review: Parser work\""), "{text}");
        assert!(
            text.contains(&format!("branch main at commit {}", "a".repeat(40))),
            "{text}"
        );
        assert!(
            text.contains(&format!("Git tree {}", "b".repeat(40))),
            "{text}"
        );
        assert!(
            text.contains("The user adds:\n> Only the first one matters.\n"),
            "{text}"
        );
        assert!(
            text.contains("The brief the reviewer was given:\n> Check two().\n"),
            "{text}"
        );
        // Quoted, so the reviewer's headings cannot pose as the message's.
        assert!(
            text.contains("> ## High\n>\n> src/lib.rs:2 two() never returns.\n>\n> # Heading\n"),
            "{text}"
        );
        let unversioned = compose(&Returned {
            note: None,
            revision: &ReviewRevision::default(),
            ..Returned {
                round: 1,
                reviewer_agent: "Codex",
                reviewer_title: "Review",
                revision: &revision,
                brief: "b",
                note: None,
                findings: "f",
                stale: None,
            }
        });
        assert!(
            unversioned.contains("no revision: the workspace is not in a Git repository"),
            "{unversioned}"
        );
        assert!(!unversioned.contains("The user adds"), "{unversioned}");
        assert!(!unversioned.contains("has changed since"), "{unversioned}");
        let stale = Stale {
            files: vec!["src/lib.rs".into(), "src/main.rs".into()],
            more: 3,
        };
        let marked = compose(&Returned {
            round: 1,
            reviewer_agent: "Codex",
            reviewer_title: "Review",
            revision: &revision,
            brief: "b",
            note: None,
            findings: "f",
            stale: Some(&stale),
        });
        assert!(
            marked.contains("The work has changed since that revision; these files differ now: src/lib.rs, src/main.rs and 3 more files."),
            "{marked}"
        );
    }
}
