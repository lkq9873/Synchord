//! Read-only child conversations from the parent's own session record.
//!
//! Measured on Muse Code 1.4.4 (`muse-spark-1.2` at `minimal`):
//! each child was a stream inside the parent's own
//! `sessions/<yyyy>/<mm>/<dd>/<parent>/session.jsonl`, bound by
//! `subagent.control.start_attested {subagent_id, subagent_session_id}` and
//! corroborated inside the child stream by `goal_usage_attribution`
//! (`owner.owner_id`). Measured again on 1.4.7: the child's
//! words moved to their own record,
//! `sessions/<yyyy>/<mm>/<dd>/<parent>/subagent/<child>/session.jsonl`
//! (`storage_layout: nested_session_v1` in the binding record), and only the
//! spawn bindings stay in the parent's file. Both layouts are read. The
//! child's words are `started {prompt}`,
//! `assistant_message_committed {message_id, text}`,
//! `assistant_tool_calls_committed` and `tool_result_batch_committed`; the
//! person's notes to it are the parent stream's `inbox_item_queued` with
//! `source.source == "subagent_input"`. `reasoning_committed` carries only
//! encrypted content and is never forwarded. `recorded_at` is microseconds.
//!
//! The child's own model is its file's executed record (`model_completed`,
//! corroborated by `run.model.configured`); no record names a child's
//! reasoning tier, so none is reported.
//!
//! Like Claude Code's views, these are passive snapshots through
//! `session.subagents.list/read`: no turns, no subscriptions, no model calls.

use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use synchord_protocol::{SessionId, SubagentItem, SubagentItemKind, SubagentStatus};

use crate::subagent_views::{Views, clip};

/// A conversation record bigger than this is refused instead of stalling a
/// read. The measured one-turn parent is ~150 KiB.
const MAX_SCAN_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct NativeChild {
    child_session: String,
}

pub(crate) type Children = Result<Views<NativeChild>, String>;

pub(crate) fn load(root: &Path, session: &SessionId, native: &str) -> Children {
    let mut views = kept(root, session, native)?;
    views.not_loaded();
    Ok(views)
}

/// The conversation's record, also from a session it was in before it went
/// back (`muse_rewind`).
fn kept(root: &Path, session: &SessionId, native: &str) -> Children {
    Views::load_moved(root, session, native, |former| {
        crate::muse_rewind::moved_between(root, session, former)
    })
}

/// Muse's data home, as `initialize` answers it as `museHome`: measured
/// 2026-10-10, `$XDG_DATA_HOME/muse` wins, else
/// `$HOME/.local/share/muse`; measured again on the Windows build, where `USERPROFILE` stands in for `HOME`. One resolver
/// (`muse_catalog::data_home`) serves every reader of this store.
pub(crate) fn muse_home() -> Option<PathBuf> {
    crate::muse_catalog::data_home().map(|home| home.join("muse"))
}

/// The parent's own record: `sessions/*/*/*/<native>/session.jsonl` under
/// `home`. The date directories are Muse's; the id match is exact.
pub(crate) fn sessions_file(home: &Path, native: &str) -> Result<PathBuf, String> {
    crate::native_history::validate_opaque(native, "Muse Code session id", 256)?;
    let root = home.join("sessions");
    let mut found = None;
    for year in entries(&root)? {
        for month in entries(&year)? {
            for day in entries(&month)? {
                let candidate = day.join(native).join("session.jsonl");
                if candidate.is_file() {
                    if found.is_some() {
                        return Err("Muse Code kept this conversation twice".into());
                    }
                    found = Some(candidate);
                }
            }
        }
    }
    found.ok_or_else(|| "Muse Code has no session record for this conversation".into())
}

fn entries(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry
            .file_type()
            .map_err(|error| error.to_string())?
            .is_dir()
        {
            dirs.push(entry.path());
        }
    }
    Ok(dirs)
}

/// Fold the parent's record into `views`: children Muse attested, their
/// words, and their state. Cached rows survive an unreadable record, with
/// the reason on them; only `selected` is projected when given.
pub(crate) fn refresh(views: &mut Views<NativeChild>, selected: Option<&str>) {
    let scanned = muse_home()
        .ok_or_else(|| "Muse Code data home is unavailable".to_owned())
        .and_then(|home| {
            let path = sessions_file(&home, &views.parent)?;
            scan_file(&home.join("sessions"), &path, &views.parent)
        });
    match scanned {
        Ok(scan) => apply(views, &scan, selected),
        Err(error) => {
            let ids: Vec<String> = views
                .children
                .iter()
                .filter(|child| selected.is_none_or(|id| child.summary.id == id))
                .map(|child| child.summary.id.clone())
                .collect();
            for id in ids {
                views.omitted(&id);
                if let Some(child) = views.child_mut(&id) {
                    child.summary.last_message_unavailable_reason = Some(clip(&error, 512).0);
                }
            }
        }
    }
}

pub(crate) fn recorded(
    root: &Path,
    session: &SessionId,
    native: &str,
    id: Option<&str>,
) -> Result<Value, String> {
    let mut views = kept(root, session, native)?;
    if let Some(id) = id {
        views.read(id)?;
    }
    refresh(&mut views, id);
    views.not_loaded();
    if let Some(id) = id {
        serde_json::to_value(views.read(id)?).map_err(|e| e.to_string())
    } else {
        serde_json::to_value(views.list()).map_err(|e| e.to_string())
    }
}

/// One spawn Muse admitted, in the stream that admitted it.
struct Spawn {
    stream: String,
    subagent: String,
    child_session: Option<String>,
    role: Option<String>,
    objective: Option<String>,
    agent_path: Option<String>,
    control_status: Option<String>,
    error_kind: Option<Option<String>>,
    spawned_at_ms: Option<u64>,
    updated_at_ms: Option<u64>,
}

