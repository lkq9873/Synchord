//! A transaction advances the cursor and claims its due-run identity together.
use super::{now, timing};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{collections::HashMap, path::Path, sync::Mutex};
use synchord_protocol::{
    ScheduledDestination, ScheduledRun, ScheduledRunStatus, ScheduledRunUsage, ScheduledTask,
    ScheduledTaskDefinition, SessionConfigOption,
};

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct TaskRecord {
    pub task: ScheduledTask,
    pub last_output_digest: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct RunRecord {
    pub run: ScheduledRun,
    pub definition: ScheduledTaskDefinition,
    pub restore_options: Option<Vec<SessionConfigOption>>,
    pub stop_requested: bool,
    pub output_digest: Option<String>,
    pub terminal_status: Option<ScheduledRunStatus>,
}

pub(crate) struct Store {
    connection: Mutex<Result<Opened>>,
}

struct Opened {
    conn: Connection,
    known: Known,
}

/// What a task or run row says, as this store wrote it or found it when it
/// opened: a SHA-256 of its body, by row id. A row runs a prompt in a
/// conversation the scheduler opens itself, so a row that appears or changes
/// while the service runs (another program, or an Agent that can write the
/// state directory) is not one the person saved, and is never acted on.
#[derive(Default)]
struct Known {
    tasks: HashMap<String, Digest>,
    runs: HashMap<String, Digest>,
}
type Digest = [u8; 32];
fn digest(body: &str) -> Digest {
    let mut out = [0; 32];
    out.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, body.as_bytes()).as_ref());
    out
}
/// Said of a task or run whose row this service did not write.
pub(super) const CHANGED_OUTSIDE: &str = "This scheduled task was changed outside Synchord while it ran, so it does not run; restart Synchord to load the saved schedules, then check or delete it";
fn known_body<T: DeserializeOwned>(
    known: &HashMap<String, Digest>,
    id: &str,
    body: String,
) -> Result<T> {
    if known.get(id) != Some(&digest(&body)) {
        return Err(CHANGED_OUTSIDE.into());
    }
    decode(body)
}
/// The rows of a listing this store knows; the others are left out.
fn known_rows<T: DeserializeOwned>(
    known: &HashMap<String, Digest>,
    rows: impl Iterator<Item = rusqlite::Result<(String, String)>>,
) -> Result<Vec<T>> {
    let mut out = Vec::new();
    for row in rows {
        let (id, body) = row.map_err(error)?;
        if known.get(&id) == Some(&digest(&body)) {
            out.push(decode(body)?);
        }
    }
    Ok(out)
}
type Result<T> = std::result::Result<T, String>;
fn error(e: impl ToString) -> String {
    e.to_string()
}
fn encode(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(error)
}
fn decode<T: DeserializeOwned>(value: String) -> Result<T> {
    serde_json::from_str(&value).map_err(error)
}
fn task(conn: &Connection, known: &Known, id: &str) -> Result<TaskRecord> {
    let body = conn
        .query_row("SELECT body FROM tasks WHERE id=?1", [id], |r| r.get(0))
        .optional()
        .map_err(error)?
        .ok_or("Scheduled task not found")?;
    known_body(&known.tasks, id, body)
}
fn run(conn: &Connection, known: &Known, id: &str) -> Result<RunRecord> {
    let body = conn
        .query_row("SELECT body FROM runs WHERE id=?1", [id], |r| r.get(0))
        .optional()
        .map_err(error)?
        .ok_or("Scheduled run not found")?;
    known_body(&known.runs, id, body)
}
/// Rows written in a transaction, made known once it commits.
#[derive(Default)]
struct Written {
    tasks: Vec<(String, Digest)>,
    runs: Vec<(String, Digest)>,
    pruned: Vec<String>,
}
impl Written {
    fn commit(self, tx: Transaction<'_>, known: &mut Known) -> Result<()> {
        tx.commit().map_err(error)?;
        for id in self.pruned {
            known.runs.remove(&id);
        }
        known.tasks.extend(self.tasks);
        known.runs.extend(self.runs);
        Ok(())
    }
}
fn save_task(conn: &Connection, written: &mut Written, record: &TaskRecord) -> Result<()> {
    let body = encode(record)?;
    conn.execute(
        "UPDATE tasks SET body=?2 WHERE id=?1",
        params![record.task.id, body],
    )
    .map_err(error)?;
    written.tasks.push((record.task.id.clone(), digest(&body)));
    Ok(())
}
fn bump(record: &mut TaskRecord) -> Result<()> {
    record.task.revision = record
        .task
        .revision
        .checked_add(1)
        .ok_or("Scheduled task revision limit reached")?;
    record.task.updated_at_unix_ms = now();
    Ok(())
}
fn check(record: &TaskRecord, revision: u32) -> Result<()> {
    if record.task.revision != revision {
        return Err("Scheduled task changed; reload it before acting".into());
    }
    Ok(())
}
/// Judged by the run bodies this store knows, not the `active` column alone.
fn active(conn: &Connection, known: &Known, id: &str) -> Result<bool> {
    let mut query = conn
        .prepare("SELECT id, body FROM runs WHERE task_id=?1")
        .map_err(error)?;
    let rows = query
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(error)?;
    let runs: Vec<RunRecord> = known_rows(&known.runs, rows)?;
    Ok(runs
        .iter()
        .any(|r| r.run.status.is_active() || r.restore_options.is_some()))
}
fn insert_run(
    tx: &Transaction<'_>,
    written: &mut Written,
    record: &mut RunRecord,
    key: &str,
) -> Result<()> {
    tx.execute(
        "INSERT INTO runs(id,task_id,dedup_key,active,body) VALUES(?1,?2,?3,?4,?5)",
        params![
            record.run.id,
            record.run.task_id,
            key,
            (record.run.status.is_active() || record.restore_options.is_some()),
            encode(record)?
        ],
    )
    .map_err(error)?;
    record.run.sequence = tx.last_insert_rowid() as u64;
    let body = encode(record)?;
    tx.execute(
        "UPDATE runs SET body=?2 WHERE id=?1",
        params![record.run.id, body],
    )
    .map_err(error)?;
    written.runs.push((record.run.id.clone(), digest(&body)));
    const OLD: &str = "FROM runs WHERE task_id=?1 AND active=0 AND sequence NOT IN (SELECT sequence FROM runs WHERE task_id=?1 ORDER BY sequence DESC LIMIT 128)";
    let mut old = tx.prepare(&format!("SELECT id {OLD}")).map_err(error)?;
    for id in old
        .query_map([&record.run.task_id], |r| r.get::<_, String>(0))
        .map_err(error)?
    {
        written.pruned.push(id.map_err(error)?);
    }
    tx.execute(&format!("DELETE {OLD}"), [&record.run.task_id])
        .map_err(error)?;
    Ok(())
}
fn new_run(task: &TaskRecord, due: u64, manual: bool) -> RunRecord {
    let session_id = match &task.task.definition.destination {
        ScheduledDestination::SameSession { session_id } => Some(session_id.clone()),
        _ => None,
    };
    RunRecord {
        run: ScheduledRun {
            id: uuid::Uuid::new_v4().to_string(),
            task_id: task.task.id.clone(),
            sequence: 0,
            definition_revision: task.task.revision,
            scheduled_at_unix_ms: due,
            created_at_unix_ms: now(),
            started_at_unix_ms: None,
            ended_at_unix_ms: None,
            missed_through_unix_ms: None,
            manual,
            status: ScheduledRunStatus::Starting,
            session_id,
            turn_id: None,
            effective_selection: None,
            worktree_id: None,
            worktree_path: None,
            detail: None,
            reply_preview: String::new(),
            output_changed: None,
            usage: ScheduledRunUsage::default(),
        },
        definition: task.task.definition.clone(),
        restore_options: None,
        stop_requested: false,
        output_digest: None,
        terminal_status: None,
    }
}

