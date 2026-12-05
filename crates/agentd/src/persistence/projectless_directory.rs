use super::*;

use crate::path_guard::{contains_folder, is_redirect, relative_folder, same_folder};

/// Which immediate child of the service's projectless directory owns this
/// path. The index can contain a child path or another spelling for it.
pub(super) fn enclosing(owned: &Path, path: &Path) -> Option<PathBuf> {
    let relative = relative_folder(owned, path)?;
    let first = relative.components().next()?;
    Some(owned.join(first.as_os_str()))
}

fn referenced(state: &StateFile, owned: &Path, folder: &Path) -> bool {
    let uses_folder = |path: &AgentPath| {
        let path = Path::new(path.as_str());
        contains_folder(folder, path) || same_folder(owned, path)
    };
    state.sessions.iter().any(|session| {
        uses_folder(&session.workspace_path) || owned.join(session.session_id.as_str()) == folder
    }) || state
        .projects
        .iter()
        .any(|project| uses_folder(&project.workspace_path))
}

pub(super) fn remove_if_unused(state: &StateFile, owned: &Path, folder: &Path) {
    let is_directory =
        |path| fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !is_redirect(&m));
    if !is_directory(owned) || !is_directory(folder) || referenced(state, owned, folder) {
        return;
    }
    if let Err(error) = fs::remove_dir_all(folder) {
        eprintln!(
            "agentd durability warning: could not remove the unreferenced projectless folder {}: {error}",
            folder.display()
        );
    }
}