struct Scan {
    lines: Vec<Value>,
    spawns: Vec<Spawn>,
    owner: HashMap<String, String>,
    /// First and last record times per stream, for child lifetimes.
    stream_times: HashMap<String, (Option<u64>, Option<u64>)>,
    /// Child streams whose usage record names another owner: never read.
    tainted: HashSet<String>,
    /// Each child stream's own executed model, from its nested record.
    models: HashMap<String, String>,
    broken: bool,
}

fn scan_file(root: &Path, path: &Path, native: &str) -> Result<Scan, String> {
    let canonical = path.canonicalize().map_err(|e| e.to_string())?;
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let metadata = std::fs::metadata(&canonical).map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Err("Muse Code session record is not a regular file".into());
    }
    if metadata.len() > MAX_SCAN_BYTES {
        return Err("Muse Code session record exceeds the readable size".into());
    }
    let parts: Vec<_> = canonical
        .strip_prefix(&root)
        .map_err(|_| "Muse Code session record is outside its sessions".to_owned())?
        .components()
        .collect();
    if parts.len() != 5
        || !parts
            .iter()
            .all(|part| matches!(part, Component::Normal(_)))
        || parts[3].as_os_str() != native
        || parts[4].as_os_str() != "session.jsonl"
    {
        return Err("Muse Code session record does not belong to this conversation".into());
    }
    let text = std::fs::read_to_string(&canonical).map_err(|e| e.to_string())?;
    let mut scan = Scan {
        lines: Vec::new(),
        spawns: Vec::new(),
        owner: HashMap::new(),
        stream_times: HashMap::new(),
        tainted: HashSet::new(),
        models: HashMap::new(),
        broken: false,
    };
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(line) {
            Ok(value) => {
                scan.collect(&value, native);
                scan.lines.push(value);
            }
            Err(_) => scan.broken = true,
        }
    }
    // 1.4.7 keeps each child's words in its own record beside the parent's
    // (`subagent/<child>/session.jsonl`); earlier hosts kept them inline.
    // Fold every bound child's record in, recursively for grandchildren,
    // then order the whole set by record time so a child's notes (kept in
    // the parent's file) interleave with its words as they happened.
    let parent_dir = canonical.parent().expect("session file has a parent");
    let mut scanned: HashSet<String> = HashSet::new();
    // Each bound child, with the directory its own record sits beside.
    let mut queue: Vec<(String, std::path::PathBuf)> = scan
        .spawns
        .iter()
        .filter_map(|spawn| {
            spawn
                .child_session
                .clone()
                .map(|child| (child, parent_dir.to_path_buf()))
        })
        .collect();
    while let Some((child, beside)) = queue.pop() {
        if !scanned.insert(child.clone()) {
            continue;
        }
        let Some(lines) = read_child_lines(&root, &beside, native, &child) else {
            continue;
        };
        if let Some(model) = child_model(&lines) {
            scan.models.insert(child.clone(), model);
        }
        for value in lines {
            scan.collect(&value, native);
            scan.lines.push(value);
        }
        let own_dir = beside.join("subagent").join(&child);
        queue.extend(scan.spawns.iter().filter_map(|spawn| {
            spawn
                .child_session
                .clone()
                .map(|next| (next, own_dir.clone()))
        }));
    }
    scan.lines
        .sort_by_key(|value| at_ms(value).unwrap_or(u64::MAX));
    Ok(scan)
}

/// One nested child's record lines, or `None` where Muse kept none (the
/// inline layout) or it cannot be read as this conversation's own file.
fn read_child_lines(
    root: &Path,
    parent_dir: &Path,
    _native: &str,
    child: &str,
) -> Option<Vec<Value>> {
    if crate::native_history::validate_opaque(child, "Muse Code stream id", 256).is_err() {
        return None;
    }
    let candidate = parent_dir
        .join("subagent")
        .join(child)
        .join("session.jsonl");
    let canonical = candidate.canonicalize().ok()?;
    let metadata = std::fs::metadata(&canonical).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_SCAN_BYTES {
        return None;
    }
    // Under the sessions root, as `<...>/subagent/<child>/session.jsonl`
    // at any nesting depth, with no linked component in between.
    let parts: Vec<_> = canonical.strip_prefix(root).ok()?.components().collect();
    let tail = parts.len().checked_sub(3)?;
    if !parts
        .iter()
        .all(|part| matches!(part, Component::Normal(_)))
        || parts[tail].as_os_str() != "subagent"
        || parts[tail + 1].as_os_str() != child
        || parts[tail + 2].as_os_str() != "session.jsonl"
    {
        return None;
    }
    let text = std::fs::read_to_string(&canonical).ok()?;
    let mut lines = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<Value>(line) {
            lines.push(value);
        }
    }
    Some(lines)
}

/// A child's own executed model: what its calls completed on, else what
/// its run was configured with, else its record's metadata. Requested or
/// parent values are never substituted.
fn child_model(lines: &[Value]) -> Option<String> {
    let executed = lines.iter().find_map(|value| {
        (value.pointer("/payload/event/kind").and_then(Value::as_str) == Some("model_completed"))
            .then(|| value.pointer("/payload/event/model"))
            .flatten()
    });
    let configured = lines.iter().find_map(|value| {
        (value.get("payload_type").and_then(Value::as_str) == Some("run.model.configured"))
            .then(|| value.pointer("/payload/record/model_id"))
            .flatten()
    });
    let metadata = lines.iter().find_map(|value| {
        (value.get("payload_type").and_then(Value::as_str) == Some("runtime.session.metadata"))
            .then(|| value.pointer("/payload/record/model_id"))
            .flatten()
    });
    executed
        .or(configured)
        .or(metadata)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(str::to_owned)
}

