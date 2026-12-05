//! `/memory` for Claude Code: the instruction files it reads for this
//! conversation and the notes its auto memory keeps, from
//! `get_memory_dialog` -- what its own `/memory` dialog shows -- without a
//! model call.
//!
//! Measured on Claude Code 2.1.284 (isolated configuration, no
//! account): `get_memory_dialog` answers `{files, folders, memories?,
//! auto_memory, auto_dream}`. Each file is `{kind, path, label, description,
//! exists}`, its kind `user` (`~/.claude/CLAUDE.md`), `project`
//! (`./CLAUDE.md`), `project-alt` (`./.claude/CLAUDE.md`), `local`
//! (`./CLAUDE.local.md`) or `other` -- a parent folder's, a rules file, or an
//! import, described `@-imported` and labelled `L <path>` under its parent.
//! The user's and the project's own are listed before they exist. While auto
//! memory is on, `folders` name its folder (`kind: auto`, ending in `/`) and
//! `memories` its notes, `{name, path, description, type, modified_ms}`,
//! `MEMORY.md` first. `auto_memory` is `{enabled, toggleable, status}`; Claude
//! Code's switch writes `autoMemoryEnabled` into the user's settings, a value
//! in another settings file overrules it (`off, set by shared project
//! settings`), and a written value is in effect within 2 s.
use std::path::Path;

use serde_json::{Value, json};
use synchord_protocol::{
    AgentPath, AutoMemoryState, MemoryEntry, MemoryFile, MemoryFileKind, SessionId,
    SessionMemoryFiles,
};

use super::ClaudeSession;

impl ClaudeSession {
    /// The Agent-neutral memory read (`session.memory.read`): what this
    /// conversation loaded, in Claude Code's own two reports — the files
    /// its context itemises (`get_context_usage`) are the summary; the
    /// notes its dialog lists beyond the index are named as available,
    /// not loaded, since Claude Code reads those only when needed.
    pub(crate) async fn read_memory(&self) -> Result<synchord_protocol::SessionMemory, String> {
        let session = self.snapshot().await.session_id;
        let files = self.memory_files(&session).await?;
        let context = self.read_context().await?;
        Ok(memory_summary(&files, &context))
    }

    /// The conversation's instruction files and auto memory, as Claude Code
    /// lists them now.
    pub(crate) async fn memory_files(
        &self,
        session: &SessionId,
    ) -> Result<SessionMemoryFiles, String> {
        let answer = self
            .call_control(json!({"subtype": "get_memory_dialog"}))
            .await
            .map_err(|error| {
                format!(
                    "Claude Code did not list its memory files ({error}). It may need an update."
                )
            })?;
        parse_memory_files(session, &answer)
    }
}

/// The neutral summary from Claude Code's two reports. What its context
/// itemises as `memory_file` is what the conversation loaded; every note
/// past the index is available to it, not loaded. Nothing loaded and
/// nothing on disk is `Empty`, never an invented summary.
pub(super) fn memory_summary(
    files: &SessionMemoryFiles,
    context: &synchord_protocol::SessionContextReading,
) -> synchord_protocol::SessionMemory {
    let loaded: Vec<String> = context
        .details
        .iter()
        .filter(|detail| detail.kind == "memory_file")
        .map(|detail| match detail.tokens {
            Some(tokens) => format!("{} ({tokens} tokens)", detail.name),
            None => detail.name.clone(),
        })
        .collect();
    let available: Vec<String> = files
        .memories
        .iter()
        .filter(|entry| !entry.index)
        .map(|entry| match &entry.description {
            Some(description) => format!("{} ({description})", entry.name),
            None => entry.name.clone(),
        })
        .collect();
    if loaded.is_empty() && available.is_empty() {
        return synchord_protocol::SessionMemory::Empty {
            reason: if files.auto_memory.enabled {
                "Claude Code loaded no memory files for this conversation, and its auto memory holds no notes for it yet.".to_owned()
            } else {
                format!(
                    "Claude Code loaded no memory files for this conversation; its auto memory is {}.",
                    files.auto_memory.status
                )
            },
        };
    }
    let mut summary = String::new();
    if !loaded.is_empty() {
        summary.push_str(&format!(
            "Memory files in this conversation's context: {}.",
            loaded.join(", ")
        ));
    }
    if !available.is_empty() {
        if !summary.is_empty() {
            summary.push(' ');
        }
        summary.push_str(&format!(
            "Auto-memory notes Claude Code can read when needed (not loaded now): {}.",
            available.join(", ")
        ));
    }
    if !files.auto_memory.enabled {
        if !summary.is_empty() {
            summary.push(' ');
        }
        summary.push_str(&format!(
            "Auto memory is {} for this conversation.",
            files.auto_memory.status
        ));
    }
    synchord_protocol::SessionMemory::Available { summary }
}

fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn agent_path(value: &Value, key: &str) -> Option<AgentPath> {
    let path = text(value, key)?;
    // A folder is named with a trailing separator; a root keeps its own.
    AgentPath::new(path.trim_end_matches(['/', '\\']))
        .or_else(|_| AgentPath::new(path))
        .ok()
}

