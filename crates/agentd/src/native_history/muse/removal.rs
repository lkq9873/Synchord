//! One conversation's own files, removed only while no host holds them.
//! Measured on Muse Code 1.4.4: a conversation is
//! `sessions/YYYY/MM/DD/<id>/` (`session.jsonl`, `cron.db`,
//! `tool-outputs/`, `.session.lock`) plus the derived view cache
//! `sessions/.msp-view-v1/<id>/`, and one `session-index.db` row that the
//! next host start prunes by itself. Muse Code 1.4.13 names that cache
//! `.msp-view-g6` instead on Linux and Windows alike (measured
//! 2026-10-25 in fresh isolated homes on both), and 1.4.20 names it
//! `.msp-view-g12` (measured 2026-11-16 in a fresh isolated home), so
//! every known generation is removed. There is no delete method, so this removes those directories:
//! only while `.session.lock` takes an exclusive lock (free while
//! unloaded, held while loaded), never the index by hand. Subagent
//! records live inline in `session.jsonl`, so they go with it; empty
//! date folders and trace logs stay.

use std::{
    fs,
    path::{Component, Path, PathBuf},
};
use synchord_protocol::{
    DeleteNativeSessionResponse, NativeHistoryRemovalKind, NativeSessionIdentity,
};

const MAX_LEVEL_ENTRIES: usize = 4096;
const MAX_TREE_ENTRIES: usize = 20_000;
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
        .map_err(|error| format!("Cannot inspect Muse Code history: {error}"))?;
    if !plain(&metadata) {
        return Err(
            "Muse Code history deletion refuses links, reparse points and special files.".into(),
        );
    }
    Ok(metadata)
}

fn checked_directory(path: &Path) -> Result<(), String> {
    if !checked(path)?.is_dir() {
        return Err("Muse Code history directory is not a plain directory.".into());
    }
    Ok(())
}

fn checked_parents(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(
            "Muse Code history requires an absolute directory without parent traversal.".into(),
        );
    }
    let mut parents = path.ancestors().collect::<Vec<_>>();
    parents.reverse();
    for parent in parents {
        checked_directory(parent)?;
    }
    Ok(())
}

fn level(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut dirs = Vec::new();
    for (index, entry) in fs::read_dir(dir)
        .map_err(|error| error.to_string())?
        .enumerate()
    {
        if index >= MAX_LEVEL_ENTRIES {
            return Err("The Muse Code history catalog exceeds the deletion scan limit.".into());
        }
        let path = entry.map_err(|error| error.to_string())?.path();
        let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
        // An unrelated linked entry is not searched or traversed.
        if plain(&metadata) && metadata.is_dir() {
            dirs.push(path);
        }
    }
    Ok(dirs)
}

/// The conversation directory `sessions/*/*/*/<id>`, if exactly one names
/// the id. The view caches (`sessions/.msp-view-g12/<id>`,
/// `sessions/.msp-view-g6/<id>`, and `sessions/.msp-view-v1/<id>` from
/// before the rename) sit one level up and never match this shape.
pub(super) fn find_session_dir(sessions: &Path, id: &str) -> Result<Option<PathBuf>, String> {
    checked_parents(sessions)?;
    let mut found = None;
    for year in level(sessions)? {
        for month in level(&year)? {
            for day in level(&month)? {
                let candidate = day.join(id);
                match fs::symlink_metadata(&candidate) {
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error.to_string()),
                    Ok(metadata) if !plain(&metadata) || !metadata.is_dir() => {
                        return Err(
                            "This Muse Code conversation directory is not a plain directory."
                                .into(),
                        );
                    }
                    Ok(_) => {
                        if found.replace(candidate).is_some() {
                            return Err(
                                "This Muse Code conversation id occurs in multiple date folders, so deletion is ambiguous."
                                    .into(),
                            );
                        }
                    }
                }
            }
        }
    }
    Ok(found)
}

fn check_tree(path: &Path, depth: usize, entries: &mut usize) -> Result<(), String> {
    if depth > MAX_DEPTH || *entries >= MAX_TREE_ENTRIES {
        return Err(
            "This Muse Code conversation directory exceeds the deletion scan limit.".into(),
        );
    }
    *entries += 1;
    let metadata = checked(path)?;
    if metadata.is_dir() {
        for child in fs::read_dir(path).map_err(|error| error.to_string())? {
            check_tree(
                &child.map_err(|error| error.to_string())?.path(),
                depth + 1,
                entries,
            )?;
        }
    }
    Ok(())
}

