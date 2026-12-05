//! Muse Code's MCP servers. Muse Code 1.4.1 has no command that
//! lists, adds or switches them: they are the `mcpServers` of its user
//! settings, `${XDG_CONFIG_HOME:-$HOME/.config}/muse/settings.json` (an older
//! `mcp_servers` is still read), which its own guidance edits with a JSON
//! parser. Muse Code rewrites that file whole under an exclusive `flock` on
//! `.settings.json.lock` beside it (measured: `muse skills enable` waits while
//! another process holds that lock), so a change here takes the same lock,
//! keeps every other member and replaces the file at once. Only names and
//! switches are reported: commands, URLs, headers and environments stay in
//! the file. Its CLI signs in to a URL server and out again
//! (`sign_in::muse`, `management::run`).

use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use fs2::FileExt;
use serde_json::{Map, Value, json};
use synchord_protocol::{
    AgentKind, ExtensionEntry, ExtensionKind as Kind, ExtensionSection, McpNamedValue,
    McpServerSpec,
};

use super::{ENTRY_LIMIT, INVALID, failed, management, ready};

const SOURCE: &str = "Muse Code settings.json (configuration)";
const KEY: &str = "mcpServers";
const LEGACY: &str = "mcp_servers";
const SIZE_LIMIT: u64 = 1024 * 1024;
/// How long a change waits for Muse Code to finish writing its settings.
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// Muse Code's guidance: with both keys present it drops the whole member.
pub(super) const MIXED: &str = "Muse Code's settings.json has both mcpServers and the older mcp_servers, and Muse Code then loads neither. Keep one of them.";
pub(super) const BUSY: &str = "Muse Code is changing its settings. Try again in a moment.";
pub(super) const UNREADABLE: &str = "Muse Code's settings.json could not be read as JSON.";
pub(super) const UNWRITTEN: &str =
    "Muse Code's settings.json could not be written, so it was left as it was.";

/// Refusals said as they are rather than as a bare failure.
pub(super) fn explained(error: &str) -> bool {
    [MIXED, BUSY, UNREADABLE, UNWRITTEN].contains(&error)
}

fn settings_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("muse").join("settings.json"))
}

/// The settings, or none while Muse Code has written none.
fn load(path: &Path) -> Result<Option<Map<String, Value>>, String> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(UNREADABLE.into()),
    };
    let mut text = String::new();
    file.take(SIZE_LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(|_| UNREADABLE)?;
    match serde_json::from_str(&text) {
        Ok(Value::Object(settings)) if text.len() as u64 <= SIZE_LIMIT => Ok(Some(settings)),
        _ => Err(UNREADABLE.into()),
    }
}

/// The servers Muse Code reads, and whether both keys hold some.
fn servers(settings: &Map<String, Value>) -> (Option<&Value>, bool) {
    match (settings.get(KEY), settings.get(LEGACY)) {
        (Some(servers), Some(_)) => (Some(servers), true),
        (servers, legacy) => (servers.or(legacy), false),
    }
}

/// What `muse mcp login` takes: a URL server without an Authorization
/// header of its own, which it refuses to sign in to.
fn signs_in(server: &Map<String, Value>) -> bool {
    server.get("url").is_some_and(Value::is_string)
        && !server.contains_key("command")
        && !server
            .get("headers")
            .and_then(Value::as_object)
            .is_some_and(|headers| {
                headers
                    .keys()
                    .any(|name| name.eq_ignore_ascii_case("authorization"))
            })
}

