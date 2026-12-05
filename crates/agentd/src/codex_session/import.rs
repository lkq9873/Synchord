//! Codex's `/import` ("import setup, this project, and recent chats from
//! Claude Code"), measured offline on 0.160.0 with a stand-in Claude Code
//! setup (a local measurement). `externalAgentConfig/detect
//! {includeHome, cwds}` answers `{items: [{itemType, description, cwd,
//! details}], connectors}`: hooks, skills, commands, subagents and CLAUDE.md
//! from the home folder, a project's MCP servers and CLAUDE.md, recent chats.
//! `externalAgentConfig/import {migrationItems}` answers `{importId}`, then
//! reports each kind in `externalAgentConfig/import/progress` and the whole
//! in `.../completed {importId, itemTypeResults}`. It wrote
//! `~/.agents/skills/<name>/SKILL.md` (commands become skills too),
//! `~/.codex/AGENTS.md`, `~/.codex/agents/<name>.toml`, `~/.codex/hooks.json`,
//! and the project's `.codex/config.toml` and `AGENTS.md`.
//!
//! Those notifications name no thread, so every Codex conversation of the
//! shared process hears them; the one importing waits for its own import,
//! and a completion heard before the wait began is kept for it.

use std::collections::{HashMap, VecDeque};

use serde_json::{Value, json};
use synchord_protocol::{ImportFailure, ImportItem, ImportItemKind, ImportResult, ImportedEntry};
use tokio::sync::oneshot;

use super::CodexSession;

/// Completions kept for an import not yet waited for.
const DONE_KEPT: usize = 8;
/// How long an import may take.
const IMPORT_WAIT: std::time::Duration = std::time::Duration::from_secs(180);

#[derive(Default)]
pub(super) struct Imports {
    /// The last detection's items, as Codex reported them, by index.
    detected: Vec<Value>,
    done: VecDeque<(String, Value)>,
    waiting: HashMap<String, oneshot::Sender<Value>>,
}

fn kind(item_type: &str) -> Option<ImportItemKind> {
    Some(match item_type {
        "AGENTS_MD" => ImportItemKind::AgentsMd,
        "CONFIG" => ImportItemKind::Config,
        "SKILLS" => ImportItemKind::Skills,
        "PLUGINS" => ImportItemKind::Plugins,
        "MCP_SERVER_CONFIG" => ImportItemKind::McpServerConfig,
        "SUBAGENTS" => ImportItemKind::Subagents,
        "HOOKS" => ImportItemKind::Hooks,
        "COMMANDS" => ImportItemKind::Commands,
        "MEMORY" => ImportItemKind::Memory,
        "SESSIONS" => ImportItemKind::Sessions,
        _ => return None,
    })
}

fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(|text| crate::tool_text::truncate_line(text, 600))
}

/// What a detected item holds, by name: a session by its title or path.
fn names(details: Option<&Value>) -> Vec<String> {
    let Some(details) = details.and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for (key, entries) in details {
        for entry in entries.as_array().into_iter().flatten() {
            let name = match key.as_str() {
                "sessions" => text(entry, "title").or_else(|| text(entry, "path")),
                "memory" => entry.as_str().map(str::to_owned),
                _ => text(entry, "name"),
            };
            if let Some(name) = name
                && names.len() < 200
            {
                names.push(name);
            }
        }
    }
    names
}

pub(crate) fn item(index: usize, value: &Value) -> Option<ImportItem> {
    Some(ImportItem {
        index: u32::try_from(index).ok()?,
        kind: kind(value.get("itemType")?.as_str()?)?,
        description: text(value, "description")?,
        project: text(value, "cwd"),
        names: names(value.get("details")),
    })
}

pub(crate) fn results(completed: &Value) -> Vec<ImportResult> {
    completed
        .get("itemTypeResults")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|result| {
            let kind = kind(result.get("itemType")?.as_str()?)?;
            let list = |key: &str| {
                result
                    .get(key)
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
            };
            Some(ImportResult {
                kind,
                imported: list("successes")
                    .iter()
                    .map(|entry| ImportedEntry {
                        source: text(entry, "title").or_else(|| text(entry, "source")),
                        target: text(entry, "target"),
                    })
                    .collect(),
                failed: list("failures")
                    .iter()
                    .map(|entry| ImportFailure {
                        source: text(entry, "source"),
                        message: text(entry, "message")
                            .unwrap_or_else(|| "Codex did not say why.".to_owned()),
                    })
                    .collect(),
            })
        })
        .collect()
}

impl CodexSession {
    /// What Codex finds of Claude Code's setup, for this workspace and the
    /// person's home folder.
    pub(crate) async fn import_items(&self) -> Result<Vec<ImportItem>, String> {
        let cwd = self.snapshot.lock().await.workspace_path.clone();
        let detected = tokio::time::timeout(
            std::time::Duration::from_secs(60),
            self.rpc.call(
                "externalAgentConfig/detect",
                json!({"includeHome": true, "cwds": [cwd.as_str()]}),
            ),
        )
        .await
        .map_err(|_| "Codex did not finish looking for Claude Code's setup in time.".to_owned())?
        .map_err(|error| format!("Codex could not look for Claude Code's setup: {error}"))?;
        let raw: Vec<Value> = detected
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let items = raw
            .iter()
            .enumerate()
            .filter_map(|(index, value)| item(index, value))
            .collect();
        self.imports.lock().await.detected = raw;
        Ok(items)
    }

