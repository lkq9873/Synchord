//! Foreign SQLite schemas are inspected on disposable file snapshots only.
//! Display items cannot substitute for a missing model-context rollout.
use super::*;
use rusqlite::{Connection, OpenFlags, limits::Limit};
use std::time::{Duration, Instant, SystemTime};

pub(super) const NO_CONTEXT: &str = "This desktop entry retains display history but its original rollout/model context is missing; it can be previewed, but cannot be copied for continuation";
struct Snapshot(PathBuf);
impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn stamp(path: &Path) -> Result<Option<(u64, SystemTime)>, String> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
        Ok(m) if !m.is_file() => {
            Err("Desktop indexed history must be regular files, not links".into())
        }
        Ok(m) => Ok(Some((m.len(), m.modified().map_err(|e| e.to_string())?))),
    }
}
fn open(source: &Path, name: &str, cache: &Path) -> Result<Option<(Snapshot, Connection)>, String> {
    let db = source.join(name);
    let wal = source.join(format!("{name}-wal"));
    let before = [stamp(&db)?, stamp(&wal)?];
    if before[0].is_none() {
        return Ok(None);
    }
    let guard = Snapshot(
        cache
            .join("native-history-index")
            .join(uuid::Uuid::new_v4().to_string()),
    );
    fs::create_dir_all(&guard.0).map_err(|e| e.to_string())?;
    super::copy_new(&db, &guard.0.join(name))?;
    if before[1].is_some() {
        super::copy_new(&wal, &guard.0.join(format!("{name}-wal")))?;
    }
    if before != [stamp(&db)?, stamp(&wal)?] {
        return Err("Desktop indexed history changed while its snapshot was copied; retry".into());
    }
    let connection = Connection::open_with_flags(
        guard.0.join(name),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| e.to_string())?;
    connection
        .execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")
        .map_err(|e| e.to_string())?;
    connection
        .busy_timeout(Duration::from_millis(250))
        .map_err(|e| e.to_string())?;
    connection
        .set_limit(Limit::SQLITE_LIMIT_LENGTH, 8 * 1024 * 1024)
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(5);
    connection
        .progress_handler(1000, Some(move || Instant::now() > deadline))
        .map_err(|e| e.to_string())?;
    let integrity: String = connection
        .query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if integrity != "ok" {
        return Err("Desktop indexed history snapshot failed its integrity check".into());
    }
    Ok(Some((guard, connection)))
}
pub(super) fn catalog(source: &Path, cache: &Path) -> Result<Vec<Record>, String> {
    let Some((_snapshot, connection)) = open(source, "state_5.sqlite", cache)? else {
        return Ok(Vec::new());
    };
    let mut statement = connection
        .prepare("SELECT id,title,cwd,updated_at,source,archived FROM threads LIMIT 20001")
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, bool>(5)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    if rows.len() > MAX_ROWS {
        return Err("Desktop indexed history exceeds its catalog limit".into());
    }
    Ok(rows
        .into_iter()
        .filter_map(|(id, title, cwd, updated, source, archived)| {
            if !uuid::Uuid::parse_str(&id).is_ok_and(|u| u.to_string() == id) {
                return None;
            }
            let timestamp = chrono::DateTime::from_timestamp(updated, 0);
            let modified = timestamp
                .map(SystemTime::from)
                .unwrap_or(SystemTime::UNIX_EPOCH);
            let kind = serde_json::from_str::<Value>(&source).unwrap_or(Value::String(source));
            Some(Record {
                path: PathBuf::new(),
                modified,
                meta: json!({"id":id,"source":kind,"indexOnly":true}),
                summary: NativeSessionSummary {
                    identity: NativeSessionIdentity {
                        agent: AgentKind::Codex,
                        transport: SessionTransport::Native,
                        native_session_id: format!("desktop:{id}"),
                    },
                    title: title.chars().take(256).collect(),
                    workspace_path: None,
                    source_workspace_path: Some(cwd),
                    updated_at: timestamp.map(|t| t.to_rfc3339()),
                    model: None,
                    busy: false,
                    imported_session_id: None,
                    snippet: None,
                    source_name: Some("Codex desktop".into()),
                    source_id: Some("desktop".into()),
                    archived,
                    copy_to_continue_unavailable_reason: Some(NO_CONTEXT.into()),
                    hidden_reason: None,
                },
            })
        })
        .collect::<Vec<_>>())
}
pub(super) fn read(
    source: &Path,
    cache: &Path,
    summary: NativeSessionSummary,
) -> Result<ReadNativeSessionResponse, String> {
    let id = super::raw_id(&summary.identity)?;
    let Some((_snapshot, connection)) = open(source, "thread_history_1.sqlite", cache)? else {
        return Err("Desktop display history index is unavailable".into());
    };
    let mut statement=connection.prepare("SELECT turn_id,item_json FROM thread_items WHERE thread_id=?1 ORDER BY rollout_ordinal DESC LIMIT 4097").map_err(|e|e.to_string())?;
    let rows = statement
        .query_map([id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let mut cut = rows.len() > 4096;
    let mut bytes = 0;
    let mut ids = Vec::new();
    let mut groups = std::collections::HashMap::<String, Vec<Value>>::new();
    for (turn, item) in rows.into_iter().take(4096) {
        if bytes >= 4 * 1024 * 1024 {
            cut = true;
            break;
        }
        bytes += item.len();
        let item: Value = serde_json::from_str(&item).map_err(|e| e.to_string())?;
        if !groups.contains_key(&turn) {
            ids.push(turn.clone());
        }
        groups.entry(turn).or_default().push(item);
    }
    if ids.is_empty() {
        return Err("This desktop entry has no retained display items".into());
    }
    let mut turns = Vec::new();
    for id in ids.into_iter().rev() {
        let status: String = connection
            .query_row(
                "SELECT status FROM thread_turns WHERE thread_id=?1 AND turn_id=?2",
                [super::raw_id(&summary.identity)?, &id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        let mut items = groups.remove(&id).expect("grouped index turn");
        items.reverse();
        turns.push(json!({"id":id,"status":status,"itemsView":"full","items":items}));
    }
    let mut read = super::codex::project(summary, turns, cut)?;
    read.notes.push(NO_CONTEXT.into());
    Ok(read)
}
