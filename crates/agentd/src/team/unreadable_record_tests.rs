//! It states what should hold and fails on `origin/main` ce155a5d; it
//! goes with the fix.
use std::fs;
use std::path::{Path, PathBuf};

use synchord_protocol::SessionId;

use super::isolation::{self, HeadWorktree};
use super::record::{self, Teams, tests_support};

/// A member that finished in a worktree of its own and has not been merged
/// back: the folder holds the only copy of what it changed.
fn a_member_with_unmerged_work(root: &Path, lead: &SessionId) -> PathBuf {
    let worktree = root.join(isolation::DIRECTORY).join("head-1");
    fs::create_dir_all(&worktree).unwrap();
    fs::write(worktree.join("unmerged.txt"), "the member's work").unwrap();
    let path = worktree.to_string_lossy().into_owned();
    Teams::load(root)
        .update(lead, |record| {
            let mut head = tests_support::head("h1");
            head.worktree = Some(HeadWorktree {
                repository: root.join("repository").to_string_lossy().into_owned(),
                path: path.clone(),
                workspace: path.clone(),
                base: String::new(),
                setup: None,
            });
            record.heads.push(head);
        })
        .unwrap();
    worktree
}

/// What `serve_stdio` does at every start: read the teams, then remove the
/// worktrees no team knows.
async fn start(root: &Path) {
    let teams = Teams::load(root);
    isolation::remove_orphans(root, &teams.worktree_paths()).await;
}

/// D1. A team record this build cannot read -- here one a later build wrote,
/// as after installing an older Synchord over a newer one; a damaged file or
/// one failed read go the same way -- is ignored, and at that same start the
/// sweep takes its members' worktrees for strays and removes them. What the
/// service cannot read it cannot call nobody's.
#[tokio::test]
async fn a_team_record_that_cannot_be_read_does_not_cost_its_members_their_worktrees() {
    let root = tempfile::tempdir().unwrap();
    let lead = SessionId::new();
    let worktree = a_member_with_unmerged_work(root.path(), &lead);

    // The control: with its record read, a start leaves the worktree alone.
    start(root.path()).await;
    assert!(worktree.join("unmerged.txt").exists());

    let file = root.path().join(record::DIRECTORY).join(format!(
        "{}.json",
        crate::event_journal::encoded_session_id(&lead)
    ));
    let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    saved["schemaVersion"] = serde_json::json!(2);
    fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();

    start(root.path()).await;
    assert!(
        worktree.join("unmerged.txt").exists(),
        "the start that could not read the team's record removed its member's worktree and the unmerged work in it"
    );
}
