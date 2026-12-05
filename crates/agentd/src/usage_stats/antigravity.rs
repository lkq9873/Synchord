//! Antigravity's model calls, from the SQLite database it keeps for each
//! conversation on every surface (`~/.gemini/antigravity*/conversations`: the
//! CLI, its ACP server, the IDE, the app). `gen_metadata` holds a record per
//! call and `steps` the step each call produced; both are Protocol Buffers
//! messages with no published schema. The field numbers here are those of the
//! descriptors inside Antigravity's own binary (`ChatModelMetadata`,
//! `CortexStepMetadata` and `ModelUsageStats`, read from agy on 2026-09-30).
//! A call in both tables is counted once, by its response id.
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::{Duration, Instant, UNIX_EPOCH},
};

use chrono::FixedOffset;
use rusqlite::{Connection, OpenFlags, limits::Limit};
use serde::{Deserialize, Serialize};

use synchord_protocol::UsageGap;

use super::{
    Calls, FileUsage, MAX_FILE_BYTES, Parts, Scan, Tally, WholeFiles, key, ledger::SafetyCheck,
};

/// Larger records (a call's whole prompt can be kept with it) are passed over.
const MAX_RECORD_BYTES: i64 = 16 * 1024 * 1024;

/// Where Antigravity keeps its surfaces' data, in the same home order as
/// `antigravity_server::install::home`.
pub(super) fn gemini_home() -> Option<PathBuf> {
    gemini_home_from(
        cfg!(windows),
        std::env::var_os("HOME"),
        std::env::var_os("USERPROFILE"),
    )
}

fn gemini_home_from(
    windows: bool,
    home: Option<std::ffi::OsString>,
    userprofile: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    crate::antigravity_server::install::home_from(windows, home, userprofile)
        .map(|home| home.join(".gemini"))
}

/// Protocol Buffers' wire format, as far as these records need it.
#[derive(Clone, Copy)]
enum Wire<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Fixed,
}

fn varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *bytes.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

/// A message's fields in order; a malformed remainder ends them.
fn fields(message: &[u8]) -> impl Iterator<Item = (u64, Wire<'_>)> {
    let mut at = 0;
    std::iter::from_fn(move || {
        if at >= message.len() {
            return None;
        }
        let key = varint(message, &mut at)?;
        let skip = |at: &mut usize, width: usize| {
            *at = at.checked_add(width).filter(|end| *end <= message.len())?;
            Some(Wire::Fixed)
        };
        let value = match key & 7 {
            0 => Wire::Varint(varint(message, &mut at)?),
            1 => skip(&mut at, 8)?,
            2 => {
                let length = usize::try_from(varint(message, &mut at)?).ok()?;
                let end = at.checked_add(length).filter(|end| *end <= message.len())?;
                let bytes = &message[at..end];
                at = end;
                Wire::Bytes(bytes)
            }
            5 => skip(&mut at, 4)?,
            _ => return None,
        };
        Some((key >> 3, value))
    })
}

fn number(message: &[u8], field: u64) -> Option<u64> {
    fields(message).find_map(|(number, value)| match value {
        Wire::Varint(value) if number == field => Some(value),
        _ => None,
    })
}

fn bytes(message: &[u8], field: u64) -> Option<&[u8]> {
    fields(message).find_map(|(number, value)| match value {
        Wire::Bytes(bytes) if number == field => Some(bytes),
        _ => None,
    })
}

fn text(message: &[u8], field: u64) -> Option<&str> {
    bytes(message, field)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .filter(|text| !text.is_empty())
}

/// `ModelUsageStats`: input_tokens (2) is what no cache supplied, beside
/// cache_write_tokens (4) and cache_read_tokens (5); output_tokens (3) is
/// thinking_output_tokens (9) and response_output_tokens (10) together.
fn parts(usage: &[u8]) -> Parts {
    let count = |field| number(usage, field).unwrap_or_default();
    let cached = count(5);
    let reasoning = count(9);
    Parts {
        input: count(2).saturating_add(count(4)).saturating_add(cached),
        cached,
        cache_writes: count(4),
        output: count(3).max(reasoning.saturating_add(count(10))),
        reasoning,
    }
}

/// One model call: `ModelUsageStats.response_id` (11) names it.
#[derive(Clone, Serialize, Deserialize)]
struct Call {
    response: Option<String>,
    parts: Parts,
    model: Option<String>,
    model_number: Option<u64>,
    /// Milliseconds since the epoch.
    at: Option<i64>,
}

