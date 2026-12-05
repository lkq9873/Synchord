//! `/memory` for Grok Build: the instruction files it reads and its memory,
//! in the dialog Claude Code's `/memory` opens (`memory_files`).
//!
//! Grok reads, by its user guide (1.0.46), `AGENTS.md` and the other names it
//! knows (`Agents.md`, `AGENT.md`, `CLAUDE.md`, `Claude.md`,
//! `CLAUDE.local.md`) in each folder from the repository's root down to where
//! it starts, `$GROK_HOME/AGENTS.md` (`~/.grok`) in every project, and the
//! Markdown in `.grok/rules/` and `$GROK_HOME/rules/`; a folder's own only
//! once the folder is trusted (`grok_trust`). Its memory is experimental and
//! off unless `[memory] enabled = true` in its `config.toml`. Measured with a
//! loopback model (a local measurement):
//! `_x.ai/memory/list {sessionId}` answers, on 1.0.46, `{files [{path, source:
//! global | workspace | session, size_bytes, modified_epoch_secs, generated?,
//! title?}], enabled, disabled_reason?, capture_enabled, dream_enabled}`.
//! 1.0.89, when memory v2 is on and the working directory is not under
//! `/tmp`, answers `{entries, indexes}` instead, with the same enabled
//! fields. An entry's `path` is relative to the scope root named in that
//! store's index (`Paths are relative to \`...\`.`). An inbox note
//! `inbox/<id>` is `{scope}/observations/_inbox/<id>.md`.
//! `_x.ai/memory/toggle {sessionId, enabled}` switches it for the
//! conversation only. `/remember` and a leading `#` are billed model turns
//! under ACP, so Synchord writes the global inbox itself. One note is
//! removed with `_x.ai/memory/forget`: `store`, `storePath` (the entry's
//! relative path) and `expectedContentHash`. `/memory` itself, sent to Grok,
//! only opens its terminal's browser.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use synchord_protocol::{
    AgentPath, AutoMemoryState, MemoryEntry, MemoryFile, MemoryFileKind, SessionId,
    SessionMemoryFiles,
};
use tokio::time::timeout;

use super::AcpSession;

const MEMORY_CALL_WAIT: Duration = Duration::from_secs(10);
/// Instruction files listed besides the person's and the project's own.
const OTHERS_KEPT: usize = 32;
const NOTES_KEPT: usize = 256;
/// The names Grok reads an instruction file by, the project's own first.
const NAMES: [&str; 6] = [
    "AGENTS.md",
    "Agents.md",
    "AGENT.md",
    "CLAUDE.md",
    "Claude.md",
    "CLAUDE.local.md",
];

/// Where Grok keeps its own files.
pub(crate) fn grok_home() -> Option<PathBuf> {
    std::env::var_os("GROK_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|home| PathBuf::from(home).join(".grok"))
        })
        .filter(|home| home.is_absolute())
}

fn agent_path(path: &Path) -> Option<AgentPath> {
    AgentPath::new(path.to_string_lossy().into_owned()).ok()
}

/// The Markdown files directly in `folder`, by name.
fn rules(folder: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|extension| extension == "md") && path.is_file()
        })
        .collect();
    found.sort();
    found
}

