use std::fmt;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Instant;

use base64::Engine;
use synchord_protocol::{
    InspectWorkspacePathsResponse, ListWorkspaceDirectoryResponse, ReadWorkspaceFileResponse,
    ReadWorkspaceImageResponse, RelPath, SearchWorkspaceFilesResponse, WorkspaceEntry,
    WorkspaceEntryKind, WorkspacePathState, WorkspacePathStatus,
};

mod documents;
mod suggest;
pub(crate) use documents::office_text;
pub(crate) use suggest::suggest_files;

const MAX_TEXT_WINDOW_BYTES: u64 = 1024 * 1024;
const MAX_TEXT_SCAN_BYTES: u64 = 64 * 1024 * 1024;
const MAX_IMAGE_FILE_BYTES: u64 = 5 * 1024 * 1024;
const MAX_SEARCH_QUERY_CHARS: usize = 128;
const MAX_SEARCH_RESULTS: usize = 100;
const MAX_SEARCH_ENTRIES: usize = 50_000;
const MAX_INSPECT_PATHS: usize = 128;

#[derive(Debug)]
pub(crate) struct WorkspaceError(String);

impl WorkspaceError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for WorkspaceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for WorkspaceError {}

pub(crate) async fn list_directory(
    workspace_root: PathBuf,
    directory: Option<RelPath>,
) -> Result<ListWorkspaceDirectoryResponse, WorkspaceError> {
    tokio::task::spawn_blocking(move || list_directory_sync(&workspace_root, directory))
        .await
        .map_err(|error| WorkspaceError::new(format!("workspace task failed: {error}")))?
}

pub(crate) async fn read_file(
    workspace_root: PathBuf,
    path: RelPath,
    offset_bytes: Option<u64>,
    start_line: Option<u32>,
) -> Result<ReadWorkspaceFileResponse, WorkspaceError> {
    tokio::task::spawn_blocking(move || {
        read_file_sync(&workspace_root, path, offset_bytes, start_line)
    })
    .await
    .map_err(|error| WorkspaceError::new(format!("workspace task failed: {error}")))?
}

pub(crate) async fn search_files(
    workspace_root: PathBuf,
    query: String,
) -> Result<SearchWorkspaceFilesResponse, WorkspaceError> {
    let deadline = Instant::now() + crate::rpc_budget::bounded_rpc_timeout();
    tokio::task::spawn_blocking(move || search_files_sync(&workspace_root, &query, Some(deadline)))
        .await
        .map_err(|error| WorkspaceError::new(format!("workspace task failed: {error}")))?
}

pub(crate) async fn read_image(
    workspace_root: PathBuf,
    path: RelPath,
) -> Result<ReadWorkspaceImageResponse, WorkspaceError> {
    tokio::task::spawn_blocking(move || {
        read_image_sync(&workspace_root, path, MAX_IMAGE_FILE_BYTES)
    })
    .await
    .map_err(|error| WorkspaceError::new(format!("workspace task failed: {error}")))?
}

/// A bounded read-only preview of a PDF or an Office Open XML file.
pub(crate) async fn preview_file(
    workspace_root: PathBuf,
    path: RelPath,
    sheet: Option<String>,
) -> Result<synchord_protocol::PreviewWorkspaceFileResponse, WorkspaceError> {
    tokio::task::spawn_blocking(move || documents::preview_sync(&workspace_root, path, sheet))
        .await
        .map_err(|error| WorkspaceError::new(format!("workspace task failed: {error}")))?
}

pub(crate) async fn inspect_paths(
    workspace_root: PathBuf,
    paths: Vec<RelPath>,
) -> Result<InspectWorkspacePathsResponse, WorkspaceError> {
    tokio::task::spawn_blocking(move || inspect_paths_sync(&workspace_root, paths))
        .await
        .map_err(|error| WorkspaceError::new(format!("workspace task failed: {error}")))?
}