/// Whether no host holds the conversation: `.session.lock` takes an
/// exclusive lock when free. A missing lock holds nothing.
fn lock_idle(session: &Path) -> Result<(), String> {
    use fs2::FileExt;
    let lock = session.join(".session.lock");
    let file = match fs::File::open(&lock) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("Cannot inspect Muse Code history: {error}")),
    };
    if file.try_lock_exclusive().is_err() {
        return Err(
            "This Muse Code conversation is open in another client; close it there before deleting its native history."
                .into(),
        );
    }
    Ok(())
}

/// The cached views this conversation has, current name first: 1.4.20
/// writes `.msp-view-g12`, 1.4.13 wrote `.msp-view-g6`; a store from
/// before the rename keeps `.msp-view-v1`, and an upgraded store can
/// hold any of them.
const VIEW_CACHES: [&str; 3] = [".msp-view-g12", ".msp-view-g6", ".msp-view-v1"];

fn view_dirs(sessions: &Path, id: &str) -> Result<Vec<PathBuf>, String> {
    let mut views = Vec::new();
    for cache in VIEW_CACHES {
        let view = sessions.join(cache).join(id);
        match fs::symlink_metadata(&view) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
            Ok(metadata) if !plain(&metadata) || !metadata.is_dir() => {
                return Err(
                    "This Muse Code cached view directory is not a plain directory.".into(),
                );
            }
            Ok(_) => views.push(view),
        }
    }
    Ok(views)
}

fn delete_in(
    sessions: &Path,
    identity: &NativeSessionIdentity,
) -> Result<DeleteNativeSessionResponse, String> {
    super::super::removal::validate_uuid(identity)?;
    let id = &identity.native_session_id;
    let session = find_session_dir(sessions, id)?;
    let views = view_dirs(sessions, id)?;
    if session.is_none() && views.is_empty() {
        return Err("This Muse Code conversation was not found in its native history.".into());
    }
    if let Some(session) = &session {
        let mut entries = 0;
        check_tree(session, 0, &mut entries)?;
        lock_idle(session)?;
    }
    for view in &views {
        let mut entries = 0;
        check_tree(view, 0, &mut entries)?;
    }
    let mut result = DeleteNativeSessionResponse {
        success: false,
        operation: Some(NativeHistoryRemovalKind::Delete),
        reversible: Some(false),
        removed: Vec::new(),
        retained: vec![
            "Synchord's saved conversation and journal".into(),
            "The search index entry, pruned automatically the next time Muse Code starts".into(),
            "Muse Code trace logs mentioning this conversation".into(),
        ],
        warnings: Vec::new(),
    };
    // Preflighted every target before any mutation. Remove the derived
    // views first: a failure leaves the conversation for a retry, and a
    // rebuilt view is equivalent.
    for view in views {
        if let Err(error) = fs::remove_dir_all(&view) {
            result.warnings.push(format!(
                "Muse Code cached view deletion failed and the conversation remains: {error}."
            ));
            return Ok(result);
        }
        result.removed.push(view.to_string_lossy().into_owned());
    }
    if let Some(session) = session {
        if let Err(error) = fs::remove_dir_all(&session) {
            result.warnings.push(format!(
                "Muse Code conversation deletion failed after its cached view was removed: {error}."
            ));
            return Ok(result);
        }
        result.removed.push(session.to_string_lossy().into_owned());
    } else {
        result.warnings.push(
            "The conversation directory was already gone; only its cached view was removed.".into(),
        );
    }
    result.success = true;
    Ok(result)
}

