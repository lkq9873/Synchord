//! Folders one conversation's Agent may reach besides its workspace, for that
//! conversation only, set through `/add-dir`.
//!
//! Claude Code takes them as flag settings -- `apply_flag_settings` with
//! `permissions.additionalDirectories` -- in its working directories at once.
//! Each such call replaces the folders the last one gave, and the other flag
//! settings Synchord sends (effort, fast mode) leave them alone (2.1.284); a folder given with `--add-dir` could not be taken
//! back while the process runs. A process lasts less than its conversation, so the folders are kept here and given to every process the
//! conversation starts. The record stays outside state.json, as the other
//! per-conversation records do: older schema-v1 services deny unknown index
//! fields.
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use synchord_protocol::{
    AgentKind, AgentPath, ChangeSessionDirectoryParams, RpcClient, RpcRequest, SessionDirectories,
    SessionDirectoriesParams, SessionId,
};

use crate::{ServerState, session::SessionHandle};

pub(crate) const DIRECTORY: &str = "session-directories";
const SCHEMA_VERSION: u32 = 1;
const MAX_RECORD_BYTES: u64 = 64 * 1024;
/// Far more than anyone gives one conversation.
const MAX_DIRECTORIES: usize = 32;
const TOO_MANY: &str = "A conversation reaches at most 32 extra folders.";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    schema_version: u32,
    session_id: SessionId,
    directories: Vec<String>,
}

fn path(root: &Path, session: &SessionId) -> PathBuf {
    root.join(DIRECTORY).join(format!(
        "{}.json",
        crate::event_journal::encoded_session_id(session)
    ))
}

/// The records this service wrote, or found when its store opened, by state
/// directory and conversation. Each folder is given to the conversation's
/// Agent, so a record that appears or changes while the service runs
/// (another program, or an Agent that can write the state directory) is not
/// one the person added, and reaches nothing.
type Known = std::collections::HashMap<SessionId, Vec<String>>;
static KNOWN: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<PathBuf, Known>>> =
    std::sync::LazyLock::new(Default::default);

/// This service's records for `root`, read from disk the first time.
fn known<T>(root: &Path, use_records: impl FnOnce(&mut Known) -> T) -> T {
    let mut known = KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    use_records(
        known
            .entry(root.to_path_buf())
            .or_insert_with(|| read_all(root)),
    )
}

/// What `root` holds now: its readable records, each in its own file.
fn read_all(root: &Path) -> Known {
    let Ok(entries) = fs::read_dir(root.join(DIRECTORY)) else {
        return Known::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let record = read_file(&entry.path())?;
            (path(root, &record.session_id) == entry.path())
                .then_some((record.session_id, record.directories))
        })
        .collect()
}

fn read_file(file: &Path) -> Option<Record> {
    let mut bytes = Vec::new();
    let file = fs::File::open(file).ok()?;
    if file
        .take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAX_RECORD_BYTES
    {
        return None;
    }
    serde_json::from_slice::<Record>(&bytes)
        .ok()
        .filter(|record| record.schema_version == SCHEMA_VERSION)
}

/// Read afresh when a store opens `root`; kept as read, and as this service
/// writes them, while it runs.
pub(crate) fn remember_on_open(root: &Path) {
    let records = read_all(root);
    KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(root.to_path_buf(), records);
}

/// The folders kept for `session`; none when there is no readable record.
pub(crate) fn read(root: &Path, session: &SessionId) -> Vec<String> {
    read_record(root, session).unwrap_or_default()
}

/// An explicit empty list still replaces the roots saved in a native Codex thread.
pub(crate) fn read_record(root: &Path, session: &SessionId) -> Option<Vec<String>> {
    known(root, |records| records.get(session).cloned())
}

