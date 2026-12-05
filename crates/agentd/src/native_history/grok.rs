//! Grok Build's own history, read through `session/list` and a replaying
//! `session/load` in a short-lived `grok agent stdio` (1.0.40, measured
//! offline against a loopback models endpoint on 2026-09-24). Loading into a
//! reader leaves a session another Grok holds usable, and the reader closes
//! what it loaded. Grok does not lock sessions, which the read says.
//! Deleting one conversation is `_x.ai/session/delete` on a reader that does
//! not load it (1.0.46). An open Synchord conversation is deleted
//! on the process that holds it, because a side process's delete lets the
//! holder's next prompt write the directory again.
//!
//! A text query does not ask Grok. Installed 1.0.50 answers
//! `_x.ai/session/search`, and that call builds `session_search.sqlite`.
//! A session directory written into an isolated home was not in that index.
//! Search reads `summary.json` (`generated_title`) and `chat_history.jsonl`
//! user and assistant bodies under the same `~/.grok/sessions` tree the
//! subagent check already walks. A user body is a string or a list of
//! `{text}` blocks (1.0.50).
//!
//! 2.x (2.0.6) answers the same calls, and keeps its conversations
//! elsewhere: `~/.grok/agent-host/sessions/<id>`, or
//! `~/.grok/daemon/run/<profile>/sessions/<id>` in the strict and minimal
//! sandboxes. It lists 1.x's as well, and goes on with one in its own record,
//! which 1.x's has nothing of. It opens a conversation in one process at a
//! time: a load from another is refused, naming the process that has it.

#[cfg(not(windows))]
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use synchord_protocol::{
    AgentKind, AgentPath, ListNativeSessionsResponse, NativeSessionIdentity, NativeSessionSummary,
    ReadNativeSessionResponse, RpcTransportError, SessionEvent, SessionEventKind, SessionId,
    SessionTransport, TurnId, TurnStatus,
};

use super::peer::{HistoryReader, UpdateTail};

#[cfg(windows)]
mod windows_holders;
#[cfg(windows)]
pub(crate) use windows_holders::OwnHost;

const LIST_PAGES: usize = 20;
const MAX_SESSIONS_PER_PAGE: usize = 500;
const MAX_DISK_UPDATES_BYTES: u64 = 32 * 1024 * 1024;
const NOT_LOCKED: &str = "Grok Build does not lock its sessions: if this conversation is still open in Grok, continuing it here and there writes both into one history.";
#[cfg(not(windows))]
const OPEN_IN_GROK_PROCESS: &str = "This Grok Build conversation is open in another Grok Build process (process {pid}); finish or close it there before continuing or deleting it here.";
#[cfg(windows)]
const OPEN_IN_GROK_PROCESS: &str = "Another process (process {pid}) has files open for this Grok Build conversation. Close those files before continuing or deleting the conversation here.";

/// 2.x's refusal, where the process that has the conversation is not
/// Synchord's: continuing it and deleting it are refused too.
const HELD_IN_2X: &str = "This Grok Build conversation is open in another Grok Build process (process {pid}), and Grok Build 2.x opens a conversation in one process at a time. Close it there to read it here.";
const HELD_IN_2X_BY_UNKNOWN: &str = "This Grok Build conversation is open in another Grok Build process, and Grok Build 2.x opens a conversation in one process at a time. Close it there to read it here.";
/// The same, where it was to be opened rather than read.
const NOT_OPENED_IN_2X: &str = "This Grok Build conversation is open in another Grok Build process (process {pid}), and Grok Build 2.x opens a conversation in one process at a time. Close it there, then open it here again.";
const NOT_OPENED_IN_2X_BY_UNKNOWN: &str = "This Grok Build conversation is open in another Grok Build process, and Grok Build 2.x opens a conversation in one process at a time. Close it there, then open it here again.";
const NOT_SEARCHED_IN_2X: &str =
    "Grok Build 2.x did not search its own conversations, so some may be missing here.";

/// Why a conversation could not be read.
#[derive(Debug)]
pub(super) enum Unread {
    /// 2.x has it open in another process, Synchord's own included.
    Held {
        session: Box<NativeSessionSummary>,
        pid: Option<u32>,
    },
    Failed(String),
}

