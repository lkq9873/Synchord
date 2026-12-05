//! A source's names and small blocks of dated calls. Only changed sources are
//! encoded. An append replaces the last partial block and inserts the new ones.
//! gzip checksums also detect damage inside otherwise valid SQLite pages.
use super::{AGENTS, Call, Calls, FileUsage, Policy, SafetyCheck, legacy, lock};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
};
use std::{
    ffi::OsString,
    io::{Read, Write},
};
use synchord_protocol::AgentKind;

const NAME: &str = "usage-ledger.sqlite3";
const BLOCK: usize = 256;
const MAX_PAYLOAD: usize = 64 * 1024 * 1024;
const SCHEMA: &str = "
    PRAGMA user_version = 1;
    CREATE TABLE policies(agent INTEGER PRIMARY KEY, policy BLOB NOT NULL, imported INTEGER NOT NULL);
    CREATE TABLE sources(id INTEGER PRIMARY KEY, agent INTEGER NOT NULL, root BLOB NOT NULL,
        path BLOB NOT NULL, signature INTEGER NOT NULL, deleted INTEGER NOT NULL DEFAULT 0);
    CREATE UNIQUE INDEX live_source ON sources(agent,path) WHERE deleted=0;
    CREATE TABLE blocks(source INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
        seq INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY(source, seq)) WITHOUT ROWID;";

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("damaged token usage ledger")]
    Corrupt,
    #[error("unsupported token usage ledger version {0}")]
    Version(i64),
    #[error("token usage ledger was rebuilt during the scan")]
    Rebuilt,
}

pub(super) type Result<T> = std::result::Result<T, Error>;

fn agent_id(agent: AgentKind) -> i64 {
    match agent {
        AgentKind::Claude => 1,
        AgentKind::Grok => 2,
        AgentKind::Muse => 3,
        AgentKind::Antigravity => 4,
        AgentKind::Codex => unreachable!("account usage has no ledger"),
    }
}

fn pack(value: &impl Serialize) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    if bytes.len() > MAX_PAYLOAD {
        return Err(io::Error::other("usage ledger block exceeds its size limit").into());
    }
    let mut writer = GzEncoder::new(Vec::new(), Compression::fast());
    writer.write_all(&bytes)?;
    Ok(writer.finish()?)
}

fn unpack<T: DeserializeOwned>(data: &[u8]) -> Result<T> {
    // Drain to EOF so that even a damaged footer is checked.
    let mut bytes = Vec::new();
    GzDecoder::new(data)
        .take(MAX_PAYLOAD as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Corrupt)?;
    if bytes.len() > MAX_PAYLOAD {
        return Err(Error::Corrupt);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Corrupt)
}

// Keep ordinary paths short, including on Windows. Serde's native OsString
// representation round-trips paths that cannot be represented as UTF-8.
fn encode_path(path: &Path) -> Vec<u8> {
    if let Some(text) = path.to_str() {
        return text.as_bytes().to_vec();
    }
    let mut bytes = vec![0];
    serde_json::to_writer(&mut bytes, path.as_os_str()).expect("serializing OsStr to a Vec");
    bytes
}

fn decode_path(bytes: Vec<u8>) -> Result<PathBuf> {
    if let Some(rest) = bytes.strip_prefix(&[0]) {
        return serde_json::from_slice::<OsString>(rest)
            .map(Into::into)
            .map_err(|_| Error::Corrupt);
    }
    String::from_utf8(bytes)
        .map(PathBuf::from)
        .map_err(|_| Error::Corrupt)
}

#[derive(Deserialize, Serialize)]
struct Header {
    models: Vec<String>,
    sessions: Vec<String>,
    group: Option<u64>,
    cumulative: bool,
    unsplit: bool,
    checks: Vec<SafetyCheck>,
    fallback_ms: Option<i64>,
    calls: usize,
}

struct Update {
    root: PathBuf,
    path: PathBuf,
    signature: u64,
    blocks: Vec<Vec<u8>>,
}

impl Update {
    fn new(root: &Path, path: &Path, signature: u64, file: FileUsage) -> Result<Self> {
        let header = Header {
            models: file.calls.models.clone(),
            sessions: file.calls.sessions.clone(),
            group: file.group,
            cumulative: file.cumulative,
            unsplit: file.unsplit,
            checks: file.checks.to_vec(),
            fallback_ms: file.fallback_ms,
            calls: file.calls.calls.len(),
        };
        let mut blocks = vec![pack(&header)?];
        for chunk in file.calls.calls.chunks(BLOCK) {
            blocks.push(pack(&chunk)?);
        }
        Ok(Self {
            root: root.to_owned(),
            path: path.to_owned(),
            signature,
            blocks,
        })
    }

