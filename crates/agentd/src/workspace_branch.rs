//! The start page's branch menu: a project's checkout switched
//! to another of its branches before a conversation starts there, as a
//! conversation's Git panel switches its own (`git.mutate`, whose checks run
//! here too: a clean index and tracked tree, an existing local branch).
//! Besides those, refused while a conversation in that checkout is at work
//! and for a branch another worktree has checked out.

use std::path::{Path, PathBuf};

use synchord_protocol::{AgentPath, GitMutationKind, SwitchWorkspaceBranchResponse};

pub(crate) const CHANGED: &str =
    "the folder changed after its branches were read; read them again before switching";
pub(crate) const AT_WORK: &str =
    "a conversation is at work in this folder; switch its branch when it has finished";
pub(crate) const ELSEWHERE: &str =
    "that branch is checked out in another worktree; start the conversation there instead";
pub(crate) const UNKNOWN: &str = "branch switch accepts only an existing local branch";

/// `at_work`: the folders of the conversations whose turn is running.
pub(crate) async fn switch(
    state_root: &Path,
    workspace: &AgentPath,
    expected_revision: &str,
    branch: &str,
    at_work: &[AgentPath],
) -> Result<SwitchWorkspaceBranchResponse, String> {
    if let Some(reason) = crate::relocation::workspace_refusal(state_root, workspace) {
        return Err(reason);
    }
    let repository = crate::worktree::repository_state(workspace).await?;
    if repository.revision != expected_revision {
        return Err(CHANGED.into());
    }
    let folder = Path::new(workspace.as_str());
    // The whole checkout changes, wherever in it the project is.
    let checkout = crate::git::repository_root_path(folder)
        .await
        .unwrap_or_else(|| workspace.clone());
    if at_work.iter().any(|path| within(path, &checkout)) {
        return Err(AT_WORK.into());
    }
    let branches = crate::git::local_branches(folder)
        .await
        .map_err(|error| error.to_string())?;
    let chosen = branches
        .iter()
        .find(|candidate| candidate.name == branch)
        .ok_or_else(|| UNKNOWN.to_owned())?;
    if !chosen.current && chosen.checked_out_at.is_some() {
        return Err(ELSEWHERE.into());
    }
    let before = crate::git::status(PathBuf::from(workspace.as_str()))
        .await
        .map_err(|error| error.to_string())?;
    crate::git::mutate(
        PathBuf::from(workspace.as_str()),
        before.revision,
        GitMutationKind::SwitchBranch,
        Vec::new(),
        None,
        Some(branch.to_owned()),
    )
    .await
    .map_err(|error| error.to_string())?;
    Ok(SwitchWorkspaceBranchResponse {
        branch: branch.to_owned(),
    })
}

fn within(path: &AgentPath, checkout: &AgentPath) -> bool {
    let separator = |c: char| c == '/' || c == '\\';
    let (path, checkout) = (path.as_str(), checkout.as_str().trim_end_matches(separator));
    path == checkout
        || path
            .strip_prefix(checkout)
            .is_some_and(|rest| rest.starts_with(separator))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_inside_the_checkout_is_within_it_and_a_neighbour_is_not() {
        let checkout = crate::test_paths::agent_path("home/me/repo");
        for (path, inside) in [
            ("home/me/repo", true),
            ("home/me/repo/app", true),
            ("home/me/repo-two", false),
            ("home/me", false),
        ] {
            assert_eq!(
                within(&crate::test_paths::agent_path(path), &checkout),
                inside,
                "{path}"
            );
        }
    }
}
