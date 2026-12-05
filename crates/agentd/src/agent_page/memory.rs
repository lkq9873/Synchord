//! `agent.memoryFiles.*`: an Agent's instruction files and memory notes for
//! a folder, as `session.memoryFiles.*` lists them for a conversation.
//!
//! Claude Code lists them itself (`get_memory_dialog`, asked of a short-lived
//! Claude Code in the folder); Grok Build's and Muse Code's instruction files
//! are found on disk as their conversations' are. Grok Build's notes are not
//! listed here: it lists them only for one of its sessions.
//!
//! As for a conversation, only the files the Agent last listed for that
//! folder are read or written, and a file only over what was read of it.
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

use synchord_protocol::{
    AgentKind, AgentMemoryFiles, AgentMemoryFilesParams, AgentPath, MemoryFileContent,
    ReadAgentMemoryFileParams, SessionId, SessionMemoryFiles, SetAgentAutoMemoryParams,
    WriteAgentMemoryFileParams,
};

use super::{Error, claude, folder, grok};

/// The files each Agent last listed, by the Agent and the folder.
type Listed = HashMap<(AgentKind, String), HashSet<String>>;

static LISTED: LazyLock<Mutex<Listed>> = LazyLock::new(Default::default);

fn for_folder(
    agent: AgentKind,
    workspace_path: AgentPath,
    files: SessionMemoryFiles,
    notes_unavailable: Option<String>,
) -> AgentMemoryFiles {
    AgentMemoryFiles {
        agent,
        workspace_path,
        files: files.files,
        auto_memory: files.auto_memory,
        memory_folder: files.memory_folder,
        memories: files.memories,
        foreign_user_rules_note: files.foreign_user_rules_note,
        notes_unavailable,
    }
}

pub(super) async fn read(params: AgentMemoryFilesParams) -> Result<AgentMemoryFiles, Error> {
    let workspace = folder(&params.workspace_path)?;
    let listed = match params.agent {
        AgentKind::Claude => for_folder(
            params.agent,
            params.workspace_path.clone(),
            claude::memory_files(workspace).await?,
            None,
        ),
        AgentKind::Grok => {
            let (files, auto_memory) = grok::memory_files(workspace);
            AgentMemoryFiles {
                agent: params.agent,
                workspace_path: params.workspace_path.clone(),
                files,
                auto_memory,
                memory_folder: None,
                memories: Vec::new(),
                foreign_user_rules_note: None,
                notes_unavailable: Some(grok::NOTES_IN_A_CONVERSATION.to_owned()),
            }
        }
        AgentKind::Muse => for_folder(
            params.agent,
            params.workspace_path.clone(),
            crate::muse_memory::muse_memory_files(&SessionId::new(), workspace),
            None,
        ),
        _ => {
            return Err((
                -32602,
                "This Agent's instruction files are not listed here.".to_owned(),
            ));
        }
    };
    remember(&listed);
    Ok(listed)
}

fn remember(listed: &AgentMemoryFiles) {
    let paths = listed
        .files
        .iter()
        .map(|file| file.path.as_str().to_owned())
        .chain(
            listed
                .memories
                .iter()
                .map(|entry| entry.path.as_str().to_owned()),
        )
        .collect();
    LISTED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(
            (listed.agent, listed.workspace_path.as_str().to_owned()),
            paths,
        );
}

fn listed(agent: AgentKind, workspace: &AgentPath, path: &AgentPath) -> Result<(), Error> {
    let known = LISTED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&(agent, workspace.as_str().to_owned()))
        .is_some_and(|paths| paths.contains(path.as_str()));
    if known {
        Ok(())
    } else {
        Err((
            -32602,
            "That file is not one the Agent listed for this folder.".to_owned(),
        ))
    }
}

pub(super) fn read_file(params: ReadAgentMemoryFileParams) -> Result<MemoryFileContent, Error> {
    listed(params.agent, &params.workspace_path, &params.path)?;
    crate::memory_files::read_file(&params.path).map_err(|reason| (-32010, reason))
}