    /// The chosen items imported; what became of each kind.
    pub(crate) async fn run_import(&self, indexes: Vec<u32>) -> Result<Vec<ImportResult>, String> {
        let chosen: Vec<Value> = {
            let imports = self.imports.lock().await;
            indexes
                .iter()
                .map(|index| {
                    imports
                        .detected
                        .get(*index as usize)
                        .cloned()
                        .ok_or("Look for what to import again: that item is gone.")
                })
                .collect::<Result<_, _>>()?
        };
        if chosen.is_empty() {
            return Err("Choose what to import.".to_owned());
        }
        let answer = tokio::time::timeout(
            std::time::Duration::from_secs(60),
            self.rpc.call(
                "externalAgentConfig/import",
                json!({"migrationItems": chosen, "source": "synchord"}),
            ),
        )
        .await
        .map_err(|_| "Codex did not start the import in time.".to_owned())?
        .map_err(|error| format!("Codex could not import: {error}"))?;
        let import = answer
            .get("importId")
            .and_then(Value::as_str)
            .ok_or("Codex did not say which import it started.")?
            .to_owned();
        let receiver = {
            let mut imports = self.imports.lock().await;
            if let Some(at) = imports.done.iter().position(|(id, _)| *id == import) {
                let (_, completed) = imports.done.remove(at).expect("found above");
                return Ok(results(&completed));
            }
            let (sender, receiver) = oneshot::channel();
            imports.waiting.insert(import.clone(), sender);
            receiver
        };
        let completed = tokio::time::timeout(IMPORT_WAIT, receiver).await;
        self.imports.lock().await.waiting.remove(&import);
        match completed {
            Ok(Ok(completed)) => Ok(results(&completed)),
            _ => Err(
                "Codex did not say how the import ended; look in Codex for what was imported."
                    .to_owned(),
            ),
        }
    }

    /// Codex's report on an import: progress is not shown, a completion is
    /// the waiting import's.
    pub(super) async fn import_reported(&self, method: &str, params: &Value) {
        if method != "externalAgentConfig/import/completed" {
            return;
        }
        let Some(import) = params.get("importId").and_then(Value::as_str) else {
            return;
        };
        let mut imports = self.imports.lock().await;
        if let Some(sender) = imports.waiting.remove(import) {
            let _ = sender.send(params.clone());
            return;
        }
        if imports.done.len() >= DONE_KEPT {
            imports.done.pop_front();
        }
        imports.done.push_back((import.to_owned(), params.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Items and results as Codex 0.160.0 reported them.
    #[test]
    fn detected_items_and_results_read_in_synchords_terms() {
        let detected = json!({"itemType": "MCP_SERVER_CONFIG", "description": "Migrate MCP servers from /w into /w/.codex/config.toml",
            "cwd": "/w", "details": {"plugins": [], "skills": [], "sessions": [], "mcpServers": [{"name": "docs"}], "hooks": [], "subagents": [], "commands": []}});
        assert_eq!(
            item(2, &detected),
            Some(ImportItem {
                index: 2,
                kind: ImportItemKind::McpServerConfig,
                description: "Migrate MCP servers from /w into /w/.codex/config.toml".to_owned(),
                project: Some("/w".to_owned()),
                names: vec!["docs".to_owned()],
            })
        );
        let home = json!({"itemType": "AGENTS_MD", "description": "Migrate ~/.claude/CLAUDE.md to ~/.codex/AGENTS.md", "cwd": null, "details": null});
        assert_eq!(item(0, &home).unwrap().project, None);
        assert_eq!(
            item(0, &json!({"itemType": "SOMETHING_NEW", "description": "x"})),
            None
        );
        let sessions = json!({"sessions": [{"cwd": "/w", "path": "/c/1.jsonl", "title": "Fix login"}, {"cwd": "/w", "path": "/c/2.jsonl"}]});
        assert_eq!(names(Some(&sessions)), ["Fix login", "/c/2.jsonl"]);

        let completed = json!({"importId": "i-1", "itemTypeResults": [
            {"itemType": "SKILLS", "successes": [{"itemType": "SKILLS", "cwd": null, "source": "release-notes", "target": "release-notes", "title": null}], "failures": []},
            {"itemType": "HOOKS", "successes": [], "failures": [{"itemType": "HOOKS", "failureStage": "write", "message": "hooks.json is read-only", "source": "PostToolUse"}]}
        ]});
        assert_eq!(
            results(&completed),
            vec![
                ImportResult {
                    kind: ImportItemKind::Skills,
                    imported: vec![ImportedEntry {
                        source: Some("release-notes".to_owned()),
                        target: Some("release-notes".to_owned())
                    }],
                    failed: vec![],
                },
                ImportResult {
                    kind: ImportItemKind::Hooks,
                    imported: vec![],
                    failed: vec![ImportFailure {
                        source: Some("PostToolUse".to_owned()),
                        message: "hooks.json is read-only".to_owned()
                    }],
                },
            ]
        );
    }
}
