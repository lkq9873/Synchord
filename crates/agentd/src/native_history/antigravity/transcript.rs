use std::path::{Path, PathBuf};

use synchord_protocol::{NativeSessionIdentity, ReadNativeSessionResponse};

use super::{decode::Transcript, open_store, summary_record_blocking};

const MAX_STEPS: usize = 4096;
const MAX_BLOB_BYTES: usize = 16 * 1024 * 1024;

pub(super) fn conversation_path(summary_path: &Path, id: &str) -> Result<PathBuf, String> {
    // IDs are SQL values in the catalog, but must be a plain, portable file
    // component here. In particular do not reinterpret paths, URIs or drives.
    if id.is_empty()
        || id.len() > 200
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err("Antigravity conversation ID is not a safe database filename".into());
    }
    let directory = summary_path
        .parent()
        .ok_or("Invalid Antigravity history directory")?
        .join("conversations");
    let metadata = std::fs::symlink_metadata(&directory)
        .map_err(|_| "Antigravity conversation database directory is unavailable")?;
    if !metadata.is_dir() {
        return Err("Antigravity conversation directory must not be a link".into());
    }
    Ok(directory.join(format!("{id}.db")))
}

fn read_database(
    summary_path: &Path,
    identity: &NativeSessionIdentity,
    busy: &mut bool,
) -> Result<(Transcript, usize), String> {
    let path = conversation_path(summary_path, &identity.native_session_id)?;
    read_snapshot_database(&path, identity, busy)
}

fn read_snapshot_database(
    path: &Path,
    identity: &NativeSessionIdentity,
    busy: &mut bool,
) -> Result<(Transcript, usize), String> {
    let mut connection =
        open_store(path)?.ok_or("Antigravity conversation database is unavailable")?;
    // One read transaction covers identity and steps, including committed WAL
    // frames. Never checkpoint or change agy's journal mode.
    let transaction = connection.transaction().map_err(super::database_error)?;
    let mut metadata = transaction
        .prepare("SELECT cascade_id FROM trajectory_meta LIMIT 2")
        .map_err(super::database_error)?;
    let mut identities = metadata.query([]).map_err(super::database_error)?;
    let row = identities
        .next()
        .map_err(super::database_error)?
        .ok_or("Antigravity transcript omitted its conversation identity")?;
    let actual: String = row.get(0).map_err(super::database_error)?;
    if actual != identity.native_session_id
        || identities.next().map_err(super::database_error)?.is_some()
    {
        return Err(
            "Antigravity transcript has a different or ambiguous conversation identity".into(),
        );
    }
    // Keep this evidence even if decoding a different row fails. A partial
    // transcript must not hide a pending native approval or unknown activity.
    *busy = transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM steps WHERE status NOT IN (3,4,5,6,7,12) OR status IS NULL)",
            [],
            |row| row.get(0),
        )
        .map_err(super::database_error)?;
    let (count, first, last): (i64, Option<i64>, Option<i64>) = transaction
        .query_row("SELECT COUNT(*), MIN(idx), MAX(idx) FROM steps", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map_err(super::database_error)?;
    let count = usize::try_from(count).map_err(|_| "Invalid Antigravity step count")?;
    if count > 0 && (first != Some(0) || last != Some(count as i64 - 1)) {
        return Err("Antigravity transcript has missing or invalid step indices".into());
    }
    let mut statement = transaction.prepare(
        "SELECT idx, step_type, status, step_format, step_payload FROM steps ORDER BY idx DESC LIMIT ?1"
    ).map_err(super::database_error)?;
    let mut rows = statement
        .query([MAX_STEPS as i64 + 1])
        .map_err(super::database_error)?;
    let mut retained = Vec::new();
    let mut bytes = 0usize;
    let mut cut = false;
    while let Some(row) = rows.next().map_err(super::database_error)? {
        let index: i64 = row.get(0).map_err(super::database_error)?;
        if index != count as i64 - retained.len() as i64 - 1 {
            return Err("Antigravity transcript has missing or invalid step indices".into());
        }
        if retained.len() >= MAX_STEPS || bytes >= MAX_BLOB_BYTES {
            cut = true;
            break;
        }
        let kind: u32 = row.get(1).map_err(super::database_error)?;
        let status: u32 = row.get(2).map_err(super::database_error)?;
        let format: i64 = row.get(3).map_err(super::database_error)?;
        if format != 0 {
            return Err("Antigravity transcript uses an unsupported step format".into());
        }
        let blob: Vec<u8> = row.get(4).map_err(super::database_error)?;
        bytes += blob.len();
        retained.push((index, kind, status, blob));
    }
    retained.reverse();
    // A suffix can begin halfway through a turn. Retain its actual preceding
    // user-input coordinate; do not renumber native steps or invent a prompt.
    if let Some((first, kind, _, _)) = retained.first()
        && *first > 0
        && *kind != 14
    {
        let mut previous = transaction.prepare("SELECT idx,step_type,status,step_format,step_payload FROM steps WHERE idx < ?1 AND step_type=14 ORDER BY idx DESC LIMIT 1").map_err(super::database_error)?;
        let mut row = previous.query([first]).map_err(super::database_error)?;
        if let Some(row) = row.next().map_err(super::database_error)? {
            let format: i64 = row.get(3).map_err(super::database_error)?;
            if format != 0 {
                return Err("Antigravity transcript uses an unsupported step format".into());
            }
            retained.insert(
                0,
                (
                    row.get(0).map_err(super::database_error)?,
                    row.get(1).map_err(super::database_error)?,
                    row.get(2).map_err(super::database_error)?,
                    row.get(4).map_err(super::database_error)?,
                ),
            );
        }
    }
    let mut transcript = Transcript::default();
    for (index, kind, status, blob) in retained {
        transcript.step(index, kind.into(), status.into(), &blob)?;
    }
    transcript.truncated |= cut;
    Ok((transcript.finish()?, count))
}

