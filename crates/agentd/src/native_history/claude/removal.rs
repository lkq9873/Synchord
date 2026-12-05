//! The official SDK's single-session targets, with bounded, checked paths.
//! An external Claude process must be closed: it has no deletion owner lock.

use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read},
    path::{Component, Path, PathBuf},
};
use synchord_protocol::{
    DeleteNativeSessionResponse, NativeHistoryRemovalKind, NativeSessionHiddenReason,
    NativeSessionIdentity, native_path_identity,
};

const MAX_PROJECTS: usize = 10_000;
const MAX_CHILD_ENTRIES: usize = 20_000;
const MAX_DEPTH: usize = 32;

fn plain(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    metadata.is_dir() || metadata.is_file()
}

fn checked(path: &Path) -> Result<fs::Metadata, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("Cannot inspect Claude Code history: {error}"))?;
    if !plain(&metadata) {
        return Err(
            "Claude Code history deletion refuses links, reparse points and special files".into(),
        );
    }
    Ok(metadata)
}

fn checked_directory(path: &Path) -> Result<(), String> {
    if !checked(path)?.is_dir() {
        return Err("Claude Code history directory is not a plain directory".into());
    }
    Ok(())
}

fn checked_parents(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(
            "Claude Code history requires an absolute directory without parent traversal".into(),
        );
    }
    let mut parents = path.ancestors().collect::<Vec<_>>();
    parents.reverse();
    for parent in parents {
        checked_directory(parent)?;
    }
    Ok(())
}

fn find_transcript(projects: &Path, id: &str) -> Result<PathBuf, String> {
    checked_parents(projects)?;
    let mut found = None;
    for (index, project) in fs::read_dir(projects)
        .map_err(|e| e.to_string())?
        .enumerate()
    {
        if index >= MAX_PROJECTS {
            return Err("Claude Code project catalog exceeds the deletion scan limit".into());
        }
        let path = project.map_err(|e| e.to_string())?.path();
        let metadata = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        // An unrelated linked project is not searched, read or traversed.
        if !plain(&metadata) || !metadata.is_dir() {
            continue;
        }
        let transcript = path.join(format!("{id}.jsonl"));
        match fs::symlink_metadata(&transcript) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.to_string()),
            Ok(metadata) if !plain(&metadata) || !metadata.is_file() => {
                return Err("Claude Code history transcript is not a plain file".into());
            }
            Ok(_) => {
                if found.replace(transcript).is_some() {
                    return Err(
                        "This Claude Code UUID occurs in multiple projects; deletion is ambiguous"
                            .into(),
                    );
                }
            }
        }
    }
    found.ok_or_else(|| "Claude Code native conversation was not found".into())
}

fn check_children(path: &Path, depth: usize, entries: &mut usize) -> Result<(), String> {
    if depth > MAX_DEPTH || *entries >= MAX_CHILD_ENTRIES {
        return Err("Claude Code subagent directory exceeds the deletion scan limit".into());
    }
    *entries += 1;
    let metadata = checked(path)?;
    if metadata.is_dir() {
        for child in fs::read_dir(path).map_err(|e| e.to_string())? {
            check_children(
                &child.map_err(|e| e.to_string())?.path(),
                depth + 1,
                entries,
            )?;
        }
    }
    Ok(())
}

pub(crate) fn inspect_purge_target(path: &Path) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or("Claude Code purge target has no parent.")?;
    checked_parents(parent)?;
    check_children(path, 0, &mut 0)
}

/// Claude Code's lossy directory key maps e.g. `work-a` and `work/a` to
/// the same directory. Its CLI purge plan includes both sessions in that
/// case. Prove that all top-level transcripts belong to the requested path.
pub(crate) fn inspect_purge_directory(
    directory: &Path,
    workspace: &Path,
) -> Result<BTreeMap<String, String>, String> {
    const AMBIGUOUS: &str = "Claude Code's project directory contains history for another workspace. Purge was refused.";
    let mut sessions = BTreeMap::new();
    for (id, cwd, marker) in purge_directory_records(directory)? {
        if cwd != workspace {
            return Err(AMBIGUOUS.into());
        }
        sessions.insert(id, marker);
    }
    Ok(sessions)
}

