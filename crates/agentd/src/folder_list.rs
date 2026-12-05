//! `folder.list`: the folders directly inside one folder on the service's own
//! side. The desktop's New project card lists WSL's folders this way, in WSL's
//! own paths, rather than through the Windows file dialog. Read only: each entry's name and whether it is a folder,
//! nothing inside it.

use std::path::{Path, PathBuf};
use synchord_protocol::{
    AgentPath, FolderEntry, ListFoldersParams, ListFoldersResponse, RpcClient, RpcRequest,
};

/// Folders answered at most; a folder holding more says so (`truncated`).
const LIMIT: usize = 2000;
/// Entries read at most before sorting, so that a vast folder cannot hold the
/// service's memory; what is answered is then the first `LIMIT` by name of them.
const READ_LIMIT: usize = 20 * LIMIT;

pub(crate) async fn request(client: &RpcClient, request: RpcRequest) -> crate::RequestOutcome {
    let params: ListFoldersParams = match serde_json::from_value(request.params) {
        Ok(params) => params,
        Err(error) => {
            client
                .respond_error(request.id, -32602, format!("invalid params: {error}"))
                .await?;
            return Ok(true);
        }
    };
    let home =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let listed = tokio::task::spawn_blocking(move || list(params.path, home, LIMIT))
        .await
        .map_err(|error| format!("the folder listing stopped: {error}"))
        .and_then(|result| result);
    match listed {
        Ok(response) => {
            client
                .respond_success(request.id, serde_json::to_value(response)?)
                .await?
        }
        Err(message) => client.respond_error(request.id, -32010, message).await?,
    }
    Ok(true)
}

fn agent_path(path: &Path) -> Option<AgentPath> {
    AgentPath::new(path.to_str()?).ok()
}

fn list(
    path: Option<AgentPath>,
    home: Option<PathBuf>,
    limit: usize,
) -> Result<ListFoldersResponse, String> {
    let target = match path {
        Some(path) => PathBuf::from(path.as_str()),
        None => home.ok_or("The service has no home folder to start from.")?,
    };
    let shown = target.display();
    let metadata =
        std::fs::metadata(&target).map_err(|error| format!("Cannot open {shown}: {error}"))?;
    if !metadata.is_dir() {
        return Err(format!("{shown} is not a folder."));
    }
    let entries =
        std::fs::read_dir(&target).map_err(|error| format!("Cannot list {shown}: {error}"))?;
    let mut folders = Vec::new();
    let mut truncated = false;
    // An entry that cannot be read, or whose name is not text, is left out
    // rather than failing the whole folder.
    for entry in entries.flatten() {
        if folders.len() == READ_LIMIT {
            truncated = true;
            break;
        }
        let entry_path = entry.path();
        // A link to a folder counts as one; a broken link or a file does not.
        let is_folder = match entry.file_type() {
            Ok(kind) if kind.is_dir() => true,
            Ok(kind) if kind.is_symlink() => {
                std::fs::metadata(&entry_path).is_ok_and(|meta| meta.is_dir())
            }
            _ => false,
        };
        let (Some(name), Some(path)) = (
            entry.file_name().to_str().map(str::to_owned),
            agent_path(&entry_path),
        ) else {
            continue;
        };
        if is_folder {
            folders.push(FolderEntry {
                hidden: name.starts_with('.'),
                name,
                path,
            });
        }
    }
    folders.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    if folders.len() > limit {
        folders.truncate(limit);
        truncated = true;
    }
    Ok(ListFoldersResponse {
        path: agent_path(&target)
            .ok_or_else(|| format!("{shown} is not a path the Agents can use."))?,
        parent: target.parent().and_then(agent_path),
        folders,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(response: &ListFoldersResponse) -> Vec<(&str, bool)> {
        response
            .folders
            .iter()
            .map(|folder| (folder.name.as_str(), folder.hidden))
            .collect()
    }

    #[test]
    fn lists_its_folders_by_name_and_never_its_files() {
        let root = tempfile::tempdir().unwrap();
        for name in ["projects", "Archive", ".cache", "b"] {
            std::fs::create_dir(root.path().join(name)).unwrap();
        }
        std::fs::write(root.path().join("notes.txt"), "a file").unwrap();
        let listed = list(agent_path(root.path()), None, LIMIT).unwrap();
        assert_eq!(
            names(&listed),
            [
                (".cache", true),
                ("Archive", false),
                ("b", false),
                ("projects", false)
            ]
        );
        assert_eq!(listed.path.as_str(), root.path().to_str().unwrap());
        assert_eq!(
            listed.parent.as_ref().map(AgentPath::as_str),
            root.path().parent().and_then(Path::to_str)
        );
        assert!(!listed.truncated);
        let projects = listed
            .folders
            .iter()
            .find(|folder| folder.name == "projects")
            .unwrap();
        assert_eq!(
            projects.path.as_str(),
            root.path().join("projects").to_str().unwrap()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_folder_is_one_and_a_broken_link_is_not() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("real")).unwrap();
        std::os::unix::fs::symlink(root.path().join("real"), root.path().join("linked")).unwrap();
        std::os::unix::fs::symlink(root.path().join("gone"), root.path().join("broken")).unwrap();
        let listed = list(agent_path(root.path()), None, LIMIT).unwrap();
        assert_eq!(names(&listed), [("linked", false), ("real", false)]);
    }

    #[test]
    fn without_a_folder_it_starts_at_home() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("projects")).unwrap();
        let listed = list(None, Some(home.path().to_path_buf()), LIMIT).unwrap();
        assert_eq!(listed.path.as_str(), home.path().to_str().unwrap());
        assert_eq!(names(&listed), [("projects", false)]);
        assert!(
            list(None, None, LIMIT)
                .unwrap_err()
                .contains("no home folder")
        );
    }

    #[test]
    fn says_when_it_lists_part_of_a_folder() {
        let root = tempfile::tempdir().unwrap();
        for name in ["c", "a", "b"] {
            std::fs::create_dir(root.path().join(name)).unwrap();
        }
        let listed = list(agent_path(root.path()), None, 2).unwrap();
        // The first by name are kept, whatever order the folder reads in.
        assert_eq!(names(&listed), [("a", false), ("b", false)]);
        assert!(listed.truncated);
    }

    #[test]
    fn a_file_or_a_missing_folder_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("notes.txt");
        std::fs::write(&file, "a file").unwrap();
        assert!(
            list(agent_path(&file), None, LIMIT)
                .unwrap_err()
                .contains("is not a folder")
        );
        let missing = root.path().join("missing");
        assert!(
            list(agent_path(&missing), None, LIMIT)
                .unwrap_err()
                .starts_with("Cannot open")
        );
    }

    #[test]
    fn a_root_has_no_parent() {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        let listed = list(AgentPath::new(root).ok(), None, LIMIT).unwrap();
        assert!(listed.parent.is_none(), "{:?}", listed.parent);
    }
}