impl From<String> for Unread {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

impl From<&str> for Unread {
    fn from(error: &str) -> Self {
        Self::Failed(error.to_owned())
    }
}

/// What to say of a conversation `Unread::Held` by a process that is not
/// Synchord's.
pub(super) fn held_elsewhere(pid: Option<u32>) -> String {
    match pid {
        Some(pid) => HELD_IN_2X.replace("{pid}", &pid.to_string()),
        None => HELD_IN_2X_BY_UNKNOWN.to_owned(),
    }
}

/// What to say instead of opening a conversation that another process has
/// open, or nothing where `error` is another failure.
pub(crate) fn not_opened(error: &RpcTransportError) -> Option<String> {
    Some(match held_by(error)? {
        Some(pid) => NOT_OPENED_IN_2X.replace("{pid}", &pid.to_string()),
        None => NOT_OPENED_IN_2X_BY_UNKNOWN.to_owned(),
    })
}

/// The process 2.x names when it refuses to open a conversation another has:
/// `data.code` says so, and only `data.message` has the process (2.0.6). An
/// error that is not that refusal is `None`.
fn held_by(error: &RpcTransportError) -> Option<Option<u32>> {
    let RpcTransportError::Remote {
        data: Some(data), ..
    } = error
    else {
        return None;
    };
    if data.get("code").and_then(Value::as_str) != Some("held_by_other_process") {
        return None;
    }
    let pid = data
        .get("message")
        .and_then(Value::as_str)
        .and_then(|message| message.split_once("(pid "))
        .and_then(|(_, rest)| rest.split_once(')'))
        .and_then(|(pid, _)| pid.parse().ok());
    Some(pid)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ExternalHolder {
    pub(super) pid: u32,
}

impl ExternalHolder {
    pub(super) fn said(self) -> String {
        OPEN_IN_GROK_PROCESS.replace("{pid}", &self.pid.to_string())
    }
}

fn summary(session: &Value) -> Result<NativeSessionSummary, String> {
    let id = session
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or("Grok Build listed a session without an ID")?;
    let identity = NativeSessionIdentity {
        agent: AgentKind::Grok,
        transport: SessionTransport::Acp,
        native_session_id: id.to_owned(),
    };
    super::validate_identity(&identity)?;
    let title = session
        .get("title")
        .and_then(Value::as_str)
        .filter(|title| !title.trim().is_empty())
        .unwrap_or(id);
    Ok(NativeSessionSummary {
        identity,
        title: title.chars().take(256).collect(),
        workspace_path: session
            .get("cwd")
            .and_then(Value::as_str)
            .filter(|cwd| !cwd.is_empty())
            .map(AgentPath::new)
            .transpose()
            .map_err(|error| error.to_string())?,
        updated_at: session
            .get("updatedAt")
            .and_then(Value::as_str)
            .map(|at| at.chars().take(64).collect()),
        model: None,
        busy: false,
        imported_session_id: None,
        snippet: None,
        source_name: None,
        source_id: None,
        source_workspace_path: None,
        archived: false,
        copy_to_continue_unavailable_reason: None,
        hidden_reason: None,
    })
}

async fn list_page(reader: &HistoryReader, cursor: Option<&str>) -> Result<Value, String> {
    let mut params = json!({});
    if let Some(cursor) = cursor {
        params["cursor"] = json!(cursor);
    }
    let page = tokio::time::timeout(
        Duration::from_secs(20),
        reader.rpc.call("session/list", params),
    )
    .await
    .map_err(|_| "Grok Build did not list its sessions in time".to_owned())?
    .map_err(|error| format!("Grok Build could not list its sessions: {error}"))?;
    if page
        .get("sessions")
        .and_then(Value::as_array)
        .is_some_and(|sessions| sessions.len() > MAX_SESSIONS_PER_PAGE)
    {
        return Err("Grok Build returned an oversized history page".into());
    }
    Ok(page)
}

const SEARCH_PAGE: usize = 50;
const SEARCH_MAX_SESSIONS: usize = 2_000;
const SEARCH_MAX_BYTES: u64 = 8 * 1024 * 1024;
const SEARCH_MAX_TIME: Duration = Duration::from_secs(5);
const CURSOR_PREFIX: &str = "grok:v1:";
const MAX_QUERY_BYTES: usize = 1024;

struct SearchBudget {
    max_sessions: usize,
    max_bytes: u64,
    max_time: Duration,
    page: usize,
}

fn production_budget() -> SearchBudget {
    SearchBudget {
        max_sessions: SEARCH_MAX_SESSIONS,
        max_bytes: SEARCH_MAX_BYTES,
        max_time: SEARCH_MAX_TIME,
        page: SEARCH_PAGE,
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    offset: usize,
    query: String,
}

impl Cursor {
    fn parse(cursor: Option<&str>, query: Option<&str>) -> Result<Self, String> {
        let query = query.unwrap_or_default();
        if query.len() > MAX_QUERY_BYTES || query.chars().any(char::is_control) {
            return Err("Invalid Grok Build history search (maximum 1024 bytes)".into());
        }
        let query = query.trim().to_lowercase();
        let Some(cursor) = cursor else {
            return Ok(Self { offset: 0, query });
        };
        let parsed: Self = cursor
            .strip_prefix(CURSOR_PREFIX)
            .and_then(|text| URL_SAFE_NO_PAD.decode(text).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .ok_or("Invalid Grok Build history cursor")?;
        if parsed.offset > SEARCH_MAX_SESSIONS || parsed.query != query {
            return Err(
                "Grok Build history cursor does not match this search; refresh the catalog".into(),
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

#[derive(Clone, Copy)]
enum Stop {
    Sessions,
    Bytes,
    Time,
}

impl Stop {
    fn reason(self) -> &'static str {
        match self {
            Self::Sessions => "session limit",
            Self::Bytes => "byte limit",
            Self::Time => "time limit",
        }
    }
}

struct Found {
    updated: Option<DateTime<Utc>>,
    summary: NativeSessionSummary,
}

fn search_note(stop: Stop, last_id: Option<&str>, examined: usize) -> String {
    match last_id {
        Some(id) => format!(
            "Grok Build history search stopped at session {id} after reading {examined} sessions ({}). Later sessions were not searched.",
            stop.reason()
        ),
        None => format!(
            "Grok Build history search stopped before the first session ({}). Later sessions were not searched.",
            stop.reason()
        ),
    }
}

/// Read a regular file, counting bytes against `budget`. A symlink is not a
/// file and is not opened. `hit` means the budget ended before the file did.
fn read_capped(path: &Path, budget: &mut u64) -> std::io::Result<Option<(Vec<u8>, bool)>> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.file_type().is_file() {
        return Ok(None);
    }
    if *budget == 0 {
        return Ok(Some((Vec::new(), true)));
    }
    let mut file = std::fs::File::open(path)?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        if *budget == 0 {
            return Ok(Some((buf, true)));
        }
        let want = chunk.len().min(*budget as usize);
        let read = file.read(&mut chunk[..want])?;
        if read == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..read]);
        *budget -= read as u64;
    }
    if *budget == 0 {
        let mut extra = [0u8; 1];
        if file.read(&mut extra)? == 1 {
            return Ok(Some((buf, true)));
        }
    }
    Ok(Some((buf, false)))
}

fn session_dirs(root: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let Ok(workspaces) = std::fs::read_dir(root) else {
        return paths;
    };
    let mut workspaces: Vec<_> = workspaces.flatten().collect();
    workspaces.sort_by_key(|entry| entry.file_name());
    for workspace in workspaces {
        if !is_directory(&workspace.path()) {
            continue;
        }
        let Ok(sessions) = std::fs::read_dir(workspace.path()) else {
            continue;
        };
        let mut sessions: Vec<_> = sessions.flatten().collect();
        sessions.sort_by_key(|entry| entry.file_name());
        for session in sessions {
            // One level under the workspace. `subagents/<id>` is deeper and
            // is not a history row (`session/list` omits it).
            if is_directory(&session.path()) {
                paths.push(session.path());
            }
        }
    }
    paths
}

/// User and assistant message bodies. A read that stopped inside a line drops
/// that partial line, so a cut JSON object is not searched.
fn message_texts(bytes: &[u8], truncated: bool) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let mut lines: Vec<&str> = text.split('\n').collect();
    // The empty tail after the last newline, or the line the read cut.
    if truncated || lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    let mut texts = Vec::new();
    for line in lines {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
        if kind != "user" && kind != "assistant" {
            continue;
        }
        let Some(content) = value.get("content") else {
            continue;
        };
        // 1.0.50 writes a user turn as a list of `{type, text}` blocks.
        // Assistant turns are still a string. Other block fields are not the body.
        match content {
            Value::String(text) => texts.push(text.clone()),
            Value::Array(items) => {
                for item in items {
                    if let Some(text) = item.get("text").and_then(Value::as_str) {
                        texts.push(text.to_owned());
                    } else if let Some(text) = item.as_str() {
                        texts.push(text.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    texts
}

fn matches_query(query: &str, title: &str, messages: &[String]) -> bool {
    title.to_lowercase().contains(query)
        || messages
            .iter()
            .any(|message| message.to_lowercase().contains(query))
}

fn search_catalog(
    root: &Path,
    cursor: Cursor,
    budget: SearchBudget,
) -> Result<ListNativeSessionsResponse, String> {
    let started = Instant::now();
    let mut remaining = budget.max_bytes;
    let mut examined = 0usize;
    let mut stop: Option<Stop> = None;
    let mut last_id: Option<String> = None;
    let mut found = Vec::new();
    if is_directory(root) {
        for path in session_dirs(root) {
            if examined >= budget.max_sessions {
                stop = Some(Stop::Sessions);
                break;
            }
            if started.elapsed() >= budget.max_time {
                stop = Some(Stop::Time);
                break;
            }
            if remaining == 0 {
                stop = Some(Stop::Bytes);
                break;
            }
            let id = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("")
                .to_owned();
            if super::validate_opaque(&id, "native session ID", 1024).is_err() {
                continue;
            }
            examined += 1;
            last_id = Some(id.clone());
            let summary_bytes = read_capped(&path.join("summary.json"), &mut remaining)
                .ok()
                .flatten();
            let summary_hit = summary_bytes.as_ref().is_some_and(|(_, hit)| *hit);
            let summary: Value = summary_bytes
                .as_ref()
                .and_then(|(bytes, _)| serde_json::from_slice(bytes).ok())
                .unwrap_or(Value::Null);
            let chat = read_capped(&path.join("chat_history.jsonl"), &mut remaining)
                .ok()
                .flatten();
            let chat_hit = chat.as_ref().is_some_and(|(_, hit)| *hit);
            let messages = chat
                .as_ref()
                .map(|(bytes, hit)| message_texts(bytes, *hit))
                .unwrap_or_default();
            let title = summary
                .get("generated_title")
                .and_then(Value::as_str)
                .filter(|title| !title.trim().is_empty())
                .unwrap_or(id.as_str());
            let title: String = title.chars().take(256).collect();
            if matches_query(&cursor.query, &title, &messages) {
                let updated_at = summary
                    .get("updated_at")
                    .and_then(Value::as_str)
                    .map(|at| at.chars().take(64).collect());
                let updated = updated_at.as_deref().and_then(|at| {
                    DateTime::parse_from_rfc3339(at)
                        .ok()
                        .map(|time| time.with_timezone(&Utc))
                });
                let workspace = summary
                    .pointer("/info/cwd")
                    .and_then(Value::as_str)
                    .filter(|cwd| !cwd.chars().any(char::is_control))
                    .map(AgentPath::new)
                    .transpose()
                    .ok()
                    .flatten();
                let identity = NativeSessionIdentity {
                    agent: AgentKind::Grok,
                    transport: SessionTransport::Acp,
                    native_session_id: id,
                };
                found.push(Found {
                    updated,
                    summary: NativeSessionSummary {
                        identity,
                        title,
                        workspace_path: workspace,
                        updated_at,
                        model: None,
                        busy: false,
                        imported_session_id: None,
                        snippet: None,
                        source_name: None,
                        source_id: None,
                        source_workspace_path: None,
                        archived: false,
                        copy_to_continue_unavailable_reason: None,
                        hidden_reason: None,
                    },
                });
            }
            if summary_hit || chat_hit || remaining == 0 {
                stop = Some(Stop::Bytes);
                break;
            }
        }
    }
    found.sort_by(|left, right| {
        right.updated.cmp(&left.updated).then_with(|| {
            left.summary
                .identity
                .native_session_id
                .cmp(&right.summary.identity.native_session_id)
        })
    });
    let end = cursor.offset.saturating_add(budget.page);
    let next_cursor = if found.len() > end {
        Some(
            Cursor {
                offset: end,
                query: cursor.query,
            }
            .encode()?,
        )
    } else {
        None
    };
    let notes = stop
        .map(|stop| search_note(stop, last_id.as_deref(), examined))
        .into_iter()
        .collect();
    Ok(ListNativeSessionsResponse {
        notes,
        sessions: found
            .into_iter()
            .skip(cursor.offset)
            .take(budget.page)
            .map(|row| row.summary)
            .collect(),
        next_cursor,
    })
}

const SUMMARY_CAP: u64 = 64 * 1024;

fn read_summary_file(path: &Path) -> Option<Value> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > SUMMARY_CAP {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// A conversation `session/list` can omit and the history catalog should keep.
///
/// An unprompted `session/new` has no message count and no title; the vendor
/// omits that directory. Windows 1.0.70 kept `num_messages` at 0 while
/// `num_chat_messages` counted the chat, and `session/list` omitted those
/// rows too. A subagent kind, or `hidden: true`, stays out.
fn history_row(id: &str, summary: &Value) -> Option<NativeSessionSummary> {
    if super::validate_opaque(id, "native session ID", 1024).is_err() {
        return None;
    }
    let kind = summary
        .get("session_kind")
        .and_then(Value::as_str)
        .unwrap_or("");
    if kind.starts_with("subagent") || summary.get("hidden").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    let messages = summary
        .get("num_messages")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let chat = summary
        .get("num_chat_messages")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let generated = summary
        .get("generated_title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let session_summary = summary
        .get("session_summary")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if messages == 0 && chat == 0 && generated.is_empty() && session_summary.is_empty() {
        return None;
    }
    let title: String = if !generated.is_empty() {
        generated
    } else if !session_summary.is_empty() {
        session_summary
    } else {
        id
    }
    .chars()
    .take(256)
    .collect();
    let updated_at = summary
        .get("updated_at")
        .and_then(Value::as_str)
        .map(|at| at.chars().take(64).collect());
    let workspace_path = summary
        .pointer("/info/cwd")
        .and_then(Value::as_str)
        .filter(|cwd| !cwd.is_empty() && !cwd.chars().any(char::is_control))
        .map(AgentPath::new)
        .transpose()
        .ok()
        .flatten();
    Some(NativeSessionSummary {
        identity: NativeSessionIdentity {
            agent: AgentKind::Grok,
            transport: SessionTransport::Acp,
            native_session_id: id.to_owned(),
        },
        title,
        workspace_path,
        updated_at,
        model: None,
        busy: false,
        imported_session_id: None,
        snippet: None,
        source_name: None,
        source_id: None,
        source_workspace_path: None,
        archived: false,
        copy_to_continue_unavailable_reason: None,
        hidden_reason: None,
    })
}

fn disk_history(root: &Path, already: &[String]) -> Vec<NativeSessionSummary> {
    let mut found = Vec::new();
    for path in session_dirs(root) {
        let Some(id) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if already.iter().any(|known| known == id) {
            continue;
        }
        let Some(summary) = read_summary_file(&path.join("summary.json")) else {
            continue;
        };
        if summary
            .pointer("/info/id")
            .and_then(Value::as_str)
            .is_some_and(|file_id| file_id != id)
        {
            continue;
        }
        if let Some(row) = history_row(id, &summary) {
            found.push(row);
        }
    }
    found.sort_by(|left, right| {
        right.updated_at.cmp(&left.updated_at).then_with(|| {
            left.identity
                .native_session_id
                .cmp(&right.identity.native_session_id)
        })
    });
    found
}

/// `session/load` target for an id the vendor list did not return.
/// The cwd is the stored spelling, including when this operating system
/// would not accept it as an `AgentPath`.
fn disk_load_target(root: &Path, id: &str) -> Option<(NativeSessionSummary, String)> {
    disk_session_entry(root, id).map(|(row, cwd, _)| (row, cwd))
}

fn disk_session_entry(root: &Path, id: &str) -> Option<(NativeSessionSummary, String, PathBuf)> {
    if reject_session_id(id).is_err() || subagent_directory(root, id) {
        return None;
    }
    for path in session_dirs(root) {
        if path.file_name().and_then(|name| name.to_str()) != Some(id) {
            continue;
        }
        let summary = read_summary_file(&path.join("summary.json"))?;
        if summary
            .pointer("/info/id")
            .and_then(Value::as_str)
            .is_some_and(|file_id| file_id != id)
        {
            continue;
        }
        let kind = summary
            .get("session_kind")
            .and_then(Value::as_str)
            .unwrap_or("");
        if kind.starts_with("subagent")
            || summary.get("hidden").and_then(Value::as_bool) == Some(true)
        {
            return None;
        }
        let cwd = summary
            .pointer("/info/cwd")
            .and_then(Value::as_str)
            .filter(|cwd| !cwd.is_empty() && !cwd.chars().any(char::is_control))?
            .to_owned();
        // A title makes the husk check pass. Search can open a row the catalog skips.
        let row = history_row(id, &summary).or_else(|| {
            let mut titled = summary.clone();
            titled["generated_title"] = Value::String(id.to_owned());
            history_row(id, &titled)
        })?;
        return Some((row, cwd, path));
    }
    None
}

pub(super) async fn list(
    cursor: Option<String>,
    query: Option<String>,
) -> Result<ListNativeSessionsResponse, String> {
    let raw = query.unwrap_or_default();
    if raw.trim().is_empty() {
        if cursor
            .as_deref()
            .is_some_and(|cursor| cursor.starts_with(CURSOR_PREFIX))
        {
            return Err(
                "Grok Build history cursor does not match this search; refresh the catalog".into(),
            );
        }
    } else {
        let first = cursor.is_none();
        let parsed = Cursor::parse(cursor.as_deref(), Some(raw.as_str()))?;
        let root = sessions_root().ok_or("Grok Build has no absolute home directory here")?;
        let on_2x = {
            let root = root.clone();
            tokio::task::spawn_blocking(move || !stores_of_2x(&root).is_empty())
                .await
                .map_err(|error| error.to_string())?
        };
        let found = if first && on_2x {
            Some(search_2x(&raw).await)
        } else {
            None
        };
        return tokio::task::spawn_blocking(move || {
            let mut result = search_catalog(&root, parsed, production_budget())?;
            add_search_of_2x(&root, &raw, found, &mut result);
            mark_live_holders(&mut result, &root);
            Ok(result)
        })
        .await
        .map_err(|error| error.to_string())?;
    }
    let reader = HistoryReader::launch(AgentKind::Grok).await?;
    let page = list_page(&reader, cursor.as_deref()).await;
    reader.close().await;
    let page = page?;
    let next_cursor = page
        .get("nextCursor")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Some(cursor) = &next_cursor {
        super::validate_opaque(cursor, "history cursor", 4096)?;
    }
    let sessions = page
        .get("sessions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(summary)
        .collect::<Result<Vec<_>, _>>()?;
    // Windows 1.0.70 `session/list` (`{}` and `{cwd}`) answered no rows for
    // two on-disk conversations. Linux 1.0.40 lists every session in one
    // page. Add the disk rows that page omitted, and only once the vendor
    // page has no further cursor, so a later page is not repeated.
    let result = ListNativeSessionsResponse {
        notes: Vec::new(),
        sessions,
        next_cursor,
    };
    let Some(root) = sessions_root() else {
        #[cfg(windows)]
        if !result.sessions.is_empty() {
            let mut result = result;
            result.notes.push(windows_holders::CATALOG_UNCHECKED.into());
            return Ok(result);
        }
        return Ok(result);
    };
    tokio::task::spawn_blocking(move || {
        let mut result = result;
        if result.next_cursor.is_none() {
            let known: Vec<String> = result
                .sessions
                .iter()
                .map(|row| row.identity.native_session_id.clone())
                .collect();
            result.sessions.extend(disk_history(&root, &known));
            result.sessions.extend(sandboxed_history(&root, &known));
        }
        mark_live_holders(&mut result, &root);
        result
    })
    .await
    .map_err(|error| error.to_string())
}

/// Preview or read one Grok Build conversation without mutating its directory.
///
/// On Grok Build 1.0.89, `session/load` + `session/close` on a `HistoryReader`
/// rewrites `summary.json` (`num_messages`, `updated_at`, `last_active_at`,
/// `attempt_id`), `prompt_context.json` and `system_prompt.txt`/`chat_history.jsonl`
/// mtimes, and appends a `background_tasks` entry to `updates.jsonl` — even
/// while another Grok process holds the session open. Reading `summary.json`
/// and `updates.jsonl` directly from disk leaves every file and timestamp
/// untouched and starts no child process. `HistoryReader` remains the fallback
/// only when `updates.jsonl` is absent on disk (such as RPC-only stand-ins),
/// and the way to read a conversation 2.x keeps.
pub(super) async fn read(
    identity: &NativeSessionIdentity,
) -> Result<ReadNativeSessionResponse, Unread> {
    reject_session_id(&identity.native_session_id)?;
    if let Some(root) = sessions_root() {
        let id = identity.native_session_id.clone();
        let read = tokio::task::spawn_blocking(move || {
            if kept_by_2x(&root, &id).is_some() {
                return Ok(None);
            }
            read_disk_session(&root, &id)
        });
        if let Some(response) = read.await.map_err(|error| error.to_string())?? {
            return Ok(response);
        }
    }
    // Reading via session/load can write the native record. An unavailable
    // or busy holder check still allows the disk-only preview above.
    #[cfg(windows)]
    ensure_unheld(&identity.native_session_id).await?;
    let sandbox = sandbox_of(&identity.native_session_id).await?;
    let reader = HistoryReader::launch_grok(sandbox.as_deref()).await?;
    let result = read_with(&reader, identity).await;
    reader.close().await;
    result
}

/// Whether the Grok Build installed is 2.x. Its program is `agent-host`:
/// `bin/grok` is a link that leads to it, or on Windows a copy of
/// `bin/agent-host.exe` (the vendor's installers). Going back to
/// 1.x puts another program in `bin/grok` and may leave `agent-host` there.
fn is_2x(home: &Path) -> bool {
    let bin = home.join("bin");
    let program = |name: &str| bin.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let leads_to_it = program("grok").canonicalize().is_ok_and(|program| {
        program
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("agent-host"))
    });
    let size = |name: &str| {
        let file = program(name).metadata().ok()?;
        file.is_file().then_some(file.len())
    };
    leads_to_it
        || size("grok")
            .zip(size("agent-host"))
            .is_some_and(|(grok, host)| grok == host)
}

/// Where 2.x keeps conversations, while it is the Grok Build installed: each
/// store's `sessions`, and the sandbox whose conversations it has. Only a
/// process in that sandbox lists, loads or deletes them (2.0.6).
fn stores_of_2x(sessions: &Path) -> Vec<(Option<String>, PathBuf)> {
    let Some(home) = sessions.parent().filter(|home| is_2x(home)) else {
        return Vec::new();
    };
    let mut sandboxes: Vec<String> = std::fs::read_dir(home.join("daemon").join("run"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|sandbox| sandbox.file_name().into_string().ok())
        // It goes to Grok Build as a flag's value.
        .filter(|name| {
            name.starts_with(|c: char| c.is_ascii_alphanumeric())
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        })
        .collect();
    sandboxes.sort();
    let mut stores = vec![(None, home.join("agent-host").join("sessions"))];
    stores.extend(sandboxes.into_iter().map(|sandbox| {
        let sessions = home
            .join("daemon")
            .join("run")
            .join(&sandbox)
            .join("sessions");
        (Some(sandbox), sessions)
    }));
    stores
}

/// 2.x's folder for this conversation, and the sandbox it was made in. One
/// with no `meta.json` is not its record: where a sandbox reaches Grok Build's
/// home, 2.0.6 writes a sandboxed conversation's model and last use into the
/// other store as well, in a folder that has nothing else of it.
fn record_of_2x(sessions: &Path, id: &str) -> Option<(Option<String>, PathBuf)> {
    stores_of_2x(sessions)
        .into_iter()
        .map(|(sandbox, store)| (sandbox, store.join(id)))
        .find(|(_, record)| record.join("meta.json").is_file())
}

/// Whether 2.x keeps this conversation, and the sandbox it was made in. One
/// carried from 1.x goes on in 2.x's record alone, so 1.x's has only what came
/// before. With 1.x installed, 1.x's is the one there is to read.
fn kept_by_2x(sessions: &Path, id: &str) -> Option<Option<String>> {
    record_of_2x(sessions, id).map(|(sandbox, _)| sandbox)
}

/// The sandbox a process has to be in to read or delete this conversation.
pub(super) async fn sandbox_of(id: &str) -> Result<Option<String>, String> {
    reject_session_id(id)?;
    let id = id.to_owned();
    tokio::task::spawn_blocking(move || {
        sessions_root()
            .and_then(|root| kept_by_2x(&root, &id))
            .flatten()
    })
    .await
    .map_err(|error| error.to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetaOf2x {
    session_id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    workspace_paths: Vec<String>,
    #[serde(default)]
    updated_at_ms: Option<i64>,
    #[serde(default)]
    is_archived: bool,
}

/// 2.x's own search, over the titles and messages of the conversations it
/// keeps (2.0.6). On 1.x this search builds an index of its own and misses
/// conversations, so there the records themselves are searched.
async fn search_2x(query: &str) -> Result<Vec<NativeSessionSummary>, String> {
    let reader = HistoryReader::launch(AgentKind::Grok).await?;
    let found = search_2x_with(&reader, query).await;
    reader.close().await;
    found
}

async fn search_2x_with(
    reader: &HistoryReader,
    query: &str,
) -> Result<Vec<NativeSessionSummary>, String> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let answer = tokio::time::timeout(
            Duration::from_secs(15),
            reader.rpc.call(
                "_x.ai/session/search",
                json!({"query": query, "limit": SEARCH_PAGE}),
            ),
        )
        .await
        .map_err(|_| "Grok Build did not answer in time".to_owned())?
        .map_err(|error| error.to_string())?;
        let answer = answer.get("result").unwrap_or(&answer);
        // Its index is being made: what it has so far is not the answer yet.
        if answer.get("bootstrapping").and_then(Value::as_bool) == Some(true)
            && Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(500)).await;
            continue;
        }
        return answer
            .get("results")
            .and_then(Value::as_array)
            .ok_or_else(|| "Grok Build's search answer has no results".to_owned())?
            .iter()
            .take(SEARCH_PAGE)
            .map(|found| {
                summary(&json!({
                    "sessionId": found.get("sessionId"),
                    "cwd": found.get("cwd"),
                    "title": found.get("summary"),
                    "updatedAt": found.get("updatedAt"),
                }))
            })
            .collect();
    }
}

/// Adds what 2.x found, and the sandboxes' conversations whose title matches:
/// 2.x's search does not see those. A search it did not answer is said.
fn add_search_of_2x(
    sessions: &Path,
    query: &str,
    found: Option<Result<Vec<NativeSessionSummary>, String>>,
    result: &mut ListNativeSessionsResponse,
) {
    let mut added = match found {
        None => return,
        Some(Ok(rows)) => rows,
        Some(Err(error)) => {
            eprintln!("Grok Build's own search did not answer: {error}");
            result.notes.push(NOT_SEARCHED_IN_2X.to_owned());
            Vec::new()
        }
    };
    let wanted = query.trim().to_lowercase();
    added.extend(
        sandboxed_history(sessions, &[])
            .into_iter()
            .filter(|row| row.title.to_lowercase().contains(&wanted)),
    );
    // A conversation carried from 1.x is in both records, once here.
    for row in added {
        if !result
            .sessions
            .iter()
            .any(|known| known.identity == row.identity)
        {
            result.sessions.push(row);
        }
    }
    result.sessions.sort_by(|left, right| {
        right.updated_at.cmp(&left.updated_at).then_with(|| {
            left.identity
                .native_session_id
                .cmp(&right.identity.native_session_id)
        })
    });
}

fn meta_of_2x(directory: &Path, id: &str) -> Option<MetaOf2x> {
    std::fs::read(directory.join("meta.json"))
        .ok()
        .filter(|bytes| bytes.len() <= 64 * 1024)
        .and_then(|bytes| serde_json::from_slice::<MetaOf2x>(&bytes).ok())
        .filter(|meta| meta.session_id == id)
}

/// The folder a conversation 2.x keeps works in, which is the one it was made
/// in. `None` where 2.x does not keep it; an error where its record cannot be
/// read.
pub(crate) fn folder_in_2x(sessions: &Path, id: &str) -> Option<Result<Option<String>, String>> {
    let (_, record) = record_of_2x(sessions, id)?;
    Some(
        meta_of_2x(&record, id)
            .map(|meta| meta.workspace_paths.into_iter().next())
            .ok_or_else(|| "Grok Build's record of this conversation could not be read".to_owned()),
    )
}

/// The conversations of 2.x's sandboxes that the listing left out, from each
/// one's `meta.json`: a process outside a sandbox does not list them.
fn sandboxed_history(sessions: &Path, already: &[String]) -> Vec<NativeSessionSummary> {
    let mut found = Vec::new();
    for (sandbox, store) in stores_of_2x(sessions) {
        if sandbox.is_none() {
            continue;
        }
        for directory in std::fs::read_dir(store).into_iter().flatten().flatten() {
            let Ok(id) = directory.file_name().into_string() else {
                continue;
            };
            if already.contains(&id) || reject_session_id(&id).is_err() {
                continue;
            }
            let Some(meta) = meta_of_2x(&directory.path(), &id) else {
                continue;
            };
            // As `session/list` gives a row.
            let updated_at = meta
                .updated_at_ms
                .and_then(DateTime::<Utc>::from_timestamp_millis)
                .map(|at| at.to_rfc3339());
            if let Ok(mut row) = summary(&json!({
                "sessionId": id,
                "cwd": meta.workspace_paths.first(),
                "title": meta.title,
                "updatedAt": updated_at,
            })) {
                row.archived |= meta.is_archived;
                found.push(row);
            }
        }
    }
    found.sort_by(|left, right| {
        right.updated_at.cmp(&left.updated_at).then_with(|| {
            left.identity
                .native_session_id
                .cmp(&right.identity.native_session_id)
        })
    });
    found
}

fn read_disk_session(root: &Path, id: &str) -> Result<Option<ReadNativeSessionResponse>, String> {
    reject_session_id(id)?;
    let Some((mut session, _cwd, session_dir)) = disk_session_entry(root, id) else {
        return Ok(None);
    };
    let updates_path = session_dir.join("updates.jsonl");
    let meta = match std::fs::symlink_metadata(&updates_path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "Could not inspect Grok Build session updates: {error}"
            ));
        }
    };
    if crate::path_guard::is_redirect(&meta) || !meta.is_file() {
        return Err("Grok Build session updates path is not a regular file.".into());
    }
    if session.workspace_path.is_none() {
        return Err("Grok Build did not report this session's workspace".into());
    }
    let mut file = std::fs::File::open(&updates_path)
        .map_err(|error| format!("Could not read Grok Build session updates: {error}"))?;
    let mut raw_cut = false;
    if meta.len() > MAX_DISK_UPDATES_BYTES {
        file.seek(SeekFrom::Start(meta.len() - MAX_DISK_UPDATES_BYTES))
            .map_err(|error| format!("Could not seek Grok Build session updates: {error}"))?;
        raw_cut = true;
    }
    let mut reader = BufReader::new(file.take(MAX_DISK_UPDATES_BYTES + 1));
    let mut line = Vec::new();
    if raw_cut {
        let _ = reader
            .read_until(b'\n', &mut line)
            .map_err(|error| format!("Could not read Grok Build session updates: {error}"))?;
        line.clear();
    }
    let mut tail = UpdateTail::default();
    let mut total_read = 0u64;
    loop {
        line.clear();
        let count = reader
            .read_until(b'\n', &mut line)
            .map_err(|error| format!("Could not read Grok Build session updates: {error}"))?;
        if count == 0 {
            break;
        }
        total_read += count as u64;
        if total_read > MAX_DISK_UPDATES_BYTES {
            raw_cut = true;
            break;
        }
        let Ok(entry) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if entry.get("method").and_then(Value::as_str) == Some("session/update")
            && let Some(params) = entry.get("params").cloned()
        {
            tail.push(params);
        }
    }
    drop(reader);
    let (updates, tail_cut) = tail.take();
    let cut = raw_cut || tail_cut;
    let (events, event_cut) = super::tail::events(project(&updates, cut)?)?;
    let cut = cut || event_cut;
    let mut notes = vec![NOT_LOCKED.to_owned()];
    note_holder(&mut session, &mut notes, holder_in(root, id));
    if cut {
        notes.push(super::EARLIER_OMITTED.to_owned());
    }
    Ok(Some(ReadNativeSessionResponse {
        truncated: cut,
        session,
        events,
        history_complete: !cut,
        notes,
    }))
}

async fn read_with(
    reader: &HistoryReader,
    identity: &NativeSessionIdentity,
) -> Result<ReadNativeSessionResponse, Unread> {
    // `session/load` needs the session's workspace, which the listing holds.
    let mut cursor: Option<String> = None;
    let mut found = None;
    for _ in 0..LIST_PAGES {
        let page = list_page(reader, cursor.as_deref()).await?;
        found = page
            .get("sessions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|session| {
                session.get("sessionId").and_then(Value::as_str)
                    == Some(identity.native_session_id.as_str())
            })
            .cloned();
        cursor = page
            .get("nextCursor")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if found.is_some() || cursor.is_none() {
            break;
        }
    }
    let (session, cwd) = if let Some(found) = found {
        let session = summary(&found)?;
        let cwd = session
            .workspace_path
            .clone()
            .ok_or("Grok Build did not report this session's workspace")?;
        (session, cwd.as_str().to_owned())
    } else {
        // The same Windows list omitted those conversations. The summary's
        // `info.cwd` is the string `session/load` needs, spelled as stored.
        let id = identity.native_session_id.clone();
        tokio::task::spawn_blocking(move || {
            sessions_root().and_then(|root| disk_load_target(&root, &id))
        })
        .await
        .map_err(|error| error.to_string())?
        .ok_or("Grok Build no longer lists this session")?
    };
    // The replay arrives as notifications before this answer.
    let loaded = tokio::time::timeout(
        Duration::from_secs(30),
        reader.rpc.call(
            "session/load",
            json!({"sessionId": identity.native_session_id, "cwd": cwd.as_str(), "mcpServers": []}),
        ),
    )
    .await
    .map_err(|_| "Grok Build did not load this session in time".to_owned())?;
    if let Err(error) = loaded {
        return Err(match held_by(&error) {
            Some(pid) => Unread::Held {
                session: Box::new(session),
                pid,
            },
            None => format!("Grok Build could not load this session: {error}").into(),
        });
    }
    let (updates, cut) = reader.updates().await?;
    // What the reader loaded is its own; the owner, if any, keeps its copy.
    let _ = tokio::time::timeout(
        Duration::from_secs(5),
        reader.rpc.call(
            "session/close",
            json!({"sessionId": identity.native_session_id}),
        ),
    )
    .await;
    let (events, event_cut) = super::tail::events(project(&updates, cut)?)?;
    let cut = cut || event_cut;
    let mut session = session;
    let mut notes = Vec::new();
    // 2.x lets one process have it open, so one that loaded had no other. The
    // reader, which did, may not have let go of it yet: looked for now, it
    // would be taken for another Grok Build.
    let id = identity.native_session_id.clone();
    let locked = tokio::task::spawn_blocking(move || {
        sessions_root().is_some_and(|root| kept_by_2x(&root, &id).is_some())
    });
    if !locked.await.map_err(|error| error.to_string())? {
        notes.push(NOT_LOCKED.to_owned());
        note_holder(
            &mut session,
            &mut notes,
            external_holder(&identity.native_session_id).await,
        );
    }
    if cut {
        notes.push(super::EARLIER_OMITTED.to_owned());
    }
    Ok(ReadNativeSessionResponse {
        truncated: cut,
        session,
        events,
        history_complete: !cut,
        notes,
    })
}

fn mark_live_holders(result: &mut ListNativeSessionsResponse, root: &Path) {
    #[cfg(windows)]
    windows_holders::mark_catalog(root, &mut result.sessions, &mut result.notes);
    #[cfg(not(windows))]
    if let Some(holders) = live_holders_in(root) {
        for row in &mut result.sessions {
            row.busy = holders.contains_key(&row.identity.native_session_id);
        }
    }
}

fn note_holder(
    session: &mut NativeSessionSummary,
    notes: &mut Vec<String>,
    result: Result<Option<ExternalHolder>, String>,
) {
    match result {
        Ok(Some(holder)) => {
            session.busy = true;
            notes.push(holder.said());
        }
        Ok(None) => {}
        Err(error) => notes.push(error),
    }
}

fn holder_in(root: &Path, id: &str) -> Result<Option<ExternalHolder>, String> {
    #[cfg(windows)]
    {
        windows_holders::holder(root, id)
    }
    #[cfg(not(windows))]
    {
        Ok(live_holders_in(root).and_then(|mut map| map.remove(id)))
    }
}

async fn external_holder(id: &str) -> Result<Option<ExternalHolder>, String> {
    reject_session_id(id)?;
    let id = id.to_owned();
    let check = tokio::task::spawn_blocking(move || match sessions_root() {
        Some(root) => holder_in(&root, &id),
        #[cfg(windows)]
        None => Err(windows_holders::unchecked(
            "Grok Build has no absolute sessions directory.",
        )),
        #[cfg(not(windows))]
        None => Ok(None),
    });
    #[cfg(windows)]
    {
        tokio::time::timeout(Duration::from_secs(6), check)
            .await
            .map_err(|_| windows_holders::unchecked("The Windows file check timed out."))?
            .map_err(windows_holders::unchecked)?
    }
    #[cfg(not(windows))]
    {
        check.await.map_err(|error| error.to_string())?
    }
}

pub(super) async fn ensure_unheld(id: &str) -> Result<(), String> {
    if let Some(holder) = external_holder(id).await? {
        return Err(holder.said());
    }
    Ok(())
}

/// The Grok Build processes this service started for its conversations.
/// Only these, and what they start, are this service's own: a `grok` run in
/// one of its terminals, or by an Agent's command, is another process even
/// though it runs below the service.
#[cfg(not(windows))]
static OWN_HOSTS: std::sync::Mutex<std::collections::BTreeSet<u32>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// One of those processes, for as long as its host keeps it.
#[cfg(not(windows))]
pub(crate) struct OwnHost(u32);

#[cfg(not(windows))]
impl OwnHost {
    pub(crate) fn register(process: &crate::process_tree::ProcessTree) -> Option<Self> {
        let pid = process.id()?;
        OWN_HOSTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(pid);
        Some(Self(pid))
    }
}

#[cfg(not(windows))]
impl Drop for OwnHost {
    fn drop(&mut self) {
        OWN_HOSTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.0);
    }
}

#[cfg(target_os = "linux")]
fn own_hosts() -> std::collections::BTreeSet<u32> {
    OWN_HOSTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Conversations held open now by a Grok Build process other than the ones
/// this service started for its conversations (`OwnHost`). On Linux, both the interactive `grok` TUI and `grok agent`
/// keep an open file descriptor to `<sessions>/<bucket>/<session_id>/events.jsonl`
/// while the session is open. 2.x keeps one to the conversation's lease,
/// `agent-host/session-leases/<session_id>.lock` (in the strict and minimal
/// sandboxes, `daemon/run/<profile>/session-leases/`). The file itself stays
/// when the session is closed (2.0.6).
#[cfg(not(windows))]
fn live_holders_in(root: &Path) -> Option<HashMap<String, ExternalHolder>> {
    #[cfg(target_os = "linux")]
    {
        linux_holders::holders(root)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = root;
        None
    }
}

#[cfg(target_os = "linux")]
mod linux_holders {
    use std::collections::{BTreeSet, HashMap};
    use std::path::{Component, Path};

    use super::{ExternalHolder, reject_session_id};

    const MAX_PROCS: usize = 20_000;
    const MAX_FDS: usize = 1024;
    const MAX_PARENT_HOPS: usize = 32;

    fn parent_pid(pid: u32) -> Option<u32> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let rest = stat.get(stat.rfind(')')? + 1..)?;
        rest.split_whitespace().nth(1)?.parse().ok()
    }

    /// This service itself, or a process below one of its own Grok hosts
    /// (a launcher may start the native process). Anything else below the
    /// service -- a terminal's shell and what it runs, an Agent's command --
    /// is not its own.
    pub(super) fn is_own_tree(
        mut pid: u32,
        own: u32,
        parents: &HashMap<u32, u32>,
        hosts: &BTreeSet<u32>,
    ) -> bool {
        if pid == own {
            return true;
        }
        let mut below_a_host = false;
        for _ in 0..MAX_PARENT_HOPS {
            if pid == own {
                return below_a_host;
            }
            below_a_host |= hosts.contains(&pid);
            let Some(&parent) = parents.get(&pid) else {
                return false;
            };
            if parent == 0 || parent == pid {
                return false;
            }
            pid = parent;
        }
        false
    }

    /// The conversation whose 2.x lease `target` is, in the Grok Build home
    /// that holds `root`.
    fn leased_session(target: &Path, root: &Path) -> Option<String> {
        let rest = target.strip_prefix(root.parent()?).ok()?;
        let parts: Vec<&str> = rest
            .iter()
            .map(|part| part.to_str())
            .collect::<Option<_>>()?;
        let (["agent-host", "session-leases", lease]
        | ["daemon", "run", _, "session-leases", lease]) = parts[..]
        else {
            return None;
        };
        let id = lease.strip_suffix(".lock")?;
        (!id.is_empty() && reject_session_id(id).is_ok()).then(|| id.to_owned())
    }

    pub(super) fn session_from_fd_target(target: &Path, root: &Path) -> Option<String> {
        if let Some(id) = leased_session(target, root) {
            return Some(id);
        }
        let rest = target.strip_prefix(root).ok()?;
        let mut parts = rest.components();
        let Component::Normal(_bucket) = parts.next()? else {
            return None;
        };
        let Component::Normal(session) = parts.next()? else {
            return None;
        };
        let Component::Normal(_file) = parts.next()? else {
            return None;
        };
        let id = session.to_str()?;
        if id.is_empty() || id == "subagents" || reject_session_id(id).is_err() {
            return None;
        }
        Some(id.to_owned())
    }

    pub(super) fn holders(root: &Path) -> Option<HashMap<String, ExternalHolder>> {
        let proc_entries = std::fs::read_dir("/proc").ok()?;
        let own = std::process::id();
        let hosts = super::own_hosts();
        let canon = root.canonicalize().ok();
        let mut candidates = Vec::new();
        let mut parents = HashMap::new();
        for entry in proc_entries.flatten().take(MAX_PROCS) {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            // `read_dir` on `/proc/<pid>/fd` fails immediately for other users'
            // processes, narrowing `candidates` to this user's own processes.
            let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
                continue;
            };
            if let Some(ppid) = parent_pid(pid) {
                parents.insert(pid, ppid);
            }
            candidates.push((pid, fds));
        }
        let mut found = HashMap::new();
        for (pid, fds) in candidates {
            if is_own_tree(pid, own, &parents, &hosts) {
                continue;
            }
            for fd in fds.flatten().take(MAX_FDS) {
                let Ok(target) = std::fs::read_link(fd.path()) else {
                    continue;
                };
                let matched = session_from_fd_target(&target, root).or_else(|| {
                    canon
                        .as_deref()
                        .and_then(|canon| session_from_fd_target(&target, canon))
                });
                if let Some(session_id) = matched {
                    found.entry(session_id).or_insert(ExternalHolder { pid });
                }
            }
        }
        Some(found)
    }
}

/// Refuse an id that could be read as a path. Grok's ids are one opaque name
/// (a UUID). `/` and `..` were not sent to the CLI: the vendor keeps each
/// session in a directory named with this id.
pub(super) fn reject_session_id(id: &str) -> Result<(), String> {
    let path_shaped = id.contains('/')
        || id.contains('\\')
        || id
            .split(['/', '\\'])
            .any(|part| part == "." || part == "..");
    if path_shaped {
        return Err("Invalid native session ID".into());
    }
    Ok(())
}

/// The message history of one conversation, `chat_history.jsonl` in its
/// folder under its workspace's (1.0.50): what grows with each of its turns.
pub(crate) fn chat_history_path(id: &str) -> Option<PathBuf> {
    reject_session_id(id).ok()?;
    std::fs::read_dir(sessions_root()?)
        .ok()?
        .flatten()
        .map(|workspace| workspace.path().join(id).join("chat_history.jsonl"))
        .find(|path| path.is_file())
}

/// Where Grok Build keeps its sessions: `$GROK_HOME/sessions` when that is
/// set, as the CLI and the move of its records after `/cd` take it; else
/// `HOME`, or `USERPROFILE` when that is missing or not absolute (the
/// Windows installer does not set `HOME`), then `.grok/sessions`.
pub(crate) fn sessions_root() -> Option<PathBuf> {
    sessions_root_from(
        std::env::var_os("GROK_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
        std::env::var_os("USERPROFILE").as_deref(),
    )
}

fn sessions_root_from(
    grok_home: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
    userprofile: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    if let Some(grok_home) = grok_home
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Some(grok_home.join("sessions"));
    }
    [home, userprofile]
        .into_iter()
        .flatten()
        .map(PathBuf::from)
        .find(|path| path.is_absolute())
        .map(|home| home.join(".grok").join("sessions"))
}

/// Grok's own title for one conversation in its `summary.json` (1.0.50): `generated_title` holds the current title either
/// way, and `title_is_manual` says who gave it -- `true` only after
/// `_x.ai/session/rename`, absent/null for the title Grok generated
/// itself. A generated title is the Agent's, never the person's.
fn title_from_summary(summary: &Value) -> Option<(String, synchord_protocol::SessionTitleSource)> {
    let title = summary
        .get("generated_title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty())?;
    let source = if summary.get("title_is_manual").and_then(Value::as_bool) == Some(true) {
        synchord_protocol::SessionTitleSource::User
    } else {
        synchord_protocol::SessionTitleSource::Agent
    };
    Some((title.to_owned(), source))
}

/// The title above for a live conversation, from its own session
/// directory. Blocking file work; callers spawn it aside.
pub(super) fn native_title(
    native_id: &str,
) -> Option<(String, synchord_protocol::SessionTitleSource)> {
    if native_id.is_empty()
        || !native_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let root = sessions_root()?;
    for workspace in std::fs::read_dir(root).ok()?.flatten() {
        let path = workspace.path().join(native_id).join("summary.json");
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if bytes.len() > 64 * 1024 {
            continue;
        }
        let Ok(summary) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        return title_from_summary(&summary);
    }
    None
}

fn subagent_directory(root: &Path, id: &str) -> bool {
    let Ok(workspaces) = std::fs::read_dir(root) else {
        return false;
    };
    for workspace in workspaces.flatten() {
        if !is_directory(&workspace.path()) {
            continue;
        }
        let Ok(sessions) = std::fs::read_dir(workspace.path()) else {
            continue;
        };
        for session in sessions.flatten() {
            if !is_directory(&session.path()) {
                continue;
            }
            if has_subagent(&session.path().join("subagents"), id) {
                return true;
            }
        }
    }
    false
}

fn has_subagent(subagents: &Path, id: &str) -> bool {
    if !is_directory(subagents) {
        return false;
    }
    if is_directory(&subagents.join(id)) {
        return true;
    }
    let Ok(children) = std::fs::read_dir(subagents) else {
        return false;
    };
    children.flatten().any(|child| {
        is_directory(&child.path()) && is_directory(&child.path().join("subagents").join(id))
    })
}

fn is_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

const SUBAGENT_SYMLINK: &str = "Refusing to delete a Grok Build subagent through a symlink.";
const SUBAGENT_STILL_THERE: &str = "Grok Build's subagent directory is still there after deletion.";

/// A subagent id, removed without calling Grok.
///
/// `_x.ai/session/delete` of a child answers `{success: true}` and removes
/// nothing (1.0.46, and Windows 1.0.70). Deleting the parent removes the
/// parent's `subagents/` listing and leaves `sessions/<workspace>/<child>`.
/// Once that listing is gone the id no longer looks like a child, the
/// vendor call is a no-op, and the directory stays.
///
/// `Ok(true)` means this id was a subagent and those directories are gone.
/// `Ok(false)` means it is not one, so the vendor delete still runs. An
/// error means a directory that should have gone is still there. A symlink
/// is not followed and not removed.
pub(super) fn purge_subagent(id: &str) -> Result<bool, String> {
    let Some(root) = sessions_root() else {
        return Ok(false);
    };
    if !is_directory(&root) {
        return Ok(false);
    }
    purge_subagent_at(&root, id)
}

fn purge_subagent_at(root: &Path, id: &str) -> Result<bool, String> {
    reject_session_id(id)?;
    if id.is_empty() {
        return Err("Invalid native session ID".into());
    }
    let records = linked_subagent_records(root, id)?;
    let orphans = orphan_subagent_dirs(root, id)?;
    if records.is_empty() && orphans.is_empty() {
        return Ok(false);
    }
    let mut targets = records;
    for bucket in real_child_dirs(root)? {
        let session = bucket.join(id);
        if !session_file_name_is(&session, id) {
            continue;
        }
        match link_or_dir(&session)? {
            Entry::Symlink => return Err(SUBAGENT_SYMLINK.into()),
            Entry::Dir if orphans.iter().any(|path| path == &session) => {
                if !targets.iter().any(|path| path == &session) {
                    targets.push(session);
                }
            }
            Entry::Dir | Entry::Other | Entry::Missing => {}
        }
    }
    for path in &orphans {
        if !targets.iter().any(|have| have == path) {
            targets.push(path.clone());
        }
    }
    #[cfg(windows)]
    windows_holders::check_directories(&targets)?;
    for path in &targets {
        remove_real_dir(path)?;
    }
    if !linked_subagent_records(root, id)?.is_empty() || !orphan_subagent_dirs(root, id)?.is_empty()
    {
        return Err(SUBAGENT_STILL_THERE.into());
    }
    Ok(true)
}

/// Sibling session directories of this parent's children, recorded before
/// the vendor delete. The vendor removes the parent, including
/// `subagents/`, and leaves each child's own session directory. Only a
/// sibling whose own `summary.json` marks it as a subagent, and that no other
/// parent session still lists under `subagents/`, is removed. The parent
/// directory itself is not in this list.
pub(super) fn child_session_dirs(parent_id: &str) -> Result<Vec<PathBuf>, String> {
    let Some(root) = sessions_root() else {
        return Ok(Vec::new());
    };
    if !is_directory(&root) {
        return Ok(Vec::new());
    }
    child_session_dirs_at(&root, parent_id)
}

fn child_session_dirs_at(root: &Path, parent_id: &str) -> Result<Vec<PathBuf>, String> {
    reject_session_id(parent_id)?;
    let mut found = Vec::new();
    for bucket in real_child_dirs(root)? {
        let parent = bucket.join(parent_id);
        if !session_file_name_is(&parent, parent_id) || !is_directory(&parent) {
            continue;
        }
        for child_id in subagent_child_ids(&parent.join("subagents"))? {
            if child_id == parent_id {
                continue;
            }
            let sibling = bucket.join(&child_id);
            if !session_file_name_is(&sibling, &child_id) {
                continue;
            }
            match link_or_dir(&sibling)? {
                Entry::Symlink => return Err(SUBAGENT_SYMLINK.into()),
                Entry::Dir => {
                    if is_subagent_session_dir(&sibling)
                        && !listed_under_other_session(root, &parent, &child_id)?
                        && !found.iter().any(|path| path == &sibling)
                    {
                        found.push(sibling);
                    }
                }
                Entry::Other | Entry::Missing => {}
            }
        }
    }
    #[cfg(windows)]
    windows_holders::check_directories(&found)?;
    Ok(found)
}

fn is_subagent_session_dir(session: &Path) -> bool {
    read_summary_file(&session.join("summary.json"))
        .as_ref()
        .is_some_and(subagent_kind)
}

fn listed_under_other_session(
    root: &Path,
    skipped_parent: &Path,
    child_id: &str,
) -> Result<bool, String> {
    for bucket in real_child_dirs(root)? {
        for session in real_child_dirs(&bucket)? {
            if session == skipped_parent {
                continue;
            }
            if has_subagent(&session.join("subagents"), child_id) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub(super) fn remove_child_sessions(paths: &[PathBuf]) -> Result<(), String> {
    for path in paths {
        remove_real_dir(path)?;
    }
    for path in paths {
        if is_directory(path) {
            return Err(SUBAGENT_STILL_THERE.into());
        }
    }
    Ok(())
}

fn subagent_kind(summary: &Value) -> bool {
    summary
        .get("session_kind")
        .and_then(Value::as_str)
        .is_some_and(|kind| kind.starts_with("subagent"))
}

fn orphan_subagent_dirs(root: &Path, id: &str) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    for bucket in real_child_dirs(root)? {
        let session = bucket.join(id);
        if !session_file_name_is(&session, id) {
            continue;
        }
        match link_or_dir(&session)? {
            Entry::Symlink => {
                // A symlink is not read. It is only an error when this id
                // is already a subagent some other way and the caller is
                // about to remove this path.
                continue;
            }
            Entry::Dir => {
                let summary = read_summary_file(&session.join("summary.json"));
                if summary.as_ref().is_some_and(subagent_kind) {
                    found.push(session);
                }
            }
            Entry::Other | Entry::Missing => {}
        }
    }
    Ok(found)
}

fn linked_subagent_records(root: &Path, id: &str) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    for bucket in real_child_dirs(root)? {
        for session in real_child_dirs(&bucket)? {
            consider_record(&mut found, &session.join("subagents").join(id), id)?;
            let nested = session.join("subagents");
            if !is_directory(&nested) {
                continue;
            }
            for child in real_child_dirs(&nested)? {
                consider_record(&mut found, &child.join("subagents").join(id), id)?;
            }
        }
    }
    Ok(found)
}

fn consider_record(found: &mut Vec<PathBuf>, path: &Path, id: &str) -> Result<(), String> {
    if !session_file_name_is(path, id) {
        return Ok(());
    }
    match link_or_dir(path)? {
        Entry::Symlink => Err(SUBAGENT_SYMLINK.into()),
        Entry::Dir => {
            found.push(path.to_path_buf());
            Ok(())
        }
        Entry::Other | Entry::Missing => Ok(()),
    }
}

/// Ids stored directly under `subagents/`, and one level deeper.
fn subagent_child_ids(subagents: &Path) -> Result<Vec<String>, String> {
    match link_or_dir(subagents)? {
        Entry::Missing | Entry::Other => return Ok(Vec::new()),
        Entry::Symlink => return Err(SUBAGENT_SYMLINK.into()),
        Entry::Dir => {}
    }
    let mut ids = Vec::new();
    for child in real_child_dirs(subagents)? {
        let Some(name) = child.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if reject_session_id(name).is_err() {
            continue;
        }
        ids.push(name.to_owned());
        let nested = child.join("subagents");
        match link_or_dir(&nested)? {
            Entry::Symlink => return Err(SUBAGENT_SYMLINK.into()),
            Entry::Dir => {
                for grandchild in real_child_dirs(&nested)? {
                    let Some(nested_name) = grandchild.file_name().and_then(|name| name.to_str())
                    else {
                        continue;
                    };
                    if reject_session_id(nested_name).is_ok() {
                        ids.push(nested_name.to_owned());
                    }
                }
            }
            Entry::Other | Entry::Missing => {}
        }
    }
    Ok(ids)
}

enum Entry {
    Missing,
    Symlink,
    Dir,
    Other,
}

fn link_or_dir(path: &Path) -> Result<Entry, String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if crate::path_guard::is_redirect(&meta) => Ok(Entry::Symlink),
        Ok(meta) if meta.is_dir() => Ok(Entry::Dir),
        Ok(_) => Ok(Entry::Other),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Entry::Missing),
        Err(error) => Err(format!(
            "Could not read a Grok Build session directory: {error}"
        )),
    }
}

fn real_child_dirs(path: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = match std::fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(format!(
                "Could not read a Grok Build session directory: {error}"
            ));
        }
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        if is_directory(&path) {
            dirs.push(path);
        }
    }
    Ok(dirs)
}

