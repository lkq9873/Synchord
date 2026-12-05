//! Read-only, bounded title/message search. The existing unqueried catalog
//! keeps its old cursor and read path; search cursors are bound to the query.
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use synchord_protocol::{ListNativeSessionsResponse, NativeSessionSummary};

const MAX_SESSIONS: usize = 10_000;
const MAX_ENTRIES: usize = 40_000;
const MAX_QUERY: usize = 1024;
const PREFIX: &str = "claude:v1:";
const HEAD_BYTES: u64 = 256 * 1024;

pub(super) fn validate_query(query: &str) -> Result<(), String> {
    if query.len() > MAX_QUERY || query.chars().any(char::is_control) {
        return Err("Invalid Claude Code history search (maximum 1024 bytes)".into());
    }
    Ok(())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Cursor {
    offset: usize,
    query: String,
    #[serde(default)]
    pub(super) source: Option<String>,
    #[serde(default)]
    pub(super) store: String,
}

impl Cursor {
    #[cfg(test)]
    pub(super) fn parse(cursor: Option<&str>, query: &str) -> Result<Self, String> {
        Self::parse_for(cursor, query, None, "")
    }

    pub(super) fn parse_for(
        cursor: Option<&str>,
        query: &str,
        source: Option<&str>,
        store: &str,
    ) -> Result<Self, String> {
        validate_query(query)?;
        let query = query.trim().to_lowercase();
        let Some(cursor) = cursor else {
            return Ok(Self {
                offset: 0,
                query,
                source: source.map(str::to_owned),
                store: store.to_owned(),
            });
        };
        let parsed: Self = cursor
            .strip_prefix(PREFIX)
            .and_then(|s| URL_SAFE_NO_PAD.decode(s).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .ok_or("Invalid Claude Code history search cursor")?;
        if parsed.offset > MAX_SESSIONS || parsed.query != query {
            return Err(
                "Claude Code history cursor does not match this search; refresh the catalog".into(),
            );
        }
        let expected_source = source.map(str::to_owned);
        // Legacy cursors (no source) belong to the CLI store only.
        let parsed_source = parsed.source.clone().or_else(|| {
            if parsed.store.is_empty() {
                None
            } else {
                parsed.source.clone()
            }
        });
        if parsed_source != expected_source || parsed.store != store {
            return Err(
                "Claude Code history cursor does not match this source; refresh the catalog".into(),
            );
        }
        Ok(Self {
            offset: parsed.offset,
            query: parsed.query,
            source: expected_source,
            store: store.to_owned(),
        })
    }

    fn encode(self) -> Result<String, String> {
        serde_json::to_vec(&self)
            .map(|bytes| format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes)))
            .map_err(|e| e.to_string())
    }
}

pub(super) struct Budget {
    file_bytes: u64,
    remaining: u64,
    deadline: Instant,
    max_sessions: usize,
    max_entries: usize,
    page: usize,
}

impl Budget {
    pub(super) fn standard() -> Self {
        Self {
            file_bytes: 2 * 1024 * 1024,
            remaining: 32 * 1024 * 1024,
            deadline: Instant::now() + Duration::from_secs(8),
            max_sessions: MAX_SESSIONS,
            max_entries: MAX_ENTRIES,
            page: super::PAGE,
        }
    }
}

fn directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_dir())
}

type Transcript = (String, PathBuf, u64);