    fn write(&self, tx: &Connection, agent: AgentKind) -> Result<()> {
        let id: i64 = tx.prepare(
            "INSERT INTO sources(agent,root,path,signature) VALUES(?1,?2,?3,?4)
             ON CONFLICT(agent,path) WHERE deleted=0 DO UPDATE SET root=excluded.root,signature=excluded.signature RETURNING id"
        )?.query_row(params![agent_id(agent),encode_path(&self.root),encode_path(&self.path),self.signature as i64], |row| row.get(0))?;
        let mut write = tx.prepare(
            "INSERT INTO blocks(source,seq,data) VALUES(?1,?2,?3) ON CONFLICT(source,seq) DO UPDATE
             SET data=excluded.data WHERE blocks.data<>excluded.data",
        )?;
        for (seq, data) in self.blocks.iter().enumerate() {
            write.execute(params![id, seq as i64, data])?;
        }
        tx.execute(
            "DELETE FROM blocks WHERE source=?1 AND seq>=?2",
            params![id, self.blocks.len() as i64],
        )?;
        Ok(())
    }
}

pub(super) struct Inventory {
    generation: u64,
    remaining: BTreeMap<PathBuf, (i64, u64)>,
    archived: Vec<(PathBuf, i64)>,
    archived_paths: HashSet<PathBuf>,
    current: HashSet<PathBuf>,
    updates: Vec<Result<Update>>,
}

impl Inventory {
    pub(super) fn may_overlap_anonymous(&self, path: &Path, incomplete: bool) -> bool {
        self.archived_paths.contains(path) || (incomplete && self.remaining.contains_key(path))
    }

    pub(super) fn observe(&mut self, root: &Path, path: &Path, file: FileUsage) {
        if !self.current.insert(path.to_owned()) {
            return;
        }
        let previous = self.remaining.remove(path);
        if previous.is_none() && file.calls.calls.is_empty() && file.checks.is_empty() {
            return;
        }
        let signature = file.signature();
        if previous.is_none_or(|(_, old)| old != signature) {
            self.updates.push(Update::new(root, path, signature, file));
        }
    }
}

fn missing(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
    }
}

fn read_file(db: &Connection, id: i64, mut read: impl FnMut(FileUsage)) -> Result<()> {
    let mut q = db.prepare("SELECT seq,data FROM blocks WHERE source=?1 ORDER BY seq")?;
    let mut rows = q.query([id])?;
    let first = rows.next()?.ok_or(Error::Corrupt)?;
    if first.get::<_, i64>(0)? != 0 {
        return Err(Error::Corrupt);
    }
    let header: Header = unpack(&first.get::<_, Vec<u8>>(1)?)?;
    let mut calls = Calls {
        models: header.models,
        sessions: header.sessions,
        ..Default::default()
    };
    let mut seq = 0;
    while let Some(row) = rows.next()? {
        seq += 1;
        if row.get::<_, i64>(0)? != seq {
            return Err(Error::Corrupt);
        }
        let block: Vec<Call> = unpack(&row.get::<_, Vec<u8>>(1)?)?;
        if block.len() > BLOCK {
            return Err(Error::Corrupt);
        }
        calls.calls.extend(block);
    }
    if calls.calls.len() != header.calls
        || calls.calls.iter().any(|call| {
            call.model as usize >= calls.models.len()
                || call
                    .session
                    .is_some_and(|index| index as usize >= calls.sessions.len())
        })
    {
        return Err(Error::Corrupt);
    }
    read(FileUsage {
        calls: &calls,
        group: header.group,
        cumulative: header.cumulative,
        unsplit: header.unsplit,
        checks: &header.checks,
        fallback_ms: header.fallback_ms,
        incomplete: false,
    });
    Ok(())
}

#[derive(Default)]
struct Database {
    connection: Option<Connection>,
    generation: u64,
}

pub(super) struct Store {
    root: PathBuf,
    database: Mutex<Database>,
}

fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.set_limit(
        rusqlite::limits::Limit::SQLITE_LIMIT_LENGTH,
        (MAX_PAYLOAD * 2) as i32,
    )?;
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")?;
    Ok(db)
}

