//! `agent.*`: an Agent's own settings for the settings window's page of that
//! Agent, read and changed with none of its conversations open. Each method is
//! the twin of a `session.*` method a conversation's dialog uses, answers as
//! that twin does, and leaves the twin as it was.
//!
//! What the twin asked the conversation for comes from elsewhere:
//! - the folder, from `workspacePath`, written as this service writes paths;
//! - files and one-off CLI commands, exactly as the twin runs them;
//! - the Agent's own process, as a short-lived one no conversation list shows
//!   and that keeps no conversation record: Claude Code in print mode without
//!   a prompt or session persistence (`claude`), Codex's shared app-server
//!   held for one call or an app-server of the call's own (`codex`), `grok
//!   agent stdio` without a session (`grok`), and `muse serve` as Muse Code's
//!   settings already used (`muse`).
//!
//! Grok Build's memory notes are the one thing left to a conversation: it
//! lists them only for one of its sessions, and making a session would leave
//! one behind (`memory`).
//!
//! `agent.commands` is the twin of a conversation's snapshot rather than of
//! a method: the commands it lists, which name the pages above (`commands`).
mod claude;
mod claude_probe;
mod codex;
mod commands;
mod grok;
mod memory;
mod muse;

use std::path::Path;
use std::sync::Arc;

use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use synchord_protocol::{AgentKind, AgentPath, RpcClient, RpcRequest};

use crate::ServerState;

type Error = (i32, String);

/// Every method served here, each named as its `session.*` twin with `agent.`
/// in place of `session.`.
const METHODS: &[&str] = &[
    "agent.claudeSettings.read",
    "agent.claudeSettings.set",
    "agent.grokSettings.read",
    "agent.grokSettings.set",
    "agent.museSettings.read",
    "agent.museSettings.set",
    "agent.museSettings.setKey",
    "agent.memoryFiles.read",
    "agent.memoryFiles.readFile",
    "agent.memoryFiles.writeFile",
    "agent.memoryFiles.setAutoMemory",
    "agent.experimentalFeatures.read",
    "agent.experimentalFeatures.set",
    "agent.memories.read",
    "agent.memories.enable",
    "agent.memories.update",
    "agent.memories.reset",
    "agent.privacy.read",
    "agent.privacy.set",
    "agent.claudeImport.preview",
    "agent.claudeImport.run",
    "agent.import.detect",
    "agent.import.run",
    "agent.grokImport.preview",
    "agent.grokImport.run",
    "agent.museImport.preview",
    "agent.museImport.run",
    "agent.museMaintenance.read",
    "agent.commands",
];

pub(crate) fn serves(method: &str) -> bool {
    METHODS.contains(&method)
}

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &Arc<ServerState>,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    match dispatch(state, &request.method, request.params).await {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err((code, message)) => client.respond_error(request.id, code, message).await?,
    }
    Ok(true)
}

async fn dispatch(state: &ServerState, method: &str, params: Value) -> Result<Value, Error> {
    match method {
        "agent.claudeSettings.read" => value(claude::read_settings(parse(params)?).await?),
        "agent.claudeSettings.set" => value(claude::set_setting(parse(params)?).await?),
        "agent.grokSettings.read" => value(grok::read_settings(parse(params)?).await?),
        "agent.grokSettings.set" => value(grok::set_setting(parse(params)?).await?),
        "agent.museSettings.read" => value(muse::read_settings().await?),
        "agent.museSettings.setKey" => value(muse::set_key(parse(params)?).await?),
        "agent.museSettings.set" => value(muse::set_contributor_mode(parse(params)?).await?),
        "agent.memoryFiles.read" => value(memory::read(parse(params)?).await?),
        "agent.memoryFiles.readFile" => value(memory::read_file(parse(params)?)?),
        "agent.memoryFiles.writeFile" => value(memory::write_file(parse(params)?)?),
        "agent.memoryFiles.setAutoMemory" => value(memory::set_auto_memory(parse(params)?).await?),
        "agent.experimentalFeatures.read" => value(codex::features(parse(params)?).await?),
        "agent.experimentalFeatures.set" => {
            value(codex::set_features(state, parse(params)?).await?)
        }
        "agent.memories.read" => value(codex::memories(parse(params)?).await?),
        "agent.memories.enable" => value(codex::enable_memories(state, parse(params)?).await?),
        "agent.memories.update" => value(codex::update_memories(state, parse(params)?).await?),
        "agent.memories.reset" => value(codex::reset_memories(state, parse(params)?).await?),
        "agent.privacy.read" => value(grok::privacy(parse(params)?).await?),
        "agent.privacy.set" => value(grok::set_privacy(parse(params)?).await?),
        "agent.claudeImport.preview" => value(claude::import_preview(parse(params)?).await?),
        "agent.claudeImport.run" => value(claude::import_run(parse(params)?).await?),
        "agent.import.detect" => value(codex::import_detect(parse(params)?).await?),
        "agent.import.run" => value(codex::import_run(parse(params)?).await?),
        "agent.grokImport.preview" => value(grok::import_preview().await?),
        "agent.grokImport.run" => value(grok::import_run(parse(params)?).await?),
        "agent.museImport.preview" => value(muse::import_preview(parse(params)?)?),
        "agent.museImport.run" => value(muse::import_run(parse(params)?)?),
        "agent.museMaintenance.read" => value(muse::health(parse(params)?).await?),
        "agent.commands" => value(commands::read(parse(params)?).await?),
        _ => Err((-32601, format!("Unknown method {method}"))),
    }
}

