//! Antigravity 1.2.10 keeps catalog metadata in `conversation_summaries.db`.
//! Open only that database, read-only, with SQLite's normal WAL locking. An
//! immutable open or copying just the main file would miss live WAL commits.
//! Catalog scans read no step blobs; explicit preview reads the selected
//! conversation through the separate bounded transcript decoder. No CLI or
//! credential file is opened.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Datelike, SecondsFormat, Utc};
use rusqlite::{Connection, OpenFlags, limits::Limit};
use serde::{Deserialize, Serialize};
use synchord_protocol::{
    AgentKind, AgentPath, ListNativeSessionsResponse, NativeHistoryDeletionOffer,
    NativeHistoryRemovalKind, NativeHistorySourceOffer, NativeSessionIdentity,
    NativeSessionSummary, SessionTransport,
};

mod continuation;
mod decode;
mod transcript;
pub(super) use continuation::continue_history;
mod server;
pub(super) use server::{adopt, delete_server_locked};
mod wire;

pub(super) use transcript::read;

const PAGE: usize = 50;
/// The desktop app's store in this service's own home, where the host names
/// another as the desktop store: Antigravity's desktop keeps its
/// conversations here when it runs its server on this machine through a
/// connection of its own (its WSL connection), apart from those it keeps on its own side.
const REMOTE: &str = "remote";
const MAX_ROWS: usize = 10_000;
const MAX_QUERY_BYTES: usize = 1024;
const CURSOR_PREFIX: &str = "antigravity:v1:";
const FIELD_ANNOTATIONS: u32 = 15;
const FIELD_TRAJECTORY_TYPE: u32 = 22;
const FIELD_SIDE_QUESTION_CASCADE_IDS: u32 = 17;
const TRAJECTORY_TYPE_SIDE_QUESTION: u64 = 22;
const MAX_SIDE_IDS_PER_ROW: usize = 4096;
const SELECT_SUMMARY: &str = "SELECT conversation_id, title, preview, workspace_uris,
    last_modified_time, last_user_input_time, status, not_fully_idle, step_count, raw_summary
    FROM conversation_summaries";
type DatedSummary = (Option<DateTime<Utc>>, NativeSessionSummary);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    offset: usize,
    query: String,
    #[serde(default)]
    source: Option<String>,
}

