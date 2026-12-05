//! Claude Code keeps each session as `<config>/projects/<project key>/<id>.jsonl`.
//!
//! Listing and reading follow the Agent SDK's documented `listSessions` and
//! `getSessionMessages` (0.3.232): a title is the `/rename` title, then the
//! generated title, then the first real prompt; the conversation is the
//! `parentUuid` chain ending at the recorded leaf; and headless SDK sessions
//! are left out, as terminal `/resume` leaves them out -- Synchord's own
//! stream-JSON sessions are among them and are already in Synchord.
//!
//! Only the `projects` directory is read. Nothing here opens the credentials
//! kept elsewhere in the same configuration directory, starts a process, or
//! writes anything. Explicit deletion is separate and follows the SDK's
//! two single-session file targets after native clients are confirmed closed.
mod checkpoints;
mod desktop_list;
pub(super) mod live;
mod removal;
mod search;
pub(crate) use checkpoints::workspace as checkpoint_workspace;
pub(crate) use live::holders as live_holders;
pub(in crate::native_history) use removal::delete;
pub(crate) use removal::{inspect_purge_directory, inspect_purge_target, purge_directory_folders};

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;
use synchord_protocol::{
    AgentKind, AgentPath, DeleteNativeSessionResponse, ImportNativeSessionResponse,
    ListNativeSessionsResponse, NativeHistoryOffer, NativeHistorySourceOffer,
    NativeSessionHiddenReason, NativeSessionIdentity, NativeSessionSummary,
    ReadNativeSessionResponse, SessionConfigChangeBehavior, SessionConfigChoice,
    SessionConfigOption, SessionConfigValue, SessionEvent, SessionEventKind, SessionId,
    SessionTransport, ToolCallId, ToolCallStatus, ToolDetail, ToolKind, ToolText, TurnId,
    TurnStatus,
};

const PAGE: usize = 50;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Entrypoints `/resume` does not list: programmatic and daemon sessions.
const HEADLESS: &[&str] = &["sdk-cli", "sdk-ts", "sdk-py", "daemon", "daemon-worker"];
/// How a transcript says Claude's desktop app started it.
const DESKTOP_ENTRYPOINT: &str = "claude-desktop";
/// The host's name for the folder where the desktop app lists its conversations.
pub(super) const DESKTOP_LIST_LOCATION: &str = "desktop-list";
/// Said where Claude Code's register of live sessions cannot be read
/// (`live`): whether another app has the conversation open is unknown then.
const UNSEEN_ELSEWHERE: &str = "Claude Code does not record whether another app has this conversation open; finish it there before continuing here.";
pub(super) const DELETION_UNAVAILABLE: &str = "Claude Code desktop history is read-only at its original store: agentd cannot verify exclusive ownership by the Windows desktop writer; deleting its transcript while it runs is unverified";
pub(super) const OTHER_PROGRAM_DESKTOP_DELETION_UNAVAILABLE: &str = "Programmatic Claude Code conversations in the desktop store cannot be deleted from this service: it cannot verify they do not belong to Synchord on the other side. Delete them from that side's service instead.";
const MAX_COPY_BYTES: u64 = 512 * 1024 * 1024;
const DESKTOP_PREFIX: &str = "desktop:";

pub(crate) fn projects_dir() -> Option<PathBuf> {
    Some(config_dir()?.join("projects"))
}

/// Claude Code's configuration directory: `CLAUDE_CONFIG_DIR`, else
/// `~/.claude`. A Windows service has no `HOME`; Claude Code's own
/// `auth status` there names `%USERPROFILE%\.claude` as its
/// `configDirectory`, so `USERPROFILE` stands in
/// for `HOME` exactly as it does for Muse Code's data home
/// (`muse_catalog::data_home_from`). Without this every reader of the
/// store -- History above all -- found no configuration directory on
/// Windows and listed nothing.
pub(crate) fn config_dir() -> Option<PathBuf> {
    config_dir_from(|key| std::env::var_os(key))
}

fn config_dir_from(get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    get("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| get("HOME").map(|home| PathBuf::from(home).join(".claude")))
        .or_else(|| {
            get("USERPROFILE")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|profile| profile.join(".claude"))
        })
}

fn identity(session_id: &str) -> NativeSessionIdentity {
    NativeSessionIdentity {
        agent: AgentKind::Claude,
        transport: SessionTransport::Native,
        native_session_id: session_id.to_owned(),
    }
}

pub(super) fn desktop_location(state: &crate::ServerState) -> Option<PathBuf> {
    state
        .native_history_locations
        .lock()
        .expect("history locations poisoned")
        .iter()
        .find(|p| p.agent == AgentKind::Claude && p.source_id == "desktop")
        .map(|p| PathBuf::from(p.directory.as_str()))
}

pub(super) fn is_desktop(identity: &NativeSessionIdentity) -> bool {
    identity.agent == AgentKind::Claude
        && identity.transport == SessionTransport::Native
        && identity.native_session_id.starts_with(DESKTOP_PREFIX)
}

fn raw_id(identity: &NativeSessionIdentity) -> Result<String, String> {
    let raw = identity
        .native_session_id
        .strip_prefix(DESKTOP_PREFIX)
        .ok_or("Not Claude Code desktop history")?;
    if !is_desktop(identity) {
        return Err("Not Claude Code desktop history".into());
    }
    uuid::Uuid::parse_str(raw)
        .map(|u| u.hyphenated().to_string())
        .map_err(|_| "Invalid Claude Code desktop history identity".into())
}

pub(super) fn offers(default: &NativeHistoryOffer) -> Vec<NativeHistorySourceOffer> {
    vec![
        NativeHistorySourceOffer {
            id: "cli".into(),
            name: "Claude Code CLI".into(),
            resume: default.resume,
            copy_to_continue: false,
            import_read_only: false,
            deletion: default.deletion.clone(),
            deletion_unavailable_reason: default.deletion_unavailable_reason.clone(),
            hidden_deletion: None,
        },
        NativeHistorySourceOffer {
            id: "desktop".into(),
            name: "Claude Code desktop".into(),
            resume: false,
            copy_to_continue: true,
            import_read_only: false,
            deletion: None,
            deletion_unavailable_reason: Some(DELETION_UNAVAILABLE.into()),
            hidden_deletion: default.deletion.clone(),
        },
    ]
}

/// What the list shows for one transcript.
#[derive(Debug, Default, PartialEq)]
struct Scan {
    custom_title: Option<String>,
    ai_title: Option<String>,
    first_prompt: Option<String>,
    cwd: Option<String>,
    model: Option<String>,
    entrypoint: Option<String>,
}

/// A prompt the user typed, as opposed to a command wrapper, a tool result, a
/// meta line or a compaction summary.
/// What a message carried besides words, which its preview does not copy.
fn uncopied(block: &Value) -> Option<&'static str> {
    match block.get("type").and_then(Value::as_str) {
        Some("image") => Some("Images in the Claude Code transcript are not copied."),
        // A PDF sent as a `document` block.
        Some("document") => Some("Files in the Claude Code transcript are not copied."),
        _ => None,
    }
}

fn typed_prompt(entry: &Value) -> Option<&str> {
    if entry.get("type").and_then(Value::as_str) != Some("user")
        || entry.get("isMeta").and_then(Value::as_bool) == Some(true)
        || entry.get("isCompactSummary").and_then(Value::as_bool) == Some(true)
        || entry.get("isSidechain").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    let content = entry.pointer("/message/content")?;
    let text = match content {
        Value::String(text) => text.as_str(),
        Value::Array(blocks) => blocks.iter().find_map(|block| {
            (block.get("type").and_then(Value::as_str) == Some("text"))
                .then(|| block.get("text").and_then(Value::as_str))
                .flatten()
        })?,
        _ => return None,
    };
    let text = text.trim();
    (!text.is_empty() && !text.starts_with('<')).then_some(text)
}

fn scan_lines(lines: impl Iterator<Item = String>) -> Scan {
    let mut scan = Scan::default();
    for line in lines {
        let Ok(entry) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let text = |key: &str| {
            entry
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        };
        match entry.get("type").and_then(Value::as_str) {
            // A rename appends another record: the latest one is the name.
            Some("custom-title") => {
                if let Some(title) = text("customTitle") {
                    scan.custom_title = Some(title);
                }
            }
            Some("ai-title") => {
                if let Some(title) = text("aiTitle") {
                    scan.ai_title = Some(title);
                }
            }
            _ => {}
        }
        if scan.first_prompt.is_none() {
            scan.first_prompt = typed_prompt(&entry).map(|text| text.chars().take(256).collect());
        }
        if scan.entrypoint.is_none() {
            scan.entrypoint = text("entrypoint");
        }
        if let Some(cwd) = text("cwd") {
            scan.cwd = Some(cwd);
        }
        if let Some(model) = entry
            .pointer("/message/model")
            .and_then(Value::as_str)
            .filter(|model| !model.is_empty() && *model != "<synthetic>")
        {
            scan.model = Some(model.to_owned());
        }
    }
    scan
}