pub(super) fn read() -> ExtensionSection {
    let Some(path) = settings_path() else {
        return failed(Kind::McpServers, SOURCE, UNREADABLE.into());
    };
    let settings = match load(&path) {
        Ok(Some(settings)) => settings,
        Ok(None) => return ready(Kind::McpServers, SOURCE, Vec::new()),
        Err(error) => return failed(Kind::McpServers, SOURCE, error),
    };
    let (servers, mixed) = servers(&settings);
    let servers = match servers {
        None => return ready(Kind::McpServers, SOURCE, Vec::new()),
        Some(Value::Object(servers)) => servers,
        Some(_) => return failed(Kind::McpServers, SOURCE, INVALID.into()),
    };
    let mut issues = 0;
    let mut entries = Vec::new();
    for (name, server) in servers {
        if entries.len() > ENTRY_LIMIT {
            break;
        }
        let Some(server) = server.as_object().filter(|_| {
            !name.is_empty() && name.len() <= 256 && !name.chars().any(char::is_control)
        }) else {
            issues += 1;
            continue;
        };
        let status = if server.get("enabled") == Some(&Value::Bool(false)) {
            "disabled"
        } else {
            "enabled"
        };
        let row = json!({"name": name, "signIn": signs_in(server)});
        entries.push(ExtensionEntry {
            name: name.clone(),
            description: None,
            status: Some(status.into()),
            scope: Some("user".into()),
            version: None,
            management: (!mixed)
                .then(|| {
                    management::from_row(AgentKind::Muse, Kind::McpServers, &row, Some(status))
                })
                .flatten(),
            tools: Vec::new(),
            failure: None,
        });
    }
    let mut section = ready(Kind::McpServers, SOURCE, entries);
    management::remove_ambiguous(&mut section);
    section.issue_count = issues;
    if mixed {
        section.detail = Some(MIXED.into());
    }
    section
}

pub(super) enum Change {
    Switch(bool),
    Remove,
    Add(Value),
}

/// The entry Muse Code's guidance writes for a server. `optional`, so that a
/// server failing to start cannot keep Muse Code from starting.
pub(super) fn entry(server: &McpServerSpec) -> Value {
    let pairs = |values: &[McpNamedValue]| {
        Value::Object(
            values
                .iter()
                .map(|value| (value.name.clone(), Value::String(value.value.clone())))
                .collect(),
        )
    };
    let mut entry = match server {
        McpServerSpec::Stdio { command, args, env } => {
            let mut entry = json!({"type": "stdio", "command": command});
            if !args.is_empty() {
                entry["args"] = json!(args);
            }
            if !env.is_empty() {
                entry["env"] = pairs(env);
            }
            entry
        }
        McpServerSpec::Http { url, headers } => {
            let mut entry = json!({"type": "streamable-http", "url": url});
            if !headers.is_empty() {
                entry["headers"] = pairs(headers);
            }
            entry
        }
    };
    entry["mode"] = json!("optional");
    entry
}

pub(super) async fn change(name: &str, change: Change) -> Result<(), String> {
    let name = name.to_owned();
    tokio::task::spawn_blocking(move || edit(&name, change))
        .await
        .map_err(|_| UNWRITTEN.to_owned())?
}