impl Cursor {
    fn parse(cursor: Option<&str>, query: Option<&str>) -> Result<Self, String> {
        let query = query.unwrap_or_default();
        if query.len() > MAX_QUERY_BYTES || query.chars().any(char::is_control) {
            return Err("Invalid Antigravity history search (maximum 1024 bytes)".into());
        }
        let query = query.trim().to_lowercase();
        let Some(cursor) = cursor else {
            return Ok(Self {
                offset: 0,
                query,
                source: None,
            });
        };
        let parsed: Self = cursor
            .strip_prefix(CURSOR_PREFIX)
            .and_then(|text| URL_SAFE_NO_PAD.decode(text).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .ok_or("Invalid Antigravity history cursor")?;
        if parsed.offset > MAX_ROWS || parsed.query != query {
            return Err(
                "Antigravity history cursor does not match this search; refresh the catalog".into(),
            );
        }
        Ok(parsed)
    }

    fn encode(self) -> Result<String, String> {
        serde_json::to_vec(&self)
            .map(|bytes| format!("{CURSOR_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes)))
            .map_err(|error| error.to_string())
    }
}

fn home() -> Result<PathBuf, String> {
    crate::antigravity_server::install::home_dir()
        .ok_or_else(|| "Antigravity has no absolute home directory here".into())
}

pub(super) fn desktop_location(state: &crate::ServerState) -> Option<PathBuf> {
    state
        .native_history_locations
        .lock()
        .expect("history locations poisoned")
        .iter()
        .find(|p| p.agent == AgentKind::Antigravity && p.source_id == "desktop")
        .map(|p| PathBuf::from(p.directory.as_str()))
}

fn source(
    identity: &NativeSessionIdentity,
    desktop: Option<&Path>,
) -> Result<(PathBuf, NativeSessionIdentity), String> {
    super::validate_identity(identity)?;
    let mut raw = identity.clone();
    let store = if raw.transport == SessionTransport::AntigravityServer {
        raw.transport = SessionTransport::Native;
        "antigravity-synchord"
    } else if let Some(id) = raw.native_session_id.strip_prefix("desktop:") {
        raw.native_session_id = id.to_owned();
        if let Some(directory) = desktop {
            return Ok((directory.join("conversation_summaries.db"), raw));
        }
        "antigravity"
    } else if let Some(id) = raw.native_session_id.strip_prefix("remote:") {
        raw.native_session_id = id.to_owned();
        "antigravity"
    } else if let Some(id) = raw.native_session_id.strip_prefix("ide:") {
        raw.native_session_id = id.to_owned();
        "antigravity-ide"
    } else {
        "antigravity-cli"
    };
    Ok((
        home()?
            .join(".gemini")
            .join(store)
            .join("conversation_summaries.db"),
        raw,
    ))
}

fn database_error(error: rusqlite::Error) -> String {
    format!("Could not read Antigravity history: {error}")
}

struct SnapshotDir(PathBuf);

impl SnapshotDir {
    fn new() -> Result<Self, String> {
        let path =
            std::env::temp_dir().join(format!("synchord-agy-history-{}", uuid::Uuid::new_v4()));
        let builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder
            .create(&path)
            .map_err(|error| format!("Could not create Antigravity history snapshot: {error}"))?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for SnapshotDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) struct Reader {
    connection: Connection,
    _snapshot: Option<SnapshotDir>,
}

impl std::ops::Deref for Reader {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        &self.connection
    }
}

impl std::ops::DerefMut for Reader {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.connection
    }
}

fn configure_reader(path: &Path) -> Result<Connection, String> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(database_error)?;
    connection
        .busy_timeout(Duration::from_millis(250))
        .map_err(database_error)?;
    // Connection-local settings; never change journal mode or checkpoint agy.
    connection
        .execute_batch("PRAGMA query_only = ON; PRAGMA trusted_schema = OFF;")
        .map_err(database_error)?;
    connection
        .set_limit(Limit::SQLITE_LIMIT_LENGTH, 1024 * 1024)
        .map_err(database_error)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    connection
        .progress_handler(1000, Some(move || Instant::now() >= deadline))
        .map_err(database_error)?;
    Ok(connection)
}

fn wal_sidecar(path: &Path) -> PathBuf {
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    PathBuf::from(wal)
}

fn open_reader(path: &Path) -> Result<Reader, String> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("Could not locate Antigravity history: {error}"))?;
    if !metadata.is_file() {
        return Err("Antigravity history must be a regular database file, not a link".into());
    }
    if metadata.len() > 512 * 1024 * 1024 {
        return Err("Antigravity history database exceeds the 512 MiB limit".into());
    }
    let wal = wal_sidecar(path);
    let wal_meta = match std::fs::symlink_metadata(&wal) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("Could not locate Antigravity history WAL: {error}")),
        Ok(meta) if !meta.is_file() => {
            return Err("Antigravity history WAL must be a regular file, not a link".into());
        }
        Ok(meta) if meta.len() > 512 * 1024 * 1024 => {
            return Err("Antigravity history WAL exceeds the 512 MiB limit".into());
        }
        Ok(meta) => Some(meta),
    };
    let mut header = [0u8; 20];
    let header_len = std::fs::File::open(path)
        .and_then(|mut file| std::io::Read::read(&mut file, &mut header))
        .map_err(|error| format!("Could not read Antigravity history: {error}"))?;
    let is_wal = (header_len == 20
        && &header[..16] == b"SQLite format 3\0"
        && (header[18] == 2 || header[19] == 2))
        || wal_meta.is_some();
    if !is_wal {
        return configure_reader(path).map(|connection| Reader {
            connection,
            _snapshot: None,
        });
    }
    // Opening a WAL-mode database in place (even with SQLITE_OPEN_READ_ONLY and
    // PRAGMA query_only = ON) makes SQLite create or write `<db>-shm` and `<db>-wal`
    // in the source directory and contend with cross-OS DrvFs locks. Copy the
    // database and any committed WAL sidecar into a temporary directory first.
    let mut last_error = String::new();
    for attempt in 0..5 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(20));
        }
        let temp_dir = SnapshotDir::new()?;
        let snapshot_db = temp_dir.path().join("snapshot.db");
        let before = std::fs::symlink_metadata(path)
            .ok()
            .map(|m| (m.len(), m.modified().ok()));
        if let Err(error) = std::fs::copy(path, &snapshot_db) {
            last_error = format!("Could not copy Antigravity history snapshot: {error}");
            continue;
        }
        match std::fs::symlink_metadata(&wal) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                last_error = format!("Could not locate Antigravity history WAL: {error}");
                continue;
            }
            Ok(meta) if !meta.is_file() => {
                return Err("Antigravity history WAL must be a regular file, not a link".into());
            }
            Ok(meta) if meta.len() > 0 => {
                let snapshot_wal = temp_dir.path().join("snapshot.db-wal");
                if let Err(error) = std::fs::copy(&wal, &snapshot_wal) {
                    last_error = format!("Could not copy Antigravity history WAL: {error}");
                    continue;
                }
            }
            Ok(_) => {}
        }
        let after = std::fs::symlink_metadata(path)
            .ok()
            .map(|m| (m.len(), m.modified().ok()));
        if before != after && attempt < 4 {
            last_error = "Antigravity history database changed during snapshot".into();
            continue;
        }
        match configure_reader(&snapshot_db).and_then(|connection| {
            connection
                .query_row("PRAGMA schema_version", [], |row| row.get::<_, i64>(0))
                .map_err(database_error)?;
            Ok(connection)
        }) {
            Ok(connection) => {
                return Ok(Reader {
                    connection,
                    _snapshot: Some(temp_dir),
                });
            }
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

fn workspace_paths(raw: &str) -> Vec<String> {
    let Ok(serde_json::Value::Array(uris)) = serde_json::from_str(raw) else {
        return Vec::new();
    };
    uris.iter()
        .filter_map(serde_json::Value::as_str)
        .filter_map(|uri| reqwest::Url::parse(uri).ok())
        .filter(|uri| {
            uri.scheme() == "file"
                && uri.host_str().is_none_or(|host| host == "localhost")
                && uri.query().is_none()
                && uri.fragment().is_none()
        })
        // This is the Agent's local namespace, with no Windows/WSL conversion.
        .filter_map(|uri| crate::antigravity_server::uri_path(uri.as_str()))
        .filter(|path| !path.chars().any(char::is_control))
        .collect()
}

fn timestamp(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .or_else(|_| DateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S%.f%:z"))
        .ok()
        // Go's zero time is not evidence of activity.
        .filter(|time| time.year() > 1)
        .map(|time| time.with_timezone(&Utc))
}

fn text(row: &rusqlite::Row<'_>, column: usize) -> Result<String, String> {
    row.get::<_, Option<String>>(column)
        .map(Option::unwrap_or_default)
        .map_err(database_error)
}

fn open_store(path: &Path) -> Result<Option<Reader>, String> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(error) => return Err(format!("Could not locate Antigravity history: {error}")),
        Ok(metadata) if !metadata.is_file() => {
            return Err("Antigravity history must be a regular database file, not a link".into());
        }
        Ok(_) => {}
    }
    open_reader(path).map(Some)
}