pub(super) fn read_blocking(
    summary_path: &Path,
    identity: &NativeSessionIdentity,
) -> Result<ReadNativeSessionResponse, String> {
    let before = summary_record_blocking(summary_path, identity)?;
    let mut busy = false;
    let (mut transcript, actual_steps, copy_unavailable) =
        match read_database(summary_path, identity, &mut busy) {
            Ok((transcript, count)) => (transcript, Some(count), None),
            Err(error) => {
                let mut transcript = Transcript::default();
                transcript.complete = false;
                let reason = format!("Transcript unavailable: {error}.");
                transcript.note(reason.clone());
                (transcript, None, Some(reason))
            }
        };
    let (mut session, expected_steps) = summary_record_blocking(summary_path, identity)?;
    if before.0 != session || before.1 != expected_steps {
        transcript.complete = false;
        transcript.note(
            "Native history changed while being read; refresh before importing its transcript.",
        );
    }
    if actual_steps.is_some() && (expected_steps.is_none() || actual_steps != expected_steps) {
        transcript.complete = false;
        transcript.note(
            "The transcript step count differs from its summary; earlier messages may be missing.",
        );
    }
    session.busy |= before.0.busy || busy || transcript.busy;
    session.copy_to_continue_unavailable_reason = copy_unavailable;
    if transcript.truncated {
        transcript.note(super::super::EARLIER_OMITTED);
    }
    if !transcript.complete {
        transcript.note("Continue can still use the native conversation once idle, without importing earlier messages.");
    }
    transcript.note("Native history is a snapshot, not a cross-client lock. Finish work in the CLI before continuing here.");
    Ok(ReadNativeSessionResponse {
        truncated: transcript.truncated && transcript.complete,
        session,
        events: transcript.events,
        history_complete: transcript.complete && !transcript.truncated,
        notes: transcript.notes,
    })
}

pub(in crate::native_history) async fn read(
    identity: &NativeSessionIdentity,
    desktop: Option<PathBuf>,
) -> Result<ReadNativeSessionResponse, String> {
    super::super::validate_identity(identity)?;
    let (path, raw) = super::source(identity, desktop.as_deref())?;
    let identity = identity.clone();
    tokio::task::spawn_blocking(move || {
        let mut result = read_blocking(&path, &raw)?;
        result.session.identity = identity;
        if result
            .session
            .identity
            .native_session_id
            .starts_with("desktop:")
        {
            result.session.source_name = Some("Antigravity desktop".into());
            result.session.source_id = Some("desktop".into());
            if desktop.is_some()
                && let Some(path) = result.session.workspace_path.take()
            {
                result.session.source_workspace_path = Some(path.as_str().to_owned());
            }
        } else if result
            .session
            .identity
            .native_session_id
            .starts_with("remote:")
        {
            result.session.source_name = Some("Antigravity desktop".into());
            result.session.source_id = Some("remote".into());
        } else if result
            .session
            .identity
            .native_session_id
            .starts_with("ide:")
        {
            result.session.source_name = Some("Antigravity IDE".into());
            result.session.source_id = Some("ide".into());
        } else if result.session.identity.transport
            == synchord_protocol::SessionTransport::AntigravityServer
        {
            result.session.source_name = Some("Antigravity server".into());
            result.session.source_id = Some("server".into());
        }
        Ok(result)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
#[path = "transcript_tests.rs"]
mod tests;

/// A snapshot's events and its number of steps, refused while a step runs.
pub(super) fn snapshot_events(
    path: &Path,
    identity: &NativeSessionIdentity,
) -> Result<(Vec<synchord_protocol::SessionEvent>, usize), String> {
    let mut busy = false;
    let (transcript, steps) = read_snapshot_database(path, identity, &mut busy)?;
    if busy || transcript.busy {
        return Err("Antigravity history is busy or cannot be copied completely".into());
    }
    Ok((transcript.events, steps))
}