fn inspect_paths_sync(
    workspace_root: &Path,
    paths: Vec<RelPath>,
) -> Result<InspectWorkspacePathsResponse, WorkspaceError> {
    if paths.len() > MAX_INSPECT_PATHS {
        return Err(WorkspaceError::new(format!(
            "workspace observation accepts at most {MAX_INSPECT_PATHS} paths"
        )));
    }
    let canonical_root = canonical_target(workspace_root, None)?;
    let states = paths
        .into_iter()
        .map(|path| {
            let requested = workspace_root.join(path.as_str());
            match fs::symlink_metadata(&requested) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => WorkspacePathState {
                    path,
                    status: WorkspacePathStatus::Missing,
                    revision: None,
                    byte_len: None,
                },
                Err(_) => WorkspacePathState {
                    path,
                    status: WorkspacePathStatus::Unavailable,
                    revision: None,
                    byte_len: None,
                },
                Ok(_) => match fs::canonicalize(&requested)
                    .ok()
                    .filter(|target| target.starts_with(&canonical_root))
                    .and_then(|target| fs::metadata(target).ok())
                {
                    Some(metadata) if metadata.is_file() || metadata.is_dir() => {
                        observed_path_state(path, &metadata)
                    }
                    _ => WorkspacePathState {
                        path,
                        status: WorkspacePathStatus::Unavailable,
                        revision: None,
                        byte_len: None,
                    },
                },
            }
        })
        .collect();
    Ok(InspectWorkspacePathsResponse { paths: states })
}

fn canonical_target(
    workspace_root: &Path,
    relative: Option<&RelPath>,
) -> Result<PathBuf, WorkspaceError> {
    let canonical_root = fs::canonicalize(workspace_root).map_err(|error| {
        WorkspaceError::new(format!(
            "cannot access workspace {}: {error}",
            workspace_root.display()
        ))
    })?;
    let requested = relative
        .map(|path| workspace_root.join(path.as_str()))
        .unwrap_or_else(|| workspace_root.to_path_buf());
    let canonical = fs::canonicalize(&requested).map_err(|error| {
        WorkspaceError::new(format!("cannot access {}: {error}", requested.display()))
    })?;
    if !canonical.starts_with(&canonical_root) {
        return Err(WorkspaceError::new("path resolves outside the workspace"));
    }
    Ok(canonical)
}

fn list_directory_sync(
    workspace_root: &Path,
    directory: Option<RelPath>,
) -> Result<ListWorkspaceDirectoryResponse, WorkspaceError> {
    let target = canonical_target(workspace_root, directory.as_ref())?;
    if !target.is_dir() {
        return Err(WorkspaceError::new("requested path is not a directory"));
    }

    let mut entries = Vec::new();
    let read_dir = fs::read_dir(&target).map_err(|error| {
        WorkspaceError::new(format!("cannot list {}: {error}", target.display()))
    })?;
    for entry in read_dir {
        let entry = entry.map_err(|error| {
            WorkspaceError::new(format!("cannot read directory entry: {error}"))
        })?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| WorkspaceError::new("workspace contains a non-UTF-8 filename"))?;
        let relative = match &directory {
            Some(parent) => format!("{}/{}", parent.as_str(), name),
            None => name.clone(),
        };
        let path = RelPath::new(relative)
            .map_err(|error| WorkspaceError::new(format!("invalid workspace entry: {error}")))?;
        let metadata = fs::symlink_metadata(entry.path()).map_err(|error| {
            WorkspaceError::new(format!(
                "cannot inspect {}: {error}",
                entry.path().display()
            ))
        })?;
        let file_type = metadata.file_type();
        let kind = if crate::path_guard::is_redirect(&metadata) {
            WorkspaceEntryKind::Symlink
        } else if file_type.is_dir() {
            WorkspaceEntryKind::Directory
        } else if file_type.is_file() {
            WorkspaceEntryKind::File
        } else if file_type.is_symlink() {
            WorkspaceEntryKind::Symlink
        } else {
            WorkspaceEntryKind::Other
        };
        entries.push(WorkspaceEntry {
            name,
            path,
            kind,
            byte_len: file_type.is_file().then_some(metadata.len()),
        });
    }
    entries.sort_by(|left, right| {
        entry_rank(&left.kind)
            .cmp(&entry_rank(&right.kind))
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            .then_with(|| left.name.cmp(&right.name))
    });

    Ok(ListWorkspaceDirectoryResponse { directory, entries })
}

