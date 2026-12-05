//! Copies keep their own files. Old native URIs resolve only inside that copy.
use std::{
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

const MANIFEST: &str = ".synchord-artifact-origins.json";
const MAX_MANIFEST: u64 = 32 * 1024;
const MAX_BYTES: u64 = 256 * 1024 * 1024;
const MAX_FILES: usize = 4096;

fn open_plain(path: &Path) -> Result<fs::File, String> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path).map_err(|e| e.to_string())?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Err("Artifact must be a regular file".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err("Artifact must not be a reparse point".into());
        }
    }
    Ok(file)
}

fn windows_segments(path: &str) -> Option<(u8, Vec<&str>)> {
    if !super::policy::is_windows_drive(path) || path.contains('\0') {
        return None;
    }
    let drive = path.as_bytes()[0].to_ascii_uppercase();
    let mut segments = Vec::new();
    for segment in path[3..].split(['/', '\\']) {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return None;
        }
        segments.push(segment);
    }
    Some((drive, segments))
}

fn valid_origin(path: &Path) -> bool {
    if path.is_absolute() && !path.components().any(|c| matches!(c, Component::ParentDir)) {
        return path
            .to_str()
            .is_none_or(|s| !s.split(['/', '\\']).any(|part| part == ".."));
    }
    path.to_str().and_then(windows_segments).is_some()
}

fn strip_origin(path: &Path, origin: &Path) -> Option<PathBuf> {
    if let (Some((p_drive, p_segs)), Some((o_drive, o_segs))) = (
        path.to_str().and_then(windows_segments),
        origin.to_str().and_then(windows_segments),
    ) {
        if p_drive == o_drive && p_segs.starts_with(&o_segs) {
            let mut relative = PathBuf::new();
            for segment in &p_segs[o_segs.len()..] {
                relative.push(segment);
            }
            return (!relative.as_os_str().is_empty()).then_some(relative);
        }
        return None;
    }
    path.strip_prefix(origin)
        .ok()
        .filter(|rel| !rel.as_os_str().is_empty())
        .map(Path::to_path_buf)
}

fn origins(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let path = folder.join(MANIFEST);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Ok(meta) if meta.is_file() && meta.len() <= MAX_MANIFEST => {
            let mut data = Vec::new();
            open_plain(&path)?
                .take(MAX_MANIFEST + 1)
                .read_to_end(&mut data)
                .map_err(|e| e.to_string())?;
            let rows: Vec<PathBuf> = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
            if rows.len() > 64 || rows.iter().any(|p| !valid_origin(p)) {
                return Err("Invalid copied artifact origins".into());
            }
            Ok(rows)
        }
        _ => Err("Copied artifact origins must be a bounded regular file".into()),
    }
}

