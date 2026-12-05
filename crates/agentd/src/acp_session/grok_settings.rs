//! Grok Build's `config.toml` (`session.grokSettings.*`).
//!
//! The user file is `~/.grok/config.toml`, or `$GROK_HOME/config.toml`. The
//! project file is `.grok/config.toml` in the conversation's folder. A write
//! changes one key and leaves the rest of the file, including its comments
//! and order, as it was. The value is read back from the file afterwards.
//!
//! Grok Build 1.0.89 applies these keys from the user file when the agent
//! process starts. A project copy is stored and shown. `grok inspect --json`
//! reports compatibility through `externalCompat.cells` and does not echo
//! the keys.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use synchord_protocol::{
    AgentKind, GrokSettingKey, GrokSettingScope, GrokSettingSource, GrokSettings,
    GrokSettingsParams, GrokSettingsWrite, RpcClient, RpcRequest, SetGrokSettingParams,
};

use super::grok_toml;
use crate::ServerState;
use crate::session::SessionHandle;

const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

const TAKES_EFFECT: &str = "Read from the user config.toml when the Grok agent process starts. A running agent does not pick up a change. A project .grok/config.toml copy is stored and shown, and Grok Build 1.0.89 does not apply it.";

const NOTE: &str = "Grok Build 1.0.89 reads these keys from the user config.toml when the agent process starts. A running agent does not pick up a rewrite; the next agent process does. A copy in the project .grok/config.toml is stored and shown on this page, and that version does not apply it. Measured over ACP (grok agent stdio) in an isolated home, with no model: features.feedback stayed at the value from process start across a later session/new; a project-only compat.claude.skills = false left the Claude skill enabled; a user compat.claude.rules = false disabled the rule. grok inspect --json reports compatibility through externalCompat.cells (source config or default) and does not echo these keys. workflows.runtime, session.auto_compact_threshold_percent and session.load_envrc did not appear on that session/new log. Setting compat.codex.skills and compat.codex.hooks did not add inspect cells. Inspect also lists a sessions surface for Claude, Cursor and Codex that this page does not write.";

type Error = (i32, String);

struct Row {
    key: &'static str,
    kind: &'static str,
    description: &'static str,
    /// Empty when the guide states no default.
    default: &'static str,
    choices: &'static [&'static str],
}

/// A value this page knows how to write.
#[derive(Clone, Debug, PartialEq)]
enum Literal {
    Bool(bool),
    Int(i64),
    Str(String),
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

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_json::from_value(value).map_err(|error| (-32602, format!("invalid params: {error}")))
}

pub(crate) async fn workspace(
    state: &ServerState,
    session: &synchord_protocol::SessionId,
) -> Result<PathBuf, Error> {
    let live = match state.sessions.lock().await.get(session) {
        Some(SessionHandle::Acp(session)) => session.clone(),
        Some(_) => {
            return Err((
                -32602,
                "Grok Build's settings belong to a Grok Build conversation.".to_owned(),
            ));
        }
        None => {
            return Err((
                -32001,
                "Live conversation not found; open it first.".to_owned(),
            ));
        }
    };
    if live.agent().id != AgentKind::Grok {
        return Err((
            -32602,
            "Grok Build's settings belong to a Grok Build conversation.".to_owned(),
        ));
    }
    let snapshot = live.snapshot().await;
    Ok(PathBuf::from(snapshot.workspace_path.as_str()))
}

async fn dispatch(state: &ServerState, method: &str, params: Value) -> Result<Value, Error> {
    if method == "session.grokSettings.read" {
        let params: GrokSettingsParams = parse(params)?;
        let workspace = workspace(state, &params.session_id).await?;
        let settings = tokio::task::spawn_blocking(move || read_settings(Some(&workspace)))
            .await
            .map_err(|error| (-32603, error.to_string()))?
            .map_err(|reason| (-32000, reason))?;
        return serde_json::to_value(settings).map_err(|error| (-32603, error.to_string()));
    }
    let params: SetGrokSettingParams = parse(params)?;
    let workspace = workspace(state, &params.session_id).await?;
    let key = params.key.clone();
    let scope = params.scope;
    let written = tokio::task::spawn_blocking(move || {
        apply(
            Some(&workspace),
            &params.key,
            params.scope,
            params.value.as_ref(),
        )
    })
    .await
    .map_err(|error| (-32603, error.to_string()))?
    .map_err(|reason| (-32000, reason))?;
    serde_json::to_value(GrokSettingsWrite {
        settings: written.settings,
        key,
        scope,
        previous_effective: written.previous_effective,
        effective: written.effective,
        read_back: written.read_back,
    })
    .map_err(|error| (-32603, error.to_string()))
}