/// Only project/<UUID>.jsonl, never subagents or linked directories/files.
/// Enumeration is bounded too, before allocating/sorting the candidate list.
fn discover(root: &Path, budget: &Budget, notes: &mut Vec<String>) -> Vec<Transcript> {
    let mut files = Vec::new();
    let mut entries = 0;
    let mut reason = None;
    if !directory(root) {
        return files;
    }
    'projects: for project in std::fs::read_dir(root).into_iter().flatten().flatten() {
        entries += 1;
        if Instant::now() >= budget.deadline {
            reason = Some("time limit");
            break;
        }
        if entries > budget.max_entries {
            reason = Some("directory entry limit");
            break;
        }
        if !directory(&project.path()) {
            continue;
        }
        for entry in std::fs::read_dir(project.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            entries += 1;
            if Instant::now() >= budget.deadline {
                reason = Some("time limit");
                break 'projects;
            }
            if entries > budget.max_entries {
                reason = Some("directory entry limit");
                break 'projects;
            }
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if uuid::Uuid::parse_str(id).is_err() {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.file_type().is_file() {
                continue;
            }
            if files.len() == budget.max_sessions {
                reason = Some("session limit");
                break 'projects;
            }
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |t| t.as_secs());
            files.push((id.to_owned(), path, modified));
        }
    }
    if let Some(reason) = reason {
        notes.push(format!("Claude Code history search stopped discovering transcripts after {} candidates ({reason}); remaining conversations were not searched.", files.len()));
    }
    files.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    files
}

fn read_bytes(
    file: &mut std::fs::File,
    limit: u64,
    budget: &mut Budget,
) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    while (bytes.len() as u64) < limit && Instant::now() < budget.deadline {
        let want = (limit - bytes.len() as u64)
            .min(chunk.len() as u64)
            .min(budget.remaining) as usize;
        if want == 0 {
            break;
        }
        let read = file.read(&mut chunk[..want])?;
        if read == 0 {
            break;
        }
        budget.remaining -= read as u64;
        bytes.extend_from_slice(&chunk[..read]);
    }
    Ok(bytes)
}

/// Only whole UTF-8 JSON lines are parsed. The tail includes a lookbehind
/// byte in its budget so an exactly aligned first line is retained correctly.
fn lines(bytes: &[u8], complete_end: bool) -> Vec<String> {
    let mut parts = bytes.split(|b| *b == b'\n').collect::<Vec<_>>();
    if !complete_end || parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }
    parts
        .into_iter()
        .filter_map(|p| std::str::from_utf8(p).ok().map(str::to_owned))
        .collect()
}

fn window(path: &Path, budget: &mut Budget) -> std::io::Result<(Vec<String>, bool)> {
    if !std::fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(std::io::Error::other("not a regular transcript"));
    }
    let mut file = std::fs::File::open(path)?;
    if !file.metadata()?.file_type().is_file() {
        return Err(std::io::Error::other("not a regular transcript"));
    }
    let len = file.metadata()?.len();
    let cap = budget.file_bytes.min(budget.remaining);
    if len <= cap {
        let bytes = read_bytes(&mut file, len, budget)?;
        return Ok((
            lines(&bytes, bytes.len() as u64 == len),
            bytes.len() as u64 != len,
        ));
    }
    let head = read_bytes(&mut file, HEAD_BYTES.min(cap / 8), budget)?;
    let mut result = lines(&head, false);
    let tail_cap = cap.saturating_sub(head.len() as u64);
    if tail_cap > 1 && Instant::now() < budget.deadline {
        let start = len.saturating_sub(tail_cap);
        file.seek(SeekFrom::Start(start))?;
        let tail = read_bytes(&mut file, tail_cap, budget)?;
        let complete_end = start + tail.len() as u64 == len;
        // Byte 0 is the lookbehind, not message data. If it is a newline,
        // byte 1 begins a complete line; otherwise discard the partial line.
        let first = if tail.first() == Some(&b'\n') {
            Some(1)
        } else {
            tail.iter().position(|b| *b == b'\n').map(|at| at + 1)
        };
        if let Some(first) = first {
            result.extend(lines(&tail[first..], complete_end));
        }
    }
    Ok((result, true))
}