fn project_summary(row: &rusqlite::Row<'_>, query: &str) -> Result<Option<DatedSummary>, String> {
    let id = text(row, 0)?;
    if super::validate_opaque(&id, "native session ID", 1024).is_err() {
        return Ok(None);
    }
    let title = text(row, 1)?;
    let preview = text(row, 2)?;
    let workspaces = workspace_paths(&text(row, 3)?);
    if !query.is_empty()
        && ![id.as_str(), title.as_str(), preview.as_str()]
            .into_iter()
            .chain(workspaces.iter().map(String::as_str))
            .any(|value| value.to_lowercase().contains(query))
    {
        return Ok(None);
    }
    let updated = timestamp(&text(row, 4)?).max(timestamp(&text(row, 5)?));
    let status = text(row, 6)?;
    let not_idle = row.get::<_, Option<bool>>(7).map_err(database_error)?;
    let title = [title.as_str(), preview.as_str(), id.as_str()]
        .into_iter()
        .map(str::trim)
        .find(|value| !value.is_empty())
        .unwrap_or(&id)
        .chars()
        .take(256)
        .collect();
    let summary = NativeSessionSummary {
        identity: NativeSessionIdentity {
            agent: AgentKind::Antigravity,
            transport: SessionTransport::Native,
            native_session_id: id,
        },
        title,
        workspace_path: workspaces
            .iter()
            .find_map(|p| AgentPath::new(p.clone()).ok()),
        updated_at: updated.map(|time| time.to_rfc3339_opts(SecondsFormat::AutoSi, true)),
        model: None,
        // This is persisted evidence, not a cross-client ownership lock.
        // Unknown activity is not permission to take over a conversation.
        busy: not_idle.unwrap_or(true) || status != "CASCADE_RUN_STATUS_IDLE",
        imported_session_id: None,
        snippet: None,
        source_name: Some("Antigravity CLI".into()),
        source_id: Some("cli".into()),
        source_workspace_path: workspaces
            .first()
            .filter(|p| AgentPath::new((*p).clone()).is_err())
            .cloned(),
        archived: false,
        copy_to_continue_unavailable_reason: None,
        hidden_reason: None,
    };
    Ok(Some((updated, summary)))
}