/// The instruction files Grok reads in `workspace`: the person's and the
/// project's `AGENTS.md` even before they exist, then the others that do.
pub(crate) fn instruction_files(workspace: &Path, home: Option<&Path>) -> Vec<MemoryFile> {
    let mut files = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut push = |kind: MemoryFileKind, path: PathBuf, label: String, always: bool| {
        let exists = path.is_file();
        if !(always || exists) {
            return;
        }
        // One file by two names on a case-blind disk is listed once.
        let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen.insert(key) {
            return;
        }
        if let Some(path) = agent_path(&path) {
            files.push(MemoryFile {
                kind,
                path,
                label,
                exists,
                imported: false,
            });
        }
    };
    if let Some(home) = home {
        push(
            MemoryFileKind::User,
            home.join("AGENTS.md"),
            "AGENTS.md".to_owned(),
            true,
        );
    }
    push(
        MemoryFileKind::Project,
        workspace.join("AGENTS.md"),
        "AGENTS.md".to_owned(),
        true,
    );
    let mut others = 0;
    for name in &NAMES[1..] {
        let kind = if *name == "CLAUDE.local.md" {
            MemoryFileKind::Local
        } else {
            MemoryFileKind::Other
        };
        push(kind, workspace.join(name), (*name).to_owned(), false);
    }
    let mut more: Vec<(PathBuf, String)> = rules(&workspace.join(".grok").join("rules"))
        .into_iter()
        .map(|path| {
            let label = format!(
                ".grok/rules/{}",
                path.file_name().unwrap_or_default().to_string_lossy()
            );
            (path, label)
        })
        .collect();
    if let Some(home) = home {
        more.extend(rules(&home.join("rules")).into_iter().map(|path| {
            let label = format!(
                "~/.grok/rules/{}",
                path.file_name().unwrap_or_default().to_string_lossy()
            );
            (path, label)
        }));
    }
    for (path, label) in more {
        if others == OTHERS_KEPT {
            break;
        }
        others += 1;
        push(MemoryFileKind::Other, path, label, false);
    }
    files
}

/// Why memory is not on, in words, and whether the conversation's switch can
/// turn it on.
fn state(listing: &Value) -> AutoMemoryState {
    let enabled = listing
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let reason = listing.get("disabled_reason").and_then(Value::as_str);
    let (toggleable, status) = match (enabled, reason) {
        (true, _) => (true, "on for this conversation"),
        (false, Some("session_toggle")) => (true, "off for this conversation"),
        (false, Some("config_opt_out")) => (true, "off in Grok Build's settings"),
        (false, Some("process_disabled")) => (
            false,
            "off for this Grok Build process (GROK_MEMORY=0 or --no-memory)",
        ),
        (false, Some("rollout_restricted")) => (false, "not offered for this conversation"),
        (false, _) => (
            false,
            "experimental and off; [memory] enabled = true in ~/.grok/config.toml turns it on for new conversations",
        ),
    };
    AutoMemoryState {
        enabled,
        toggleable,
        status: memory_jobs(listing, status),
    }
}

/// Capture and dream, when 1.0.89 reports them. Older listings omit both
/// keys and keep the sentence the switch already shows.
fn memory_jobs(listing: &Value, status: &str) -> String {
    let capture = listing.get("capture_enabled").and_then(Value::as_bool);
    let dream = listing.get("dream_enabled").and_then(Value::as_bool);
    if capture.is_none() && dream.is_none() {
        return status.to_owned();
    }
    format!(
        "{status}; capture {}; dream {}",
        if capture.unwrap_or(false) {
            "on"
        } else {
            "off"
        },
        if dream.unwrap_or(false) { "on" } else { "off" }
    )
}

/// Grok's notes, as it lists them. 1.0.89's `entries` wins when that key is
/// present, even when it is empty. Older builds keep the `files` array.
pub(super) fn notes(listing: &Value) -> Vec<MemoryEntry> {
    if listing.get("entries").is_some() {
        return wire_notes(listing)
            .into_iter()
            .map(|note| note.entry)
            .collect();
    }
    legacy_notes(listing)
}