fn session_file_name_is(path: &Path, id: &str) -> bool {
    path.file_name().and_then(|name| name.to_str()) == Some(id)
}

fn remove_real_dir(path: &Path) -> Result<(), String> {
    match link_or_dir(path)? {
        Entry::Missing => Ok(()),
        Entry::Symlink => Err(SUBAGENT_SYMLINK.into()),
        Entry::Dir => std::fs::remove_dir_all(path).map_err(|error| {
            format!("Could not remove the Grok Build subagent directory: {error}")
        }),
        Entry::Other => Err("Grok Build's subagent path is not a directory.".into()),
    }
}

/// Remove one Grok conversation from its own history.
///
/// `_x.ai/session/delete {sessionId}` answers `{success: true}` and removes
/// that session's directory (grok 1.0.46, isolated HOME, loopback model). The same answer comes back for an unknown id and for a second
/// delete, so success does not prove a row existed. The call does not
/// `session/load`. An open conversation is deleted on its own process instead;
/// this reader is for a history row Synchord is not holding.
pub(super) async fn delete(identity: &NativeSessionIdentity) -> Result<(), String> {
    reject_session_id(&identity.native_session_id)?;
    if purge_subagent(&identity.native_session_id)? {
        return Ok(());
    }
    // Grok Build answers that an id it does not know was deleted, so a reader
    // outside the sandbox would say so and leave the conversation.
    let sandbox = sandbox_of(&identity.native_session_id).await?;
    let reader = HistoryReader::launch_grok(sandbox.as_deref()).await?;
    let result = delete_on(&reader, &identity.native_session_id).await;
    reader.close().await;
    result
}