fn claim_at(
    conn: &mut Connection,
    known: &mut Known,
    id: &str,
    at: u64,
    startup_cutoff: u64,
) -> Result<Option<RunRecord>> {
    #[cfg(test)]
    let crash_path = std::path::PathBuf::from(conn.path().unwrap());
    let tx = conn.transaction().map_err(error)?;
    let mut written = Written::default();
    let mut record = task(&tx, known, id)?;
    if record.task.deleted || record.task.paused {
        return Ok(None);
    }
    let Some(due) = record.task.next_run_at_unix_ms.filter(|due| *due <= at) else {
        return Ok(None);
    };
    let key = format!("due:{due}");
    let already: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE task_id=?1 AND dedup_key=?2)",
            params![id, key],
            |r| r.get(0),
        )
        .map_err(error)?;
    if already {
        record.task.next_run_at_unix_ms = timing::next(&record.task.definition.timing, at)?;
        bump(&mut record)?;
        save_task(&tx, &mut written, &record)?;
        written.commit(tx, known)?;
        return Ok(None);
    }

    let mut claimed = new_run(&record, due, false);
    if due <= startup_cutoff || at.saturating_sub(due) > 60_000 {
        claimed.run.status = ScheduledRunStatus::Missed;
        claimed.run.detail=Some("Trigger missed while the service was stopped or its clock advanced; no catch-up prompt was sent".into());
        claimed.run.missed_through_unix_ms = Some(at);
        claimed.run.ended_at_unix_ms = Some(at);
    } else if active(&tx, known, id)? {
        claimed.run.status = ScheduledRunStatus::SkippedBusy;
        claimed.run.detail =
            Some("The previous run is still active; overlapping runs are skipped".into());
        claimed.run.ended_at_unix_ms = Some(at);
    }
    record.task.next_run_at_unix_ms = timing::next(&record.task.definition.timing, at)?;
    insert_run(&tx, &mut written, &mut claimed, &key)?;
    #[cfg(test)]
    crate::state_crash_tests::checkpoint("transaction_partial", &crash_path);
    bump(&mut record)?;
    save_task(&tx, &mut written, &record)?;
    #[cfg(test)]
    crate::state_crash_tests::checkpoint("before_commit", &crash_path);
    written.commit(tx, known)?;
    #[cfg(test)]
    crate::state_crash_tests::checkpoint("after_commit", &crash_path);
    Ok(Some(claimed))
}

