//! Antigravity's customizations, read from and changed through its desktop
//! server: skills, plugins, MCP servers and hooks. Until 1.10.0 Tools &
//! extensions asked the `agy` CLI for these. Both programs keep them in the
//! same place, `~/.gemini/config/` and a workspace's `.agents/`, so what one
//! writes the other reads (measured both ways on 2.19.1 and agy 1.3.0).
//!
//! The server lists everything, switches an MCP server and deletes a plugin.
//! Three things it has no call for are done as its own programs do them:
//! - a plugin is switched in `config.json`'s `plugins` map, which its app
//!   writes with `JetboxWriteState` and the CLI wrote too. Only that map is
//!   sent; the server merges it and leaves every other setting as it was;
//! - an MCP server is added to or taken out of `mcp_config.json`, the
//!   documented file, and the server is told to read it again;
//! - a plugin is installed from a folder by copying it into `plugins/`,
//!   where the server finds it, as the CLI's `plugin install` did.
//!
//! Rows leave here in Synchord's own shape. A server's command, URL, headers
//! and environment, and the error it failed with, never do: any of them can
//! hold a secret.
use std::{
    io::Read,
    path::{Component, Path, PathBuf},
    time::Duration,
};

use serde_json::{Map, Value, json};
use synchord_protocol::{AgentPath, McpServerSpec};

use super::{policy, shared};

const ROW_LIMIT: usize = 513;
const HOOKS_FILE_LIMIT: u64 = 256 * 1024;
const PLUGIN_FILES: usize = 4_000;
const PLUGIN_BYTES: u64 = 64 * 1024 * 1024;
const CHANGE_DEADLINE: Duration = Duration::from_secs(30);

/// What the Antigravity server refused or could not be asked.
pub(crate) const UNREADABLE: &str = "Antigravity's MCP configuration could not be read as it is written, so it was not changed. Mend ~/.gemini/config/mcp_config.json, or remove it, and try again.";
pub(crate) const FOLDER_REFUSED: &str = "Antigravity could not install a plugin from that folder. It needs a plugin.json there, with the skills, rules, hooks or MCP servers the plugin brings beside it.";
pub(crate) const PLUGIN_EXISTS: &str =
    "Antigravity already has a plugin of that name. Remove it first.";
const UNWRITTEN: &str = "Antigravity's MCP configuration could not be written.";
const NOT_HELD: &str = "Antigravity's configuration does not hold that MCP server.";

/// Refusals said as they are rather than as a bare failure.
pub(crate) fn explained(error: &str) -> bool {
    [UNREADABLE, UNWRITTEN, NOT_HELD, super::install::MISSING].contains(&error)
}

/// Each kind's rows, or why that kind could not be read.
pub(crate) struct Inventory {
    pub(crate) skills: Result<Vec<Value>, String>,
    pub(crate) plugins: Result<Vec<Value>, String>,
    pub(crate) mcp: Result<Vec<Value>, String>,
    pub(crate) hooks: Result<Vec<Value>, String>,
}

fn text(value: &Value, key: &str) -> Option<String> {
    value[key]
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// The last name of a path or `file://` URI: a plugin's directory, which is
/// what the server and `config.json` know it by.
fn directory(path: &str) -> Option<String> {
    let path = policy::uri_path(path).unwrap_or_else(|| path.to_owned());
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty() && !matches!(*name, "." | "..") && !name.ends_with(':'))
        .map(str::to_owned)
}

fn skill_path_key(path: &str) -> String {
    let path = policy::uri_path(path).unwrap_or_else(|| path.to_owned());
    let mut normalized = path.replace('\\', "/");
    if normalized
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
        && normalized.as_bytes().get(1) == Some(&b':')
    {
        normalized[..1].make_ascii_uppercase();
    }
    normalized
}

/// A name the server and its files are asked about: one path segment.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && name != "."
        && name != ".."
        && !name.starts_with('-')
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
}

