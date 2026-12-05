//! `/memory`: the instruction files a conversation's Agent reads and the notes
//! its auto memory keeps, listed by the Agent itself, edited here, and its
//! auto memory switched as its own `/memory` switches it. Claude Code, Grok
//! Build (`acp_session/grok_memory.rs`), and Muse Code, whose `AGENTS.md`
//! files are listed from the filesystem (`muse_memory.rs`) because Muse
//! reports none of them.
//!
//! Only the files the Agent last listed for the conversation are read or
//! written, and a file is written only over what was read of it: the Agent's
//! own memory may change a note while it is open.
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use synchord_protocol::{
    AgentPath, DeleteMemoryNoteParams, MemoryFileContent, ReadMemoryFileParams, RpcClient,
    RpcRequest, SessionId, SessionMemoryFiles, SessionMemoryFilesParams, SetAutoMemoryParams,
    WriteMemoryFileParams,
};

use crate::{
    ServerState, acp_session::AcpSession, claude_session::ClaudeSession, session::SessionHandle,
};

type Error = (i32, String);

/// Larger than an instruction file or note anyone edits by hand; Claude Code
/// itself reads a `CLAUDE.md` of up to 4 MiB, but one that size is not edited
/// in a dialog.
const MAX_EDITED_BYTES: u64 = 1024 * 1024;
/// A changed file, refused rather than overwritten.
const CHANGED: i32 = -32009;
/// How long a switched setting is given to reach the running Agent; it took
/// under 2 s (2.1.284).
const SETTLE: Duration = Duration::from_secs(3);
const VERSION_ABSENT: &str = "absent";

/// The files each conversation's Agent last listed: the only ones read or
/// written through this.
static LISTED: LazyLock<std::sync::Mutex<HashMap<SessionId, HashSet<String>>>> =
    LazyLock::new(Default::default);

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    match dispatch(state, &request.method, request.params).await {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err((code, message)) => client.respond_error(request.id, code, message).await?,
    }
    Ok(true)
}

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_json::from_value(value).map_err(|error| (-32602, format!("invalid params: {error}")))
}

fn value<T: Serialize>(result: T) -> Result<Value, Error> {
    serde_json::to_value(result).map_err(|error| (-32603, error.to_string()))
}

async fn dispatch(state: &ServerState, method: &str, params: Value) -> Result<Value, Error> {
    match method {
        "session.memoryFiles.read" => {
            let params: SessionMemoryFilesParams = parse(params)?;
            let session = live(state, &params.session_id).await?;
            value(list(&session, &params.session_id).await?)
        }
        "session.memoryFiles.setAutoMemory" => {
            let params: SetAutoMemoryParams = parse(params)?;
            let session = live(state, &params.session_id).await?;
            value(set_auto_memory(&session, &params.session_id, params.enabled).await?)
        }
        "session.memoryFiles.readFile" => {
            let params: ReadMemoryFileParams = parse(params)?;
            listed(&params.session_id, &params.path)?;
            value(read_file(&params.path).map_err(|reason| (-32010, reason))?)
        }
        "session.memoryFiles.deleteNote" => {
            let params: DeleteMemoryNoteParams = parse(params)?;
            listed(&params.session_id, &params.path)?;
            let session = live(state, &params.session_id).await?;
            value(delete_note(&session, &params).await?)
        }
        _ => {
            let params: WriteMemoryFileParams = parse(params)?;
            listed(&params.session_id, &params.path)?;
            value(write_file(&params)?)
        }
    }
}

/// A live conversation whose Agent lists its memory.
enum Live {
    Claude(ClaudeSession),
    Grok(AcpSession),
    Muse(crate::muse_msp_session::MuseMspSession),
}

async fn live(state: &ServerState, session: &SessionId) -> Result<Live, Error> {
    match state.sessions.lock().await.get(session) {
        Some(SessionHandle::Claude(session)) => Ok(Live::Claude(session.clone())),
        Some(SessionHandle::MuseMsp(session)) => Ok(Live::Muse(session.clone())),
        Some(SessionHandle::Acp(session))
            if session.agent().id == synchord_protocol::AgentKind::Grok =>
        {
            Ok(Live::Grok(session.clone()))
        }
        Some(_) => Err((
            -32602,
            "This Agent's instruction files are not listed here.".to_owned(),
        )),
        None => Err((
            -32001,
            "Live conversation not found; open it first.".to_owned(),
        )),
    }
}