fn legacy_notes(listing: &Value) -> Vec<MemoryEntry> {
    listing
        .get("files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(NOTES_KEPT)
        .filter_map(|file| {
            let path = file.get("path").and_then(Value::as_str)?;
            let path = AgentPath::new(path).ok()?;
            let name = file
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .map(|title| crate::tool_text::truncate_line(title, 120))
                .or_else(|| {
                    Path::new(path.as_str())
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                })?;
            Some(MemoryEntry {
                name,
                index: file
                    .get("generated")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                description: None,
                // Whose it is: every project's, this one's, or a session's log.
                note_type: file
                    .get("source")
                    .and_then(Value::as_str)
                    .filter(|source| matches!(*source, "global" | "workspace" | "session"))
                    .map(str::to_owned),
                modified_at_unix_ms: file
                    .get("modified_epoch_secs")
                    .and_then(Value::as_u64)
                    .and_then(|seconds| seconds.checked_mul(1000)),
                path,
            })
        })
        .collect()
}

struct WireNote {
    entry: MemoryEntry,
    store: Value,
    store_path: String,
    content_hash: String,
    deletable: bool,
}

/// 1.0.89 entries, mapped to the files the memory dialog can open.
fn wire_notes(listing: &Value) -> Vec<WireNote> {
    listing
        .get("entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(NOTES_KEPT)
        .filter_map(|entry| wire_note(listing, entry))
        .collect()
}

fn wire_note(listing: &Value, entry: &Value) -> Option<WireNote> {
    let store_path = entry.get("path").and_then(Value::as_str)?.to_owned();
    let store = entry.get("store").cloned().unwrap_or(Value::Null);
    let root = scope_root(listing, &store)?;
    let file = note_file(&root, &store_path)?;
    let path = agent_path(&file)?;
    let name = entry
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(|title| crate::tool_text::truncate_line(title, 120))
        .or_else(|| {
            Path::new(&store_path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })?;
    let kind = entry.get("kind").and_then(Value::as_str);
    let generated = entry
        .get("generated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let index = generated
        || kind == Some("index")
        || name == "MEMORY.md"
        || store_path == "MEMORY.md"
        || store_path.ends_with("/MEMORY.md");
    let content_hash = entry
        .get("content_hash")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let deletable =
        !index && !content_hash.is_empty() && store.is_object() && !store_path.is_empty();
    let description = entry
        .get("description")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(|text| crate::tool_text::truncate_line(text, 240));
    Some(WireNote {
        entry: MemoryEntry {
            name,
            index,
            description,
            note_type: store
                .get("scope")
                .and_then(Value::as_str)
                .filter(|scope| matches!(*scope, "global" | "workspace" | "session" | "repo"))
                .map(str::to_owned),
            modified_at_unix_ms: entry
                .get("updated_at")
                .and_then(Value::as_u64)
                .and_then(|seconds| seconds.checked_mul(1000)),
            path,
        },
        store,
        store_path,
        content_hash,
        deletable,
    })
}

fn scope_root(listing: &Value, store: &Value) -> Option<PathBuf> {
    let scope = store.get("scope").and_then(Value::as_str)?;
    let repo = store.get("repo").and_then(Value::as_str).unwrap_or("");
    listing
        .get("indexes")
        .and_then(Value::as_array)?
        .iter()
        .filter(|index| {
            let listed = index.get("store");
            listed
                .and_then(|store| store.get("scope"))
                .and_then(Value::as_str)
                == Some(scope)
                && listed
                    .and_then(|store| store.get("repo"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    == repo
        })
        .find_map(|index| relative_root(index.get("index_markdown").and_then(Value::as_str)?))
}

fn relative_root(markdown: &str) -> Option<PathBuf> {
    let marker = "Paths are relative to `";
    let start = markdown.find(marker)? + marker.len();
    let rest = markdown.get(start..)?;
    let end = rest.find('`')?;
    let path = PathBuf::from(&rest[..end]);
    path.is_absolute().then_some(path)
}

/// Inbox notes live under `observations/_inbox`. Other notes are the store
/// path under the scope root, with `.md` when the path has no extension.
fn note_file(root: &Path, store_path: &str) -> Option<PathBuf> {
    if store_path.is_empty()
        || store_path.contains("..")
        || store_path.starts_with('/')
        || store_path.contains('\\')
    {
        return None;
    }
    if let Some(name) = store_path.strip_prefix("inbox/") {
        if name.is_empty() || name.contains('/') {
            return None;
        }
        let file = if name.ends_with(".md") {
            name.to_owned()
        } else {
            format!("{name}.md")
        };
        return Some(root.join("observations").join("_inbox").join(file));
    }
    let relative = if Path::new(store_path).extension().is_some() {
        PathBuf::from(store_path)
    } else {
        PathBuf::from(format!("{store_path}.md"))
    };
    Some(root.join(relative))
}

const MAX_NOTE_CHARS: usize = 500;

/// What `/remember` or a one-line `#` asked for. `None` still goes to Grok.
pub(super) enum RememberRequest {
    Save(String),
    Empty,
    Rejected(&'static str),
}

pub(super) fn remember_request(prompt: &str) -> Option<RememberRequest> {
    let trimmed = prompt.trim();
    if let Some(rest) = trimmed.strip_prefix("/remember") {
        // `/remembering` is a different word.
        if rest.is_empty() {
            return Some(RememberRequest::Empty);
        }
        if !rest.starts_with(char::is_whitespace) {
            return None;
        }
        return Some(classify_note(rest.trim()));
    }
    if trimmed == "#" {
        return Some(RememberRequest::Empty);
    }
    // A heading with a body, or a hash tag, still goes to the model.
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return None;
    }
    let rest = trimmed.strip_prefix('#')?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some(classify_note(rest.trim()))
}

fn classify_note(text: &str) -> RememberRequest {
    if text.is_empty() {
        return RememberRequest::Empty;
    }
    if text.chars().any(char::is_control) {
        return RememberRequest::Rejected("A memory note is one line, without control characters.");
    }
    if text.chars().count() > MAX_NOTE_CHARS {
        return RememberRequest::Rejected("A memory note is one sentence, at most 500 characters.");
    }
    RememberRequest::Save(text.to_owned())
}

impl AcpSession {
    async fn grok_memory_call(&self, method: &str, params: Value) -> Result<Value, String> {
        let reply = timeout(MEMORY_CALL_WAIT, self.acp.call(method, params))
            .await
            .map_err(|_| "Grok Build did not answer about its memory in time.".to_owned())?
            .map_err(|error| format!("Grok Build could not answer about its memory: {error}"))?;
        Ok(reply.get("result").cloned().unwrap_or(reply))
    }

    /// The instruction files Grok reads for this conversation, and its
    /// memory as it lists it now.
    pub(crate) async fn grok_memory_files(
        &self,
        session: &SessionId,
    ) -> Result<SessionMemoryFiles, String> {
        let workspace = self.snapshot().await.workspace_path;
        let home = grok_home();
        let files = instruction_files(Path::new(workspace.as_str()), home.as_deref());
        let listing = self
            .grok_memory_call(
                "_x.ai/memory/list",
                json!({"sessionId": self.acp_session_id.as_ref()}),
            )
            .await;
        let (auto_memory, memories) = match listing {
            Ok(listing) => (state(&listing), notes(&listing)),
            // An older Grok, or one that would not say: nothing to switch.
            Err(_) => (
                AutoMemoryState {
                    enabled: false,
                    toggleable: false,
                    status: "not reported by Grok Build".to_owned(),
                },
                Vec::new(),
            ),
        };
        Ok(SessionMemoryFiles {
            session_id: session.clone(),
            files,
            auto_memory,
            memory_folder: None,
            memories,
            foreign_user_rules_note: None,
        })
    }

    /// Switch Grok's memory for this conversation, as its `/memory` does.
    pub(crate) async fn grok_switch_memory(&self, enabled: bool) -> Result<(), String> {
        let answer = self
            .grok_memory_call(
                "_x.ai/memory/toggle",
                json!({"sessionId": self.acp_session_id.as_ref(), "enabled": enabled}),
            )
            .await?;
        if answer.get("enabled").and_then(Value::as_bool) == Some(enabled) {
            Ok(())
        } else {
            Err(answer
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Grok Build did not switch its memory.")
                .to_owned())
        }
    }

    /// One sentence in the global inbox. The list is read first: a Grok
    /// whose memory is off does not get a file.
    pub(crate) async fn grok_save_memory_line(&self, line: &str) -> Result<String, String> {
        let listing = self
            .grok_memory_call(
                "_x.ai/memory/list",
                json!({"sessionId": self.acp_session_id.as_ref()}),
            )
            .await?;
        let memory = state(&listing);
        if !memory.enabled {
            return Err(format!("Grok memory is not on: {}.", memory.status));
        }
        let home = grok_home().ok_or_else(|| "Grok's home could not be found.".to_owned())?;
        let dir = home
            .join("memory-v2")
            .join("global")
            .join("observations")
            .join("_inbox");
        std::fs::create_dir_all(&dir)
            .map_err(|error| format!("Grok's memory inbox could not be created: {error}"))?;
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis())
            .unwrap_or(0);
        let mut path = dir.join(format!("synchord-{millis}.md"));
        let mut extra = 2u32;
        while path.exists() {
            path = dir.join(format!("synchord-{millis}-{extra}.md"));
            extra += 1;
            if extra > 8 {
                return Err("A memory note was just saved. Try again.".to_owned());
            }
        }
        std::fs::write(&path, format!("{line}\n"))
            .map_err(|error| format!("The memory note could not be saved: {error}"))?;
        Ok(format!("Saved one memory note: {line}"))
    }

    /// One note, by the path the last list showed. The index is refused.
    /// `storePath` is the entry's relative path, not the file on disk.
    pub(crate) async fn grok_delete_note(&self, path: &AgentPath) -> Result<(), String> {
        let listing = self
            .grok_memory_call(
                "_x.ai/memory/list",
                json!({"sessionId": self.acp_session_id.as_ref()}),
            )
            .await?;
        if listing.get("entries").is_none() {
            return Err(
                "This Grok lists memory as files. Edit the note to change it; it has no delete."
                    .to_owned(),
            );
        }
        let notes = wire_notes(&listing);
        let Some(note) = notes.iter().find(|note| note.entry.path == *path) else {
            return Err("That note is no longer in Grok's memory.".to_owned());
        };
        if !note.deletable {
            return Err("Grok's memory index is not deleted here.".to_owned());
        }
        let answer = self
            .grok_memory_call(
                "_x.ai/memory/forget",
                json!({
                    "sessionId": self.acp_session_id.as_ref(),
                    "store": note.store,
                    "path": note.store_path,
                    "storePath": note.store_path,
                    "expectedContentHash": note.content_hash,
                }),
            )
            .await?;
        if answer.get("outcome").and_then(Value::as_str) == Some("forgotten") {
            Ok(())
        } else {
            Err(answer
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Grok Build did not delete that note.")
                .to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_files_grok_reads_and_its_notes_are_listed() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home/.grok");
        let workspace = root.path().join("work");
        std::fs::create_dir_all(home.join("rules")).unwrap();
        std::fs::create_dir_all(workspace.join(".grok/rules")).unwrap();
        std::fs::write(home.join("rules/style.md"), "Tabs.").unwrap();
        std::fs::write(workspace.join("CLAUDE.md"), "# Claude").unwrap();
        std::fs::write(workspace.join("CLAUDE.local.md"), "# Mine").unwrap();
        std::fs::write(workspace.join(".grok/rules/tests.md"), "Test.").unwrap();
        std::fs::write(workspace.join(".grok/rules/notes.txt"), "Not a rule.").unwrap();
        let files = instruction_files(&workspace, Some(&home));
        let listed: Vec<(MemoryFileKind, &str, bool)> = files
            .iter()
            .map(|file| (file.kind, file.label.as_str(), file.exists))
            .collect();
        assert_eq!(
            listed,
            [
                (MemoryFileKind::User, "AGENTS.md", false),
                (MemoryFileKind::Project, "AGENTS.md", false),
                (MemoryFileKind::Other, "CLAUDE.md", true),
                (MemoryFileKind::Local, "CLAUDE.local.md", true),
                (MemoryFileKind::Other, ".grok/rules/tests.md", true),
                (MemoryFileKind::Other, "~/.grok/rules/style.md", true),
            ]
        );

        // As 1.0.46 listed legacy memory, and a v2 index with a titled note.
        let at = |relative: &str| home.join(relative).to_string_lossy().into_owned();
        let listing = json!({"files": [
            {"path": at("memory/MEMORY.md"), "source": "global", "size_bytes": 221, "modified_epoch_secs": 1791210250},
            {"path": at("memory-v2/w/MEMORY.md"), "source": "workspace", "size_bytes": 10, "generated": true},
            {"path": at("memory-v2/w/observations/_inbox/a.md"), "source": "workspace", "size_bytes": 10, "title": "deploy flags"},
            {"path": "relative.md", "source": "global"}
        ], "enabled": true, "capture_enabled": true, "dream_enabled": true});
        let notes = notes(&listing);
        assert_eq!(notes.len(), 3);
        assert_eq!(notes[0].name, "MEMORY.md");
        assert_eq!(notes[0].note_type.as_deref(), Some("global"));
        assert_eq!(notes[0].modified_at_unix_ms, Some(1_791_210_250_000));
        assert!(notes[1].index);
        assert_eq!(notes[2].name, "deploy flags");
        let on = state(&listing);
        assert!(on.enabled);
        assert!(on.status.contains("capture on"), "{}", on.status);
        assert!(on.status.contains("dream on"), "{}", on.status);
        let off = state(&json!({"enabled": false, "disabled_reason": "not_configured"}));
        assert!(!off.toggleable);
        assert!(off.status.contains("[memory] enabled = true"));
        assert!(!off.status.contains("capture"), "{}", off.status);
        assert!(state(&json!({"enabled": false, "disabled_reason": "session_toggle"})).toggleable);

        let both =
            json!({"files": [{"path": at("memory/MEMORY.md"), "source": "global"}], "entries": []});
        assert!(super::notes(&both).is_empty());

        let scope = home.join("memory-v2/global");
        let v2 = json!({
            "entries": [
                {
                    "store": {"scope": "global", "repo": ""},
                    "path": "inbox/synchord-probe",
                    "kind": "inbox",
                    "title": "synchord-probe",
                    "description": "Keep the short form.",
                    "content_hash": "hash-synchord-probe",
                    "updated_at": 1795335621
                },
                {
                    "store": {"scope": "global", "repo": ""},
                    "path": "MEMORY.md",
                    "kind": "index",
                    "title": "MEMORY.md",
                    "generated": true,
                    "content_hash": "hash-index"
                }
            ],
            "indexes": [{
                "store": {"scope": "global", "repo": ""},
                "index_markdown": format!("Paths are relative to `{}`.", scope.display())
            }]
        });
        let listed = super::notes(&v2);
        assert_eq!(listed.len(), 2);
        assert_eq!(
            listed[0].description.as_deref(),
            Some("Keep the short form.")
        );
        assert_eq!(listed[0].note_type.as_deref(), Some("global"));
        // By components: the Windows service's path has its own separators.
        assert!(
            std::path::Path::new(listed[0].path.as_str()).ends_with(std::path::Path::new(
                "observations/_inbox/synchord-probe.md"
            ))
        );
        assert!(listed[1].index);
        let wires = wire_notes(&v2);
        assert!(wires[0].deletable);
        assert!(!wires[1].deletable);
        assert_eq!(wires[0].store_path, "inbox/synchord-probe");
    }

    #[test]
    fn remember_takes_one_line_and_leaves_a_heading_to_the_model() {
        assert!(matches!(
            remember_request("/remember Keep the short form"),
            Some(RememberRequest::Save(text)) if text == "Keep the short form"
        ));
        assert!(matches!(
            remember_request("# Keep the short form"),
            Some(RememberRequest::Save(text)) if text == "Keep the short form"
        ));
        assert!(matches!(
            remember_request("/remember"),
            Some(RememberRequest::Empty)
        ));
        assert!(matches!(
            remember_request("#"),
            Some(RememberRequest::Empty)
        ));
        assert!(remember_request("/remembering the long form").is_none());
        assert!(remember_request("#hashtag").is_none());
        assert!(remember_request("# title\n\nbody").is_none());
        assert!(matches!(
            remember_request("/remember line\nmore"),
            Some(RememberRequest::Rejected(_))
        ));
        let long = format!("/remember {}", "x".repeat(501));
        assert!(matches!(
            remember_request(&long),
            Some(RememberRequest::Rejected(_))
        ));
    }
}