fn skill_rows(listed: &Value, states: &Value) -> Result<Vec<Value>, String> {
    let skills = match listed.get("skills") {
        None => return Ok(Vec::new()),
        Some(skills) => skills.as_array().ok_or("Antigravity listed no skills")?,
    };
    // Whether a skill is on is said in the server's list of what it loaded.
    // On Windows 2.22.0, GetAllSkills reports `\` while GetCustomizationStates
    // reports `/` for the same file.
    let state = |path: &str| {
        let key = skill_path_key(path);
        states["states"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|state| {
                state["type"] == "REFRESH_CUSTOMIZATION_TYPE_SKILL"
                    && state["path"]
                        .as_str()
                        .is_some_and(|candidate| skill_path_key(candidate) == key)
            })
            .and_then(|state| state["status"].as_str())
    };
    Ok(skills
        .iter()
        .take(ROW_LIMIT)
        .filter_map(|skill| {
            let name = text(skill, "name")?;
            let scope = if skill["isBuiltin"] == true
                || skill["discoveryCategory"] == "DISCOVERY_CATEGORY_BUILTIN"
            {
                "builtin"
            } else if text(skill, "pluginName").is_some() {
                "plugin"
            } else if skill.pointer("/scope/globalScope").is_some() {
                "user"
            } else {
                "project"
            };
            let mut row = json!({"name": name, "scope": scope});
            if let Some(description) = text(skill, "description") {
                row["description"] = json!(description);
            }
            match skill["path"].as_str().and_then(state) {
                Some("STATUS_ENABLED") => row["enabled"] = json!(true),
                Some("STATUS_DISABLED") => row["enabled"] = json!(false),
                _ => {}
            }
            Some(row)
        })
        .collect())
}