pub(crate) struct Applied {
    pub(crate) settings: GrokSettings,
    pub(crate) previous_effective: Option<Value>,
    pub(crate) effective: Option<Value>,
    pub(crate) read_back: Option<Value>,
}

/// One key written to one file: the user's, or the folder's when one is
/// named.
pub(crate) fn apply(
    workspace: Option<&Path>,
    key: &str,
    scope: GrokSettingScope,
    value: Option<&Value>,
) -> Result<Applied, String> {
    let entry = catalog()
        .into_iter()
        .find(|entry| entry.key == key)
        .ok_or_else(|| format!("{key} is not a Grok Build setting Synchord offers to change."))?;
    if !entry.scopes.contains(&scope) {
        return Err(format!("{key} cannot be set in that file."));
    }
    let literal = match value {
        Some(value) => Some(checked(&entry, value)?),
        None => None,
    };
    let path = config_path(scope, workspace)?;
    let before = read_settings(workspace)?;
    let previous_effective = before.values.get(key).cloned();
    let read_back = write_key(&path, key, literal)?;
    let settings = read_settings(workspace)?;
    let effective = settings.values.get(key).cloned();
    Ok(Applied {
        settings,
        previous_effective,
        effective,
        read_back,
    })
}

fn checked(entry: &GrokSettingKey, value: &Value) -> Result<Literal, String> {
    match entry.kind.as_str() {
        "boolean" => value
            .as_bool()
            .map(Literal::Bool)
            .ok_or_else(|| format!("{} takes a boolean.", entry.key)),
        "integer" => {
            let number = value
                .as_i64()
                .ok_or_else(|| format!("{} takes an integer from 0 to 100.", entry.key))?;
            if !(0..=100).contains(&number) {
                return Err(format!("{} takes an integer from 0 to 100.", entry.key));
            }
            Ok(Literal::Int(number))
        }
        "enum" => {
            if let Some(boolean) = value.as_bool() {
                let word = if boolean { "true" } else { "false" };
                if entry.choices.iter().any(|choice| choice == word) {
                    return Ok(Literal::Bool(boolean));
                }
            }
            let text = value.as_str().ok_or_else(|| choice_error(entry))?;
            if text == "true" && entry.choices.iter().any(|choice| choice == "true") {
                return Ok(Literal::Bool(true));
            }
            if text == "false" && entry.choices.iter().any(|choice| choice == "false") {
                return Ok(Literal::Bool(false));
            }
            if entry.choices.iter().any(|choice| choice == text) {
                return Ok(Literal::Str(text.to_owned()));
            }
            Err(choice_error(entry))
        }
        _ => Err(format!("{} cannot be written.", entry.key)),
    }
}

fn choice_error(entry: &GrokSettingKey) -> String {
    format!("{} takes one of {}.", entry.key, entry.choices.join(", "))
}

/// The user config, from `GROK_HOME` or the home directory's `.grok`.
pub(crate) fn user_config_path() -> Result<PathBuf, String> {
    let home = std::env::var_os("GROK_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|home| PathBuf::from(home).join(".grok"))
        })
        .filter(|home| home.is_absolute())
        .ok_or_else(|| "Grok Build's home is not available.".to_owned())?;
    Ok(home.join("config.toml"))
}

fn config_path(scope: GrokSettingScope, workspace: Option<&Path>) -> Result<PathBuf, String> {
    match scope {
        GrokSettingScope::User => user_config_path(),
        GrokSettingScope::Project => {
            let Some(workspace) = workspace else {
                return Err("Choose a project to change its own Grok Build settings.".to_owned());
            };
            if !workspace.is_absolute() {
                return Err("The conversation's folder is not an absolute path.".to_owned());
            }
            Ok(workspace.join(".grok").join("config.toml"))
        }
    }
}