pub(crate) fn parse_memory_files(
    session: &SessionId,
    answer: &Value,
) -> Result<SessionMemoryFiles, String> {
    let auto = answer
        .get("auto_memory")
        .ok_or("Claude Code's memory listing said nothing of auto memory.")?;
    let files = answer
        .get("files")
        .and_then(Value::as_array)
        .ok_or("Claude Code's memory listing had no files.")?
        .iter()
        .filter_map(|file| {
            let path = agent_path(file, "path")?;
            let imported = text(file, "description").as_deref() == Some("@-imported");
            let label = text(file, "label").unwrap_or_else(|| path.as_str().to_owned());
            let label = if imported {
                label.trim_start_matches("L ").to_owned()
            } else {
                label
            };
            Some(MemoryFile {
                kind: match file.get("kind").and_then(Value::as_str) {
                    Some("user") => MemoryFileKind::User,
                    Some("project" | "project-alt") => MemoryFileKind::Project,
                    Some("local") => MemoryFileKind::Local,
                    _ => MemoryFileKind::Other,
                },
                path,
                label,
                exists: file.get("exists").and_then(Value::as_bool).unwrap_or(true),
                imported,
            })
        })
        .collect();
    let memory_folder = answer
        .get("folders")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|folder| folder.get("kind").and_then(Value::as_str) == Some("auto"))
        .and_then(|folder| agent_path(folder, "path"));
    let memories = answer
        .get("memories")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let path = agent_path(entry, "path")?;
            let name = text(entry, "name")?;
            let index = name.eq_ignore_ascii_case("MEMORY.md")
                && memory_folder.as_ref().is_some_and(|folder| {
                    Path::new(path.as_str()).parent() == Some(Path::new(folder.as_str()))
                });
            Some(MemoryEntry {
                // Claude Code describes the index in its own words; the
                // desktop says it in the reader's.
                description: if index {
                    None
                } else {
                    text(entry, "description")
                },
                note_type: text(entry, "type"),
                modified_at_unix_ms: entry
                    .get("modified_ms")
                    .and_then(Value::as_f64)
                    .filter(|value| value.is_finite() && *value >= 0.0)
                    .map(|value| value as u64),
                index,
                name,
                path,
            })
        })
        .collect();
    Ok(SessionMemoryFiles {
        session_id: session.clone(),
        files,
        auto_memory: AutoMemoryState {
            enabled: auto
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            toggleable: auto
                .get("toggleable")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            status: text(auto, "status").unwrap_or_default(),
        },
        memory_folder,
        memories,
        foreign_user_rules_note: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A root each platform calls absolute: a Windows Claude Code names its
    /// files from a drive.
    fn at(path: &str) -> String {
        if cfg!(windows) {
            format!("C:{path}")
        } else {
            path.to_owned()
        }
    }

    /// As Claude Code 2.1.284 answered for a workspace under a parent with
    /// its own `CLAUDE.md`, a `.claude/CLAUDE.md`, a rules file and two notes.
    #[test]
    fn the_listing_reads_as_claude_code_gave_it() {
        let file = |kind: &str, path: &str, label: &str, description: &str, exists: bool| json!({"kind": kind, "path": at(path), "label": label, "description": description, "exists": exists});
        let answer = json!({
            "files": [
                file("other", "/p/CLAUDE.md", "~/p/CLAUDE.md", "", true),
                file("project-alt", "/p/ws/.claude/CLAUDE.md", ".claude/CLAUDE.md", "", true),
                file("other", "/p/ws/docs/notes.md", "  L docs/notes.md", "@-imported", true),
                file("other", "/p/ws/.claude/rules/testing.md", ".claude/rules/testing.md", "", true),
                file("user", "/h/.claude/CLAUDE.md", "User instructions", "Saved in ~/.claude/CLAUDE.md", false),
                file("project", "/p/ws/CLAUDE.md", "Project instructions", "Checked in at ./CLAUDE.md", false),
                file("local", "/p/ws/CLAUDE.local.md", "CLAUDE.local.md", "", true)
            ],
            "folders": [{"kind": "auto", "path": at("/h/.claude/projects/-p-ws/memory/"), "label": "Open auto-memory folder", "description": ""}],
            "memories": [
                {"name": "MEMORY.md", "path": at("/h/.claude/projects/-p-ws/memory/MEMORY.md"), "description": "Index of saved memories", "type": null, "modified_ms": 1791092506545.507},
                {"name": "prefers-tabs.md", "path": at("/h/.claude/projects/-p-ws/memory/prefers-tabs.md"), "description": "The user prefers tabs", "type": "feedback", "modified_ms": 1791092506545.52}
            ],
            "auto_memory": {"enabled": true, "toggleable": true, "status": "on"},
            "auto_dream": {"shown": false, "enabled": false, "toggleable": true, "status": "off", "detail": ""}
        });
        let session = SessionId::new();
        let files = parse_memory_files(&session, &answer).unwrap();
        let kinds = files.files.iter().map(|file| file.kind).collect::<Vec<_>>();
        assert_eq!(
            kinds,
            [
                MemoryFileKind::Other,
                MemoryFileKind::Project,
                MemoryFileKind::Other,
                MemoryFileKind::Other,
                MemoryFileKind::User,
                MemoryFileKind::Project,
                MemoryFileKind::Local
            ]
        );
        assert_eq!(files.files[2].label, "docs/notes.md");
        assert!(files.files[2].imported);
        assert!(!files.files[4].exists);
        assert_eq!(
            files.memory_folder.as_ref().map(AgentPath::as_str),
            Some(
                AgentPath::new(at("/h/.claude/projects/-p-ws/memory"))
                    .unwrap()
                    .as_str()
            )
        );
        assert!(files.memories[0].index);
        assert_eq!(files.memories[0].description, None);
        assert!(!files.memories[1].index);
        assert_eq!(
            files.memories[1].description.as_deref(),
            Some("The user prefers tabs")
        );
        assert_eq!(files.memories[1].note_type.as_deref(), Some("feedback"));
        assert_eq!(
            files.memories[1].modified_at_unix_ms,
            Some(1_791_092_506_545)
        );
        assert!(files.auto_memory.enabled && files.auto_memory.toggleable);
    }

    /// As the isolated probe of 2026-11-17 read them (2.1.325): three
    /// files in context, one note only listed.
    #[test]
    fn the_neutral_summary_says_what_was_loaded_and_what_only_waits() {
        let answer = json!({
            "files": [
                {"kind": "user", "path": at("/h/.claude/CLAUDE.md"), "label": "User instructions", "description": "", "exists": true},
                {"kind": "project", "path": at("/p/ws/CLAUDE.md"), "label": "Project instructions", "description": "", "exists": true}
            ],
            "folders": [{"kind": "auto", "path": at("/h/.claude/projects/-p-ws/memory/"), "label": "Open auto-memory folder", "description": ""}],
            "memories": [
                {"name": "MEMORY.md", "path": at("/h/.claude/projects/-p-ws/memory/MEMORY.md"), "description": "Index of saved memories", "type": null, "modified_ms": 1791092506545.507},
                {"name": "prefers-tabs.md", "path": at("/h/.claude/projects/-p-ws/memory/prefers-tabs.md"), "description": "The user prefers tabs", "type": "feedback", "modified_ms": 1791092506545.52}
            ],
            "auto_memory": {"enabled": true, "toggleable": true, "status": "on"},
        });
        let files = parse_memory_files(&SessionId::new(), &answer).unwrap();
        let mut context = crate::session_context::empty(SessionId::new());
        for (name, tokens) in [
            ("/h/.claude/CLAUDE.md", 23),
            ("/p/ws/CLAUDE.md", 41),
            ("/h/.claude/projects/-p-ws/memory/MEMORY.md", 26),
        ] {
            context.details.push(synchord_protocol::ContextDetail {
                kind: "memory_file".to_owned(),
                name: name.to_owned(),
                tokens: Some(tokens),
                detail: None,
            });
        }
        let synchord_protocol::SessionMemory::Available { summary } =
            memory_summary(&files, &context)
        else {
            panic!("loaded memory reads as available");
        };
        assert!(summary.contains("CLAUDE.md (23 tokens)"), "{summary}");
        assert!(summary.contains("MEMORY.md (26 tokens)"), "{summary}");
        assert!(
            summary.contains("prefers-tabs.md (The user prefers tabs)"),
            "{summary}"
        );
        assert!(summary.contains("not loaded now"), "{summary}");

        // Nothing in context and no notes: empty, with the reason.
        let bare = json!({
            "files": [],
            "folders": [],
            "auto_memory": {"enabled": false, "toggleable": false, "status": "off, set by shared project settings"},
        });
        let files = parse_memory_files(&SessionId::new(), &bare).unwrap();
        let context = crate::session_context::empty(SessionId::new());
        let synchord_protocol::SessionMemory::Empty { reason } = memory_summary(&files, &context)
        else {
            panic!("no memory reads as empty");
        };
        assert!(
            reason.contains("off, set by shared project settings"),
            "{reason}"
        );
    }

    #[test]
    fn auto_memory_overruled_elsewhere_says_so_and_lists_no_notes() {
        let answer = json!({
            "files": [{"kind": "user", "path": at("/h/.claude/CLAUDE.md"), "label": "User instructions", "description": "", "exists": false}],
            "folders": [],
            "auto_memory": {"enabled": false, "toggleable": false, "status": "off, set by shared project settings"},
        });
        let files = parse_memory_files(&SessionId::new(), &answer).unwrap();
        assert_eq!(files.files.len(), 1);
        assert!(!files.auto_memory.toggleable);
        assert_eq!(
            files.auto_memory.status,
            "off, set by shared project settings"
        );
        assert!(files.memory_folder.is_none() && files.memories.is_empty());
        // An answer of another shape is not read as an empty listing.
        assert!(parse_memory_files(&SessionId::new(), &json!({"files": []})).is_err());
    }
}