fn plugin_rows(listed: &Value) -> Result<Vec<Value>, String> {
    let plugins = match listed.get("plugins") {
        None => return Ok(Vec::new()),
        Some(plugins) => plugins.as_array().ok_or("Antigravity listed no plugins")?,
    };
    Ok(plugins
        .iter()
        .take(ROW_LIMIT)
        .filter_map(|plugin| {
            let id = plugin["path"].as_str().and_then(directory)?;
            let builtin = plugin["isBuiltin"] == true;
            let global = plugin["isGlobal"] == true;
            // The person's choice in `config.json` wins over what the plugin
            // declares, as the server applies it.
            let enabled = plugin
                .pointer("/userConfig/enabled")
                .and_then(Value::as_bool)
                .unwrap_or(plugin["disabled"] != true)
                && plugin["forceDisabled"] != true;
            let mut row = json!({
                "name": id,
                "enabled": enabled,
                "scope": if builtin { "builtin" } else if global { "user" } else { "project" },
                "source": "antigravity",
                // One of the person's own, in `~/.gemini/config/plugins`:
                // those are the ones the CLI installed and took out.
                "managed": global && !builtin && plugin["forceDisabled"] != true && plain(&id),
            });
            let named = text(plugin, "displayName").or_else(|| text(plugin, "name"));
            let described = text(plugin, "description");
            row["description"] = match (named.filter(|name| *name != id), described) {
                (Some(name), Some(description)) => json!(format!("{name}: {description}")),
                (Some(text), None) | (None, Some(text)) => json!(text),
                (None, None) => Value::Null,
            };
            if let Some(version) = text(plugin, "version") {
                row["version"] = json!(version);
            }
            if let Some(catalog_id) = plugin
                .pointer("/installedFrom/id")
                .or_else(|| plugin.pointer("/userConfig/installedFrom/id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                row["catalogId"] = json!(catalog_id);
            }
            if let Some(marketplace) = plugin
                .pointer("/installedFrom/marketplace")
                .or_else(|| plugin.pointer("/userConfig/installedFrom/marketplace"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                row["marketplace"] = json!(marketplace);
            }
            Some(row)
        })
        .collect())
}

fn mcp_rows(listed: &Value) -> Result<Vec<Value>, String> {
    let states = match listed.get("states") {
        None => return Ok(Vec::new()),
        Some(states) => states
            .as_array()
            .ok_or("Antigravity listed no MCP servers")?,
    };
    Ok(states
        .iter()
        .take(ROW_LIMIT)
        .filter_map(|state| {
            let spec = &state["spec"];
            let name = text(spec, "serverName")?;
            let of_plugin = text(spec, "pluginName").is_some();
            let tools: Vec<Value> = state["tools"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|tool| {
                    let name = text(tool, "originalName").or_else(|| text(tool, "name"))?;
                    Some(match text(tool, "description") {
                        Some(description) => json!({"name": name, "description": description}),
                        None => json!({"name": name}),
                    })
                })
                .collect();
            Some(json!({
                "name": name,
                "enabled": spec["disabled"] != true,
                "scope": if of_plugin { "plugin" } else { "user" },
                "managed": !of_plugin && plain(&name),
                "tools": tools,
            }))
        })
        .collect())
}

/// A hooks file's handlers for one named hook, flattened as the CLI's own
/// `/hooks` listing gave them: the event, the tools it matches, the command.
fn hook_actions(file: &Value, name: &str) -> Vec<Value> {
    let mut actions = Vec::new();
    let Some(hook) = file.get(name).and_then(Value::as_object) else {
        return actions;
    };
    for event in [
        "PreToolUse",
        "PostToolUse",
        "PreInvocation",
        "PostInvocation",
        "Stop",
    ] {
        for handler in hook
            .get(event)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            // Tool events group their handlers under a matcher; the others
            // list them directly.
            let matcher = handler["matcher"].as_str().filter(|m| !m.is_empty());
            let grouped = handler["hooks"].as_array();
            for handler in grouped.map_or_else(|| vec![handler], |hooks| hooks.iter().collect()) {
                let Some(command) = handler["command"].as_str() else {
                    continue;
                };
                let mut action = json!({"event": event, "type": "command", "command": command});
                if let Some(matcher) = matcher {
                    action["matcher"] = json!(matcher);
                }
                actions.push(action);
            }
        }
    }
    actions
}

fn hooks_file(path: &Path) -> Option<Value> {
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(HOOKS_FILE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > HOOKS_FILE_LIMIT {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn hook_rows(states: &Value) -> Result<Vec<Value>, String> {
    let listed = match states.get("states") {
        None => return Ok(Vec::new()),
        Some(states) => states
            .as_array()
            .ok_or("Antigravity listed no customizations")?,
    };
    Ok(listed
        .iter()
        .filter(|state| state["type"] == "REFRESH_CUSTOMIZATION_TYPE_HOOKS")
        // With no hooks file the server lists one row that only says hooks
        // are on: it names no file, and is not a hook.
        .filter(|state| text(state, "path").is_some())
        .take(ROW_LIMIT)
        .filter_map(|state| {
            let name = text(state, "name")?;
            let path = text(state, "path")?;
            let actions = hooks_file(Path::new(&path))
                .map(|file| hook_actions(&file, &name))
                .unwrap_or_default();
            Some(json!({
                "name": name,
                "enabled": state["status"] != "STATUS_DISABLED",
                "source": path,
                "actions": actions,
            }))
        })
        .collect())
}

/// Everything Antigravity has for `workspace`, as its server loads it.
pub(crate) async fn inventory(workspace: &AgentPath) -> Result<Inventory, String> {
    let client = shared().client().await?;
    let folder = policy::file_uri(workspace.as_str())?;
    let scoped = json!({"workspaceUris": [folder.as_str()]});
    let empty = json!({});
    let (skills, plugins, mcp, states) = tokio::join!(
        client.call("GetAllSkills", &scoped),
        client.call("GetAllPlugins", &scoped),
        client.call("GetMcpServerStates", &empty),
        client.call("GetCustomizationStates", &scoped),
    );
    Ok(Inventory {
        skills: match (&skills, &states) {
            (Ok(skills), Ok(states)) => skill_rows(skills, states),
            (Ok(skills), Err(_)) => skill_rows(skills, &Value::Null),
            (Err(error), _) => Err(error.clone()),
        },
        plugins: plugins.and_then(|listed| plugin_rows(&listed)),
        mcp: mcp.and_then(|listed| mcp_rows(&listed)),
        hooks: states.and_then(|states| hook_rows(&states)),
    })
}

/// The directory names of the person's own plugins, for telling an
/// installation apart from what was there.
pub(crate) async fn plugin_names(workspace: &AgentPath) -> Option<Vec<String>> {
    let rows = inventory(workspace).await.ok()?.plugins.ok()?;
    Some(
        rows.iter()
            .filter_map(|row| row["name"].as_str().map(str::to_owned))
            .collect(),
    )
}

pub(crate) async fn switch_mcp(name: &str, enabled: bool) -> Result<(), String> {
    if !plain(name) {
        return Err("Invalid MCP server name.".into());
    }
    shared()
        .client()
        .await?
        .call_with_timeout(
            "ToggleMcpServer",
            &json!({"serverName": name, "enabled": enabled}),
            CHANGE_DEADLINE,
        )
        .await
        .map(|_| ())
}

pub(crate) async fn switch_plugin(id: &str, enabled: bool) -> Result<(), String> {
    if !plain(id) {
        return Err("Invalid plugin name.".into());
    }
    // The one entry, as the server's own app sends it: the server merges it
    // into `config.json` and keeps the rest (measured: `userSettings` stayed).
    shared()
        .client()
        .await?
        .call_with_timeout(
            "JetboxWriteState",
            &json!({"userConfig": {"plugins": {id: {"enabled": enabled}}}}),
            CHANGE_DEADLINE,
        )
        .await
        .map(|_| ())
}

pub(crate) async fn remove_plugin(id: &str) -> Result<(), String> {
    if !plain(id) {
        return Err("Invalid plugin name.".into());
    }
    let answer = shared()
        .client()
        .await?
        .call_with_timeout("DeletePlugin", &json!({"pluginId": id}), CHANGE_DEADLINE)
        .await?;
    if answer["success"] == false {
        return Err("Antigravity did not delete the plugin.".into());
    }
    Ok(())
}

fn config_folder() -> PathBuf {
    shared().config_folder()
}

/// `mcp_config.json` as an object. A file that is missing or empty holds no
/// server; one that is not an object is left alone.
fn read_mcp(path: &Path) -> Result<Map<String, Value>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return Err(UNREADABLE.into()),
    };
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(config))
            if config
                .get("mcpServers")
                .is_none_or(|servers| servers.is_object()) =>
        {
            Ok(config)
        }
        _ => Err(UNREADABLE.into()),
    }
}

