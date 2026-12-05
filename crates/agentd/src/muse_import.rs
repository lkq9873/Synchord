//! Bringing Claude Code's or Codex's configuration into Muse Code
//! (`session.museImport.preview`, then `session.museImport.run`), as
//! Grok Build's and Claude Code's imports are shaped.
//!
//! Muse Code 1.4.24 has no import command or MSP method, and it copies
//! nothing itself (measured in an isolated home with sample Claude Code
//! and Codex homes planted: `muse mcp list` stayed empty and no
//! `settings.json` appeared). What it does read live -- the other
//! Agents' instruction files, as foreign sources -- needs no copy, and
//! a copy would freeze it: once Muse Code has an `AGENTS.md` of its
//! own it reads that alone, so Synchord names those files and leaves
//! them where they live. Synchord translates only what has a Muse
//! home of its own: MCP servers into Muse's `settings.json`
//! (`mcpServers`, in the shape Muse itself writes). Another vendor's
//! model id and settings with no Muse counterpart are named as
//! skipped, never translated into something else.
//!
//! Safety, from the review's round-8 F5/F8 findings on Grok's import:
//! every source is parsed whole before anything is planned -- a file
//! that does not parse refuses the import outright, nothing partial is
//! written; the merged settings are serialized and parsed again before
//! they are written and read back after; the preview names every item
//! and counts any it leaves unlisted; a linked target is written
//! through to the file it names, and a link whose target is gone is
//! refused by name.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};
use synchord_protocol::{
    MuseImportItem, MuseImportParams, MuseImportPreview, MuseImportRun, MuseImportSource,
    RpcClient, RpcRequest, RunMuseImportParams,
};

use crate::ServerState;
use crate::session::SessionHandle;

pub(crate) const CONFIRM: &str = "Confirm this before Muse Code's files are changed.";
const EMPTY: &str = "No importable agent config found.";
const ITEMS_LISTED: usize = 64;
const MAX_FILE: u64 = 1024 * 1024;
const NOTE: &str = "Muse Code has no import of its own and copies none of this itself: Synchord writes Muse Code's own settings.json MCP servers. Servers already in Muse Code's settings are left exactly as they are. Muse Code already reads the other Agents' instruction files as they stand, so those are not copied. Other Agents' model choices and settings with no Muse Code counterpart are skipped by name. Muse Code reads the copied servers when its next process starts.";

type Error = (i32, String);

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

async fn dispatch(state: &ServerState, method: &str, params: Value) -> Result<Value, Error> {
    if method == "session.museImport.preview" {
        let params: MuseImportParams = parse(params)?;
        live(state, &params.session_id).await?;
        let plan = plan(params.source)?;
        return value(preview(&plan));
    }
    let params: RunMuseImportParams = parse(params)?;
    if !params.confirmed {
        return Err((-32000, CONFIRM.to_owned()));
    }
    live(state, &params.session_id).await?;
    let plan = plan(params.source)?;
    value(run(&plan)?)
}

fn value<T: serde::Serialize>(result: T) -> Result<Value, Error> {
    serde_json::to_value(result).map_err(|error| (-32603, error.to_string()))
}

async fn live(state: &ServerState, session: &synchord_protocol::SessionId) -> Result<(), Error> {
    match state.sessions.lock().await.get(session) {
        Some(SessionHandle::MuseMsp(_)) => Ok(()),
        Some(_) => Err((
            -32602,
            "Importing into Muse Code belongs to a Muse Code conversation.".to_owned(),
        )),
        None => Err((
            -32001,
            "Live conversation not found; open it first.".to_owned(),
        )),
    }
}

fn home() -> Result<PathBuf, Error> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or((
            -32000,
            "The person's home folder could not be found.".to_owned(),
        ))
}

fn muse_dir() -> Result<PathBuf, Error> {
    crate::muse_memory::config_home().ok_or((
        -32000,
        "Muse Code's configuration folder could not be found.".to_owned(),
    ))
}

