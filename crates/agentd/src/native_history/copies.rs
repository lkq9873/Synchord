//! A conversation copied to continue it, opened again or copied anew.
//!
//! After a copy, when the original has new turns,
//! continuing says so and offers the old copy or a new one from the newest.

use std::path::Path;
use synchord_protocol::{DurableSession, ImportNativeSessionResponse, SessionId};

/// The earlier copy, opened as it is; `source_newer` when the original's last
/// change (`now`, its `updatedAt`) is not the one it had when the copy was
/// made. A copy made before the mark was kept says nothing either way.
pub(super) fn reopened(
    root: &Path,
    session: DurableSession,
    now: Option<&str>,
) -> ImportNativeSessionResponse {
    let then = super::origin::cutoff(root, &session.session_id);
    let source_newer = matches!((then.as_deref(), now), (Some(then), Some(now)) if then != now);
    ImportNativeSessionResponse {
        session,
        already_imported: true,
        copied_to_continue: true,
        source_newer,
    }
}

/// Keeps what the original was when this copy was made. The copy stands
/// without it; only the later comparison is lost.
pub(super) fn keep_cutoff(root: &Path, session: &SessionId, mark: Option<&str>) {
    if let Some(mark) = mark {
        let _ = super::origin::record_cutoff(root, session, mark);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A copy saved in `root`, a folder that is absolute on every system.
    fn session(root: &Path, id: &SessionId) -> DurableSession {
        serde_json::from_value(serde_json::json!({
            "sessionId": id, "workspaceRoot": synchord_protocol::WorkspaceRootId::new(),
            "workspacePath": root, "agent": "claude", "agentVersion": "unknown",
            "transport": synchord_protocol::SessionTransport::Native, "title": "Copy",
            "createdAtUnixMs": 0, "updatedAtUnixMs": 0,
        }))
        .unwrap()
    }

    #[test]
    fn says_the_original_grew_only_when_its_mark_moved() {
        let root = tempfile::tempdir().unwrap();
        let id = SessionId::new();
        // No mark kept (a copy from before 2026-11-19): nothing claimed.
        assert!(!reopened(root.path(), session(root.path(), &id), Some("Unix 2")).source_newer);
        keep_cutoff(root.path(), &id, Some("Unix 1"));
        assert_eq!(
            super::super::origin::cutoff(root.path(), &id).as_deref(),
            Some("Unix 1")
        );
        let same = reopened(root.path(), session(root.path(), &id), Some("Unix 1"));
        assert!(same.already_imported && same.copied_to_continue && !same.source_newer);
        assert!(reopened(root.path(), session(root.path(), &id), Some("Unix 2")).source_newer);
        // The original unreadable now: the copy opens, nothing claimed.
        assert!(!reopened(root.path(), session(root.path(), &id), None).source_newer);
        // Removing the copy's origin removes its mark too.
        super::super::origin::remove(root.path(), &id);
        assert_eq!(super::super::origin::cutoff(root.path(), &id), None);
    }
}
