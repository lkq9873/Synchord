//! What a Claude Code file tool would change, shown in its approval.
//!
//! Claude Code asks before it edits, and its request carries the tool's input
//! (the file, the text to replace and its replacement, or the whole new
//! content) but no patch. Its own terminal shows the change by applying that
//! input to the file as it stands, and so does this, for the approval dialog:
//! it reads the one file the request names, applies the edit as the tool
//! would, and diffs the two. What a turn changed is still read only from what
//! the Agent reports once the tool has run (`file_diffs`).
//!
//! Nothing is guessed. When the change cannot be worked out exactly -- the
//! path relative, the file unreadable, not text or too large, the text to
//! replace absent, or there more than once without `replace_all` -- there is
//! no preview and the approval names the file alone, as before.
use std::{fs, io::ErrorKind, path::Path, time::Duration};

use serde_json::Value;
use synchord_protocol::{FileChangeKind, ToolText};

use crate::file_diffs;

/// The largest file read for a preview; a larger one is named only.
const READ_LIMIT: u64 = 1024 * 1024;

/// How long an approval waits for its file. A path on a mount that stopped
/// answering must not hold the approval back.
const READ_TIMEOUT: Duration = Duration::from_secs(2);

/// The change an approval shows.
#[derive(Debug)]
pub(crate) struct EditPreview {
    pub(crate) path: String,
    pub(crate) change: FileChangeKind,
    pub(crate) diff: ToolText,
}

/// The change `tool_name` would make with `input`, its file read off the
/// async runtime; `None` for any other tool.
pub(crate) async fn read(tool_name: &str, input: &Value) -> Option<EditPreview> {
    if !matches!(tool_name, "Edit" | "MultiEdit" | "Write") {
        return None;
    }
    let (tool_name, input) = (tool_name.to_owned(), input.clone());
    tokio::time::timeout(
        READ_TIMEOUT,
        tokio::task::spawn_blocking(move || preview(&tool_name, &input)),
    )
    .await
    .ok()?
    .ok()?
}

fn preview(tool_name: &str, input: &Value) -> Option<EditPreview> {
    let path = input.get("file_path").and_then(Value::as_str)?.trim();
    if path.is_empty() || !Path::new(path).is_absolute() {
        return None;
    }
    let (change, before, after) = edited(tool_name, input, current(Path::new(path))?)?;
    Some(EditPreview {
        path: path.to_owned(),
        diff: file_diffs::from_text(path, &change, &before, &after),
        change,
    })
}

/// The file as it stands: `Some(None)` when there is none, `None` when it
/// cannot be read as text within the limit.
fn current(path: &Path) -> Option<Option<String>> {
    match fs::metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Some(None),
        Err(_) => None,
        Ok(meta) if !meta.is_file() || meta.len() > READ_LIMIT => None,
        Ok(_) => fs::read_to_string(path).ok().map(Some),
    }
}

/// What kind of change the tool makes, and the file before and after it.
fn edited(
    tool_name: &str,
    input: &Value,
    before: Option<String>,
) -> Option<(FileChangeKind, String, String)> {
    let text = |key: &str| input.get(key).and_then(Value::as_str);
    match (tool_name, before) {
        ("Write", before) => {
            let content = text("content")?.to_owned();
            Some(match before {
                Some(before) => (FileChangeKind::Modified, before, content),
                None => (FileChangeKind::Added, String::new(), content),
            })
        }
        // An empty text to replace makes a new file with the replacement.
        ("Edit", None) => {
            let new = text("new_string")?;
            text("old_string")?
                .is_empty()
                .then(|| (FileChangeKind::Added, String::new(), new.to_owned()))
        }
        ("Edit", Some(before)) => {
            let after = apply(&before, std::slice::from_ref(input))?;
            Some((FileChangeKind::Modified, before, after))
        }
        ("MultiEdit", Some(before)) => {
            let after = apply(&before, input.get("edits")?.as_array()?)?;
            Some((FileChangeKind::Modified, before, after))
        }
        _ => None,
    }
}

