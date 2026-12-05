//! The server's own turn-scoped per-file before/after text (GetTurnDiff).
use serde_json::{Value, json};
use synchord_protocol::{FileChangeKind, SessionEventKind, ToolFileChange};

use super::{connect::Client, projection::display_path};

/// `continued`: the Agent began the turn itself on a background task's or a
/// subagent's word (a `[Message]` step). The server begins its own turns only
/// at the person's words, so such a turn's diff from the server is the whole
/// run since then -- `None`, rather than earlier turns' edits as this one's.
/// Measured on 2.22.0: of a lane conversation's 17 turns, the 10
/// begun on a task's message got another boundary, the 7 begun by the person
/// none.
pub(super) async fn read(
    client: &Client,
    native: &str,
    start: u32,
    end: u32,
    continued: bool,
) -> Result<Option<SessionEventKind>, String> {
    let value = client
        .call_with_timeout(
            "GetTurnDiff",
            &json!({"conversationId":native,"stepIndex":start}),
            std::time::Duration::from_secs(3),
        )
        .await?;
    project(&value, start, end, continued)
}

fn project(
    value: &Value,
    start: u32,
    end: u32,
    continued: bool,
) -> Result<Option<SessionEventKind>, String> {
    if !value.is_object() {
        return Err("Antigravity returned an invalid turn diff".into());
    }
    let index = |name| match value.get(name) {
        None => Ok(0),
        Some(value) => value
            .as_u64()
            .ok_or("Antigravity reported an invalid turn boundary"),
    };
    let (turn_start, turn_end) = (index("turnStartIndex")?, index("turnEndIndexExclusive")?);
    if continued && turn_start < u64::from(start) && turn_end <= u64::from(end) {
        return Ok(None);
    }
    if turn_start != u64::from(start) || turn_end > u64::from(end) || turn_end < u64::from(start) {
        return Err(format!(
            "Antigravity's file diffs belong to another turn boundary (steps {turn_start} to {turn_end}, this turn {start} to {end})"
        ));
    }
    let mut files = Vec::new();
    let empty = serde_json::Map::new();
    let reported = match value.get("fileDiffs") {
        None => &empty,
        Some(value) => value
            .as_object()
            .ok_or("Antigravity did not report a valid file diff map")?,
    };
    for (path, file) in reported.iter().take(crate::tool_text::FILE_CHANGES_MAX) {
        if file.get("isArtifactFile").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let text = |key| match file.get(key) {
            None => Ok(""), // Protobuf JSON omits an empty string.
            Some(value) => value
                .as_str()
                .ok_or("Antigravity reported non-text file contents"),
        };
        let path = display_path(path);
        let old = text("originalContents")?;
        let new = text("modifiedContents")?;
        let change = if old.is_empty() {
            FileChangeKind::Added
        } else {
            FileChangeKind::Modified
        };
        let diff = crate::file_diffs::from_text(&path, &change, old, new);
        files.push(ToolFileChange {
            path,
            change,
            move_path: None,
            diff: Some(diff),
        });
    }
    let mut diff = crate::file_diffs::combine(&files);
    if reported.len() > crate::tool_text::FILE_CHANGES_MAX {
        let notice = "# Further reported files omitted (capacity reached)\n";
        let mut shown =
            crate::tool_text::head(&diff.text, crate::tool_text::TURN_DIFF_LIMIT - notice.len());
        let omitted = shown
            .omitted_bytes
            .unwrap_or(0)
            .saturating_add(diff.omitted_bytes.unwrap_or(0));
        shown.omitted_bytes = (omitted > 0).then_some(omitted);
        shown.text.push_str(notice);
        diff = shown;
    }
    Ok(Some(SessionEventKind::TurnDiffUpdated { diff: Some(diff) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_turn_identity_is_checked_and_private_artifacts_are_excluded() {
        let value = json!({"turnStartIndex":4,"turnEndIndexExclusive":8,"fileDiffs":{
            "file:///work/a.txt":{"originalContents":"old\n","modifiedContents":"new\n"},
            "file:///private/plan.md":{"isArtifactFile":true,"modifiedContents":"PRIVATE PLAN"},
        }});
        assert!(project(&value, 0, 8, false).is_err());
        assert!(project(&value, 4, 7, false).is_err());
        let Some(SessionEventKind::TurnDiffUpdated { diff: Some(diff) }) =
            project(&value, 4, 8, false).unwrap()
        else {
            panic!("no diff")
        };
        assert!(diff.text.contains("/work/a.txt") && diff.text.contains("-old\n+new"));
        assert!(!diff.text.contains("PRIVATE") && !diff.text.contains("plan.md"));
        assert!(project(&json!({"turnStartIndex":"bad"}), 0, 8, false).is_err());
        let empty = project(&json!({"turnEndIndexExclusive":8}), 0, 8, false).unwrap();
        assert!(
            matches!(empty,Some(SessionEventKind::TurnDiffUpdated {diff:Some(diff)}) if diff.text.is_empty())
        );
    }

    /// A turn the Agent began itself on a task's message: the server's turn
    /// began at the person's last words, steps before it (measured on 2.22.0). Its diff spans earlier turns, so none is this turn's; the
    /// person's own turn with that boundary is still a mismatch, said with
    /// the steps.
    #[test]
    fn a_turn_the_agent_began_is_not_given_the_runs_whole_diff() {
        let run = json!({"turnStartIndex":89,"turnEndIndexExclusive":130,"fileDiffs":{
            "file:///work/a.txt":{"originalContents":"old\n","modifiedContents":"new\n"},
        }});
        assert_eq!(project(&run, 127, 130, true).unwrap(), None);
        let said = project(&run, 127, 130, false).unwrap_err();
        assert!(
            said.contains("steps 89 to 130, this turn 127 to 130"),
            "{said}"
        );
        // Its own turn, as the server sees it, is still read.
        let own = json!({"turnStartIndex":127,"turnEndIndexExclusive":130});
        assert!(project(&own, 127, 130, true).unwrap().is_some());
        // A boundary past this turn's end is never quietly accepted.
        let later = json!({"turnStartIndex":89,"turnEndIndexExclusive":140});
        assert!(project(&later, 127, 130, true).is_err());
    }

    #[test]
    fn windows_file_uris_produce_drive_paths_without_a_leading_slash() {
        let value = json!({"turnStartIndex":1,"turnEndIndexExclusive":3,"fileDiffs":{
            "file:///C:/Users/me/work/a.txt":{"originalContents":"old\n","modifiedContents":"new\n"},
            "file:///c%3A/Users/me/.gemini/antigravity-synchord/brain/id/plan.md":{"isArtifactFile":true,"modifiedContents":"PLAN"},
        }});
        let Some(SessionEventKind::TurnDiffUpdated { diff: Some(diff) }) =
            project(&value, 1, 3, false).unwrap()
        else {
            panic!("no diff")
        };
        assert!(
            diff.text.contains(r#"--- "a/C:\\Users\\me\\work\\a.txt""#)
                && diff.text.contains(r#"+++ "b/C:\\Users\\me\\work\\a.txt""#),
            "{}",
            diff.text
        );
        assert!(!diff.text.contains("a//C:") && !diff.text.contains("plan.md"));
    }
}