/// One MCP server in Muse's own spelling, ready for its `settings.json`.
struct Server {
    name: String,
    body: Value,
}

/// What one source offers, parsed whole.
#[derive(Default)]
struct Collected {
    servers: Vec<Server>,
    instructions: Option<String>,
    skipped: Vec<String>,
}

/// The plan both steps share: what would be (and then is) written.
pub(crate) struct Plan {
    source: MuseImportSource,
    add_servers: Vec<Server>,
    /// Server names already Muse's, left as they are.
    present_servers: Vec<String>,
    write_agents: Option<String>,
    /// Whether the source offered instructions at all.
    instructions_offered: bool,
    agents_present: bool,
    skipped: Vec<String>,
    existing_settings: Map<String, Value>,
}

/// Everything the plan leaves alone, named.
fn plan_skipped(plan: &Plan) -> Vec<String> {
    let mut skipped = plan.skipped.clone();
    for name in &plan.present_servers {
        skipped.push(format!(
            "MCP server {name} is already in Muse Code's settings and was left as it is."
        ));
    }
    if plan.agents_present && plan.instructions_offered && plan.write_agents.is_none() {
        skipped.push(
            "Muse Code already has its user AGENTS.md; the imported instructions were not copied over it.".to_owned(),
        );
    }
    skipped
}

pub(crate) fn plan(source: MuseImportSource) -> Result<Plan, Error> {
    let collected = collect(source)?;
    let settings_path = muse_dir()?.join("settings.json");
    let existing_settings = match read_file(&settings_path)? {
        Some(text) => {
            let value: Value = serde_json::from_str(&text).map_err(|error| {
                (
                    -32000,
                    format!(
                        "Muse Code's settings.json could not be read as JSON, so nothing was changed: {error}"
                    ),
                )
            })?;
            value.as_object().cloned().ok_or((
                -32000,
                "Muse Code's settings.json is not a JSON object, so nothing was changed."
                    .to_owned(),
            ))?
        }
        None => Map::new(),
    };
    let present = existing_settings
        .get("mcpServers")
        .and_then(Value::as_object)
        .map(|servers| servers.keys().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    let mut add_servers = Vec::new();
    let mut present_servers = Vec::new();
    for server in collected.servers {
        if present.iter().any(|name| name == &server.name) {
            present_servers.push(server.name);
        } else {
            add_servers.push(server);
        }
    }
    let agents_path = muse_dir()?.join("AGENTS.md");
    let agents_present = agents_path.is_file();
    let instructions_offered = collected.instructions.is_some();
    Ok(Plan {
        source,
        add_servers,
        present_servers,
        write_agents: collected.instructions.filter(|_| !agents_present),
        instructions_offered,
        agents_present,
        skipped: collected.skipped,
        existing_settings,
    })
}

fn source_name(source: MuseImportSource) -> &'static str {
    match source {
        MuseImportSource::ClaudeCode => "Claude Code",
        MuseImportSource::Codex => "Codex",
    }
}

