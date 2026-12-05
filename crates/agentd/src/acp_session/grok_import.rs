//! A copy of the documented pieces of Grok Build's `/import-claude`
//! (`session.grokImport.*`).
//!
//! That slash command is a terminal modal, not an ACP method, and it was
//! not driven. This copy reads `~/.claude/settings.json` and
//! `settings.local.json`, plus the names of rule and skill files. It writes
//! the user `config.toml` and `.grok/hooks/imported-from-claude.json` only
//! after `confirmed` is true. Environment values and MCP headers are written
//! into that file and are not returned. `extra_skill_dirs` is written and
//! does not inject skills. The official import marker's file name was not
//! identified, so this copy does not write it and does not turn compatibility
//! off.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};
use synchord_protocol::{
    GrokImportItem, GrokImportParams, GrokImportPreview, GrokImportRun, RpcClient, RpcRequest,
    RunGrokImportParams,
};

use super::grok_settings::user_config_path;
use super::grok_toml;
use crate::ServerState;
use crate::claude_settings::replace_file;

const MAX_FILE: u64 = 1024 * 1024;
const MAX_ITEMS: usize = 128;
const MARKER: &str = "# imported from Claude Code by Synchord";
pub(crate) const CONFIRM: &str = "Confirm this before Grok Build changes anything.";
const EMPTY: &str = "No Claude settings found to import.";
const FOUND: &str = "Found Claude settings to import:";
const WROTE_CONFIG: &str = "Wrote imported settings to config.toml";
const WROTE_HOOKS: &str = "Wrote imported hooks to .grok/hooks/imported-from-claude.json";
const ENV_SKIP: &str = "[env] in config.toml is not a table, skipping env import";
const HOOKS_MALFORMED: &str =
    "Existing imported-from-claude.json is malformed; replacing with fresh content.";
const WARN_RULES: &str = "extra_rule_dirs loads every .md file directly in that directory in every project, including while compat.claude.rules stays on, so those rules can be loaded twice. This copy does not turn that compatibility off.";
const WARN_SKILLS: &str = "extra_skill_dirs is what /import-claude writes. Grok Build does not inject skills from it. Skills are injected from [skills] paths. This copy does not add that.";
const WARN_MARKER: &str = "Confirming Grok Build's own /import-claude also stops it reading enabledPlugins and .mcp.json compatibility. The marker file that does that was not identified, so this copy does not write it.";
const NOTE: &str = "This is Synchord's copy of the documented pieces of /import-claude. That slash command was not driven on Grok Build 1.0.89: it is a terminal modal, and a session without an account does not start. The copy reads ~/.claude/settings.json and settings.local.json, plus rule and skill names. It writes the user config.toml and .grok/hooks/imported-from-claude.json. It does not write Grok Build's import marker, so enabledPlugins and .mcp.json compatibility stay as they are. extra_skill_dirs does not inject skills. extra_rule_dirs plus compat.claude.rules can load the same rules twice.";

type Error = (i32, String);

struct EnvPair {
    name: String,
    value: String,
}

struct Server {
    name: String,
    command: Option<String>,
    args: Vec<String>,
    url: Option<String>,
    env: Vec<EnvPair>,
    headers: Vec<(String, String)>,
}

struct Hook {
    event: String,
    matcher: Option<String>,
    command: String,
    timeout: Option<u64>,
    fail_closed: bool,
}

struct Collected {
    env: Vec<EnvPair>,
    allow: Vec<String>,
    deny: Vec<String>,
    ask: Vec<String>,
    unsupported_rules: Vec<String>,
    servers: Vec<Server>,
    hooks: Vec<Hook>,
    rules: Vec<String>,
    skills: Vec<String>,
    rules_dir: Option<PathBuf>,
    skills_dir: Option<PathBuf>,
    skipped: Vec<String>,
}