/// What the Agent lists now, remembered as the files that may be edited.
async fn list(session: &Live, id: &SessionId) -> Result<SessionMemoryFiles, Error> {
    let files = match session {
        Live::Claude(session) => session.memory_files(id).await,
        Live::Grok(session) => session.grok_memory_files(id).await,
        Live::Muse(session) => Ok(crate::muse_memory::muse_memory_files(
            id,
            std::path::Path::new(session.snapshot().await.workspace_path.as_str()),
        )),
    }
    .map_err(|reason| (-32000, reason))?;
    let paths = files
        .files
        .iter()
        .map(|file| file.path.as_str().to_owned())
        .chain(
            files
                .memories
                .iter()
                .map(|entry| entry.path.as_str().to_owned()),
        )
        .collect();
    LISTED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(id.clone(), paths);
    Ok(files)
}

fn listed(session: &SessionId, path: &AgentPath) -> Result<(), Error> {
    let known = LISTED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(session)
        .is_some_and(|paths| paths.contains(path.as_str()));
    if known {
        Ok(())
    } else {
        Err((
            -32602,
            "That file is not one the Agent listed for this conversation.".to_owned(),
        ))
    }
}

/// Grok Build forgets one note. Claude Code's notes are files the person edits.
async fn delete_note(
    session: &Live,
    params: &DeleteMemoryNoteParams,
) -> Result<SessionMemoryFiles, Error> {
    match session {
        Live::Grok(grok) => {
            grok.grok_delete_note(&params.path)
                .await
                .map_err(|reason| (-32000, reason))?;
            list(session, &params.session_id).await
        }
        Live::Claude(_) => Err((
            -32602,
            "This Agent deletes a note by editing its memory files.".to_owned(),
        )),
        Live::Muse(_) => Err((
            -32602,
            "Muse Code keeps no notes to delete; edit its instruction files instead.".to_owned(),
        )),
    }
}

/// Claude Code's own switch writes `autoMemoryEnabled` into the person's
/// settings; so does this, then waits for the running Agent to report it.
/// Grok Build's switches its memory for the conversation.
async fn set_auto_memory(
    session: &Live,
    id: &SessionId,
    enabled: bool,
) -> Result<SessionMemoryFiles, Error> {
    let before = list(session, id).await?;
    if before.auto_memory.enabled == enabled {
        return Ok(before);
    }
    if !before.auto_memory.toggleable {
        return Err((
            -32602,
            format!(
                "Auto memory cannot be switched here: {}.",
                before.auto_memory.status
            ),
        ));
    }
    if let Live::Grok(grok) = session {
        grok.grok_switch_memory(enabled)
            .await
            .map_err(|reason| (-32000, reason))?;
        return list(session, id).await;
    }
    write_claude_auto_memory(enabled)?;
    let deadline = tokio::time::Instant::now() + SETTLE;
    loop {
        let after = list(session, id).await?;
        if after.auto_memory.enabled == enabled || tokio::time::Instant::now() >= deadline {
            // Whatever it reports by then: the dialog shows the reading.
            return Ok(after);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Claude Code's own `/memory` switch: `autoMemoryEnabled` in the person's
/// settings.
pub(crate) fn write_claude_auto_memory(enabled: bool) -> Result<(), Error> {
    let path = crate::claude_settings::user_settings_path().ok_or((
        -32000,
        "Claude Code's settings folder could not be found.".to_owned(),
    ))?;
    crate::claude_settings::set_value(
        &path,
        "autoMemoryEnabled",
        crate::claude_settings::Json::Bool(enabled),
    )
    .map(|_| ())
    .map_err(|reason| (-32000, reason))
}

/// A token for what a file holds, handed back on writing. Not a security
/// measure: it only tells a changed file from an unchanged one.
fn version(bytes: &[u8]) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    format!("{:016x}-{}", hasher.finish(), bytes.len())
}

pub(crate) fn read_file(path: &AgentPath) -> Result<MemoryFileContent, String> {
    let file = Path::new(path.as_str());
    match std::fs::metadata(file) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(MemoryFileContent {
                path: path.clone(),
                exists: false,
                content: String::new(),
                version: VERSION_ABSENT.to_owned(),
            });
        }
        Err(error) => return Err(format!("{} could not be read: {error}", file.display())),
        Ok(metadata) if !metadata.is_file() => {
            return Err("This is not a file.".to_owned());
        }
        Ok(metadata) if metadata.len() > MAX_EDITED_BYTES => {
            return Err("This file is too large to edit here.".to_owned());
        }
        Ok(_) => {}
    }
    let bytes = std::fs::read(file)
        .map_err(|error| format!("{} could not be read: {error}", file.display()))?;
    let version = version(&bytes);
    let content = String::from_utf8(bytes)
        .map_err(|_| "This file is not text this editor can show.".to_owned())?;
    Ok(MemoryFileContent {
        path: path.clone(),
        exists: true,
        content,
        version,
    })
}

fn write_file(params: &WriteMemoryFileParams) -> Result<MemoryFileContent, Error> {
    write_over(&params.path, &params.content, &params.expected_version)
}