/// The user file, and the folder's own file when a folder is named.
pub(crate) fn read_settings(workspace: Option<&Path>) -> Result<GrokSettings, String> {
    let user_path = user_config_path()?;
    let user_text = load_text(&user_path)?;
    let _ = grok_toml::parse_table(&user_text)
        .map_err(|error| format!("{} is not valid TOML: {error}", user_path.display()))?;
    let project = match workspace {
        Some(_) => {
            let project_path = config_path(GrokSettingScope::Project, workspace)?;
            let project_text = load_text(&project_path)?;
            let _ = grok_toml::parse_table(&project_text).map_err(|error| {
                format!("{} is not valid TOML: {error}", project_path.display())
            })?;
            Some((project_text, project_path))
        }
        None => None,
    };
    Ok(assemble(
        &user_text,
        &user_path,
        project
            .as_ref()
            .map(|(text, path)| (text.as_str(), path.as_path())),
    ))
}

fn assemble(user_text: &str, user_path: &Path, project: Option<(&str, &Path)>) -> GrokSettings {
    let keys = catalog();
    let user_values = file_values(user_text);
    let mut values = BTreeMap::new();
    for key in &keys {
        if let Some(value) = applied_value(key, &user_values) {
            values.insert(key.key.clone(), value);
        }
    }
    let mut sources = vec![GrokSettingSource {
        scope: "user".to_owned(),
        path: user_path.display().to_string(),
        applied: true,
        values: user_values,
    }];
    if let Some((project_text, project_path)) = project {
        sources.push(GrokSettingSource {
            scope: "project".to_owned(),
            path: project_path.display().to_string(),
            applied: false,
            values: file_values(project_text),
        });
    }
    GrokSettings {
        keys,
        values,
        sources,
        note: NOTE.to_owned(),
    }
}

fn applied_value(key: &GrokSettingKey, user: &BTreeMap<String, Value>) -> Option<Value> {
    if let Some(value) = user.get(&key.key)
        && accepts(key, value)
    {
        return Some(value.clone());
    }
    key.default_value.clone()
}

fn accepts(key: &GrokSettingKey, value: &Value) -> bool {
    match key.kind.as_str() {
        "boolean" => value.as_bool().is_some(),
        "integer" => value.as_i64().is_some(),
        "enum" => match value {
            Value::Bool(boolean) => {
                let word = if *boolean { "true" } else { "false" };
                key.choices.iter().any(|choice| choice == word)
            }
            Value::String(text) => key.choices.iter().any(|choice| choice == text),
            _ => false,
        },
        _ => false,
    }
}

fn file_values(text: &str) -> BTreeMap<String, Value> {
    let Ok(table) = grok_toml::parse_table(text) else {
        return BTreeMap::new();
    };
    let mut values = BTreeMap::new();
    for row in ROWS {
        let segments: Vec<&str> = row.key.split('.').collect();
        let Some(raw) = grok_toml::get_path(&table, &segments) else {
            continue;
        };
        let value = toml_scalar_json(raw).unwrap_or_else(|| Value::String(raw.to_string()));
        values.insert(row.key.to_owned(), value);
    }
    values
}

fn toml_scalar_json(value: &toml::Value) -> Option<Value> {
    match value {
        toml::Value::Boolean(b) => Some(Value::Bool(*b)),
        toml::Value::Integer(n) => Some(Value::Number((*n).into())),
        toml::Value::String(s) => Some(Value::String(s.clone())),
        _ => None,
    }
}

fn load_text(path: &Path) -> Result<String, String> {
    Ok(grok_toml::read_config_file(path, MAX_CONFIG_BYTES)?.unwrap_or_default())
}

/// Write one key, then read the file back. `None` removes it.
fn write_key(path: &Path, key: &str, value: Option<Literal>) -> Result<Option<Value>, String> {
    crate::settings_files::editing(path, || write_key_now(path, key, value))
}