pub(super) fn write_file(params: WriteAgentMemoryFileParams) -> Result<MemoryFileContent, Error> {
    listed(params.agent, &params.workspace_path, &params.path)?;
    crate::memory_files::write_over(&params.path, &params.content, &params.expected_version)
}

/// Claude Code's auto memory, switched as its own `/memory` switches it, then
/// listed again by a Claude Code that reads the switched file.
pub(super) async fn set_auto_memory(
    params: SetAgentAutoMemoryParams,
) -> Result<AgentMemoryFiles, Error> {
    if params.agent != AgentKind::Claude {
        return Err((
            -32602,
            "Only Claude Code's auto memory is switched here; another Agent's is switched in one of its conversations or in its own settings.".to_owned(),
        ));
    }
    let reading = AgentMemoryFilesParams {
        agent: params.agent,
        workspace_path: params.workspace_path.clone(),
    };
    let before = read(reading.clone()).await?;
    if before.auto_memory.enabled == params.enabled {
        return Ok(before);
    }
    if !before.auto_memory.toggleable {
        return Err((
            -32602,
            format!(
                "Auto memory cannot be switched here: {}.",
                before.auto_memory.status
            ),
        ));
    }
    crate::memory_files::write_claude_auto_memory(params.enabled)?;
    read(reading).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::{AutoMemoryState, MemoryFile, MemoryFileKind};

    fn path(root: &std::path::Path, name: &str) -> AgentPath {
        AgentPath::new(root.join(name).to_string_lossy().into_owned()).unwrap()
    }

    #[test]
    fn only_what_the_agent_listed_for_that_folder_is_opened() {
        let root = tempfile::tempdir().unwrap();
        let workspace = AgentPath::new(root.path().to_string_lossy().into_owned()).unwrap();
        let elsewhere = path(root.path(), "other");
        let agents = path(root.path(), "AGENTS.md");
        remember(&AgentMemoryFiles {
            agent: AgentKind::Muse,
            workspace_path: workspace.clone(),
            files: vec![MemoryFile {
                kind: MemoryFileKind::Project,
                path: agents.clone(),
                label: "AGENTS.md".to_owned(),
                exists: false,
                imported: false,
            }],
            auto_memory: AutoMemoryState {
                enabled: false,
                toggleable: false,
                status: "off".to_owned(),
            },
            memory_folder: None,
            memories: Vec::new(),
            foreign_user_rules_note: None,
            notes_unavailable: None,
        });
        assert!(listed(AgentKind::Muse, &workspace, &agents).is_ok());
        // Not for another Agent, another folder, or another file.
        assert!(listed(AgentKind::Grok, &workspace, &agents).is_err());
        assert!(listed(AgentKind::Muse, &elsewhere, &agents).is_err());
        assert!(listed(AgentKind::Muse, &workspace, &path(root.path(), "x.md")).is_err());
        let fresh = read_file(ReadAgentMemoryFileParams {
            agent: AgentKind::Muse,
            workspace_path: workspace.clone(),
            path: agents.clone(),
        })
        .unwrap();
        assert!(!fresh.exists);
        let saved = write_file(WriteAgentMemoryFileParams {
            agent: AgentKind::Muse,
            workspace_path: workspace.clone(),
            path: agents.clone(),
            content: "# Rules\n".to_owned(),
            expected_version: fresh.version.clone(),
        })
        .unwrap();
        assert_eq!(saved.content, "# Rules\n");
        // Over a stale reading: refused, the file kept.
        let stale = write_file(WriteAgentMemoryFileParams {
            agent: AgentKind::Muse,
            workspace_path: workspace,
            path: agents.clone(),
            content: "# Mine\n".to_owned(),
            expected_version: fresh.version,
        })
        .unwrap_err();
        assert_eq!(stale.0, -32009);
        assert_eq!(
            std::fs::read_to_string(agents.as_str()).unwrap(),
            "# Rules\n"
        );
    }
}