// message_id is field 7 in the measured 2.22.0 descriptor and is retained
// by native clones, including CLI gateway records with no response_id.
fn identity(usage: &[u8]) -> Option<String> {
    text(usage, 11)
        .filter(|s| !s.is_empty())
        .map(|s| format!("response:{s}"))
        .or_else(|| {
            text(usage, 7)
                .filter(|s| !s.is_empty())
                .map(|s| format!("message:{s}"))
        })
}

/// `ChatModelMetadata.custom_metadata` (20), a string map: the step the call
/// came after.
fn last_step(chat: &[u8]) -> Option<i64> {
    fields(chat).find_map(|(number, value)| match value {
        Wire::Bytes(entry) if number == 20 && text(entry, 1) == Some("last_step_index") => {
            text(entry, 2)?.parse().ok()
        }
        _ => None,
    })
}

fn open(path: &Path) -> rusqlite::Result<Connection> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    connection.busy_timeout(Duration::from_millis(250))?;
    // Connection-local settings; never change journal mode or checkpoint agy.
    connection.execute_batch("PRAGMA query_only = ON; PRAGMA trusted_schema = OFF;")?;
    connection.set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_RECORD_BYTES as i32)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    connection.progress_handler(1000, Some(move || Instant::now() >= deadline))?;
    Ok(connection)
}

fn blobs(connection: &Connection, sql: &str) -> rusqlite::Result<Vec<(i64, Vec<u8>)>> {
    let mut statement = connection.prepare(sql)?;
    let rows = statement.query_map([MAX_RECORD_BYTES], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, Option<Vec<u8>>>(1)?))
    })?;
    Ok(rows
        .filter_map(Result::ok)
        .filter_map(|(index, blob)| Some((index, blob?)))
        .collect())
}

/// A conversation's calls, whether it is a child, and its observed Auto safety checks.
fn conversation(path: &Path) -> rusqlite::Result<(Vec<Call>, bool, Vec<SafetyCheck>)> {
    let connection = open(path)?;
    let meta = connection
        .query_row(
            "SELECT data FROM trajectory_metadata_blob WHERE id = 'main'",
            [],
            |row| row.get::<_, Vec<u8>>(0),
        )
        .ok();
    let child = connection
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM parent_references)",
            [],
            |row| row.get::<_, bool>(0),
        )
        .unwrap_or(false)
        || meta.as_deref().is_some_and(|meta| {
            text(meta, 5).is_some() || number(meta, 17).is_some_and(|depth| depth > 0)
        });
    // `CortexStepMetadata`: created_at (1, a Timestamp), model_usage (9),
    // generator_model (11), pre_tool_hook_results (34, repeated PreToolHookResult).
    let mut created = BTreeMap::new();
    let mut steps = Vec::new();
    let mut safety_checks = Vec::new();
    let mut safety_repeats = HashMap::<u64, u32>::new();
    for (index, metadata) in blobs(
        &connection,
        "SELECT idx, metadata FROM steps WHERE length(metadata) <= ?1",
    )? {
        let at = bytes(&metadata, 1).and_then(|stamp| {
            let seconds = i64::try_from(number(stamp, 1)?).ok()?;
            let millis = i64::try_from(number(stamp, 2).unwrap_or(0) / 1_000_000).ok()?;
            seconds.checked_mul(1000)?.checked_add(millis)
        });
        if let Some(at) = at {
            created.insert(index, at);
        }
        let hook_blobs = fields(&metadata)
            .filter_map(|(number, value)| match value {
                Wire::Bytes(bytes) if number == 34 => Some(bytes),
                _ => None,
            })
            .collect::<Vec<_>>();
        if !hook_blobs.is_empty() {
            let fingerprint = key((at.map(|ms| ms.div_euclid(1000)), &hook_blobs));
            let repeat = safety_repeats.entry(fingerprint).or_default();
            *repeat += 1;
            safety_checks.push(SafetyCheck {
                key: key(("antigravity-safety-check", fingerprint, *repeat)),
                at,
                count: hook_blobs.len() as u64,
            });
        }
        if let Some(usage) = bytes(&metadata, 9) {
            steps.push(Call {
                response: identity(usage),
                parts: parts(usage),
                model: None,
                model_number: number(&metadata, 11).or_else(|| number(usage, 1)),
                at,
            });
        }
    }
    let stepped = steps
        .iter()
        .filter_map(|call| Some((call.response.clone()?, call.at?)))
        .collect::<HashMap<_, _>>();
    // `ChatModelMetadata` (the record's field 1): model (3), usage (4),
    // response_model (19), model_display_name (21), response_model_full (22).
    let mut calls = Vec::new();
    let mut counted = HashSet::new();
    for (_, data) in blobs(
        &connection,
        "SELECT idx, data FROM gen_metadata WHERE length(data) <= ?1",
    )? {
        let Some(chat) = bytes(&data, 1) else {
            continue;
        };
        let Some(usage) = bytes(chat, 4) else {
            continue;
        };
        let response = identity(usage);
        let at = response
            .as_ref()
            .and_then(|response| stepped.get(response).copied())
            .or_else(|| {
                let step = last_step(chat)?;
                created.range(..=step + 1).next_back().map(|(_, at)| *at)
            })
            .or_else(|| created.values().next_back().copied());
        if let Some(response) = &response {
            counted.insert(response.clone());
        }
        calls.push(Call {
            response,
            parts: parts(usage),
            model: text(chat, 19)
                .or_else(|| text(chat, 22))
                .or_else(|| text(chat, 21))
                .map(str::to_owned),
            model_number: number(chat, 3).or_else(|| number(usage, 1)),
            at,
        });
    }
    // A step whose call left no record of its own.
    calls.extend(steps.into_iter().filter(|call| {
        call.response
            .as_ref()
            .is_some_and(|response| !counted.contains(response))
    }));
    Ok((calls, child, safety_checks))
}