impl Collected {
    fn is_empty(&self) -> bool {
        self.env.is_empty()
            && self.allow.is_empty()
            && self.deny.is_empty()
            && self.ask.is_empty()
            && self.servers.is_empty()
            && self.hooks.is_empty()
            && self.rules_dir.is_none()
            && self.skills_dir.is_none()
    }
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

async fn dispatch(state: &ServerState, method: &str, params: Value) -> Result<Value, Error> {
    if method == "session.grokImport.preview" {
        let params: GrokImportParams = parse(params)?;
        let _workspace = super::grok_settings::workspace(state, &params.session_id).await?;
        let preview = tokio::task::spawn_blocking(preview)
            .await
            .map_err(|error| (-32603, error.to_string()))?
            .map_err(|reason| (-32000, reason))?;
        return serde_json::to_value(preview).map_err(|error| (-32603, error.to_string()));
    }
    let params: RunGrokImportParams = parse(params)?;
    if !params.confirmed {
        return Err((-32000, CONFIRM.to_owned()));
    }
    let _workspace = super::grok_settings::workspace(state, &params.session_id).await?;
    let written = tokio::task::spawn_blocking(run_import)
        .await
        .map_err(|error| (-32603, error.to_string()))?
        .map_err(|reason| (-32000, reason))?;
    serde_json::to_value(written).map_err(|error| (-32603, error.to_string()))
}

pub(crate) fn preview() -> Result<GrokImportPreview, String> {
    let collected = collect()?;
    let config = grok_toml::read_config_file(&user_config_path()?, MAX_FILE)?.unwrap_or_default();
    Ok(preview_from(&collected, &config))
}

pub(crate) fn run_import() -> Result<GrokImportRun, String> {
    let config_path = user_config_path()?;
    crate::settings_files::editing(&config_path, || import_into(&config_path))
}

/// The import merged into the configuration while no other change to it
/// here is.
fn import_into(config_path: &Path) -> Result<GrokImportRun, String> {
    let collected = collect()?;
    let original = grok_toml::read_config_file(config_path, MAX_FILE)?.unwrap_or_default();
    let hooks_path = hooks_path()?;
    let original_hooks = read_text(&hooks_path)?;
    if collected.is_empty() {
        return Ok(GrokImportRun {
            wrote_config: false,
            wrote_hooks: false,
            message: EMPTY.to_owned(),
            skipped: collected.skipped,
        });
    }
    let merged = merge_config(&original, &collected)?;
    let hooks = merge_hooks(original_hooks.as_deref(), &collected.hooks);
    let mut skipped = collected.skipped;
    skipped.extend(merged.skipped);
    if hooks.replaced_malformed {
        skipped.push(HOOKS_MALFORMED.to_owned());
    }
    let wrote_config = merged.text != original;
    if wrote_config {
        let expected_env = merged.expected_env;
        let expected_arrays = merged.expected_arrays;
        let expected_servers = merged.expected_servers;
        grok_toml::write_verified_config(
            config_path,
            &original,
            &merged.text,
            MAX_FILE,
            move |table| {
                verify_imported_table(table, &expected_env, &expected_arrays, &expected_servers)
            },
        )?;
    }
    let wrote_hooks = hooks.text.as_deref() != original_hooks.as_deref() && hooks.text.is_some();
    if wrote_hooks {
        let text = hooks.text.unwrap_or_default();
        replace_file(&hooks_path, text.as_bytes())
            .map_err(|error| format!("imported hooks could not be written: {error}"))?;
    }
    Ok(GrokImportRun {
        wrote_config,
        wrote_hooks,
        message: result_message(wrote_config, wrote_hooks, false),
        skipped,
    })
}

fn result_message(wrote_config: bool, wrote_hooks: bool, empty: bool) -> String {
    if empty {
        return EMPTY.to_owned();
    }
    let mut parts = Vec::new();
    if wrote_config {
        parts.push(WROTE_CONFIG.to_owned());
    }
    if wrote_hooks {
        parts.push(WROTE_HOOKS.to_owned());
    }
    if parts.is_empty() {
        return "Claude settings were already imported.".to_owned();
    }
    parts.join(". ")
}

fn preview_from(collected: &Collected, config: &str) -> GrokImportPreview {
    let env_blocked = env_is_blocked(config);
    let mut env_items = Vec::new();
    if !env_blocked {
        for pair in &collected.env {
            push_bucket_item(&mut env_items, "env", &pair.name);
        }
    }
    let mut perm_items = Vec::new();
    for rule in &collected.allow {
        push_bucket_item(&mut perm_items, "permission", &format!("allow {rule}"));
    }
    for rule in &collected.deny {
        push_bucket_item(&mut perm_items, "permission", &format!("deny {rule}"));
    }
    for rule in &collected.ask {
        push_bucket_item(&mut perm_items, "permission", &format!("ask {rule}"));
    }
    let mut mcp_items = Vec::new();
    for server in &collected.servers {
        push_bucket_item(&mut mcp_items, "mcp", &server.name);
    }
    let mut hook_items = Vec::new();
    for hook in &collected.hooks {
        push_bucket_item(&mut hook_items, "hook", &hook.event);
    }
    let mut rule_items = Vec::new();
    for name in &collected.rules {
        push_bucket_item(&mut rule_items, "rule", name);
    }
    let mut skill_items = Vec::new();
    for name in &collected.skills {
        push_bucket_item(&mut skill_items, "skill", name);
    }

    let buckets = [
        ("environment variable", "environment variables", env_items),
        ("permission rule", "permission rules", perm_items),
        ("MCP server", "MCP servers", mcp_items),
        ("hook", "hooks", hook_items),
        ("rule file", "rule files", rule_items),
        ("skill", "skills", skill_items),
    ];
    let mut caps = [0usize; 6];
    let mut remaining = MAX_ITEMS;
    while remaining > 0 {
        let mut progressed = false;
        for (idx, (_, _, bucket)) in buckets.iter().enumerate() {
            if caps[idx] < bucket.len() && remaining > 0 {
                caps[idx] += 1;
                remaining -= 1;
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
    let mut items = Vec::with_capacity(MAX_ITEMS);
    let mut omitted_parts = Vec::new();
    let mut omitted_total = 0usize;
    for (idx, (singular, plural, bucket)) in buckets.iter().enumerate() {
        items.extend(bucket.iter().take(caps[idx]).cloned());
        let omitted = bucket.len().saturating_sub(caps[idx]);
        if omitted > 0 {
            omitted_total += omitted;
            let label = if omitted == 1 { singular } else { plural };
            omitted_parts.push(format!("{omitted} {label}"));
        }
    }

    let mut warnings = Vec::new();
    if omitted_total > 0 {
        warnings.push(format!(
            "{omitted_total} more item{} not listed above ({}) will still be imported if you confirm.",
            if omitted_total == 1 { "" } else { "s" },
            omitted_parts.join(", ")
        ));
    }
    if !collected.unsupported_rules.is_empty() {
        let count = collected.unsupported_rules.len();
        let sample = &collected.unsupported_rules[0];
        warnings.push(format!(
            "Skipped {count} Claude permission rule{} that Grok Build 1.0.89 does not recognize (for example `{sample}`); {} will not be imported.",
            if count == 1 { "" } else { "s" },
            if count == 1 { "it" } else { "they" }
        ));
    }
    if env_blocked && !collected.env.is_empty() {
        warnings.push(ENV_SKIP.to_owned());
    }
    if collected.rules_dir.is_some() {
        warnings.push(WARN_RULES.to_owned());
    }
    if collected.skills_dir.is_some() {
        warnings.push(WARN_SKILLS.to_owned());
    }
    let empty = items.is_empty();
    if !empty {
        warnings.push(WARN_MARKER.to_owned());
    }
    GrokImportPreview {
        empty,
        message: if empty { EMPTY } else { FOUND }.to_owned(),
        items,
        warnings,
        note: NOTE.to_owned(),
    }
}

fn push_bucket_item(items: &mut Vec<GrokImportItem>, kind: &str, name: &str) {
    if name.trim().is_empty() {
        return;
    }
    let name: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(180)
        .collect();
    items.push(GrokImportItem {
        kind: kind.to_owned(),
        name: name.trim().to_owned(),
    });
}

fn collect() -> Result<Collected, String> {
    let root = claude_dir()?;
    let mut collected = Collected {
        env: Vec::new(),
        allow: Vec::new(),
        deny: Vec::new(),
        ask: Vec::new(),
        unsupported_rules: Vec::new(),
        servers: Vec::new(),
        hooks: Vec::new(),
        rules: Vec::new(),
        skills: Vec::new(),
        rules_dir: None,
        skills_dir: None,
        skipped: Vec::new(),
    };
    for file_name in ["settings.json", "settings.local.json"] {
        match read_settings(&root.join(file_name)) {
            SettingsFile::Missing => {}
            SettingsFile::Unreadable => {
                collected.skipped.push(format!("{file_name} was not read."));
            }
            SettingsFile::Value(value) => absorb(&value, &mut collected),
        }
    }
    if !collected.unsupported_rules.is_empty() {
        collected.skipped.push(format!(
            "Skipped {} Claude permission rule(s) unrecognized by Grok Build 1.0.89 (for example {}).",
            collected.unsupported_rules.len(),
            collected.unsupported_rules[0]
        ));
    }
    let rules = root.join("rules");
    if real_dir(&rules) {
        collected.rules = list_md(&rules);
        if !collected.rules.is_empty() {
            collected.rules_dir = Some(rules);
        }
    }
    let skills = root.join("skills");
    if real_dir(&skills) {
        collected.skills = list_child_dirs(&skills);
        if !collected.skills.is_empty() {
            collected.skills_dir = Some(skills);
        }
    }
    Ok(collected)
}

enum SettingsFile {
    Missing,
    Unreadable,
    Value(Value),
}

fn read_settings(path: &Path) -> SettingsFile {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return SettingsFile::Missing;
    };
    if !meta.is_file() || meta.len() > MAX_FILE {
        return SettingsFile::Unreadable;
    }
    let Ok(text) = fs::read_to_string(path) else {
        return SettingsFile::Unreadable;
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(object)) => SettingsFile::Value(Value::Object(object)),
        _ => SettingsFile::Unreadable,
    }
}

fn absorb(settings: &Value, collected: &mut Collected) {
    if let Some(env) = settings.get("env").and_then(Value::as_object) {
        for (name, value) in env {
            let Some(value) = value.as_str() else {
                continue;
            };
            if !env_name_ok(name) || !plain(value, 4096) {
                continue;
            }
            if let Some(existing) = collected
                .env
                .iter_mut()
                .find(|pair| pair.name == name.as_str())
            {
                existing.value = value.to_owned();
            } else if collected.env.len() < 64 {
                collected.env.push(EnvPair {
                    name: name.clone(),
                    value: value.to_owned(),
                });
            }
        }
    }
    if let Some(permissions) = settings.get("permissions").and_then(Value::as_object) {
        take_rules(
            permissions,
            "allow",
            &mut collected.allow,
            &mut collected.unsupported_rules,
        );
        take_rules(
            permissions,
            "deny",
            &mut collected.deny,
            &mut collected.unsupported_rules,
        );
        take_rules(
            permissions,
            "ask",
            &mut collected.ask,
            &mut collected.unsupported_rules,
        );
    }
    if let Some(servers) = settings.get("mcpServers").and_then(Value::as_object) {
        for (name, body) in servers {
            if !server_name_ok(name) {
                continue;
            }
            let Some(server) = server_from(name, body) else {
                continue;
            };
            if let Some(existing) = collected
                .servers
                .iter_mut()
                .find(|server| server.name == name.as_str())
            {
                *existing = server;
            } else if collected.servers.len() < 32 {
                collected.servers.push(server);
            }
        }
    }
    take_hooks(settings, collected);
}

fn take_rules(
    permissions: &Map<String, Value>,
    key: &str,
    into: &mut Vec<String>,
    unsupported: &mut Vec<String>,
) {
    let Some(list) = permissions.get(key).and_then(Value::as_array) else {
        return;
    };
    for rule in list {
        let Some(rule) = rule.as_str() else {
            continue;
        };
        if !plain(rule, 512) {
            continue;
        }
        if !super::grok_permissions::valid_compact_rule(rule) {
            if !unsupported.iter().any(|existing| existing == rule) {
                unsupported.push(rule.to_owned());
            }
            continue;
        }
        if into.iter().any(|existing| existing == rule) {
            continue;
        }
        if into.len() >= 64 {
            break;
        }
        into.push(rule.to_owned());
    }
}

fn server_from(name: &str, body: &Value) -> Option<Server> {
    let object = body.as_object()?;
    let command = object
        .get("command")
        .and_then(Value::as_str)
        .filter(|command| plain(command, 1024))
        .map(str::to_owned);
    let url = object
        .get("url")
        .and_then(Value::as_str)
        .filter(|url| {
            plain(url, 1024) && (url.starts_with("https://") || url.starts_with("http://"))
        })
        .map(str::to_owned);
    if command.is_none() && url.is_none() {
        return None;
    }
    let args = object
        .get("args")
        .and_then(Value::as_array)
        .map(|args| {
            args.iter()
                .filter_map(|arg| arg.as_str())
                .filter(|arg| plain(arg, 1024))
                .take(32)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let env = string_pairs(object.get("env"), 32);
    let headers = string_pairs(object.get("headers"), 32)
        .into_iter()
        .map(|pair| (pair.name, pair.value))
        .collect();
    Some(Server {
        name: name.to_owned(),
        command,
        args,
        url,
        env,
        headers,
    })
}

fn string_pairs(value: Option<&Value>, limit: usize) -> Vec<EnvPair> {
    let Some(object) = value.and_then(Value::as_object) else {
        return Vec::new();
    };
    object
        .iter()
        .filter_map(|(name, value)| {
            let value = value.as_str()?;
            if !plain(name, 128) || !plain(value, 4096) || name.chars().any(|c| c.is_control()) {
                return None;
            }
            Some(EnvPair {
                name: name.clone(),
                value: value.to_owned(),
            })
        })
        .take(limit)
        .collect()
}

fn take_hooks(settings: &Value, collected: &mut Collected) {
    let Some(hooks) = settings.get("hooks").and_then(Value::as_object) else {
        return;
    };
    for (event, groups) in hooks {
        if !event_ok(event) {
            continue;
        }
        let Some(groups) = groups.as_array() else {
            continue;
        };
        for group in groups {
            if group
                .get("matcher")
                .is_some_and(|matcher| !matcher.is_string())
            {
                continue;
            }
            let matcher = group["matcher"]
                .as_str()
                .filter(|matcher| plain(matcher, 256))
                .map(str::to_owned);
            if let Some(handlers) = group.get("hooks").and_then(Value::as_array) {
                for handler in handlers {
                    push_hook(collected, event, matcher.clone(), handler);
                }
            } else {
                push_hook(collected, event, matcher, group);
            }
        }
    }
}

fn push_hook(collected: &mut Collected, event: &str, matcher: Option<String>, handler: &Value) {
    if collected.hooks.len() >= 64 {
        return;
    }
    let kind = handler["type"].as_str().unwrap_or("command");
    if kind != "command" {
        return;
    }
    let Some(command) = handler["command"].as_str() else {
        return;
    };
    if !plain(command, 1024) {
        return;
    }
    let timeout = handler.get("timeout").and_then(whole_seconds);
    let fail_closed = handler["failClosed"].as_bool() == Some(true)
        || handler["fail_closed"].as_bool() == Some(true)
        || handler["onFailure"].as_str() == Some("block");
    collected.hooks.push(Hook {
        event: event.to_owned(),
        matcher,
        command: command.to_owned(),
        timeout,
        fail_closed,
    });
}

fn whole_seconds(value: &Value) -> Option<u64> {
    let number = value.as_f64()?;
    if !number.is_finite() || number <= 0.0 || number > 86_400.0 {
        return None;
    }
    Some(number.ceil() as u64)
}

struct Merge {
    text: String,
    skipped: Vec<String>,
    expected_env: Vec<(String, String)>,
    expected_arrays: Vec<(&'static str, &'static str, Vec<String>)>,
    expected_servers: Vec<String>,
}

fn merge_config(original: &str, collected: &Collected) -> Result<Merge, String> {
    let table = grok_toml::parse_table(original).map_err(|error| {
        format!("config.toml is not valid TOML and was left unchanged: {error}")
    })?;
    let mut text = original.to_owned();
    let mut skipped = Vec::new();
    let mut expected_env = Vec::new();
    let mut expected_arrays = Vec::new();
    let mut expected_servers = Vec::new();

    if table.get("env").is_some_and(|v| !v.is_table()) {
        if !collected.env.is_empty() {
            skipped.push(ENV_SKIP.to_owned());
        }
    } else {
        for pair in &collected.env {
            if grok_toml::get_path(&table, &["env", &pair.name]).is_some() {
                continue;
            }
            let Ok(formatted) = grok_toml::format_basic_string(&pair.value) else {
                continue;
            };
            match grok_toml::set_scalar(&text, &["env", &pair.name], &formatted) {
                Ok(updated) => {
                    text = updated;
                    expected_env.push((pair.name.clone(), pair.value.clone()));
                }
                Err(error) => skipped.push(format!("env.{}: {error}", pair.name)),
            }
        }
    }

    for (key, values) in [
        ("allow", &collected.allow),
        ("deny", &collected.deny),
        ("ask", &collected.ask),
    ] {
        text = insert_string_array(
            &table,
            &mut skipped,
            &mut expected_arrays,
            text,
            "permission",
            key,
            values,
            &format!("[permission] {key} was not an array, so those rules were not imported."),
            &format!("[permission] {key} could not be updated, so those rules were not imported."),
        );
    }

    if table.get("mcp_servers").is_some_and(|v| !v.is_table()) {
        if !collected.servers.is_empty() {
            skipped
                .push("[mcp_servers] in config.toml is not a table, skipping MCP import.".into());
        }
    } else {
        for server in &collected.servers {
            if grok_toml::get_path(&table, &["mcp_servers", &server.name]).is_some() {
                continue;
            }
            if let Some(block) = mcp_block(server) {
                text = grok_toml::append_section_block(&text, &block);
                expected_servers.push(server.name.clone());
            }
        }
    }

    for (key, dir) in [
        ("extra_rule_dirs", &collected.rules_dir),
        ("extra_skill_dirs", &collected.skills_dir),
    ] {
        if let Some(dir) = dir {
            let Some(rendered) = dir.to_str().filter(|path| plain(path, 1024)) else {
                skipped.push(format!("{key} was not a path this copy can write."));
                continue;
            };
            text = insert_string_array(
                &table,
                &mut skipped,
                &mut expected_arrays,
                text,
                "paths",
                key,
                &[rendered.to_owned()],
                &format!("[paths] {key} was not an array, so it was left as it is."),
                &format!("[paths] {key} could not be updated, so it was left as it is."),
            );
        }
    }

    if text != original && !has_marker(&text) {
        let newline = grok_toml::detect_newline(&text);
        text = format!("{MARKER}{newline}{text}");
        if !text.ends_with('\n') {
            text.push_str(newline);
        }
    }
    Ok(Merge {
        text,
        skipped,
        expected_env,
        expected_arrays,
        expected_servers,
    })
}

#[allow(clippy::too_many_arguments)]
fn insert_string_array(
    table: &toml::Table,
    skipped: &mut Vec<String>,
    expected_arrays: &mut Vec<(&'static str, &'static str, Vec<String>)>,
    text: String,
    section: &'static str,
    key: &'static str,
    values: &[String],
    not_array_msg: &str,
    unclosed_msg: &str,
) -> String {
    if values.is_empty() {
        return text;
    }
    let existing: Vec<&str> = match grok_toml::get_path(table, &[section, key]) {
        Some(val) => {
            let Some(arr) = val.as_array() else {
                skipped.push(not_array_msg.to_owned());
                return text;
            };
            arr.iter().filter_map(toml::Value::as_str).collect()
        }
        None => Vec::new(),
    };
    let fresh: Vec<String> = values
        .iter()
        .filter(|value| !existing.contains(&value.as_str()))
        .cloned()
        .collect();
    if fresh.is_empty() {
        return text;
    }
    let rendered: Vec<String> = fresh
        .iter()
        .filter_map(|value| grok_toml::format_basic_string(value).ok())
        .collect();
    if rendered.is_empty() {
        return text;
    }
    match grok_toml::append_array_items(&text, &[section], key, &rendered, true) {
        Ok(updated) => {
            expected_arrays.push((section, key, fresh));
            updated
        }
        Err(grok_toml::ArrayEditError::NotArray) => {
            skipped.push(not_array_msg.to_owned());
            text
        }
        Err(grok_toml::ArrayEditError::Message(_)) => {
            skipped.push(unclosed_msg.to_owned());
            text
        }
    }
}

fn verify_imported_table(
    table: &toml::Table,
    expected_env: &[(String, String)],
    expected_arrays: &[(&'static str, &'static str, Vec<String>)],
    expected_servers: &[String],
) -> Result<(), String> {
    for (name, value) in expected_env {
        let found = grok_toml::get_path(table, &["env", name]).and_then(toml::Value::as_str);
        if found != Some(value.as_str()) {
            return Err(format!(
                "config.toml read-back check failed for env.{name}."
            ));
        }
    }
    for (section, key, expected) in expected_arrays {
        let Some(arr) = grok_toml::get_path(table, &[section, key]).and_then(toml::Value::as_array)
        else {
            return Err(format!(
                "config.toml read-back check failed: [{section}].{key} is not an array."
            ));
        };
        for item in expected {
            if !arr.iter().any(|v| v.as_str() == Some(item.as_str())) {
                return Err(format!(
                    "config.toml read-back check failed: [{section}].{key} is missing {item}."
                ));
            }
        }
    }
    for name in expected_servers {
        let is_table =
            grok_toml::get_path(table, &["mcp_servers", name]).is_some_and(toml::Value::is_table);
        if !is_table {
            return Err(format!(
                "config.toml read-back check failed for [mcp_servers.{name}]."
            ));
        }
    }
    Ok(())
}

fn mcp_block(server: &Server) -> Option<String> {
    let mut block = format!(
        "[mcp_servers.{}]\n",
        grok_toml::format_key_segment(&server.name)
    );
    if let Some(command) = &server.command {
        block.push_str(&format!(
            "command = {}\n",
            grok_toml::format_basic_string(command).ok()?
        ));
    }
    if !server.args.is_empty() {
        block.push_str("args = [\n");
        for arg in &server.args {
            block.push_str(&format!(
                "  {},\n",
                grok_toml::format_basic_string(arg).ok()?
            ));
        }
        block.push_str("]\n");
    }
    if let Some(url) = &server.url {
        block.push_str(&format!(
            "url = {}\n",
            grok_toml::format_basic_string(url).ok()?
        ));
    }
    if !server.env.is_empty() {
        block.push_str(&format!("env = {{ {} }}\n", inline_pairs(&server.env)?));
    }
    if !server.headers.is_empty() {
        let pairs: Vec<EnvPair> = server
            .headers
            .iter()
            .map(|(name, value)| EnvPair {
                name: name.clone(),
                value: value.clone(),
            })
            .collect();
        block.push_str(&format!(
            "headers = {{ {} }}\n",
            inline_pairs_quoted(&pairs)?
        ));
    }
    block.push_str("enabled = true\n");
    Some(block)
}

fn inline_pairs(pairs: &[EnvPair]) -> Option<String> {
    let mut parts = Vec::new();
    for pair in pairs {
        if !env_name_ok(&pair.name) {
            continue;
        }
        parts.push(format!(
            "{} = {}",
            grok_toml::format_key_segment(&pair.name),
            grok_toml::format_basic_string(&pair.value).ok()?
        ));
    }
    Some(parts.join(", "))
}

fn inline_pairs_quoted(pairs: &[EnvPair]) -> Option<String> {
    let mut parts = Vec::new();
    for pair in pairs {
        parts.push(format!(
            "{} = {}",
            grok_toml::format_basic_string(&pair.name).ok()?,
            grok_toml::format_basic_string(&pair.value).ok()?
        ));
    }
    Some(parts.join(", "))
}

struct HookMerge {
    text: Option<String>,
    replaced_malformed: bool,
}

fn merge_hooks(existing: Option<&str>, hooks: &[Hook]) -> HookMerge {
    if hooks.is_empty() {
        return HookMerge {
            text: existing.map(str::to_owned),
            replaced_malformed: false,
        };
    }
    let (mut root, replaced_malformed) =
        match existing.map(str::trim).filter(|text| !text.is_empty()) {
            None => (json!({"hooks": {}}), false),
            Some(text) => match serde_json::from_str::<Value>(text) {
                Ok(Value::Object(object)) => (Value::Object(object), false),
                _ => (json!({"hooks": {}}), true),
            },
        };
    let changed = edit_hook_tree(&mut root, hooks);
    if !changed && !replaced_malformed {
        return HookMerge {
            text: existing.map(str::to_owned),
            replaced_malformed: false,
        };
    }
    let mut rendered = serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".to_owned());
    rendered.push('\n');
    HookMerge {
        text: Some(rendered),
        replaced_malformed,
    }
}

fn edit_hook_tree(root: &mut Value, hooks: &[Hook]) -> bool {
    if !root.is_object() {
        *root = json!({"hooks": {}});
    }
    let object = root.as_object_mut().expect("object");
    let table = object
        .entry("hooks".to_owned())
        .or_insert_with(|| json!({}));
    if !table.is_object() {
        *table = json!({});
    }
    let mut changed = false;
    for hook in hooks {
        let events = table
            .as_object_mut()
            .expect("hooks")
            .entry(hook.event.clone())
            .or_insert_with(|| json!([]));
        if !events.is_array() {
            *events = json!([]);
            changed = true;
        }
        let groups = events.as_array_mut().expect("groups");
        let group_at = groups
            .iter()
            .position(|group| group.is_object() && matcher_of(group) == hook.matcher.as_deref());
        let group_at = match group_at {
            Some(index) => index,
            None => {
                let mut group = Map::new();
                if let Some(matcher) = &hook.matcher {
                    group.insert("matcher".to_owned(), Value::String(matcher.clone()));
                }
                group.insert("hooks".to_owned(), json!([]));
                groups.push(Value::Object(group));
                changed = true;
                groups.len() - 1
            }
        };
        let handlers = groups[group_at]
            .as_object_mut()
            .expect("group")
            .entry("hooks".to_owned())
            .or_insert_with(|| json!([]));
        if !handlers.is_array() {
            *handlers = json!([]);
        }
        let handlers = handlers.as_array_mut().expect("handlers");
        if let Some(existing) = handlers.iter_mut().find(|handler| {
            handler["type"].as_str().unwrap_or("command") == "command"
                && handler["command"].as_str() == Some(hook.command.as_str())
        }) {
            let before = existing.clone();
            if let Some(timeout) = hook.timeout {
                existing["timeout"] = json!(timeout);
            }
            if hook.fail_closed {
                existing["failClosed"] = json!(true);
            }
            if *existing != before {
                changed = true;
            }
        } else {
            let mut handler = Map::new();
            handler.insert("type".to_owned(), json!("command"));
            handler.insert("command".to_owned(), Value::String(hook.command.clone()));
            if let Some(timeout) = hook.timeout {
                handler.insert("timeout".to_owned(), json!(timeout));
            }
            if hook.fail_closed {
                handler.insert("failClosed".to_owned(), json!(true));
            }
            handlers.push(Value::Object(handler));
            changed = true;
        }
    }
    changed
}

fn matcher_of(group: &Value) -> Option<&str> {
    group.get("matcher").and_then(Value::as_str)
}

fn env_is_blocked(text: &str) -> bool {
    grok_toml::parse_table(text)
        .ok()
        .is_some_and(|table| table.get("env").is_some_and(|v| !v.is_table()))
}

fn has_marker(text: &str) -> bool {
    text.lines().any(|line| line.trim() == MARKER)
}

fn claude_dir() -> Result<PathBuf, String> {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
        .ok_or_else(|| "The home directory is not available.".to_owned())?;
    Ok(home.join(".claude"))
}

fn hooks_path() -> Result<PathBuf, String> {
    let config = user_config_path()?;
    let home = config
        .parent()
        .ok_or_else(|| "Grok Build's home is not available.".to_owned())?;
    Ok(home.join("hooks").join("imported-from-claude.json"))
}

fn read_text(path: &Path) -> Result<Option<String>, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(format!("{} is a link and was not read.", path.display()))
        }
        Ok(meta) if meta.is_file() && meta.len() > MAX_FILE => {
            Err(format!("{} is too large and was not read.", path.display()))
        }
        Ok(meta) if meta.is_file() => fs::read_to_string(path)
            .map(Some)
            .map_err(|error| format!("{} could not be read: {error}", path.display())),
        Ok(_) => Err(format!("{} is not a file.", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{} could not be read: {error}", path.display())),
    }
}

fn real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.is_dir())
        .unwrap_or(false)
}

fn list_md(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return names;
    };
    for entry in entries.flatten() {
        let os_name = entry.file_name();
        let Some(name) = os_name.to_str() else {
            continue;
        };
        if !name.ends_with(".md") || name.contains("..") || !plain(name, 180) {
            continue;
        }
        if fs::symlink_metadata(entry.path())
            .map(|meta| meta.is_file())
            .unwrap_or(false)
        {
            names.push(name.to_owned());
        }
        if names.len() >= 64 {
            break;
        }
    }
    names.sort();
    names
}