pub(crate) fn preview(plan: &Plan) -> MuseImportPreview {
    let mut items: Vec<MuseImportItem> = Vec::new();
    for server in &plan.add_servers {
        items.push(MuseImportItem {
            kind: "mcp".to_owned(),
            name: server.name.clone(),
        });
    }
    if plan.write_agents.is_some() {
        items.push(MuseImportItem {
            kind: "instructions".to_owned(),
            name: "AGENTS.md".to_owned(),
        });
    }
    for name in plan_skipped(plan) {
        items.push(MuseImportItem {
            kind: "skipped".to_owned(),
            name,
        });
    }
    let omitted = items.len().saturating_sub(ITEMS_LISTED);
    items.truncate(ITEMS_LISTED);
    let empty = plan.add_servers.is_empty() && plan.write_agents.is_none();
    MuseImportPreview {
        empty,
        message: if empty {
            EMPTY.to_owned()
        } else {
            format!(
                "{} MCP server(s){} would be copied into Muse Code.",
                plan.add_servers.len(),
                if plan.write_agents.is_some() {
                    " and the instruction file"
                } else {
                    ""
                }
            )
        },
        items,
        items_omitted: u32::try_from(omitted).unwrap_or(u32::MAX),
        // A server the person switched off stays off in the copy, and the
        // preview says so rather than letting the copy read as switched on.
        warnings: plan
            .add_servers
            .iter()
            .filter(|server| server.body.get("enabled") == Some(&json!(false)))
            .map(|server| {
                format!(
                    "MCP server {} is switched off in {} and is copied still switched off.",
                    server.name,
                    source_name(plan.source)
                )
            })
            .collect(),
        note: NOTE.to_owned(),
    }
}

pub(crate) fn run(plan: &Plan) -> Result<MuseImportRun, Error> {
    let mut skipped = plan_skipped(plan);
    if plan.add_servers.is_empty() && plan.write_agents.is_none() {
        return Ok(MuseImportRun {
            wrote_settings: false,
            wrote_agents: false,
            message: EMPTY.to_owned(),
            skipped,
        });
    }
    // Every target is resolved before anything is written: a refusal
    // here (a link whose target has gone) then truly wrote nothing,
    // instead of landing the servers first and saying so afterwards.
    let settings_target = if plan.add_servers.is_empty() {
        None
    } else {
        Some(write_target(&muse_dir()?.join("settings.json"))?)
    };
    let agents_target = if plan.write_agents.is_none() {
        None
    } else {
        Some(write_target(&muse_dir()?.join("AGENTS.md"))?)
    };
    let mut wrote_settings = false;
    if !plan.add_servers.is_empty() {
        let mut merged = plan.existing_settings.clone();
        let servers = merged
            .entry("mcpServers")
            .or_insert_with(|| Value::Object(Map::new()));
        let Some(servers) = servers.as_object_mut() else {
            return Err((
                -32000,
                "Muse Code's settings.json keeps its MCP servers somewhere else, so nothing was changed.".to_owned(),
            ));
        };
        for server in &plan.add_servers {
            servers.insert(server.name.clone(), server.body.clone());
        }
        // The whole result parses before anything is written.
        let text = serde_json::to_string_pretty(&Value::Object(merged.clone()))
            .map_err(|error| (-32603, error.to_string()))?;
        let _: Value = serde_json::from_str(&text).map_err(|error| {
            (
                -32000,
                format!("The imported settings did not parse, so nothing was written: {error}"),
            )
        })?;
        let path = settings_target.as_deref().ok_or((
            -32010,
            "Muse Code's settings.json target was not resolved.".to_owned(),
        ))?;
        crate::claude_settings::replace_file(path, text.as_bytes()).map_err(|error| {
            (
                -32010,
                format!("Muse Code's settings.json could not be written: {error}"),
            )
        })?;
        // Read back what landed and check the copies are there.
        let landed = read_file(&muse_dir()?.join("settings.json"))?.ok_or((
            -32010,
            "Muse Code's settings.json vanished after writing.".to_owned(),
        ))?;
        let landed: Value = serde_json::from_str(&landed).map_err(|error| {
            (
                -32010,
                format!("Muse Code's settings.json did not read back: {error}"),
            )
        })?;
        for server in &plan.add_servers {
            if landed
                .get("mcpServers")
                .and_then(|servers| servers.get(&server.name))
                != Some(&server.body)
            {
                return Err((
                    -32010,
                    format!(
                        "MCP server {} did not land in Muse Code's settings.",
                        server.name
                    ),
                ));
            }
        }
        wrote_settings = true;
    }
    let mut wrote_agents = false;
    if let Some(instructions) = &plan.write_agents {
        let agents = muse_dir()?.join("AGENTS.md");
        if agents.is_file() {
            skipped.push(
                "Muse Code already has its user AGENTS.md; the imported instructions were not copied over it.".to_owned(),
            );
        } else {
            let path = agents_target.as_deref().ok_or((
                -32010,
                "Muse Code's AGENTS.md target was not resolved.".to_owned(),
            ))?;
            crate::claude_settings::replace_file(path, instructions.as_bytes()).map_err(
                |error| {
                    (
                        -32010,
                        format!("Muse Code's AGENTS.md could not be written: {error}"),
                    )
                },
            )?;
            wrote_agents = true;
        }
    }
    Ok(MuseImportRun {
        wrote_settings,
        wrote_agents,
        message: format!(
            "Imported from {}: {} MCP server(s){}.",
            source_name(plan.source),
            plan.add_servers.len(),
            if wrote_agents {
                " and the instruction file"
            } else {
                ""
            }
        ),
        skipped,
    })
}