/// Only Synchord-owned copies have this sidecar; never written in CLI stores.
pub(crate) fn copy_path(path: &Path) -> std::path::PathBuf {
    path.with_extension("synchord-copy-usage.json")
}

fn copy_origins(path: &Path) -> BTreeMap<String, String> {
    let file = copy_path(path);
    if !std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= 1024 * 1024) {
        return BTreeMap::new();
    }
    std::fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Native cloning keeps generation records. Very old records with neither
/// response nor message IDs retain their original fallback keys as well.
pub(crate) fn record_copy(source: &Path, destination: &Path) -> Result<(), String> {
    // A native server without a persisted usage record supplies no evidence
    // to copy. Never invent usage from the displayed transcript.
    if !source.try_exists().map_err(|e| e.to_string())? {
        return Ok(());
    }
    let (calls, _, _) = conversation(source).map_err(|e| e.to_string())?;
    let inherited = copy_origins(source);
    let id = source
        .file_stem()
        .ok_or("Missing copied usage identity")?
        .to_string_lossy();
    let mut repeats = HashMap::<String, u32>::new();
    let mut origins = BTreeMap::new();
    for call in calls.into_iter().filter(|c| c.response.is_none()) {
        let key = format!(
            "{:?}:{:?}",
            call.at.map(|ms| ms.div_euclid(1000)),
            call.parts
        );
        let repeat = repeats.entry(key.clone()).or_default();
        *repeat += 1;
        let local = format!("{key}:{repeat}");
        let canonical = inherited
            .get(&local)
            .cloned()
            .unwrap_or_else(|| format!("call:{id}:{local}"));
        origins.insert(local, canonical);
    }
    let bytes = serde_json::to_vec(&origins).map_err(|e| e.to_string())?;
    if bytes.len() > 1024 * 1024 {
        return Err("Copied usage origins exceed their size limit".into());
    }
    crate::atomic_file::write(&copy_path(destination), &bytes).map_err(|e| e.to_string())
}

/// Each conversation's calls and whether it is a child, kept while its
/// database and its write-ahead log are as they were.
#[derive(Serialize, Deserialize)]
struct Database {
    calls: Vec<Call>,
    child: bool,
    #[serde(default)]
    safety_checks: Vec<SafetyCheck>,
    summary: Mutex<Option<DatabaseSummary>>,
}

#[derive(Serialize, Deserialize)]
struct DatabaseSummary {
    /// Model names can be learned from another database; a changed mapping
    /// invalidates the resolved summary without rereading this database.
    signature: u64,
    calls: Calls,
}

static CONVERSATIONS: WholeFiles<Database> = WholeFiles::new("antigravity-v4");

#[cfg(test)]
pub(super) fn clear_memory() {
    CONVERSATIONS.clear_memory();
}