fn entry_rank(kind: &WorkspaceEntryKind) -> u8 {
    match kind {
        WorkspaceEntryKind::Directory => 0,
        WorkspaceEntryKind::File => 1,
        WorkspaceEntryKind::Symlink => 2,
        WorkspaceEntryKind::Other => 3,
    }
}

fn search_files_sync(
    workspace_root: &Path,
    query: &str,
    deadline: Option<Instant>,
) -> Result<SearchWorkspaceFilesResponse, WorkspaceError> {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > MAX_SEARCH_QUERY_CHARS {
        return Err(WorkspaceError::new(
            "file search query must contain 1 to 128 characters",
        ));
    }
    let canonical_root = canonical_target(workspace_root, None)?;
    let query = query.to_lowercase();
    let mut pending = vec![canonical_root.clone()];
    let mut visited = 0usize;
    let mut paths = Vec::new();
    let mut truncated = false;

    while let Some(directory) = pending.pop() {
        if search_deadline_exceeded(deadline) {
            return Err(WorkspaceError::new(crate::rpc_budget::timeout_message(
                "workspace.searchFiles",
            )));
        }
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries {
            if search_deadline_exceeded(deadline) {
                return Err(WorkspaceError::new(crate::rpc_budget::timeout_message(
                    "workspace.searchFiles",
                )));
            }
            if visited >= MAX_SEARCH_ENTRIES {
                truncated = true;
                break;
            }
            visited += 1;
            let Ok(entry) = entry else { continue };
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if file_type.is_dir() {
                if !matches!(name, ".git" | "node_modules" | "target" | "dist" | ".cache") {
                    pending.push(entry.path());
                }
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let entry_path = entry.path();
            let Ok(relative) = entry_path.strip_prefix(&canonical_root) else {
                continue;
            };
            let Some(relative) = relative.to_str() else {
                continue;
            };
            let normalized = relative.replace(std::path::MAIN_SEPARATOR, "/");
            if normalized.to_lowercase().contains(&query) {
                if paths.len() >= MAX_SEARCH_RESULTS {
                    truncated = true;
                    break;
                }
                if let Ok(path) = RelPath::new(normalized) {
                    paths.push(path);
                }
            }
        }
        if truncated {
            break;
        }
    }
    paths.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    Ok(SearchWorkspaceFilesResponse { paths, truncated })
}

fn search_deadline_exceeded(deadline: Option<Instant>) -> bool {
    deadline.is_some_and(|deadline| Instant::now() >= deadline)
}

fn observed_path_state(path: RelPath, metadata: &fs::Metadata) -> WorkspacePathState {
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
    let revision = modified.map(|value| {
        format!(
            "{}:{}:{}",
            metadata.len(),
            value.as_secs(),
            value.subsec_nanos()
        )
    });
    if metadata.is_dir() {
        return WorkspacePathState {
            path,
            status: if revision.is_some() {
                WorkspacePathStatus::Directory
            } else {
                WorkspacePathStatus::Unavailable
            },
            revision,
            byte_len: None,
        };
    }
    WorkspacePathState {
        path,
        status: if revision.is_some() {
            WorkspacePathStatus::File
        } else {
            WorkspacePathStatus::Unavailable
        },
        revision,
        byte_len: Some(metadata.len()),
    }
}

fn read_file_sync(
    workspace_root: &Path,
    path: RelPath,
    offset_bytes: Option<u64>,
    start_line: Option<u32>,
) -> Result<ReadWorkspaceFileResponse, WorkspaceError> {
    let target = canonical_target(workspace_root, Some(&path))?;
    let metadata = fs::metadata(&target).map_err(|error| {
        WorkspaceError::new(format!("cannot inspect {}: {error}", target.display()))
    })?;
    if !metadata.is_file() {
        return Err(WorkspaceError::new("requested path is not a regular file"));
    }
    let byte_len = metadata.len();

    let mut actual_offset = offset_bytes.unwrap_or(0);
    let mut resolved_start_line = None;
    if let Some(line) = start_line {
        if line == 0 {
            return Err(WorkspaceError::new("start_line is 1-indexed"));
        }
        actual_offset = line_offset(&target, line)?;
        if line == 1 || actual_offset < byte_len {
            resolved_start_line = Some(line);
        }
    }

    if actual_offset >= byte_len {
        return Ok(ReadWorkspaceFileResponse {
            path,
            content: String::new(),
            byte_len,
            offset_bytes: byte_len,
            start_line: resolved_start_line,
            truncated: false,
            next_offset_bytes: None,
        });
    }

    let mut file = fs::File::open(&target).map_err(|error| {
        WorkspaceError::new(format!("cannot open {}: {error}", target.display()))
    })?;
    file.seek(SeekFrom::Start(actual_offset)).map_err(|error| {
        WorkspaceError::new(format!("cannot seek {}: {error}", target.display()))
    })?;
    if start_line.is_none() && actual_offset > 0 {
        actual_offset = skip_incomplete_utf8(&mut file, actual_offset)?;
    }

    let mut bytes = Vec::new();
    (&mut file)
        .take(MAX_TEXT_WINDOW_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            WorkspaceError::new(format!("cannot read {}: {error}", target.display()))
        })?;
    let truncated = actual_offset.saturating_add(bytes.len() as u64) < byte_len
        || bytes.len() as u64 > MAX_TEXT_WINDOW_BYTES;
    bytes.truncate(MAX_TEXT_WINDOW_BYTES as usize);
    if bytes.contains(&0) {
        return Err(WorkspaceError::new(
            "binary files are not supported by the text viewer",
        ));
    }

    let (content, consumed) = match std::str::from_utf8(&bytes) {
        Ok(content) => (content.to_owned(), bytes.len() as u64),
        Err(error) if truncated && error.error_len().is_none() => {
            let valid = error.valid_up_to();
            (
                String::from_utf8(bytes[..valid].to_vec())
                    .map_err(|_| WorkspaceError::new("file is not valid UTF-8 text"))?,
                valid as u64,
            )
        }
        Err(_) => return Err(WorkspaceError::new("file is not valid UTF-8 text")),
    };
    if resolved_start_line.is_none() && actual_offset == 0 {
        resolved_start_line = Some(1);
    }

    Ok(ReadWorkspaceFileResponse {
        path,
        content,
        byte_len,
        offset_bytes: actual_offset,
        start_line: resolved_start_line,
        truncated,
        next_offset_bytes: truncated.then_some(actual_offset.saturating_add(consumed)),
    })
}