/// Main-thread user/assistant text only, never keys, tool payloads/results,
/// thinking, images, paths, ids, sidechains or synthetic compaction summaries.
fn message_texts(entry: &Value) -> Vec<&str> {
    if !matches!(entry["type"].as_str(), Some("user" | "assistant"))
        || ["isSidechain", "isMeta", "isCompactSummary"]
            .iter()
            .any(|k| entry[*k].as_bool() == Some(true))
    {
        return vec![];
    }
    match entry.pointer("/message/content") {
        Some(Value::String(text)) => vec![text],
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter(|b| b["type"].as_str() == Some("text"))
            .filter_map(|b| b["text"].as_str())
            .collect(),
        _ => vec![],
    }
}

#[cfg(test)]
pub(super) fn run(
    root: &Path,
    cursor: Cursor,
    budget: Budget,
) -> Result<ListNativeSessionsResponse, String> {
    run_listed(root, cursor, budget, &super::Listing::default())
}

pub(super) fn run_listed(
    root: &Path,
    cursor: Cursor,
    mut budget: Budget,
    listing: &super::Listing,
) -> Result<ListNativeSessionsResponse, String> {
    let mut notes = Vec::new();
    let files = discover(root, &budget, &mut notes);
    let mut found: Vec<NativeSessionSummary> = Vec::new();
    let mut cropped = 0;
    let mut unreadable = 0;
    let mut last = None;
    for (id, path, modified) in files {
        let reason = if Instant::now() >= budget.deadline {
            Some("time limit")
        } else if budget.remaining == 0 {
            Some("byte limit")
        } else {
            None
        };
        if let Some(reason) = reason {
            notes.push(format!("Claude Code history search stopped after session {} ({reason}); later conversations were not searched.", last.as_deref().unwrap_or("none")));
            break;
        }
        last = Some(id.clone());
        let (raw, cut) = match window(&path, &mut budget) {
            Ok(raw) => raw,
            Err(_) => {
                unreadable += 1;
                continue;
            }
        };
        cropped += usize::from(cut);
        let scan = super::scan_lines(
            raw.iter()
                .take_while(|_| Instant::now() < budget.deadline)
                .cloned(),
        );
        let Some(hidden_reason) = listing.place(&id, &scan) else {
            continue;
        };
        let title = scan
            .custom_title
            .as_ref()
            .or(scan.ai_title.as_ref())
            .or(scan.first_prompt.as_ref());
        let title_hit = title.is_some_and(|t| t.to_lowercase().contains(&cursor.query));
        let mut body = None;
        for line in &raw {
            if Instant::now() >= budget.deadline {
                break;
            }
            let Ok(entry) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if let Some(text) = message_texts(&entry)
                .into_iter()
                .find(|t| t.to_lowercase().contains(&cursor.query))
            {
                body = Some(text.chars().take(256).collect::<String>());
                break;
            }
        }
        if title_hit || body.is_some() {
            let mut row = super::summary(&id, &scan, modified)?;
            row.snippet = body;
            row.hidden_reason = hidden_reason;
            found.push(row);
        }
    }
    if cropped > 0 {
        notes.push(format!("Claude Code history search used bounded read windows in {cropped} conversations (per-conversation read limit: {} bytes, subject to the remaining overall byte/time budget); only complete lines from the beginning and newest part were searched, and middle or cut lines were omitted.", budget.file_bytes));
    }
    if unreadable > 0 {
        notes.push(format!(
            "Claude Code history search skipped {unreadable} unreadable transcripts."
        ));
    }
    if Instant::now() >= budget.deadline && !notes.iter().any(|n| n.contains("time limit")) {
        notes.push("Claude Code history search stopped while reading message text (time limit); remaining text was not searched.".into());
    }
    let start = cursor.offset.min(found.len());
    let end = start.saturating_add(budget.page).min(found.len());
    let next_cursor = if end < found.len() {
        Some(
            Cursor {
                offset: end,
                query: cursor.query.clone(),
                source: cursor.source.clone(),
                store: cursor.store.clone(),
            }
            .encode()?,
        )
    } else {
        None
    };
    Ok(ListNativeSessionsResponse {
        sessions: found.drain(start..end).collect(),
        notes,
        next_cursor,
    })
}

#[cfg(test)]
mod tests;