/// Written whole beside the file and moved into place, so that neither the
/// server nor a crash meets half of it.
fn write_mcp(path: &Path, config: &Map<String, Value>) -> Result<(), String> {
    const FAILED: &str = UNWRITTEN;
    let folder = path.parent().ok_or("Invalid configuration path")?;
    std::fs::create_dir_all(folder).map_err(|_| FAILED)?;
    let mut text = serde_json::to_string_pretty(config).map_err(|_| FAILED)?;
    text.push('\n');
    crate::atomic_file::write(path, text.as_bytes()).map_err(|_| FAILED.into())
}

fn mcp_entry(server: &McpServerSpec) -> Value {
    let pairs = |values: &[synchord_protocol::McpNamedValue]| {
        values
            .iter()
            .map(|value| (value.name.clone(), json!(value.value)))
            .collect::<Map<String, Value>>()
    };
    match server {
        McpServerSpec::Stdio { command, args, env } => {
            let mut entry = json!({"command": command});
            if !args.is_empty() {
                entry["args"] = json!(args);
            }
            if !env.is_empty() {
                entry["env"] = Value::Object(pairs(env));
            }
            entry
        }
        McpServerSpec::Http { url, headers } => {
            let mut entry = json!({"serverUrl": url});
            if !headers.is_empty() {
                entry["headers"] = Value::Object(pairs(headers));
            }
            entry
        }
    }
}