fn line_offset(target: &Path, start_line: u32) -> Result<u64, WorkspaceError> {
    if start_line == 1 {
        return Ok(0);
    }
    let mut file = fs::File::open(target).map_err(|error| {
        WorkspaceError::new(format!("cannot open {}: {error}", target.display()))
    })?;
    let mut scanned = 0u64;
    let mut line = 1u32;
    let mut buffer = [0u8; 8192];
    loop {
        let read = file.read(&mut buffer).map_err(|error| {
            WorkspaceError::new(format!("cannot read {}: {error}", target.display()))
        })?;
        if read == 0 {
            return Ok(scanned);
        }
        if scanned.saturating_add(read as u64) > MAX_TEXT_SCAN_BYTES {
            return Err(WorkspaceError::new(
                "line lookup stopped after scanning 64 MiB; use a byte offset instead",
            ));
        }
        for (index, byte) in buffer[..read].iter().enumerate() {
            if *byte == b'\n' {
                line += 1;
                if line == start_line {
                    return Ok(scanned.saturating_add(index as u64).saturating_add(1));
                }
            }
        }
        scanned = scanned.saturating_add(read as u64);
    }
}

fn skip_incomplete_utf8(file: &mut fs::File, offset: u64) -> Result<u64, WorkspaceError> {
    let mut cursor = offset;
    loop {
        let mut byte = [0u8; 1];
        let read = file
            .read(&mut byte)
            .map_err(|error| WorkspaceError::new(format!("cannot read workspace file: {error}")))?;
        if read == 0 {
            return Ok(cursor);
        }
        if byte[0] & 0xC0 != 0x80 {
            file.seek(SeekFrom::Start(cursor)).map_err(|error| {
                WorkspaceError::new(format!("cannot seek workspace file: {error}"))
            })?;
            return Ok(cursor);
        }
        cursor = cursor.saturating_add(1);
    }
}