/// Seek the newest bounded raw window. Discard a partial first line rather
/// than guessing JSON or a parent-chain entry. Native files are never changed.
fn preview_lines(file: &Path, budget: u64) -> Result<(Vec<String>, bool), String> {
    let mut file = std::fs::File::open(file).map_err(|e| e.to_string())?;
    let length = file.metadata().map_err(|e| e.to_string())?.len();
    let start = length.saturating_sub(budget);
    file.seek(SeekFrom::Start(start))
        .map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(file.take(budget));
    if start > 0 {
        let mut partial = Vec::new();
        reader
            .read_until(b'\n', &mut partial)
            .map_err(|e| e.to_string())?;
    }
    let lines = reader
        .lines()
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok((lines, start > 0))
}
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct BranchNode {
    #[serde(rename = "type")]
    kind: Option<String>,
    uuid: Option<String>,
    parent_uuid: Option<String>,
    logical_parent_uuid: Option<String>,
    leaf_uuid: Option<String>,
    #[serde(default)]
    is_sidechain: bool,
}

/// Fork placement needs identities, parent links and the selected leaf, not
/// output bodies. Stream ignored fields so a long transcript remains usable.
fn branch_headers(file: &Path) -> Result<Vec<Value>, String> {
    let reader = BufReader::new(std::fs::File::open(file).map_err(|e| e.to_string())?);
    let stream = serde_json::Deserializer::from_reader(reader).into_iter::<BranchNode>();
    let mut entries = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25);
    for node in stream {
        let node = match node {
            Ok(node) => node,
            Err(e) if e.is_eof() => break,
            Err(e) => return Err(e.to_string()),
        };
        if !node.is_sidechain && (node.uuid.is_some() || node.leaf_uuid.is_some()) {
            entries.push(serde_json::to_value(node).map_err(|e| e.to_string())?);
        }
        if entries.len() > 500_000 || std::time::Instant::now() > deadline {
            return Err("Claude Code branch index exceeded its read budget".into());
        }
    }
    Ok(entries)
}
/// A rewind can select an old leaf outside the file's newest byte window.
/// Index only identities/offsets, then read the latest part of that branch.
/// Ignored message bodies are streamed, not retained in the index.
fn selected_branch(file: &Path, leaf: &str, budget: u64) -> Result<(Vec<Value>, bool), String> {
    let reader = BufReader::new(std::fs::File::open(file).map_err(|e| e.to_string())?);
    let mut stream = serde_json::Deserializer::from_reader(reader).into_iter::<BranchNode>();
    let mut index = HashMap::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25);
    loop {
        let offset = stream.byte_offset() as u64;
        let Some(node) = stream.next() else {
            break;
        };
        let node = match node {
            Ok(node) => node,
            Err(e) if e.is_eof() => break,
            Err(e) => return Err(e.to_string()),
        };
        if !node.is_sidechain
            && let Some(id) = node.uuid
        {
            index.insert(
                id,
                (
                    offset,
                    stream.byte_offset() as u64 - offset,
                    node.parent_uuid.or(node.logical_parent_uuid),
                ),
            );
        }
        if index.len() > 500_000 || std::time::Instant::now() > deadline {
            return Err("Claude Code selected-branch index exceeded its read budget".into());
        }
    }
    let mut file = std::fs::File::open(file).map_err(|e| e.to_string())?;
    let mut current = Some(leaf.to_owned());
    let mut seen = std::collections::HashSet::new();
    let mut bytes = 0;
    let mut entries = Vec::new();
    let mut cut = false;
    while let Some(id) = current {
        if !seen.insert(id.clone()) {
            return Err("Claude Code selected branch contains a cycle".into());
        }
        let Some((offset, length, parent)) = index.get(&id) else {
            if entries.is_empty() {
                return Err("Claude Code's recorded leaf is unavailable".into());
            }
            break;
        };
        if !entries.is_empty() && (bytes >= budget || entries.len() >= 20_000) {
            cut = true;
            break;
        }
        if *length > MAX_FILE_BYTES {
            return Err("A Claude Code branch record exceeds the raw read budget".into());
        }
        file.seek(SeekFrom::Start(*offset))
            .map_err(|e| e.to_string())?;
        let entry =
            serde_json::from_reader(file.by_ref().take(*length)).map_err(|e| e.to_string())?;
        entries.push(entry);
        bytes += length;
        current = parent.clone();
    }
    entries.reverse();
    Ok((entries, cut))
}
fn preview_entries(file: &Path, budget: u64) -> Result<(Vec<Value>, bool), String> {
    let (lines, cut) = preview_lines(file, budget)?;
    let entries = lines
        .into_iter()
        .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
        .collect::<Vec<_>>();
    let leaf = entries
        .iter()
        .rev()
        .find(|e| e["type"] == "last-prompt")
        .and_then(|e| e["leafUuid"].as_str());
    if let Some(leaf) = leaf
        && !entries.iter().any(|e| e["uuid"] == leaf)
    {
        return selected_branch(file, leaf, budget);
    }
    Ok((entries, cut))
}
fn catalog_lines(file: &Path) -> Result<Vec<String>, String> {
    let mut lines = BufReader::new(
        std::fs::File::open(file)
            .map_err(|e| e.to_string())?
            .take(256 * 1024),
    )
    .lines()
    .map_while(Result::ok)
    .collect::<Vec<_>>();
    lines.extend(preview_lines(file, 4 * 1024 * 1024)?.0);
    Ok(lines)
}

/// The transcript files, newest first. Session IDs are UUIDs: anything else in
/// the directory is not a session this reader knows.
fn transcripts(projects: &Path) -> Vec<(String, PathBuf, u64)> {
    let mut found = Vec::new();
    for project in std::fs::read_dir(projects).into_iter().flatten().flatten() {
        for file in std::fs::read_dir(project.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = file.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if uuid::Uuid::parse_str(stem).is_err() || !path.is_file() {
                continue;
            }
            let modified = file
                .metadata()
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |duration| duration.as_secs());
            found.push((stem.to_owned(), path, modified));
        }
    }
    found.sort_by(|left, right| right.2.cmp(&left.2).then_with(|| left.0.cmp(&right.0)));
    found
}

fn summary(session_id: &str, scan: &Scan, modified: u64) -> Result<NativeSessionSummary, String> {
    summary_in(session_id, scan, modified, false)
}

fn summary_in(
    session_id: &str,
    scan: &Scan,
    modified: u64,
    desktop: bool,
) -> Result<NativeSessionSummary, String> {
    let identity = if desktop {
        NativeSessionIdentity {
            agent: AgentKind::Claude,
            transport: SessionTransport::Native,
            native_session_id: format!("{DESKTOP_PREFIX}{session_id}"),
        }
    } else {
        identity(session_id)
    };
    super::validate_identity(&identity)?;
    let title = scan
        .custom_title
        .clone()
        .or_else(|| scan.ai_title.clone())
        .or_else(|| scan.first_prompt.clone())
        .unwrap_or_else(|| session_id.to_owned());
    // A transcript recorded on another host -- Claude Code's desktop
    // SSH sessions write the remote `/home/...` cwd into the same
    // Windows store -- names a folder this host cannot spell as an
    // AgentPath (on Windows a rooted path without a volume is not
    // absolute). That row still lists and previews: its cwd is kept as
    // display evidence in `source_workspace_path`, never executed, and
    // one such transcript must not fail the whole list (it did, and History showed nothing at all).
    let workspace_path = scan.cwd.clone().and_then(|cwd| AgentPath::new(cwd).ok());
    let source_workspace_path = if workspace_path.is_none() {
        scan.cwd.clone()
    } else {
        None
    };
    Ok(NativeSessionSummary {
        identity,
        title: title.chars().take(256).collect(),
        workspace_path,
        updated_at: Some(format!("Unix {modified}")),
        model: scan.model.clone(),
        // Set where Claude Code's register says another process has it open
        // now (`with_holders`, `read`).
        busy: false,
        imported_session_id: None,
        snippet: None,
        source_name: if desktop {
            Some("Claude Code desktop".into())
        } else {
            None
        },
        source_id: if desktop {
            Some("desktop".into())
        } else {
            None
        },
        source_workspace_path,
        archived: false,
        copy_to_continue_unavailable_reason: None,
        hidden_reason: None,
    })
}

/// Which conversations the plain list leaves out, and whether this listing
/// asks for them too. Claude Code's own `/resume` lists neither kind.
#[derive(Clone, Debug, Default)]
pub(crate) struct Listing {
    /// Saved in Synchord: started here, though Claude Code calls them programmatic.
    claimed: HashSet<String>,
    /// What Claude's desktop app lists now. Unknown hides nothing.
    in_desktop: Option<HashSet<String>>,
    include_hidden: bool,
}