fn list_child_dirs(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return names;
    };
    for entry in entries.flatten() {
        let os_name = entry.file_name();
        let Some(name) = os_name.to_str() else {
            continue;
        };
        if name.contains("..") || !plain(name, 180) {
            continue;
        }
        if fs::symlink_metadata(entry.path())
            .map(|meta| meta.is_dir())
            .unwrap_or(false)
        {
            names.push(name.to_owned());
        }
        if names.len() >= 64 {
            break;
        }
    }
    names.sort();
    names
}

fn env_name_ok(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    name.len() <= 128 && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn server_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

fn event_ok(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.chars().all(|ch| ch.is_ascii_alphanumeric())
}

fn plain(value: &str, limit: usize) -> bool {
    !value.is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Collected {
        Collected {
            env: vec![EnvPair {
                name: "FOO".to_owned(),
                value: "secret-value".to_owned(),
            }],
            allow: vec!["Bash(git *)".to_owned()],
            deny: Vec::new(),
            ask: Vec::new(),
            unsupported_rules: Vec::new(),
            servers: vec![Server {
                name: "sentry".to_owned(),
                command: None,
                args: Vec::new(),
                url: Some("https://mcp.example/mcp".to_owned()),
                env: Vec::new(),
                headers: vec![("Authorization".to_owned(), "Bearer SECRET".to_owned())],
            }],
            hooks: vec![Hook {
                event: "PreToolUse".to_owned(),
                matcher: Some("Bash".to_owned()),
                command: "echo hi".to_owned(),
                timeout: whole_seconds(&json!(1.5)),
                fail_closed: true,
            }],
            rules: vec!["team.md".to_owned()],
            skills: vec!["demo".to_owned()],
            rules_dir: Some(PathBuf::from("/tmp/claude-rules")),
            skills_dir: Some(PathBuf::from("/tmp/claude-skills")),
            skipped: Vec::new(),
        }
    }

    #[test]
    fn a_fractional_timeout_rounds_up_and_a_prompt_hook_is_skipped() {
        assert_eq!(whole_seconds(&json!(1.5)), Some(2));
        let mut collected = Collected {
            env: Vec::new(),
            allow: Vec::new(),
            deny: Vec::new(),
            ask: Vec::new(),
            unsupported_rules: Vec::new(),
            servers: Vec::new(),
            hooks: Vec::new(),
            rules: Vec::new(),
            skills: Vec::new(),
            rules_dir: None,
            skills_dir: None,
            skipped: Vec::new(),
        };
        let settings = json!({
            "hooks": {
                "PreToolUse": [
                    {"matcher": ["Bash"], "hooks": [{"type": "command", "command": "nope"}]},
                    {"matcher": "Bash", "hooks": [
                        {"type": "prompt", "prompt": "secret-prompt"},
                        {"type": "command", "command": "echo hi", "timeout": 1.5, "onFailure": "block"}
                    ]}
                ]
            }
        });
        take_hooks(&settings, &mut collected);
        assert_eq!(collected.hooks.len(), 1);
        assert_eq!(collected.hooks[0].timeout, Some(2));
        assert!(collected.hooks[0].fail_closed);
    }

    #[test]
    fn preview_names_the_env_key_and_not_its_value() {
        let preview = preview_from(&sample(), "# kept\n");
        let text = serde_json::to_string(&preview).unwrap();
        assert!(text.contains("FOO"), "{text}");
        assert!(text.contains("sentry"), "{text}");
        assert!(text.contains("team.md"), "{text}");
        assert!(!text.contains("secret-value"), "{text}");
        assert!(!text.contains("Bearer"), "{text}");
        assert!(!text.contains("SECRET"), "{text}");
        assert!(text.contains("extra_rule_dirs"), "{text}");
        assert!(text.contains("extra_skill_dirs"), "{text}");
        assert_eq!(preview.message, FOUND);
    }

    #[test]
    fn a_value_named_env_is_not_rewritten_and_a_second_copy_does_not_duplicate() {
        let collected = sample();
        let blocked = merge_config("env = \"nope\"\n# kept\n", &collected).unwrap();
        assert!(blocked.skipped.iter().any(|line| line == ENV_SKIP));
        assert!(blocked.text.contains("env = \"nope\""));
        assert!(!blocked.text.contains("secret-value") || blocked.text.contains("[env]"));
        assert!(!blocked.text.contains("FOO"));

        let once = merge_config("# kept\n[features]\nfeedback = false\n", &collected).unwrap();
        assert!(once.text.contains("# kept"));
        assert!(once.text.contains("feedback = false"));
        assert!(once.text.contains("FOO = \"secret-value\""));
        assert!(once.text.contains("Bearer SECRET"));
        assert!(once.text.contains("extra_skill_dirs"));
        assert!(!once.text.contains("[skills]"));
        assert!(once.text.starts_with(MARKER));
        let twice = merge_config(&once.text, &collected).unwrap();
        assert_eq!(twice.text, once.text);
        assert_eq!(once.text.matches("FOO =").count(), 1);

        let hooks = merge_hooks(None, &collected.hooks);
        let body = hooks.text.unwrap();
        assert!(body.contains("\"timeout\": 2"), "{body}");
        let again = merge_hooks(Some(&body), &collected.hooks);
        assert_eq!(again.text.as_deref(), Some(body.as_str()));
    }

    #[test]
    fn dotted_tables_array_tables_and_unrecognized_claude_rules_are_handled_safely() {
        // Dotted keys + [[permission.rules]] + trailing-comma-less array stay valid TOML.
        let existing = "\
env.EXISTING = \"1\"
permission.allow = [
  \"Bash(ls)\"
]

[[permission.rules]]
action = \"deny\"
tool = \"bash\"
";
        let collected = sample();
        let merged = merge_config(existing, &collected).unwrap();
        let parsed = grok_toml::parse_table(&merged.text).unwrap();
        assert_eq!(parsed["env"]["EXISTING"].as_str(), Some("1"));
        assert_eq!(parsed["env"]["FOO"].as_str(), Some("secret-value"));
        let allow = parsed["permission"]["allow"].as_array().unwrap();
        assert!(allow.iter().any(|v| v.as_str() == Some("Bash(ls)")));
        assert!(allow.iter().any(|v| v.as_str() == Some("Bash(git *)")));

        // Unrecognized Claude rules (e.g. Skill(...), Agent(...), Task(sub)) are skipped in both import and preview.
        let mut perm_collected = Collected {
            env: Vec::new(),
            allow: Vec::new(),
            deny: Vec::new(),
            ask: Vec::new(),
            unsupported_rules: Vec::new(),
            servers: Vec::new(),
            hooks: Vec::new(),
            rules: Vec::new(),
            skills: Vec::new(),
            rules_dir: None,
            skills_dir: None,
            skipped: Vec::new(),
        };
        let settings = json!({
            "permissions": {
                "allow": ["Bash(git *)", "Skill(my-skill)", "Agent(x)", "Task"],
                "deny": ["Skill(bad)", "Bash(rm -rf *)"]
            }
        });
        absorb(&settings, &mut perm_collected);
        assert_eq!(perm_collected.allow, ["Bash(git *)", "Task"]);
        assert_eq!(perm_collected.deny, ["Bash(rm -rf *)"]);
        assert_eq!(
            perm_collected.unsupported_rules,
            ["Skill(my-skill)", "Agent(x)", "Skill(bad)"]
        );
        let preview = preview_from(&perm_collected, "");
        let preview_text = serde_json::to_string(&preview).unwrap();
        assert!(!preview_text.contains("\"name\":\"deny Skill(bad)\""));
        assert!(
            preview
                .warnings
                .iter()
                .any(|w| w.contains("does not recognize") && w.contains("Skill(my-skill)"))
        );
    }
}