pub(crate) fn validate_attachment_references(
    workspace_root: &Path,
    paths: &[RelPath],
) -> Result<(), WorkspaceError> {
    for path in paths {
        let target = canonical_target(workspace_root, Some(path))?;
        let metadata = fs::metadata(&target).map_err(|error| {
            WorkspaceError::new(format!(
                "cannot inspect workspace attachment {}: {error}",
                path.as_str()
            ))
        })?;
        if !metadata.is_file() {
            return Err(WorkspaceError::new(format!(
                "workspace attachment {} is not a regular file",
                path.as_str()
            )));
        }
    }
    Ok(())
}

fn read_image_sync(
    workspace_root: &Path,
    path: RelPath,
    max_bytes: u64,
) -> Result<ReadWorkspaceImageResponse, WorkspaceError> {
    let target = canonical_target(workspace_root, Some(&path))?;
    let metadata = fs::metadata(&target).map_err(|error| {
        WorkspaceError::new(format!("cannot inspect {}: {error}", target.display()))
    })?;
    if !metadata.is_file() {
        return Err(WorkspaceError::new("requested path is not a regular file"));
    }
    if metadata.len() > max_bytes {
        return Err(WorkspaceError::new(format!(
            "image exceeds the {} MiB preview limit",
            max_bytes / (1024 * 1024)
        )));
    }

    let bytes = fs::read(&target).map_err(|error| {
        WorkspaceError::new(format!("cannot read {}: {error}", target.display()))
    })?;
    if bytes.len() as u64 > max_bytes {
        return Err(WorkspaceError::new(format!(
            "image exceeds the {} MiB preview limit",
            max_bytes / (1024 * 1024)
        )));
    }
    let mime_type = image_mime_type(&bytes)
        .ok_or_else(|| WorkspaceError::new("unsupported or invalid image format"))?;
    let byte_len = bytes.len() as u64;

    Ok(ReadWorkspaceImageResponse {
        path,
        mime_type: mime_type.to_owned(),
        data_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
        byte_len,
    })
}