fn raw_summary_side_info(blob: Option<&[u8]>) -> (bool, Vec<String>) {
    let Some(blob) = blob.filter(|bytes| !bytes.is_empty()) else {
        return (false, Vec::new());
    };
    let Ok(message) = wire::Message::parse(blob) else {
        return (false, Vec::new());
    };
    let is_side = message.number(FIELD_TRAJECTORY_TYPE).ok() == Some(TRAJECTORY_TYPE_SIDE_QUESTION);
    let mut side_ids = Vec::new();
    if let Ok(annotations) = message.message(FIELD_ANNOTATIONS)
        && let Ok(values) = annotations.repeated(FIELD_SIDE_QUESTION_CASCADE_IDS)
    {
        for raw in values.into_iter().take(MAX_SIDE_IDS_PER_ROW) {
            if let Ok(id) = std::str::from_utf8(raw)
                && !id.is_empty()
            {
                side_ids.push(id.to_owned());
            }
        }
    }
    (is_side, side_ids)
}

fn catalog_rows(path: &Path, query: &str) -> Result<Vec<DatedSummary>, String> {
    let Some(connection) = open_store(path)? else {
        return Ok(Vec::new());
    };
    // A single SELECT holds a consistent read snapshot including committed
    // WAL frames. Only mapped side-question metadata (`trajectory_type` and
    // `annotations.side_question_cascade_ids`) is decoded from `raw_summary`.
    // Subagent child cascades (`parent_conversation_id != ''` or
    // `nesting_depth != 0`) and side-question cascades are excluded.
    let mut statement = connection
        .prepare(&format!(
            "{SELECT_SUMMARY} WHERE COALESCE(parent_conversation_id, '') = '' AND COALESCE(nesting_depth, 0) = 0 LIMIT ?1"
        ))
        .map_err(database_error)?;
    let mut rows = statement
        .query([MAX_ROWS as i64 + 1])
        .map_err(database_error)?;
    let mut found = Vec::new();
    let mut side_ids = HashSet::new();
    let mut count = 0;
    while let Some(row) = rows.next().map_err(database_error)? {
        count += 1;
        if count > MAX_ROWS {
            return Err("Antigravity history exceeds the 10000-row catalog limit".into());
        }
        let raw_summary = row.get::<_, Option<Vec<u8>>>(9).map_err(database_error)?;
        let (is_side, listed_sides) = raw_summary_side_info(raw_summary.as_deref());
        side_ids.extend(listed_sides);
        if is_side {
            continue;
        }
        if let Some(summary) = project_summary(row, query)? {
            found.push(summary);
        }
    }
    if !side_ids.is_empty() {
        found.retain(|(_, summary)| !side_ids.contains(&summary.identity.native_session_id));
    }
    Ok(found)
}

