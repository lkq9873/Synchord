//! Names and redirecting filesystem objects at owned mutation boundaries.
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

use synchord_protocol::{AgentPath, native_path_identity};

pub(crate) fn is_redirect(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT, every tag.
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// Git and recovery manifests use slash-separated relative names. Windows
/// must reject Win32 aliases before an operation writes even its first file.
pub(crate) fn relative(path: &str) -> Result<(), String> {
    synchord_protocol::RelPath::new(path).map_err(|e| e.to_string())?;
    if path
        .split('/')
        .any(|part| part.eq_ignore_ascii_case(".git"))
    {
        return Err("embedded Git metadata cannot be transferred".into());
    }
    #[cfg(windows)]
    for part in path.split('/') {
        if part.is_empty()
            || part.ends_with([' ', '.'])
            || part.chars().any(|c| c < ' ' || "\\:<>\"|?*".contains(c))
        {
            return Err(format!(
                "Windows recovery path is ambiguous or unsafe: {path}"
            ));
        }
        let stem = part
            .split('.')
            .next()
            .unwrap()
            .trim_end_matches(' ')
            .to_uppercase();
        let reserved = matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$" | "GIT~1"
        ) || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            });
        if reserved {
            return Err(format!("Windows reserved path cannot be recovered: {path}"));
        }
    }
    Ok(())
}

/// Reject every redirect between the selected root and a leaf. A missing
/// parent or a file-to-directory transition is checked again before writing.
/// Other inspection failures must not turn into permission to traverse.
pub(crate) fn parents(root: &Path, relative_path: &str) -> Result<(), String> {
    relative(relative_path)?;
    let mut parent = root.to_path_buf();
    let mut parts = relative_path.split('/').peekable();
    loop {
        match fs::symlink_metadata(&parent) {
            Ok(metadata) if is_redirect(&metadata) => {
                return Err(format!(
                    "symlink or reparse parent cannot be traversed: {}",
                    parent.display()
                ));
            }
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                break;
            }
            Err(e) => {
                return Err(format!(
                    "cannot inspect recovery parent {}: {e}",
                    parent.display()
                ));
            }
        }
        let Some(part) = parts.next() else { break };
        if parts.peek().is_none() {
            break;
        }
        parent.push(part);
    }
    Ok(())
}

pub(crate) fn single_link(path: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    #[cfg(unix)]
    let links = {
        use std::os::unix::fs::MetadataExt;
        metadata.nlink()
    };
    #[cfg(windows)]
    let links = {
        use std::os::windows::fs::OpenOptionsExt;
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(0x00200000)
            .open(path)?;
        u64::from(synchord_platform::file_link_count(&file)?)
    };
    #[cfg(not(any(unix, windows)))]
    let links = 1;
    let _ = (path, metadata);
    if links != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "file contains a shared hard link",
        ));
    }
    Ok(())
}

/// Conservatively reject case aliases in a manifest before touching a target.
pub(crate) fn distinct<'a>(paths: impl IntoIterator<Item = &'a String>) -> Result<(), String> {
    #[cfg(windows)]
    {
        let mut seen = std::collections::BTreeMap::new();
        for path in paths {
            relative(path)?;
            if let Some(previous) = seen.insert(path.to_uppercase(), path)
                && previous != path
            {
                return Err(format!(
                    "Windows recovery paths alias each other: {previous}, {path}"
                ));
            }
        }
    }
    #[cfg(not(windows))]
    let _ = paths;
    Ok(())
}

/// Filesystem equivalence only at a Windows Git-operation boundary. Keep wire
/// and persistent AgentPath identities lexical; 8.3 names must not look like
/// another checkout when deciding whether the selected folder is primary.
pub(crate) fn same_directory(
    a: &synchord_protocol::AgentPath,
    b: &synchord_protocol::AgentPath,
) -> bool {
    same_location(a.as_str(), b.as_str())
}

#[cfg(not(windows))]
pub(crate) fn same_location(a: &str, b: &str) -> bool {
    a == b
}

#[cfg(windows)]
pub(crate) fn same_location(a: &str, b: &str) -> bool {
    if [a, b].iter().any(|p| {
        Path::new(p)
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    }) {
        return false;
    }
    a == b || location_identity(a) == location_identity(b)
}

#[cfg(windows)]
fn location_identity(value: &str) -> PathBuf {
    let path = Path::new(value);
    canonical_location(path).unwrap_or_else(|| native_path_identity(path))
}

fn canonical_location(mut path: &Path) -> Option<PathBuf> {
    // An archived or quarantined checkout may be gone. An existing parent
    // can still identify the same location through an alias.
    let mut suffix = Vec::new();
    loop {
        match fs::canonicalize(path) {
            Ok(mut canonical) => {
                canonical.extend(suffix.into_iter().rev());
                return Some(native_path_identity(&canonical));
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                suffix.push(path.file_name()?);
                path = path.parent()?;
            }
            Err(_) => return None,
        }
    }
}

/// The path of a workspace child relative to its containing folder. The
/// lexical comparison also recognizes an archived folder that is absent.
pub(crate) fn relative_folder(root: &Path, folder: &Path) -> Option<PathBuf> {
    if let Some(relative) =
        relative_components(&native_path_identity(root), &native_path_identity(folder))
    {
        return Some(relative.to_owned());
    }
    let root = canonical_location(root)?;
    let folder = canonical_location(folder)?;
    relative_components(&root, &folder).map(Path::to_owned)
}

fn relative_components<'a>(root: &Path, folder: &'a Path) -> Option<&'a Path> {
    let relative = folder.strip_prefix(root).ok()?;
    relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
        .then_some(relative)
}

pub(crate) fn contains_folder(root: &Path, folder: &Path) -> bool {
    relative_folder(root, folder).is_some()
}

pub(crate) fn contains_workspace(root: &AgentPath, folder: &AgentPath) -> bool {
    contains_folder(Path::new(root.as_str()), Path::new(folder.as_str()))
}

pub(crate) fn same_folder(a: &Path, b: &Path) -> bool {
    native_path_identity(a) == native_path_identity(b)
        || canonical_location(a)
            .zip(canonical_location(b))
            .is_some_and(|(a, b)| a == b)
}

pub(crate) fn same_checkout(a: &AgentPath, b: &AgentPath) -> bool {
    let a = Path::new(a.as_str());
    let b = Path::new(b.as_str());
    if a == b {
        return true;
    }
    // Git siblings still share one checkout. Git markers also distinguish
    // a separate checkout placed underneath a project folder.
    match (checkout(a), checkout(b)) {
        (Some(a), Some(b)) => same_folder(&a, &b),
        _ => contains_folder(a, b) || contains_folder(b, a),
    }
}

fn checkout(path: &Path) -> Option<PathBuf> {
    let path = fs::canonicalize(path).ok()?;
    path.ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_owned)
}

#[cfg(all(test, unix))]
mod containment_tests {
    use super::*;

    #[test]
    fn compares_path_components_and_resolves_aliases() {
        let root = tempfile::tempdir().unwrap();
        let real = root.path().join("real");
        let sub = real.join("child");
        fs::create_dir_all(&sub).unwrap();
        let alias = root.path().join("alias");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        assert!(contains_folder(&real, &alias.join("child")));
        assert!(contains_folder(&alias, &sub));
        assert!(contains_folder(
            &alias.join("archived"),
            &real.join("archived/child")
        ));
        assert!(!contains_folder(&real, &root.path().join("reality")));
    }
}