/// The folders the top-level transcripts of a Claude Code project
/// directory began in.
pub(crate) fn purge_directory_folders(
    directory: &Path,
) -> Result<std::collections::BTreeSet<std::path::PathBuf>, String> {
    Ok(purge_directory_records(directory)?
        .into_iter()
        .map(|(_, cwd, _)| cwd)
        .collect())
}

/// Each top-level transcript's session id, the folder it began in and a
/// marker of its size and modification time.
fn purge_directory_records(
    directory: &Path,
) -> Result<Vec<(String, std::path::PathBuf, String)>, String> {
    const UNIDENTIFIED: &str =
        "Could not verify which workspace owns all of this Claude Code history. Purge was refused.";

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Identity {
        cwd: String,
        session_id: String,
    }

    inspect_purge_target(directory)?;
    let mut records = Vec::new();
    for entry in fs::read_dir(directory).map_err(|error| error.to_string())? {
        let path = entry.map_err(|error| error.to_string())?.path();
        if path.extension().is_none_or(|ext| ext != "jsonl") {
            continue;
        }
        let id = path
            .file_stem()
            .and_then(|id| id.to_str())
            .ok_or(UNIDENTIFIED)?;
        uuid::Uuid::parse_str(id).map_err(|_| UNIDENTIFIED)?;
        let file = fs::File::open(&path).map_err(|error| error.to_string())?;
        let metadata = file.metadata().map_err(|error| error.to_string())?;
        let identity = BufReader::new(file.take(4 * 1024 * 1024))
            .lines()
            .map_while(Result::ok)
            .filter_map(|line| serde_json::from_str::<Identity>(&line).ok())
            .find(|identity| identity.session_id == id)
            .ok_or(UNIDENTIFIED)?;
        records.push((
            id.to_owned(),
            native_path_identity(Path::new(&identity.cwd)),
            format!("{}:{:?}", metadata.len(), metadata.modified().ok()),
        ));
    }
    if records.is_empty() {
        return Err(UNIDENTIFIED.into());
    }
    Ok(records)
}

fn delete_in(
    projects: &Path,
    identity: &NativeSessionIdentity,
) -> Result<DeleteNativeSessionResponse, String> {
    super::super::removal::validate_uuid(identity)?;
    let transcript = find_transcript(projects, &identity.native_session_id)?;
    let children = transcript
        .parent()
        .ok_or("Missing Claude Code project")?
        .join(&identity.native_session_id);
    let children_exist = match fs::symlink_metadata(&children) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.to_string()),
        Ok(_) => {
            checked_directory(&children)?;
            let mut entries = 0;
            check_children(&children, 0, &mut entries)?;
            true
        }
    };
    let mut result = DeleteNativeSessionResponse {
        success:false,
        operation:Some(NativeHistoryRemovalKind::Delete),
        reversible:Some(false),
        removed:Vec::new(),
        retained:vec![
            "Synchord's saved conversation and journal".into(),
            "Claude Code project memory, tasks, file-history, debug logs, session-env, command history and backups".into(),
        ],
        warnings:Vec::new(),
    };
    // Preflight both targets before any mutation. Remove the children first:
    // a child failure leaves the main transcript available for a retry.
    if children_exist {
        if let Err(error) = fs::remove_dir_all(&children) {
            result.warnings.push(format!("Claude Code subagent cleanup failed; it may be partial and the main transcript remains: {error}"));
            return Ok(result);
        }
        result.removed.push(children.to_string_lossy().into_owned());
    }
    if let Err(error) = fs::remove_file(&transcript) {
        result.warnings.push(format!(
            "Claude Code transcript deletion failed after subagent cleanup: {error}"
        ));
        return Ok(result);
    }
    result
        .removed
        .push(transcript.to_string_lossy().into_owned());
    result.success = true;
    Ok(result)
}