fn parse<T: DeserializeOwned>(params: Value) -> Result<T, Error> {
    // A method without parameters may be sent none at all.
    let params = if params.is_null() {
        Value::Object(Default::default())
    } else {
        params
    };
    serde_json::from_value(params).map_err(|error| (-32602, format!("invalid params: {error}")))
}

fn value<T: Serialize>(result: T) -> Result<Value, Error> {
    serde_json::to_value(result).map_err(|error| (-32603, error.to_string()))
}

/// The folder a per-project setting names, which this service can see.
fn folder(path: &AgentPath) -> Result<&Path, Error> {
    // A full path as this side writes one: `AgentPath` refuses any other.
    let folder = Path::new(path.as_str());
    if !folder.is_dir() {
        return Err((
            -32602,
            format!("{} is not a folder this side can see.", path.as_str()),
        ));
    }
    Ok(folder)
}

/// A method kept by one Agent alone, asked of another.
fn only(agent: AgentKind, owner: AgentKind, what: &str) -> Result<(), Error> {
    if agent == owner {
        Ok(())
    } else {
        Err((-32602, format!("{what} are not offered for this Agent.")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_method_is_dispatched_and_named_as_its_session_twin() {
        let source = include_str!("agent_page.rs");
        let body = &source[source.find("async fn dispatch").unwrap()..];
        for method in METHODS {
            assert!(body.contains(&format!("\"{method}\" =>")), "{method}");
            assert!(method.starts_with("agent."), "{method}");
        }
        assert!(serves("agent.claudeSettings.read"));
        // The twins stay where they were.
        assert!(!serves("session.claudeSettings.read"));
        assert!(!serves("agent.settings.read"));
    }

    #[test]
    fn a_project_folder_is_a_full_path_to_a_folder() {
        let root = tempfile::tempdir().unwrap();
        let here = AgentPath::new(root.path().to_string_lossy().into_owned()).unwrap();
        assert_eq!(folder(&here).unwrap(), root.path());
        let gone = AgentPath::new(root.path().join("gone").to_string_lossy().into_owned()).unwrap();
        assert!(folder(&gone).unwrap_err().1.contains("not a folder"));
        let file = root.path().join("file");
        std::fs::write(&file, "").unwrap();
        let file = AgentPath::new(file.to_string_lossy().into_owned()).unwrap();
        assert!(folder(&file).is_err());
        assert!(only(AgentKind::Codex, AgentKind::Codex, "Memory controls").is_ok());
        assert_eq!(
            only(AgentKind::Claude, AgentKind::Codex, "Memory controls")
                .unwrap_err()
                .1,
            "Memory controls are not offered for this Agent."
        );
    }

    #[test]
    fn no_parameters_parse_as_empty_ones() {
        let parsed: synchord_protocol::AgentGrokSettingsParams = parse(Value::Null).unwrap();
        assert_eq!(parsed.workspace_path, None);
    }
}