fn write_key_now(path: &Path, key: &str, value: Option<Literal>) -> Result<Option<Value>, String> {
    let original = load_text(path)?;
    let edited = edit(&original, key, value.as_ref())?;
    let segments: Vec<&str> = key.split('.').collect();
    let expected = value.as_ref().map(literal_json);
    let verified_table =
        grok_toml::write_verified_config(path, &original, &edited, MAX_CONFIG_BYTES, |table| {
            let found = grok_toml::get_path(table, &segments).and_then(toml_scalar_json);
            match &expected {
                None => {
                    if found.is_some() {
                        return Err(format!("{key} is still in {}.", path.display()));
                    }
                    Ok(())
                }
                Some(want) => {
                    let back = found.ok_or_else(|| {
                        format!("{key} was not found in {} after writing.", path.display())
                    })?;
                    if &back != want {
                        return Err(format!(
                            "{key} in {} reads back as {back}, not {want}.",
                            path.display()
                        ));
                    }
                    Ok(())
                }
            }
        })?;
    match &expected {
        None => Ok(None),
        Some(_) => Ok(grok_toml::get_path(&verified_table, &segments).and_then(toml_scalar_json)),
    }
}

fn literal_json(literal: &Literal) -> Value {
    match literal {
        Literal::Bool(value) => Value::Bool(*value),
        Literal::Int(value) => Value::Number((*value).into()),
        Literal::Str(value) => Value::String(value.clone()),
    }
}

fn format_literal(literal: &Literal) -> Result<String, String> {
    match literal {
        Literal::Bool(true) => Ok("true".to_owned()),
        Literal::Bool(false) => Ok("false".to_owned()),
        Literal::Int(value) => Ok(value.to_string()),
        Literal::Str(value) => grok_toml::format_basic_string(value),
    }
}

fn edit(text: &str, target: &str, value: Option<&Literal>) -> Result<String, String> {
    let segments: Vec<&str> = target.split('.').collect();
    match value {
        None => grok_toml::remove_key(text, &segments),
        Some(literal) => {
            let formatted = format_literal(literal)?;
            grok_toml::set_scalar(text, &segments, &formatted)
        }
    }
}

fn catalog() -> Vec<GrokSettingKey> {
    let scopes = vec![GrokSettingScope::User, GrokSettingScope::Project];
    ROWS.iter()
        .map(|row| GrokSettingKey {
            key: row.key.to_owned(),
            kind: row.kind.to_owned(),
            description: row.description.to_owned(),
            default_value: row_default(row),
            choices: row
                .choices
                .iter()
                .map(|choice| (*choice).to_owned())
                .collect(),
            scopes: scopes.clone(),
            takes_effect: TAKES_EFFECT.to_owned(),
            project_applies: false,
        })
        .collect()
}

fn row_default(row: &Row) -> Option<Value> {
    if row.default.is_empty() {
        return None;
    }
    match row.kind {
        "boolean" => match row.default {
            "true" => Some(Value::Bool(true)),
            "false" => Some(Value::Bool(false)),
            _ => None,
        },
        "integer" => row.default.parse::<i64>().ok().map(|number| json!(number)),
        "enum" => Some(Value::String(row.default.to_owned())),
        _ => None,
    }
}

