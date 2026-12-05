//! A short-lived Claude Code for what only Claude Code itself can say about a
//! folder: the settings it resolves there (`get_settings`), its memory dialog
//! (`get_memory_dialog`), and the commands it offers (`initialize`).
//!
//! It runs in print mode over its control protocol, in the folder, and is sent
//! no prompt, so no model is called. Measured on 2.1.329 (isolated home, no
//! account, no network): `initialize`, `get_settings` and `get_memory_dialog`
//! answered within 0.4 s, and no transcript was written under
//! `--no-session-persistence`. Without more, it ran the person's `SessionStart`
//! hooks and started their MCP servers, as any session of theirs would, so it
//! starts with `--strict-mcp-config` (no servers) and a flag layer turning
//! hooks off; with them, the hook did not run. The same layer blanks the
//! commands settings name for credentials (`apiKeyHelper` and the cloud
//! providers', `claude_settings::PROBE_LAYER`), which ran too. That layer is
//! the probe's own and is taken out of what it reports
//! (`claude_settings::without_probe_layer`).
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use synchord_protocol::AgentKind;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout, Command};

use super::Error;
use crate::process_tree::ProcessTree;

const ARGS: [&str; 10] = [
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--no-session-persistence",
    "--strict-mcp-config",
    "--settings",
    crate::claude_settings::PROBE_LAYER,
];
/// Each answer came within 0.4 s; a cold start of a slow disk is given more.
const ANSWER_WITHIN: Duration = Duration::from_secs(15);
/// Larger than any answer these requests get.
const OUTPUT_LIMIT: usize = 4 * 1024 * 1024;

pub(super) struct ClaudeProbe {
    tree: ProcessTree,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    /// What `initialize` answered: its commands among the rest.
    pub(super) initialized: Value,
    asked: u32,
    read: usize,
}

impl ClaudeProbe {
    /// Claude Code started in `folder` and initialized.
    pub(super) async fn start(folder: &Path) -> Result<Self, Error> {
        let program = crate::agent_registry::resolve_executable(
            &crate::agent_registry::launch_for(AgentKind::Claude).command,
        )
        .ok_or_else(|| {
            (
                -32000,
                "Claude Code is not installed where this service runs.".to_owned(),
            )
        })?;
        let mut tree = ProcessTree::spawn(
            Command::new(program)
                .args(ARGS)
                .current_dir(folder)
                .env("DISABLE_AUTOUPDATER", "1")
                .env("NO_COLOR", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null()),
        )
        .map_err(|error| (-32000, format!("Claude Code could not be started: {error}")))?;
        let (Some(stdin), Some(stdout)) = (tree.stdin(), tree.stdout()) else {
            return Err((-32000, "Claude Code could not be started.".to_owned()));
        };
        let mut probe = Self {
            tree,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout),
            initialized: Value::Null,
            asked: 0,
            read: 0,
        };
        probe.initialized = probe.request("initialize").await?;
        Ok(probe)
    }

    /// One control request, answered by Claude Code. A callback it sends
    /// meanwhile is declined: nothing here asks for approval or runs a hook.
    pub(super) async fn request(&mut self, subtype: &str) -> Result<Value, Error> {
        self.asked += 1;
        let id = format!("synchord-page-{}", self.asked);
        let frame =
            json!({"type": "control_request", "request_id": id, "request": {"subtype": subtype}});
        let answer = tokio::time::timeout(ANSWER_WITHIN, async {
            let stdin = self
                .stdin
                .as_mut()
                .ok_or("Claude Code's input is closed.")?;
            stdin
                .write_all(format!("{frame}\n").as_bytes())
                .await
                .map_err(|_| "Claude Code stopped reading.")?;
            loop {
                let mut line = Vec::new();
                (&mut self.stdout)
                    .take((OUTPUT_LIMIT.saturating_sub(self.read) + 1) as u64)
                    .read_until(b'\n', &mut line)
                    .await
                    .map_err(|_| "Claude Code's answer could not be read.")?;
                self.read += line.len();
                if self.read > OUTPUT_LIMIT {
                    return Err("Claude Code answered more than expected.");
                }
                if line.is_empty() {
                    return Err("Claude Code exited before it answered.");
                }
                let Ok(frame) = serde_json::from_slice::<Value>(&line) else {
                    continue;
                };
                if frame["type"] == "control_request" {
                    let declined = json!({"type": "control_response", "response": {
                        "subtype": "error", "request_id": frame["request_id"],
                        "error": "Synchord's settings page answers no requests"}});
                    let stdin = self
                        .stdin
                        .as_mut()
                        .ok_or("Claude Code's input is closed.")?;
                    stdin
                        .write_all(format!("{declined}\n").as_bytes())
                        .await
                        .map_err(|_| "Claude Code stopped reading.")?;
                    continue;
                }
                if frame["type"] == "control_response" && frame["response"]["request_id"] == id {
                    if frame["response"]["subtype"] != "success" {
                        return Err("Claude Code refused the request.");
                    }
                    return Ok(frame["response"]["response"].clone());
                }
            }
        })
        .await
        .map_err(|_| (-32000, "Claude Code did not answer in time.".to_owned()))?;
        answer.map_err(|reason| (-32000, format!("{reason} ({subtype})")))
    }

    /// Its input closed, so it exits on its own; stopped if it has not soon.
    pub(super) async fn finish(mut self) {
        drop(self.stdin.take());
        if tokio::time::timeout(Duration::from_secs(2), self.tree.wait())
            .await
            .is_err()
        {
            self.tree.start_kill();
        }
    }
}

/// The commands `initialize` reported, by name without their slash.
pub(super) fn offers_command(initialized: &Value, name: &str) -> bool {
    initialized["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|command| command["name"].as_str())
        .any(|command| command.trim_start_matches('/') == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_found_with_or_without_its_slash() {
        let initialized = json!({"commands": [{"name": "config"}, {"name": "/import"}]});
        assert!(offers_command(&initialized, "import"));
        assert!(offers_command(&initialized, "config"));
        assert!(!offers_command(&initialized, "memory"));
        assert!(!offers_command(&json!({}), "import"));
    }
}