/// The file a write to `path` must land in: a linked target is written
/// through to what it names; a link whose target is gone is refused.
fn write_target(path: &Path) -> Result<PathBuf, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            std::fs::canonicalize(path).map_err(|error| {
                (
                    -32010,
                    format!(
                        "{} is a link whose target could not be found, so nothing was written: {error}",
                        path.display()
                    ),
                )
            })
        }
        _ => Ok(path.to_path_buf()),
    }
}

/// A whole file, bounded. Absent is `None`; anything else wrong refuses.
fn read_file(path: &Path) -> Result<Option<String>, Error> {
    match std::fs::metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err((
            -32010,
            format!("{} could not be read: {error}", path.display()),
        )),
        Ok(metadata) if !metadata.is_file() => {
            Err((-32010, format!("{} is not a file.", path.display())))
        }
        Ok(metadata) if metadata.len() > MAX_FILE => Err((
            -32010,
            format!("{} is too large to import.", path.display()),
        )),
        Ok(_) => std::fs::read_to_string(path).map(Some).map_err(|error| {
            (
                -32010,
                format!("{} could not be read: {error}", path.display()),
            )
        }),
    }
}

fn collect(source: MuseImportSource) -> Result<Collected, Error> {
    match source {
        MuseImportSource::ClaudeCode => collect_claude(),
        MuseImportSource::Codex => collect_codex(),
    }
}

fn json_file(path: &Path) -> Result<Option<Map<String, Value>>, Error> {
    let Some(text) = read_file(path)? else {
        return Ok(None);
    };
    let value: Value = serde_json::from_str(&text).map_err(|error| {
        (
            -32000,
            format!(
                "{} could not be read as JSON, so nothing was imported: {error}",
                path.display()
            ),
        )
    })?;
    value.as_object().cloned().map(Some).ok_or((
        -32000,
        format!(
            "{} is not a JSON object, so nothing was imported.",
            path.display()
        ),
    ))
}

/// Whether Muse Code takes `value` under `key` as that key is spelled:
/// `args` a list of strings, `env` and `headers` maps of string to string.
/// A member kept in any other shape refuses the whole server (Muse Code
/// drops such a server at every start), never a silent copy of the rest.
fn member_shape(name: &str, key: &str, value: &Value, skipped: &mut Vec<String>) -> bool {
    let taken = match key {
        "args" => value
            .as_array()
            .is_some_and(|items| items.iter().all(|item| item.is_string())),
        _ => value
            .as_object()
            .is_some_and(|entries| entries.values().all(|entry| entry.is_string())),
    };
    if !taken {
        skipped.push(format!(
            "MCP server {name} keeps {key} in a shape Muse Code does not take and was not copied."
        ));
    }
    taken
}

