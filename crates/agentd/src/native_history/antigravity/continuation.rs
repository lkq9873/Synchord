//! Read-only native snapshot -> unpublished server staging -> private copy.
use super::{open_store, source, transcript};
use crate::{ServerState, antigravity_server::ServerSession};
use rusqlite::{
    Connection, OpenFlags,
    backup::{Backup, StepResult},
};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};
use synchord_protocol::{ContinueNativeSessionParams, ImportNativeSessionResponse, SessionId};

/// agy writes a turn's steps before its summary, so a read in the middle of
/// an answer is idle and incomplete; a copy taken then ended on a question
/// with no answer (measured on agy 1.5.12).
const STILL_WRITING: &str =
    "Antigravity is still writing this conversation. Wait for its answer, then copy it.";

fn snapshot(source: &Path, target: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(source).map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > 512 * 1024 * 1024 {
        return Err("Native history must be a bounded regular database file".into());
    }
    fs::create_dir_all(target.parent().ok_or("Missing history staging directory")?)
        .map_err(|e| e.to_string())?;
    // Never overwrite an existing server conversation, even with the same UUID.
    let reserved = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(|_| "A server conversation already occupies this history snapshot identity")?;
    drop(reserved);
    let result = (|| {
        let source = open_store(source)?.ok_or("Native history disappeared")?;
        let mut destination = Connection::open_with_flags(
            target,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(|e| e.to_string())?;
        let backup = Backup::new(&source, &mut destination).map_err(|e| e.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if Instant::now() >= deadline {
                return Err("Native history snapshot timed out".into());
            }
            match backup.step(64).map_err(|e| e.to_string())? {
                StepResult::Done => return Ok(()),
                StepResult::More => {}
                StepResult::Busy | StepResult::Locked => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                _ => return Err("Native history snapshot could not finish".into()),
            }
        }
    })();
    if result.is_err() {
        let _ = fs::remove_file(target);
    }
    result
}

pub(in crate::native_history) async fn continue_history(
    state: &ServerState,
    params: ContinueNativeSessionParams,
) -> Result<ImportNativeSessionResponse, String> {
    if params.identity.transport == synchord_protocol::SessionTransport::AntigravityServer {
        return super::server::adopt(state, params).await;
    }
    let _lifecycle = state.session_lifecycle.lock().await;
    let desktop = super::desktop_location(state);
    let root = state.durable_store.lock().await.root().to_path_buf();
    let earlier = state
        .durable_store
        .lock()
        .await
        .find_native_copy(&params.identity);
    // The copy made before, unless the person asked for a new one: it says
    // whether the original has changed since.
    if let Some(session) = earlier.filter(|_| !params.copy_again) {
        let now = super::read(&params.identity, desktop.clone())
            .await
            .ok()
            .and_then(|read| read.session.updated_at);
        return Ok(super::super::copies::reopened(
            &root,
            session,
            now.as_deref(),
        ));
    }
    let mut read = super::read(&params.identity, desktop.clone()).await?;
    if read.session.busy {
        return Err("Finish this conversation in its native client before copying it".into());
    }
    if !read.history_complete && !read.truncated {
        return Err(STILL_WRITING.into());
    }
    let mark = read.session.updated_at.clone();
    let workspace = params
        .workspace_path
        .as_ref()
        .or(read.session.workspace_path.as_ref())
        .filter(|p| Path::new(p.as_str()).is_absolute() && Path::new(p.as_str()).is_dir())
        .cloned()
        .ok_or("The native conversation's original workspace is unavailable")?;
    let (catalog, raw) = source(&params.identity, desktop.as_deref())?;
    let source_db = transcript::conversation_path(&catalog, &raw.native_session_id)?;
    let staging = ServerSession::history_snapshot_path(&raw.native_session_id)?;
    let staging_brain = staging
        .parent()
        .and_then(Path::parent)
        .ok_or("Missing server history directory")?
        .join("brain")
        .join(&raw.native_session_id);
    // Native deletion also removes this brain folder. A file left by an
    // older server identity is not owned by the new staging operation.
    if fs::symlink_metadata(staging_brain).is_ok()
        || ["-wal", "-shm", "-journal"]
            .iter()
            .any(|suffix| fs::symlink_metadata(format!("{}{suffix}", staging.display())).is_ok())
    {
        return Err("Existing server files occupy this history snapshot identity".into());
    }
    let artifacts = catalog
        .parent()
        .ok_or("Missing native store")?
        .join("brain")
        .join(&raw.native_session_id);
    let stage = staging.clone();
    let raw_id = raw.clone();
    let summary = catalog.clone();
    tokio::task::spawn_blocking(move || {
        snapshot(&source_db, &stage)?;
        // Check the committed snapshot, not the earlier catalog preview: it
        // holds the steps the summary counts, or a turn began after the read.
        let result = transcript::snapshot_events(&stage, &raw_id).and_then(|(_, steps)| {
            match super::summary_record_blocking(&summary, &raw_id)? {
                (_, Some(expected)) if expected == steps => Ok(()),
                _ => Err(STILL_WRITING.to_owned()),
            }
        });
        if result.is_err() {
            let _ = fs::remove_file(&stage);
        }
        result
    })
    .await
    .map_err(|e| e.to_string())??;
    let session_id = SessionId::new();
    let copy = ServerSession::copy_history(
        &raw.native_session_id,
        &workspace,
        &artifacts,
        &root,
        &session_id,
        &params,
    )
    .await;
    let cleanup = ServerSession::discard_history_snapshot(&raw.native_session_id).await;
    let copy = match copy {
        Err(e) => return Err(e),
        Ok(copy) => copy,
    };
    let id = copy.fork.native_session_id.clone();
    if let Err(e) = cleanup {
        ServerSession::discard_copy(&id).await;
        return Err(format!(
            "Could not remove the unpublished history snapshot: {e}"
        ));
    }
    read.session.workspace_path = Some(workspace);
    let result = state
        .durable_store
        .lock()
        .await
        .import_antigravity_copy(
            read.session,
            copy.events,
            session_id,
            copy.fork,
            copy.options,
        )
        .map_err(|e| e.to_string());
    match &result {
        Ok(copied) => {
            super::super::copies::keep_cutoff(&root, &copied.session.session_id, mark.as_deref())
        }
        Err(_) => ServerSession::discard_copy(&id).await,
    }
    result
}