/// The whole file written in place of what `expected_version` read, and read
/// again; refused when it changed meanwhile.
pub(crate) fn write_over(
    path: &AgentPath,
    content: &str,
    expected_version: &str,
) -> Result<MemoryFileContent, Error> {
    if content.len() as u64 > MAX_EDITED_BYTES {
        return Err((
            -32602,
            "That is too much to save as an instruction file.".to_owned(),
        ));
    }
    // Compared and written while no other change to the file here is: two
    // saves from one version would otherwise both pass and the later
    // silently replace the earlier.
    crate::settings_files::editing(Path::new(path.as_str()), || {
        compare_and_write(path, content, expected_version)
    })
}

fn compare_and_write(
    path: &AgentPath,
    content: &str,
    expected_version: &str,
) -> Result<MemoryFileContent, Error> {
    let current = read_file(path).map_err(|reason| (-32010, reason))?;
    if current.version != expected_version {
        return Err((
            CHANGED,
            "The file changed since it was opened, so nothing was saved.".to_owned(),
        ));
    }
    // A linked instruction file is written through to the file it names:
    // replacing the link itself would silently break it.
    let listed = Path::new(path.as_str());
    let target = match std::fs::symlink_metadata(listed) {
        Ok(metadata) if metadata.file_type().is_symlink() => std::fs::canonicalize(listed)
            .map_err(|error| {
                (
                    -32010,
                    format!("{} could not be written: {error}", path.as_str()),
                )
            })?,
        _ => listed.to_path_buf(),
    };
    crate::claude_settings::replace_file(&target, content.as_bytes()).map_err(|error| {
        (
            -32010,
            format!("{} could not be written: {error}", path.as_str()),
        )
    })?;
    read_file(path).map_err(|reason| (-32010, reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allow(session: &SessionId, path: &AgentPath) {
        LISTED
            .lock()
            .unwrap()
            .entry(session.clone())
            .or_default()
            .insert(path.as_str().to_owned());
    }

    #[test]
    fn only_listed_files_are_edited_and_only_over_what_was_read() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new();
        let path = AgentPath::new(
            root.path()
                .join("project")
                .join("CLAUDE.md")
                .to_string_lossy()
                .into_owned(),
        )
        .unwrap();
        assert!(listed(&session, &path).is_err());
        allow(&session, &path);
        assert!(listed(&session, &path).is_ok());
        assert!(listed(&SessionId::new(), &path).is_err());

        // A file not written yet reads empty and is created, folder and all.
        let fresh = read_file(&path).unwrap();
        assert!(!fresh.exists);
        let write = |content: &str, expected: &str| {
            write_file(&WriteMemoryFileParams {
                session_id: session.clone(),
                path: path.clone(),
                content: content.to_owned(),
                expected_version: expected.to_owned(),
            })
        };
        let saved = write("# Project\nUse tabs.\n", &fresh.version).unwrap();
        assert!(saved.exists);
        assert_eq!(saved.content, "# Project\nUse tabs.\n");
        // Written again over a stale reading: refused, the file kept.
        let refused = write("# Mine\n", &fresh.version).unwrap_err();
        assert_eq!(refused.0, CHANGED);
        assert_eq!(read_file(&path).unwrap().content, "# Project\nUse tabs.\n");
        // Changed meanwhile by someone else: refused too.
        std::fs::write(path.as_str(), "# Agent's\n").unwrap();
        assert_eq!(write("# Mine\n", &saved.version).unwrap_err().0, CHANGED);
        let again = read_file(&path).unwrap();
        assert_eq!(
            write("# Mine\n", &again.version).unwrap().content,
            "# Mine\n"
        );
        // Neither too large nor binary content is edited here.
        std::fs::write(path.as_str(), [0xff, 0xfe, 0x00]).unwrap();
        assert!(read_file(&path).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_file_is_written_through_to_what_it_names() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new();
        let real = root.path().join("real.md");
        std::fs::write(&real, "# Real\n").unwrap();
        let linked = root.path().join("AGENTS.md");
        std::os::unix::fs::symlink(&real, &linked).unwrap();
        let path = AgentPath::new(linked.to_string_lossy().into_owned()).unwrap();
        allow(&session, &path);
        let read = read_file(&path).unwrap();
        assert_eq!(read.content, "# Real\n");
        let saved = write_file(&WriteMemoryFileParams {
            session_id: session.clone(),
            path: path.clone(),
            content: "# Edited\n".to_owned(),
            expected_version: read.version.clone(),
        })
        .unwrap();
        assert_eq!(saved.content, "# Edited\n");
        // The link still stands, and the file it names holds the edit.
        assert!(
            std::fs::symlink_metadata(&linked)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "# Edited\n");
    }
}