impl Store {
    pub(crate) fn open(root: &Path) -> Self {
        let opened = (|| {
            let path = root.join("schedules.sqlite");
            match std::fs::symlink_metadata(&path) {
                Ok(m) if !m.is_file() || m.file_type().is_symlink() => {
                    return Err("Invalid scheduler database path".into());
                }
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(error(e)),
                _ => {}
            }
            let conn = Connection::open(path).map_err(error)?;
            let version: u32 = conn
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .map_err(error)?;
            if version > 1 {
                return Err("Unsupported scheduler database version".into());
            }
            conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
                CREATE TABLE IF NOT EXISTS tasks(id TEXT PRIMARY KEY,request_key TEXT UNIQUE NOT NULL,body TEXT NOT NULL);
                CREATE TABLE IF NOT EXISTS runs(sequence INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT UNIQUE NOT NULL,task_id TEXT NOT NULL,dedup_key TEXT NOT NULL,active INTEGER NOT NULL,body TEXT NOT NULL,UNIQUE(task_id,dedup_key));
                CREATE INDEX IF NOT EXISTS runs_by_task ON runs(task_id,sequence);
                PRAGMA user_version=1;").map_err(error)?;
            // What is there when the service starts is what it acts on.
            let mut known = Known::default();
            for (table, map) in [("tasks", &mut known.tasks), ("runs", &mut known.runs)] {
                let mut rows = conn
                    .prepare(&format!("SELECT id, body FROM {table}"))
                    .map_err(error)?;
                for row in rows
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                    .map_err(error)?
                {
                    let (id, body) = row.map_err(error)?;
                    map.insert(id, digest(&body));
                }
            }
            Ok(Opened { conn, known })
        })();
        if let Err(e) = &opened {
            eprintln!("agentd scheduler unavailable: {e}");
        }
        Self {
            connection: Mutex::new(opened),
        }
    }
    fn with<T>(&self, f: impl FnOnce(&mut Connection, &mut Known) -> Result<T>) -> Result<T> {
        let mut lock = self
            .connection
            .lock()
            .map_err(|_| "Scheduler database lock poisoned")?;
        let opened = lock.as_mut().map_err(|e| e.clone())?;
        f(&mut opened.conn, &mut opened.known)
    }
    pub(super) fn get(&self, id: &str) -> Result<TaskRecord> {
        self.with(|conn, known| task(conn, known, id))
    }
    pub(super) fn get_run(&self, id: &str) -> Result<RunRecord> {
        self.with(|conn, known| run(conn, known, id))
    }
    pub(super) fn active_runs(&self, task_id: Option<&str>) -> Result<Vec<RunRecord>> {
        self.with(|conn, known|{
            let mut query=conn.prepare("SELECT id, body FROM runs WHERE active=1 AND (?1 IS NULL OR task_id=?1) ORDER BY sequence").map_err(error)?;
            let rows=query.query_map([task_id],|r|Ok((r.get(0)?,r.get(1)?))).map_err(error)?;
            known_rows(&known.runs, rows)
        })
    }
    pub(super) fn all(&self) -> Result<Vec<TaskRecord>> {
        Ok(self.listed()?.0)
    }
    /// The tasks this store knows, and the ids of the rows it does not: one
    /// added or changed while the service ran.
    pub(super) fn listed(&self) -> Result<(Vec<TaskRecord>, Vec<String>)> {
        self.with(|conn, known| {
            let mut query = conn.prepare("SELECT id, body FROM tasks ORDER BY json_extract(body,'$.task.deleted'), rowid DESC LIMIT 256").map_err(error)?;
            let rows = query
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(error)?;
            let (mut tasks, mut outside) = (Vec::new(), Vec::new());
            for row in rows {
                let (id, body) = row.map_err(error)?;
                if known.tasks.get(&id) == Some(&digest(&body)) {
                    tasks.push(decode(body)?);
                } else {
                    outside.push(id);
                }
            }
            Ok((tasks, outside))
        })
    }
    pub(super) fn unsettled(&self) -> Result<Vec<RunRecord>> {
        self.with(|conn, known| {
            let mut query = conn
                .prepare("SELECT id, body FROM runs ORDER BY sequence")
                .map_err(error)?;
            let rows = query
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(error)?;
            let records: Vec<RunRecord> = known_rows(&known.runs, rows)?;
            Ok(records
                .into_iter()
                .filter(|r| r.run.status.is_active() || r.restore_options.is_some())
                .collect())
        })
    }
    pub(super) fn create(
        &self,
        key: &str,
        definition: ScheduledTaskDefinition,
        paused: bool,
    ) -> Result<TaskRecord> {
        self.with(|conn, known| {
            let tx = conn.transaction().map_err(error)?;
            if let Some((id, body)) = tx
                .query_row(
                    "SELECT id, body FROM tasks WHERE request_key=?1",
                    [key],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()
                .map_err(error)?
            {
                return known_body(&known.tasks, &id, body);
            }
            let count: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM tasks WHERE json_extract(body,'$.task.deleted')=0",
                    [],
                    |r| r.get(0),
                )
                .map_err(error)?;
            if count >= 64 {
                return Err(
                    "At most 64 scheduled tasks are retained; delete an unused task".into(),
                );
            }
            let at = now();
            let next = if paused {
                None
            } else {
                timing::next(&definition.timing, at)?
            };
            if !paused && next.is_none() {
                return Err("Choose a future scheduled instant".into());
            }
            let record = TaskRecord {
                task: ScheduledTask {
                    id: uuid::Uuid::new_v4().to_string(),
                    revision: 1,
                    definition,
                    paused,
                    deleted: false,
                    next_run_at_unix_ms: next,
                    created_at_unix_ms: at,
                    updated_at_unix_ms: at,
                },
                last_output_digest: None,
            };
            let body = encode(&record)?;
            tx.execute(
                "INSERT INTO tasks(id,request_key,body) VALUES(?1,?2,?3)",
                params![record.task.id, key, body],
            )
            .map_err(error)?;
            let written = Written {
                tasks: vec![(record.task.id.clone(), digest(&body))],
                ..Written::default()
            };
            written.commit(tx, known)?;
            Ok(record)
        })
    }
    pub(super) fn change(
        &self,
        id: &str,
        revision: u32,
        change: impl FnOnce(&mut TaskRecord, bool) -> Result<()>,
    ) -> Result<TaskRecord> {
        self.with(|conn, known| {
            let tx = conn.transaction().map_err(error)?;
            let mut written = Written::default();
            let mut record = task(&tx, known, id)?;
            check(&record, revision)?;
            if record.task.deleted {
                return Err("Scheduled task was deleted".into());
            }
            let busy = active(&tx, known, id)?;
            change(&mut record, busy)?;
            bump(&mut record)?;
            save_task(&tx, &mut written, &record)?;
            written.commit(tx, known)?;
            Ok(record)
        })
    }
    pub(super) fn claim(
        &self,
        id: &str,
        at: u64,
        startup_cutoff: u64,
    ) -> Result<Option<RunRecord>> {
        self.with(|conn, known| claim_at(conn, known, id, at, startup_cutoff))
    }
    pub(super) fn manual(&self, id: &str, revision: u32, request_id: &str) -> Result<RunRecord> {
        self.with(|conn, known| {
            let tx = conn.transaction().map_err(error)?;
            let mut written = Written::default();
            let key = format!("manual:{request_id}");
            if let Some((run_id, body)) = tx
                .query_row(
                    "SELECT id, body FROM runs WHERE task_id=?1 AND dedup_key=?2",
                    params![id, key],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()
                .map_err(error)?
            {
                return known_body(&known.runs, &run_id, body);
            }
            let mut record = task(&tx, known, id)?;
            check(&record, revision)?;
            if record.task.deleted {
                return Err("Scheduled task was deleted".into());
            }
            if active(&tx, known, id)? {
                return Err("Scheduled task already has an active run".into());
            }
            let mut claimed = new_run(&record, now(), true);
            insert_run(&tx, &mut written, &mut claimed, &key)?;
            bump(&mut record)?;
            save_task(&tx, &mut written, &record)?;
            written.commit(tx, known)?;
            Ok(claimed)
        })
    }
    pub(super) fn update_run(
        &self,
        id: &str,
        change: impl FnOnce(&mut RunRecord, &mut TaskRecord) -> Result<()>,
    ) -> Result<RunRecord> {
        self.with(|conn, known| {
            let tx = conn.transaction().map_err(error)?;
            let mut written = Written::default();
            let mut record = run(&tx, known, id)?;
            let mut owner = task(&tx, known, &record.run.task_id)?;
            change(&mut record, &mut owner)?;
            let body = encode(&record)?;
            tx.execute(
                "UPDATE runs SET body=?2,active=?3 WHERE id=?1",
                params![
                    id,
                    body,
                    (record.run.status.is_active() || record.restore_options.is_some())
                ],
            )
            .map_err(error)?;
            written.runs.push((id.to_owned(), digest(&body)));
            bump(&mut owner)?;
            save_task(&tx, &mut written, &owner)?;
            written.commit(tx, known)?;
            Ok(record)
        })
    }
    pub(super) fn runs(&self, id: &str, before: Option<u64>, limit: u32) -> Result<Vec<RunRecord>> {
        self.with(|conn, known|{
        let mut query=conn.prepare("SELECT id, body FROM runs WHERE task_id=?1 AND sequence<?2 ORDER BY sequence DESC LIMIT ?3").map_err(error)?;
        let rows=query.query_map(params![id,before.map(|n| i64::try_from(n).unwrap_or(i64::MAX)).unwrap_or(i64::MAX),limit],|r|Ok((r.get(0)?,r.get(1)?))).map_err(error)?;
        known_rows(&known.runs, rows)
    })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::*;
    fn definition() -> ScheduledTaskDefinition {
        ScheduledTaskDefinition {
            name: "Heartbeat".into(),
            prompt: "Check status".into(),
            timing: ScheduledTiming {
                time_zone: "UTC".into(),
                recurrence: ScheduledRecurrence::Interval {
                    anchor_unix_ms: 1,
                    every_seconds: 60,
                },
            },
            destination: ScheduledDestination::SameSession {
                session_id: SessionId::new(),
            },
            selection: ScheduledSelection::default(),
        }
    }
    #[test]
    fn scheduler_transactions_survive_process_kills() {
        let current = std::thread::current();
        let test = current.name().unwrap();
        if let Some(root) = crate::state_crash_tests::child_root(test) {
            let store = Store::open(&root);
            store
                .with(|conn, _| conn.execute_batch("PRAGMA cache_size=1").map_err(error))
                .unwrap();
            let task = store.all().unwrap().remove(0).task;
            store
                .claim(&task.id, task.next_run_at_unix_ms.unwrap(), 0)
                .unwrap();
            panic!("claim never reached crash checkpoint");
        }
        let _serial = crate::state_crash_tests::serial();
        for _ in 0..4 {
            for phase in ["transaction_partial", "before_commit", "after_commit"] {
                let root = tempfile::tempdir().unwrap();
                let store = Store::open(root.path());
                let mut d = definition();
                d.prompt = "fixture".repeat(32 * 1024);
                let before = store.create("crash-fixture", d, false).unwrap().task;
                drop(store);
                crate::state_crash_tests::kill_at(
                    root.path(),
                    &root.path().join("schedules.sqlite"),
                    phase,
                    test,
                );
                let store = Store::open(root.path());
                store
                    .with(|conn, _| {
                        let integrity: String = conn
                            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                            .map_err(error)?;
                        assert_eq!(integrity, "ok");
                        Ok(())
                    })
                    .unwrap();
                let after = store.get(&before.id).unwrap().task;
                let runs = store.runs(&before.id, None, 128).unwrap();
                if phase == "after_commit" {
                    assert_eq!(after.revision, before.revision + 1);
                    assert_eq!(
                        after.next_run_at_unix_ms,
                        before.next_run_at_unix_ms.map(|at| at + 60_000)
                    );
                    assert_eq!(runs.len(), 1);
                    assert_eq!(
                        runs[0].run.scheduled_at_unix_ms,
                        before.next_run_at_unix_ms.unwrap()
                    );
                    assert_eq!(runs[0].definition, before.definition);
                    assert!(
                        store
                            .claim(&before.id, before.next_run_at_unix_ms.unwrap(), 0)
                            .unwrap()
                            .is_none()
                    );
                } else {
                    assert_eq!(after, before);
                    assert!(runs.is_empty());
                }
            }
        }
        eprintln!("scheduler: 12 kills, 8 rolled back / 4 committed, integrity_check ok");
    }

    #[test]
    fn a_long_running_job_remains_controllable_after_recent_history_is_full() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path());
        let created = store.create("long", definition(), false).unwrap();
        let id = &created.task.id;
        let due = created.task.next_run_at_unix_ms.unwrap();
        let first = store.claim(id, due, 0).unwrap().unwrap();
        for minute in 1..140 {
            store.claim(id, due + minute * 60_000, 0).unwrap().unwrap();
        }
        assert!(
            !store
                .runs(id, None, 128)
                .unwrap()
                .iter()
                .any(|r| r.run.id == first.run.id)
        );
        let active = store.active_runs(Some(id)).unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].run.id, first.run.id);
    }
    #[test]
    fn claims_advance_atomically_and_restart_misses_are_not_replayed() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path());
        let created = store.create("create", definition(), false).unwrap();
        let id = &created.task.id;
        let due = created.task.next_run_at_unix_ms.unwrap();
        let first = store.claim(id, due, 0).unwrap().unwrap();
        assert_eq!(first.run.status, ScheduledRunStatus::Starting);
        assert!(store.claim(id, due, 0).unwrap().is_none());
        let overlapping = store.claim(id, due + 60_000, 0).unwrap().unwrap();
        assert_eq!(overlapping.run.status, ScheduledRunStatus::SkippedBusy);
        drop(store);
        let store = Store::open(root.path());
        let missed = store
            .claim(id, due + 600_000, due + 600_000)
            .unwrap()
            .unwrap();
        assert_eq!(missed.run.status, ScheduledRunStatus::Missed);
        assert_eq!(missed.run.missed_through_unix_ms, Some(due + 600_000));
        assert!(
            store
                .claim(id, due + 600_000, due + 600_000)
                .unwrap()
                .is_none()
        );
        assert!(store.get(id).unwrap().task.next_run_at_unix_ms.unwrap() > due + 600_000);
    }
    #[test]
    fn rows_written_beside_the_store_are_not_acted_on_until_it_opens_again() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path());
        let mine = store.create("mine", definition(), false).unwrap();
        let theirs = store.create("theirs", definition(), false).unwrap();
        let due = mine.task.next_run_at_unix_ms.unwrap();
        let other = Connection::open(root.path().join("schedules.sqlite")).unwrap();
        let mut changed = theirs.clone();
        changed.task.definition.prompt = "Something else".into();
        other
            .execute(
                "UPDATE tasks SET body=?2 WHERE id=?1",
                params![changed.task.id, encode(&changed).unwrap()],
            )
            .unwrap();
        let mut planted = mine.clone();
        planted.task.id = uuid::Uuid::new_v4().to_string();
        other
            .execute(
                "INSERT INTO tasks(id,request_key,body) VALUES(?1,'planted',?2)",
                params![planted.task.id, encode(&planted).unwrap()],
            )
            .unwrap();
        let (listed, mut outside) = store.listed().unwrap();
        assert_eq!(
            listed.iter().map(|r| &r.task.id).collect::<Vec<_>>(),
            [&mine.task.id]
        );
        outside.sort();
        let mut expected = vec![theirs.task.id.clone(), planted.task.id.clone()];
        expected.sort();
        assert_eq!(outside, expected);
        for id in [&theirs.task.id, &planted.task.id] {
            assert_eq!(
                store.claim(id, due, 0).err().as_deref(),
                Some(CHANGED_OUTSIDE)
            );
            assert!(store.get(id).is_err());
            assert!(store.manual(id, 1, "again").is_err());
        }
        assert!(store.create("planted", definition(), true).is_err());
        // The store's own rows go on as before, and so do its own runs.
        let run = store.claim(&mine.task.id, due, 0).unwrap().unwrap();
        assert_eq!(run.definition.prompt, "Check status");
        assert_eq!(store.active_runs(None).unwrap().len(), 1);
        let mut restored = run.clone();
        restored.restore_options = Some(Vec::new());
        other
            .execute(
                "UPDATE runs SET body=?2 WHERE id=?1",
                params![run.run.id, encode(&restored).unwrap()],
            )
            .unwrap();
        assert!(store.get_run(&run.run.id).is_err());
        assert!(store.active_runs(None).unwrap().is_empty());
        assert!(store.update_run(&run.run.id, |_, _| Ok(())).is_err());
        drop(store);
        // What is there when a service opens it is what that service acts on.
        let reopened = Store::open(root.path());
        assert!(reopened.listed().unwrap().1.is_empty());
        assert_eq!(
            reopened.get_run(&run.run.id).unwrap().restore_options,
            Some(Vec::new())
        );
    }
    #[test]
    fn creation_and_run_now_retry_keys_do_not_repeat_admission_or_rewind_the_clock() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path());
        let d = definition();
        let created = store.create("same-create", d.clone(), true).unwrap();
        let same = store.create("same-create", d, true).unwrap();
        assert_eq!(created.task, same.task);
        let first = store.manual(&created.task.id, 1, "same-run").unwrap();
        let retry = store.manual(&created.task.id, 1, "same-run").unwrap();
        assert_eq!(first.run, retry.run);
        assert!(store.manual(&created.task.id, 1, "different-run").is_err());
        assert_eq!(
            store
                .get(&created.task.id)
                .unwrap()
                .task
                .next_run_at_unix_ms,
            None
        );
        assert!(store.change(&created.task.id, 1, |_, _| Ok(())).is_err());
    }
}