/// A Claude Code MCP server in Muse Code's spelling: `type` kept,
/// stdio by command, remote by URL. Muse Code takes `stdio` and `http`
/// alone (1.4.24 refuses an `sse` entry and omits it at every start), so
/// every other kind is named and skipped, as is a member Muse Code
/// would drop for its shape.
fn claude_server(name: &str, body: &Value, skipped: &mut Vec<String>) -> Option<Server> {
    let Some(object) = body.as_object() else {
        skipped.push(format!(
            "MCP server {name} is not an object and was not copied."
        ));
        return None;
    };
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("stdio");
    let mut out = Map::new();
    match kind {
        "stdio" => {
            let Some(command) = object.get("command").and_then(Value::as_str) else {
                skipped.push(format!(
                    "MCP server {name} names no command and was not copied."
                ));
                return None;
            };
            out.insert("type".to_owned(), json!("stdio"));
            out.insert("command".to_owned(), json!(command));
            if let Some(args) = object.get("args") {
                if !member_shape(name, "args", args, skipped) {
                    return None;
                }
                out.insert("args".to_owned(), args.clone());
            }
            if let Some(env) = object.get("env") {
                if !member_shape(name, "env", env, skipped) {
                    return None;
                }
                out.insert("env".to_owned(), env.clone());
            }
        }
        "http" => {
            let Some(url) = object.get("url").and_then(Value::as_str) else {
                skipped.push(format!(
                    "MCP server {name} names no URL and was not copied."
                ));
                return None;
            };
            out.insert("type".to_owned(), json!(kind));
            out.insert("url".to_owned(), json!(url));
            if let Some(headers) = object.get("headers") {
                if !member_shape(name, "headers", headers, skipped) {
                    return None;
                }
                out.insert("headers".to_owned(), headers.clone());
            }
        }
        other => {
            skipped.push(format!(
                "MCP server {name} is of the {other} kind, which Muse Code does not take, and was not copied."
            ));
            return None;
        }
    }
    Some(Server {
        name: name.to_owned(),
        body: Value::Object(out),
    })
}

fn collect_claude() -> Result<Collected, Error> {
    let dir = home()?.join(".claude");
    let mut collected = Collected::default();
    // Claude Code keeps its MCP servers in `~/.claude.json` alone; a
    // `mcpServers` member in its settings.json it never reads (2.1.329,
    // measured), so servers named there are said to be left, not taken
    // as Claude Code's configuration. The settings file still names the
    // choices that have no Muse Code counterpart.
    if let Some(object) = json_file(&dir.join("settings.json"))? {
        if let Some(servers) = object.get("mcpServers").and_then(Value::as_object) {
            for name in servers.keys() {
                collected.skipped.push(format!(
                    "MCP server {name} is named in Claude Code's settings.json, which Claude Code does not read MCP servers from, and was not copied."
                ));
            }
        }
        if object.contains_key("model") {
            collected.skipped.push(
                "Claude Code's model choice names a Claude model and was not copied.".to_owned(),
            );
        }
        if object.contains_key("env") {
            collected.skipped.push(
                "Claude Code's environment settings have no Muse Code counterpart here and were not copied.".to_owned(),
            );
        }
        if object.contains_key("permissions") {
            collected.skipped.push(
                "Claude Code's permissions have no Muse Code counterpart here and were not copied."
                    .to_owned(),
            );
        }
    }
    if let Some(object) = json_file(&home()?.join(".claude.json"))?
        && let Some(servers) = object.get("mcpServers").and_then(Value::as_object)
    {
        for (name, body) in servers {
            if let Some(server) = claude_server(name, body, &mut collected.skipped) {
                collected.servers.push(server);
            }
        }
    }
    // Muse Code reads this file as it stands, so there is nothing to
    // copy: a copy under Muse Code's own name would freeze it, and the
    // person would go on editing an original Muse Code no longer reads.
    if let Some(text) = read_file(&dir.join("CLAUDE.md"))?
        && !text.trim().is_empty()
    {
        collected.skipped.push(
            "Claude Code's instruction file is read by Muse Code as it stands, so it was not copied.".to_owned(),
        );
    }
    Ok(collected)
}