pub(super) async fn delete_on(reader: &HistoryReader, session_id: &str) -> Result<(), String> {
    reject_session_id(session_id)?;
    // Before the reader is used, so a batch of only subagents starts none.
    if purge_subagent(session_id)? {
        return Ok(());
    }
    // Record children before the vendor removes the parent's `subagents/`.
    let children = child_session_dirs(session_id)?;
    let reply = tokio::time::timeout(
        Duration::from_secs(20),
        reader
            .rpc
            .call("_x.ai/session/delete", json!({"sessionId": session_id})),
    )
    .await
    .map_err(|_| "Grok Build did not delete this session in time".to_owned())?
    .map_err(|error| format!("Grok Build could not delete this session: {error}"))?;
    deleted(reply)?;
    remove_child_sessions(&children)
}

pub(super) fn deleted(reply: Value) -> Result<(), String> {
    if reply.get("success").and_then(Value::as_bool) == Some(false) {
        return Err("Grok Build did not delete this session.".into());
    }
    Ok(())
}

/// Grok's replay as turns: each prompt it replays begins one (its
/// `_meta.promptIndex` counts them), and what follows until the next prompt is
/// that turn's reply, thinking and tools.
fn project(updates: &[Value], allow_orphan: bool) -> Result<Vec<SessionEvent>, String> {
    let session_id = SessionId::parse("native-history-preview").expect("static ID");
    let mut events: Vec<SessionEvent> = Vec::new();
    let mut turn: Option<TurnId> = None;
    let mut prompt_index: Option<u64> = None;
    let mut replied = false;
    let push = |events: &mut Vec<SessionEvent>, turn_id: &TurnId, event: SessionEventKind| {
        events.push(SessionEvent {
            session_id: session_id.clone(),
            seq: events.len() as u64 + 1,
            turn_id: Some(turn_id.clone()),
            event,
        });
    };
    let finish = |events: &mut Vec<SessionEvent>, turn: &Option<TurnId>| {
        if let Some(turn_id) = turn {
            push(
                events,
                turn_id,
                SessionEventKind::TurnCompleted {
                    status: TurnStatus::Completed,
                    stop_reason: "Native history".into(),
                },
            );
        }
    };
    for params in updates {
        let update = params.get("update").unwrap_or(params);
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let text = || {
            update
                .pointer("/content/text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        match kind {
            "user_message_chunk" => {
                let index = update.pointer("/_meta/promptIndex").and_then(Value::as_u64);
                let continues =
                    turn.is_some() && !replied && (index.is_none() || index == prompt_index);
                if continues {
                    // A prompt replayed in pieces.
                    let turn_id = turn.clone().expect("checked");
                    if let Some(started) = events.iter_mut().rev().find(|event| {
                        event.turn_id.as_ref() == Some(&turn_id)
                            && matches!(event.event, SessionEventKind::TurnStarted { .. })
                    }) && let SessionEventKind::TurnStarted { prompt, .. } = &mut started.event
                    {
                        prompt.push_str(&text());
                    }
                    continue;
                }
                finish(&mut events, &turn);
                let turn_id = TurnId::new();
                push(
                    &mut events,
                    &turn_id,
                    SessionEventKind::TurnStarted {
                        prompt: text(),
                        attachments: Vec::new(),
                        mentions: Vec::new(),
                        skill: None,
                        origin: None,
                    },
                );
                turn = Some(turn_id);
                prompt_index = index;
                replied = false;
            }
            "agent_message_chunk" | "agent_thought_chunk" | "tool_call" | "tool_call_update" => {
                let turn_id = match turn.clone() {
                    Some(id) => id,
                    None if !allow_orphan => continue,
                    None => {
                        // A bounded replay can start within a turn. Its
                        // original prompt was omitted, not invented here.
                        let id = TurnId::new();
                        push(
                            &mut events,
                            &id,
                            SessionEventKind::TurnStarted {
                                skill: None,
                                prompt: String::new(),
                                attachments: Vec::new(),
                                mentions: Vec::new(),
                                origin: None,
                            },
                        );
                        turn = Some(id.clone());
                        id
                    }
                };
                replied = true;
                let event = match kind {
                    "agent_message_chunk" => SessionEventKind::AgentMessageChunk { text: text() },
                    "agent_thought_chunk" => SessionEventKind::AgentThoughtChunk { text: text() },
                    _ => match crate::acp_session::acp_history_tool_event(update) {
                        Some(event) => event,
                        None => continue,
                    },
                };
                push(&mut events, &turn_id, event);
            }
            _ => {}
        }
    }
    finish(&mut events, &turn);
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2.0.6's refusal, and errors that are not it.
    #[test]
    fn a_2x_refusal_names_its_holder() {
        let refusal = |data: Value| RpcTransportError::Remote {
            code: -32600,
            message: "Invalid request".into(),
            data: Some(data),
        };
        let held = json!({
            "code": "held_by_other_process", "heldBy": "other_window",
            "message": "session '68d94be0' is open in another grok process (pid 867871). Switch to that grok to use it, or quit that grok, then try again here.",
            "sourceKind": "daemon_native"
        });
        assert_eq!(held_by(&refusal(held)), Some(Some(867_871)));
        assert_eq!(
            held_by(&refusal(json!({"code": "held_by_other_process"}))),
            Some(None)
        );
        assert_eq!(held_by(&refusal(json!({"code": "FS_NOT_FOUND"}))), None);
        assert_eq!(held_by(&refusal(json!("held_by_other_process"))), None);
        assert_eq!(held_by(&RpcTransportError::ResponseDropped), None);
        assert!(held_elsewhere(Some(867_871)).contains("(process 867871)"));
        assert!(!held_elsewhere(None).contains("{pid}"));
        assert_eq!(not_opened(&RpcTransportError::ResponseDropped), None);
        let unnamed = not_opened(&refusal(json!({"code": "held_by_other_process"}))).unwrap();
        assert!(!unnamed.contains("{pid}"), "{unnamed}");
    }

    /// On Windows 2.x's `grok.exe` is a copy of `agent-host.exe`. Back on 1.x,
    /// `agent-host` can still be there.
    #[test]
    fn a_grok_that_is_a_copy_of_agent_host_is_2x() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        std::fs::create_dir_all(home.join("bin")).unwrap();
        let write = |name: &str, program: &str| {
            let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
            std::fs::write(home.join("bin").join(name), program).unwrap();
        };
        assert!(!is_2x(home), "nothing is installed");
        write("grok", "1.x's program");
        assert!(!is_2x(home), "only 1.x is installed");
        write("agent-host", "2.x's own program");
        assert!(!is_2x(home), "back on 1.x");
        write("grok", "2.x's own program");
        assert!(is_2x(home));
    }

    /// A conversation carried from 1.x is in both records, and 2.x's is the
    /// one that goes on: it is read there while 2.x is installed.
    #[cfg(unix)]
    #[test]
    fn a_carried_conversation_is_read_where_the_installed_grok_keeps_it() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let sessions = home.join("sessions");
        let install = |program: &str| {
            let (bin, downloads) = (home.join("bin"), home.join("downloads"));
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::create_dir_all(&downloads).unwrap();
            std::fs::write(downloads.join(program), "").unwrap();
            let _ = std::fs::remove_file(bin.join("grok"));
            std::os::unix::fs::symlink(format!("../downloads/{program}"), bin.join("grok"))
                .unwrap();
        };
        for kept in [
            "sessions/workspace/only-1x",
            "sessions/workspace/carried",
            "agent-host/sessions/carried",
            "agent-host/sessions/only-2x",
            "daemon/run/strict/sessions/strict",
        ] {
            std::fs::create_dir_all(home.join(kept)).unwrap();
            std::fs::write(home.join(kept).join("meta.json"), "{}").unwrap();
        }
        // What 2.0.6 left beside a strict conversation whose sandbox reached
        // its home: a folder that is not its record.
        let beside = home.join("agent-host/sessions/strict");
        std::fs::create_dir_all(&beside).unwrap();
        std::fs::write(beside.join("grok-session-model"), "grok-4.7").unwrap();
        let kept = |id: &str| kept_by_2x(&sessions, id);
        assert_eq!(kept("carried"), None, "nothing is installed");
        install("grok-1.0.97-linux-x86_64");
        assert_eq!(kept("carried"), None, "back on 1.x");
        assert!(sandboxed_history(&sessions, &[]).is_empty());
        install("agent-host-2.0.6-linux-x86_64");
        for id in ["carried", "only-2x"] {
            assert_eq!(kept(id), Some(None), "{id}");
        }
        assert_eq!(kept("strict"), Some(Some("strict".to_owned())));
        for id in ["only-1x", "unknown"] {
            assert_eq!(kept(id), None, "{id}");
        }
    }

    /// 2.x lists a sandbox's conversations only inside it, so their rows come
    /// from their `meta.json`, as 2.0.6 writes it. A folder that could not be
    /// the flag's value is no sandbox.
    #[cfg(unix)]
    #[test]
    fn a_sandboxs_conversations_are_listed_from_their_own_records() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let sessions = home.join("sessions");
        for directory in ["bin", "downloads", "sessions"] {
            std::fs::create_dir_all(home.join(directory)).unwrap();
        }
        std::fs::write(home.join("downloads/agent-host-2.0.6-linux-x86_64"), "").unwrap();
        std::os::unix::fs::symlink(
            "../downloads/agent-host-2.0.6-linux-x86_64",
            home.join("bin/grok"),
        )
        .unwrap();
        let write = |store: &str, folder: &str, id: &str, title: &str, updated: i64| {
            let directory = home.join(store).join("sessions").join(folder);
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(
                directory.join("meta.json"),
                json!({
                    "schemaVersion": 1, "sessionId": id, "origin": "host-native",
                    "createdAtMs": 1_796_148_682_782_i64, "updatedAtMs": updated,
                    "title": title, "isArchived": false, "workspacePaths": ["/home/a/work"],
                    "latestRootBlobIdHex": "a668"
                })
                .to_string(),
            )
            .unwrap();
        };
        write(
            "daemon/run/strict",
            "one",
            "one",
            "Made in strict",
            1_796_148_683_300,
        );
        write(
            "daemon/run/minimal",
            "two",
            "two",
            "Made in minimal",
            1_796_148_685_611,
        );
        write("daemon/run/strict", "listed", "listed", "Listed already", 1);
        write(
            "daemon/run/strict",
            "moved",
            "another",
            "Not this folder's",
            1,
        );
        write("daemon/run/--x", "flag", "flag", "No sandbox's name", 1);
        write("agent-host", "three", "three", "Listed by Grok Build", 1);
        let rows = sandboxed_history(&sessions, &["listed".to_owned()]);
        let shown: Vec<_> = rows
            .iter()
            .map(|row| {
                (
                    row.identity.native_session_id.as_str(),
                    row.title.as_str(),
                    row.workspace_path.as_ref().map(AgentPath::as_str),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("two", "Made in minimal", Some("/home/a/work")),
                ("one", "Made in strict", Some("/home/a/work")),
            ]
        );
        assert_eq!(kept_by_2x(&sessions, "flag"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_open_1x_record_and_an_open_2x_lease_name_their_conversation() {
        let root = Path::new("/home/a/.grok/sessions");
        let named = |target: &str| linux_holders::session_from_fd_target(Path::new(target), root);
        for target in [
            "/home/a/.grok/sessions/%2Fwork/one/events.jsonl",
            "/home/a/.grok/agent-host/session-leases/one.lock",
            "/home/a/.grok/daemon/run/strict/session-leases/one.lock",
        ] {
            assert_eq!(named(target).as_deref(), Some("one"), "{target}");
        }
        for target in [
            "/home/a/.grok/agent-host/session-leases/.lock",
            "/home/a/.grok/agent-host/session-leases/one",
            "/home/a/.grok/agent-host/session-leases/more/one.lock",
            "/home/a/.grok/agent-host/sessions/one/session.sqlite",
            "/home/a/.grok/agent-host/data.sqlite",
            "/home/b/.grok/agent-host/session-leases/one.lock",
            "/home/a/session-leases/one.lock",
        ] {
            assert_eq!(named(target), None, "{target}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_the_services_own_grok_hosts_and_their_children_are_its_own() {
        use std::collections::{BTreeSet, HashMap};
        // 10 is the service; 20 a Grok host it started, 21 the native
        // process that host's launcher started; 30 a terminal's shell, 31
        // a `grok` run in it; 40 another Agent, 41 a `grok` its command ran.
        let parents = HashMap::from([
            (20, 10),
            (21, 20),
            (30, 10),
            (31, 30),
            (40, 10),
            (41, 40),
            (10, 1),
            (50, 1),
        ]);
        let hosts = BTreeSet::from([20]);
        let own = |pid| linux_holders::is_own_tree(pid, 10, &parents, &hosts);
        assert!(own(10) && own(20) && own(21));
        assert!(!own(30) && !own(31) && !own(40) && !own(41) && !own(50));
        // A host's number outside the service is not the service's.
        let elsewhere = BTreeSet::from([50]);
        assert!(!linux_holders::is_own_tree(50, 10, &parents, &elsewhere));
    }

    #[test]
    fn sessions_are_under_grok_home_else_home_else_userprofile() {
        use std::ffi::OsStr;
        let profile = std::env::temp_dir();
        let home = profile.join("home-marker");
        let grok = profile.join("grok-home");
        let sessions = |home: &Path| home.join(".grok").join("sessions");
        assert_eq!(
            sessions_root_from(None, None, Some(profile.as_os_str())),
            Some(sessions(&profile))
        );
        assert_eq!(
            sessions_root_from(
                None,
                Some(OsStr::new("relative")),
                Some(profile.as_os_str())
            ),
            Some(sessions(&profile))
        );
        assert_eq!(
            sessions_root_from(None, Some(home.as_os_str()), Some(profile.as_os_str())),
            Some(sessions(&home))
        );
        assert_eq!(
            sessions_root_from(Some(grok.as_os_str()), Some(home.as_os_str()), None),
            Some(grok.join("sessions"))
        );
        assert_eq!(
            sessions_root_from(Some(OsStr::new("")), Some(home.as_os_str()), None),
            Some(sessions(&home))
        );
        assert_eq!(
            sessions_root_from(None, None, Some(OsStr::new("relative"))),
            None
        );
        assert_eq!(sessions_root_from(None, None, None), None);
    }

    /// The shapes 1.0.50 writes: a generated title, then the
    /// same field after a rename. Only the rename is the person's title.
    #[test]
    fn a_generated_title_is_the_agents_and_only_a_rename_is_the_persons() {
        use synchord_protocol::SessionTitleSource as Source;
        let generated = json!({"generated_title": "Fixture session title",
            "session_summary": "Fixture session title"});
        assert_eq!(
            title_from_summary(&generated),
            Some(("Fixture session title".to_owned(), Source::Agent))
        );
        let renamed = json!({"generated_title": "Person given title",
            "session_summary": "Fixture session title", "title_is_manual": true});
        assert_eq!(
            title_from_summary(&renamed),
            Some(("Person given title".to_owned(), Source::User))
        );
        let null_manual = json!({"generated_title": "Fixture session title",
            "title_is_manual": null});
        assert_eq!(
            title_from_summary(&null_manual),
            Some(("Fixture session title".to_owned(), Source::Agent))
        );
        assert_eq!(title_from_summary(&json!({"generated_title": "  "})), None);
        assert_eq!(title_from_summary(&json!({})), None);
    }

    /// The vendor delete of a child removes nothing. The parent's delete
    /// removes `subagents/<id>` and leaves the sibling session directory.
    #[test]
    fn purging_a_subagent_removes_its_record_and_sibling_directory() {
        let root = tempfile::tempdir().unwrap();
        let sessions = root.path();
        let id = "01a12600-0000-7000-8000-0000000000aa";
        let record = sessions.join("cwd/parent/subagents").join(id);
        let sibling = sessions.join("cwd").join(id);
        std::fs::create_dir_all(&record).unwrap();
        std::fs::write(record.join("output.json"), "{}").unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::write(
            sibling.join("summary.json"),
            r#"{"session_kind":"subagent"}"#,
        )
        .unwrap();
        let kept = sessions.join("cwd/kept-session");
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(kept.join("summary.json"), r#"{"generated_title":"kept"}"#).unwrap();
        let grand_id = "01a12600-0000-7000-8000-0000000000bb";
        let nested = record.join("subagents").join(grand_id);
        let grand = sessions.join("cwd").join(grand_id);
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(&grand).unwrap();
        std::fs::write(grand.join("summary.json"), r#"{"session_kind":"subagent"}"#).unwrap();

        let children = child_session_dirs_at(sessions, "parent").unwrap();
        assert!(children.iter().any(|path| path == &sibling));
        assert!(children.iter().any(|path| path == &grand));
        assert!(
            children
                .iter()
                .all(|path| path.file_name().unwrap() != "parent")
        );

        assert!(purge_subagent_at(sessions, id).unwrap());
        assert!(!record.exists());
        assert!(!sibling.exists());
        assert!(
            grand.exists(),
            "removing the child leaves the grandchild until that id is deleted"
        );
        assert!(purge_subagent_at(sessions, grand_id).unwrap());
        assert!(!grand.exists());
        assert!(!nested.exists());
        assert!(kept.exists());
        assert!(!purge_subagent_at(sessions, id).unwrap());
        assert!(!purge_subagent_at(sessions, "kept-session").unwrap());
        assert!(kept.exists());
        assert!(purge_subagent_at(sessions, "../x").is_err());
    }

    /// After the parent directory is gone, the leftover is the sibling whose
    /// summary says it is a subagent. A second delete has to remove that
    /// directory. A normal session beside it stays.
    #[test]
    fn an_orphaned_subagent_directory_is_removed_without_its_parent() {
        let root = tempfile::tempdir().unwrap();
        let sessions = root.path();
        let id = "01a17656-0ea1-7142-b339-ef16bbd4e0ca";
        let parent = sessions.join("cwd/parent");
        let sibling = sessions.join("cwd").join(id);
        std::fs::create_dir_all(parent.join("subagents").join(id)).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::write(
            sibling.join("summary.json"),
            r#"{"session_kind":"subagent:general"}"#,
        )
        .unwrap();
        let recorded = child_session_dirs_at(sessions, "parent").unwrap();
        assert_eq!(recorded, vec![sibling.clone()]);
        std::fs::remove_dir_all(&parent).unwrap();
        assert!(
            child_session_dirs_at(sessions, "parent")
                .unwrap()
                .is_empty()
        );
        remove_child_sessions(&recorded).unwrap();
        assert!(!sibling.exists());

        let again = sessions.join("cwd").join(id);
        std::fs::create_dir_all(&again).unwrap();
        std::fs::write(again.join("summary.json"), r#"{"session_kind":"subagent"}"#).unwrap();
        assert!(purge_subagent_at(sessions, id).unwrap());
        assert!(!again.exists());
        assert!(!purge_subagent_at(sessions, "unknown").unwrap());
    }

    #[test]
    fn child_session_dirs_requires_subagent_summary_and_skips_shared_children() {
        let root = tempfile::tempdir().unwrap();
        let sessions = root.path();
        let real_child = "01a205e6-0000-7000-8000-000000000001";
        let shared_child = "01a205e6-0000-7000-8000-000000000002";
        let chat_sibling = "01a205e6-0000-7000-8000-000000000003";
        let fork_sibling = "01a205e6-0000-7000-8000-000000000004";
        let missing_summary = "01a205e6-0000-7000-8000-000000000005";

        for id in [
            real_child,
            shared_child,
            chat_sibling,
            fork_sibling,
            missing_summary,
        ] {
            std::fs::create_dir_all(sessions.join("cwd/parent-a/subagents").join(id)).unwrap();
            std::fs::create_dir_all(sessions.join("cwd").join(id)).unwrap();
        }
        std::fs::create_dir_all(sessions.join("cwd/parent-b/subagents").join(shared_child))
            .unwrap();
        std::fs::write(
            sessions.join("cwd").join(real_child).join("summary.json"),
            r#"{"session_kind":"subagent"}"#,
        )
        .unwrap();
        std::fs::write(
            sessions.join("cwd").join(shared_child).join("summary.json"),
            r#"{"session_kind":"subagent:explore"}"#,
        )
        .unwrap();
        std::fs::write(
            sessions.join("cwd").join(chat_sibling).join("summary.json"),
            r#"{"generated_title":"Normal chat"}"#,
        )
        .unwrap();
        std::fs::write(
            sessions.join("cwd").join(fork_sibling).join("summary.json"),
            r#"{"session_kind":"fork","generated_title":"Forked chat"}"#,
        )
        .unwrap();

        let from_a = child_session_dirs_at(sessions, "parent-a").unwrap();
        assert_eq!(from_a, vec![sessions.join("cwd").join(real_child)]);

        // Purging a non-subagent sibling whose name appeared under `subagents/`
        // removes only the `subagents/` entry and leaves the conversation intact.
        assert!(purge_subagent_at(sessions, chat_sibling).unwrap());
        assert!(
            sessions
                .join("cwd")
                .join(chat_sibling)
                .join("summary.json")
                .is_file()
        );
        assert!(
            !sessions
                .join("cwd/parent-a/subagents")
                .join(chat_sibling)
                .exists()
        );

        // Once parent-a is gone, parent-b is the sole remaining owner of shared_child.
        std::fs::remove_dir_all(sessions.join("cwd/parent-a")).unwrap();
        let from_b = child_session_dirs_at(sessions, "parent-b").unwrap();
        assert_eq!(from_b, vec![sessions.join("cwd").join(shared_child)]);
    }

    #[test]
    fn a_symlinked_subagent_record_is_left_in_place() {
        let root = tempfile::tempdir().unwrap();
        let sessions = root.path();
        let id = "01a12600-0000-7000-8000-0000000000cc";
        let outside = root.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret"), "keep").unwrap();
        let subagents = sessions.join("cwd/parent/subagents");
        std::fs::create_dir_all(&subagents).unwrap();
        crate::test_paths::directory_link(&outside, &subagents.join(id));
        let error = purge_subagent_at(sessions, id).unwrap_err();
        assert!(error.contains("symlink"), "{error}");
        assert_eq!(
            std::fs::read_to_string(outside.join("secret")).unwrap(),
            "keep"
        );
        assert!(
            subagents
                .join(id)
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn a_bounded_replay_keeps_an_orphan_answer_without_inventing_its_prompt() {
        let updates = vec![
            json!({"update":{"sessionUpdate":"agent_message_chunk","content":{"text":"earlier prompt omitted"}}}),
            json!({"update":{"sessionUpdate":"user_message_chunk","content":{"text":"latest question"},"_meta":{"promptIndex":999}}}),
            json!({"update":{"sessionUpdate":"agent_message_chunk","content":{"text":"LATEST ANSWER"}}}),
        ];
        let events = project(&updates, true).unwrap();
        assert!(
            matches!(&events[0].event, SessionEventKind::TurnStarted { prompt, .. } if prompt.is_empty())
        );
        assert!(events.iter().any(|e| matches!(&e.event, SessionEventKind::TurnStarted { prompt, .. } if prompt == "latest question")));
        assert!(events.iter().any(|e| matches!(&e.event, SessionEventKind::AgentMessageChunk { text } if text == "LATEST ANSWER")));
        assert!(!project(&updates, false).unwrap().iter().any(|e| matches!(&e.event, SessionEventKind::AgentMessageChunk { text } if text == "earlier prompt omitted")));
    }

    /// The replay Grok 1.0.40 sent for a two-prompt session with one tool call
    /// (a local measurement).
    #[test]
    fn a_replay_becomes_one_turn_per_prompt() {
        let update = |value: Value| json!({"sessionId": "s", "update": value});
        let updates = vec![
            update(
                json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "first "}, "_meta": {"promptIndex": 0}}),
            ),
            update(
                json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "prompt"}, "_meta": {"promptIndex": 0}}),
            ),
            update(
                json!({"sessionUpdate": "tool_call", "toolCallId": "call_1", "title": "run_terminal_command", "status": "failed"}),
            ),
            update(
                json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "GROK-REPLY"}}),
            ),
            update(
                json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "second prompt"}, "_meta": {"promptIndex": 1}}),
            ),
            update(
                json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "SECOND"}}),
            ),
            update(json!({"sessionUpdate": "available_commands_update", "availableCommands": []})),
        ];
        let events = project(&updates, false).unwrap();
        let kinds: Vec<&str> = events
            .iter()
            .map(|event| match &event.event {
                SessionEventKind::TurnStarted { .. } => "started",
                SessionEventKind::ToolCall { .. } => "tool",
                SessionEventKind::AgentMessageChunk { .. } => "text",
                SessionEventKind::TurnCompleted { .. } => "completed",
                _ => "other",
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "started",
                "tool",
                "text",
                "completed",
                "started",
                "text",
                "completed"
            ]
        );
        let SessionEventKind::TurnStarted { prompt, .. } = &events[0].event else {
            panic!()
        };
        assert_eq!(prompt, "first prompt");
        let SessionEventKind::ToolCall {
            title,
            status,
            kind,
            ..
        } = &events[1].event
        else {
            panic!()
        };
        assert_eq!(title, "run_terminal_command");
        assert_eq!(*status, synchord_protocol::ToolCallStatus::Failed);
        assert_eq!(*kind, Some(synchord_protocol::ToolKind::Execute));
        assert_ne!(events[0].turn_id, events[4].turn_id);
        assert!(events.windows(2).all(|pair| pair[0].seq + 1 == pair[1].seq));
    }

    #[test]
    fn a_subagent_directory_is_not_a_history_row() {
        let root = tempfile::tempdir().unwrap();
        let child = "01a12600-0000-7000-8000-0000000000aa";
        let other = "01a12600-0000-7000-8000-0000000000cc";
        std::fs::create_dir_all(root.path().join("cwd/parent-session/subagents").join(child))
            .unwrap();
        std::fs::create_dir_all(root.path().join("cwd").join(other)).unwrap();
        assert!(subagent_directory(root.path(), child));
        assert!(!subagent_directory(root.path(), other));
        assert!(!subagent_directory(
            root.path(),
            "01a12600-0000-7000-8000-0000000000bb"
        ));
        let nested = "01a12600-0000-7000-8000-0000000000dd";
        std::fs::create_dir_all(
            root.path()
                .join("cwd/parent-session/subagents")
                .join(child)
                .join("subagents")
                .join(nested),
        )
        .unwrap();
        assert!(subagent_directory(root.path(), nested));
        #[cfg(unix)]
        {
            let link = root.path().join("elsewhere");
            std::fs::create_dir_all(link.join("subagents").join(other)).unwrap();
            std::os::unix::fs::symlink(&link, root.path().join("cwd/linked")).unwrap();
            assert!(
                !subagent_directory(root.path(), other),
                "a symlinked workspace is not walked"
            );
        }
    }

    #[test]
    fn a_path_shaped_session_id_is_refused() {
        assert!(reject_session_id("01a126cb-802e-7a73-99bb-029203087503").is_ok());
        for id in ["../x", "a/b", r"a\b", ".", "..", "a/../b"] {
            assert!(reject_session_id(id).is_err(), "{id}");
        }
    }

    #[test]
    fn a_vendor_refusal_is_an_error_and_a_bare_success_is_not() {
        assert!(deleted(json!({"success": true})).is_ok());
        assert!(deleted(json!({})).is_ok());
        assert!(deleted(json!({"success": false})).is_err());
    }

    fn wide_budget(page: usize) -> SearchBudget {
        SearchBudget {
            max_sessions: 100,
            max_bytes: 1024 * 1024,
            max_time: Duration::from_secs(30),
            page,
        }
    }

    /// Absolute in the Agent namespace on this platform. A Unix path is not
    /// absolute on Windows, and `AgentPath` drops it.
    fn planted_workspace() -> &'static str {
        if cfg!(windows) {
            r"C:\grok-search-workspace"
        } else {
            "/tmp/grok-search-workspace"
        }
    }

    fn plant(root: &Path, id: &str, title: &str, updated: &str, chat: &str) {
        let dir = root.join("workspace").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("summary.json"),
            serde_json::to_vec(&json!({
                "info": {"id": id, "cwd": planted_workspace()},
                "generated_title": title,
                "updated_at": updated,
                "session_summary": "session-summary-only-token"
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(dir.join("chat_history.jsonl"), chat).unwrap();
    }

    fn ids(page: &ListNativeSessionsResponse) -> Vec<&str> {
        page.sessions
            .iter()
            .map(|row| row.identity.native_session_id.as_str())
            .collect()
    }

    fn write_summary(root: &Path, id: &str, summary: Value) {
        let dir = root.join("workspace").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("summary.json"),
            serde_json::to_vec(&summary).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn disk_history_keeps_a_chat_row_and_skips_an_empty_directory() {
        let root = tempfile::tempdir().unwrap();
        write_summary(
            root.path(),
            "chat-row",
            json!({
                "info": {"id": "chat-row", "cwd": planted_workspace()},
                "num_messages": 0,
                "num_chat_messages": 2,
                "updated_at": "2026-10-25T00:00:00Z"
            }),
        );
        write_summary(
            root.path(),
            "empty-row",
            json!({
                "info": {"id": "empty-row", "cwd": planted_workspace()},
                "num_messages": 0,
                "num_chat_messages": 0
            }),
        );
        write_summary(
            root.path(),
            "child-row",
            json!({
                "info": {"id": "child-row", "cwd": planted_workspace()},
                "session_kind": "subagent",
                "num_chat_messages": 4
            }),
        );
        let rows = disk_history(root.path(), &["chat-row".to_owned()]);
        assert!(
            rows.is_empty(),
            "an id the vendor already listed is not repeated"
        );
        let rows = disk_history(root.path(), &[]);
        assert_eq!(
            rows.iter()
                .map(|row| row.identity.native_session_id.as_str())
                .collect::<Vec<_>>(),
            ["chat-row"]
        );
        assert_eq!(
            rows[0].workspace_path.as_ref().map(|path| path.as_str()),
            Some(planted_workspace())
        );
        assert_eq!(rows[0].title, "chat-row");
    }

    #[test]
    fn disk_load_uses_the_stored_cwd_spelling() {
        let root = tempfile::tempdir().unwrap();
        write_summary(
            root.path(),
            "kept-cwd",
            json!({
                "info": {"id": "kept-cwd", "cwd": planted_workspace()},
                "generated_title": "Kept",
                "num_messages": 1
            }),
        );
        let (row, cwd) = disk_load_target(root.path(), "kept-cwd").unwrap();
        assert_eq!(cwd, planted_workspace());
        assert_eq!(row.title, "Kept");
        assert!(disk_load_target(root.path(), "missing").is_none());
        std::fs::create_dir_all(root.path().join("workspace/parent/subagents/kept-cwd")).unwrap();
        assert!(
            disk_load_target(root.path(), "kept-cwd").is_none(),
            "a subagent id is not loaded from the sibling directory"
        );
    }

    /// Matches keep the catalog order: newer `updated_at` first, then session
    /// id. Filtering does not follow directory order.
    #[test]
    fn search_returns_only_matches_in_catalog_order_in_english_and_chinese() {
        let root = tempfile::tempdir().unwrap();
        plant(
            root.path(),
            "session-z",
            "Parser notes",
            "2026-03-02T00:00:00Z",
            "{\"type\":\"user\",\"content\":\"Explain the parser\"}\n{\"type\":\"system\",\"content\":\"lexer hidden\"}\n",
        );
        plant(
            root.path(),
            "session-a",
            "same day",
            "2026-03-02T00:00:00Z",
            "{\"type\":\"assistant\",\"content\":\"the lexer table is ready\"}\n{\"type\":\"reasoning\",\"content\":\"parser hidden\"}\n{\"type\":\"tool_result\",\"content\":\"parser hidden\"}\n",
        );
        plant(
            root.path(),
            "session-m",
            "其他",
            "2026-01-15T12:00:00Z",
            "{\"type\":\"user\",\"content\":\"请看解析器的词法\"}\n",
        );
        plant(
            root.path(),
            "session-blocks",
            "blocks",
            "2026-07-01T00:00:00Z",
            "{\"type\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"block history token\"},{\"type\":\"image\",\"url\":\"http://example.invalid/x\"}]}\n",
        );
        plant(
            root.path(),
            "session-no",
            "unrelated",
            "2026-06-01T00:00:00Z",
            "{\"type\":\"system\",\"content\":\"parser lexer 解析器 shared-token\"}\n",
        );
        // Directory order is session-a, session-m, session-no, session-z.
        // Recency puts the two March rows first, id ascending, then January.
        let parser = search_catalog(
            root.path(),
            Cursor::parse(None, Some("PARSER")).unwrap(),
            wide_budget(50),
        )
        .unwrap();
        assert_eq!(ids(&parser), ["session-z"]);
        assert!(parser.notes.is_empty());
        assert!(parser.next_cursor.is_none());
        assert_eq!(parser.sessions[0].title, "Parser notes");
        assert_eq!(
            parser.sessions[0]
                .workspace_path
                .as_ref()
                .map(|path| path.as_str()),
            Some(planted_workspace())
        );
        let lexer = search_catalog(
            root.path(),
            Cursor::parse(None, Some(" LeXeR ")).unwrap(),
            wide_budget(50),
        )
        .unwrap();
        assert_eq!(ids(&lexer), ["session-a"]);
        let blocks = search_catalog(
            root.path(),
            Cursor::parse(None, Some("block history token")).unwrap(),
            wide_budget(50),
        )
        .unwrap();
        assert_eq!(ids(&blocks), ["session-blocks"]);
        let image = search_catalog(
            root.path(),
            Cursor::parse(None, Some("example.invalid")).unwrap(),
            wide_budget(50),
        )
        .unwrap();
        assert!(
            image.sessions.is_empty(),
            "a non-text block is not the message body"
        );
        let chinese = search_catalog(
            root.path(),
            Cursor::parse(None, Some("解析器")).unwrap(),
            wide_budget(50),
        )
        .unwrap();
        assert_eq!(ids(&chinese), ["session-m"]);
        assert_eq!(chinese.sessions[0].title, "其他");
        let summary_only = search_catalog(
            root.path(),
            Cursor::parse(None, Some("session-summary-only-token")).unwrap(),
            wide_budget(50),
        )
        .unwrap();
        assert!(summary_only.sessions.is_empty());
        let literal = search_catalog(
            root.path(),
            Cursor::parse(None, Some("p.rser")).unwrap(),
            wide_budget(50),
        )
        .unwrap();
        assert!(
            literal.sessions.is_empty(),
            "a dot is literal, not any character"
        );

        // Same-day tie and an older hit. Directory order would put session-m
        // between the March rows.
        let chat = root.path().join("workspace/session-z/chat_history.jsonl");
        std::fs::write(
            &chat,
            "{\"type\":\"user\",\"content\":\"Explain the parser shared-token\"}\n",
        )
        .unwrap();
        std::fs::write(
            root.path().join("workspace/session-a/chat_history.jsonl"),
            "{\"type\":\"assistant\",\"content\":\"the lexer table shared-token\"}\n",
        )
        .unwrap();
        std::fs::write(
            root.path().join("workspace/session-m/chat_history.jsonl"),
            "{\"type\":\"user\",\"content\":\"请看解析器 shared-token\"}\n",
        )
        .unwrap();
        let page = search_catalog(
            root.path(),
            Cursor::parse(None, Some("shared-token")).unwrap(),
            wide_budget(2),
        )
        .unwrap();
        assert_eq!(ids(&page), ["session-a", "session-z"]);
        let cursor = page.next_cursor.clone().unwrap();
        let rest = search_catalog(
            root.path(),
            Cursor::parse(Some(&cursor), Some("SHARED-TOKEN")).unwrap(),
            wide_budget(2),
        )
        .unwrap();
        assert_eq!(ids(&rest), ["session-m"]);
        assert!(rest.next_cursor.is_none());
        let mismatched = Cursor::parse(Some(&cursor), Some("解析器"));
        assert!(
            mismatched
                .unwrap_err()
                .contains("does not match this search"),
            "a cursor from one query cannot page another"
        );
        assert!(
            Cursor::parse(Some(&cursor), Some("  ")).is_err(),
            "a search cursor is not a blank catalog page"
        );
    }

    #[test]
    fn a_search_cursor_rejects_a_different_query_and_a_bad_shape() {
        let cursor = Cursor {
            offset: 50,
            query: "parser".into(),
        }
        .encode()
        .unwrap();
        assert!(cursor.starts_with("grok:v1:"));
        assert_eq!(
            Cursor::parse(Some(&cursor), Some(" Parser "))
                .unwrap()
                .offset,
            50
        );
        for query in ["lexer", "parsers", " parser."] {
            let error = Cursor::parse(Some(&cursor), Some(query)).unwrap_err();
            assert!(
                error.contains("does not match this search"),
                "{query}: {error}"
            );
        }
        assert!(Cursor::parse(Some("vendor-cursor"), Some("parser")).is_err());
        assert!(Cursor::parse(Some("grok:v1:not-base64"), Some("parser")).is_err());
        let extra = format!(
            "grok:v1:{}",
            URL_SAFE_NO_PAD.encode(br#"{"offset":0,"query":"parser","extra":1}"#)
        );
        assert!(Cursor::parse(Some(&extra), Some("parser")).is_err());
        assert!(Cursor::parse(None, Some(&"x".repeat(1025))).is_err());
        assert!(Cursor::parse(None, Some("line\n")).is_err());
        let far = Cursor {
            offset: SEARCH_MAX_SESSIONS + 1,
            query: "parser".into(),
        }
        .encode()
        .unwrap();
        assert!(Cursor::parse(Some(&far), Some("parser")).is_err());
    }

    #[test]
    fn an_over_limit_scan_notes_the_session_it_reached() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("workspace/sess-a");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::write(
            first.join("summary.json"),
            br#"{"generated_title":"plain","updated_at":"2026-01-01T00:00:00Z","info":{"cwd":"/tmp/ws"}}"#,
        )
        .unwrap();
        let mut chat = br#"{"type":"user","content":"english-hit"}"#.to_vec();
        chat.push(b'\n');
        chat.extend_from_slice(br#"{"type":"assistant","content":"cut-only-token"#);
        chat.extend(std::iter::repeat_n(b'x', 4000));
        std::fs::write(first.join("chat_history.jsonl"), &chat).unwrap();
        plant(
            root.path(),
            "sess-b",
            "english-hit later",
            "2026-06-01T00:00:00Z",
            "{\"type\":\"user\",\"content\":\"cut-only-token also later\"}\n",
        );
        let summary_len = std::fs::metadata(first.join("summary.json")).unwrap().len();
        let first_line = br#"{"type":"user","content":"english-hit"}"#.len() as u64 + 1;
        let tight = SearchBudget {
            max_sessions: 100,
            max_bytes: summary_len + first_line + 8,
            max_time: Duration::from_secs(30),
            page: 50,
        };
        let hit = search_catalog(
            root.path(),
            Cursor::parse(None, Some("english-hit")).unwrap(),
            tight,
        )
        .unwrap();
        assert_eq!(ids(&hit), ["sess-a"]);
        assert!(
            hit.notes[0].contains("sess-a") && hit.notes[0].contains("byte limit"),
            "{}",
            hit.notes[0]
        );
        assert!(hit.notes[0].contains("Later sessions were not searched"));
        let tight = SearchBudget {
            max_sessions: 100,
            max_bytes: summary_len + first_line + 8,
            max_time: Duration::from_secs(30),
            page: 50,
        };
        let cut = search_catalog(
            root.path(),
            Cursor::parse(None, Some("cut-only-token")).unwrap(),
            tight,
        )
        .unwrap();
        assert!(
            cut.sessions.is_empty(),
            "the cut line is not a match: {}",
            cut.sessions.len()
        );
        assert!(cut.notes[0].contains("byte limit"));

        let sessions = SearchBudget {
            max_sessions: 1,
            max_bytes: 1024 * 1024,
            max_time: Duration::from_secs(30),
            page: 50,
        };
        let capped = search_catalog(
            root.path(),
            Cursor::parse(None, Some("english-hit")).unwrap(),
            sessions,
        )
        .unwrap();
        assert_eq!(ids(&capped), ["sess-a"]);
        assert!(
            capped.notes[0].contains("session limit") && capped.notes[0].contains("sess-a"),
            "{}",
            capped.notes[0]
        );

        let expired = SearchBudget {
            max_sessions: 100,
            max_bytes: 1024 * 1024,
            max_time: Duration::ZERO,
            page: 50,
        };
        let timed = search_catalog(
            root.path(),
            Cursor::parse(None, Some("english-hit")).unwrap(),
            expired,
        )
        .unwrap();
        assert!(timed.sessions.is_empty());
        assert!(
            timed.notes[0].contains("before the first session")
                && timed.notes[0].contains("time limit"),
            "{}",
            timed.notes[0]
        );

        let empty_budget = SearchBudget {
            max_sessions: 100,
            max_bytes: 0,
            max_time: Duration::from_secs(30),
            page: 50,
        };
        let unread = search_catalog(
            root.path(),
            Cursor::parse(None, Some("english-hit")).unwrap(),
            empty_budget,
        )
        .unwrap();
        assert!(unread.sessions.is_empty());
        assert!(
            unread.notes[0].contains("byte limit"),
            "{}",
            unread.notes[0]
        );
    }

    #[test]
    fn search_skips_subagents_symlinks_and_ids_that_are_not_rows() {
        let root = tempfile::tempdir().unwrap();
        plant(
            root.path(),
            "parent-session",
            "parent plain",
            "2026-05-01T00:00:00Z",
            "",
        );
        let child = root
            .path()
            .join("workspace/parent-session/subagents/child-session");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::write(
            child.join("summary.json"),
            br#"{"generated_title":"parser child","updated_at":"2026-05-02T00:00:00Z"}"#,
        )
        .unwrap();
        std::fs::write(
            child.join("chat_history.jsonl"),
            "{\"type\":\"user\",\"content\":\"parser child body\"}\n",
        )
        .unwrap();
        // A control character is not a session id. It sorts before the real
        // row; counting it would spend the one-session budget and hide the row.
        // Windows rejects that directory name, so the plant is Unix-only.
        #[cfg(unix)]
        {
            let skipped = root.path().join("workspace").join("\u{1}skip");
            std::fs::create_dir_all(&skipped).unwrap();
            std::fs::write(
                skipped.join("summary.json"),
                br#"{"generated_title":"parser skipped","updated_at":"2026-05-03T00:00:00Z"}"#,
            )
            .unwrap();
        }
        let found = search_catalog(
            root.path(),
            Cursor::parse(None, Some("parser")).unwrap(),
            wide_budget(50),
        )
        .unwrap();
        assert!(
            found.sessions.is_empty(),
            "a child and an invalid id are not rows"
        );
        let one = SearchBudget {
            max_sessions: 1,
            max_bytes: 1024 * 1024,
            max_time: Duration::from_secs(30),
            page: 50,
        };
        let parent = search_catalog(
            root.path(),
            Cursor::parse(None, Some("parent plain")).unwrap(),
            one,
        )
        .unwrap();
        assert_eq!(ids(&parent), ["parent-session"]);
        assert!(
            parent.notes.is_empty(),
            "the invalid id is not counted: {:?}",
            parent.notes
        );

        #[cfg(unix)]
        {
            let elsewhere = tempfile::tempdir().unwrap();
            let hidden = elsewhere.path().join("hidden-session");
            std::fs::create_dir_all(&hidden).unwrap();
            std::fs::write(
                hidden.join("summary.json"),
                br#"{"generated_title":"linked parser","updated_at":"2026-05-04T00:00:00Z"}"#,
            )
            .unwrap();
            std::os::unix::fs::symlink(elsewhere.path(), root.path().join("linked")).unwrap();
            let linked = search_catalog(
                root.path(),
                Cursor::parse(None, Some("linked parser")).unwrap(),
                wide_budget(50),
            )
            .unwrap();
            assert!(
                linked.sessions.is_empty(),
                "a symlinked workspace is not walked"
            );
        }
    }

    #[test]
    fn read_disk_session_projects_updates_without_touching_session_files() {
        let root = tempfile::tempdir().unwrap();
        let dir = root
            .path()
            .join("workspace/01a205fe-e9c4-7ff1-b54f-b4dbff23ed7c");
        std::fs::create_dir_all(&dir).unwrap();
        let summary_bytes = serde_json::to_vec(&json!({
            "info": {"id": "01a205fe-e9c4-7ff1-b54f-b4dbff23ed7c", "cwd": planted_workspace()},
            "generated_title": "Disk preview session",
            "updated_at": "2026-11-23T01:22:01Z",
            "num_messages": 6,
            "num_chat_messages": 4
        }))
        .unwrap();
        let updates_text = [
            json!({
                "timestamp": 1795396921,
                "method": "session/update",
                "params": {
                    "sessionId": "01a205fe-e9c4-7ff1-b54f-b4dbff23ed7c",
                    "update": {
                        "sessionUpdate": "user_message_chunk",
                        "content": {"type": "text", "text": "FIRST_MSG"},
                        "_meta": {"promptIndex": 0}
                    }
                }
            })
            .to_string(),
            json!({
                "timestamp": 1795396921,
                "method": "session/update",
                "params": {
                    "sessionId": "01a205fe-e9c4-7ff1-b54f-b4dbff23ed7c",
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": "FIRST_REPLY"}
                    }
                }
            })
            .to_string(),
            json!({
                "timestamp": 1795396921,
                "method": "_x.ai/session/update",
                "params": {
                    "sessionId": "01a205fe-e9c4-7ff1-b54f-b4dbff23ed7c",
                    "update": {"sessionUpdate": "turn_completed", "stop_reason": "end_turn"}
                }
            })
            .to_string(),
        ]
        .join("\n")
            + "\n";
        std::fs::write(dir.join("summary.json"), &summary_bytes).unwrap();
        std::fs::write(dir.join("updates.jsonl"), updates_text.as_bytes()).unwrap();
        let summary_mtime = std::fs::metadata(dir.join("summary.json"))
            .unwrap()
            .modified()
            .unwrap();
        let updates_mtime = std::fs::metadata(dir.join("updates.jsonl"))
            .unwrap()
            .modified()
            .unwrap();

        let response = read_disk_session(root.path(), "01a205fe-e9c4-7ff1-b54f-b4dbff23ed7c")
            .unwrap()
            .expect("disk session with updates.jsonl is read without HistoryReader");
        assert_eq!(response.session.title, "Disk preview session");
        assert!(response.history_complete);
        assert!(!response.truncated);
        assert!(response.events.iter().any(|event| {
            matches!(&event.event, SessionEventKind::TurnStarted { prompt, .. } if prompt == "FIRST_MSG")
        }));
        assert!(response.events.iter().any(|event| {
            matches!(&event.event, SessionEventKind::AgentMessageChunk { text } if text == "FIRST_REPLY")
        }));
        assert_eq!(
            std::fs::read(dir.join("summary.json")).unwrap(),
            summary_bytes
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("updates.jsonl")).unwrap(),
            updates_text
        );
        assert_eq!(
            std::fs::metadata(dir.join("summary.json"))
                .unwrap()
                .modified()
                .unwrap(),
            summary_mtime
        );
        assert_eq!(
            std::fs::metadata(dir.join("updates.jsonl"))
                .unwrap()
                .modified()
                .unwrap(),
            updates_mtime
        );
    }
}