async fn reload_mcp() -> Result<(), String> {
    shared()
        .client()
        .await?
        .call_with_timeout("RefreshMcpServers", &json!({}), CHANGE_DEADLINE)
        .await
        .map(|_| ())
}

/// Puts a server into `mcp_config.json` under a name it does not hold yet.
pub(crate) async fn add_mcp(name: &str, server: &McpServerSpec) -> Result<(), String> {
    if !plain(name) {
        return Err("Invalid MCP server name.".into());
    }
    let path = config_folder().join("mcp_config.json");
    let mut config = read_mcp(&path)?;
    let servers = config
        .entry("mcpServers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or(UNREADABLE)?;
    if servers.contains_key(name) {
        return Err(format!(
            "An MCP server named '{name}' is already configured. Remove it first, or choose another name."
        ));
    }
    servers.insert(name.to_owned(), mcp_entry(server));
    write_mcp(&path, &config)?;
    reload_mcp().await
}

/// Takes a server out of `mcp_config.json`; its other servers stay as written.
pub(crate) async fn remove_mcp(name: &str) -> Result<(), String> {
    if !plain(name) {
        return Err("Invalid MCP server name.".into());
    }
    let path = config_folder().join("mcp_config.json");
    let mut config = read_mcp(&path)?;
    let removed = config
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .and_then(|servers| servers.remove(name));
    if removed.is_none() {
        return Err(NOT_HELD.into());
    }
    write_mcp(&path, &config)?;
    reload_mcp().await
}

/// Copies a tree of ordinary files. A link, or anything else that is not a
/// file or a folder, refuses the whole plugin: nothing outside the folder
/// the person named is to be brought in under its name.
fn copy_tree(from: &Path, to: &Path, files: &mut usize, bytes: &mut u64) -> Result<(), String> {
    let refused = || FOLDER_REFUSED.to_owned();
    std::fs::create_dir(to).map_err(|_| refused())?;
    for entry in std::fs::read_dir(from).map_err(|_| refused())? {
        let entry = entry.map_err(|_| refused())?;
        let kind = entry.file_type().map_err(|_| refused())?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target, files, bytes)?;
        } else if kind.is_file() {
            *files += 1;
            *bytes += entry.metadata().map_err(|_| refused())?.len();
            if *files > PLUGIN_FILES || *bytes > PLUGIN_BYTES {
                return Err(
                    "That folder is too large to be a plugin: more than 4,000 files or 64 MiB."
                        .into(),
                );
            }
            std::fs::copy(entry.path(), &target).map_err(|_| refused())?;
        } else {
            return Err(refused());
        }
    }
    Ok(())
}