/// Codex's `config.toml`, read for the subset Synchord imports: the
/// `[mcp_servers.*]` tables. Anything in those tables this does not
/// understand skips that server by name; the rest of the file is not
/// Muse's to take. There is no TOML library in this workspace, and
/// adding one needs the registry; this reader refuses what it cannot
/// parse rather than guessing.
fn collect_codex() -> Result<Collected, Error> {
    let dir = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home().map(|home| home.join(".codex")).unwrap_or_default());
    let mut collected = Collected::default();
    if let Some(text) = read_file(&dir.join("config.toml"))? {
        parse_codex_config(&text, &mut collected)?;
    }
    // Read live by Muse Code as it stands, like Claude Code's file
    // above: named, not copied into a frozen Muse Code AGENTS.md.
    if let Some(text) = read_file(&dir.join("AGENTS.md"))?
        && !text.trim().is_empty()
    {
        collected.skipped.push(
            "Codex's instruction file is read by Muse Code as it stands, so it was not copied."
                .to_owned(),
        );
    }
    Ok(collected)
}

/// One Codex MCP server's two tables: its own fields, its env fields.
type ServerTables = BTreeMap<String, (BTreeMap<String, Value>, BTreeMap<String, Value>)>;

fn parse_codex_config(text: &str, collected: &mut Collected) -> Result<(), Error> {
    let mut servers: ServerTables = BTreeMap::new();
    let mut current: Option<(String, bool)> = None; // (server, in env subtable)
    let mut in_servers = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_servers = false;
            current = None;
            let Some(header) = line.strip_prefix('[').and_then(|h| h.strip_suffix(']')) else {
                continue;
            };
            let header = header.trim();
            if let Some(rest) = header.strip_prefix("mcp_servers.") {
                let (name, env) = match rest.split_once('.') {
                    Some((name, "env")) => (name.trim_matches('"').to_owned(), true),
                    _ => (rest.trim_matches('"').to_owned(), false),
                };
                if !name.is_empty() {
                    servers.entry(name.clone()).or_default();
                    current = Some((name, env));
                    in_servers = true;
                }
            }
            continue;
        }
        if !in_servers {
            if let Some(value) = line.strip_prefix("model =").or(line.strip_prefix("model=")) {
                let _ = value;
                if !collected
                    .skipped
                    .iter()
                    .any(|skip| skip.contains("model choice"))
                {
                    collected.skipped.push(
                        "Codex's model choice names a Codex model and was not copied.".to_owned(),
                    );
                }
            }
            continue;
        }
        let Some((name, in_env)) = current.clone() else {
            continue;
        };
        let Some((key, raw)) = line.split_once('=') else {
            collected.skipped.push(format!(
                "MCP server {name} has a line Synchord could not read and was not copied."
            ));
            servers.remove(&name);
            current = None;
            in_servers = false;
            continue;
        };
        let key = key.trim();
        let Some(value) = toml_value(raw.trim()) else {
            collected.skipped.push(format!(
                "MCP server {name} keeps {key} in a shape Synchord could not read and was not copied."
            ));
            servers.remove(&name);
            current = None;
            in_servers = false;
            continue;
        };
        let entry = servers.entry(name).or_default();
        if in_env {
            entry.1.insert(key.to_owned(), value);
        } else {
            entry.0.insert(key.to_owned(), value);
        }
    }
    for (name, (fields, env)) in servers {
        if let Some(server) = codex_server(&name, &fields, env, &mut collected.skipped) {
            collected.servers.push(server);
        }
    }
    Ok(())
}