pub(in crate::native_history) async fn delete(
    identity: &NativeSessionIdentity,
) -> Result<DeleteNativeSessionResponse, String> {
    let home =
        crate::muse_msp_subagents::muse_home().ok_or("Muse Code data home is unavailable.")?;
    let sessions = home.join("sessions");
    let identity = identity.clone();
    tokio::task::spawn_blocking(move || delete_in(&sessions, &identity))
        .await
        .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::{AgentKind, SessionTransport};
    const ID: &str = "01a12675-2416-79b2-9f1a-059374ec4fdc";
    const OTHER: &str = "01a12675-2416-79b2-9f1a-059374ec4f00";
    fn identity() -> NativeSessionIdentity {
        NativeSessionIdentity {
            agent: AgentKind::Muse,
            transport: SessionTransport::Msp,
            native_session_id: ID.into(),
        }
    }
    fn store(root: &Path) -> PathBuf {
        let sessions = root.join("sessions");
        let session = sessions.join("2026/10/11").join(ID);
        fs::create_dir_all(session.join("tool-outputs")).unwrap();
        fs::write(session.join("session.jsonl"), "record").unwrap();
        fs::write(session.join("cron.db"), "cron").unwrap();
        fs::write(session.join(".session.lock"), "").unwrap();
        let view = sessions.join(".msp-view-v1").join(ID);
        fs::create_dir_all(&view).unwrap();
        fs::write(view.join("HEAD.json"), "head").unwrap();
        let neighbor = sessions.join("2026/10/11").join(OTHER);
        fs::create_dir_all(&neighbor).unwrap();
        fs::write(neighbor.join("session.jsonl"), "neighbor").unwrap();
        sessions
    }
    #[test]
    fn only_the_conversation_and_its_cached_view_are_removed() {
        let root = tempfile::tempdir().unwrap();
        let sessions = store(root.path());
        let deleted = delete_in(&sessions, &identity()).unwrap();
        assert!(deleted.success);
        assert_eq!(deleted.removed.len(), 2);
        assert!(!sessions.join("2026/10/11").join(ID).exists());
        assert!(!sessions.join(".msp-view-v1").join(ID).exists());
        assert_eq!(
            fs::read_to_string(
                sessions
                    .join("2026/10/11")
                    .join(OTHER)
                    .join("session.jsonl")
            )
            .unwrap(),
            "neighbor"
        );
        assert!(deleted.warnings.is_empty());
        assert!(delete_in(&sessions, &identity()).is_err());
    }
    #[test]
    fn a_missing_view_still_deletes_and_a_partial_view_is_finished() {
        let root = tempfile::tempdir().unwrap();
        let sessions = store(root.path());
        fs::remove_dir_all(sessions.join(".msp-view-v1").join(ID)).unwrap();
        let deleted = delete_in(&sessions, &identity()).unwrap();
        assert!(deleted.success);
        assert_eq!(deleted.removed.len(), 1);
        assert!(deleted.warnings.is_empty());

        let sessions = store(root.path());
        fs::remove_dir_all(sessions.join("2026/10/11").join(ID)).unwrap();
        let finished = delete_in(&sessions, &identity()).unwrap();
        assert!(finished.success);
        assert_eq!(finished.removed.len(), 1);
        assert!(
            finished
                .warnings
                .iter()
                .any(|warning| warning.contains("already gone")),
            "{:?}",
            finished.warnings
        );
        assert!(!sessions.join(".msp-view-v1").join(ID).exists());
    }
    #[test]
    fn the_current_view_cache_is_removed_and_legacy_views_with_it() {
        // Muse Code 1.4.13 names the view `.msp-view-g6` on Linux and
        // Windows alike; older stores keep
        // `.msp-view-v1`. Both generations go with the conversation.
        let root = tempfile::tempdir().unwrap();
        let sessions = store(root.path());
        fs::remove_dir_all(sessions.join(".msp-view-v1").join(ID)).unwrap();
        let current = sessions.join(".msp-view-g6").join(ID);
        fs::create_dir_all(&current).unwrap();
        fs::write(current.join("HEAD.json"), "head").unwrap();
        let deleted = delete_in(&sessions, &identity()).unwrap();
        assert!(deleted.success);
        assert_eq!(deleted.removed.len(), 2);
        assert!(!current.exists());
        assert!(!sessions.join("2026/10/11").join(ID).exists());

        let sessions = store(root.path());
        let current = sessions.join(".msp-view-g6").join(ID);
        fs::create_dir_all(&current).unwrap();
        fs::write(current.join("HEAD.json"), "head").unwrap();
        let deleted = delete_in(&sessions, &identity()).unwrap();
        assert!(deleted.success);
        assert_eq!(deleted.removed.len(), 3);
        assert!(!current.exists());
        assert!(!sessions.join(".msp-view-v1").join(ID).exists());
    }
    #[test]
    fn the_g12_view_cache_is_removed_with_the_conversation() {
        // Muse Code 1.4.20 names the view `.msp-view-g12` (measured
        // 2026-11-16 in a fresh isolated home); it goes with the
        // conversation like the older generations.
        let root = tempfile::tempdir().unwrap();
        let sessions = store(root.path());
        let g12 = sessions.join(".msp-view-g12").join(ID);
        fs::create_dir_all(&g12).unwrap();
        fs::write(g12.join("HEAD.json"), "head").unwrap();
        let deleted = delete_in(&sessions, &identity()).unwrap();
        assert!(deleted.success);
        assert_eq!(deleted.removed.len(), 3);
        assert!(!g12.exists());
        assert!(!sessions.join("2026/10/11").join(ID).exists());
    }
    #[test]
    fn an_unknown_or_ambiguous_id_removes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let sessions = store(root.path());
        let mut unknown = identity();
        unknown.native_session_id = "01a12675-2416-79b2-9f1a-059374ec4000".into();
        assert!(
            delete_in(&sessions, &unknown)
                .unwrap_err()
                .contains("was not found")
        );
        let duplicate = sessions.join("2026/10/12").join(ID);
        fs::create_dir_all(&duplicate).unwrap();
        assert!(
            delete_in(&sessions, &identity())
                .unwrap_err()
                .contains("ambiguous")
        );
        assert!(
            sessions
                .join("2026/10/11")
                .join(ID)
                .join("session.jsonl")
                .exists()
        );
        assert!(
            sessions
                .join(".msp-view-v1")
                .join(ID)
                .join("HEAD.json")
                .exists()
        );
    }
    #[test]
    fn a_held_lock_refuses_before_any_file_is_removed() {
        use fs2::FileExt;
        let root = tempfile::tempdir().unwrap();
        let sessions = store(root.path());
        let held =
            fs::File::open(sessions.join("2026/10/11").join(ID).join(".session.lock")).unwrap();
        held.lock_exclusive().unwrap();
        assert!(
            delete_in(&sessions, &identity())
                .unwrap_err()
                .contains("open in another client")
        );
        assert!(
            sessions
                .join("2026/10/11")
                .join(ID)
                .join("session.jsonl")
                .exists()
        );
        assert!(
            sessions
                .join(".msp-view-v1")
                .join(ID)
                .join("HEAD.json")
                .exists()
        );
        // Concurrent tests spawn children: between fork and exec, an
        // inherited descriptor can outlive this one. Unlock the shared file
        // description explicitly before testing the now-idle conversation.
        FileExt::unlock(&held).unwrap();
        drop(held);
        assert!(delete_in(&sessions, &identity()).unwrap().success);
    }
    #[cfg(unix)]
    #[test]
    fn links_and_traversal_are_refused_before_mutation() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let sessions = store(root.path());
        let outside = root.path().join("keep");
        fs::write(&outside, "keep").unwrap();
        let link = sessions
            .join("2026/10/11")
            .join(ID)
            .join("tool-outputs/link");
        symlink(&outside, &link).unwrap();
        assert!(delete_in(&sessions, &identity()).is_err());
        assert!(
            sessions
                .join("2026/10/11")
                .join(ID)
                .join("session.jsonl")
                .exists()
        );
        assert_eq!(fs::read_to_string(&outside).unwrap(), "keep");
        fs::remove_file(&link).unwrap();
        let mut bad = identity();
        bad.native_session_id = "../../keep".into();
        assert!(delete_in(&sessions, &bad).is_err());
        assert_eq!(fs::read_to_string(&outside).unwrap(), "keep");
    }

    #[cfg(windows)]
    #[test]
    fn windows_junction_in_a_session_refuses_before_removing_history_or_view_cache() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let sessions = store(root.path());
        let session = sessions.join("2026/10/11").join(ID);
        fs::write(outside.path().join("sentinel"), "outside").unwrap();
        crate::test_paths::directory_link(outside.path(), &session.join("redirect"));
        assert!(delete_in(&sessions, &identity()).is_err());
        assert!(session.join("session.jsonl").exists());
        assert!(
            sessions
                .join(".msp-view-v1")
                .join(ID)
                .join("HEAD.json")
                .exists()
        );
        assert_eq!(
            fs::read_to_string(outside.path().join("sentinel")).unwrap(),
            "outside"
        );
    }
}