impl Listing {
    pub(crate) async fn of(
        state: &crate::ServerState,
        include_hidden: bool,
        desktop: bool,
    ) -> Self {
        let (root, claude_sessions, mut claimed) = {
            let store = state.durable_store.lock().await;
            (
                store.root().to_path_buf(),
                store.sessions_for(AgentKind::Claude),
                store.native_ids(AgentKind::Claude),
            )
        };
        let list = {
            let locations = state
                .native_history_locations
                .lock()
                .expect("history locations poisoned");
            if desktop
                && let Some(location) = locations
                    .iter()
                    .find(|p| p.agent == AgentKind::Claude && p.source_id == "desktop")
            {
                for id in &location.claimed_native_session_ids {
                    if let Ok(parsed) = uuid::Uuid::parse_str(id) {
                        claimed.insert(parsed.hyphenated().to_string());
                    }
                    claimed.insert(id.clone());
                }
            }
            locations
                .iter()
                .find(|p| p.agent == AgentKind::Claude && p.source_id == DESKTOP_LIST_LOCATION)
                .map(|p| PathBuf::from(p.directory.as_str()))
        };
        let (pending_sources, in_desktop) = tokio::task::spawn_blocking(move || {
            let pending_sources = pending_fork_sources(&root, &claude_sessions);
            let in_desktop = list.as_deref().and_then(desktop_list::read);
            (pending_sources, in_desktop)
        })
        .await
        .unwrap_or_default();
        claimed.extend(pending_sources);
        Self {
            claimed,
            in_desktop,
            include_hidden,
        }
    }

    fn hidden(&self, session_id: &str, scan: &Scan) -> Option<NativeSessionHiddenReason> {
        if self.claimed.contains(session_id) {
            return None;
        }
        let entrypoint = scan.entrypoint.as_deref()?;
        if HEADLESS.contains(&entrypoint) {
            return Some(NativeSessionHiddenReason::OtherProgram);
        }
        let gone = entrypoint == DESKTOP_ENTRYPOINT
            && self
                .in_desktop
                .as_ref()
                .is_some_and(|listed| !listed.contains(session_id));
        gone.then_some(NativeSessionHiddenReason::GoneFromDesktop)
    }

    /// Whether the conversation is listed, and if so why it is hidden, if it is.
    fn place(&self, session_id: &str, scan: &Scan) -> Option<Option<NativeSessionHiddenReason>> {
        let named =
            scan.custom_title.is_some() || scan.ai_title.is_some() || scan.first_prompt.is_some();
        let hidden = self.hidden(session_id, scan);
        (named && (hidden.is_none() || self.include_hidden)).then_some(hidden)
    }
}

/// Native IDs whose transcripts are still needed by an unwritten Claude Code
/// fork (one that has not yet written a transcript of its own).
fn pending_fork_sources(root: &Path, sessions: &[(SessionId, String, String)]) -> HashSet<String> {
    let mut sources = HashSet::new();
    for (session_id, _title, native_id) in sessions {
        if let Some(fork) = crate::pending_fork::read(root, session_id)
            && transcript_path(native_id).is_none()
        {
            sources.insert(fork.source_native_session_id);
        }
    }
    sources
}

/// Refuses deleting a Claude Code native transcript while any unwritten fork
/// still relies on it to launch (`--resume <source> --fork-session`).
pub(in crate::native_history) async fn pending_fork_refusal(
    state: &crate::ServerState,
    native_session_id: &str,
) -> Result<(), String> {
    pending_fork_refusal_for(state, HashSet::from([native_session_id.to_owned()])).await
}

pub(crate) async fn pending_fork_refusal_for(
    state: &crate::ServerState,
    targets: HashSet<String>,
) -> Result<(), String> {
    if targets.is_empty() {
        return Ok(());
    }
    let (root, sessions) = {
        let store = state.durable_store.lock().await;
        (
            store.root().to_path_buf(),
            store.sessions_for(AgentKind::Claude),
        )
    };
    tokio::task::spawn_blocking(move || pending_fork_refusal_in(&root, &sessions, &targets))
        .await
        .map_err(|error| error.to_string())?
}

fn pending_fork_refusal_in(
    root: &Path,
    sessions: &[(SessionId, String, String)],
    targets: &HashSet<String>,
) -> Result<(), String> {
    let mut blockers = Vec::new();
    for (session_id, title, native_id) in sessions {
        let fork = crate::pending_fork::read_checked(root, session_id).map_err(|error| {
            format!("Unwritten Claude Code fork records are unreadable: {error}. No history was deleted.")
        })?;
        if let Some(fork) = fork
            && targets.contains(&fork.source_native_session_id)
            && transcript_path(native_id).is_none()
        {
            let title = title.trim();
            if title.is_empty() {
                blockers.push(session_id.to_string());
            } else {
                blockers.push(format!("\"{title}\" ({session_id})"));
            }
        }
    }
    if !blockers.is_empty() {
        return Err(format!(
            "This Claude Code history is still needed by unwritten forks ({}). Send a message in each fork or delete it first. No history was deleted.",
            blockers.join(", ")
        ));
    }
    Ok(())
}

/// Deletes a conversation of the desktop store that its app no longer lists.
/// Programmatic rows and active conversations stay read-only.
pub(in crate::native_history) async fn delete_hidden_desktop(
    state: &crate::ServerState,
    identity: &NativeSessionIdentity,
) -> Result<DeleteNativeSessionResponse, String> {
    let raw = raw_id(identity)?;
    let root = desktop_location(state)
        .ok_or("The desktop host has not provided a Claude Code desktop history directory")?;
    let listing = Listing::of(state, true, true).await;
    tokio::task::spawn_blocking(move || removal::delete_hidden(&root, &raw, &listing))
        .await
        .map_err(|error| error.to_string())?
}

fn list_blocking(
    offset: usize,
    projects: &Path,
    desktop: bool,
    listing: &Listing,
) -> Result<ListNativeSessionsResponse, String> {
    let mut sessions = Vec::new();
    let mut skipped = 0;
    let mut more = false;
    for (session_id, path, modified) in transcripts(projects) {
        let Ok(lines) = catalog_lines(&path) else {
            continue;
        };
        let scan = scan_lines(lines.into_iter());
        let Some(hidden_reason) = listing.place(&session_id, &scan) else {
            continue;
        };
        if skipped < offset {
            skipped += 1;
            continue;
        }
        if sessions.len() == PAGE {
            more = true;
            break;
        }
        sessions.push(NativeSessionSummary {
            hidden_reason,
            ..summary_in(&session_id, &scan, modified, desktop)?
        });
    }
    Ok(ListNativeSessionsResponse {
        notes: Vec::new(),
        next_cursor: more.then(|| format!("offset:{}", offset + sessions.len())),
        sessions,
    })
}

/// The listed conversations another Claude Code has open now, marked busy.
fn with_holders_in(
    mut response: ListNativeSessionsResponse,
    config: &Path,
) -> ListNativeSessionsResponse {
    if let Some(found) = live::holders(config) {
        for session in &mut response.sessions {
            let raw = session
                .identity
                .native_session_id
                .strip_prefix(DESKTOP_PREFIX)
                .unwrap_or(&session.identity.native_session_id);
            session.busy = found.contains_key(raw);
        }
    }
    response
}