/// One Codex MCP server in Muse's spelling. The keys Muse Code shares
/// with Codex are copied as they stand -- above all `enabled`, which Muse
/// Code defaults to on, and the tool limits, without which Muse Code is
/// handed every tool of the server. Codex's bearer token variable becomes
/// the `Authorization` header Muse Code itself writes. A key with no
/// Muse Code counterpart, or one kept in a shape Muse Code does not
/// take, refuses the whole server by name rather than dropping the key.
fn codex_server(
    name: &str,
    fields: &BTreeMap<String, Value>,
    env: BTreeMap<String, Value>,
    skipped: &mut Vec<String>,
) -> Option<Server> {
    const KNOWN: [&str; 11] = [
        "url",
        "command",
        "args",
        "enabled",
        "enabled_tools",
        "disabled_tools",
        "cwd",
        "startup_timeout_sec",
        "tool_timeout_sec",
        "bearer_token_env_var",
        "env_vars",
    ];
    if let Some(key) = fields.keys().find(|key| !KNOWN.contains(&key.as_str())) {
        skipped.push(format!(
            "MCP server {name} keeps {key}, which Muse Code does not take, and was not copied."
        ));
        return None;
    }
    // A shared key kept in the wrong shape refuses the server too: copying
    // the rest would hand Muse Code a server broader than Codex's.
    let string_list = |key: &str| {
        fields.get(key).map(|value| {
            value
                .as_array()
                .is_some_and(|items| items.iter().all(|item| item.is_string()))
        })
    };
    for key in ["enabled_tools", "disabled_tools", "env_vars"] {
        if string_list(key) == Some(false) {
            skipped.push(format!(
                "MCP server {name} keeps {key} in a shape Muse Code does not take and was not copied."
            ));
            return None;
        }
    }
    if fields.get("args").is_some_and(|args| {
        !args
            .as_array()
            .is_some_and(|items| items.iter().all(|item| item.is_string()))
    }) {
        skipped.push(format!(
            "MCP server {name} keeps args in a shape Muse Code does not take and was not copied."
        ));
        return None;
    }
    if fields
        .get("enabled")
        .is_some_and(|value| !value.is_boolean())
        || fields.get("cwd").is_some_and(|value| !value.is_string())
        || ["startup_timeout_sec", "tool_timeout_sec"]
            .iter()
            .any(|key| fields.get(*key).is_some_and(|value| !value.is_number()))
        || env.values().any(|value| !value.is_string())
    {
        skipped.push(format!(
            "MCP server {name} keeps a setting in a shape Muse Code does not take and was not copied."
        ));
        return None;
    }
    let mut out = Map::new();
    if let Some(url) = fields.get("url").and_then(Value::as_str) {
        out.insert("type".to_owned(), json!("http"));
        out.insert("url".to_owned(), json!(url));
    } else if let Some(command) = fields.get("command").and_then(Value::as_str) {
        out.insert("type".to_owned(), json!("stdio"));
        out.insert("command".to_owned(), json!(command));
        if let Some(args) = fields.get("args") {
            out.insert("args".to_owned(), args.clone());
        }
        if !env.is_empty() {
            out.insert("env".to_owned(), Value::Object(env.into_iter().collect()));
        }
    } else {
        skipped.push(format!(
            "MCP server {name} names neither a command nor a URL and was not copied."
        ));
        return None;
    }
    for key in [
        "enabled",
        "enabled_tools",
        "disabled_tools",
        "cwd",
        "startup_timeout_sec",
        "tool_timeout_sec",
        "env_vars",
    ] {
        if let Some(value) = fields.get(key) {
            out.insert(key.to_owned(), value.clone());
        }
    }
    if let Some(variable) = fields.get("bearer_token_env_var") {
        let Some(variable) = variable.as_str() else {
            skipped.push(format!(
                "MCP server {name} keeps bearer_token_env_var in a shape Muse Code does not take and was not copied."
            ));
            return None;
        };
        out.insert(
            "headers".to_owned(),
            json!({"Authorization": format!("Bearer ${{{variable}}}")}),
        );
    }
    Some(Server {
        name: name.to_owned(),
        body: Value::Object(out),
    })
}