/// Reject links at every component, including links inside a brain directory.
fn plain(path: &Path, folder: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(folder) else {
        return false;
    };
    let mut current = folder.to_path_buf();
    if !fs::symlink_metadata(&current).is_ok_and(|m| m.is_dir()) {
        return false;
    }
    for component in relative.components() {
        if !matches!(component, Component::Normal(_)) {
            return false;
        }
        current.push(component);
        if !fs::symlink_metadata(&current).is_ok_and(|m| m.is_file() || m.is_dir()) {
            return false;
        }
    }
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

pub(super) fn resolve(path: &Path, folder: &Path) -> Option<PathBuf> {
    if let Some(relative) = strip_origin(path, folder) {
        let owned = folder.join(relative);
        if plain(&owned, folder) {
            return Some(owned);
        }
    } else if plain(path, folder) {
        return Some(path.to_path_buf());
    }
    for origin in origins(folder).ok()? {
        if let Some(relative) = strip_origin(path, &origin) {
            let owned = folder.join(relative);
            if plain(&owned, folder) {
                return Some(owned);
            }
        }
    }
    None
}

/// Native StartCascade copies steps, but not brain files (2.22.0 measured).
/// The destination is a fresh private conversation, never a vendor directory.
pub(super) fn copy(source: &Path, destination: &Path) -> Result<(), String> {
    match fs::symlink_metadata(source) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Ok(m) if m.is_dir() => {}
        _ => return Err("Artifact source must be a plain conversation directory".into()),
    }
    fs::create_dir_all(destination).map_err(|e| e.to_string())?;
    if !fs::symlink_metadata(destination).is_ok_and(|m| m.is_dir()) {
        return Err("Artifact destination must be a plain conversation directory".into());
    }
    let mut pending = vec![(source.to_path_buf(), destination.to_path_buf(), 0)];
    let mut count = 0;
    let mut bytes = 0u64;
    while let Some((from, to, depth)) = pending.pop() {
        if depth > 32 {
            return Err("Artifact directory exceeds its depth limit".into());
        }
        for entry in fs::read_dir(from).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry.file_name() == MANIFEST {
                continue;
            }
            // Each native conversation creates its own runtime logs and
            // scratch folders. They are not the person's artifact payload,
            // and must never overwrite the new conversation's live log.
            if depth == 0
                && matches!(
                    entry.file_name().to_str(),
                    Some(".system_generated" | "scratch")
                )
            {
                continue;
            }
            count += 1;
            if count > MAX_FILES {
                return Err("Artifact copy exceeds its file limit".into());
            }
            let target = to.join(entry.file_name());
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if kind.is_dir() {
                match fs::create_dir(&target) {
                    Ok(()) => {}
                    Err(e)
                        if e.kind() == std::io::ErrorKind::AlreadyExists
                            && fs::symlink_metadata(&target).is_ok_and(|m| m.is_dir()) => {}
                    Err(e) => return Err(e.to_string()),
                }
                pending.push((entry.path(), target, depth + 1));
            } else if kind.is_file() {
                let mut file = open_plain(&entry.path())?;
                let length = file.metadata().map_err(|e| e.to_string())?.len();
                bytes = bytes
                    .checked_add(length)
                    .filter(|n| *n <= MAX_BYTES)
                    .ok_or("Artifact copy exceeds its 256 MiB limit")?;
                let mut output = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(target)
                    .map_err(|e| e.to_string())?;
                let copied = std::io::copy(
                    &mut std::io::Read::by_ref(&mut file).take(length + 1),
                    &mut output,
                )
                .map_err(|e| e.to_string())?;
                if copied != length {
                    return Err("Artifact changed during copying; retry when idle".into());
                }
            } else {
                return Err("Artifact copy does not follow links or special files".into());
            }
        }
    }
    let mut aliases = origins(source)?;
    if !aliases.contains(&source.to_path_buf()) {
        aliases.push(source.to_path_buf());
    }
    let data = serde_json::to_vec(&aliases).map_err(|e| e.to_string())?;
    if data.len() as u64 > MAX_MANIFEST {
        return Err("Artifact origins exceed their size limit".into());
    }
    crate::atomic_file::write(&destination.join(MANIFEST), &data).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn references_survive_source_deletion_and_another_fork() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("cli");
        let copy1 = root.path().join("copy");
        let fork = root.path().join("fork");
        fs::create_dir_all(source.join("nested")).unwrap();
        let original = source.join("nested/result.md");
        fs::write(&original, "artifact").unwrap();
        copy(&source, &copy1).unwrap();
        copy(&copy1, &fork).unwrap();
        fs::remove_dir_all(&source).unwrap();
        fs::remove_dir_all(&copy1).unwrap();
        assert_eq!(
            resolve(&original, &fork),
            Some(fork.join("nested/result.md"))
        );
        assert!(resolve(&fork.join("../other"), &fork).is_none());
        assert!(resolve(&root.path().join("unrelated"), &fork).is_none());
    }
    #[test]
    fn windows_drive_origins_resolve_uri_paths_and_refuse_parent_traversal() {
        let root = tempfile::tempdir().unwrap();
        let fork = root.path().join("fork");
        fs::create_dir_all(fork.join("nested")).unwrap();
        fs::write(fork.join("nested/result.md"), "windows artifact").unwrap();
        fs::write(root.path().join("outside.md"), "private").unwrap();
        fs::write(
            fork.join(MANIFEST),
            r#"["C:\\Users\\me\\.gemini\\antigravity-cli\\brain\\orig"]"#,
        )
        .unwrap();
        for uri in [
            "file:///C:/Users/me/.gemini/antigravity-cli/brain/orig/nested/result.md",
            "file:///c%3A/Users/me/.gemini/antigravity-cli/brain/orig/nested/result.md",
        ] {
            let path = PathBuf::from(super::super::policy::uri_path(uri).unwrap());
            assert_eq!(resolve(&path, &fork), Some(fork.join("nested/result.md")));
        }
        assert!(
            resolve(
                Path::new(r"C:\Users\me\.gemini\antigravity-cli\brain\orig\..\outside.md"),
                &fork
            )
            .is_none()
        );
        assert!(
            resolve(
                Path::new(r"D:\Users\me\.gemini\antigravity-cli\brain\orig\nested\result.md"),
                &fork
            )
            .is_none()
        );
        fs::write(fork.join(MANIFEST), r#"["C:\\Users\\me\\..\\bad"]"#).unwrap();
        assert!(origins(&fork).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn copies_and_reads_refuse_symlinks() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        fs::create_dir(&source).unwrap();
        fs::write(root.path().join("outside"), "private").unwrap();
        std::os::unix::fs::symlink(root.path().join("outside"), source.join("link")).unwrap();
        assert!(resolve(&source.join("link"), &source).is_none());
        assert!(copy(&source, &root.path().join("copy")).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_artifact_junction_never_copies_or_resolves_an_external_file() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        fs::create_dir(&source).unwrap();
        fs::write(outside.path().join("sentinel.md"), "outside").unwrap();
        crate::test_paths::directory_link(outside.path(), &source.join("linked"));
        assert!(copy(&source, &root.path().join("copy")).is_err());
        assert!(resolve(&source.join("linked/sentinel.md"), &source).is_none());
        assert_eq!(
            fs::read_to_string(outside.path().join("sentinel.md")).unwrap(),
            "outside"
        );
    }
}

#[cfg(test)]
#[test]
fn artifact_origins_replacement_survives_process_kills() {
    crate::state_crash_tests::file(|root, generation| {
        let source = root.join(generation);
        let destination = root.join("copied-brain");
        fs::create_dir_all(&source).unwrap();
        copy(&source, &destination).unwrap();
        destination.join(MANIFEST)
    });
}