/// A desktop store's conversation goes only when Claude's desktop app no
/// longer lists it, read from its record at this moment, and while no Claude
/// Code holds it. Programmatic rows stay read-only here because this service
/// cannot verify they do not belong to Synchord on the other side.
pub(super) fn delete_hidden(
    root: &Path,
    raw: &str,
    listing: &super::Listing,
) -> Result<DeleteNativeSessionResponse, String> {
    if let Some(open) = super::live::holders(root).and_then(|mut found| found.remove(raw)) {
        return Err(open.said());
    }
    let projects = root.join("projects");
    let transcript = find_transcript(&projects, raw)?;
    let scan = super::scan_lines(super::catalog_lines(&transcript)?.into_iter());
    match listing.hidden(raw, &scan) {
        Some(NativeSessionHiddenReason::GoneFromDesktop) => {
            delete_in(&projects, &super::identity(raw))
        }
        Some(NativeSessionHiddenReason::OtherProgram) => {
            Err(super::OTHER_PROGRAM_DESKTOP_DELETION_UNAVAILABLE.into())
        }
        None => Err(super::DELETION_UNAVAILABLE.into()),
    }
}

pub(in crate::native_history) async fn delete(
    identity: &NativeSessionIdentity,
) -> Result<DeleteNativeSessionResponse, String> {
    let projects = super::projects_dir().ok_or("Claude Code history directory is unavailable")?;
    let identity = identity.clone();
    tokio::task::spawn_blocking(move || delete_in(&projects, &identity))
        .await
        .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::{AgentKind, SessionTransport};
    const ID: &str = "550e8400-e29b-41d4-a716-446655440000";
    fn identity() -> NativeSessionIdentity {
        NativeSessionIdentity {
            agent: AgentKind::Claude,
            transport: SessionTransport::Native,
            native_session_id: ID.into(),
        }
    }
    fn store(root: &Path) -> (PathBuf, PathBuf) {
        let projects = root.join("projects");
        let project = projects.join("owned");
        fs::create_dir_all(project.join(ID).join("subagents")).unwrap();
        fs::write(project.join(format!("{ID}.jsonl")), "main").unwrap();
        fs::write(project.join(ID).join("subagents/agent-1.jsonl"), "child").unwrap();
        fs::write(project.join("other.jsonl"), "other").unwrap();
        fs::create_dir_all(project.join("memory")).unwrap();
        fs::write(project.join("memory/MEMORY.md"), "memory").unwrap();
        (projects, project)
    }
    fn hidden_store(entrypoint: &str) -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("projects").join("owned");
        fs::create_dir_all(&project).unwrap();
        let line = serde_json::json!({"type": "user", "uuid": "u1", "parentUuid": null, "sessionId": ID,
            "entrypoint": entrypoint, "message": {"role": "user", "content": "Reply with OK"}});
        let transcript = project.join(format!("{ID}.jsonl"));
        fs::write(&transcript, format!("{line}\n")).unwrap();
        (root, transcript)
    }

    #[test]
    fn a_desktop_store_deletes_only_what_is_hidden_now() {
        let listing = |claimed: &[&str], in_desktop: Option<&[&str]>| super::super::Listing {
            claimed: claimed.iter().map(|id| id.to_string()).collect(),
            in_desktop: in_desktop.map(|ids| ids.iter().map(|id| id.to_string()).collect()),
            include_hidden: true,
        };
        // A program's conversation in a foreign desktop store stays undeletable
        // here: this service cannot verify it does not belong to Synchord on
        // the other side.
        let (root, transcript) = hidden_store("sdk-cli");
        assert_eq!(
            delete_hidden(root.path(), ID, &listing(&[], None)).unwrap_err(),
            super::super::OTHER_PROGRAM_DESKTOP_DELETION_UNAVAILABLE
        );
        assert!(transcript.exists());
        // Saved in Synchord (or claimed by the other side), it is not hidden,
        // and the store stays read-only for it.
        let (root, transcript) = hidden_store("sdk-cli");
        assert_eq!(
            delete_hidden(root.path(), ID, &listing(&[ID], None)).unwrap_err(),
            super::super::DELETION_UNAVAILABLE
        );
        assert!(transcript.exists());
        // The desktop app's: only once its app no longer lists it.
        let (root, transcript) = hidden_store("claude-desktop");
        assert!(delete_hidden(root.path(), ID, &listing(&[], Some(&[ID]))).is_err());
        assert!(delete_hidden(root.path(), ID, &listing(&[], None)).is_err());
        assert!(transcript.exists());
        assert!(
            delete_hidden(root.path(), ID, &listing(&[], Some(&["other"])))
                .unwrap()
                .success
        );
        assert!(!transcript.exists());
    }

    #[test]
    fn only_the_two_sdk_targets_are_removed() {
        let root = tempfile::tempdir().unwrap();
        let (projects, project) = store(root.path());
        let deleted = delete_in(&projects, &identity()).unwrap();
        assert!(deleted.success);
        assert_eq!(deleted.removed.len(), 2);
        assert!(!project.join(format!("{ID}.jsonl")).exists());
        assert!(!project.join(ID).exists());
        assert_eq!(
            fs::read_to_string(project.join("other.jsonl")).unwrap(),
            "other"
        );
        assert_eq!(
            fs::read_to_string(project.join("memory/MEMORY.md")).unwrap(),
            "memory"
        );
        assert!(delete_in(&projects, &identity()).is_err());
    }
    #[test]
    fn an_ambiguous_uuid_is_refused_before_any_file_is_removed() {
        let root = tempfile::tempdir().unwrap();
        let (projects, project) = store(root.path());
        let duplicate = projects.join("other-project");
        fs::create_dir(&duplicate).unwrap();
        fs::write(duplicate.join(format!("{ID}.jsonl")), "duplicate").unwrap();
        assert!(
            delete_in(&projects, &identity())
                .unwrap_err()
                .contains("ambiguous")
        );
        assert!(project.join(ID).join("subagents/agent-1.jsonl").exists());
        assert!(project.join(format!("{ID}.jsonl")).exists());
        assert!(duplicate.join(format!("{ID}.jsonl")).exists());
    }
    #[cfg(unix)]
    #[test]
    fn links_and_traversal_are_refused_before_mutation() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let (projects, project) = store(root.path());
        let outside = root.path().join("keep");
        fs::write(&outside, "keep").unwrap();
        let link = project.join(ID).join("subagents/link");
        symlink(&outside, &link).unwrap();
        assert!(delete_in(&projects, &identity()).is_err());
        assert!(project.join(format!("{ID}.jsonl")).exists());
        assert_eq!(fs::read_to_string(&outside).unwrap(), "keep");
        fs::remove_file(&link).unwrap();
        fs::remove_file(project.join(format!("{ID}.jsonl"))).unwrap();
        symlink(&outside, project.join(format!("{ID}.jsonl"))).unwrap();
        assert!(delete_in(&projects, &identity()).is_err());
        let mut bad = identity();
        bad.native_session_id = "../../keep".into();
        assert!(delete_in(&projects, &bad).is_err());
        assert_eq!(fs::read_to_string(&outside).unwrap(), "keep");
    }

    #[cfg(windows)]
    #[test]
    fn windows_junction_in_a_child_tree_refuses_before_removing_any_history() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let (projects, project) = store(root.path());
        fs::write(outside.path().join("sentinel"), "outside").unwrap();
        crate::test_paths::directory_link(
            outside.path(),
            &project.join(ID).join("subagents/redirect"),
        );
        assert!(delete_in(&projects, &identity()).is_err());
        assert!(project.join(format!("{ID}.jsonl")).exists());
        assert_eq!(
            fs::read_to_string(outside.path().join("sentinel")).unwrap(),
            "outside"
        );
    }
}