fn paginate(
    mut found: Vec<DatedSummary>,
    cursor: Cursor,
) -> Result<ListNativeSessionsResponse, String> {
    found.sort_by(|left, right| {
        right.0.cmp(&left.0).then_with(|| {
            left.1
                .identity
                .native_session_id
                .cmp(&right.1.identity.native_session_id)
        })
    });
    let end = cursor.offset.saturating_add(PAGE);
    let next_cursor = if found.len() > end {
        Some(
            Cursor {
                offset: end,
                ..cursor
            }
            .encode()?,
        )
    } else {
        None
    };
    Ok(ListNativeSessionsResponse {
        notes: Vec::new(),
        sessions: found
            .into_iter()
            .skip(cursor.offset)
            .take(PAGE)
            .map(|(_, row)| row)
            .collect(),
        next_cursor,
    })
}

#[cfg(test)]
fn list_blocking(path: &Path, cursor: Cursor) -> Result<ListNativeSessionsResponse, String> {
    paginate(catalog_rows(path, &cursor.query)?, cursor)
}

pub(super) async fn list(
    cursor: Option<String>,
    query: Option<String>,
    source: Option<String>,
    desktop: Option<PathBuf>,
) -> Result<ListNativeSessionsResponse, String> {
    list_in(home()?, cursor, query, source, desktop).await
}