fn text(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

/// `recorded_at` microseconds to milliseconds; unusable times stay absent.
fn at_ms(value: &Value) -> Option<u64> {
    let ms = value.get("recorded_at")?.as_u64()? / 1000;
    (1_000_000_000_000..16_000_000_000_000)
        .contains(&ms)
        .then_some(ms)
}

impl Scan {
    /// Bindings and ownership from one record; items are projected in file
    /// order afterwards, so notes interleave with the child's words.
    fn collect(&mut self, value: &Value, native: &str) {
        let stream = value
            .pointer("/stream/id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if stream.is_empty()
            || crate::native_history::validate_opaque(stream, "Muse Code stream id", 256).is_err()
        {
            return;
        }
        let at = at_ms(value);
        if let Some(at) = at {
            let times = self
                .stream_times
                .entry(stream.to_owned())
                .or_insert((None, None));
            times.0 = Some(times.0.map_or(at, |first| first.min(at)));
            times.1 = Some(times.1.map_or(at, |last| last.max(at)));
        }
        match value.get("payload_type").and_then(Value::as_str) {
            Some("subagent.control.spawn_accepted") => {
                let record = value.pointer("/payload/record");
                let (Some(subagent), parent) = (
                    text(record.and_then(|record| record.get("subagent_id"))),
                    text(record.and_then(|record| record.get("parent_session_id"))),
                ) else {
                    return;
                };
                if parent != Some(stream) {
                    return;
                }
                if crate::native_history::validate_opaque(subagent, "subagent id", 256).is_err() {
                    return;
                }
                let spawn = self.spawn(stream, subagent);
                if let Some(record) = record {
                    spawn.role = text(record.get("role")).map(str::to_owned);
                    spawn.objective = text(record.get("objective")).map(str::to_owned);
                    spawn.agent_path = text(record.get("agent_path")).map(str::to_owned);
                }
                spawn.spawned_at_ms = spawn.spawned_at_ms.or(at);
                if at.is_some() {
                    spawn.updated_at_ms = at;
                }
            }
            Some("subagent.control.start_attested") => {
                let record = value.pointer("/payload/record");
                let (Some(subagent), Some(child)) = (
                    text(record.and_then(|record| record.get("subagent_id"))),
                    text(record.and_then(|record| record.get("subagent_session_id"))),
                ) else {
                    return;
                };
                if crate::native_history::validate_opaque(subagent, "subagent id", 256).is_err()
                    || crate::native_history::validate_opaque(child, "Muse Code stream id", 256)
                        .is_err()
                    || child == native
                {
                    return;
                }
                self.spawn(stream, subagent).child_session = Some(child.to_owned());
                self.owner.insert(child.to_owned(), subagent.to_owned());
                if at.is_some() {
                    self.spawn(stream, subagent).updated_at_ms = at;
                }
            }
            Some("subagent.control.status_updated") => {
                let record = value.pointer("/payload/record");
                let Some(subagent) = text(record.and_then(|record| record.get("subagent_id")))
                else {
                    return;
                };
                let Some(spawn) = self
                    .spawns
                    .iter_mut()
                    .find(|spawn| spawn.stream == stream && spawn.subagent == subagent)
                else {
                    return;
                };
                spawn.control_status =
                    text(record.and_then(|record| record.get("control_status"))).map(str::to_owned);
                if at.is_some() {
                    spawn.updated_at_ms = at;
                }
            }
            Some("subagent.control.result_ready") => {
                let record = value.pointer("/payload/record");
                let Some(subagent) = text(record.and_then(|record| record.get("subagent_id")))
                else {
                    return;
                };
                let Some(spawn) = self
                    .spawns
                    .iter_mut()
                    .find(|spawn| spawn.stream == stream && spawn.subagent == subagent)
                else {
                    return;
                };
                spawn.control_status = Some("resultReady".to_owned());
                spawn.error_kind = Some(
                    record
                        .and_then(|record| record.get("error_kind"))
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                );
                if at.is_some() {
                    spawn.updated_at_ms = at;
                }
            }
            _ => {}
        }
        // A stream whose usage record names another owner is not this
        // child's to read, however it was attested.
        if value.get("payload_type").and_then(Value::as_str) == Some("runtime.session")
            && let Some(owner) = value.pointer("/payload/event/record/owner")
            && owner.pointer("/session_id").and_then(Value::as_str) == Some(stream)
            && let (Some(expected), Some(owner_id)) = (
                self.owner.get(stream),
                owner.get("owner_id").and_then(Value::as_str),
            )
            && expected != owner_id
        {
            self.tainted.insert(stream.to_owned());
        }
    }

    fn spawn(&mut self, stream: &str, subagent: &str) -> &mut Spawn {
        if !self
            .spawns
            .iter()
            .any(|spawn| spawn.stream == stream && spawn.subagent == subagent)
        {
            self.spawns.push(Spawn {
                stream: stream.to_owned(),
                subagent: subagent.to_owned(),
                child_session: None,
                role: None,
                objective: None,
                agent_path: None,
                control_status: None,
                error_kind: None,
                spawned_at_ms: None,
                updated_at_ms: None,
            });
        }
        self.spawns
            .iter_mut()
            .find(|spawn| spawn.stream == stream && spawn.subagent == subagent)
            .expect("spawn just inserted")
    }
}

/// The child's words, in file order: its prompt, notes the person queued,
/// its answers and its tool calls with their outputs.
fn project(scan: &Scan, views: &mut Views<NativeChild>, id: &str, child: &str) {
    for value in &scan.lines {
        let stream = value
            .pointer("/stream/id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let at = at_ms(value);
        if stream == child {
            project_child(views, id, child, value, at);
        } else if value.pointer("/payload/event/kind").and_then(Value::as_str)
            == Some("inbox_item_queued")
        {
            let source = value.pointer("/payload/event/source");
            if source
                .and_then(|source| source.get("source"))
                .and_then(Value::as_str)
                == Some("subagent_input")
                && source
                    .and_then(|source| source.get("subagent_id"))
                    .and_then(Value::as_str)
                    == Some(id)
                && source
                    .and_then(|source| source.get("parent_session_id"))
                    .and_then(Value::as_str)
                    == Some(stream)
                && let (Some(body), Some(command)) = (
                    text(value.pointer("/payload/event/body")),
                    text(source.and_then(|source| source.get("command_id"))),
                )
            {
                views.push(
                    id,
                    item(
                        format!("note:{command}"),
                        child,
                        SubagentItemKind::UserMessage,
                        body.to_owned(),
                        at,
                        None,
                    ),
                );
            }
        }
    }
}

fn project_child(
    views: &mut Views<NativeChild>,
    id: &str,
    child: &str,
    value: &Value,
    at: Option<u64>,
) {
    let event = value.pointer("/payload/event").unwrap_or(&Value::Null);
    match event.get("kind").and_then(Value::as_str) {
        Some("started") => {
            if let Some(prompt) = text(event.get("prompt")) {
                views.push(
                    id,
                    item(
                        "prompt".to_owned(),
                        child,
                        SubagentItemKind::UserMessage,
                        prompt.to_owned(),
                        at,
                        None,
                    ),
                );
            }
        }
        Some("assistant_message_committed") => {
            if let Some(answer) = text(event.get("text")) {
                views.push(
                    id,
                    item(
                        event
                            .get("message_id")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                            .unwrap_or_else(|| format!("answer:{}", views_sequence(value))),
                        child,
                        SubagentItemKind::AssistantMessage,
                        answer.to_owned(),
                        at,
                        at,
                    ),
                );
            }
        }
        Some("assistant_tool_calls_committed") => {
            let calls = event
                .get("tool_calls")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for call in &calls {
                let (Some(name), Some(call_id)) = (
                    text(call.get("name")),
                    text(call.get("call_id")).filter(|id| {
                        crate::native_history::validate_opaque(id, "Muse Code tool id", 256).is_ok()
                    }),
                ) else {
                    continue;
                };
                views.push(
                    id,
                    item(
                        call_id.to_owned(),
                        child,
                        SubagentItemKind::Tool,
                        tool_title(name, call.get("args").and_then(Value::as_str)),
                        at,
                        None,
                    ),
                );
            }
        }
        Some("tool_result_batch_committed") => {
            let results = event
                .get("results")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for result in &results {
                let (Some(call_id), Some(output)) =
                    (text(result.get("tool_call_id")), text(result.get("text")))
                else {
                    continue;
                };
                views.push(
                    id,
                    item(
                        format!("result:{call_id}"),
                        child,
                        SubagentItemKind::Tool,
                        output.to_owned(),
                        at,
                        at,
                    ),
                );
            }
        }
        _ => {}
    }
}

/// A stable fallback when a message carries no id: its stream sequence.
fn views_sequence(value: &Value) -> String {
    value
        .get("sequence")
        .and_then(Value::as_u64)
        .map(|sequence| sequence.to_string())
        .unwrap_or_default()
}

fn item(
    id: String,
    turn: &str,
    kind: SubagentItemKind,
    text: String,
    started: Option<u64>,
    completed: Option<u64>,
) -> SubagentItem {
    SubagentItem {
        id,
        turn_id: turn.into(),
        kind,
        text,
        content_omitted: false,
        started_at_unix_ms: started,
        completed_at_unix_ms: completed,
    }
}

/// What the tool is, as the child described its call: `bash` carries a
/// `description` beside its `command`.
fn tool_title(name: &str, args: Option<&str>) -> String {
    let plain = name.replace('_', " ");
    let brief = args
        .and_then(|args| serde_json::from_str::<Value>(args).ok())
        .and_then(|args| {
            ["description", "command", "cmd"]
                .iter()
                .find_map(|key| text(args.get(*key)).map(str::to_owned))
        })
        .and_then(|brief| brief.lines().next().map(str::to_owned))
        .unwrap_or_else(|| plain.clone());
    let (brief, _) = clip(&brief, 240);
    if brief == plain {
        brief
    } else {
        format!("{plain}: {brief}")
    }
}

fn status(spawn: &Spawn) -> SubagentStatus {
    if let Some(error) = spawn.error_kind.as_ref() {
        return match error.as_deref() {
            None => SubagentStatus::Idle,
            Some(kind) if kind.contains("cancel") => SubagentStatus::Idle,
            Some(_) => SubagentStatus::Error,
        };
    }
    match spawn.control_status.as_deref() {
        Some("running" | "accepted") => SubagentStatus::Running,
        Some("resultReady") => SubagentStatus::Idle,
        Some(_) => SubagentStatus::Unknown,
        None => SubagentStatus::Unknown,
    }
}

fn apply(views: &mut Views<NativeChild>, scan: &Scan, selected: Option<&str>) {
    for spawn in &scan.spawns {
        if selected.is_some_and(|id| spawn.subagent != id) {
            continue;
        }
        // The attesting stream's owner is the parent: the conversation
        // itself, or the subagent whose child stream attested it. Spawn
        // records in any other stream are not this tree's.
        let parent = if spawn.stream == views.parent {
            views.parent.clone()
        } else if let Some(owner) = scan.owner.get(&spawn.stream) {
            owner.clone()
        } else {
            continue;
        };
        let name = match (spawn.role.as_deref(), spawn.objective.as_deref()) {
            (Some(role), Some(objective)) => objective
                .lines()
                .next()
                .map(|line| format!("{role}: {line}")),
            (Some(role), None) => Some(role.to_owned()),
            (None, Some(objective)) => objective.lines().next().map(str::to_owned),
            (None, None) => None,
        };
        views.insert(
            &spawn.subagent,
            &parent,
            name.as_deref(),
            NativeChild {
                child_session: spawn.child_session.clone().unwrap_or_default(),
            },
        );
        let Some(child) = views.child_mut(&spawn.subagent) else {
            continue;
        };
        if let Some(latest) = &spawn.child_session {
            child.source.child_session = latest.clone();
        }
        child.summary.task_id = Some(spawn.subagent.clone());
        if let Some(path) = spawn
            .agent_path
            .as_deref()
            .filter(|path| crate::native_history::validate_opaque(path, "agent path", 256).is_ok())
        {
            child.summary.agent_path = Some(path.to_owned());
        }
        // The child's own executed model, from its nested record; its
        // reasoning tier is recorded nowhere, so it stays unreported.
        if let Some(model) = spawn
            .child_session
            .as_deref()
            .and_then(|stream| scan.models.get(stream))
        {
            child.summary.model = Some(clip(model, 512).0);
        }
        child.summary.status = status(spawn);
        let times = spawn
            .child_session
            .as_deref()
            .and_then(|stream| scan.stream_times.get(stream));
        child.summary.created_at_unix_ms = spawn
            .spawned_at_ms
            .or_else(|| times.and_then(|times| times.0));
        child.summary.updated_at_unix_ms = spawn
            .updated_at_ms
            .max(times.and_then(|times| times.1))
            .or(child.summary.updated_at_unix_ms);
        child.summary.last_message_unavailable_reason = None;
    }
    for spawn in &scan.spawns {
        if selected.is_some_and(|id| spawn.subagent != id) {
            continue;
        }
        let current = views
            .child_mut(&spawn.subagent)
            .map(|child| child.source.child_session.clone());
        let Some(child_session) = spawn.child_session.as_deref().filter(|session| {
            current
                .as_deref()
                .is_some_and(|current| current == *session)
        }) else {
            no_preview(
                views,
                &spawn.subagent,
                "Muse Code has not started this child yet",
            );
            continue;
        };
        if scan.tainted.contains(child_session) {
            no_preview(
                views,
                &spawn.subagent,
                "Muse Code records disagree about this child's owner",
            );
            continue;
        }
        project(scan, views, &spawn.subagent, child_session);
        if scan.broken {
            no_preview(
                views,
                &spawn.subagent,
                "Muse Code session record has unreadable lines",
            );
        }
        let empty = views
            .read(&spawn.subagent)
            .map(|view| view.items.is_empty())
            .unwrap_or(true);
        if empty {
            no_preview(
                views,
                &spawn.subagent,
                "The child has not written anything yet",
            );
        }
    }
}

/// Why a child has no last message to show. Not named `unavailable`: the
/// interface's check of Tools & extensions' reasons reads every call so named.
fn no_preview(views: &mut Views<NativeChild>, id: &str, reason: &str) {
    views.omitted(id);
    if let Some(child) = views.child_mut(id) {
        child.summary.last_message_unavailable_reason = Some(reason.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PARENT: &str = "parent-session";
    const CHILD: &str = "child-session";
    /// 2026-10-10T20:23:27Z in milliseconds.
    const AT: u64 = 1_791_631_407_000;

    fn control(
        stream: &str,
        sequence: u64,
        at_ms: u64,
        payload_type: &str,
        record: Value,
    ) -> Value {
        json!({"schema_version": 1, "id": format!("r{sequence}"),
            "stream": {"kind": "session", "id": stream}, "sequence": sequence,
            "recorded_at": at_ms * 1000, "record_type": "event", "durability": "durable",
            "payload_type": payload_type, "payload_schema_version": 1,
            "payload": {"kind": "subagent_control", "record": record}})
    }

    fn event(stream: &str, sequence: u64, at_ms: u64, kind: &str, fields: Value) -> Value {
        let mut event = json!({"kind": kind});
        for (key, value) in fields.as_object().unwrap() {
            event[key] = value.clone();
        }
        json!({"schema_version": 1, "id": format!("r{sequence}"),
            "stream": {"kind": "session", "id": stream}, "sequence": sequence,
            "recorded_at": at_ms * 1000, "record_type": "event", "durability": "durable",
            "payload_type": "runtime.session", "payload_schema_version": 1,
            "payload": {"event": event}})
    }

    fn spawned(subagent: &str) -> Vec<Value> {
        vec![
            control(
                PARENT,
                1,
                AT,
                "subagent.control.spawn_accepted",
                json!({
                "subagent_id": subagent, "agent_path": "main/worker/1",
                "role": "worker", "objective": "Reply PEAR\nand nothing else",
                "parent_session_id": PARENT, "depth": 1}),
            ),
            control(
                PARENT,
                2,
                AT + 1,
                "subagent.control.start_attested",
                json!({
                "subagent_id": subagent, "subagent_session_id": CHILD}),
            ),
            control(
                PARENT,
                3,
                AT + 2,
                "subagent.control.status_updated",
                json!({"subagent_id": subagent, "control_status": "running"}),
            ),
        ]
    }

    /// A finished child, as 1.4.4 records it: prompt, an answer, one tool
    /// call with its output, a queued note, and the closing answer.
    fn finished() -> Vec<Value> {
        let mut lines = spawned("subagent-1");
        lines.extend([
            event(
                CHILD,
                1,
                AT + 3,
                "started",
                json!({"prompt": "Role: worker\nObjective: Reply PEAR"}),
            ),
            event(
                CHILD,
                2,
                AT + 4,
                "assistant_message_committed",
                json!({"message_id": "m1", "text": "Working on it"}),
            ),
            event(
                CHILD,
                3,
                AT + 5,
                "assistant_tool_calls_committed",
                json!({"tool_calls": [
                {"name": "bash", "call_id": "call-1",
                 "args": "{\"command\":\"sleep 1\",\"description\":\"Run sleep\"}"}]}),
            ),
            event(
                CHILD,
                4,
                AT + 6,
                "tool_result_batch_committed",
                json!({"results": [{"tool_call_id": "call-1", "text": "slept"}]}),
            ),
            event(
                PARENT,
                4,
                AT + 7,
                "inbox_item_queued",
                json!({
                "source": {"source": "subagent_input", "subagent_id": "subagent-1",
                    "parent_session_id": PARENT, "command_id": "note-1",
                    "input_kind": "send_message"},
                "body": "Also say PLUM"}),
            ),
            event(
                CHILD,
                5,
                AT + 8,
                "assistant_message_committed",
                json!({"message_id": "m2", "text": "PEAR"}),
            ),
            event(
                CHILD,
                6,
                AT + 9,
                "reasoning_committed",
                json!({"encrypted_content": "SECRET MUST NOT SHOW"}),
            ),
            control(
                PARENT,
                5,
                AT + 10,
                "subagent.control.result_ready",
                json!({"subagent_id": "subagent-1", "error_kind": null}),
            ),
        ]);
        lines
    }

    /// Scan `lines` as `PARENT`'s record and fold them into views that
    /// survive the round trip the live path takes.
    fn fold(lines: &[Value]) -> Views<NativeChild> {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("sessions/2026/10/10").join(PARENT);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.jsonl");
        std::fs::write(
            &path,
            lines
                .iter()
                .map(|line| line.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        let session = SessionId::new();
        let mut views = Views::load(root.path(), &session, PARENT).unwrap();
        let scan = scan_file(&root.path().join("sessions"), &path, PARENT).unwrap();
        apply(&mut views, &scan, None);
        views.save(root.path(), &session).unwrap();
        Views::load(root.path(), &session, PARENT).unwrap()
    }

    #[test]
    fn a_finished_child_reads_prompt_answers_tools_and_notes_in_order() {
        let views = fold(&finished());
        let list = views.list();
        assert!(!list.subagents_omitted);
        assert_eq!(list.subagents.len(), 1);
        let summary = &list.subagents[0];
        assert_eq!(summary.id, "subagent-1");
        assert_eq!(summary.parent_id, PARENT);
        assert_eq!(summary.name.as_deref(), Some("worker: Reply PEAR"));
        assert_eq!(summary.agent_path.as_deref(), Some("main/worker/1"));
        assert_eq!(summary.task_id.as_deref(), Some("subagent-1"));
        assert_eq!(summary.status, SubagentStatus::Idle);
        assert_eq!(summary.created_at_unix_ms, Some(AT));
        assert_eq!(summary.updated_at_unix_ms, Some(AT + 10));
        assert_eq!(
            summary
                .last_message
                .as_ref()
                .map(|message| message.text.as_str()),
            Some("PEAR")
        );
        assert_eq!(summary.last_message_unavailable_reason, None);

        let view = views.read("subagent-1").unwrap();
        assert!(!view.items_omitted);
        let texts: Vec<&str> = view.items.iter().map(|item| item.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Role: worker\nObjective: Reply PEAR",
                "Working on it",
                "bash: Run sleep",
                "slept",
                "Also say PLUM",
                "PEAR",
            ]
        );
        let kinds: Vec<SubagentItemKind> =
            view.items.iter().map(|item| item.kind.clone()).collect();
        assert_eq!(
            kinds,
            [
                SubagentItemKind::UserMessage,
                SubagentItemKind::AssistantMessage,
                SubagentItemKind::Tool,
                SubagentItemKind::Tool,
                SubagentItemKind::UserMessage,
                SubagentItemKind::AssistantMessage,
            ]
        );
        assert!(view.items.iter().all(|item| item.turn_id == CHILD));
        assert_eq!(view.items[0].started_at_unix_ms, Some(AT + 3));
        assert_eq!(view.items[5].completed_at_unix_ms, Some(AT + 8));
        assert!(!serde_json::to_string(&view).unwrap().contains("SECRET"));
        assert!(views.read("subagent-9").is_err());
    }

    /// The 1.4.7 layout: the child's words and its own model live in
    /// `subagent/<child>/session.jsonl` beside the parent's record, and
    /// only the spawn bindings stay in the parent's file.
    #[test]
    fn a_nested_child_reads_its_words_and_its_own_model() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("sessions/2026/10/10").join(PARENT);
        std::fs::create_dir_all(&dir).unwrap();
        let mut parent = spawned("subagent-1");
        parent.push(control(
            PARENT,
            5,
            AT + 10,
            "subagent.control.result_ready",
            json!({"subagent_id": "subagent-1", "error_kind": null}),
        ));
        std::fs::write(
            dir.join("session.jsonl"),
            parent
                .iter()
                .map(|line| line.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        let child_dir = dir.join("subagent").join(CHILD);
        std::fs::create_dir_all(&child_dir).unwrap();
        let child_lines = [
            json!({"schema_version": 1, "id": "c0",
                "stream": {"kind": "session", "id": CHILD}, "sequence": 0,
                "recorded_at": (AT + 2) * 1000, "record_type": "event", "durability": "durable",
                "payload_type": "run.model.configured", "payload_schema_version": 1,
                "payload": {"kind": "run_model", "record": {"model_id": "muse-spark-1.2-contributor"}}}),
            event(
                CHILD,
                1,
                AT + 3,
                "started",
                json!({"prompt": "Role: worker\nObjective: Reply PEAR"}),
            ),
            event(
                CHILD,
                2,
                AT + 4,
                "assistant_message_committed",
                json!({"message_id": "m1", "text": "PEAR"}),
            ),
            event(
                CHILD,
                3,
                AT + 5,
                "model_completed",
                json!({"model": "muse-spark-1.2-contributor"}),
            ),
        ];
        std::fs::write(
            child_dir.join("session.jsonl"),
            child_lines
                .iter()
                .map(|line| line.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        let session = SessionId::new();
        let mut views = Views::load(root.path(), &session, PARENT).unwrap();
        let scan = scan_file(
            &root.path().join("sessions"),
            &dir.join("session.jsonl"),
            PARENT,
        )
        .unwrap();
        apply(&mut views, &scan, None);
        let summary = &views.list().subagents[0];
        assert_eq!(summary.model.as_deref(), Some("muse-spark-1.2-contributor"));
        assert_eq!(summary.reasoning_effort, None);
        let view = views.read("subagent-1").unwrap();
        let texts: Vec<&str> = view.items.iter().map(|item| item.text.as_str()).collect();
        assert_eq!(texts, ["Role: worker\nObjective: Reply PEAR", "PEAR"]);
        assert_eq!(
            summary
                .last_message
                .as_ref()
                .map(|message| message.text.as_str()),
            Some("PEAR")
        );
    }

    #[test]
    fn statuses_follow_control_and_terminal_errors() {
        for (status, expected) in [
            ("running", SubagentStatus::Running),
            ("accepted", SubagentStatus::Running),
            ("resultReady", SubagentStatus::Idle),
            ("mysterious", SubagentStatus::Unknown),
        ] {
            let mut lines = spawned("subagent-1");
            lines.push(control(
                PARENT,
                9,
                AT + 9,
                "subagent.control.status_updated",
                json!({"subagent_id": "subagent-1", "control_status": status}),
            ));
            assert_eq!(fold(&lines).list().subagents[0].status, expected);
        }
        for (error, expected) in [
            (Value::Null, SubagentStatus::Idle),
            (json!("cancelled"), SubagentStatus::Idle),
            (json!("failed"), SubagentStatus::Error),
        ] {
            let mut lines = spawned("subagent-1");
            lines.push(control(
                PARENT,
                9,
                AT + 9,
                "subagent.control.result_ready",
                json!({"subagent_id": "subagent-1", "error_kind": error}),
            ));
            assert_eq!(fold(&lines).list().subagents[0].status, expected);
        }
        // Spawned but never attested: unknown, with the reason on it.
        let mut lines = spawned("subagent-1");
        lines.drain(1..3);
        let views = fold(&lines);
        let summary = &views.list().subagents[0];
        assert_eq!(summary.status, SubagentStatus::Unknown);
        assert_eq!(
            summary.last_message_unavailable_reason.as_deref(),
            Some("Muse Code has not started this child yet")
        );
    }

    #[test]
    fn foreign_and_mismatched_records_are_never_read() {
        let mut lines = finished();
        // Another owner's usage record on the child stream taints it.
        lines.push(event(
            CHILD,
            7,
            AT + 11,
            "goal_usage_attribution",
            json!({
            "record": {"owner": {"owner_id": "subagent-9", "session_id": CHILD}}}),
        ));
        let views = fold(&lines);
        let view = views.read("subagent-1").unwrap();
        assert!(view.items.is_empty());
        assert!(view.items_omitted);
        assert_eq!(
            view.subagent.last_message_unavailable_reason.as_deref(),
            Some("Muse Code records disagree about this child's owner")
        );

        // A spawn claimed for another parent, and the parent's own id as
        // a child stream, are skipped.
        let mut lines = finished();
        lines.push(control(
            PARENT,
            9,
            AT + 11,
            "subagent.control.spawn_accepted",
            json!({"subagent_id": "subagent-9", "parent_session_id": "another-parent"}),
        ));
        lines.push(control(
            PARENT,
            10,
            AT + 12,
            "subagent.control.start_attested",
            json!({"subagent_id": "subagent-9", "subagent_session_id": PARENT}),
        ));
        // A result envelope and a note for another child are not notes.
        lines.push(event(
            PARENT,
            11,
            AT + 13,
            "inbox_item_queued",
            json!({
            "source": {"source": "subagent_result", "subagent_id": "subagent-1",
                "parent_session_id": PARENT, "command_id": "envelope-1"},
            "body": "ENVELOPE MUST NOT SHOW"}),
        ));
        lines.push(event(
            PARENT,
            12,
            AT + 14,
            "inbox_item_queued",
            json!({
            "source": {"source": "subagent_input", "subagent_id": "subagent-9",
                "parent_session_id": PARENT, "command_id": "note-9"},
            "body": "FOREIGN NOTE MUST NOT SHOW"}),
        ));
        let views = fold(&lines);
        assert_eq!(views.list().subagents.len(), 1);
        let text = serde_json::to_string(&views.read("subagent-1").unwrap()).unwrap();
        assert!(!text.contains("MUST NOT SHOW"), "{text}");
    }

    #[test]
    fn broken_lines_and_empty_children_are_marked_not_dropped() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("sessions/2026/10/10").join(PARENT);
        std::fs::create_dir_all(&dir).unwrap();
        let mut text = finished()
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        text.push_str("\n{not json");
        std::fs::write(dir.join("session.jsonl"), text).unwrap();
        let session = SessionId::new();
        let mut views = Views::load(root.path(), &session, PARENT).unwrap();
        let scan = scan_file(
            &root.path().join("sessions"),
            &dir.join("session.jsonl"),
            PARENT,
        )
        .unwrap();
        assert!(scan.broken);
        apply(&mut views, &scan, None);
        let view = views.read("subagent-1").unwrap();
        assert!(view.items_omitted);
        assert!(view.subagent.last_message_unavailable_reason.is_some());
        // The readable words still show.
        assert!(serde_json::to_string(&view).unwrap().contains("PEAR"));

        // Attested but silent: an empty read with the reason on it.
        let views = fold(&spawned("subagent-1"));
        let view = views.read("subagent-1").unwrap();
        assert!(view.items.is_empty());
        assert!(view.items_omitted);
        assert_eq!(
            view.subagent.last_message_unavailable_reason.as_deref(),
            Some("The child has not written anything yet")
        );
    }

    #[test]
    fn record_paths_are_validated() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().join("sessions");
        // Missing entirely.
        assert!(sessions_file(root.path(), PARENT).is_err());
        let dir = base.join("2026/10/10").join(PARENT);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("session.jsonl"), "").unwrap();
        // A file for another conversation is not this one's.
        assert!(scan_file(&base, &dir.join("session.jsonl"), "another-parent").is_err());
        // Neither is a symlink escape.
        let outside = root.path().join("outside.jsonl");
        std::fs::write(&outside, "").unwrap();
        let link = dir.join("linked.jsonl");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        #[cfg(unix)]
        assert!(scan_file(&base, &link, PARENT).is_err());
        // Two dates holding the same id is ambiguous.
        let other = base.join("2026/10/11").join(PARENT);
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("session.jsonl"), "").unwrap();
        assert!(sessions_file(root.path(), PARENT).is_err());
        // An unreadably large record is refused without reading it.
        let big = base.join("2026/10/10").join("big-parent");
        std::fs::create_dir_all(&big).unwrap();
        let file = std::fs::File::create(big.join("session.jsonl")).unwrap();
        file.set_len(MAX_SCAN_BYTES + 1).unwrap();
        assert!(scan_file(&base, &big.join("session.jsonl"), "big-parent").is_err());
    }

    #[test]
    fn nested_attestations_keep_their_direct_parent() {
        let mut lines = spawned("subagent-1");
        lines.extend([
            event(CHILD, 1, AT + 3, "started", json!({"prompt": "Do it"})),
            control(
                CHILD,
                2,
                AT + 4,
                "subagent.control.spawn_accepted",
                json!({
                "subagent_id": "subagent-2", "role": "helper",
                "objective": "Help out", "parent_session_id": CHILD}),
            ),
            control(
                CHILD,
                3,
                AT + 5,
                "subagent.control.start_attested",
                json!({
                "subagent_id": "subagent-2", "subagent_session_id": "grandchild"}),
            ),
            event(
                "grandchild",
                1,
                AT + 6,
                "started",
                json!({"prompt": "Role: helper\nObjective: Help out"}),
            ),
            event(
                "grandchild",
                2,
                AT + 7,
                "assistant_message_committed",
                json!({"message_id": "g1", "text": "Helped"}),
            ),
        ]);
        let views = fold(&lines);
        assert_eq!(views.list().subagents.len(), 2);
        let nested = views.read("subagent-2").unwrap();
        assert_eq!(nested.subagent.parent_id, "subagent-1");
        assert_eq!(nested.subagent.name.as_deref(), Some("helper: Help out"));
        assert!(serde_json::to_string(&nested).unwrap().contains("Helped"));
        // A spawn in a stream no one owns is not this tree's.
        let mut lines = spawned("subagent-1");
        lines.push(control(
            "stray-stream",
            1,
            AT + 3,
            "subagent.control.spawn_accepted",
            json!({"subagent_id": "subagent-9", "parent_session_id": "stray-stream"}),
        ));
        assert_eq!(fold(&lines).list().subagents.len(), 1);
    }

    #[test]
    fn unusable_times_stay_absent_and_ids_fall_back() {
        let mut lines = spawned("subagent-1");
        lines.extend([
            event(CHILD, 1, 0, "started", json!({"prompt": "Do it"})),
            event(
                CHILD,
                2,
                99_999_999_999_999,
                "assistant_message_committed",
                json!({"text": "Late answer"}),
            ),
        ]);
        let views = fold(&lines);
        let view = views.read("subagent-1").unwrap();
        assert_eq!(view.items[0].started_at_unix_ms, None);
        // No message id: the stream sequence stands in, stably.
        assert_eq!(view.items[1].id, "answer:2");
        assert_eq!(view.items[1].started_at_unix_ms, None);
        // Empty words and anonymous tools are skipped.
        let mut lines = spawned("subagent-1");
        lines.extend([
            event(
                CHILD,
                1,
                AT + 3,
                "assistant_message_committed",
                json!({"message_id": "m1", "text": "  "}),
            ),
            event(
                CHILD,
                2,
                AT + 4,
                "assistant_tool_calls_committed",
                json!({"tool_calls": [{"name": "  "}, {"call_id": "  "}]}),
            ),
            event(
                CHILD,
                3,
                AT + 5,
                "assistant_message_committed",
                json!({"message_id": "m2", "text": "Real answer"}),
            ),
        ]);
        let views = fold(&lines);
        let view = views.read("subagent-1").unwrap();
        assert_eq!(view.items.len(), 1);
        assert_eq!(view.items[0].text, "Real answer");
    }
}