/// Every surface's conversations under `~/.gemini`: no surface with a
/// conversations directory is no records here, not zero usage.
pub(super) fn antigravity(
    gemini: &Path,
    offset: FixedOffset,
    scan: &mut Scan,
) -> Result<Tally, UsageGap> {
    super::records_root(gemini)?;
    let mut tally = Tally::default();
    let mut names = BTreeMap::<u64, String>::new();
    let mut naming_seen = scan.seen.clone();
    let mut found = Vec::new();
    let mut listed = Vec::new();
    let mut any = false;
    let Ok(surfaces) = fs::read_dir(gemini) else {
        return Err(UsageGap::Unreadable);
    };
    for surface in surfaces.flatten() {
        if !surface
            .file_name()
            .to_string_lossy()
            .starts_with("antigravity")
            || !surface.file_type().is_ok_and(|kind| kind.is_dir())
        {
            continue;
        }
        let databases = match fs::read_dir(surface.path().join("conversations")) {
            Ok(databases) => databases,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                tally.unreadable += 1;
                continue;
            }
        };
        any = true;
        for database in databases.flatten() {
            let path = database.path();
            let Ok(metadata) = database.metadata() else {
                continue;
            };
            if !database.file_type().is_ok_and(|kind| kind.is_file())
                || path.extension().is_none_or(|extension| extension != "db")
            {
                continue;
            }
            listed.push(path.clone());
            // Too large to be a conversation's, or not a database it can
            // read: passed over, and said.
            let read = if metadata.len() <= MAX_FILE_BYTES {
                CONVERSATIONS.read(
                    &path,
                    &[path.with_extension("db-wal"), copy_path(&path)],
                    || {
                        conversation(&path)
                            .ok()
                            .map(|(calls, child, safety_checks)| Database {
                                calls,
                                child,
                                safety_checks,
                                summary: Mutex::new(None),
                            })
                    },
                )
            } else {
                None
            };
            let Some(read) = read else {
                tally.unreadable += 1;
                continue;
            };
            let (calls, child) = (&read.calls, read.child);
            // A copy of a conversation under another home counts once: each
            // call by its response id, or, from a surface that records none,
            // by its place in its conversation.
            let id = path.file_stem().map_or_else(
                || path.to_string_lossy().into_owned(),
                |stem| stem.to_string_lossy().into_owned(),
            );
            let mut repeats = HashMap::<String, u32>::new();
            let origins = copy_origins(&path);
            let keys = calls
                .iter()
                .map(|call| {
                    key(match &call.response {
                        Some(response) => response.clone(),
                        None => {
                            let key = format!(
                                "{:?}:{:?}",
                                call.at.map(|ms| ms.div_euclid(1000)),
                                call.parts
                            );
                            let repeat = repeats.entry(key.clone()).or_default();
                            *repeat += 1;
                            let local = format!("{key}:{repeat}");
                            origins
                                .get(&local)
                                .cloned()
                                .unwrap_or_else(|| format!("call:{id}:{local}"))
                        }
                    })
                })
                .collect::<Vec<_>>();
            let modified = metadata
                .modified()
                .ok()
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                .and_then(|since| i64::try_from(since.as_millis()).ok());
            // A child conversation's tokens count; it is not a conversation.
            let session = (!child).then_some(id);
            for (call, key) in calls.iter().zip(&keys) {
                if naming_seen.first(*key)
                    && let (Some(number), Some(model)) = (call.model_number, &call.model)
                {
                    names.entry(number).or_insert_with(|| model.clone());
                }
            }
            found.push((path, read, keys, session, modified));
        }
    }
    listed.sort();
    CONVERSATIONS.keep_only(gemini, &listed);
    for (path, database, keys, session, modified) in found {
        let signature = key((&names, modified));
        let changed = {
            let mut summary = database
                .summary
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let reset = summary
                .as_ref()
                .is_none_or(|summary| summary.signature != signature);
            if reset {
                let mut calls = Calls::default();
                for (call, key) in database.calls.iter().zip(keys) {
                    let model = call
                        .model
                        .clone()
                        .or_else(|| {
                            call.model_number
                                .and_then(|number| names.get(&number).cloned())
                        })
                        .unwrap_or_else(|| "unknown".to_owned());
                    calls.push_millis(
                        Some(key),
                        call.at.or(modified),
                        &model,
                        session.as_deref(),
                        call.parts,
                    );
                }
                *summary = Some(DatabaseSummary { signature, calls });
            }
            let calls = &summary.as_ref().unwrap().calls;
            let usage = FileUsage {
                checks: &database.safety_checks,
                fallback_ms: modified,
                ..FileUsage::new(calls)
            };
            let changed = scan.file(gemini, &path, usage, &mut tally, offset);
            reset || changed
        };
        if changed {
            CONVERSATIONS.save(&path, &database);
        }
    }
    if any {
        Ok(tally)
    } else {
        Err(UsageGap::NoRecords)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_usage_replacement_survives_process_kills() {
        crate::state_crash_tests::file(|root, label| {
            let source = root.join(format!("{label}.db"));
            if !source.exists() {
                database(
                    &source,
                    &[step(1_790_712_000, None)],
                    &[generation(&usage(1318, None), None, "0")],
                    false,
                );
            }
            let destination = root.join("copied.db");
            record_copy(&source, &destination).unwrap();
            copy_path(&destination)
        });
    }

    fn varint_bytes(mut value: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    }

    fn int(field: u64, value: u64) -> Vec<u8> {
        [varint_bytes(field << 3), varint_bytes(value)].concat()
    }

    fn blob(field: u64, value: &[u8]) -> Vec<u8> {
        [
            varint_bytes(field << 3 | 2),
            varint_bytes(value.len() as u64),
            value.to_vec(),
        ]
        .concat()
    }

    /// Model `model`: input 100, output 30 (thinking 20), cache reads 400.
    fn usage(model: u64, response: Option<&str>) -> Vec<u8> {
        let mut usage = [
            int(1, model),
            int(2, 100),
            int(3, 30),
            int(5, 400),
            int(9, 20),
            int(10, 10),
        ]
        .concat();
        if let Some(response) = response {
            usage.extend(blob(11, response.as_bytes()));
        }
        usage
    }

    fn step(at: u64, call: Option<(u64, &[u8])>) -> Vec<u8> {
        let mut metadata = blob(1, &[int(1, at), int(2, 5)].concat());
        if let Some((model, call)) = call {
            metadata.extend(blob(9, call));
            metadata.extend(int(11, model));
        }
        metadata
    }

    fn generation(call: &[u8], model: Option<&str>, last_step: &str) -> Vec<u8> {
        let mut chat = [int(3, 1318), blob(4, call)].concat();
        if let Some(model) = model {
            chat.extend(blob(19, model.as_bytes()));
        }
        chat.extend(blob(
            20,
            &[blob(1, b"last_step_index"), blob(2, last_step.as_bytes())].concat(),
        ));
        blob(1, &chat)
    }

    fn database(path: &Path, steps: &[Vec<u8>], generations: &[Vec<u8>], child: bool) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let connection = Connection::open(path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE steps (idx integer, metadata blob);
                 CREATE TABLE gen_metadata (idx integer, data blob);
                 CREATE TABLE parent_references (idx integer, data blob);",
            )
            .unwrap();
        for (index, metadata) in steps.iter().enumerate() {
            connection
                .execute(
                    "INSERT INTO steps VALUES (?1, ?2)",
                    (index as i64, metadata),
                )
                .unwrap();
        }
        for (index, data) in generations.iter().enumerate() {
            connection
                .execute(
                    "INSERT INTO gen_metadata VALUES (?1, ?2)",
                    (index as i64, data),
                )
                .unwrap();
        }
        if child {
            connection
                .execute("INSERT INTO parent_references VALUES (0, x'00')", [])
                .unwrap();
        }
    }

    #[test]
    fn cached_database_summaries_follow_model_names_wal_and_restart() {
        let gemini = tempfile::tempdir().unwrap();
        let first = gemini.path().join("antigravity-cli/conversations/a.db");
        let step = step(1_790_712_000, None);
        database(
            &first,
            std::slice::from_ref(&step),
            &[generation(&usage(1318, Some("r1")), None, "0")],
            false,
        );
        let offset = FixedOffset::east_opt(9 * 3600).unwrap();
        let read = || antigravity(gemini.path(), offset, &mut Scan::default()).unwrap();
        assert_eq!(read().models["unknown"].tokens(), 530);
        let second = gemini.path().join("antigravity-cli/conversations/b.db");
        database(
            &second,
            std::slice::from_ref(&step),
            &[generation(
                &usage(1318, Some("r2")),
                Some("named-model"),
                "0",
            )],
            false,
        );
        let named = read();
        assert_eq!(named.models.len(), 1);
        assert_eq!(named.models["named-model"].tokens(), 1060);
        let writer = Connection::open(&first).unwrap();
        writer
            .execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
            .unwrap();
        writer
            .execute(
                "INSERT INTO gen_metadata VALUES (1,?1)",
                [generation(&usage(1318, Some("r3")), None, "0")],
            )
            .unwrap();
        let grown = read();
        assert_eq!(grown.models["named-model"].tokens(), 1590);
        assert_eq!(grown.days.keys().collect::<Vec<_>>(), ["2026-09-30"]);
        CONVERSATIONS.clear_memory();
        assert_eq!(read().totals, grown.totals);
    }

    #[test]
    fn a_call_in_both_tables_counts_once_with_its_parts_and_day() {
        let gemini = tempfile::tempdir().unwrap();
        // 2026-09-29T20:00:00Z.
        let evening = 1_790_712_000;
        let call = usage(1318, Some("r1"));
        database(
            &gemini.path().join("antigravity-cli/conversations/a.db"),
            &[step(evening - 5, None), step(evening, Some((1318, &call)))],
            &[generation(&call, Some("gemini-3.8-flash"), "0")],
            false,
        );
        let tally = antigravity(
            gemini.path(),
            FixedOffset::east_opt(8 * 3600).unwrap(),
            &mut Scan::default(),
        )
        .unwrap();
        assert_eq!(
            tally.totals,
            Parts {
                input: 500,
                cached: 400,
                cache_writes: 0,
                output: 30,
                reasoning: 20
            }
        );
        // What was written to the cache is input too, and said apart.
        assert_eq!(
            parts(&[int(2, 100), int(3, 30), int(4, 50), int(5, 400)].concat()),
            Parts {
                input: 550,
                cached: 400,
                cache_writes: 50,
                output: 30,
                reasoning: 0
            }
        );
        assert_eq!(tally.days.keys().collect::<Vec<_>>(), ["2026-09-30"]);
        assert_eq!(tally.models["gemini-3.8-flash"].tokens(), 530);
        assert_eq!(tally.sessions.len(), 1);
    }

    #[test]
    fn copies_and_forks_count_old_message_ids_and_legacy_records_once() {
        for message_id in [None, Some("stable-cli-message")] {
            let gemini = tempfile::tempdir().unwrap();
            let source = gemini
                .path()
                .join("antigravity-cli/conversations/source.db");
            let copy = gemini
                .path()
                .join("antigravity-synchord/conversations/copy.db");
            let fork = gemini
                .path()
                .join("antigravity-synchord/conversations/fork.db");
            let mut call = usage(1318, None);
            if let Some(id) = message_id {
                call.extend(blob(7, id.as_bytes()));
            }
            let steps = [step(1_790_712_000, Some((1318, &call)))];
            let generations = [generation(&call, Some("flash"), "0")];
            database(&source, &steps, &generations, false);
            database(&copy, &steps, &generations, false);
            record_copy(&source, &copy).unwrap();
            let new_call = usage(1318, Some("new-generation"));
            let writer = Connection::open(&copy).unwrap();
            writer
                .execute(
                    "INSERT INTO gen_metadata VALUES (1,?1)",
                    [generation(&new_call, Some("flash"), "0")],
                )
                .unwrap();
            drop(writer);
            fs::copy(&copy, &fork).unwrap();
            record_copy(&copy, &fork).unwrap();
            let tally = antigravity(
                gemini.path(),
                FixedOffset::east_opt(0).unwrap(),
                &mut Scan::default(),
            )
            .unwrap();
            assert_eq!(tally.totals.tokens(), 1060, "{message_id:?}");
            fs::remove_file(&copy).unwrap();
            let after = antigravity(
                gemini.path(),
                FixedOffset::east_opt(0).unwrap(),
                &mut Scan::default(),
            )
            .unwrap();
            assert_eq!(after.totals, tally.totals);
        }
    }

    #[test]
    fn ledger_preserves_legacy_copy_identities_models_and_dated_safety_checks() {
        use crate::usage_stats::ledger::Ledger;
        use synchord_protocol::AgentKind;
        let state = tempfile::tempdir().unwrap();
        let records = tempfile::tempdir().unwrap();
        let roots = [records.path().to_owned()];
        let original = records
            .path()
            .join("antigravity-cli/conversations/original.db");
        let copy = records
            .path()
            .join("antigravity-synchord/conversations/copy.db");
        let at = 1_790_712_000;
        let hook = blob(34, &blob(4, b"auto_approve"));
        let steps = [[step(at, None), hook].concat()];
        let calls = [generation(&usage(1318, None), Some("flash"), "0")];
        database(&original, &steps, &calls, false);
        database(&copy, &steps, &calls, false);
        record_copy(&original, &copy).unwrap();
        let ledger = Ledger::new(state.path());
        let read = || {
            ledger.read(
                AgentKind::Antigravity,
                &roots,
                FixedOffset::east_opt(8 * 3600).unwrap(),
                antigravity,
                Some("2026-09-30"),
            )
        };
        assert_eq!(read().0.unwrap().totals.tokens(), 530);
        fs::remove_file(original).unwrap();
        let (tally, info) = read();
        assert_eq!(tally.unwrap().totals.tokens(), 530);
        assert!(info.is_none());
        fs::remove_file(copy).unwrap();
        let (tally, info) = read();
        let tally = tally.unwrap();
        assert_eq!(tally.safety_check_days["2026-09-30"], 1);
        assert_eq!(tally.models["flash"].tokens(), 530);
        assert_eq!(tally.hours["2026-09-30T04"], 530);
        assert_eq!(info.unwrap().deleted_conversations, 1);
    }

    #[test]
    fn calls_on_every_surface_are_found_and_named() {
        let gemini = tempfile::tempdir().unwrap();
        let named = usage(1318, Some("r1"));
        database(
            &gemini.path().join("antigravity-cli/conversations/a.db"),
            &[step(1_790_712_000, Some((1318, &named)))],
            &[generation(&named, Some("gemini-3.8-flash"), "0")],
            false,
        );
        // A step whose call left no record, of a model nothing names; and a
        // record without a response id (an older surface) and without a
        // name, dated by the step after it and named by its model's number.
        // A child conversation: its tokens count, it is not a conversation.
        let unrecorded = usage(777, Some("r2"));
        let older = usage(1318, None);
        database(
            &gemini.path().join("antigravity-ide/conversations/b.db"),
            &[
                step(1_790_000_000, None),
                step(1_790_100_000, Some((777, &unrecorded))),
            ],
            &[generation(&older, None, "0")],
            true,
        );
        // Not Antigravity's.
        database(
            &gemini.path().join("other/conversations/c.db"),
            &[step(1_790_712_000, Some((1318, &usage(1318, Some("r3")))))],
            &[],
            false,
        );
        let tally = antigravity(
            gemini.path(),
            FixedOffset::east_opt(0).unwrap(),
            &mut Scan::default(),
        )
        .unwrap();
        assert_eq!(tally.totals.tokens(), 3 * 530);
        assert_eq!(tally.models["gemini-3.8-flash"].tokens(), 2 * 530);
        assert_eq!(tally.models["unknown"].tokens(), 530);
        assert_eq!(
            tally
                .days
                .iter()
                .map(|(day, tokens)| (day.as_str(), *tokens))
                .collect::<Vec<_>>(),
            [("2026-09-22", 2 * 530), ("2026-09-29", 530)]
        );
        assert_eq!(tally.sessions.len(), 1);
    }

    #[test]
    fn a_copy_under_another_home_counts_once() {
        let homes = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let named = usage(1318, Some("r1"));
        let older = usage(1318, None);
        // A call only its step records, and two alike from a surface that
        // records no response ids.
        let steps = [step(1_790_712_000, Some((1318, &named)))];
        let generations = [
            generation(&older, Some("gemini-3.8-flash"), "0"),
            generation(&older, Some("gemini-3.8-flash"), "0"),
        ];
        for home in &homes {
            database(
                &home.path().join("antigravity/conversations/a.db"),
                &steps,
                &generations,
                false,
            );
        }
        let roots = homes
            .iter()
            .map(|home| home.path().to_path_buf())
            .collect::<Vec<_>>();
        let tally =
            super::super::across(&roots, FixedOffset::east_opt(0).unwrap(), antigravity).unwrap();
        // Two calls alike in one conversation are two calls.
        assert_eq!(tally.totals.tokens(), 3 * 530);
        assert_eq!(tally.sessions.len(), 1);
    }

    #[test]
    fn a_malformed_record_is_passed_over() {
        assert_eq!(number(&[0x08], 1), None);
        assert_eq!(bytes(&[0x0a, 0x05, 0x01], 1), None);
        assert_eq!(parts(&[0xff]), Parts::default());
        let gemini = tempfile::tempdir().unwrap();
        database(
            &gemini.path().join("antigravity-cli/conversations/a.db"),
            &[vec![0x0a, 0xff]],
            &[vec![0x0a, 0x03, 0x22, 0x09, 0x10]],
            false,
        );
        let tally = antigravity(
            gemini.path(),
            FixedOffset::east_opt(0).unwrap(),
            &mut Scan::default(),
        )
        .unwrap();
        assert_eq!(tally.totals, Parts::default());
        // Nothing of Antigravity's here at all is no records, not zero.
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(
            antigravity(
                empty.path(),
                FixedOffset::east_opt(0).unwrap(),
                &mut Scan::default()
            )
            .unwrap_err(),
            UsageGap::NoRecords
        );
    }

    #[test]
    fn gemini_home_follows_install_home_order() {
        assert_eq!(
            gemini_home_from(
                true,
                Some(r"C:\msys\home\me".into()),
                Some(r"C:\Users\me".into())
            ),
            Some(PathBuf::from(r"C:\Users\me").join(".gemini"))
        );
        assert_eq!(
            gemini_home_from(
                false,
                Some("/home/me".into()),
                Some("/other/profile".into())
            ),
            Some(PathBuf::from("/home/me/.gemini"))
        );
    }

    #[test]
    fn child_detected_from_trajectory_metadata_blob_without_parent_references() {
        let gemini = tempfile::tempdir().unwrap();
        let parent = gemini
            .path()
            .join("antigravity-cli/conversations/parent.db");
        let child = gemini.path().join("antigravity-cli/conversations/child.db");
        let c1 = usage(1320, Some("r-parent"));
        let c2 = usage(1320, Some("r-child"));
        database(
            &parent,
            &[step(1_790_712_000, Some((1320, &c1)))],
            &[generation(&c1, Some("gemini-3.8-flash"), "0")],
            false,
        );
        database(
            &child,
            &[step(1_790_712_010, Some((1320, &c2)))],
            &[generation(&c2, Some("gemini-3.8-flash"), "0")],
            false,
        );
        let meta = [blob(5, b"parent"), int(17, 1)].concat();
        let writer = Connection::open(&child).unwrap();
        writer
            .execute_batch(
                "CREATE TABLE trajectory_metadata_blob (id text DEFAULT 'main', data blob);",
            )
            .unwrap();
        writer
            .execute(
                "INSERT INTO trajectory_metadata_blob VALUES ('main', ?1)",
                [meta],
            )
            .unwrap();
        drop(writer);

        let tally = antigravity(
            gemini.path(),
            FixedOffset::east_opt(0).unwrap(),
            &mut Scan::default(),
        )
        .unwrap();
        assert_eq!(tally.totals.tokens(), 2 * 530);
        assert_eq!(tally.sessions.len(), 1);
    }

    #[test]
    fn counts_auto_safety_hook_steps_without_altering_recorded_model_tokens() {
        let gemini = tempfile::tempdir().unwrap();
        let copy = tempfile::tempdir().unwrap();
        let db = gemini
            .path()
            .join("antigravity-synchord/conversations/auto.db");
        let clone = copy
            .path()
            .join("antigravity-synchord/conversations/auto.db");
        let c1 = usage(1320, Some("r-auto"));
        let hook = [blob(4, b"auto_approve"), blob(5, b"Read-only check")].concat();
        let hooked_step = [step(1_790_712_000, None), blob(34, &hook)].concat();
        let steps = [step(1_790_712_000, Some((1320, &c1))), hooked_step];
        let gens = [generation(&c1, Some("gemini-3.8-flash"), "0")];
        database(&db, &steps, &gens, false);
        database(&clone, &steps, &gens, false);

        let offset = FixedOffset::east_opt(0).unwrap();
        let tally = super::super::across(
            &[gemini.path().to_path_buf(), copy.path().to_path_buf()],
            offset,
            antigravity,
        )
        .unwrap();
        assert_eq!(tally.totals.tokens(), 530);
        assert_eq!(tally.total_safety_checks(), 1);
        let stats = tally.stats(synchord_protocol::AgentKind::Antigravity, true, true);
        assert!(stats.notes.iter().any(|note| {
            note.contains("1 Auto safety-model command check") && note.contains("PolicyGuardian")
        }));
    }
}