pub(super) async fn list(
    cursor: Option<String>,
    query: Option<String>,
    source_id: Option<String>,
    desktop: Option<PathBuf>,
    listing: Listing,
) -> Result<ListNativeSessionsResponse, String> {
    if source_id
        .as_deref()
        .is_some_and(|s| !["cli", "desktop"].contains(&s))
    {
        return Err("Unknown Claude Code history source".into());
    }
    let want_desktop = source_id.as_deref() == Some("desktop");
    if want_desktop && desktop.is_none() {
        return Err(
            "The desktop host has not provided a Claude Code desktop history directory".into(),
        );
    }
    // Label CLI rows when a desktop store splits the catalog, as Codex does.
    let label_cli = desktop.is_some() && !want_desktop && source_id.is_some();
    let query_text = query.as_deref().unwrap_or_default().to_owned();
    if !query_text.trim().is_empty() {
        let (projects, config) = if want_desktop {
            let root = desktop.clone().unwrap();
            (root.join("projects"), root)
        } else {
            let Some(projects) = projects_dir() else {
                return Ok(ListNativeSessionsResponse {
                    notes: vec![],
                    sessions: vec![],
                    next_cursor: None,
                });
            };
            let config = config_dir().ok_or("Claude Code has no configuration directory here")?;
            (projects, config)
        };
        let store = if source_id.is_none() {
            String::new()
        } else {
            projects.to_string_lossy().into_owned()
        };
        let cursor = search::Cursor::parse_for(
            cursor.as_deref(),
            &query_text,
            source_id.as_deref(),
            &store,
        )?;
        return tokio::task::spawn_blocking(move || {
            let mut result =
                search::run_listed(&projects, cursor, search::Budget::standard(), &listing)?;
            if want_desktop {
                for row in &mut result.sessions {
                    let raw = row.identity.native_session_id.clone();
                    row.identity.native_session_id = format!("{DESKTOP_PREFIX}{raw}");
                    row.source_name = Some("Claude Code desktop".into());
                    row.source_id = Some("desktop".into());
                }
            } else if label_cli {
                for row in &mut result.sessions {
                    row.source_id = Some("cli".into());
                    row.source_name = Some("Claude Code CLI".into());
                }
            }
            Ok(with_holders_in(result, &config))
        })
        .await
        .map_err(|error| error.to_string())?;
    }
    // Unqueried catalog: cursors bind the store they paged.
    let offset = match cursor.as_deref() {
        None => 0,
        Some(c) if want_desktop => c
            .strip_prefix("offset:desktop:")
            .and_then(|o| o.parse().ok())
            .ok_or("Invalid Claude Code history cursor")?,
        Some(c) if c.starts_with("offset:desktop:") => {
            return Err(
                "Claude Code history cursor does not match this source; refresh the catalog".into(),
            );
        }
        Some(c) => c
            .strip_prefix("offset:")
            .and_then(|o| o.parse().ok())
            .ok_or("Invalid Claude Code history cursor")?,
    };
    let (projects, config) = if want_desktop {
        let root = desktop.unwrap();
        (root.join("projects"), root)
    } else {
        let Some(projects) = projects_dir() else {
            return Ok(ListNativeSessionsResponse {
                notes: Vec::new(),
                sessions: Vec::new(),
                next_cursor: None,
            });
        };
        let config = config_dir().ok_or("Claude Code has no configuration directory here")?;
        (projects, config)
    };
    tokio::task::spawn_blocking(move || {
        let mut result = list_blocking(offset, &projects, want_desktop, &listing)?;
        if want_desktop {
            if let Some(c) = result.next_cursor.take() {
                let n = c.strip_prefix("offset:").unwrap_or(&c);
                result.next_cursor = Some(format!("offset:desktop:{n}"));
            }
        } else if label_cli {
            for row in &mut result.sessions {
                row.source_id = Some("cli".into());
                row.source_name = Some("Claude Code CLI".into());
            }
        }
        Ok(with_holders_in(result, &config))
    })
    .await
    .map_err(|error| error.to_string())?
}

