//! The record a restore of the workspace's files leaves in the conversation,
//! for each Agent that restores them: Claude Code from its file checkpoints,
//! Grok Build from its rewind points.

use synchord_protocol::RewindFilesResponse;

/// The record of a restore: which files went back, to before which message.
pub(crate) fn restored(preview: &RewindFilesResponse, position: Option<usize>) -> String {
    let files = preview.files_changed.len();
    let mut text = format!(
        "Restored {} to how {} before {}:",
        if files == 1 {
            "1 file".to_owned()
        } else {
            format!("{files} files")
        },
        if files == 1 { "it was" } else { "they were" },
        position.map_or_else(
            || "that message".to_owned(),
            |turn| format!("the message of turn {turn}")
        )
    );
    for path in preview.files_changed.iter().take(20) {
        text.push_str(&format!("\n- `{}`", path.replace('`', "'")));
    }
    if files > 20 {
        text.push_str(&format!("\n- and {} more", files - 20));
    }
    if let (Some(insertions), Some(deletions)) = (preview.insertions, preview.deletions) {
        text.push_str(&format!("\n\n+{insertions} −{deletions} lines."));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_names_what_went_back() {
        let preview = RewindFilesResponse {
            can_rewind: true,
            error: None,
            required_workspace_path: None,
            files_changed: vec!["notes.txt".to_owned()],
            insertions: Some(1),
            deletions: Some(1),
            changed_outside: Vec::new(),
            skipped: None,
            with_conversation_only: false,
        };
        assert_eq!(
            restored(&preview, Some(2)),
            "Restored 1 file to how it was before the message of turn 2:\n- `notes.txt`\n\n+1 −1 lines."
        );
        let many = RewindFilesResponse {
            files_changed: (0..22).map(|n| format!("f{n}")).collect(),
            insertions: None,
            ..preview
        };
        let text = restored(&many, None);
        assert!(text.starts_with("Restored 22 files to how they were before that message:"));
        assert!(text.ends_with("- and 2 more"));
    }
}