/// The TOML values an MCP table holds: a quoted string, a list of quoted
/// strings, a number or a boolean (kept, though only strings are used).
fn toml_value(raw: &str) -> Option<Value> {
    if let Some(inner) = raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        return Some(json!(inner.replace("\\\"", "\"").replace("\\\\", "\\")));
    }
    if let Some(inner) = raw.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')) {
        return Some(json!(inner));
    }
    if raw.starts_with('[') && raw.ends_with(']') {
        let inner = raw[1..raw.len() - 1].trim();
        if inner.is_empty() {
            return Some(json!([]));
        }
        let mut items = Vec::new();
        for part in inner.split(',') {
            items.push(toml_value(part.trim())?);
        }
        return Some(Value::Array(items));
    }
    if raw == "true" || raw == "false" {
        return Some(json!(raw == "true"));
    }
    raw.parse::<i64>().map(|number| json!(number)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_servers_are_read_and_the_rest_is_named_skipped() {
        let mut collected = Collected::default();
        parse_codex_config(
            "model = \"gpt-sample\"\n\n[mcp_servers.gamma]\ncommand = \"/bin/true\"\nargs = [\"--sample\"]\n\n[mcp_servers.gamma.env]\nTOKEN = \"x\"\n\n[mcp_servers.remote]\nurl = \"https://example.invalid/mcp\"\n",
            &mut collected,
        )
        .unwrap();
        assert_eq!(collected.servers.len(), 2);
        let gamma = &collected.servers[0];
        assert_eq!(gamma.name, "gamma");
        assert_eq!(gamma.body["type"], "stdio");
        assert_eq!(gamma.body["env"]["TOKEN"], "x");
        assert_eq!(collected.servers[1].body["type"], "http");
        assert!(collected.skipped.iter().any(|s| s.contains("model choice")));
    }

    #[test]
    fn a_codex_servers_limits_and_switch_survive_the_copy() {
        let mut collected = Collected::default();
        parse_codex_config(
            "[mcp_servers.off]\ncommand = \"/bin/true\"\nenabled = false\nenabled_tools = [\"read_only\"]\ndisabled_tools = [\"delete_everything\"]\ncwd = \"/tmp\"\nstartup_timeout_sec = 3\n\n[mcp_servers.remote]\nurl = \"https://example.invalid/mcp\"\nbearer_token_env_var = \"TOKEN_X\"\nenv_vars = [\"EXTRA\"]\n\n[mcp_servers.alien]\ncommand = \"/bin/true\"\nunknown_key = \"x\"\n",
            &mut collected,
        )
        .unwrap();
        assert_eq!(collected.servers.len(), 2);
        let off = &collected.servers[0].body;
        assert_eq!(off["enabled"], false);
        assert_eq!(off["enabled_tools"], json!(["read_only"]));
        assert_eq!(off["disabled_tools"], json!(["delete_everything"]));
        assert_eq!(off["cwd"], "/tmp");
        assert_eq!(off["startup_timeout_sec"], 3);
        let remote = &collected.servers[1].body;
        assert_eq!(remote["headers"]["Authorization"], "Bearer ${TOKEN_X}");
        assert_eq!(remote["env_vars"], json!(["EXTRA"]));
        assert!(
            collected
                .skipped
                .iter()
                .any(|skip| skip.contains("alien") && skip.contains("unknown_key"))
        );
    }

    #[test]
    fn a_codex_server_in_a_shape_not_understood_is_skipped_not_guessed() {
        let mut collected = Collected::default();
        parse_codex_config(
            "[mcp_servers.weird]\ncommand = \"/bin/true\"\nstartup_timeout_sec = 1.5\n",
            &mut collected,
        )
        .unwrap();
        assert!(collected.servers.is_empty());
        assert!(collected.skipped.iter().any(|s| s.contains("weird")));
    }
}