const ROWS: &[Row] = &[
    Row {
        key: "compat.claude.agents",
        kind: "boolean",
        description: "Read Claude Code's CLAUDE.md agent files.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "compat.claude.hooks",
        kind: "boolean",
        description: "Read Claude Code's hooks.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "compat.claude.mcps",
        kind: "boolean",
        description: "Read Claude Code's MCP configuration.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "compat.claude.rules",
        kind: "boolean",
        description: "Read Claude Code's rules.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "compat.claude.skills",
        kind: "boolean",
        description: "Read Claude Code's skills.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "compat.codex.hooks",
        kind: "boolean",
        description: "Read Codex hooks when they are present.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "compat.codex.skills",
        kind: "boolean",
        description: "Read Codex skill directories when they are present.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "compat.cursor.agents",
        kind: "boolean",
        description: "Read agent definitions from Cursor.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "compat.cursor.hooks",
        kind: "boolean",
        description: "Read Cursor hooks.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "compat.cursor.mcps",
        kind: "boolean",
        description: "Read Cursor mcp.json.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "compat.cursor.rules",
        kind: "boolean",
        description: "Read Cursor rules in .cursor/rules/.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "compat.cursor.skills",
        kind: "boolean",
        description: "Read Cursor skill directories.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "session.auto_compact_threshold_percent",
        kind: "integer",
        description: "Auto-compact when context usage reaches this percent of the window (0–100).",
        default: "85",
        choices: &[],
    },
    Row {
        key: "session.load_envrc",
        kind: "boolean",
        description: "Inject .envrc variables into bash.",
        default: "",
        choices: &[],
    },
    Row {
        key: "workflows.runtime",
        kind: "enum",
        description: "Runtime for workflow scripts and Execute cells on the daemon route. The guide says it is read at launch.",
        default: "deno",
        choices: &["node", "deno"],
    },
    Row {
        key: "features.active_agent_messages",
        kind: "boolean",
        description: "On the shell route, the agent can send follow-ups to its own active subagents.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.ask_answer_rows",
        kind: "boolean",
        description: "Draw answers to the agent's questions as the person's own rows.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.ask_local_reads",
        kind: "boolean",
        description: "On the daemon route, in Ask mode, run local read-only tools such as stat, find and du with no card.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.ask_user_question",
        kind: "boolean",
        description: "Enable ask_user_question.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.auto_review_protected_paths",
        kind: "boolean",
        description: "In Auto mode, a shell write to a protected path that may be reviewed goes to review instead of always showing its card.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.auto_title_border",
        kind: "boolean",
        description: "On the daemon route, show the session's generated title on the prompt's top border.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.auto_wake",
        kind: "boolean",
        description: "Enable auto_wake.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.backend_tools",
        kind: "boolean",
        description: "Enable backend_tools.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.campaigns",
        kind: "boolean",
        description: "Enable remote campaign patches.",
        default: "",
        choices: &[],
    },
    Row {
        key: "features.cancel_rewind",
        kind: "boolean",
        description: "Enable cancel_rewind.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.cloud_agents",
        kind: "boolean",
        description: "Cloud agents and cloud workspaces. Off refuses sending this checkout or a session to one.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.compaction_detail",
        kind: "enum",
        description: "Verbatim detail level for segments compaction.",
        default: "",
        choices: &["none", "minimal", "balanced", "verbose"],
    },
    Row {
        key: "features.compaction_mode",
        kind: "enum",
        description: "Compaction strategy.",
        default: "",
        choices: &["summary", "transcript", "segments"],
    },
    Row {
        key: "features.compaction_verbatim_input",
        kind: "boolean",
        description: "Enable compaction_verbatim_input.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.cursor_marketplace",
        kind: "boolean",
        description: "Offer Cursor's plugin catalog in the plugin marketplace.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.cursor_relay_login",
        kind: "boolean",
        description: "On the daemon route, a signed-in leader with no auth provider command can serve the relay as the linked account.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.daemon_feedback_drafts",
        kind: "boolean",
        description: "On the daemon route, the background service keeps feedback drafts.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.dashboard_workspace_mode",
        kind: "boolean",
        description: "Workspace mode for the v2 dashboard. Read at launch.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.dock",
        kind: "boolean",
        description: "Enable dock.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.fail_silent_opens",
        kind: "boolean",
        description: "After a long daemon session-load call runs out, later daemon calls that load awaits fail at once.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.feedback",
        kind: "boolean",
        description: "Enable feedback.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.feedback_trace_card",
        kind: "boolean",
        description: "Show a trace-upload consent question after feedback.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.file_acceleration",
        kind: "boolean",
        description: "Hand local sessions' file systems to a file accelerator when the build installs one.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.history_tree",
        kind: "boolean",
        description: "On the daemon route, offer a session history tree.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.idle_root_unload",
        kind: "boolean",
        description: "On the daemon route, unload a root session no window has open once it has sat idle for a minute.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.image_gen",
        kind: "boolean",
        description: "Enable image generation.",
        default: "",
        choices: &[],
    },
    Row {
        key: "features.inline_code_copy",
        kind: "boolean",
        description: "On the daemon route, let a copy of inline code include backticks.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.inline_turn_status",
        kind: "boolean",
        description: "On the daemon route, let the turn status row sit under the transcript's last row.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.leader_read_close",
        kind: "boolean",
        description: "On the daemon route, a window closes a session it loaded only to read once the read ends.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.link_url_hiding",
        kind: "boolean",
        description: "Let the interface hide a markdown link's URL during its rollout.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.load_rows_from_parent",
        kind: "boolean",
        description: "On the daemon route, draw each subagent row from the session's own history.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.lsp_tools",
        kind: "boolean",
        description: "Enable lsp tools.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.managed_config",
        kind: "boolean",
        description: "Fetch managed config and requirements from the deployment.",
        default: "",
        choices: &[],
    },
    Row {
        key: "features.mcp_auto_restart",
        kind: "boolean",
        description: "Auto-restart stdio MCP servers after a transport failure.",
        default: "",
        choices: &[],
    },
    Row {
        key: "features.mcp_liveness_watchers",
        kind: "boolean",
        description: "Poll MCP transports and push server status updates.",
        default: "",
        choices: &[],
    },
    Row {
        key: "features.mcp_push_server_status",
        kind: "boolean",
        description: "The pager subscribes to MCP server status push.",
        default: "",
        choices: &[],
    },
    Row {
        key: "features.mcp_recursive_config_watch",
        kind: "boolean",
        description: "Watch the working directory and its .grok directory for project MCP config edits.",
        default: "",
        choices: &[],
    },
    Row {
        key: "features.model_list_refresh",
        kind: "boolean",
        description: "On the daemon route, read a signed-in session's model list again about once a minute.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.non_git_warning",
        kind: "boolean",
        description: "Show a blocking warning when Grok starts outside a Git repository.",
        default: "",
        choices: &[],
    },
    Row {
        key: "features.overdue_reattach",
        kind: "boolean",
        description: "On the daemon route, keep reattaching for up to 10 minutes when a session's journal stops answering.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.paged_full_load",
        kind: "boolean",
        description: "A load that would replay every turn fetches the session page by page.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.pending_steer",
        kind: "boolean",
        description: "On the daemon route, a message sent while a turn runs shows as pending until the agent reads it.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.proc_protection",
        kind: "boolean",
        description: "On Linux, keep other processes of this user out of Grok's /proc files.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.remember_mode",
        kind: "boolean",
        description: "Remember the last permission mode across sessions. Read from the user config only.",
        default: "",
        choices: &[],
    },
    Row {
        key: "features.remote_fetch",
        kind: "boolean",
        description: "Fetch the remote model catalog and assets.",
        default: "",
        choices: &[],
    },
    Row {
        key: "features.request_compression",
        kind: "boolean",
        description: "Compress large request bodies sent to servers known to decode them.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.resume_pagination",
        kind: "boolean",
        description: "Open a resumed session at its newest turns and load earlier ones when scrolling up.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.resume_refusals",
        kind: "boolean",
        description: "A load refused because another window holds the session names that window's pid.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.send_feedback_tool",
        kind: "boolean",
        description: "On the daemon route, offer the send_feedback tool while feedback is on.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.session_recap",
        kind: "boolean",
        description: "Enable session recap.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.session_search",
        kind: "boolean",
        description: "Enable session search.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.shared_daemon",
        kind: "boolean",
        description: "On the daemon route, windows join the leader and share its daemon. Read at launch.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.sign_in_chooser",
        kind: "boolean",
        description: "Whether signing in shows the chooser of Cursor, Grok and a pasted key. Read at launch.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.slow_link_paint_floor",
        kind: "boolean",
        description: "Over SSH and on Windows, keep a 50 ms paint floor. Read at launch.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.subagent_bundle",
        kind: "boolean",
        description: "Load the daemon route's built-in skills from the versioned skill bundle. Read at launch.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.subagent_model_inheritance",
        kind: "boolean",
        description: "Hide the subagent model argument when every model on offer is an xAI model. Read when a session starts.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.subagent_worktree_snapshot",
        kind: "boolean",
        description: "Enable subagent worktree snapshots.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.support_permission",
        kind: "boolean",
        description: "Allow the agent to ask permission for tool executions.",
        default: "",
        choices: &[],
    },
    Row {
        key: "features.telemetry",
        kind: "enum",
        description: "Product telemetry mode.",
        default: "",
        choices: &["true", "false", "session_metrics", "off"],
    },
    Row {
        key: "features.terminal_theme",
        kind: "boolean",
        description: "Reveal the terminal-native color theme during its rollout.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.title_refresh",
        kind: "boolean",
        description: "Refresh the automatic title early in a session.",
        default: "",
        choices: &[],
    },
    Row {
        key: "features.turn_summary",
        kind: "boolean",
        description: "Enable turn summary.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.two_pass_compaction",
        kind: "boolean",
        description: "Enable two-pass compaction.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.unified_session_import",
        kind: "boolean",
        description: "Native resume opens a session from the unified build as a native copy.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.unify_ask",
        kind: "boolean",
        description: "On the daemon route, after sign-in, say where an account that has not unified stands.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.video_gen",
        kind: "boolean",
        description: "Enable video tools.",
        default: "",
        choices: &[],
    },
    Row {
        key: "features.voice_mode",
        kind: "boolean",
        description: "Enable voice mode.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.web_fetch",
        kind: "boolean",
        description: "Enable web fetch.",
        default: "false",
        choices: &[],
    },
    Row {
        key: "features.workflow_conversion",
        kind: "boolean",
        description: "On the daemon route, running a legacy workflow by name asks to convert it to JavaScript.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.workspace_dashboard",
        kind: "boolean",
        description: "Use the v2 workspace dashboard. Read at launch.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.worktree_inherits_main_approvals",
        kind: "boolean",
        description: "A worktree also uses its main checkout's saved always-allow answers.",
        default: "true",
        choices: &[],
    },
    Row {
        key: "features.write_file",
        kind: "boolean",
        description: "Enable the write_file tool.",
        default: "true",
        choices: &[],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_keeps_comments_and_order_and_reads_back() {
        let original = "\
# keep me
theme = \"dark\" # stay

[compat.claude]
# scan skills
skills = true
rules = true

[features]
feedback = false # stay
telemetry = \"off\"

[session]
# later
load_envrc = false
";
        let edited = edit(
            original,
            "compat.claude.skills",
            Some(&Literal::Bool(false)),
        )
        .unwrap();
        let edited = edit(&edited, "features.feedback", Some(&Literal::Bool(true))).unwrap();
        let edited = edit(&edited, "features.telemetry", None).unwrap();
        let edited = edit(
            &edited,
            "session.auto_compact_threshold_percent",
            Some(&Literal::Int(70)),
        )
        .unwrap();
        let edited = edit(
            &edited,
            "workflows.runtime",
            Some(&Literal::Str("node".to_owned())),
        )
        .unwrap();
        assert_eq!(
            edited,
            "\
# keep me
theme = \"dark\" # stay

[compat.claude]
# scan skills
skills = false
rules = true

[features]
feedback = true # stay

[session]
# later
load_envrc = false
auto_compact_threshold_percent = 70

[workflows]
runtime = \"node\"
"
        );
        let values = file_values(&edited);
        assert_eq!(values["compat.claude.skills"], json!(false));
        assert_eq!(values["features.feedback"], json!(true));
        assert!(!values.contains_key("features.telemetry"));
        assert_eq!(values["session.auto_compact_threshold_percent"], json!(70));
        assert_eq!(values["workflows.runtime"], json!("node"));
    }

    #[test]
    fn a_project_copy_is_shown_and_does_not_change_what_applies() {
        let user = "[compat.claude]\nrules = false\n";
        let project = "[compat.claude]\nskills = false\nrules = true\n";
        let settings = assemble(
            user,
            Path::new("/home/person/.grok/config.toml"),
            Some((project, Path::new("/work/.grok/config.toml"))),
        );
        assert_eq!(settings.values["compat.claude.rules"], json!(false));
        assert_eq!(settings.values["compat.claude.skills"], json!(true));
        assert!(settings.sources[0].applied);
        assert!(!settings.sources[1].applied);
        assert_eq!(
            settings.sources[1].values["compat.claude.skills"],
            json!(false)
        );
        assert!(settings.note.contains("externalCompat"));
        assert!(settings.keys.iter().all(|key| !key.project_applies));
        assert!(settings
            .keys
            .iter()
            .any(|key| key.key == "features.feedback" && key.default_value == Some(json!(true))));
    }

    #[test]
    fn an_inline_table_is_left_unchanged() {
        let original = "features = { feedback = false }\n";
        let error = edit(original, "features.feedback", Some(&Literal::Bool(true))).unwrap_err();
        assert!(error.contains("inline table"), "{error}");
    }

    #[test]
    fn a_crlf_file_keeps_its_endings() {
        let original = "[features]\r\nfeedback = false\r\n";
        let edited = edit(original, "features.feedback", Some(&Literal::Bool(true))).unwrap();
        assert_eq!(edited, "[features]\r\nfeedback = true\r\n");
    }

    #[test]
    fn the_file_on_disk_reads_back_the_written_value() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        std::fs::write(&path, "# note\n[features]\nfeedback = false # stay\n").unwrap();
        let back = write_key(&path, "features.feedback", Some(Literal::Bool(true))).unwrap();
        assert_eq!(back, Some(json!(true)));
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "# note\n[features]\nfeedback = true # stay\n");
        assert_eq!(write_key(&path, "features.feedback", None).unwrap(), None);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# note\n[features]\n"
        );
    }

    #[test]
    fn a_bad_value_is_refused() {
        let entry = catalog()
            .into_iter()
            .find(|key| key.key == "session.auto_compact_threshold_percent")
            .unwrap();
        assert!(checked(&entry, &json!(101)).is_err());
        assert!(checked(&entry, &json!(true)).is_err());
        assert_eq!(checked(&entry, &json!(70)).unwrap(), Literal::Int(70));
        let runtime = catalog()
            .into_iter()
            .find(|key| key.key == "workflows.runtime")
            .unwrap();
        assert!(checked(&runtime, &json!("nope")).is_err());
        let telemetry = catalog()
            .into_iter()
            .find(|key| key.key == "features.telemetry")
            .unwrap();
        assert_eq!(
            checked(&telemetry, &json!(false)).unwrap(),
            Literal::Bool(false)
        );
        assert_eq!(
            checked(&telemetry, &json!("off")).unwrap(),
            Literal::Str("off".to_owned())
        );
    }

    #[test]
    fn dotted_keys_and_array_tables_stay_valid_toml_and_symlinks_are_refused() {
        let dotted = "# header\nfeatures.telemetry = \"off\"\ncompat.claude.rules = false\n";
        let edited = edit(dotted, "features.feedback", Some(&Literal::Bool(true))).unwrap();
        let edited = edit(&edited, "compat.claude.skills", Some(&Literal::Bool(false))).unwrap();
        assert!(grok_toml::parse_table(&edited).is_ok(), "{edited}");
        let values = file_values(&edited);
        assert_eq!(values["features.telemetry"], json!("off"));
        assert_eq!(values["features.feedback"], json!(true));
        assert_eq!(values["compat.claude.rules"], json!(false));
        assert_eq!(values["compat.claude.skills"], json!(false));

        let with_aot = "[features]\nfeedback = false\n\n[[permission.rules]]\naction = \"deny\"\ntool = \"bash\"\n";
        let edited_aot = edit(
            with_aot,
            "features.telemetry",
            Some(&Literal::Str("off".into())),
        )
        .unwrap();
        let parsed = grok_toml::parse_table(&edited_aot).unwrap();
        assert_eq!(
            grok_toml::get_path(&parsed, &["features", "telemetry"]).and_then(toml::Value::as_str),
            Some("off")
        );
        assert!(parsed["permission"]["rules"].is_array());

        let root = tempfile::tempdir().unwrap();
        let bad = root.path().join("bad.toml");
        std::fs::write(&bad, "[features\nfeedback = true\n").unwrap();
        assert!(write_key(&bad, "features.feedback", Some(Literal::Bool(false))).is_err());

        #[cfg(unix)]
        {
            let target = root.path().join("real.toml");
            let link = root.path().join("link.toml");
            std::fs::write(&target, "[features]\nfeedback = false\n").unwrap();
            std::os::unix::fs::symlink(&target, &link).unwrap();
            let err = write_key(&link, "features.feedback", Some(Literal::Bool(true))).unwrap_err();
            assert!(err.contains("link"), "{err}");
            assert!(
                std::fs::symlink_metadata(&link)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert_eq!(
                std::fs::read_to_string(&target).unwrap(),
                "[features]\nfeedback = false\n"
            );
        }
    }
}