async fn list_in(
    home: PathBuf,
    cursor: Option<String>,
    query: Option<String>,
    source: Option<String>,
    desktop: Option<PathBuf>,
) -> Result<ListNativeSessionsResponse, String> {
    if source
        .as_deref()
        .is_some_and(|s| !["cli", "desktop", "ide", "server", REMOTE].contains(&s))
    {
        return Err("Unknown Antigravity history source".into());
    }
    let mut parsed = Cursor::parse(cursor.as_deref(), query.as_deref())?;
    if cursor.is_some() && parsed.source != source {
        return Err(
            "Antigravity history cursor does not match this source; refresh the catalog".into(),
        );
    }
    parsed.source = source;
    let cursor = parsed;
    let cli = home.join(".gemini/antigravity-cli/conversation_summaries.db");
    let foreign_desktop = desktop.is_some();
    let own_desktop = home.join(".gemini/antigravity/conversation_summaries.db");
    let desktop = desktop.map_or_else(
        || own_desktop.clone(),
        |directory| directory.join("conversation_summaries.db"),
    );
    let ide = home.join(".gemini/antigravity-ide/conversation_summaries.db");
    let server = home.join(".gemini/antigravity-synchord/conversation_summaries.db");
    tokio::task::spawn_blocking(move || {
        let mut found = if cursor.source.as_deref().is_none_or(|s| s == "cli") {
            rows_with_conversation(&cli, &cursor.query)?
        } else {
            Vec::new()
        };
        let mut extra = if cursor.source.as_deref().is_none_or(|s| s == "desktop") {
            rows_with_conversation(&desktop, &cursor.query)?
        } else {
            Vec::new()
        };
        for (_, row) in &mut extra {
            row.identity.native_session_id = format!("desktop:{}", row.identity.native_session_id);
            row.source_name = Some("Antigravity desktop".into());
            row.source_id = Some("desktop".into());
            if foreign_desktop && let Some(path) = row.workspace_path.take() {
                row.source_workspace_path = Some(path.as_str().to_owned());
            }
        }
        found.extend(extra);
        // Where the host names the desktop store, this home's is another:
        // the desktop's own when it connected to this machine.
        let mut connected =
            if foreign_desktop && cursor.source.as_deref().is_none_or(|s| s == REMOTE) {
                rows_with_conversation(&own_desktop, &cursor.query)?
            } else {
                Vec::new()
            };
        for (_, row) in &mut connected {
            row.identity.native_session_id = format!("{REMOTE}:{}", row.identity.native_session_id);
            row.source_name = Some("Antigravity desktop".into());
            row.source_id = Some(REMOTE.into());
        }
        found.extend(connected);
        let mut migrated = if cursor.source.as_deref().is_none_or(|s| s == "ide") {
            rows_with_conversation(&ide, &cursor.query)?
        } else {
            Vec::new()
        };
        for (_, row) in &mut migrated {
            row.identity.native_session_id = format!("ide:{}", row.identity.native_session_id);
            row.source_name = Some("Antigravity IDE".into());
            row.source_id = Some("ide".into());
        }
        found.extend(migrated);
        if cursor.source.as_deref().is_none_or(|s| s == "server") {
            found.extend(server_rows(&server, &cursor.query)?);
        }
        if found.len() > MAX_ROWS {
            return Err("Antigravity history exceeds the 10000-row catalog limit".into());
        }
        paginate(found, cursor)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// A store's conversations: the catalog's rows whose conversation file is
/// still there. A deleted conversation stays in the catalog, and the CLI writes
/// such rows back into it, while its own `/resume` lists only conversations
/// with a file (66 of the 68 rows of one person's CLI store).
fn rows_with_conversation(path: &Path, query: &str) -> Result<Vec<DatedSummary>, String> {
    let mut rows = catalog_rows(path, query)?;
    rows.retain(|(_, row)| {
        transcript::conversation_path(path, &row.identity.native_session_id)
            .is_ok_and(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
    });
    Ok(rows)
}

fn server_rows(path: &Path, query: &str) -> Result<Vec<DatedSummary>, String> {
    let mut rows = rows_with_conversation(path, query)?;
    for (_, row) in &mut rows {
        row.identity.transport = SessionTransport::AntigravityServer;
        row.source_name = Some("Antigravity server".into());
        row.source_id = Some("server".into());
    }
    Ok(rows)
}

pub(super) fn offers() -> Vec<NativeHistorySourceOffer> {
    [
        ("cli", "Antigravity CLI"),
        ("server", "Antigravity server"),
        ("desktop", "Antigravity desktop"),
        ("ide", "Antigravity IDE"),
    ]
    .into_iter()
    .map(|(id, name)| store_offer(id, name))
    .collect()
}

/// The desktop app's store in this service's own home, offered where the
/// host names another as the desktop store; read and copied as that one is.
pub(super) fn remote_offer() -> NativeHistorySourceOffer {
    store_offer(REMOTE, "Antigravity desktop, connected here")
}

fn store_offer(id: &str, name: &str) -> NativeHistorySourceOffer {
    let server = id == "server";
    NativeHistorySourceOffer {
        id: id.into(),
        name: name.into(),
        resume: server,
        copy_to_continue: !server,
        import_read_only: !server,
        deletion: server.then(|| NativeHistoryDeletionOffer {
            operation: NativeHistoryRemovalKind::Delete,
            reversible: false,
            requires_native_clients_closed: false,
            requires_closed_here: true,
            description: "Delete this server conversation, its subagents and artifacts through Synchord's server; a saved Synchord record remains read-only".into(),
        }),
        deletion_unavailable_reason: (!server)
            .then(|| super::removal::ANTIGRAVITY_UNAVAILABLE.into()),
        hidden_deletion: None,
    }
}

pub(crate) async fn removal_tree(id: &str) -> Result<Vec<String>, String> {
    let id = id.to_owned();
    let path = home()?.join(".gemini/antigravity-synchord/conversation_summaries.db");
    tokio::task::spawn_blocking(move || {
        let Some(connection) = open_store(&path)? else { return Ok(vec![id]) };
        let mut statement = connection.prepare("SELECT conversation_id, parent_conversation_id FROM conversation_summaries LIMIT 10001").map_err(database_error)?;
        let rows = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(database_error)?
            .collect::<Result<Vec<_>, _>>().map_err(database_error)?;
        if rows.len() > MAX_ROWS { return Err("Antigravity history exceeds the catalog limit".into()) }
        let mut tree = vec![id];
        let mut at = 0;
        while at < tree.len() {
            let children = rows.iter().filter(|(_, parent)| parent == &tree[at]).map(|(id, _)| id.clone()).collect::<Vec<_>>();
            for child in children {
                if !tree.contains(&child) && transcript::conversation_path(&path, &child).is_ok_and(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file())) { tree.push(child); }
            }
            at += 1;
        }
        Ok(tree)
    }).await.map_err(|e| e.to_string())?
}

/// A legacy native fork can still share its parent's project. It is an
/// independent root and must survive deletion of the selected tree.
pub(crate) async fn other_project_roots(id: &str, owned: &[String]) -> Result<bool, String> {
    let id = id.to_owned();
    let owned = owned.to_vec();
    let path = home()?.join(".gemini/antigravity-synchord/conversation_summaries.db");
    tokio::task::spawn_blocking(move || {
        let Some(connection) = open_store(&path)? else { return Ok(false) };
        let mut statement = connection.prepare("SELECT conversation_id, raw_summary FROM conversation_summaries WHERE project_id=?1 AND COALESCE(parent_conversation_id,'')='' LIMIT 10001").map_err(database_error)?;
        let rows = statement.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<Vec<u8>>>(1)?))).map_err(database_error)?.collect::<Result<Vec<_>,_>>().map_err(database_error)?;
        if rows.len() > MAX_ROWS { return Err("Antigravity history exceeds the catalog limit".into()) }
        Ok(rows.iter().any(|(id, raw_summary)| {
            !raw_summary_side_info(raw_summary.as_deref()).0
                && !owned.contains(id)
                && transcript::conversation_path(&path, id)
                    .is_ok_and(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
        }))
    }).await.map_err(|e| e.to_string())?
}

/// Read one exact identity again when preview or Continue is requested.
fn summary_record_blocking(
    path: &Path,
    identity: &NativeSessionIdentity,
) -> Result<(NativeSessionSummary, Option<usize>), String> {
    let missing = "Antigravity no longer lists this conversation; refresh its history";
    let connection = open_store(path)?.ok_or(missing)?;
    let mut statement = connection
        .prepare(&format!(
            "{SELECT_SUMMARY} WHERE conversation_id = ?1 AND COALESCE(parent_conversation_id, '') = '' AND COALESCE(nesting_depth, 0) = 0"
        ))
        .map_err(database_error)?;
    let mut rows = statement
        .query([&identity.native_session_id])
        .map_err(database_error)?;
    let row = rows.next().map_err(database_error)?.ok_or(missing)?;
    let raw_summary = row.get::<_, Option<Vec<u8>>>(9).map_err(database_error)?;
    if raw_summary_side_info(raw_summary.as_deref()).0 {
        return Err(missing.into());
    }
    let (_, summary) = project_summary(row, "")?.ok_or(missing)?;
    if summary.identity != *identity {
        return Err("Antigravity returned a different conversation identity".into());
    }
    let steps = row
        .get::<_, i64>(8)
        .ok()
        .and_then(|count| usize::try_from(count).ok());
    Ok((summary, steps))
}

#[cfg(test)]
fn summary_blocking(
    path: &Path,
    identity: &NativeSessionIdentity,
) -> Result<NativeSessionSummary, String> {
    summary_record_blocking(path, identity).map(|(summary, _)| summary)
}

#[cfg(test)]
#[path = "antigravity_tests.rs"]
mod tests;