/// The edits applied in turn, each as the tool applies one: its text to
/// replace must be there once, or with `replace_all` at least once.
fn apply(before: &str, edits: &[Value]) -> Option<String> {
    if edits.is_empty() {
        return None;
    }
    let mut text = before.to_owned();
    for edit in edits {
        let old = edit.get("old_string").and_then(Value::as_str)?;
        let new = edit.get("new_string").and_then(Value::as_str)?;
        let all = edit
            .get("replace_all")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if old.is_empty() || old == new {
            return None;
        }
        text = match text.matches(old).count() {
            0 => return None,
            1 => text.replacen(old, new, 1),
            _ if all => text.replace(old, new),
            _ => return None,
        };
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn file(dir: &tempfile::TempDir, name: &str, text: &str) -> String {
        let path = dir.path().join(name);
        fs::write(&path, text).expect("write the file");
        path.to_string_lossy().into_owned()
    }

    /// The change reads as the tool would make it: the file's own line numbers
    /// and the lines around the edit, not the two strings alone.
    #[tokio::test]
    async fn an_edit_shows_the_change_in_its_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let lines: String = (1..=20).map(|n| format!("line {n}\n")).collect();
        let path = file(&dir, "notes.txt", &lines);
        let input =
            json!({"file_path": path, "old_string": "line 12\n", "new_string": "line twelve\n"});
        let preview = read("Edit", &input).await.expect("a preview");
        assert_eq!(preview.path, path);
        assert_eq!(preview.change, FileChangeKind::Modified);
        let diff = &preview.diff.text;
        assert!(diff.contains("@@ -9,7 +9,7 @@"), "{diff}");
        assert!(diff.contains("-line 12\n+line twelve\n"), "{diff}");
        assert!(
            diff.contains(" line 11\n") && diff.contains(" line 13\n"),
            "{diff}"
        );
    }

    /// An edit the tool would refuse, or one whose file is not what the
    /// Agent read, shows nothing rather than a change that will not happen.
    #[tokio::test]
    async fn an_edit_that_cannot_be_worked_out_shows_nothing() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = file(&dir, "a.txt", "same\nsame\nother\n");
        for input in [
            json!({"file_path": path, "old_string": "absent", "new_string": "x"}),
            json!({"file_path": path, "old_string": "same", "new_string": "x"}),
            json!({"file_path": path, "old_string": "other", "new_string": "other"}),
            json!({"file_path": path, "old_string": "", "new_string": "x"}),
            json!({"file_path": "a.txt", "old_string": "other", "new_string": "x"}),
            json!({"file_path": dir.path().join("none.txt"), "old_string": "a", "new_string": "b"}),
        ] {
            assert!(read("Edit", &input).await.is_none(), "{input}");
        }
        let big = file(&dir, "big.txt", &"x\n".repeat(READ_LIMIT as usize));
        let input = json!({"file_path": big, "old_string": "x\nx\n", "new_string": "y", "replace_all": true});
        assert!(read("Edit", &input).await.is_none());
        assert!(read("Read", &json!({"file_path": path})).await.is_none());
    }

    #[tokio::test]
    async fn replace_all_and_several_edits_apply_in_turn() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = file(&dir, "a.py", "a = 1\nb = a\nc = a\n");
        let input =
            json!({"file_path": path, "old_string": "a", "new_string": "z", "replace_all": true});
        let diff = read("Edit", &input).await.expect("a preview").diff.text;
        assert!(diff.contains("+z = 1\n+b = z\n+c = z\n"), "{diff}");

        let input = json!({"file_path": path, "edits": [
            {"old_string": "b = a", "new_string": "b = 2"},
            {"old_string": "b = 2\nc", "new_string": "b = 2\nd"},
        ]});
        let diff = read("MultiEdit", &input)
            .await
            .expect("a preview")
            .diff
            .text;
        assert!(diff.contains("+b = 2\n+d = a\n"), "{diff}");
    }

    /// A new file is all added lines; one written over shows what it loses.
    #[tokio::test]
    async fn a_write_shows_a_new_file_or_what_it_replaces() {
        let dir = tempfile::tempdir().expect("temp dir");
        let new = dir.path().join("new.txt").to_string_lossy().into_owned();
        let preview = read("Write", &json!({"file_path": new, "content": "hello\n"}))
            .await
            .expect("a preview");
        assert_eq!(preview.change, FileChangeKind::Added);
        assert!(
            preview.diff.text.contains("+hello\n"),
            "{}",
            preview.diff.text
        );

        let old = file(&dir, "old.txt", "before\n");
        let preview = read("Write", &json!({"file_path": old, "content": "after\n"}))
            .await
            .expect("a preview");
        assert_eq!(preview.change, FileChangeKind::Modified);
        assert!(
            preview.diff.text.contains("-before\n+after\n"),
            "{}",
            preview.diff.text
        );

        let made = read(
            "Edit",
            &json!({"file_path": dir.path().join("made.txt"), "old_string": "", "new_string": "made\n"}),
        )
        .await
        .expect("a preview");
        assert_eq!(made.change, FileChangeKind::Added);
        assert!(made.diff.text.contains("+made\n"), "{}", made.diff.text);
    }
}
