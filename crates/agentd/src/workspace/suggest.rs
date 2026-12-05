//! Files and folders for an `@` mention in the composer, best match first,
//! as the Agents' own pickers rank them: a name equal to what was typed, then
//! one that starts with it, one that contains it, a path that contains it,
//! and last a name or path holding its letters in order. A query with a `/`
//! is matched against whole paths. With nothing typed yet, the workspace's
//! top level is offered. The same folders are passed over as in file search.

use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

use synchord_protocol::{FileSuggestion, RelPath, SuggestWorkspaceFilesResponse};

use super::{
    MAX_SEARCH_ENTRIES, MAX_SEARCH_QUERY_CHARS, WorkspaceError, canonical_target,
    search_deadline_exceeded,
};

/// Suggestions offered at most.
const SHOWN: usize = 20;
/// Folders never looked into, as for file search.
const SKIPPED: [&str; 5] = [".git", "node_modules", "target", "dist", ".cache"];

pub(crate) async fn suggest_files(
    workspace_root: PathBuf,
    query: String,
) -> Result<SuggestWorkspaceFilesResponse, WorkspaceError> {
    let deadline = Instant::now() + crate::rpc_budget::bounded_rpc_timeout();
    tokio::task::spawn_blocking(move || suggest_sync(&workspace_root, &query, Some(deadline)))
        .await
        .map_err(|error| WorkspaceError::new(format!("workspace task failed: {error}")))?
}

/// How well `path` (and its last part, `name`) answers `query`, all
/// lowercase; higher is better.
fn score(path: &str, name: &str, query: &str) -> Option<i64> {
    let gaps = |within: &str| -> Option<i64> {
        let mut letters = within.chars().enumerate();
        let mut last: Option<usize> = None;
        let mut gaps = 0i64;
        for wanted in query.chars() {
            let (at, _) = letters.by_ref().find(|(_, letter)| *letter == wanted)?;
            if let Some(last) = last {
                gaps += (at - last - 1) as i64;
            }
            last = Some(at);
        }
        Some(gaps)
    };
    if query.contains('/') {
        return if path.starts_with(query) {
            Some(900)
        } else if let Some(at) = path.find(query) {
            Some(700 - at.min(200) as i64)
        } else {
            gaps(path).map(|gaps| 300 - gaps.min(250))
        };
    }
    if name == query {
        Some(1000)
    } else if name.starts_with(query) {
        Some(900)
    } else if let Some(at) = name.find(query) {
        Some(800 - at.min(100) as i64)
    } else if let Some(at) = path.find(query) {
        Some(600 - at.min(100) as i64)
    } else if let Some(gaps) = gaps(name) {
        Some(500 - gaps.min(150))
    } else {
        gaps(path).map(|gaps| 300 - gaps.min(250))
    }
}

fn suggest_sync(
    workspace_root: &Path,
    query: &str,
    deadline: Option<Instant>,
) -> Result<SuggestWorkspaceFilesResponse, WorkspaceError> {
    let query = query.trim().to_lowercase();
    if query.chars().count() > MAX_SEARCH_QUERY_CHARS {
        return Err(WorkspaceError::new(
            "a mention matches at most 128 characters",
        ));
    }
    let canonical_root = canonical_target(workspace_root, None)?;
    let mut found: Vec<(i64, String, bool)> = Vec::new();
    let mut pending = vec![canonical_root.clone()];
    let mut visited = 0usize;
    let mut truncated = false;
    'walk: while let Some(directory) = pending.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries {
            if search_deadline_exceeded(deadline) || visited >= MAX_SEARCH_ENTRIES {
                truncated = true;
                break 'walk;
            }
            visited += 1;
            let Ok(entry) = entry else { continue };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() || !(kind.is_dir() || kind.is_file()) {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let directory = kind.is_dir();
            if directory && SKIPPED.contains(&name.as_str()) {
                continue;
            }
            let path = entry.path();
            let Some(relative) = path
                .strip_prefix(&canonical_root)
                .ok()
                .and_then(Path::to_str)
                .map(|relative| relative.replace(std::path::MAIN_SEPARATOR, "/"))
            else {
                continue;
            };
            if directory && !query.is_empty() {
                pending.push(path);
            }
            let matched = if query.is_empty() {
                // The top level: folders first.
                Some(if directory { 1 } else { 0 })
            } else {
                score(&relative.to_lowercase(), &name.to_lowercase(), &query)
            };
            if let Some(matched) = matched {
                found.push((matched, relative, directory));
            }
        }
    }
    found.sort_by(|(left_score, left, _), (right_score, right, _)| {
        let closer = if query.is_empty() {
            // The top level reads in order.
            left.to_lowercase().cmp(&right.to_lowercase())
        } else {
            left.len().cmp(&right.len()).then(left.cmp(right))
        };
        right_score.cmp(left_score).then(closer)
    });
    let suggestions = found
        .into_iter()
        .take(SHOWN)
        .filter_map(|(_, path, directory)| {
            Some(FileSuggestion {
                path: RelPath::new(path).ok()?,
                directory,
            })
        })
        .collect();
    Ok(SuggestWorkspaceFilesResponse {
        suggestions,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for file in [
            "README.md",
            "src/main.rs",
            "src/mention_menu.rs",
            "src/lib.rs",
            "docs/menus/main.md",
            "apps/web/src/Main.tsx",
            "target/debug/main",
            "node_modules/x/main.js",
        ] {
            let path = root.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        root
    }

    fn paths(root: &Path, query: &str) -> Vec<String> {
        suggest_sync(root, query, None)
            .unwrap()
            .suggestions
            .into_iter()
            .map(|suggestion| {
                let path = suggestion.path.as_str().to_owned();
                if suggestion.directory {
                    path + "/"
                } else {
                    path
                }
            })
            .collect()
    }

    #[test]
    fn names_that_start_with_the_query_come_first() {
        let root = workspace();
        let found = paths(root.path(), "main");
        // Built output and dependencies are passed over.
        assert_eq!(
            found,
            ["src/main.rs", "docs/menus/main.md", "apps/web/src/Main.tsx"],
            "{found:?}"
        );
        assert_eq!(paths(root.path(), "mention")[0], "src/mention_menu.rs");
        // Letters in order, when nothing contains them.
        assert_eq!(paths(root.path(), "mmr")[0], "src/mention_menu.rs");
        // A path, matched whole.
        assert_eq!(paths(root.path(), "src/l"), ["src/lib.rs"]);
        // Folders are mentionable too.
        assert!(paths(root.path(), "menus").contains(&"docs/menus/".to_owned()));
    }

    #[test]
    fn nothing_typed_offers_the_top_level_folders_first() {
        let root = workspace();
        assert_eq!(
            paths(root.path(), ""),
            ["apps/", "docs/", "src/", "README.md"]
        );
    }
}