/// Project folders use the same bounded per-conversation record.
pub(crate) fn validate(directories: &[String]) -> io::Result<()> {
    if directories.len() > MAX_DIRECTORIES
        || directories.iter().any(|p| p.chars().any(char::is_control))
    {
        return Err(io::Error::other("Invalid extra conversation folders"));
    }
    // Include the fixed record envelope and session id in the size allowance.
    if serde_json::to_vec(directories)?.len() as u64 + 1024 > MAX_RECORD_BYTES {
        return Err(io::Error::other(
            "Extra conversation folders exceed the record limit",
        ));
    }
    Ok(())
}

/// `directories` kept for `session`, replacing what was; the record goes when
/// there are none.
pub(crate) fn write(root: &Path, session: &SessionId, directories: &[String]) -> io::Result<()> {
    write_record(
        root,
        session,
        (!directories.is_empty()).then_some(directories),
    )
}

fn write_record(
    root: &Path,
    session: &SessionId,
    directories: Option<&[String]>,
) -> io::Result<()> {
    let target = path(root, session);
    let Some(directories) = directories else {
        return match fs::remove_file(&target) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => {
                known(root, |records| records.remove(session));
                Ok(())
            }
        };
    };
    validate(directories)?;
    let folder = target.parent().expect("session directories folder");
    fs::create_dir_all(folder)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
    }
    let bytes = serde_json::to_vec(&Record {
        schema_version: SCHEMA_VERSION,
        session_id: session.clone(),
        directories: directories.to_vec(),
    })?;
    crate::atomic_file::write(&target, &bytes)?;
    known(root, |records| {
        records.insert(session.clone(), directories.to_vec())
    });
    Ok(())
}

/// A fork reaches what its source reached.
pub(crate) fn copy(root: &Path, from: &SessionId, to: &SessionId) -> io::Result<()> {
    if let Some(directories) = read_record(root, from) {
        write_record(root, to, Some(&directories))?;
    }
    Ok(())
}

pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> io::Result<()> {
    known(root, |records| {
        records.retain(|id, _| retained.contains(id))
    });
    let directory = root.join(DIRECTORY);
    if !directory.exists() {
        return Ok(());
    }
    let keep = retained
        .iter()
        .map(|id| path(root, id))
        .collect::<std::collections::HashSet<_>>();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && !keep.contains(&entry.path()) {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    let answer = match request.method.as_str() {
        "session.directories.read" => {
            match serde_json::from_value::<SessionDirectoriesParams>(request.params) {
                Ok(params) => current(state, &params.session_id).await,
                Err(error) => Err((-32602, format!("invalid params: {error}"))),
            }
        }
        _ => match serde_json::from_value::<ChangeSessionDirectoryParams>(request.params) {
            Ok(params) => change(state, params).await,
            Err(error) => Err((-32602, format!("invalid params: {error}"))),
        },
    };
    match answer {
        Ok(directories) => {
            client
                .respond_success(request.id, serde_json::to_value(directories)?)
                .await?
        }
        Err((code, message)) => client.respond_error(request.id, code, message).await?,
    }
    Ok(true)
}

/// The service path of a conversation that can keep extra folders.
///
/// Claude Code, Codex and Antigravity apply the list to the running process
/// (Antigravity through each turn's workspace URIs; its side conversations
/// take their parent's). Muse Code names the set on its next turn
/// (`turn/start.workspaceRoots`, 1.4.24). Grok Build takes none (1.0.89:
/// `additionalDirectories` fails the open, and `--add-dir` does not reach
/// the session), and a list it is never given is not offered.
async fn workspace(
    state: &ServerState,
    session: &SessionId,
) -> Result<(AgentKind, PathBuf), (i32, String)> {
    let store = state.durable_store.lock().await;
    let stored = store
        .session(session)
        .cloned()
        .ok_or((-32001, "session not found".to_owned()))?;
    drop(store);
    match stored.agent {
        AgentKind::Claude | AgentKind::Codex | AgentKind::Muse => Ok((
            stored.agent,
            PathBuf::from(crate::team::launch_workspace(state, &stored).as_str()),
        )),
        AgentKind::Antigravity => {
            if stored.attached_to.is_some() {
                return Err((
                    -32602,
                    "Antigravity side conversations inherit folders from their parent conversation."
                        .to_owned(),
                ));
            }
            Ok((
                stored.agent,
                PathBuf::from(crate::team::launch_workspace(state, &stored).as_str()),
            ))
        }
        AgentKind::Grok => Err((
            -32602,
            "This Agent's conversations take no extra folders here.".to_owned(),
        )),
    }
}

fn live(handle: Option<&SessionHandle>) -> Option<&SessionHandle> {
    match handle {
        Some(
            SessionHandle::Claude(_)
            | SessionHandle::Codex(_)
            | SessionHandle::MuseMsp(_)
            | SessionHandle::AntigravityServer(_),
        ) => handle,
        _ => None,
    }
}

async fn current(
    state: &ServerState,
    session: &SessionId,
) -> Result<SessionDirectories, (i32, String)> {
    let _lifecycle = state.session_lifecycle.lock().await;
    workspace(state, session).await?;
    let root = state.durable_store.lock().await.root().to_path_buf();
    let running = live(state.sessions.lock().await.get(session)).is_some();
    Ok(view(session, read(&root, session), running))
}

/// Resolve the person's absolute or workspace-relative path. The folder must
/// exist and be outside the workspace. Resolve `..` lexically and keep links.
pub(crate) fn extra_directory(workspace: &Path, written: &str) -> Result<PathBuf, String> {
    let written = written.trim();
    if written.is_empty() || written.len() > 4096 || written.chars().any(char::is_control) {
        return Err("Write the folder's full path.".into());
    }
    let joined = workspace.join(written);
    let mut resolved = PathBuf::new();
    for part in joined.components() {
        match part {
            std::path::Component::ParentDir => {
                resolved.pop();
            }
            std::path::Component::CurDir => {}
            other => resolved.push(other),
        }
    }
    if !resolved.is_absolute() {
        return Err("Write the folder's full path.".into());
    }
    if !resolved.is_dir() {
        return Err("There is no folder at that path.".into());
    }
    if resolved.starts_with(workspace) {
        return Err("That folder is in the workspace, which the Agent reaches already.".into());
    }
    Ok(resolved)
}

fn view(session: &SessionId, directories: Vec<String>, running: bool) -> SessionDirectories {
    SessionDirectories {
        session_id: session.clone(),
        directories: directories
            .into_iter()
            .filter_map(|directory| AgentPath::new(directory).ok())
            .collect(),
        running,
    }
}

async fn change(
    state: &ServerState,
    params: ChangeSessionDirectoryParams,
) -> Result<SessionDirectories, (i32, String)> {
    // Serialize changes with turn starts, close, and launch admission. An
    // already-started launch may have read the old record.
    let _lifecycle = state.session_lifecycle.lock().await;
    let (agent, workspace) = workspace(state, &params.session_id).await?;
    if state
        .launching
        .lock()
        .await
        .contains_key(&params.session_id)
    {
        return Err((
            -32002,
            "This conversation is opening. Try again when it has opened.".into(),
        ));
    }
    let root = state.durable_store.lock().await.root().to_path_buf();
    let previous = read_record(&root, &params.session_id);
    let before = previous.as_deref().unwrap_or_default();
    let mut after = before.to_vec();
    if params.remove {
        after.retain(|directory| directory != &params.directory);
    } else {
        let directory = extra_directory(&workspace, &params.directory)
            .map_err(|reason| (-32602, reason))?
            .to_string_lossy()
            .into_owned();
        if !after.contains(&directory) {
            if after.len() >= MAX_DIRECTORIES {
                return Err((-32602, TOO_MANY.to_owned()));
            }
            after.push(directory);
        }
    }
    let live = live(state.sessions.lock().await.get(&params.session_id)).cloned();
    if after != before {
        let record = (agent == AgentKind::Codex || !after.is_empty()).then_some(after.as_slice());
        write_record(&root, &params.session_id, record).map_err(|error| {
            (
                -32603,
                format!("The conversation's folders could not be saved: {error}"),
            )
        })?;
        let applied = match &live {
            Some(SessionHandle::Claude(session)) => session.set_session_directories(&after).await,
            Some(SessionHandle::Codex(session)) => session.set_session_directories(&after).await,
            Some(SessionHandle::MuseMsp(session)) => session.set_session_directories(&after).await,
            Some(SessionHandle::AntigravityServer(session)) => {
                session.set_session_directories(&after).await
            }
            _ => Ok(()),
        };
        if let Err(reason) = applied {
            write_record(&root, &params.session_id, previous.as_deref()).map_err(|error| {
                (
                    -32603,
                    format!("{reason} The previous folders could not be restored: {error}"),
                )
            })?;
            return Err((-32000, reason));
        }
    }
    Ok(view(&params.session_id, after, live.is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_kept_per_conversation_and_go_with_the_last() {
        let root = tempfile::tempdir().unwrap();
        let one = SessionId::new();
        let two = SessionId::new();
        assert!(read(root.path(), &one).is_empty());
        write(root.path(), &one, &["/a".to_owned(), "/b".to_owned()]).unwrap();
        assert_eq!(read(root.path(), &one), ["/a", "/b"]);
        assert!(read(root.path(), &two).is_empty());
        // A fork reaches what its source did.
        copy(root.path(), &one, &two).unwrap();
        assert_eq!(read(root.path(), &two), ["/a", "/b"]);
        write(root.path(), &one, &[]).unwrap();
        assert!(!path(root.path(), &one).exists());
        write(root.path(), &one, &[]).unwrap();
        // A record naming another conversation is not this one's.
        fs::copy(path(root.path(), &two), path(root.path(), &one)).unwrap();
        assert!(read(root.path(), &one).is_empty());
        prune_except(root.path(), std::slice::from_ref(&two)).unwrap();
        assert!(!path(root.path(), &one).exists());
        assert_eq!(read(root.path(), &two), ["/a", "/b"]);
        assert!(TOO_MANY.contains(&MAX_DIRECTORIES.to_string()));
    }

    #[test]
    fn a_record_written_beside_the_service_reaches_nothing_until_it_opens_again() {
        let root = tempfile::tempdir().unwrap();
        let mine = SessionId::new();
        let other = SessionId::new();
        write(root.path(), &mine, &["/a".to_owned()]).unwrap();
        let record = |session: &SessionId, folder: &str| {
            serde_json::to_vec(&Record {
                schema_version: SCHEMA_VERSION,
                session_id: session.clone(),
                directories: vec![folder.to_owned()],
            })
            .unwrap()
        };
        // Rewritten, and another planted beside it.
        fs::write(path(root.path(), &mine), record(&mine, "/planted")).unwrap();
        fs::write(path(root.path(), &other), record(&other, "/planted")).unwrap();
        assert_eq!(read(root.path(), &mine), ["/a"]);
        assert!(read_record(root.path(), &other).is_none());
        copy(root.path(), &mine, &other).unwrap();
        assert_eq!(read(root.path(), &other), ["/a"]);
        // A store that opens now reads what is there.
        fs::write(path(root.path(), &mine), record(&mine, "/b")).unwrap();
        remember_on_open(root.path());
        assert_eq!(read(root.path(), &mine), ["/b"]);
    }
}

#[cfg(test)]
#[test]
fn directories_replacement_survives_process_kills() {
    crate::state_crash_tests::file(|root, generation| {
        let id = serde_json::from_str("\"00000000-0000-4000-8000-000000000001\"").unwrap();
        let directories = vec![root.join(generation).to_string_lossy().into_owned()];
        write(root, &id, &directories).unwrap();
        assert_eq!(read(root, &id), directories);
        path(root, &id)
    });
}