fn image_mime_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else if bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        Some("image/x-icon")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestWorkspace(PathBuf);

    impl TestWorkspace {
        fn new() -> Self {
            // A clock reading is not a unique name. `SystemTime` advances in
            // ~15.6ms steps on Windows, so two tests entering this in the same
            // tick built the same path and the second failed to create it --
            // invisible on Linux, where the nanoseconds are real.
            let path = std::env::temp_dir().join(format!(
                "synchord-workspace-{}-{}",
                std::process::id(),
                uuid::Uuid::new_v4()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestWorkspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn lists_directories_before_files_with_relative_paths() {
        let workspace = TestWorkspace::new();
        fs::write(workspace.0.join("z.txt"), "hello").unwrap();
        fs::create_dir(workspace.0.join("src")).unwrap();

        let result = list_directory_sync(&workspace.0, None).unwrap();

        assert_eq!(result.entries.len(), 2);
        assert_eq!(result.entries[0].name, "src");
        assert_eq!(result.entries[0].path.as_str(), "src");
        assert_eq!(result.entries[0].kind, WorkspaceEntryKind::Directory);
        assert_eq!(result.entries[1].name, "z.txt");
        assert_eq!(result.entries[1].byte_len, Some(5));
    }

    #[test]
    fn reads_utf8_text_and_reports_truncation() {
        let workspace = TestWorkspace::new();
        fs::write(workspace.0.join("hello.txt"), "héllo").unwrap();

        let full =
            read_file_sync(&workspace.0, RelPath::new("hello.txt").unwrap(), None, None).unwrap();
        assert_eq!(full.content, "héllo");
        assert_eq!(full.offset_bytes, 0);
        assert_eq!(full.start_line, Some(1));
        assert!(!full.truncated);
        assert_eq!(full.next_offset_bytes, None);
    }

    #[test]
    fn reads_a_byte_window_and_a_line_window() {
        let workspace = TestWorkspace::new();
        let content = "alpha\nbeta\ngamma\n";
        fs::write(workspace.0.join("lines.txt"), content).unwrap();
        let path = RelPath::new("lines.txt").unwrap();

        let from_line = read_file_sync(&workspace.0, path.clone(), None, Some(2)).unwrap();
        assert_eq!(from_line.content, "beta\ngamma\n");
        assert_eq!(from_line.start_line, Some(2));
        assert_eq!(from_line.offset_bytes, 6);
        assert!(!from_line.truncated);

        let from_offset = read_file_sync(&workspace.0, path, Some(6), None).unwrap();
        assert_eq!(from_offset.content, "beta\ngamma\n");
        assert_eq!(from_offset.offset_bytes, 6);
        assert_eq!(from_offset.start_line, None);

        let large = "x".repeat(MAX_TEXT_WINDOW_BYTES as usize + 24);
        fs::write(workspace.0.join("large.txt"), &large).unwrap();
        let window =
            read_file_sync(&workspace.0, RelPath::new("large.txt").unwrap(), None, None).unwrap();
        assert!(window.truncated);
        assert_eq!(window.content.len(), MAX_TEXT_WINDOW_BYTES as usize);
        assert_eq!(window.next_offset_bytes, Some(MAX_TEXT_WINDOW_BYTES));
        let rest = read_file_sync(
            &workspace.0,
            RelPath::new("large.txt").unwrap(),
            window.next_offset_bytes,
            None,
        )
        .unwrap();
        assert_eq!(rest.content, "x".repeat(24));
        assert!(!rest.truncated);
    }

    #[test]
    fn rejects_binary_files() {
        let workspace = TestWorkspace::new();
        fs::write(workspace.0.join("data.bin"), [1, 0, 2]).unwrap();

        let error = read_file_sync(&workspace.0, RelPath::new("data.bin").unwrap(), None, None)
            .unwrap_err();
        assert!(error.to_string().contains("binary"));
    }

    #[test]
    fn reads_supported_images_as_bounded_base64() {
        let workspace = TestWorkspace::new();
        let png = b"\x89PNG\r\n\x1a\nimage-data";
        fs::write(workspace.0.join("preview.png"), png).unwrap();

        let result =
            read_image_sync(&workspace.0, RelPath::new("preview.png").unwrap(), 64).unwrap();

        assert_eq!(result.mime_type, "image/png");
        assert_eq!(result.byte_len, png.len() as u64);
        assert_eq!(result.data_base64, "iVBORw0KGgppbWFnZS1kYXRh");
    }

    #[test]
    fn searches_filenames_and_skips_heavy_directories() {
        let workspace = TestWorkspace::new();
        fs::create_dir_all(workspace.0.join("src/nested")).unwrap();
        fs::create_dir_all(workspace.0.join("target")).unwrap();
        fs::write(workspace.0.join("README.md"), "readme").unwrap();
        fs::write(workspace.0.join("src/nested/read_model.rs"), "code").unwrap();
        fs::write(workspace.0.join("target/read-hidden.txt"), "cache").unwrap();

        let result = search_files_sync(&workspace.0, "read", None).unwrap();
        let paths = result.paths.iter().map(RelPath::as_str).collect::<Vec<_>>();
        assert_eq!(paths, vec!["README.md", "src/nested/read_model.rs"]);
        assert!(!result.truncated);
    }

    #[test]
    fn rejects_empty_and_oversized_file_search_queries() {
        let workspace = TestWorkspace::new();
        assert!(search_files_sync(&workspace.0, " ", None).is_err());
        assert!(search_files_sync(&workspace.0, &"x".repeat(129), None).is_err());
    }

    #[test]
    fn search_files_stops_when_the_rpc_deadline_has_passed() {
        let workspace = TestWorkspace::new();
        fs::write(workspace.0.join("needle.rs"), "code").unwrap();
        let error = search_files_sync(
            &workspace.0,
            "needle",
            Some(Instant::now() - std::time::Duration::from_secs(1)),
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("workspace.searchFiles"),
            "{error}"
        );
        assert!(error.to_string().contains("timed out"), "{error}");
    }

    #[test]
    fn observes_current_changed_and_missing_preview_paths() {
        let workspace = TestWorkspace::new();
        fs::write(workspace.0.join("preview.txt"), "one").unwrap();
        let path = RelPath::new("preview.txt").unwrap();

        let first = inspect_paths_sync(&workspace.0, vec![path.clone()]).unwrap();
        assert_eq!(first.paths[0].status, WorkspacePathStatus::File);
        assert_eq!(first.paths[0].byte_len, Some(3));
        let first_revision = first.paths[0].revision.clone().unwrap();

        fs::write(workspace.0.join("preview.txt"), "a longer value").unwrap();
        let changed = inspect_paths_sync(&workspace.0, vec![path.clone()]).unwrap();
        assert_ne!(
            changed.paths[0].revision.as_deref(),
            Some(first_revision.as_str())
        );

        fs::remove_file(workspace.0.join("preview.txt")).unwrap();
        let missing = inspect_paths_sync(&workspace.0, vec![path]).unwrap();
        assert_eq!(missing.paths[0].status, WorkspacePathStatus::Missing);
        assert_eq!(missing.paths[0].revision, None);
    }

    #[test]
    fn observes_directories_and_bounds_preview_observation_paths() {
        let workspace = TestWorkspace::new();
        fs::create_dir(workspace.0.join("src")).unwrap();
        let directory =
            inspect_paths_sync(&workspace.0, vec![RelPath::new("src").unwrap()]).unwrap();
        assert_eq!(directory.paths[0].status, WorkspacePathStatus::Directory);
        assert!(directory.paths[0].revision.is_some());
        assert_eq!(directory.paths[0].byte_len, None);

        let paths = (0..=MAX_INSPECT_PATHS)
            .map(|index| RelPath::new(format!("{index}.txt")).unwrap())
            .collect();
        assert!(inspect_paths_sync(&workspace.0, paths).is_err());
    }

    #[test]
    fn rejects_unsupported_and_oversized_images() {
        let workspace = TestWorkspace::new();
        fs::write(workspace.0.join("fake.png"), b"not an image").unwrap();
        let unsupported =
            read_image_sync(&workspace.0, RelPath::new("fake.png").unwrap(), 64).unwrap_err();
        assert!(unsupported.to_string().contains("unsupported"));

        fs::write(workspace.0.join("large.png"), b"\x89PNG\r\n\x1a\nlarge").unwrap();
        let oversized =
            read_image_sync(&workspace.0, RelPath::new("large.png").unwrap(), 8).unwrap_err();
        assert!(oversized.to_string().contains("preview limit"));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_that_escape_the_workspace() {
        use std::os::unix::fs::symlink;

        let workspace = TestWorkspace::new();
        symlink("/etc/passwd", workspace.0.join("escape")).unwrap();

        let error =
            read_file_sync(&workspace.0, RelPath::new("escape").unwrap(), None, None).unwrap_err();
        assert!(error.to_string().contains("outside the workspace"));

        let observed =
            inspect_paths_sync(&workspace.0, vec![RelPath::new("escape").unwrap()]).unwrap();
        assert_eq!(observed.paths[0].status, WorkspacePathStatus::Unavailable);
    }

    #[cfg(windows)]
    #[test]
    fn rejects_junctions_that_escape_the_workspace() {
        let workspace = TestWorkspace::new();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("outside.txt"), "outside").unwrap();
        crate::test_paths::directory_link(outside.path(), &workspace.0.join("escape"));
        assert!(
            read_file_sync(
                &workspace.0,
                RelPath::new("escape/outside.txt").unwrap(),
                None,
                None
            )
            .is_err()
        );
        assert!(list_directory_sync(&workspace.0, Some(RelPath::new("escape").unwrap())).is_err());
    }
}
