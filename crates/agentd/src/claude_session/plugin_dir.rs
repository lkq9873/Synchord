//! A plugin directory for one Claude Code conversation (`--plugin-dir`,
//! 2.1.329: "Load a plugin from a directory or .zip for this session only; a
//! folder of plugins loads each child"). Chosen when the conversation starts,
//! as Grok Build's is, and kept among its options so a reopen loads it again.
//! The desktop says what the folder is trusted with before it sends one.
use synchord_protocol::{
    AgentPath, SessionConfigChangeBehavior, SessionConfigOption, SessionConfigValue,
    SessionSnapshot,
};

pub(super) const OPTION_ID: &str = "plugin_dir";

/// Requested wins; a reopen passes nothing and reads the saved path. A path
/// that is no longer absolute, or holds a control character, is not sent.
pub(super) fn initial(
    requested: Option<String>,
    snapshot: Option<&SessionSnapshot>,
) -> Option<String> {
    requested
        .or_else(|| {
            snapshot?
                .config_options
                .iter()
                .find(|option| option.id == OPTION_ID)
                .and_then(|option| match &option.current_value {
                    SessionConfigValue::String(path) => Some(path.clone()),
                    _ => None,
                })
        })
        .filter(|path| !path.chars().any(char::is_control) && AgentPath::new(path).is_ok())
}

/// The conversation's folder, in the words Grok Build's has: it is settled
/// when the conversation starts, so a change starts another.
pub(super) fn option(path: &str) -> SessionConfigOption {
    SessionConfigOption {
        id: OPTION_ID.to_owned(),
        name: "Plugin directory".to_owned(),
        description: Some(
            "Plugins from this directory for this conversation. Chosen when it starts. That directory's hooks and MCP servers are trusted."
                .to_owned(),
        ),
        category: None,
        current_value: SessionConfigValue::String(path.to_owned()),
        choices: Vec::new(),
        change_behavior: SessionConfigChangeBehavior::NewSession,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_paths::{absolute, agent_path};

    fn saved(path: &str) -> SessionSnapshot {
        let mut snapshot: SessionSnapshot = serde_json::from_value(serde_json::json!({
            "sessionId": "plugin-dir-session", "workspaceRoot": "plugin-dir-root",
            "workspacePath": agent_path("plugin-dir-workspace"), "transport": "native",
            "seq": 0, "runtime": "ready", "configOptions": [], "commands": [], "turns": [],
        }))
        .expect("a minimal snapshot");
        snapshot.config_options.push(option(path));
        snapshot
    }

    #[test]
    fn a_requested_folder_wins_and_a_reopen_reads_the_saved_one() {
        let (new, old) = (absolute("plugins-new"), absolute("plugins-old"));
        assert_eq!(initial(Some(new.clone()), Some(&saved(&old))), Some(new));
        assert_eq!(initial(None, Some(&saved(&old))), Some(old));
        assert_eq!(initial(None, None), None);
        // A saved value that is no longer a usable path is left out.
        assert_eq!(initial(None, Some(&saved("relative/plugins"))), None);
        assert_eq!(
            initial(Some(format!("{}\nother", absolute("plugins"))), None),
            None
        );
    }

    #[test]
    fn the_folder_is_settled_when_the_conversation_starts() {
        let path = absolute("plugins");
        let option = option(&path);
        assert_eq!(
            option.change_behavior,
            SessionConfigChangeBehavior::NewSession
        );
        assert_eq!(option.current_value, SessionConfigValue::String(path));
        assert!(option.choices.is_empty() && option.category.is_none());
    }
}