fn edit(name: &str, change: Change) -> Result<(), String> {
    let path = settings_path().ok_or(UNREADABLE)?;
    let directory = path.parent().ok_or(UNREADABLE)?;
    if matches!(change, Change::Add(_)) {
        fs::create_dir_all(directory).map_err(|_| UNWRITTEN)?;
    }
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(".settings.json.lock"))
        .map_err(|_| UNWRITTEN)?;
    let deadline = Instant::now() + LOCK_WAIT;
    while lock.try_lock_exclusive().is_err() {
        if Instant::now() >= deadline {
            return Err(BUSY.into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // A settings file linked from elsewhere stays linked.
    let target = fs::canonicalize(&path).unwrap_or(path);
    let mut settings =
        load(&target)?.unwrap_or_else(|| Map::from_iter([("schema_version".to_owned(), json!(1))]));
    if servers(&settings).1 {
        return Err(MIXED.into());
    }
    // Muse Code's guidance renames the older key in the same edit.
    if let Some(legacy) = settings.remove(LEGACY) {
        settings.insert(KEY.into(), legacy);
    }
    let Value::Object(servers) = settings
        .entry(KEY)
        .or_insert_with(|| Value::Object(Map::new()))
    else {
        return Err(UNREADABLE.into());
    };
    let gone = || "This server is no longer in Muse Code's settings.".to_owned();
    match change {
        Change::Switch(enabled) => {
            let Some(Value::Object(server)) = servers.get_mut(name) else {
                return Err(gone());
            };
            server.insert("enabled".into(), Value::Bool(enabled));
        }
        Change::Remove => {
            servers.remove(name).ok_or_else(gone)?;
        }
        Change::Add(entry) => {
            if servers.contains_key(name) {
                return Err(format!(
                    "An MCP server named '{name}' is already configured. Remove it first, or choose another name."
                ));
            }
            servers.insert(name.into(), entry);
        }
    }
    write(&target, &Value::Object(settings)).map_err(|_| UNWRITTEN.to_owned())
}

/// Replaces the file at once, keeping its permissions.
fn write(target: &Path, settings: &Value) -> io::Result<()> {
    let mut text = serde_json::to_string_pretty(settings)?;
    text.push('\n');
    let directory = target.parent().ok_or(io::ErrorKind::NotFound)?;
    let temporary = directory.join(format!(".settings.json.synchord-{}", uuid::Uuid::new_v4()));
    let written = replace(&temporary, target, text.as_bytes());
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

fn replace(temporary: &Path, target: &Path, text: &[u8]) -> io::Result<()> {
    crate::atomic_file::replace(temporary, target, |file| {
        if let Ok(metadata) = fs::metadata(target) {
            file.set_permissions(metadata.permissions())?;
        }
        crate::atomic_file::write_bytes(file, text, target)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_come_from_either_key_but_not_both() {
        let settings = |value: Value| value.as_object().unwrap().clone();
        let current = settings(json!({"mcpServers": {"a": {}}}));
        assert_eq!(servers(&current), (Some(&json!({"a": {}})), false));
        let older = settings(json!({"mcp_servers": {"b": {}}}));
        assert_eq!(servers(&older), (Some(&json!({"b": {}})), false));
        let both = settings(json!({"mcpServers": {"a": {}}, "mcp_servers": {"b": {}}}));
        assert_eq!(servers(&both), (Some(&json!({"a": {}})), true));
    }

    #[test]
    fn only_a_url_server_without_its_own_authorization_signs_in() {
        let server = |value: Value| value.as_object().unwrap().clone();
        assert!(signs_in(&server(json!({"url": "https://x/mcp"}))));
        assert!(signs_in(&server(
            json!({"url": "https://x/mcp", "headers": {"X-Team": "a"}})
        )));
        assert!(!signs_in(&server(
            json!({"url": "https://x/mcp", "headers": {"authorization": "Bearer t"}})
        )));
        assert!(!signs_in(&server(json!({"command": "npx"}))));
    }

    #[test]
    fn a_new_server_is_written_as_muse_code_documents_it() {
        let stdio = McpServerSpec::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), "server".into()],
            env: vec![McpNamedValue {
                name: "TOKEN".into(),
                value: "t".into(),
            }],
        };
        assert_eq!(
            entry(&stdio),
            json!({"type": "stdio", "command": "npx", "args": ["-y", "server"], "env": {"TOKEN": "t"}, "mode": "optional"})
        );
        let http = McpServerSpec::Http {
            url: "https://x/mcp".into(),
            headers: Vec::new(),
        };
        assert_eq!(
            entry(&http),
            json!({"type": "streamable-http", "url": "https://x/mcp", "mode": "optional"})
        );
    }
}

#[cfg(test)]
#[test]
fn mcp_replacement_survives_process_kills() {
    crate::state_crash_tests::file(|root, generation| {
        let path = root.join("settings.json");
        write(
            &path,
            &serde_json::json!({"mcpServers":{},"kept":generation.repeat(16 * 1024)}),
        )
        .unwrap();
        path
    });
}
