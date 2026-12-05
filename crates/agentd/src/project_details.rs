//! Supplementary named project folders; the strict schema-1 index stays unchanged.
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
};
use synchord_protocol::{AgentPath, DurableProject, ProjectWorktreeSetup, WorkspaceRootId};
const DIRECTORY: &str = "project-details";
const MAX_BYTES: u64 = 160 * 1024;
const MAX_SETUP_COMMAND_BYTES: usize = 16_000;
const MAX_SETUP_TIMEOUT_SECONDS: u32 = 1800;
/// The project records this service wrote itself, or read when its store
/// opened, by state directory and project: what one was when it could not
/// be read is kept as its error. A worktree setup command runs with `sh -c`,
/// and the folders go to every new conversation of the project, so only
/// these count: a file that appears or changes under `project-details/`
/// while the service runs (another program, or an Agent that can write
/// there) is not what the person set.
type Projects = std::collections::HashMap<WorkspaceRootId, Result<Record, String>>;
static TRUSTED: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, Projects>>,
> = std::sync::LazyLock::new(Default::default);

fn trusted() -> std::sync::MutexGuard<'static, std::collections::HashMap<PathBuf, Projects>> {
    TRUSTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn trust(root: &Path, record: Record) {
    trusted()
        .entry(root.to_path_buf())
        .or_default()
        .insert(record.workspace_root.clone(), Ok(record));
}

/// This service's copy of a project's record, as `load` would give it.
fn known(root: &Path, id: &WorkspaceRootId, primary: &AgentPath) -> Result<Option<Record>, String> {
    match trusted().get(root).and_then(|projects| projects.get(id)) {
        None => Ok(None),
        Some(Err(error)) => Err(error.clone()),
        Some(Ok(record)) if &record.workspace_path != primary => {
            Err("Project metadata does not match its primary folder".into())
        }
        Some(Ok(record)) => Ok(Some(record.clone())),
    }
}

/// What the store's listed projects say when it opens: from here on, this
/// service's own copy is the one it shows and acts on.
pub(crate) fn trust_on_open<'a>(
    root: &Path,
    projects: impl IntoIterator<Item = (&'a WorkspaceRootId, &'a AgentPath)>,
) {
    let records = projects
        .into_iter()
        .filter_map(|(id, primary)| match load(root, id, primary) {
            Ok(None) => None,
            loaded => Some((id.clone(), loaded.map(Option::unwrap))),
        })
        .collect();
    trusted().insert(root.to_path_buf(), records);
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    schema_version: u32,
    workspace_root: WorkspaceRootId,
    workspace_path: AgentPath,
    name: String,
    folders: Vec<AgentPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    worktree_setup: Option<ProjectWorktreeSetup>,
}
fn path(root: &Path, id: &WorkspaceRootId) -> PathBuf {
    let key = ring::digest::digest(&ring::digest::SHA256, id.as_str().as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    root.join(DIRECTORY).join(format!("project-{key}.json"))
}
fn directory(root: &Path, create: bool) -> io::Result<PathBuf> {
    let dir = root.join(DIRECTORY);
    match std::fs::symlink_metadata(&dir) {
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if create {
                std::fs::create_dir(&dir)?;
            }
        }
        _ => return Err(io::Error::other("Project metadata directory is invalid")),
    }
    Ok(dir)
}
pub(crate) fn normalize_worktree_setup(
    setup: Option<ProjectWorktreeSetup>,
) -> Result<Option<ProjectWorktreeSetup>, String> {
    let Some(setup) = setup else {
        return Ok(None);
    };
    let command = setup
        .command
        .map(|cmd| cmd.trim().to_owned())
        .filter(|cmd| !cmd.is_empty());
    if setup.enabled && command.is_none() {
        return Err("An enabled project worktree setup requires a non-empty command".into());
    }
    if let Some(cmd) = &command
        && (cmd.len() > MAX_SETUP_COMMAND_BYTES || cmd.contains('\0'))
    {
        return Err(format!(
            "A project worktree setup command must be at most {MAX_SETUP_COMMAND_BYTES} bytes without NUL characters"
        ));
    }
    if let Some(timeout) = setup.timeout_seconds
        && !(1..=MAX_SETUP_TIMEOUT_SECONDS).contains(&timeout)
    {
        return Err(format!(
            "A project worktree setup timeout must be between 1 and {MAX_SETUP_TIMEOUT_SECONDS} seconds"
        ));
    }
    if !setup.enabled && command.is_none() && setup.timeout_seconds.is_none() {
        return Ok(None);
    }
    Ok(Some(ProjectWorktreeSetup {
        enabled: setup.enabled,
        command,
        timeout_seconds: setup.timeout_seconds,
    }))
}
fn validate_record(r: &Record) -> Result<(), String> {
    if r.schema_version != 1
        || r.folders.first() != Some(&r.workspace_path)
        || r.folders.len() > 33
        || r.name.len() > 256
        || r.name.trim().is_empty()
        || r.name.chars().any(char::is_control)
        || r.folders.iter().any(|folder| {
            folder.as_str().len() > 4096 || folder.as_str().chars().any(char::is_control)
        })
        || r.folders
            .iter()
            .map(AgentPath::as_str)
            .collect::<std::collections::HashSet<_>>()
            .len()
            != r.folders.len()
    {
        return Err("Project metadata does not match its primary folder".into());
    }
    normalize_worktree_setup(r.worktree_setup.clone())?;
    Ok(())
}
fn load(root: &Path, id: &WorkspaceRootId, primary: &AgentPath) -> Result<Option<Record>, String> {
    directory(root, false).map_err(|e| e.to_string())?;
    let file = path(root, id);
    let m = match std::fs::symlink_metadata(&file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Ok(m) => m,
        Err(e) => return Err(e.to_string()),
    };
    if !m.is_file() || m.file_type().is_symlink() || m.len() > MAX_BYTES {
        return Err("Project metadata is invalid".into());
    }
    let mut r: Record = serde_json::from_slice(&std::fs::read(file).map_err(|e| e.to_string())?)
        .map_err(|_| "Project metadata is unreadable")?;
    #[cfg(windows)]
    {
        let mut seen = std::collections::HashSet::new();
        r.folders
            .retain(|folder| seen.insert(folder.as_str().to_owned()));
    }
    if &r.workspace_root != id || &r.workspace_path != primary {
        return Err("Project metadata does not match its primary folder".into());
    }
    validate_record(&r)?;
    r.worktree_setup = normalize_worktree_setup(r.worktree_setup)?;
    Ok(Some(r))
}

