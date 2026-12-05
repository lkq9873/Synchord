//! Owned raw files plus a self-contained Git bundle. No stash, checkout or real index mutation.
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use synchord_protocol::RelPath;
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

pub(crate) type Result<T> = std::result::Result<T, String>;
const MAX_FILES: usize = 16_384;
const MAX_BYTES: u64 = 256 * 1024 * 1024;
const MAX_FILE: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct File {
    pub digest: String,
    pub mode: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Snapshot {
    pub head: String,
    pub branch: Option<String>,
    pub index: String,
    pub files: BTreeMap<String, Option<File>>,
    pub included: Vec<RelPath>,
}
impl Snapshot {
    pub fn revision(&self) -> String {
        hash(&serde_json::to_vec(self).expect("snapshot serializes"))
    }
    pub fn paths(&self) -> Vec<RelPath> {
        self.files
            .keys()
            .map(|p| RelPath::new(p).expect("validated path"))
            .collect()
    }
}
pub(crate) fn hash(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub(crate) fn folder(root: &Path, id: &str) -> Result<PathBuf> {
    Uuid::parse_str(id).map_err(|_| "invalid recovery snapshot ID")?;
    Ok(root.join("workspace-recovery").join(id))
}
pub(crate) fn save_json<T: Serialize>(dir: &Path, name: &str, value: &T) -> Result<()> {
    fs::create_dir_all(dir).map_err(err)?;
    secure_dir(dir)?;
    crate::persistence::write_atomically(dir, name, &serde_json::to_vec(value).map_err(err)?)
        .map_err(err)
}
pub(crate) fn read(root: &Path, id: &str) -> Result<Snapshot> {
    let bytes = fs::read(folder(root, id)?.join("manifest.json")).map_err(err)?;
    if bytes.len() > 8 * 1024 * 1024 {
        return Err("recovery manifest exceeds limit".into());
    }
    let s: Snapshot = serde_json::from_slice(&bytes).map_err(err)?;
    validate(&s)?;
    Ok(s)
}
pub(crate) fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn validate_digest(s: &str) -> Result<()> {
    if s.len() != 64 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("invalid recovery blob digest".into());
    }
    Ok(())
}
pub(crate) fn safe_path(p: &str) -> Result<()> {
    crate::path_guard::relative(p)
}
fn parents_safe(root: &Path, path: &str) -> Result<()> {
    crate::path_guard::parents(root, path)
}
fn observed_file(file: &File) -> (&str, &str) {
    #[cfg(windows)]
    if matches!(file.mode.as_str(), "100644" | "100755") {
        // NTFS has no POSIX execute bit. The saved Git index/tree keeps it;
        // all filesystem checks use the same observable file version.
        return (&file.digest, "100644");
    }
    (&file.digest, &file.mode)
}
fn same_file(found: Option<&File>, expected: Option<&File>) -> bool {
    found.map(observed_file) == expected.map(observed_file)
}
fn validate(snapshot: &Snapshot) -> Result<()> {
    crate::path_guard::distinct(snapshot.files.keys())?;
    for (path, file) in &snapshot.files {
        safe_path(path)?;
        if let Some(file) = file {
            validate_digest(&file.digest)?;
            if !matches!(file.mode.as_str(), "100644" | "100755" | "120000") {
                return Err(format!("unsupported recovery file mode: {}", file.mode));
            }
            #[cfg(windows)]
            if file.mode == "120000" {
                return Err("Windows recovery cannot restore symbolic links; the original workspace and snapshot are kept".into());
            }
        }
    }
    for path in &snapshot.included {
        safe_path(path.as_str())?;
    }
    Ok(())
}
fn file_at(root: &Path, p: &str, save: Option<&Path>) -> Result<Option<File>> {
    parents_safe(root, p)?;
    let path = root.join(p);
    let m = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(err(e)),
    };
    #[cfg(windows)]
    if crate::path_guard::is_redirect(&m) {
        return Err(format!("Windows recovery refuses a reparse point: {p}"));
    }
    if m.is_dir() {
        return Ok(None);
    }
    if m.len() > MAX_FILE {
        return Err(format!("{p} exceeds the 32 MiB file recovery limit"));
    }
    let (bytes, mode) = if m.file_type().is_symlink() {
        let target = fs::read_link(&path).map_err(err)?;
        (
            target
                .to_str()
                .ok_or("non-UTF-8 symlink cannot be recovered")?
                .as_bytes()
                .to_vec(),
            "120000".to_string(),
        )
    } else if m.is_file() {
        #[cfg(unix)]
        let executable = {
            use std::os::unix::fs::PermissionsExt;
            m.permissions().mode() & 0o111 != 0
        };
        #[cfg(not(unix))]
        let executable = false;
        (
            fs::read(path).map_err(err)?,
            if executable { "100755" } else { "100644" }.into(),
        )
    } else {
        return Err(format!("special file cannot be recovered: {p}"));
    };
    let digest = hash(&bytes);
    if let Some(save) = save {
        put_blob(save, &digest, &bytes)?;
    }
    Ok(Some(File { digest, mode }))
}
fn put_blob(folder: &Path, digest: &str, bytes: &[u8]) -> Result<()> {
    let dir = folder.join("files");
    fs::create_dir_all(&dir).map_err(err)?;
    secure_dir(&dir)?;
    let path = dir.join(digest);
    if path.exists() {
        return Ok(());
    }
    crate::atomic_file::write(&path, bytes).map_err(err)
}