fn create(path: &Path, damaged: bool) -> Result<Connection> {
    let mut db = open(path)?;
    db.execute_batch("PRAGMA auto_vacuum=FULL")?;
    let tx = db.transaction()?;
    tx.execute_batch(SCHEMA)?;
    let policy = pack(&Policy {
        damaged,
        ..Default::default()
    })?;
    for agent in AGENTS {
        tx.execute(
            "INSERT INTO policies VALUES(?1,?2,?3)",
            params![agent_id(agent), policy, damaged],
        )?;
    }
    tx.commit()?;
    Ok(db)
}

impl Store {
    pub(super) fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            database: Default::default(),
        }
    }

    fn access<T>(&self, op: impl FnOnce(&mut Connection, u64) -> Result<T>) -> Result<T> {
        let mut database = lock(&self.database);
        let generation = database.generation;
        if database.connection.is_none() {
            let path = self.root.join(NAME);
            let db = if missing(&path)? {
                create(&path, false)?
            } else {
                let db = open(&path)?;
                match db.query_row("PRAGMA user_version", [], |row| row.get(0))? {
                    0_i64 => return Err(Error::Corrupt),
                    1 => {}
                    version => return Err(Error::Version(version)),
                }
                let check: String = db.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
                let tables: i64 = db.query_row("SELECT count(*) FROM sqlite_schema WHERE type='table' AND name IN ('policies','sources','blocks')", [], |row| row.get(0))?;
                if check != "ok" || tables != 3 {
                    return Err(Error::Corrupt);
                }
                db
            };
            database.connection = Some(db);
        }
        op(database.connection.as_mut().unwrap(), generation)
    }

    pub(super) fn recovering<T>(&self, mut op: impl FnMut() -> Result<T>) -> Result<T> {
        let generation = lock(&self.database).generation;
        match op() {
            Err(Error::Rebuilt) => op(),
            Err(error) if is_corrupt(&error) => {
                let mut database = lock(&self.database);
                if database.generation == generation {
                    database.connection.take();
                    let tmp = self.root.join(format!("{NAME}-{}", uuid::Uuid::new_v4()));
                    drop(create(&tmp, true)?);
                    // This database uses DELETE journals. SQLite has already
                    // attempted hot-journal recovery in open; a damaged old
                    // journal must never be applied to the replacement.
                    let journal = self.root.join(format!("{NAME}-journal"));
                    if !missing(&journal)? {
                        fs::remove_file(journal)?;
                    }
                    fs::rename(&tmp, self.root.join(NAME))?;
                    database.generation += 1;
                }
                drop(database);
                op()
            }
            result => result,
        }
    }

    pub(super) fn import_prior(&self, agent: AgentKind, roots: &[PathBuf]) -> Result<()> {
        let imported: bool = self.access(|db, _| {
            db.query_row(
                "SELECT imported FROM policies WHERE agent=?1",
                [agent_id(agent)],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::Corrupt)
        })?;
        if imported {
            return Ok(());
        }
        let mut updates = Vec::new();
        let imported = legacy::visit(&self.root, agent, roots, |root, path, file| {
            if !file.calls.calls.is_empty() || !file.checks.is_empty() {
                updates.push(Update::new(root, path, file.signature(), file));
            }
        });
        self.access(|db, _| {
            let tx = db.transaction()?;
            let claimed = tx.execute(
                "UPDATE policies SET imported=1 WHERE agent=?1 AND imported=0",
                [agent_id(agent)],
            )?;
            if claimed == 1 {
                for update in updates {
                    update?.write(&tx, agent)?;
                }
                if imported.incomplete {
                    let policy = Policy {
                        legacy_gap: true,
                        ..Default::default()
                    };
                    tx.execute(
                        "UPDATE policies SET policy=?1 WHERE agent=?2",
                        params![pack(&policy)?, agent_id(agent)],
                    )?;
                }
            }
            tx.commit()?;
            Ok(())
        })?;
        imported.retire();
        Ok(())
    }

    pub(super) fn begin(&self, agent: AgentKind, roots: &[PathBuf]) -> Result<(Policy, Inventory)> {
        self.access(|db, generation| {
            let policy: Vec<u8> = db
                .query_row(
                    "SELECT policy FROM policies WHERE agent=?1",
                    [agent_id(agent)],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or(Error::Corrupt)?;
            let mut remaining = BTreeMap::new();
            let mut archived = Vec::new();
            let mut q = db.prepare(
                "SELECT id,path,signature,deleted FROM sources WHERE agent=?1 ORDER BY id",
            )?;
            let mut rows = q.query([agent_id(agent)])?;
            while let Some(row) = rows.next()? {
                let path = decode_path(row.get(1)?)?;
                if roots.iter().any(|root| path.starts_with(root)) {
                    let id = row.get(0)?;
                    if row.get(3)? {
                        archived.push((path, id));
                    } else {
                        remaining.insert(path, (id, row.get::<_, i64>(2)? as u64));
                    }
                }
            }
            Ok((
                unpack(&policy)?,
                Inventory {
                    generation,
                    remaining,
                    archived_paths: archived.iter().map(|(path, _)| path.clone()).collect(),
                    archived,
                    current: HashSet::new(),
                    updates: Vec::new(),
                },
            ))
        })
    }

    pub(super) fn roots(&self, agent: AgentKind) -> Result<Vec<PathBuf>> {
        self.access(|db, _| {
            db.prepare("SELECT DISTINCT root FROM sources WHERE agent=?1")?
                .query_map([agent_id(agent)], |row| row.get(0))?
                .map(|row| {
                    let root = decode_path(row?)?;
                    if !root.is_absolute()
                        || root
                            .file_name()
                            .is_none_or(|name| name != legacy::root_name(agent))
                    {
                        return Err(Error::Corrupt);
                    }
                    Ok(root)
                })
                .collect()
        })
    }

    pub(super) fn finish(
        &self,
        agent: AgentKind,
        inventory: &mut Inventory,
        mut retained: impl FnMut(&Path, FileUsage),
    ) -> Result<()> {
        self.access(|db, generation| {
            if generation != inventory.generation {
                return Err(Error::Rebuilt);
            }
            let tx = db.transaction()?;
            for update in inventory.updates.drain(..) {
                update?.write(&tx, agent)?;
            }
            for (path, (id, _)) in &inventory.remaining {
                // Only positive evidence of absence retires a snapshot. Other
                // homes and present-but-unreadable files remain live.
                if missing(path).unwrap_or(false) {
                    tx.execute("UPDATE sources SET deleted=1 WHERE id=?1", [id])?;
                    inventory.archived.push((path.clone(), *id));
                }
            }
            for (path, id) in &inventory.archived {
                read_file(&tx, *id, |file| retained(path, file))?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub(super) fn reset(
        &self,
        agents: &[AgentKind],
        baselines: &mut [(AgentKind, Policy, HashSet<PathBuf>)],
    ) -> Result<()> {
        self.access(|db, _| {
            let tx = db.transaction()?;
            for agent in agents {
                let mut q = tx.prepare("SELECT id,path,deleted FROM sources WHERE agent=?1")?;
                let rows = q.query_map([agent_id(*agent)], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get(1)?, row.get::<_, bool>(2)?))
                })?;
                let mut deleted = Vec::new();
                for row in rows {
                    let (id, path, archived) = row?;
                    let path = decode_path(path)?;
                    let gone = archived || missing(&path)?;
                    if let Some((_, policy, observed)) =
                        baselines.iter_mut().find(|(a, ..)| a == agent)
                        && (gone || !observed.contains(&path))
                    {
                        read_file(&tx, id, |file| {
                            policy.baseline.observe(
                                &path,
                                file,
                                policy.since.unwrap(),
                                *agent == AgentKind::Antigravity,
                            )
                        })?;
                    }
                    if gone {
                        deleted.push(id);
                    }
                }
                for id in deleted {
                    tx.execute("DELETE FROM sources WHERE id=?1", [id])?;
                }
            }
            for (agent, policy, _) in baselines {
                tx.execute(
                    "UPDATE policies SET policy=?1 WHERE agent=?2",
                    params![pack(&*policy)?, agent_id(*agent)],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }
}

fn is_corrupt(error: &Error) -> bool {
    matches!(
        error,
        Error::Corrupt
            | Error::Sql(
                rusqlite::Error::InvalidColumnType(..)
                    | rusqlite::Error::FromSqlConversionFailure(..)
                    | rusqlite::Error::IntegralValueOutOfRange(..)
            )
    ) || matches!(error, Error::Sql(rusqlite::Error::SqliteFailure(e, _))
            if matches!(e.code, rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase))
}