#[cfg(windows)]
pub(crate) fn windows_alias_metadata(
    root: &Path,
    id: &WorkspaceRootId,
    primary: &AgentPath,
) -> Result<Option<String>, String> {
    load(root, id, primary)?
        .map(|r| {
            serde_json::to_string(&serde_json::json!({
                "name":r.name, "folders":r.folders, "worktreeSetup":r.worktree_setup
            }))
            .map_err(|e| e.to_string())
        })
        .transpose()
}
/// The project's worktree setup command for a worktree of `workspace` in
/// `repository_path`: only from the records this service wrote or read when
/// it opened (`TRUSTED`), never from whatever else is in `project-details/`.
pub(crate) fn worktree_setup_for_workspace(
    root: &Path,
    workspace_path: &str,
    repository_path: &str,
) -> Result<Option<ProjectWorktreeSetup>, String> {
    let records = trusted()
        .get(root)
        .map(|projects| {
            projects
                .values()
                .filter_map(|record| record.as_ref().ok().cloned())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut best: Option<(u8, Option<ProjectWorktreeSetup>)> = None;
    let mut ambiguous = false;
    for r in records {
        let rank = if crate::path_guard::same_location(r.workspace_path.as_str(), workspace_path) {
            Some(3)
        } else if crate::path_guard::same_location(r.workspace_path.as_str(), repository_path) {
            Some(2)
        } else if r.folders.iter().any(|f| {
            crate::path_guard::same_location(f.as_str(), workspace_path)
                || crate::path_guard::same_location(f.as_str(), repository_path)
        }) {
            Some(1)
        } else {
            None
        };
        let Some(rank) = rank else {
            continue;
        };
        let normalized = r.worktree_setup;
        if best
            .as_ref()
            .is_some_and(|(best_rank, cfg)| rank == *best_rank && &normalized != cfg)
        {
            ambiguous = true;
        }
        if best.as_ref().is_none_or(|(best_rank, _)| rank > *best_rank) {
            best = Some((rank, normalized));
            ambiguous = false;
        }
    }
    if ambiguous {
        return Err("multiple project worktree setup configurations match this directory".into());
    }
    Ok(best.and_then(|(_, setup)| setup))
}
fn default_name(primary: &AgentPath) -> String {
    Path::new(primary.as_str())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(primary.as_str())
        .chars()
        .take(64)
        .collect()
}
pub(crate) fn describe(
    root: &Path,
    id: &WorkspaceRootId,
    primary: &AgentPath,
    last: u64,
) -> DurableProject {
    // What is shown is what this service acts on.
    let details = known(root, id, primary);
    let (name, folders, worktree_setup) = match details {
        Ok(Some(r)) => (Some(r.name), Some(r.folders), r.worktree_setup),
        Ok(None) => (
            Some(default_name(primary)),
            Some(vec![primary.clone()]),
            None,
        ),
        Err(_) => (None, None, None),
    };
    DurableProject {
        workspace_root: id.clone(),
        environment: None,
        workspace_path: primary.clone(),
        last_opened_at_unix_ms: last,
        name,
        folders,
        worktree_setup,
    }
}
/// Whether the person gave a project something of their own: a name, more
/// folders, a setup command. One whose record cannot be read counts as theirs.
pub(crate) fn has_own(root: &Path, id: &WorkspaceRootId, primary: &AgentPath) -> bool {
    !matches!(known(root, id, primary), Ok(None))
}
pub(crate) fn extra_folders(
    root: &Path,
    id: &WorkspaceRootId,
    primary: &AgentPath,
) -> Result<Vec<String>, String> {
    Ok(known(root, id, primary)?
        .map(|r| {
            r.folders
                .into_iter()
                .skip(1)
                .map(|p| p.as_str().to_owned())
                .collect()
        })
        .unwrap_or_default())
}
fn validate_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
        return Err("A project needs a nonempty name of at most 256 bytes".into());
    }
    Ok(())
}
fn validate_folders(
    primary: &AgentPath,
    folders: &[AgentPath],
    check_available: bool,
) -> Result<(), String> {
    if folders.is_empty() || folders.len() > 33 || folders.first() != Some(primary) {
        return Err("Keep the first project folder as its working folder; a project has at most 32 extra folders".into());
    }
    let mut unique = std::collections::HashSet::new();
    for folder in folders {
        if folder.as_str().len() > 4096
            || folder.as_str().chars().any(char::is_control)
            || !Path::new(folder.as_str()).is_absolute()
            || (check_available && !Path::new(folder.as_str()).is_dir())
        {
            return Err("Project folders must be available absolute Agent directories".into());
        }
        let canonical = if check_available {
            std::fs::canonicalize(folder.as_str()).map_err(|_| "A project folder is unavailable")?
        } else {
            PathBuf::from(folder.as_str())
        };
        if !unique.insert(canonical) {
            return Err("A project cannot contain the same folder twice".into());
        }
    }
    crate::session_directories::validate(
        &folders
            .iter()
            .skip(1)
            .map(|p| p.as_str().to_owned())
            .collect::<Vec<_>>(),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}
pub(crate) fn validate_selection(
    primary: &AgentPath,
    name: Option<&str>,
    folders: Option<&[AgentPath]>,
    worktree_setup: Option<&ProjectWorktreeSetup>,
) -> Result<(), String> {
    crate::git::path_limit::preflight(Path::new(primary.as_str()))?;
    for folder in folders.unwrap_or_default() {
        crate::git::path_limit::preflight(Path::new(folder.as_str()))?;
    }
    if let Some(name) = name {
        validate_name(name)?;
    }
    if let Some(folders) = folders {
        validate_folders(primary, folders, true)?;
    }
    if let Some(setup) = worktree_setup {
        normalize_worktree_setup(Some(setup.clone()))?;
    }
    Ok(())
}

pub(crate) fn update(
    root: &Path,
    id: &WorkspaceRootId,
    primary: &AgentPath,
    name: Option<String>,
    folders: Option<Vec<AgentPath>>,
    worktree_setup: Option<ProjectWorktreeSetup>,
) -> Result<(), String> {
    let check_available = folders.is_some();
    let existing = known(root, id, primary)?;
    let name = name
        .or_else(|| existing.as_ref().map(|r| r.name.clone()))
        .unwrap_or_else(|| default_name(primary));
    validate_name(&name)?;
    // Kept as this service last knew it: an edit of the name or folders
    // does not adopt what something else wrote there.
    let worktree_setup = match worktree_setup {
        Some(setup) => normalize_worktree_setup(Some(setup))?,
        None => existing.as_ref().and_then(|r| r.worktree_setup.clone()),
    };
    let folders = folders
        .or_else(|| existing.map(|r| r.folders))
        .unwrap_or_else(|| vec![primary.clone()]);
    validate_folders(primary, &folders, check_available)?;
    let dir = directory(root, true).map_err(|e| e.to_string())?;
    let p = path(root, id);
    let filename = p.file_name().unwrap().to_string_lossy();
    let record = Record {
        schema_version: 1,
        workspace_root: id.clone(),
        workspace_path: primary.clone(),
        name,
        folders,
        worktree_setup,
    };
    let bytes = serde_json::to_vec(&record).map_err(|e| e.to_string())?;
    crate::persistence::write_atomically(&dir, &filename, &bytes).map_err(|e| e.to_string())?;
    trust(root, record);
    Ok(())
}
pub(crate) fn prune_except(root: &Path, retained: &[WorkspaceRootId]) -> io::Result<()> {
    if let Some(projects) = trusted().get_mut(root) {
        projects.retain(|id, _| retained.contains(id));
    }
    let dir = directory(root, false)?;
    if !dir.exists() {
        return Ok(());
    }
    let kept: std::collections::HashSet<_> = retained.iter().map(|id| path(root, id)).collect();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("project-")
            && name.ends_with(".json")
            && entry.file_type()?.is_file()
            && !kept.contains(&entry.path())
        {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Updates are independent of the strict state index and retain project identity.
pub(crate) async fn handle_update(
    client: &synchord_protocol::RpcClient,
    state: &std::sync::Arc<crate::ServerState>,
    request: synchord_protocol::RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    let answer =
        match serde_json::from_value::<synchord_protocol::UpdateProjectParams>(request.params) {
            Ok(params) => {
                if !crate::service_identity::project_request(
                    client,
                    state,
                    request.id.clone(),
                    params.environment.as_ref(),
                )
                .await?
                {
                    return Ok(true);
                }
                state
                    .durable_store
                    .lock()
                    .await
                    .update_project(
                        &params.workspace_root,
                        params.name,
                        params.folders,
                        params.worktree_setup,
                    )
                    .map_err(|error| error.to_string())
            }
            Err(error) => Err(format!("invalid params: {error}")),
        };
    match answer {
        Ok(project) => {
            client
                .respond_success(
                    request.id,
                    serde_json::to_value(synchord_protocol::AddProjectResponse { project })?,
                )
                .await?
        }
        Err(error) => client.respond_error(request.id, -32602, error).await?,
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_projection_is_read_only_and_metadata_is_bound_to_its_primary() {
        let root = tempfile::tempdir().unwrap();
        let primary = AgentPath::new(root.path().to_string_lossy().to_string()).unwrap();
        let id = WorkspaceRootId::new();
        assert_eq!(
            describe(root.path(), &id, &primary, 1).folders,
            Some(vec![primary.clone()])
        );
        assert!(!root.path().join(DIRECTORY).exists());
        update(root.path(), &id, &primary, Some("Saved".into()), None, None).unwrap();
        assert_eq!(
            describe(root.path(), &id, &primary, 1).name.as_deref(),
            Some("Saved")
        );
        let other =
            AgentPath::new(root.path().join("other").to_string_lossy().to_string()).unwrap();
        assert!(extra_folders(root.path(), &id, &other).is_err());
        // Rewritten while the service runs: not what the person saved.
        std::fs::write(path(root.path(), &id), b"broken").unwrap();
        assert_eq!(
            describe(root.path(), &id, &primary, 1).name.as_deref(),
            Some("Saved")
        );
        // Read when a store opens, it is what that store has.
        trust_on_open(root.path(), [(&id, &primary)]);
        assert!(extra_folders(root.path(), &id, &primary).is_err());
        assert_eq!(describe(root.path(), &id, &primary, 1).folders, None);
    }
    #[test]
    fn project_edits_do_not_expand_frozen_conversations_and_forks_keep_their_roots() {
        let root = tempfile::tempdir().unwrap();
        let primary = AgentPath::new(root.path().to_string_lossy().to_string()).unwrap();
        let a = root.path().join("a");
        let b = root.path().join("b");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        let ap = AgentPath::new(a.to_string_lossy().to_string()).unwrap();
        let bp = AgentPath::new(b.to_string_lossy().to_string()).unwrap();
        let id = WorkspaceRootId::new();
        let session = synchord_protocol::SessionId::new();
        let fork = synchord_protocol::SessionId::new();
        update(
            root.path(),
            &id,
            &primary,
            None,
            Some(vec![primary.clone(), ap.clone()]),
            None,
        )
        .unwrap();
        crate::session_directories::write(
            root.path(),
            &session,
            &extra_folders(root.path(), &id, &primary).unwrap(),
        )
        .unwrap();
        update(
            root.path(),
            &id,
            &primary,
            None,
            Some(vec![primary.clone(), bp.clone()]),
            None,
        )
        .unwrap();
        crate::session_directories::copy(root.path(), &session, &fork).unwrap();
        assert_eq!(
            crate::session_directories::read(root.path(), &fork),
            vec![ap.as_str()]
        );
        assert_eq!(
            extra_folders(root.path(), &id, &primary).unwrap(),
            vec![bp.as_str()]
        );
        crate::session_directories::prune_except(root.path(), std::slice::from_ref(&fork)).unwrap();
        assert!(crate::session_directories::read(root.path(), &session).is_empty());
        assert_eq!(
            crate::session_directories::read(root.path(), &fork),
            vec![ap.as_str()]
        );
    }
    #[test]
    fn worktree_setup_validates_opt_in_command_and_persists_per_project() {
        let root = tempfile::tempdir().unwrap();
        let primary = AgentPath::new(root.path().to_string_lossy().to_string()).unwrap();
        let id = WorkspaceRootId::new();
        assert!(
            update(
                root.path(),
                &id,
                &primary,
                None,
                None,
                Some(ProjectWorktreeSetup {
                    enabled: true,
                    command: Some("   ".into()),
                    timeout_seconds: None,
                }),
            )
            .is_err()
        );
        assert!(
            update(
                root.path(),
                &id,
                &primary,
                None,
                None,
                Some(ProjectWorktreeSetup {
                    enabled: false,
                    command: Some("echo hi".into()),
                    timeout_seconds: Some(0),
                }),
            )
            .is_err()
        );
        update(
            root.path(),
            &id,
            &primary,
            None,
            None,
            Some(ProjectWorktreeSetup {
                enabled: true,
                command: Some("  ./scripts/setup.sh  ".into()),
                timeout_seconds: Some(60),
            }),
        )
        .unwrap();
        let expected = ProjectWorktreeSetup {
            enabled: true,
            command: Some("./scripts/setup.sh".into()),
            timeout_seconds: Some(60),
        };
        assert_eq!(
            describe(root.path(), &id, &primary, 1).worktree_setup,
            Some(expected.clone())
        );
        assert_eq!(
            worktree_setup_for_workspace(root.path(), primary.as_str(), primary.as_str()).unwrap(),
            Some(expected)
        );
    }

    #[test]
    fn setup_refuses_equal_matches_but_an_exact_workspace_outranks_repository_ties() {
        let root = tempfile::tempdir().unwrap();
        let repository = AgentPath::new(root.path().to_string_lossy().to_string()).unwrap();
        let selected =
            AgentPath::new(root.path().join("selected").to_string_lossy().to_string()).unwrap();
        let setup = |command: &str| ProjectWorktreeSetup {
            enabled: true,
            command: Some(command.into()),
            timeout_seconds: Some(60),
        };
        for command in ["echo one", "echo two"] {
            update(
                root.path(),
                &WorkspaceRootId::new(),
                &repository,
                None,
                None,
                Some(setup(command)),
            )
            .unwrap();
        }
        assert!(
            worktree_setup_for_workspace(root.path(), repository.as_str(), repository.as_str())
                .unwrap_err()
                .contains("multiple project")
        );
        update(
            root.path(),
            &WorkspaceRootId::new(),
            &selected,
            None,
            None,
            Some(setup("echo selected")),
        )
        .unwrap();
        assert_eq!(
            worktree_setup_for_workspace(root.path(), selected.as_str(), repository.as_str())
                .unwrap(),
            Some(setup("echo selected"))
        );
    }
}