/// Flush a file that already exists. `File::open` is read-only, and on
/// Windows `sync_all` then fails with os error 5: `FlushFileBuffers`
/// refuses a read-only handle. Opening for write does not change the
/// bytes. Measured on the 46ac850 service: `session.move` stopped here
/// on `history.bundle`, before `manifest.json` was written, with
/// `拒绝访问。 (os error 5)`.
fn sync_existing(path: &Path) -> Result<()> {
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(err)?
        .sync_all()
        .map_err(err)
}
pub(crate) fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(path).map_err(err)?.sync_all().map_err(err)?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
fn secure_dir(_dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(_dir, fs::Permissions::from_mode(0o700)).map_err(err)?;
    }
    Ok(())
}
pub(crate) async fn git(repo: &str, args: &[&str]) -> Result<Vec<u8>> {
    git_input(repo, args, None).await
}
pub(crate) async fn text(repo: &str, args: &[&str]) -> Result<String> {
    String::from_utf8(git(repo, args).await?)
        .map(|s| s.trim().into())
        .map_err(err)
}
async fn git_input(repo: &str, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>> {
    crate::git::path_limit::preflight(Path::new(repo))?;
    let mut arguments = vec!["--no-optional-locks"];
    arguments.extend_from_slice(args);
    let mut child = crate::git::own::command(Path::new(repo), &arguments).await?;
    child
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "Synchord recovery")
        .env("GIT_AUTHOR_EMAIL", "recovery@synchord.invalid")
        .env("GIT_COMMITTER_NAME", "Synchord recovery")
        .env("GIT_COMMITTER_EMAIL", "recovery@synchord.invalid")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = crate::process_tree::spawn_child(&mut child).map_err(err)?;
    if let Some(input) = input {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input)
            .await
            .map_err(err)?;
    }
    let output = tokio::time::timeout(Duration::from_secs(120), child.wait_with_output())
        .await
        .map_err(|_| "recovery Git command timed out")?
        .map_err(err)?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr)
            .trim()
            .chars()
            .take(4096)
            .collect());
    }
    Ok(output.stdout)
}
async fn paths(repo: &str, args: &[&str]) -> Result<Vec<String>> {
    git(repo, args)
        .await?
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| {
            let s = std::str::from_utf8(p).map_err(err)?.to_string();
            safe_path(&s)?;
            Ok(s)
        })
        .collect()
}
pub(crate) async fn capture(
    repo: &str,
    included: &[RelPath],
    save: Option<&Path>,
) -> Result<Snapshot> {
    capture_inner(repo, included, save, false).await
}
async fn capture_inner(
    repo: &str,
    included: &[RelPath],
    save: Option<&Path>,
    transition: bool,
) -> Result<Snapshot> {
    let canonical = fs::canonicalize(repo).map_err(err)?;
    let top = text(repo, &["rev-parse", "--show-toplevel"]).await?;
    if fs::canonicalize(top).map_err(err)? != canonical {
        return Err("relocation requires the repository/worktree root, not a subdirectory".into());
    }
    for marker in [
        "MERGE_HEAD",
        "REBASE_HEAD",
        "CHERRY_PICK_HEAD",
        "rebase-merge",
        "rebase-apply",
        "index.lock",
    ] {
        let p = text(repo, &["rev-parse", "--git-path", marker]).await?;
        let p = if Path::new(&p).is_absolute() {
            PathBuf::from(p)
        } else {
            Path::new(repo).join(p)
        };
        if p.exists() {
            return Err(format!("Git operation is in progress ({marker})"));
        }
    }
    let debug = String::from_utf8(git(repo, &["ls-files", "--debug"]).await?).map_err(err)?;
    if debug
        .lines()
        .filter_map(|l| l.split("flags: ").nth(1))
        .any(|f| f.trim() != "0")
    {
        return Err("special index flags (intent-to-add, skip-worktree or assume-unchanged) must be resolved before relocation".into());
    }
    let staged = text(repo, &["ls-files", "--stage"]).await?;
    if staged.lines().any(|l| l.starts_with("160000 ")) {
        return Err(
            "submodules/embedded repositories cannot be recovered by this operation".into(),
        );
    }
    let mut all = paths(
        repo,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )
    .await?
    .into_iter()
    .collect::<BTreeSet<_>>();
    // Staged deletions are absent from the index; retain their reviewed path and absence.
    all.extend(paths(repo, &["ls-tree", "-rz", "--name-only", "HEAD"]).await?);
    for p in included {
        all.insert(p.as_str().into());
    }
    if all.len() > MAX_FILES {
        return Err("workspace exceeds the 16384-file recovery bound".into());
    }
    let mut files = BTreeMap::new();
    let mut total = 0;
    for p in all {
        if !transition && fs::symlink_metadata(Path::new(repo).join(&p)).is_ok_and(|m| m.is_dir()) {
            return Err(format!(
                "directory or embedded repository cannot be captured as a file: {p}"
            ));
        }
        let f = file_at(Path::new(repo), &p, save)?;
        if f.is_some() {
            total += fs::symlink_metadata(Path::new(repo).join(&p))
                .map_err(err)?
                .len();
        }
        if total > MAX_BYTES {
            return Err("workspace exceeds the 256 MiB recovery bound".into());
        }
        files.insert(p, f);
    }
    crate::path_guard::distinct(files.keys())?;
    Ok(Snapshot {
        head: text(repo, &["rev-parse", "--verify", "HEAD"]).await?,
        branch: text(repo, &["symbolic-ref", "--quiet", "HEAD"]).await.ok(),
        index: text(repo, &["write-tree"]).await?,
        files,
        included: included.to_vec(),
    })
}
pub(crate) async fn save(
    root: &Path,
    repo: &str,
    included: &[RelPath],
) -> Result<(String, Snapshot)> {
    let id = Uuid::new_v4().to_string();
    let folder = folder(root, &id)?;
    fs::create_dir_all(&folder).map_err(err)?;
    secure_dir(&folder)?;
    fs::create_dir_all(folder.join("files")).map_err(err)?;
    secure_dir(&folder.join("files"))?;
    let s = capture(repo, included, Some(&folder)).await?;
    let commit = String::from_utf8(
        git_input(
            repo,
            &["commit-tree", &s.index, "-p", &s.head],
            Some(b"Synchord recoverable workspace index\n"),
        )
        .await?,
    )
    .map_err(err)?;
    let reference = format!("refs/synchord/recovery/{id}");
    text(repo, &["update-ref", &reference, commit.trim()]).await?;
    let bundle = folder.join("history.bundle");
    text(
        repo,
        &[
            "bundle",
            "create",
            bundle.to_str().ok_or("invalid recovery path")?,
            &reference,
        ],
    )
    .await?;
    sync_existing(&bundle)?;
    sync_dir(&folder.join("files"))?;
    save_json(&folder, "manifest.json", &s)?;
    Ok((id, s))
}
/// A snapshot whose operation finished where it meant to: its private ref
/// leaves the repository (it showed in `git log --all`) and its folder,
/// which held a bundle of the whole history, leaves the service's state. A
/// move or restore that stopped keeps both for its recovery.
pub(crate) async fn discard(root: &Path, id: &str, repo: &str) -> Result<()> {
    let folder = folder(root, id)?;
    text(
        repo,
        &["update-ref", "-d", &format!("refs/synchord/recovery/{id}")],
    )
    .await?;
    if folder.exists() {
        fs::remove_dir_all(&folder).map_err(err)?;
    }
    Ok(())
}
/// The clean source left behind; preserves its HEAD and branch, drops carried local changes.
pub(crate) async fn clean(root: &Path, id: &str, repo: &str, s: &Snapshot) -> Result<Snapshot> {
    let mut result = s.clone();
    result.index = text(repo, &["rev-parse", &format!("{}^{{tree}}", s.head)]).await?;
    result.files.clear();
    result.included.clear();
    let tree = git(repo, &["ls-tree", "-rz", "--full-tree", &s.head]).await?;
    for entry in tree.split(|b| *b == 0).filter(|v| !v.is_empty()) {
        let (info, path) = entry.split_at(
            entry
                .iter()
                .position(|b| *b == b'\t')
                .ok_or("invalid Git tree")?,
        );
        let info = std::str::from_utf8(info)
            .map_err(err)?
            .split_whitespace()
            .collect::<Vec<_>>();
        let path = std::str::from_utf8(&path[1..]).map_err(err)?;
        safe_path(path)?;
        if info[1] != "blob" {
            return Err("submodule cannot be relocated".into());
        }
        let bytes = git(repo, &["cat-file", "blob", info[2]]).await?;
        let digest = hash(&bytes);
        put_blob(&folder(root, id)?, &digest, &bytes)?;
        result.files.insert(
            path.into(),
            Some(File {
                digest,
                mode: info[0].into(),
            }),
        );
    }
    sync_dir(&folder(root, id)?.join("files"))?;
    Ok(result)
}
/// Guard each path against BOTH sides of a write-ahead transition. A crash can leave either.
/// New edits or path collisions stop recovery instead of being overwritten.
pub(crate) async fn apply(
    root: &Path,
    payload_id: &str,
    repo: &str,
    before: &Snapshot,
    after: &Snapshot,
) -> Result<()> {
    folder(root, payload_id)?;
    validate(before)?;
    validate(after)?;
    crate::path_guard::distinct(before.files.keys().chain(after.files.keys()))?;
    // Validate every planned path before removing even a stale temporary file.
    for p in before.files.keys().chain(after.files.keys()) {
        parents_safe(Path::new(repo), p)?;
        #[cfg(windows)]
        if fs::symlink_metadata(Path::new(repo).join(p))
            .is_ok_and(|m| crate::path_guard::is_redirect(&m))
        {
            return Err(format!("Windows recovery refuses a reparse point: {p}"));
        }
    }
    // Names are reserved by this recorded transition; a crash may leave an unfinished temp file.
    for (p, f) in &after.files {
        if let Some(f) = f {
            parents_safe(Path::new(repo), p)?;
            let temp = Path::new(repo)
                .join(p)
                .with_file_name(format!(".synchord-{payload_id}-{}", f.digest));
            if temp.exists() || fs::symlink_metadata(&temp).is_ok() {
                fs::remove_file(temp).map_err(err)?;
            }
        }
    }
    let current = capture_inner(
        repo,
        &before
            .included
            .iter()
            .chain(&after.included)
            .cloned()
            .collect::<Vec<_>>(),
        None,
        true,
    )
    .await?;
    if ![&before.head, &after.head].contains(&&current.head)
        || ![&before.index, &after.index].contains(&&current.index)
        || ![&before.branch, &after.branch].contains(&&current.branch)
    {
        return Err("Git HEAD, branch or index changed outside the recovery transaction".into());
    }
    let keys = before
        .files
        .keys()
        .chain(after.files.keys())
        .cloned()
        .collect::<BTreeSet<_>>();
    for p in current.files.keys() {
        if !keys.contains(p) {
            return Err(format!("new path blocks recovery: {p}"));
        }
    }
    for p in &keys {
        let found = file_at(Path::new(repo), p, None)?;
        if !same_file(found.as_ref(), before.files.get(p).and_then(Option::as_ref))
            && !same_file(found.as_ref(), after.files.get(p).and_then(Option::as_ref))
        {
            return Err(format!(
                "file changed outside the recovery transaction: {p}"
            ));
        }
    }
    // Delete leaves first; never recursively remove directories or ignored files.
    for p in keys
        .iter()
        .rev()
        .filter(|p| after.files.get(*p).is_none_or(Option::is_none))
    {
        let path = Path::new(repo).join(p);
        if fs::symlink_metadata(&path).is_ok_and(|m| !m.is_dir()) {
            fs::remove_file(&path).map_err(err)?;
            sync_dir(path.parent().unwrap())?;
        }
    }
    for (p, f) in &after.files {
        let Some(f) = f else { continue };
        if same_file(file_at(Path::new(repo), p, None)?.as_ref(), Some(f)) {
            continue;
        }
        parents_safe(Path::new(repo), p)?;
        let target = Path::new(repo).join(p);
        if target.is_dir() {
            fs::remove_dir(&target)
                .map_err(|_| format!("nonempty directory blocks recovery: {p}"))?;
        }
        fs::create_dir_all(target.parent().unwrap()).map_err(err)?;
        let bytes =
            fs::read(folder(root, payload_id)?.join("files").join(&f.digest)).map_err(err)?;
        if hash(&bytes) != f.digest {
            return Err("recovery file checksum mismatch".into());
        }
        let temp = target.with_file_name(format!(".synchord-{payload_id}-{}", f.digest));
        if f.mode == "120000" {
            #[cfg(unix)]
            std::os::unix::fs::symlink(std::str::from_utf8(&bytes).map_err(err)?, &temp)
                .map_err(err)?;
            #[cfg(not(unix))]
            return Err("symlink restore requires host support".into());
        } else {
            fs::write(&temp, &bytes).map_err(err)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(
                    &temp,
                    fs::Permissions::from_mode(if f.mode == "100755" { 0o755 } else { 0o644 }),
                )
                .map_err(err)?;
            }
            sync_existing(&temp)?;
        }
        fs::rename(&temp, &target).map_err(err)?;
        sync_dir(target.parent().unwrap())?;
    }
    if current.head != after.head || current.branch != after.branch {
        if after.branch.is_some() {
            return Err("recovery cannot overwrite an existing branch binding".into());
        }
        text(
            repo,
            &[
                "update-ref",
                "--no-deref",
                "HEAD",
                &after.head,
                &current.head,
            ],
        )
        .await?;
    }
    text(repo, &["read-tree", &after.index]).await?;
    let current = capture(repo, &after.included, None).await?;
    // Deleted index paths may disappear from ls-files; compare effective files, not absent entries.
    if current.head != after.head
        || current.index != after.index
        || effective(&current) != effective(after)
    {
        return Err(
            "workspace changed while recovery was applying; saved snapshots retained".into(),
        );
    }
    Ok(())
}
fn effective(s: &Snapshot) -> BTreeMap<&String, (&str, &str)> {
    s.files
        .iter()
        .filter_map(|(p, f)| f.as_ref().map(|f| (p, observed_file(f))))
        .collect()
}
pub(crate) async fn import_bundle(root: &Path, id: &str, repo: &str) -> Result<()> {
    let path = folder(root, id)?.join("history.bundle");
    let reference = format!("refs/synchord/recovery/{id}");
    text(
        repo,
        &[
            "fetch",
            "--no-tags",
            path.to_str().ok_or("invalid recovery path")?,
            &format!("{reference}:{reference}"),
        ],
    )
    .await?;
    Ok(())
}
