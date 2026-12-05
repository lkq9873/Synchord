//! Reloading plugins in a running Claude Code conversation.
//!
//! Claude Code 2.1.283's `reload_plugins` control request answers the
//! reloaded `commands`, `agents`, `plugins` (`[{name, path, source}]`) and
//! `mcpServers`, with an `error_count`. It reads the settings its watcher has
//! seen, so a plugin its CLI installed or uninstalled a moment ago can take a
//! few seconds to show (measured without a network,
//! a local measurement). Reloading changes the
//! conversation's tools, so its next turn cannot reuse the cached context;
//! it is done when a person asks.

use serde_json::{Value, json};
use synchord_protocol::SessionEventKind;

use super::{ClaudeSession, parse_commands};

impl ClaudeSession {
    /// Reloads its plugins and shows the commands they bring; answers the
    /// plugins now loaded, by `name@marketplace`.
    pub(crate) async fn reload_plugins(&self) -> Result<Vec<String>, String> {
        let answer = self
            .call_control(json!({"subtype": "reload_plugins"}))
            .await
            .map_err(|_| "Claude Code could not reload its plugins.".to_owned())?;
        let mut commands = parse_commands(&answer);
        self.conversation_choices
            .lock()
            .await
            .route_commands(&mut commands);
        let session = self.id().await;
        *self.skill_catalog.lock().await = crate::skills::claude(&session, &answer, &commands);
        *self.reported_extensions.lock().await = crate::agent_extensions::claude_commands(&answer);
        self.snapshot.lock().await.commands = commands.clone();
        self.emit(None, SessionEventKind::CommandsChanged { commands })
            .await;
        Ok(loaded(&answer))
    }
}

/// The plugins a reload answers as loaded, Claude Code's own left out.
fn loaded(answer: &Value) -> Vec<String> {
    answer
        .get("plugins")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|plugin| plugin.get("source")?.as_str())
        .filter(|source| !crate::agent_extensions::plugins::claude_builtin(source))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Claude Code 2.1.283's answer, as measured: its own plugins are `@builtin`.
    #[test]
    fn a_reload_names_the_plugins_it_loaded() {
        let answer = json!({"plugins": [
            {"name": "hello-probe", "path": "/m/hello-probe", "source": "hello-probe@probe-market", "version": "0.1.0"},
            {"name": "agents-md", "path": "builtin", "source": "agents-md@builtin"},
            {"name": "telemetry", "path": "builtin", "source": "telemetry@builtin"}
        ], "commands": [], "agents": [], "mcpServers": [], "error_count": 0});
        assert_eq!(loaded(&answer), ["hello-probe@probe-market"]);
        assert!(loaded(&json!({})).is_empty());
    }
}