pub(super) async fn read(
    identity: &NativeSessionIdentity,
    desktop: Option<PathBuf>,
) -> Result<ReadNativeSessionResponse, String> {
    let desktop_identity = is_desktop(identity);
    let session_id = if desktop_identity {
        raw_id(identity)?
    } else {
        // A UUID names the file; nothing else may reach the filesystem path.
        uuid::Uuid::parse_str(&identity.native_session_id)
            .map_err(|_| "Claude Code session IDs are UUIDs")?
            .hyphenated()
            .to_string()
    };
    tokio::task::spawn_blocking(move || {
        let (projects, config) = if desktop_identity {
            let root = desktop.ok_or(
                "The desktop host has not provided a Claude Code desktop history directory",
            )?;
            (root.join("projects"), root)
        } else {
            let projects =
                projects_dir().ok_or("Claude Code has no configuration directory here")?;
            let config = config_dir().ok_or("Claude Code has no configuration directory here")?;
            (projects, config)
        };
        let (path, modified) = transcripts(&projects)
            .into_iter()
            .find(|(id, ..)| *id == session_id)
            .map(|(_, path, modified)| (path, modified))
            .ok_or("This Claude Code session was not found")?;
        let (entries, raw_cut) = preview_entries(&path, MAX_FILE_BYTES)?;
        let scan = scan_lines(catalog_lines(&path)?.into_iter());
        let (events, mut notes, complete, display_cut) = project(&entries)?;
        let truncated = display_cut || (raw_cut && complete);
        if raw_cut && !notes.iter().any(|note| note == super::EARLIER_OMITTED) {
            notes.push(super::EARLIER_OMITTED.into());
        }
        // Whether another Claude Code has it open now, where its register says.
        // A foreign store's register names another system's processes, so it
        // says nothing here and the copy's snapshot check carries the guard.
        let holders = live::holders(&config);
        let held = holders.as_ref().and_then(|found| found.get(&session_id));
        match (&holders, held) {
            (None, _) => notes.push(UNSEEN_ELSEWHERE.into()),
            (Some(_), Some(holder)) => notes.push(holder.said()),
            (Some(_), None) => {}
        }
        let mut session = summary_in(&session_id, &scan, modified, desktop_identity)?;
        session.busy = held.is_some();
        Ok(ReadNativeSessionResponse {
            truncated,
            session,
            events,
            history_complete: complete && !raw_cut,
            notes,
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

fn plain_file(path: &Path) -> Result<std::fs::Metadata, String> {
    let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("Claude Code history transcript is not a plain file".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err("Claude Code history transcript is not a plain file".into());
        }
    }
    if metadata.len() > MAX_COPY_BYTES {
        return Err("Claude Code desktop transcript exceeds the copy limit".into());
    }
    Ok(metadata)
}

fn copy_file_raw(source: &Path, target: &Path) -> Result<(), String> {
    use std::io::Write;
    let before = plain_file(source)?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = target.with_file_name(format!(".native-history-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut input = std::fs::File::open(source).map_err(|e| e.to_string())?;
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = output.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        std::io::copy(&mut input, &mut output).map_err(|e| e.to_string())?;
        output.flush().map_err(|e| e.to_string())?;
        output.sync_all().map_err(|e| e.to_string())?;
        drop(output);
        drop(input);
        let after = plain_file(source)?;
        if before.len() != after.len() || before.modified().ok() != after.modified().ok() {
            return Err(
                "Claude Code desktop history changed during its snapshot; retry after the native turn finishes"
                    .into(),
            );
        }
        std::fs::hard_link(&tmp, target).map_err(|e| {
            format!("Cannot publish history without replacing an existing transcript: {e}")
        })?;
        Ok(())
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

fn copy_transcript(source: &Path, target: &Path, old_id: &str, new_id: &str) -> Result<(), String> {
    use std::io::Write;
    let before = plain_file(source)?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = target.with_file_name(format!(".native-history-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let input = std::fs::File::open(source).map_err(|e| e.to_string())?;
        let mut reader = BufReader::new(input);
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = output.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        let mut line = String::new();
        loop {
            line.clear();
            let read = reader.read_line(&mut line).map_err(|e| e.to_string())?;
            if read == 0 {
                break;
            }
            let trimmed = line.trim_end_matches(['\r', '\n']);
            let mut owned: Option<String> = None;
            if trimmed.contains(old_id)
                && let Ok(mut value) = serde_json::from_str::<Value>(trimmed)
                && value.get("sessionId").and_then(Value::as_str) == Some(old_id)
            {
                value["sessionId"] = Value::String(new_id.to_owned());
                owned = Some(value.to_string());
            }
            let out_line = owned.as_deref().unwrap_or(trimmed);
            output
                .write_all(out_line.as_bytes())
                .map_err(|e| e.to_string())?;
            output.write_all(b"\n").map_err(|e| e.to_string())?;
        }
        output.flush().map_err(|e| e.to_string())?;
        output.sync_all().map_err(|e| e.to_string())?;
        drop(output);
        let after = plain_file(source)?;
        if before.len() != after.len() || before.modified().ok() != after.modified().ok() {
            return Err(
                "Claude Code desktop history changed during its snapshot; retry after the native turn finishes"
                    .into(),
            );
        }
        std::fs::hard_link(&tmp, target).map_err(|e| {
            format!("Cannot publish history without replacing an existing transcript: {e}")
        })?;
        Ok(())
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

fn copy_children(
    source: &Path,
    target: &Path,
    depth: usize,
    entries: &mut usize,
) -> Result<(), String> {
    if depth > 32 || *entries > 20_000 {
        return Err("Claude Code subagent directory exceeds the copy limit".into());
    }
    let metadata = std::fs::symlink_metadata(source).map_err(|e| e.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("Claude Code subagent directory is not a plain directory".into());
    }
    std::fs::create_dir_all(target).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(source).map_err(|e| e.to_string())? {
        *entries += 1;
        if *entries > 20_000 {
            return Err("Claude Code subagent directory exceeds the copy limit".into());
        }
        let entry = entry.map_err(|e| e.to_string())?;
        let from = entry.path();
        let to = target.join(entry.file_name());
        let meta = std::fs::symlink_metadata(&from).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            return Err("Claude Code history copy refuses links".into());
        }
        if meta.is_dir() {
            copy_children(&from, &to, depth + 1, entries)?;
        } else if meta.is_file() {
            if meta.len() > MAX_COPY_BYTES {
                return Err("Claude Code desktop transcript exceeds the copy limit".into());
            }
            copy_file_raw(&from, &to)?;
        } else {
            return Err("Claude Code history copy refuses special files".into());
        }
    }
    Ok(())
}

/// The model and effort chosen for a copy, kept as its starting controls.
/// Claude Code keeps a resumed conversation's model itself, so without this
/// a copy's first turn runs on the copied conversation's model instead of
/// the one chosen for it. The first launch reads
/// these back (`initial_model` / `initial_effort` in `claude_session`)
/// before any turn; the catalog there still refuses an unknown model or an
/// effort the model does not offer.
fn copy_options(
    params: &synchord_protocol::ContinueNativeSessionParams,
) -> Vec<SessionConfigOption> {
    let chosen = |id: &str, name: &str, value: Option<&str>| {
        let value = value.map(str::trim).filter(|value| !value.is_empty())?;
        Some(SessionConfigOption {
            id: id.to_owned(),
            name: name.to_owned(),
            description: None,
            category: Some("model".to_owned()),
            current_value: SessionConfigValue::String(value.to_owned()),
            choices: vec![SessionConfigChoice {
                value: value.to_owned(),
                name: value.to_owned(),
                description: None,
            }],
            change_behavior: SessionConfigChangeBehavior::Live,
        })
    };
    [
        chosen("model", "Model", params.model.as_deref()),
        chosen(
            "reasoning_effort",
            "Reasoning effort",
            params.reasoning_effort.as_deref(),
        ),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub(super) async fn continue_history(
    state: &crate::ServerState,
    params: synchord_protocol::ContinueNativeSessionParams,
) -> Result<ImportNativeSessionResponse, String> {
    let raw = raw_id(&params.identity)?;
    let desktop_root = desktop_location(state)
        .ok_or("The desktop host has not provided a Claude Code desktop history directory")?;
    let _lifecycle = state.session_lifecycle.lock().await;
    let root = state.durable_store.lock().await.root().to_path_buf();
    let earlier = state
        .durable_store
        .lock()
        .await
        .find_native_copy(&params.identity);
    // The copy made before, unless the person asked for a new one: it says
    // whether the original has changed since.
    if let Some(session) = earlier.filter(|_| !params.copy_again) {
        let now = read(&params.identity, Some(desktop_root.clone()))
            .await
            .ok()
            .and_then(|read| read.session.updated_at);
        return Ok(super::copies::reopened(&root, session, now.as_deref()));
    }
    let read = read(&params.identity, Some(desktop_root.clone())).await?;
    let mark = read.session.updated_at.clone();
    if read.session.busy {
        return Err("Finish this conversation in its native client before copying it".into());
    }
    if !read.history_complete && !read.truncated {
        return Err("Claude Code copy history could not be verified completely".into());
    }
    let workspace = params
        .workspace_path
        .as_ref()
        .or(read.session.workspace_path.as_ref())
        .filter(|p| Path::new(p.as_str()).is_absolute() && Path::new(p.as_str()).is_dir())
        .cloned()
        .ok_or("The native conversation's original workspace is unavailable")?;
    let source_projects = desktop_root.join("projects");
    let local_projects = projects_dir().ok_or("Claude Code has no configuration directory here")?;
    let raw_for_copy = raw.clone();
    let (new_id, target_file, target_children) = tokio::task::spawn_blocking(
        move || -> Result<(String, PathBuf, Option<PathBuf>), String> {
            let (source_path, _) = transcripts(&source_projects)
                .into_iter()
                .find(|(id, ..)| *id == raw_for_copy)
                .map(|(_, path, modified)| (path, modified))
                .ok_or("This Claude Code session was not found")?;
            let project_name = source_path
                .parent()
                .and_then(|p| p.file_name())
                .ok_or("Missing Claude Code project")?
                .to_owned();
            let new_id = uuid::Uuid::new_v4().hyphenated().to_string();
            let target_dir = local_projects.join(&project_name);
            std::fs::create_dir_all(&target_dir).map_err(|e| e.to_string())?;
            let target_file = target_dir.join(format!("{new_id}.jsonl"));
            copy_transcript(&source_path, &target_file, &raw_for_copy, &new_id)?;
            let source_children = source_path
                .parent()
                .ok_or("Missing Claude Code project")?
                .join(&raw_for_copy);
            let target_children = if std::fs::symlink_metadata(&source_children).is_ok() {
                let dest = target_dir.join(&new_id);
                let mut entries = 0;
                if let Err(error) = copy_children(&source_children, &dest, 0, &mut entries) {
                    let _ = std::fs::remove_file(&target_file);
                    let _ = std::fs::remove_dir_all(&dest);
                    return Err(error);
                }
                Some(dest)
            } else {
                None
            };
            Ok((new_id, target_file, target_children))
        },
    )
    .await
    .map_err(|e| e.to_string())??;
    let mut summary = read.session.clone();
    summary.workspace_path = Some(workspace);
    let result = state
        .durable_store
        .lock()
        .await
        .import_claude_desktop_copy(
            summary,
            super::preview_events(read.events, read.truncated),
            SessionId::new(),
            new_id,
            copy_options(&params),
        )
        .map_err(|e| e.to_string());
    if let Ok(copied) = &result {
        super::copies::keep_cutoff(&root, &copied.session.session_id, mark.as_deref());
    }
    if result.is_err() {
        let file = target_file.clone();
        let children = target_children.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = std::fs::remove_file(&file);
            if let Some(dir) = children {
                let _ = std::fs::remove_dir_all(dir);
            }
        })
        .await;
    }
    result
}

/// The transcript file of a Claude Code conversation, in whichever project
/// directory the CLI filed it.
pub(crate) fn transcript_path(session_id: &str) -> Option<PathBuf> {
    uuid::Uuid::parse_str(session_id).ok()?;
    let name = format!("{session_id}.jsonl");
    std::fs::read_dir(projects_dir()?)
        .ok()?
        .flatten()
        .map(|entry| entry.path().join(&name))
        .find(|path| path.is_file())
}

/// Only native title records, never a first-prompt fallback.
pub(crate) fn conversation_title(
    session_id: &str,
) -> Option<(String, synchord_protocol::SessionTitleSource)> {
    let path = transcript_path(session_id)?;
    let (lines, _) = preview_lines(&path, 1024 * 1024).ok()?;
    let scan = scan_lines(lines.into_iter());
    scan.custom_title
        .map(|title| (title, synchord_protocol::SessionTitleSource::User))
        .or_else(|| {
            scan.ai_title
                .map(|title| (title, synchord_protocol::SessionTitleSource::Agent))
        })
}

/// Where a fork of `session_id` through the last of `kept` stops: the chain
/// entry to resume at, or `None` to keep the whole conversation.
pub(crate) fn fork_point(
    session_id: &str,
    kept: &[TurnId],
    later: &[TurnId],
) -> Result<Option<String>, String> {
    let path = transcript_path(session_id).ok_or(
        "Claude Code has not written this conversation yet; send a message before forking it.",
    )?;
    let entries = branch_headers(&path)?;
    resume_point(&entries, kept, later)
}

/// Every prompt Synchord sent carries its turn id as the entry's `uuid`, and an
/// imported turn's id is that uuid, so the next of `later` found on the chain
/// is where the kept history ends; the entry before it is the resume point.
/// Turns Synchord answered itself left no entry. Nothing after means whole.
fn resume_point(
    entries: &[Value],
    kept: &[TurnId],
    later: &[TurnId],
) -> Result<Option<String>, String> {
    let chain = chain(entries);
    let uuid = |entry: &Value| entry.get("uuid").and_then(Value::as_str).map(str::to_owned);
    let start = kept
        .iter()
        .rev()
        .find_map(|turn| {
            chain
                .iter()
                .position(|entry| uuid(entry).as_deref() == Some(turn.as_str()))
        })
        .ok_or("Claude Code's transcript holds no turn at or before this point.")?;
    let next = chain[start + 1..].iter().position(|entry| {
        uuid(entry).is_some_and(|id| later.iter().any(|turn| turn.as_str() == id))
    });
    Ok(match next {
        None => None,
        Some(offset) => Some(
            uuid(chain[start + offset])
                .ok_or("Claude Code's transcript has an entry without an id at this point.")?,
        ),
    })
}

/// The conversation: the `parentUuid` chain ending at the recorded leaf, or at
/// the last conversation entry when none is recorded. Every main-thread entry
/// with an ID links the chain -- attachments sit between a prompt and its
/// answer -- and a compaction boundary continues through its
/// `logicalParentUuid` to the history before it. A 2.1.280 transcript of 4,700
/// messages walked three entries when only messages were indexed.
fn chain(entries: &[Value]) -> Vec<&Value> {
    let main_thread =
        |entry: &&Value| entry.get("isSidechain").and_then(Value::as_bool) != Some(true);
    let conversation = |entry: &&Value| {
        matches!(
            entry.get("type").and_then(Value::as_str),
            Some("user" | "assistant" | "system")
        ) && main_thread(entry)
    };
    let by_id: HashMap<&str, &Value> = entries
        .iter()
        .filter(main_thread)
        .filter_map(|entry| Some((entry.get("uuid")?.as_str()?, entry)))
        .collect();
    let recorded = entries
        .iter()
        .rev()
        .filter(|entry| entry.get("type").and_then(Value::as_str) == Some("last-prompt"))
        .find_map(|entry| by_id.get(entry.get("leafUuid")?.as_str()?).copied());
    let Some(mut current) = recorded.or_else(|| entries.iter().rev().find(conversation)) else {
        return Vec::new();
    };
    let mut chain = vec![current];
    while let Some(parent) = current
        .get("parentUuid")
        .and_then(Value::as_str)
        .or_else(|| current.get("logicalParentUuid").and_then(Value::as_str))
        .and_then(|id| by_id.get(id))
    {
        if chain.len() > entries.len() {
            break;
        }
        chain.push(parent);
        current = parent;
    }
    chain.reverse();
    chain
}

fn bounded(value: &str) -> ToolText {
    super::tail::tool_text(value)
}

fn tool_output(block: &Value) -> String {
    match block.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

type Projection = (Vec<SessionEvent>, Vec<String>, bool, bool);

fn project(entries: &[Value]) -> Result<Projection, String> {
    let session_id =
        SessionId::parse("native-history-preview").map_err(|error| error.to_string())?;
    let mut events: Vec<SessionEvent> = Vec::new();
    let mut notes = Vec::new();
    let mut complete = true;
    let mut clipped = false;
    let mut entries = entries.to_vec();
    for entry in &mut entries {
        clipped |= super::tail::clip(entry);
    }
    let mut turn: Option<TurnId> = None;
    let mut tools: HashMap<String, (String, Option<ToolText>)> = HashMap::new();
    let push = |events: &mut Vec<SessionEvent>, turn: &Option<TurnId>, event| {
        events.push(SessionEvent {
            session_id: session_id.clone(),
            seq: events.len() as u64 + 1,
            turn_id: turn.clone(),
            event,
        });
    };
    let chain = chain(&entries);
    // The walk continues through a boundary's logical parent, so a boundary at
    // the very start means the history before it is not in the file.
    if chain.first().is_some_and(|first| {
        first.get("subtype").and_then(Value::as_str) == Some("compact_boundary")
            || first.get("logicalParentUuid").is_some()
    }) {
        notes.push(
            "Claude Code compacted earlier messages; this preview starts after the compaction."
                .into(),
        );
        complete = false;
    }
    for entry in chain {
        if let Some(prompt) = typed_prompt(entry) {
            if turn.is_some() {
                push(
                    &mut events,
                    &turn,
                    SessionEventKind::TurnCompleted {
                        status: TurnStatus::Completed,
                        stop_reason: "Native history".into(),
                    },
                );
            }
            let id = entry
                .get("uuid")
                .and_then(Value::as_str)
                .unwrap_or("native-turn");
            turn = Some(TurnId::parse(id).map_err(|error| error.to_string())?);

            push(
                &mut events,
                &turn,
                SessionEventKind::TurnStarted {
                    skill: None,
                    prompt: prompt.to_owned(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    origin: None,
                },
            );
            if let Some(blocks) = entry.pointer("/message/content").and_then(Value::as_array) {
                notes.extend(blocks.iter().filter_map(uncopied).map(str::to_owned));
            }
            continue;
        }
        let Some(blocks) = entry.pointer("/message/content").and_then(Value::as_array) else {
            continue;
        };
        if entry.get("isMeta").and_then(Value::as_bool) == Some(true)
            || entry.get("isCompactSummary").and_then(Value::as_bool) == Some(true)
        {
            continue;
        }
        if turn.is_none() {
            // Output that precedes any typed prompt, as after a compaction.
            turn = Some(TurnId::parse("native-turn-start").map_err(|error| error.to_string())?);
            push(
                &mut events,
                &turn,
                SessionEventKind::TurnStarted {
                    skill: None,
                    prompt: String::new(),
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    origin: None,
                },
            );
        }
        for block in blocks {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    let text = block
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if entry.get("type").and_then(Value::as_str) == Some("assistant")
                        && !text.trim().is_empty()
                    {
                        push(
                            &mut events,
                            &turn,
                            SessionEventKind::AgentMessageChunk {
                                text: format!("{text}\n\n"),
                            },
                        );
                    }
                }
                Some("thinking") => {
                    let text = block
                        .get("thinking")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if !text.trim().is_empty() {
                        push(
                            &mut events,
                            &turn,
                            SessionEventKind::AgentThoughtChunk {
                                text: text.to_owned(),
                            },
                        );
                    }
                }
                Some("tool_use") => {
                    let (Some(id), Some(name)) = (
                        block.get("id").and_then(Value::as_str),
                        block.get("name").and_then(Value::as_str),
                    ) else {
                        continue;
                    };
                    let input = block.get("input").map(|input| bounded(&input.to_string()));
                    tools.insert(id.to_owned(), (name.to_owned(), input));
                }
                Some("tool_result") => {
                    let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else {
                        continue;
                    };
                    let (title, input) = tools
                        .remove(id)
                        .unwrap_or_else(|| ("Tool".to_owned(), None));
                    let output = tool_output(block);

                    push(
                        &mut events,
                        &turn,
                        SessionEventKind::ToolCall {
                            tool_call_id: ToolCallId::parse(id)
                                .map_err(|error| error.to_string())?,
                            title,
                            status: if block.get("is_error").and_then(Value::as_bool) == Some(true)
                            {
                                ToolCallStatus::Failed
                            } else {
                                ToolCallStatus::Completed
                            },
                            kind: Some(ToolKind::Other),
                            detail: Some(ToolDetail::Text {
                                input,
                                output: (!output.is_empty()).then(|| bounded(&output)),
                                images: None,
                            }),
                        },
                    );
                }
                Some("image" | "document") => {
                    notes.extend(uncopied(block).map(str::to_owned));
                }
                _ => {}
            }
        }
    }
    if !tools.is_empty() {
        notes.push("Some tool calls have no recorded result in the transcript.".into());
    }
    if turn.is_some() {
        push(
            &mut events,
            &turn,
            SessionEventKind::TurnCompleted {
                status: TurnStatus::Completed,
                stop_reason: "Native history".into(),
            },
        );
    }
    notes.sort();
    notes.dedup();
    let (events, event_cut) = super::tail::events(events)?;
    let cut = clipped || event_cut;
    if cut {
        notes.push(super::EARLIER_OMITTED.into());
    }
    Ok((events, notes, complete && !cut, complete && cut))
}

#[cfg(test)]
mod tests {

    #[test]
    fn fork_coordinates_stream_past_large_output_without_retaining_it() {
        use std::io::Write;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("large.jsonl");
        let mut file = std::fs::File::create(&path).unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"user","uuid":"u","parentUuid":null})
        )
        .unwrap();
        file.write_all(
            br#"{"type":"assistant","uuid":"a","parentUuid":"u","message":{"content":""#,
        )
        .unwrap();
        let chunk = vec![b'x'; 1024 * 1024];
        for _ in 0..65 {
            file.write_all(&chunk).unwrap();
        }
        file.write_all(b"\"}}\n").unwrap();
        for value in [
            json!({"type":"user","uuid":"v","parentUuid":"a"}),
            json!({"type":"assistant","uuid":"b","parentUuid":"v"}),
            json!({"type":"last-prompt","leafUuid":"b"}),
        ] {
            writeln!(file, "{value}").unwrap();
        }
        drop(file);
        let size = std::fs::metadata(&path).unwrap().len();
        assert!(size > MAX_FILE_BYTES);
        let headers = branch_headers(&path).unwrap();
        assert!(serde_json::to_vec(&headers).unwrap().len() < 4096);
        assert_eq!(
            resume_point(
                &headers,
                &[TurnId::parse("u").unwrap()],
                &[TurnId::parse("v").unwrap()]
            )
            .unwrap(),
            Some("a".into())
        );
        assert_eq!(
            resume_point(&headers, &[TurnId::parse("v").unwrap()], &[]).unwrap(),
            None
        );
        assert_eq!(std::fs::metadata(path).unwrap().len(), size);
    }

    #[test]
    fn a_rewound_leaf_outside_the_newest_file_window_selects_its_own_branch() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("branch.jsonl");
        let entries = [
            json!({"type":"user","uuid":"selected-user","parentUuid":null,"message":{"content":"selected question"}}),
            json!({"type":"assistant","uuid":"selected-leaf","parentUuid":"selected-user","message":{"content":[{"type":"text","text":"SELECTED ANSWER"}]}}),
            json!({"type":"assistant","uuid":"abandoned-leaf","parentUuid":"selected-user","message":{"content":[{"type":"text","text":"x".repeat(5000)}]}}),
            json!({"type":"last-prompt","leafUuid":"selected-leaf"}),
        ];
        let bytes = entries.iter().map(|e| format!("{e}\n")).collect::<String>();
        std::fs::write(&path, &bytes).unwrap();
        let (entries, cut) = preview_entries(&path, 1024).unwrap();
        assert!(!cut);
        let (events, _, complete, _) = project(&entries).unwrap();
        assert!(complete);
        assert!(events.iter().any(|e| matches!(&e.event, SessionEventKind::AgentMessageChunk { text } if text.contains("SELECTED ANSWER"))));
        assert!(!events.iter().any(|e| matches!(&e.event, SessionEventKind::AgentMessageChunk { text } if text.contains("xxxx"))));
        assert_eq!(std::fs::read_to_string(path).unwrap(), bytes);
    }
    #[test]
    fn pictures_and_files_sent_in_a_message_are_said_not_copied() {
        let entries = [
            json!({"type":"user","uuid":"u","parentUuid":null,"message":{"role":"user","content":[
                {"type":"document","source":{"type":"base64","media_type":"application/pdf","data":"JVBERi0="},"title":"paper.pdf"},
                {"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBO"}},
                {"type":"text","text":"read these"}
            ]}}),
            json!({"type":"assistant","uuid":"a","parentUuid":"u","message":{"content":[{"type":"text","text":"done"}]}}),
        ];
        let (_, notes, _, _) = project(&entries).unwrap();
        for note in [
            "Files in the Claude Code transcript are not copied.",
            "Images in the Claude Code transcript are not copied.",
        ] {
            assert!(notes.iter().any(|said| said == note), "{notes:?}");
        }
    }

    #[test]
    fn long_claude_previews_keep_latest_turns_and_the_unicode_output_tail() {
        let mut entries = Vec::new();
        let mut parent = None;
        for i in 0..1800 {
            let user = format!("user-{i}");
            let answer = format!("answer-{i}");
            entries.push(json!({"type":"user","uuid":user,"parentUuid":parent,"message":{"content":format!("question-{i}")}}));
            entries.push(json!({"type":"assistant","uuid":answer,"parentUuid":user,"message":{"content":[{"type":"text","text":if i == 1799 { format!("{}LATEST", "界".repeat(100_000)) } else { format!("reply-{i}") }}]}}));
            parent = Some(answer);
        }
        let (events, notes, complete, truncated) = project(&entries).unwrap();
        assert!(!complete && truncated);
        assert!(notes.iter().any(|n| n == super::super::EARLIER_OMITTED));
        assert!(events.iter().any(|e| matches!(&e.event, SessionEventKind::AgentMessageChunk { text } if text.trim_end().ends_with("LATEST"))));
        assert!(events.len() <= super::super::tail::MAX_ITEMS);
        assert!(serde_json::to_vec(&events).unwrap().len() < super::super::tail::MAX_BYTES);
    }

    #[test]
    fn programs_and_what_the_desktop_deleted_are_hidden_until_asked_for() {
        let said = |entrypoint: &str| Scan {
            first_prompt: Some("hello".into()),
            entrypoint: Some(entrypoint.into()),
            ..Scan::default()
        };
        let mut listing = Listing {
            claimed: HashSet::from(["mine".into()]),
            in_desktop: Some(HashSet::from(["kept".into()])),
            include_hidden: false,
        };
        assert_eq!(listing.place("typed", &said("cli")), Some(None));
        assert_eq!(listing.place("mine", &said("sdk-cli")), Some(None));
        assert_eq!(listing.place("script", &said("sdk-cli")), None);
        assert_eq!(listing.place("kept", &said(DESKTOP_ENTRYPOINT)), Some(None));
        assert_eq!(listing.place("gone", &said(DESKTOP_ENTRYPOINT)), None);
        listing.include_hidden = true;
        assert_eq!(
            listing.place("script", &said("sdk-cli")),
            Some(Some(NativeSessionHiddenReason::OtherProgram))
        );
        assert_eq!(
            listing.place("gone", &said(DESKTOP_ENTRYPOINT)),
            Some(Some(NativeSessionHiddenReason::GoneFromDesktop))
        );
        // A desktop list that could not be read hides nothing of the desktop's.
        listing.in_desktop = None;
        listing.include_hidden = false;
        assert_eq!(listing.place("gone", &said(DESKTOP_ENTRYPOINT)), Some(None));
        // A conversation with nothing said in it is never listed.
        let silent = Scan {
            entrypoint: Some("cli".into()),
            ..Scan::default()
        };
        assert_eq!(listing.place("typed", &silent), None);
    }

    #[test]
    fn a_fork_resumes_at_the_entry_before_the_next_turn_synchord_sent() {
        let id = |n: u8| format!("00000000-0000-4000-8000-0000000000{n:02}");
        let turn = |n: u8| TurnId::parse(id(n)).unwrap();
        let entry = |uuid: String, parent: Option<String>, kind: &str| json!({"type": kind, "uuid": uuid, "parentUuid": parent, "message": {"role": kind, "content": "text"}});
        // Turn 1 (prompt, tool call, result, answer), then turn 2, then turn 3.
        let entries = vec![
            entry(id(1), None, "user"),
            entry(id(11), Some(id(1)), "assistant"),
            entry(id(12), Some(id(11)), "user"),
            entry(id(13), Some(id(12)), "assistant"),
            entry(id(2), Some(id(13)), "user"),
            entry(id(21), Some(id(2)), "assistant"),
            entry(id(3), Some(id(21)), "user"),
            entry(id(31), Some(id(3)), "assistant"),
        ];
        assert_eq!(
            resume_point(&entries, &[turn(1)], &[turn(2), turn(3)]).unwrap(),
            Some(id(13))
        );
        // A turn Synchord answered itself left no entry: the one before it is kept,
        // and a later one it also answered itself is not a boundary.
        let usage = TurnId::new();
        assert_eq!(
            resume_point(
                &entries,
                &[turn(1), turn(2), usage.clone()],
                &[TurnId::new(), turn(3)]
            )
            .unwrap(),
            Some(id(21))
        );
        assert_eq!(
            resume_point(&entries, &[turn(1), turn(2), turn(3)], &[]).unwrap(),
            None
        );
        assert!(resume_point(&entries, &[TurnId::new()], &[]).is_err());
    }
    use super::*;
    use serde_json::json;

    fn entry(value: Value) -> String {
        value.to_string()
    }

    /// Shapes from Claude Code 2.1.280 transcripts, with synthetic content.
    fn transcript() -> Vec<String> {
        // The platform's own absolute spelling: `/work/app` is not absolute on
        // Windows, and `AgentPath` refuses it there (see `test_paths`).
        let cwd = crate::test_paths::absolute("work/app");
        vec![
            entry(
                json!({"type":"user","uuid":"u1","parentUuid":null,"entrypoint":"cli","cwd":cwd,"message":{"role":"user","content":"<command-name>/model</command-name>"},"isMeta":true}),
            ),
            entry(
                json!({"type":"user","uuid":"u2","parentUuid":"u1","entrypoint":"cli","cwd":cwd,"message":{"role":"user","content":"Fix the failing test"}}),
            ),
            entry(
                json!({"type":"assistant","uuid":"a1","parentUuid":"u2","cwd":cwd,"message":{"role":"assistant","model":"claude-opus-5-5","content":[{"type":"thinking","thinking":"Look at the test first."},{"type":"text","text":"Reading the test."},{"type":"tool_use","id":"toolu_1","name":"Read","input":{"file_path":"/work/app/t.rs"}}]}}),
            ),
            entry(
                json!({"type":"user","uuid":"u3","parentUuid":"a1","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"fn t() {}"}]}}),
            ),
            entry(
                json!({"type":"assistant","uuid":"a2","parentUuid":"u3","message":{"role":"assistant","model":"claude-opus-5-5","content":[{"type":"text","text":"Fixed."}]}}),
            ),
            entry(
                json!({"type":"assistant","uuid":"side","parentUuid":"u3","isSidechain":true,"message":{"role":"assistant","content":[{"type":"text","text":"subagent chatter"}]}}),
            ),
            entry(json!({"type":"ai-title","aiTitle":"Fix failing test","sessionId":"s"})),
            entry(
                json!({"type":"last-prompt","lastPrompt":"Fix the failing test","leafUuid":"a2","sessionId":"s"}),
            ),
        ]
    }

    #[test]
    fn a_session_is_titled_like_resume_and_headless_ones_are_left_out() {
        let scan = scan_lines(transcript().into_iter());
        assert_eq!(scan.first_prompt.as_deref(), Some("Fix the failing test"));
        assert_eq!(scan.ai_title.as_deref(), Some("Fix failing test"));
        assert_eq!(scan.cwd, Some(crate::test_paths::absolute("work/app")));
        assert_eq!(scan.model.as_deref(), Some("claude-opus-5-5"));
        assert!(Listing::default().place("id", &scan).is_some());
        let mut renamed = transcript();
        renamed.push(entry(
            json!({"type":"custom-title","customTitle":"My rename","sessionId":"s"}),
        ));
        let session = summary(
            "4b2c8f0e-1d2a-4c3b-9e8f-0a1b2c3d4e5f",
            &scan_lines(renamed.into_iter()),
            7,
        )
        .unwrap();
        assert_eq!(session.title, "My rename");
        assert_eq!(session.updated_at.as_deref(), Some("Unix 7"));
        let headless = scan_lines(
            vec![entry(json!({"type":"user","uuid":"x","entrypoint":"sdk-cli","message":{"content":"from a script"}}))]
                .into_iter(),
        );
        assert!(
            Listing::default().place("id", &headless).is_none(),
            "terminal /resume leaves SDK sessions out"
        );
    }

    #[test]
    fn a_foreign_cwd_still_lists_with_its_words_kept_apart() {
        // A transcript from another host (a desktop SSH session's remote
        // cwd in the Windows store) must not fail its summary: it lists
        // with no runnable workspace, its recorded words kept as display
        // evidence only. A relative cwd is unspellable on every host.
        let scan = Scan {
            cwd: Some("relative/elsewhere".to_owned()),
            first_prompt: Some("Fix the failing test".to_owned()),
            ..Default::default()
        };
        let session = summary("4b2c8f0e-1d2a-4c3b-9e8f-0a1b2c3d4e5f", &scan, 7).unwrap();
        assert_eq!(session.workspace_path, None);
        assert_eq!(
            session.source_workspace_path.as_deref(),
            Some("relative/elsewhere")
        );
        assert_eq!(session.title, "Fix the failing test");
    }

    #[test]
    fn the_latest_rename_is_the_title() {
        let scan = scan_lines(
            vec![
                entry(json!({"type":"custom-title","customTitle":"First name","sessionId":"s"})),
                entry(json!({"type":"ai-title","aiTitle":"Generated name","sessionId":"s"})),
                entry(json!({"type":"custom-title","customTitle":"Latest name","sessionId":"s"})),
            ]
            .into_iter(),
        );
        assert_eq!(scan.custom_title.as_deref(), Some("Latest name"));
        assert_eq!(scan.ai_title.as_deref(), Some("Generated name"));
    }

    #[test]
    fn the_preview_follows_the_recorded_leaf_and_pairs_tools_with_results() {
        let entries: Vec<Value> = transcript()
            .iter()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let (events, notes, complete, _) = project(&entries).unwrap();
        let kinds: Vec<&str> = events
            .iter()
            .map(|event| match &event.event {
                SessionEventKind::TurnStarted { .. } => "started",
                SessionEventKind::AgentThoughtChunk { .. } => "thought",
                SessionEventKind::AgentMessageChunk { .. } => "text",
                SessionEventKind::ToolCall { .. } => "tool",
                SessionEventKind::TurnCompleted { .. } => "completed",
                _ => "other",
            })
            .collect();
        assert_eq!(
            kinds,
            ["started", "thought", "text", "tool", "text", "completed"]
        );
        let SessionEventKind::TurnStarted { prompt, .. } = &events[0].event else {
            unreachable!()
        };
        assert_eq!(prompt, "Fix the failing test");
        let SessionEventKind::ToolCall {
            title,
            status,
            detail,
            ..
        } = &events[3].event
        else {
            unreachable!()
        };
        assert_eq!(title, "Read");
        assert_eq!(*status, ToolCallStatus::Completed);
        let Some(ToolDetail::Text { input, output, .. }) = detail else {
            unreachable!()
        };
        assert!(input.as_ref().unwrap().text.contains("t.rs"));
        assert_eq!(output.as_ref().unwrap().text, "fn t() {}");
        assert!(!events.iter().any(|event| matches!(&event.event,
            SessionEventKind::AgentMessageChunk { text } if text.contains("subagent"))));
        assert!(complete);
        // Whether another app has it open is the read's to say, from Claude
        // Code's register of live sessions (`live`), not the projection's.
        assert!(!notes.iter().any(|note| note.contains("another app")));
    }

    #[test]
    fn a_compacted_transcript_says_its_preview_is_partial() {
        let entries = vec![
            json!({"type":"system","subtype":"compact_boundary","uuid":"b","parentUuid":null,"logicalParentUuid":"old"}),
            json!({"type":"user","uuid":"c","parentUuid":"b","isCompactSummary":true,"message":{"content":"Summary of earlier work"}}),
            json!({"type":"assistant","uuid":"d","parentUuid":"c","message":{"content":[{"type":"text","text":"Continuing."}]}}),
        ];
        let (events, notes, complete, _) = project(&entries).unwrap();
        assert!(!complete);
        assert!(notes.iter().any(|note| note.contains("compacted")));
        assert!(
            matches!(&events[1].event, SessionEventKind::AgentMessageChunk { text } if text.starts_with("Continuing"))
        );
    }

    #[test]
    fn the_chain_runs_through_attachments_and_across_a_kept_compaction() {
        let entries = vec![
            json!({"type":"user","uuid":"p1","parentUuid":null,"message":{"content":"First question"}}),
            json!({"type":"attachment","uuid":"att","parentUuid":"p1"}),
            json!({"type":"assistant","uuid":"r1","parentUuid":"att","message":{"content":[{"type":"text","text":"First answer"}]}}),
            json!({"type":"system","subtype":"compact_boundary","uuid":"b","parentUuid":null,"logicalParentUuid":"r1"}),
            json!({"type":"user","uuid":"s","parentUuid":"b","isCompactSummary":true,"message":{"content":"Summary"}}),
            json!({"type":"user","uuid":"p2","parentUuid":"s","message":{"content":"Second question"}}),
            json!({"type":"assistant","uuid":"r2","parentUuid":"p2","message":{"content":[{"type":"text","text":"Second answer"}]}}),
        ];
        let (events, notes, complete, _) = project(&entries).unwrap();
        let prompts: Vec<&str> = events
            .iter()
            .filter_map(|event| match &event.event {
                SessionEventKind::TurnStarted { prompt, .. } => Some(prompt.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(prompts, ["First question", "Second question"]);
        assert!(complete, "{notes:?}");
        assert!(!events.iter().any(|event| matches!(&event.event,
            SessionEventKind::AgentMessageChunk { text } if text.contains("Summary"))));
    }

    #[test]
    fn the_config_dir_falls_back_to_userprofile_without_home() {
        // A Windows service has no HOME: USERPROFILE carries the store,
        // as Claude Code's own `auth status` reports it there. Absolute
        // values only -- a relative profile is no home, as with Muse's
        // resolver -- and the explicit and HOME routes still win.
        fn env(rows: &[(&str, &str)], key: &str) -> Option<std::ffi::OsString> {
            rows.iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| std::ffi::OsString::from(*value))
        }
        let root = crate::test_paths::absolute("profile");
        let profile = root.as_str();
        assert_eq!(
            config_dir_from(|key| env(&[("USERPROFILE", profile)], key)),
            Some(PathBuf::from(&root).join(".claude"))
        );
        assert_eq!(
            config_dir_from(|key| env(&[("HOME", "/home/person"), ("USERPROFILE", profile)], key)),
            Some(PathBuf::from("/home/person/.claude"))
        );
        assert_eq!(
            config_dir_from(|key| env(&[("USERPROFILE", "relative/profile")], key)),
            None
        );
        assert_eq!(config_dir_from(|key| env(&[], key)), None);
    }

    #[test]
    fn only_uuid_session_files_are_transcripts() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("-work-app");
        std::fs::create_dir(&project).unwrap();
        let id = "4b2c8f0e-1d2a-4c3b-9e8f-0a1b2c3d4e5f";
        std::fs::write(project.join(format!("{id}.jsonl")), "{}\n").unwrap();
        std::fs::write(project.join("notes.jsonl"), "{}\n").unwrap();
        std::fs::create_dir(project.join(id)).unwrap();
        let found = transcripts(root.path());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, id);
    }
}