/// Installs the plugin in `folder` as the CLI's `plugin install <folder>`
/// did: a copy under `~/.gemini/config/plugins/`, named as its `plugin.json`
/// names it, or as its folder is named. Answers the name it was given.
pub(crate) fn install_plugin(folder: &Path) -> Result<String, String> {
    let refused = || FOLDER_REFUSED.to_owned();
    if !folder.is_absolute()
        || folder
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(refused());
    }
    let manifest: Value = std::fs::read(folder.join("plugin.json"))
        .ok()
        .filter(|bytes| bytes.len() <= 1024 * 1024)
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(Value::is_object)
        .ok_or_else(refused)?;
    let name = text(&manifest, "name")
        .or_else(|| {
            folder
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
        })
        .filter(|name| {
            plain(name)
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
        .ok_or_else(refused)?;
    let plugins = config_folder().join("plugins");
    let target = plugins.join(&name);
    if target.exists() || folder.starts_with(&plugins) {
        return Err(PLUGIN_EXISTS.into());
    }
    std::fs::create_dir_all(&plugins).map_err(|_| refused())?;
    // Copied under another name and moved into place: the server scans this
    // folder, and must not find half a plugin.
    let staged = plugins.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4()));
    let copied = copy_tree(folder, &staged, &mut 0, &mut 0)
        .and_then(|()| std::fs::rename(&staged, &target).map_err(|_| refused()));
    if copied.is_err() {
        let _ = std::fs::remove_dir_all(&staged);
    }
    copied.map(|()| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_carry_names_states_and_scopes_and_nothing_a_server_was_launched_with() {
        // Shapes recorded from 2.19.1 on 2026-10-07.
        let states = json!({"states": [
            {"type": "REFRESH_CUSTOMIZATION_TYPE_SKILL", "name": "ws-skill", "path": "/w/.agents/skills/ws-skill/SKILL.md", "scope": "SCOPE_WORKSPACE", "status": "STATUS_ENABLED"},
            {"type": "REFRESH_CUSTOMIZATION_TYPE_HOOKS", "name": "hooks", "status": "STATUS_ENABLED"},
        ]});
        let skills = skill_rows(
            &json!({"skills": [
                {"path": "/h/.gemini/antigravity-synchord/builtin/skills/plugin/SKILL.md", "name": "plugin", "description": "How to manage plugins", "isBuiltin": true, "scope": {"globalScope": {}}, "discoveryCategory": "DISCOVERY_CATEGORY_BUILTIN", "content": "PRIVATE_SKILL_TEXT"},
                {"path": "/w/.agents/skills/ws-skill/SKILL.md", "name": "ws-skill", "description": "Kept with the workspace.", "scope": {"localScope": {}}},
                {"path": "/h/.gemini/config/plugins/p/skills/s/SKILL.md", "name": "s", "scope": {"globalScope": {}}, "pluginName": "p"},
                {"path": "/h/.gemini/config/skills/mine/SKILL.md", "name": "mine", "scope": {"globalScope": {}}},
            ]}),
            &states,
        )
        .unwrap();
        assert_eq!(
            skills,
            [
                json!({"name": "plugin", "scope": "builtin", "description": "How to manage plugins"}),
                json!({"name": "ws-skill", "scope": "project", "description": "Kept with the workspace.", "enabled": true}),
                json!({"name": "s", "scope": "plugin"}),
                json!({"name": "mine", "scope": "user"}),
            ]
        );

        let plugins = plugin_rows(&json!({"plugins": [
            {"name": "probe-plugin", "path": "file:///h/.gemini/config/plugins/probe-plugin", "isGlobal": true, "disabled": true, "description": "A plugin.", "userConfig": {"enabled": false}, "version": "0.1.0"},
            {"name": "Shown Name", "path": "file:///w/.agents/plugins/kept-here", "description": "With the workspace."},
            {"name": "shipped", "path": "file:///h/.gemini/antigravity-synchord/builtin/plugins/shipped", "isGlobal": true, "isBuiltin": true, "disabled": true},
        ]}))
        .unwrap();
        assert_eq!(plugins[0]["name"], "probe-plugin");
        assert_eq!(plugins[0]["enabled"], false);
        assert_eq!(plugins[0]["managed"], true);
        assert_eq!(plugins[0]["version"], "0.1.0");
        assert_eq!(plugins[0]["description"], "A plugin.");
        // Known by its folder; what it calls itself is said beside it.
        assert_eq!(plugins[1]["name"], "kept-here");
        assert_eq!(plugins[1]["description"], "Shown Name: With the workspace.");
        assert_eq!(
            (&plugins[1]["scope"], &plugins[1]["managed"]),
            (&json!("project"), &json!(false))
        );
        assert_eq!(
            (&plugins[2]["scope"], &plugins[2]["managed"]),
            (&json!("builtin"), &json!(false))
        );

        let mcp = mcp_rows(&json!({"states": [
            {"spec": {"serverName": "probe-tools", "command": "/secret/bin", "env": {"TOKEN": "PRIVATE_ENV"}, "serverIndex": 2}, "status": "MCP_SERVER_STATUS_READY",
             "tools": [{"name": "probe_echo", "description": "Echo the text given."}]},
            {"spec": {"serverName": "probe-http", "serverUrl": "https://example.invalid/mcp?key=PRIVATE_URL", "headers": {"Authorization": "PRIVATE_HEADER"}, "disabled": true},
             "status": "MCP_SERVER_STATUS_ERROR", "error": "PRIVATE_ERROR"},
            {"spec": {"serverName": "of-a-plugin", "command": "x", "pluginName": "p"}},
        ]}))
        .unwrap();
        assert_eq!(
            mcp,
            [
                json!({"name": "probe-tools", "enabled": true, "scope": "user", "managed": true, "tools": [{"name": "probe_echo", "description": "Echo the text given."}]}),
                json!({"name": "probe-http", "enabled": false, "scope": "user", "managed": true, "tools": []}),
                json!({"name": "of-a-plugin", "enabled": true, "scope": "plugin", "managed": false, "tools": []}),
            ]
        );
        let all = serde_json::to_string(&(skills, plugins, mcp)).unwrap();
        assert!(!all.contains("PRIVATE"), "{all}");
        // The row that only says hooks are on is not a hook.
        assert!(hook_rows(&states).unwrap().is_empty());
        // Nothing listed is an empty list, not a failure.
        assert!(plugin_rows(&json!({})).unwrap().is_empty());
        assert!(mcp_rows(&json!({})).unwrap().is_empty());
    }

    #[test]
    fn a_hooks_file_is_read_as_the_cli_listed_it() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("hooks.json");
        std::fs::write(
            &file,
            r#"{"lint-checker": {"PostToolUse": [{"matcher": "run_command", "hooks": [{"type": "command", "command": "./lint.sh", "timeout": 10}]}],
                                 "Stop": [{"type": "command", "command": "./report.sh"}]},
                "safety-gate": {"enabled": false, "PreToolUse": [{"matcher": "run_command", "hooks": [{"command": "./check.sh"}]}]}}"#,
        )
        .unwrap();
        let path = file.to_string_lossy();
        let rows = hook_rows(&json!({"states": [
            {"type": "REFRESH_CUSTOMIZATION_TYPE_HOOKS", "name": "lint-checker", "path": path, "scope": "SCOPE_WORKSPACE", "status": "STATUS_ENABLED"},
            {"type": "REFRESH_CUSTOMIZATION_TYPE_HOOKS", "name": "safety-gate", "path": path, "scope": "SCOPE_WORKSPACE", "status": "STATUS_DISABLED"},
            {"type": "REFRESH_CUSTOMIZATION_TYPE_HOOKS", "name": "gone", "path": root.path().join("missing.json").to_string_lossy(), "status": "STATUS_ENABLED"},
            {"type": "REFRESH_CUSTOMIZATION_TYPE_SKILL", "name": "not-a-hook", "path": path},
        ]}))
        .unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["enabled"], true);
        assert_eq!(
            rows[0]["actions"],
            json!([
                {"event": "PostToolUse", "type": "command", "command": "./lint.sh", "matcher": "run_command"},
                {"event": "Stop", "type": "command", "command": "./report.sh"},
            ])
        );
        assert_eq!(rows[1]["enabled"], false);
        assert_eq!(rows[1]["actions"][0]["event"], "PreToolUse");
        // Listed by the server though its file cannot be read: named, with nothing to say.
        assert_eq!(rows[2]["actions"], json!([]));
    }

    #[test]
    fn the_mcp_file_keeps_what_it_held_and_an_unreadable_one_is_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config/mcp_config.json");
        // Missing, and empty as the user's own was: no server.
        assert!(read_mcp(&path).unwrap().is_empty());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
        assert!(read_mcp(&path).unwrap().is_empty());

        std::fs::write(&path, r#"{"mcpServers": {"kept": {"command": "x", "env": {"A": "1"}, "disabledTools": ["t"]}}, "other": true}"#).unwrap();
        let mut config = read_mcp(&path).unwrap();
        let stdio = McpServerSpec::Stdio {
            command: "/bin/cat".into(),
            args: vec!["-u".into()],
            env: vec![synchord_protocol::McpNamedValue {
                name: "PROBE".into(),
                value: "1".into(),
            }],
        };
        let http = McpServerSpec::Http {
            url: "https://example.invalid/mcp".into(),
            headers: vec![synchord_protocol::McpNamedValue {
                name: "X-Probe".into(),
                value: "1".into(),
            }],
        };
        let servers = config["mcpServers"].as_object_mut().unwrap();
        servers.insert("local".into(), mcp_entry(&stdio));
        servers.insert("remote".into(), mcp_entry(&http));
        write_mcp(&path, &config).unwrap();
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            written,
            json!({"mcpServers": {
                "kept": {"command": "x", "env": {"A": "1"}, "disabledTools": ["t"]},
                "local": {"command": "/bin/cat", "args": ["-u"], "env": {"PROBE": "1"}},
                "remote": {"serverUrl": "https://example.invalid/mcp", "headers": {"X-Probe": "1"}},
            }, "other": true})
        );
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1,
            "nothing staged is left"
        );

        for unreadable in ["{ not json", "[]", r#"{"mcpServers": []}"#] {
            std::fs::write(&path, unreadable).unwrap();
            assert_eq!(read_mcp(&path).unwrap_err(), UNREADABLE);
        }
    }

    #[test]
    fn names_are_one_plain_path_segment() {
        for name in ["probe-plugin", "a.b_c", "名字"] {
            assert!(plain(name), "{name}");
        }
        for name in ["", ".", "..", "a/b", "a\\b", "-flag", "a\nb"] {
            assert!(!plain(name), "{name:?}");
        }
        assert_eq!(
            directory("file:///h/.gemini/config/plugins/probe-plugin").as_deref(),
            Some("probe-plugin")
        );
        assert_eq!(
            directory("/w/.agents/plugins/kept-here/").as_deref(),
            Some("kept-here")
        );
        assert_eq!(
            directory("file:///C:/Users/me/.gemini/config/plugins/probe-plugin").as_deref(),
            Some("probe-plugin")
        );
        assert_eq!(
            directory(r"C:\Users\me\.agents\plugins\kept-here\").as_deref(),
            Some("kept-here")
        );
    }

    #[test]
    fn windows_skill_states_match_across_slash_and_backslash_paths() {
        // Shapes recorded on Windows 2.22.0: GetAllSkills uses `\`
        // while GetCustomizationStates uses `/`.
        let states = json!({"states": [
            {"type": "REFRESH_CUSTOMIZATION_TYPE_SKILL", "name": "ws-skill", "path": "C:/Users/me/work/.agents/skills/ws-skill/SKILL.md", "status": "STATUS_ENABLED"},
            {"type": "REFRESH_CUSTOMIZATION_TYPE_SKILL", "name": "muted", "path": "c:/Users/me/.gemini/config/skills/muted/SKILL.md", "status": "STATUS_DISABLED"},
        ]});
        let skills = skill_rows(
            &json!({"skills": [
                {"path": r"C:\Users\me\work\.agents\skills\ws-skill\SKILL.md", "name": "ws-skill", "scope": {"localScope": {}}},
                {"path": r"C:\Users\me\.gemini\config\skills\muted\SKILL.md", "name": "muted", "scope": {"globalScope": {}}},
            ]}),
            &states,
        )
        .unwrap();
        assert_eq!(
            skills,
            [
                json!({"name": "ws-skill", "scope": "project", "enabled": true}),
                json!({"name": "muted", "scope": "user", "enabled": false}),
            ]
        );
    }
}

#[cfg(test)]
#[test]
fn mcp_replacement_survives_process_kills() {
    crate::state_crash_tests::file(|root, generation| {
        let path = root.join("mcp_config.json");
        let config =
            serde_json::from_value(json!({"mcpServers":{},"kept":generation.repeat(16 * 1024)}))
                .unwrap();
        write_mcp(&path, &config).unwrap();
        path
    });
}
