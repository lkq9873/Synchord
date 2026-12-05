//! Workspace file notices from Grok Build.
//!
//! Measured on 1.0.62 (`1474f9cbdd91`), the acceptance home, 2026-10-17, with
//! no model turn. `clientCapabilities._meta["x.ai/fs_notify"]` true makes the
//! agent send `_x.ai/fs_notify`. Without that flag, creating, modifying,
//! renaming and removing a file produced no notification. With it, each was
//! one `{sessionId, event: {kind, paths}}`. `kind` was `Create`, `Modify`,
//! `Rename` (the old path, then the new) and `Remove`. Paths were absolute.
//! `fs.readTextFile` stayed false: that flag would make Synchord serve reads.

use serde_json::Value;
use synchord_protocol::SessionEventKind;

use crate::tool_text::truncate_line;

const KIND_LIMIT: usize = 32;
const PATH_LIMIT: usize = 512;
const PATHS_KEPT: usize = 32;

/// One `_x.ai/fs_notify`. A notice with no kind, or with no path, is dropped
/// rather than journaled as an unknown transcript row.
pub(super) fn files_changed(params: &Value) -> Option<SessionEventKind> {
    let event = params.get("event")?;
    let kind = event.get("kind").and_then(Value::as_str)?.trim();
    if kind.is_empty() || kind.chars().any(char::is_control) {
        return None;
    }
    let paths = event
        .get("paths")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty() && !path.chars().any(char::is_control))
        .take(PATHS_KEPT)
        .map(|path| truncate_line(path, PATH_LIMIT))
        .collect::<Vec<_>>();
    if paths.is_empty() {
        return None;
    }
    Some(SessionEventKind::FilesChanged {
        kind: truncate_line(kind, KIND_LIMIT),
        paths,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_rename_keeps_the_old_path_and_the_new_one() {
        let event = files_changed(&json!({
            "sessionId": "native",
            "event": {"kind": "Rename", "paths": ["/tmp/old.txt", "/tmp/new.txt"]}
        }))
        .expect("rename");
        assert_eq!(
            event,
            SessionEventKind::FilesChanged {
                kind: "Rename".to_owned(),
                paths: vec!["/tmp/old.txt".to_owned(), "/tmp/new.txt".to_owned()],
            }
        );
    }

    #[test]
    fn create_modify_and_remove_keep_the_agents_kind() {
        for kind in ["Create", "Modify", "Remove"] {
            let event = files_changed(&json!({
                "event": {"kind": kind, "paths": ["/tmp/file.txt"]}
            }))
            .expect(kind);
            let SessionEventKind::FilesChanged { kind: kept, paths } = event else {
                panic!("file notice");
            };
            assert_eq!(kept, kind);
            assert_eq!(paths, vec!["/tmp/file.txt".to_owned()]);
        }
    }

    #[test]
    fn a_notice_without_a_path_is_not_an_event() {
        assert!(files_changed(&json!({"event": {"kind": "Create", "paths": []}})).is_none());
        assert!(files_changed(&json!({"event": {"kind": "Create"}})).is_none());
        assert!(files_changed(&json!({"kind": "Create", "paths": ["/tmp/a"]})).is_none());
        assert!(files_changed(&json!({})).is_none());
    }
}
