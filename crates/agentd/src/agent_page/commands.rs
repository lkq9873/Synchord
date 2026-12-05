//! `agent.commands`: the commands a conversation of the Agent lists, with none
//! of its conversations open. Each Agent's list is made by the code its
//! conversations make theirs with, from what that code is given there:
//! - Codex and Muse Code: Synchord's own lists, the same in every folder;
//! - Claude Code: what `initialize` of a short-lived Claude Code reports in
//!   the folder (`claude_probe`), with Synchord's commands added as a
//!   conversation adds them. The probe starts none of the person's MCP
//!   servers, so a command one of those brings is not listed;
//! - Grok Build: what `initialize` of a `grok agent stdio` of the page's own
//!   reports before any session, with Synchord's commands: a conversation's
//!   list as it opens, before Grok names its skills and workflows to it;
//! - Antigravity: Synchord's controls; its server lists its own commands and
//!   skills for a conversation (`GetSlashCommands` names one).
//!
//! An Agent that cannot be asked answers Synchord's part of its list, and
//! says why the rest is missing.
use serde_json::Value;
use synchord_protocol::{AgentCommands, AgentCommandsParams, AgentKind, AgentPath, SessionCommand};

use super::claude_probe::ClaudeProbe;
use super::{Error, folder, grok};

pub(super) const CLAUDE_NEEDS_A_FOLDER: &str =
    "Claude Code names its own commands for a folder: choose a project to list them.";
pub(super) const GROK_NAMES_MORE_IN_A_CONVERSATION: &str = "Grok Build names its skills and workflows only to one of its conversations; these are the commands it names before one opens.";
pub(super) const ANTIGRAVITY_LISTS_ITS_OWN_IN_A_CONVERSATION: &str = "Antigravity's server lists its own commands and skills for one of its conversations; these are Synchord's controls for it.";

pub(super) async fn read(params: AgentCommandsParams) -> Result<AgentCommands, Error> {
    let AgentCommandsParams {
        agent,
        workspace_path,
    } = params;
    let (commands, workspace_path, incomplete) = match agent {
        AgentKind::Codex => (crate::codex_session::codex_commands(), None, None),
        AgentKind::Muse => (crate::muse_msp_session::msp_commands(), None, None),
        AgentKind::Antigravity => (
            crate::antigravity_server::commands_without_conversation(),
            None,
            Some(ANTIGRAVITY_LISTS_ITS_OWN_IN_A_CONVERSATION.to_owned()),
        ),
        AgentKind::Claude => claude(workspace_path).await?,
        AgentKind::Grok => grok_commands().await,
    };
    Ok(AgentCommands {
        agent,
        workspace_path,
        commands,
        incomplete,
    })
}

type Listed = (Vec<SessionCommand>, Option<AgentPath>, Option<String>);

async fn claude(workspace: Option<AgentPath>) -> Result<Listed, Error> {
    let synchord_only = || crate::claude_session::parse_commands(&Value::Null);
    let Some(workspace) = workspace else {
        return Ok((
            synchord_only(),
            None,
            Some(CLAUDE_NEEDS_A_FOLDER.to_owned()),
        ));
    };
    match ClaudeProbe::start(folder(&workspace)?).await {
        Ok(probe) => {
            let commands = crate::claude_session::parse_commands(&probe.initialized);
            probe.finish().await;
            Ok((commands, Some(workspace), None))
        }
        Err((_, reason)) => Ok((
            synchord_only(),
            Some(workspace),
            Some(format!(
                "Claude Code's own commands could not be read: {reason}"
            )),
        )),
    }
}

async fn grok_commands() -> Listed {
    match grok::initialized().await {
        Ok(initialized) => (
            crate::acp_session::session_commands(AgentKind::Grok, &initialized),
            None,
            Some(GROK_NAMES_MORE_IN_A_CONVERSATION.to_owned()),
        ),
        Err((_, reason)) => (
            crate::acp_session::session_commands(AgentKind::Grok, &Value::Null),
            None,
            Some(format!(
                "Grok Build's own commands could not be read: {reason}"
            )),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::SessionCommandAction;

    fn named<'a>(commands: &'a [SessionCommand], name: &str) -> Option<&'a SessionCommand> {
        commands.iter().find(|command| command.name == name)
    }

    #[tokio::test]
    async fn codex_and_muse_answer_their_conversations_lists_whatever_the_folder() {
        let root = tempfile::tempdir().unwrap();
        let gone = root.path().join("gone").to_string_lossy().into_owned();
        for (agent, list) in [
            (AgentKind::Codex, crate::codex_session::codex_commands()),
            (AgentKind::Muse, crate::muse_msp_session::msp_commands()),
        ] {
            let read = read(AgentCommandsParams {
                agent,
                workspace_path: Some(AgentPath::new(gone.clone()).unwrap()),
            })
            .await
            .unwrap();
            assert_eq!(read.agent, agent);
            assert_eq!(read.commands, list, "{agent:?}");
            // The folder neither mattered nor was looked at.
            assert_eq!(read.workspace_path, None);
            assert_eq!(read.incomplete, None);
        }
    }

    #[tokio::test]
    async fn antigravity_answers_synchords_controls_and_says_its_own_need_a_conversation() {
        let read = read(AgentCommandsParams {
            agent: AgentKind::Antigravity,
            workspace_path: None,
        })
        .await
        .unwrap();
        assert!(matches!(
            named(&read.commands, "permission-rules").unwrap().action,
            SessionCommandAction::ManagePermissions
        ));
        assert!(matches!(
            named(&read.commands, "config").unwrap().action,
            SessionCommandAction::ManageAgentSettings
        ));
        // A conversation's list ends with `/pwd` and offers no `/cd`.
        assert_eq!(read.commands.last().unwrap().name, "pwd");
        assert!(named(&read.commands, "cd").is_none());
        assert_eq!(
            read.incomplete.as_deref(),
            Some(ANTIGRAVITY_LISTS_ITS_OWN_IN_A_CONVERSATION)
        );
    }

    #[tokio::test]
    async fn claude_without_a_folder_is_synchords_part_and_says_so() {
        let read = read(AgentCommandsParams {
            agent: AgentKind::Claude,
            workspace_path: None,
        })
        .await
        .unwrap();
        assert_eq!(read.incomplete.as_deref(), Some(CLAUDE_NEEDS_A_FOLDER));
        assert_eq!(read.workspace_path, None);
        for (name, action) in [
            ("config", "manage_agent_settings"),
            ("permissions", "manage_permissions"),
            ("memory", "manage_memory_files"),
        ] {
            let command = named(&read.commands, name).unwrap();
            assert_eq!(
                serde_json::to_value(&command.action).unwrap()["type"],
                action,
                "{name}"
            );
        }
        // `/import` is Claude Code's own, named only when it is asked.
        assert!(named(&read.commands, "import").is_none());
    }

    #[tokio::test]
    async fn a_folder_this_side_cannot_see_is_refused_for_claude_code() {
        let gone = tempfile::tempdir().unwrap();
        let path = gone.path().join("gone").to_string_lossy().into_owned();
        let refused = read(AgentCommandsParams {
            agent: AgentKind::Claude,
            workspace_path: Some(AgentPath::new(path).unwrap()),
        })
        .await
        .unwrap_err();
        assert_eq!(refused.0, -32602);
        assert!(refused.1.contains("not a folder"), "{}", refused.1);
    }
}
