//! Claude Code's settings files, read and changed in place: everything in a
//! file stays as it was, in its order, and a file that is not a JSON object is
//! never rewritten. The permission rules editor and `/memory`'s auto memory
//! switch change these files themselves, as Claude Code's own dialogs do; a
//! running Claude Code follows them at once.
mod controls;
mod probe_layer;

pub(crate) use probe_layer::{PROBE_LAYER, without_probe_layer};

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

/// Larger than any settings file a person writes; one larger is not read.
const MAX_SETTINGS_BYTES: u64 = 4 * 1024 * 1024;

/// A JSON value whose objects keep their keys in the order they were
/// written, so a changed file differs from before only in what changed.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    Number(serde_json::Number),
    String(String),
    Array(Vec<Json>),
    Object(IndexMap<String, Json>),
}

pub(crate) type Settings = IndexMap<String, Json>;

/// Claude Code's configuration folder: `CLAUDE_CONFIG_DIR`, or `~/.claude`.
pub(crate) fn config_dir() -> Option<PathBuf> {
    crate::native_history::claude::config_dir()
}

/// The person's own settings, which apply in every workspace.
pub(crate) fn user_settings_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("settings.json"))
}

/// What a settings file holds, or why it could not be read.
pub(crate) fn load(path: &Path) -> Result<Option<Settings>, String> {
    match fs::metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("It could not be read.".into()),
        Ok(metadata) if !metadata.is_file() => return Err("It is not a file.".into()),
        Ok(metadata) if metadata.len() > MAX_SETTINGS_BYTES => {
            return Err("It is too large to be a settings file.".into());
        }
        Ok(_) => {}
    }
    let text = fs::read_to_string(path).map_err(|_| "It could not be read.".to_owned())?;
    // A byte-order mark, as Windows PowerShell 5 writes one: Claude Code
    // reads past it, so this does too.
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if text.trim().is_empty() {
        return Ok(Some(IndexMap::new()));
    }
    match serde_json::from_str::<Json>(text) {
        Ok(Json::Object(object)) => Ok(Some(object)),
        Ok(_) => Err("It does not hold a JSON object.".into()),
        Err(_) => Err("It is not valid JSON.".into()),
    }
}

/// The strings of a list, leaving out anything else in it.
pub(crate) fn strings(value: Option<&Json>) -> Vec<String> {
    match value {
        Some(Json::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Json::String(text) => Some(text.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Written whole beside it and then moved into place, so a crash leaves the
/// old file or the new one; with the old file's permissions.
pub(crate) fn write(path: &Path, settings: &Json) -> io::Result<()> {
    let mut text = serde_json::to_string_pretty(settings).map_err(io::Error::other)?;
    text.push('\n');
    replace_file(path, text.as_bytes())
}

/// The file a link at `path` names, or `path` itself: Claude Code writes
/// through a settings link (a dotfiles checkout), so a change here lands
/// in the file the link names and the link stays a link.
fn resolved_target(path: &Path) -> PathBuf {
    if fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        if let Ok(target) = fs::canonicalize(path) {
            return target;
        }
        if let Ok(target) = fs::read_link(path) {
            if target.is_absolute() {
                return target;
            }
            return match path.parent() {
                Some(folder) => folder.join(&target),
                None => target,
            };
        }
    }
    path.to_path_buf()
}

/// `bytes` in place of the file at `path`, written beside it and moved into
/// place, keeping the old file's permissions; its folder is created if need
/// be.
pub(crate) fn replace_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let target = resolved_target(path);
    let path = target.as_path();
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(folder)?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temporary = folder.join(format!(
        ".{name}.synchord-{}",
        uuid::Uuid::new_v4().simple()
    ));
    crate::atomic_file::replace(&temporary, path, |file| {
        if let Ok(metadata) = fs::metadata(path) {
            file.set_permissions(metadata.permissions())?;
        }
        crate::atomic_file::write_bytes(file, bytes, path)
    })
}

/// One top-level setting removed from the file at `path`, with everything
/// else left as it was. Whether anything changed.
pub(crate) fn remove_value(path: &Path, key: &str) -> Result<bool, String> {
    crate::settings_files::editing(path, || {
        let mut settings = load(path)
            .map_err(|reason| format!("{} was not changed. {reason}", path.display()))?
            .unwrap_or_default();
        if settings.shift_remove(key).is_none() {
            return Ok(false);
        }
        write(path, &Json::Object(settings))
            .map_err(|error| format!("{} could not be written: {error}", path.display()))?;
        Ok(true)
    })
}

/// Keys whose values never travel through the settings service: they can
/// hold credentials (`env`, `apiKeyHelper`) or permission rules, which
/// Synchord's own editors own. They are omitted from every reading and
/// can never be written here.
pub(crate) fn is_sensitive(key: &str) -> bool {
    matches!(key, "env" | "apiKeyHelper" | "permissions")
}

/// The settings file a scope names, for a conversation in `workspace`.
pub(crate) fn scope_path(
    scope: synchord_protocol::ClaudeSettingScope,
    workspace: &Path,
) -> Option<PathBuf> {
    use synchord_protocol::ClaudeSettingScope;
    match scope {
        ClaudeSettingScope::User => user_settings_path(),
        ClaudeSettingScope::Project => Some(workspace.join(".claude").join("settings.json")),
        ClaudeSettingScope::Local => Some(workspace.join(".claude").join("settings.local.json")),
    }
}

/// The keys Claude Code 2.1.300 accepts, measured from its settings
/// schema (each key's validator and description in the installed binary): `M()` boolean, `o()` string, `v()` integer, `B([...])`
/// enum, `T(o())` string list. Only these can be written, each to any of
/// the three files Claude Code composes for a folder; keys that execute
/// commands or hold credentials (`hooks`, `statusLine`, `env`,
/// `apiKeyHelper`, `permissions`) are not offered. Five more from 2.1.329's
/// schema (the person's picks): `attribution` an object of two
/// texts and a switch, `skillOverrides` a skill's name to one of four
/// listings, `plansDirectory`, `autoContinueAtUsageLimit` and the
/// auto-compact window (an integer of at least 100000).
pub(crate) fn catalog() -> Vec<synchord_protocol::ClaudeSettingKey> {
    use synchord_protocol::{ClaudeSettingKey, ClaudeSettingScope};
    let all = [
        ClaudeSettingScope::User,
        ClaudeSettingScope::Project,
        ClaudeSettingScope::Local,
    ];
    let key = |name: &str,
               kind: &str,
               description: &str,
               default: Option<serde_json::Value>,
               choices: &[&str]| ClaudeSettingKey {
        key: name.to_owned(),
        kind: kind.to_owned(),
        description: description.to_owned(),
        default_value: default,
        choices: choices.iter().map(|choice| choice.to_string()).collect(),
        scopes: all.to_vec(),
        fields: Vec::new(),
    };
    let boolean = |name: &str, description: &str, default: Option<bool>| {
        key(
            name,
            "boolean",
            description,
            default.map(serde_json::Value::Bool),
            &[],
        )
    };
    vec![
        boolean(
            "showThinkingSummaries",
            "Request API-side thinking summaries and show them in the conversation and in the transcript view (ctrl+o). Set explicitly to override the default for your install.",
            Some(false),
        ),
        boolean(
            "alwaysThinkingEnabled",
            "When false, thinking is disabled. When absent or true, thinking is enabled automatically for supported models.",
            Some(true),
        ),
        boolean(
            "autoMemoryEnabled",
            "Enable auto-memory for this project. When false, Claude will not read from or write to the auto-memory directory.",
            Some(true),
        ),
        boolean(
            "enableWorkflows",
            "Enable or disable the Workflows feature for this user. Unset = default by plan once the feature is available.",
            None,
        ),
        boolean(
            "autoCompactEnabled",
            "Automatically compact conversation when context fills",
            None,
        ),
        boolean(
            "disableAllHooks",
            "Disable all hooks and statusLine execution: the hooks defined in settings files and by installed plugins.",
            Some(false),
        ),
        boolean(
            "includeCoAuthoredBy",
            "Deprecated: Use attribution instead. Whether to include Claude's co-authored by attribution in commits and PRs (defaults to true)",
            Some(true),
        ),
        boolean(
            "includeGitInstructions",
            "Include built-in commit and PR workflow instructions in Claude's system prompt (default: true)",
            Some(true),
        ),
        boolean(
            "respectGitignore",
            "Whether file picker should respect .gitignore files (default: true). Note: .ignore files are always respected.",
            Some(true),
        ),
        boolean(
            "spinnerTipsEnabled",
            "Whether to show tips in the spinner",
            None,
        ),
        boolean(
            "syntaxHighlightingDisabled",
            "Whether to disable syntax highlighting in diffs",
            Some(false),
        ),
        boolean(
            "prefersReducedMotion",
            "Reduce or disable animations for accessibility (spinner shimmer, flash effects, etc.)",
            Some(false),
        ),
        boolean(
            "autoScrollEnabled",
            "Auto-scroll the conversation view to bottom (fullscreen mode only)",
            None,
        ),
        boolean(
            "fileCheckpointingEnabled",
            "Snapshot files before edits so /rewind can restore them",
            None,
        ),
        boolean(
            "todoFeatureEnabled",
            "Enable the todo / task tracking panel",
            None,
        ),
        boolean(
            "terminalProgressBarEnabled",
            "Emit OSC 9;4 progress sequences during long operations",
            None,
        ),
        boolean(
            "inputNeededNotifEnabled",
            "Push to mobile when a permission prompt or question is waiting",
            None,
        ),
        boolean(
            "agentPushNotifEnabled",
            "Allow Claude to push proactive mobile notifications",
            None,
        ),
        boolean(
            "fastMode",
            "When true, fast mode is enabled. When absent or false, fast mode is off.",
            Some(false),
        ),
        key(
            "model",
            "string",
            "Override the default model used by Claude Code",
            None,
            &[],
        ),
        key(
            "outputStyle",
            "string",
            "Controls the output style for assistant responses",
            None,
            &[],
        ),
        key(
            "language",
            "string",
            "Preferred language for Claude responses and voice dictation (e.g., \"japanese\", \"spanish\")",
            None,
            &[],
        ),
        key(
            "advisorModel",
            "string",
            "Advisor model for the server-side advisor tool.",
            None,
            &[],
        ),
        key(
            "autoMemoryDirectory",
            "string",
            "Custom directory path for auto-memory storage.",
            None,
            &[],
        ),
        key(
            "cleanupPeriodDays",
            "integer",
            "Number of days to retain chat transcripts before automatic cleanup (default: 30). Minimum 1.",
            Some(serde_json::json!(30)),
            &[],
        ),
        key(
            "effortLevel",
            "enum",
            "Persisted effort level for supported models.",
            None,
            &["low", "medium", "high", "xhigh"],
        ),
        key(
            "autoUpdatesChannel",
            "enum",
            "Release channel for auto-updates (latest or stable)",
            None,
            &["latest", "stable", "rc"],
        ),
        key(
            "defaultShell",
            "enum",
            "Default shell for input-box ! commands. Defaults to 'bash' on all platforms (no Windows auto-flip).",
            None,
            &["bash", "powershell"],
        ),
        key(
            "viewMode",
            "enum",
            "Default transcript view mode on startup",
            None,
            &["default", "verbose", "focus"],
        ),
        key(
            "workflowSizeGuideline",
            "enum",
            "Advisory size guideline for workflows.",
            None,
            &["unrestricted", "small", "medium", "large"],
        ),
        key(
            "fallbackModel",
            "string_list",
            "Fallback model(s) tried in order when the primary model is overloaded or unavailable. Each element accepts a model name or alias.",
            None,
            &[],
        ),
        key(
            AUTO_COMPACT_WINDOW,
            "integer",
            "Auto-compact window size, in tokens: at least 100000.",
            None,
            &[],
        ),
        key(
            "plansDirectory",
            "string",
            "Custom directory for plan files, relative to project root. If not set, defaults to ~/.claude/plans/",
            None,
            &[],
        ),
        boolean(
            "autoContinueAtUsageLimit",
            "When a claude.ai usage limit stops your session, wait for the limit to reset and continue the task automatically. When off, the limit dialog offers the wait as a choice instead.",
            None,
        ),
        ClaudeSettingKey {
            fields: vec![
                field(
                    "commit",
                    "string",
                    "Attribution text for git commits, including any trailers. Empty string hides attribution.",
                ),
                field(
                    "pr",
                    "string",
                    "Attribution text for pull request descriptions. Empty string hides attribution.",
                ),
                field(
                    "sessionUrl",
                    "boolean",
                    "Whether to append the claude.ai session link to commits and PRs created from web or Remote Control sessions (default: true).",
                ),
            ],
            ..key(
                "attribution",
                "object",
                "Attribution for git commits and pull requests.",
                None,
                &[],
            )
        },
        key(
            "skillOverrides",
            "string_map",
            "Per-skill listing overrides keyed by skill name. \"name-only\" lists the skill without its description; \"user-invocable-only\" hides it from the model but keeps /name; \"off\" hides it from both. Absent = on.",
            None,
            &["on", "name-only", "user-invocable-only", "off"],
        ),
        controls::auto_mode(),
        controls::sandbox(),
    ]
}

/// Claude Code ignores a smaller window (2.1.329's schema: an integer of at
/// least 100000, else unset), so a smaller one is refused here.
const AUTO_COMPACT_WINDOW: &str = "autoCompactWindow";
const AUTO_COMPACT_MINIMUM: i64 = 100_000;

fn field(key: &str, kind: &str, description: &str) -> synchord_protocol::ClaudeSettingField {
    synchord_protocol::ClaudeSettingField {
        key: key.to_owned(),
        kind: kind.to_owned(),
        description: description.to_owned(),
        fields: None,
        choices: None,
        required: None,
    }
}

/// A value checked against its catalogued kind, ready to write. Fails
/// closed: an uncatalogued key or a mistyped value is refused, never
/// coerced.
pub(crate) fn checked_value(
    entry: &synchord_protocol::ClaudeSettingKey,
    value: &serde_json::Value,
) -> Result<Json, String> {
    let wrong = || format!("{} takes a {} value.", entry.key, entry.kind);
    match entry.kind.as_str() {
        "boolean" => value.as_bool().map(Json::Bool).ok_or_else(wrong),
        "string" => value
            .as_str()
            .filter(|text| text.len() <= 4096 && !text.contains('\0'))
            .map(|text| Json::String(text.to_owned()))
            .ok_or_else(wrong),
        "integer" if entry.key == AUTO_COMPACT_WINDOW => value
            .as_i64()
            .filter(|number| *number >= AUTO_COMPACT_MINIMUM)
            .and_then(|number| serde_json::Number::from_i128(i128::from(number)))
            .map(Json::Number)
            .ok_or_else(|| format!("{} is at least {AUTO_COMPACT_MINIMUM} tokens.", entry.key)),
        "integer" => value
            .as_i64()
            .filter(|number| *number >= 1)
            .and_then(|number| serde_json::Number::from_i128(i128::from(number)))
            .map(Json::Number)
            .ok_or_else(wrong),
        "enum" => value
            .as_str()
            .filter(|text| entry.choices.iter().any(|choice| choice == text))
            .map(|text| Json::String(text.to_owned()))
            .ok_or_else(|| format!("{} takes one of: {}.", entry.key, entry.choices.join(", "))),
        "string_list" => value
            .as_array()
            .filter(|items| {
                items.len() <= 64
                    && items
                        .iter()
                        .all(|item| item.as_str().is_some_and(|text| text.len() <= 512))
            })
            .map(|items| {
                Json::Array(
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(|text| Json::String(text.to_owned())))
                        .collect(),
                )
            })
            .ok_or_else(wrong),
        // The top-level unset operation removes a setting. Nested objects
        // can be empty, for example sandbox.network.tlsTerminate = {}.
        "object" => value
            .as_object()
            .filter(|fields| !fields.is_empty() && controls::valid_object(&entry.fields, fields))
            .and_then(ordered)
            .ok_or_else(wrong),
        "string_map" => value
            .as_object()
            .filter(|names| {
                !names.is_empty()
                    && names.len() <= 256
                    && names.iter().all(|(name, choice)| {
                        !name.trim().is_empty()
                            && name.len() <= 256
                            && !name.chars().any(char::is_control)
                            && choice
                                .as_str()
                                .is_some_and(|text| entry.choices.iter().any(|known| known == text))
                    })
            })
            .and_then(ordered)
            .ok_or_else(|| {
                format!(
                    "{} takes names, each with one of: {}.",
                    entry.key,
                    entry.choices.join(", ")
                )
            }),
        _ => Err(format!("{} cannot be written here.", entry.key)),
    }
}

/// An object of plain values, as the file keeps it.
fn ordered(object: &serde_json::Map<String, serde_json::Value>) -> Option<Json> {
    serde_json::from_value(serde_json::Value::Object(object.clone())).ok()
}

/// One top-level setting, written into the file at `path` -- created if it is
/// not there -- with everything else left as it was, while no other change
/// to the file here is (`settings_files::editing`). Whether anything
/// changed.
pub(crate) fn set_value(path: &Path, key: &str, value: Json) -> Result<bool, String> {
    crate::settings_files::editing(path, || {
        let mut settings = load(path)
            .map_err(|reason| format!("{} was not changed. {reason}", path.display()))?
            .unwrap_or_default();
        if settings.get(key) == Some(&value) {
            return Ok(false);
        }
        settings.insert(key.to_owned(), value);
        write(path, &Json::Object(settings))
            .map_err(|error| format!("{} could not be written: {error}", path.display()))?;
        Ok(true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_is_written_in_place_and_the_rest_kept_in_order() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(
            &path,
            "{\n  \"model\": \"opus\",\n  \"autoMemoryEnabled\": true,\n  \"env\": {\"B\": \"2\", \"A\": \"1\"}\n}\n",
        )
        .unwrap();
        assert!(set_value(&path, "autoMemoryEnabled", Json::Bool(false)).unwrap());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"model\": \"opus\",\n  \"autoMemoryEnabled\": false,\n  \"env\": {\n    \"B\": \"2\",\n    \"A\": \"1\"\n  }\n}\n"
        );
        assert!(!set_value(&path, "autoMemoryEnabled", Json::Bool(false)).unwrap());
        // A missing file, and its folder, are created.
        let fresh = root.path().join("config").join("settings.json");
        assert!(set_value(&fresh, "autoMemoryEnabled", Json::Bool(true)).unwrap());
        assert_eq!(
            fs::read_to_string(&fresh).unwrap(),
            "{\n  \"autoMemoryEnabled\": true\n}\n"
        );
        // One Claude Code would not read is left alone.
        fs::write(&path, "[1]").unwrap();
        assert!(set_value(&path, "autoMemoryEnabled", Json::Bool(true)).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "[1]");
    }

    #[test]
    fn a_key_is_removed_and_the_rest_kept() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(
            &path,
            "{\n  \"model\": \"opus\",\n  \"effortLevel\": \"low\"\n}\n",
        )
        .unwrap();
        assert!(remove_value(&path, "effortLevel").unwrap());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"model\": \"opus\"\n}\n"
        );
        assert!(!remove_value(&path, "effortLevel").unwrap());
    }

    #[test]
    fn catalogued_values_are_checked_by_kind() {
        let catalog = catalog();
        let entry = |name: &str| catalog.iter().find(|key| key.key == name).unwrap();
        assert_eq!(
            checked_value(entry("autoMemoryEnabled"), &serde_json::json!(false)).unwrap(),
            Json::Bool(false)
        );
        assert!(checked_value(entry("autoMemoryEnabled"), &serde_json::json!("no")).is_err());
        assert_eq!(
            checked_value(entry("cleanupPeriodDays"), &serde_json::json!(7)).unwrap(),
            Json::Number(serde_json::Number::from(7))
        );
        assert!(checked_value(entry("cleanupPeriodDays"), &serde_json::json!(0)).is_err());
        assert!(checked_value(entry("cleanupPeriodDays"), &serde_json::json!(1.5)).is_err());
        assert_eq!(
            checked_value(entry("effortLevel"), &serde_json::json!("high")).unwrap(),
            Json::String("high".into())
        );
        assert!(checked_value(entry("effortLevel"), &serde_json::json!("ultra")).is_err());
        assert_eq!(
            checked_value(entry("fallbackModel"), &serde_json::json!(["sonnet"])).unwrap(),
            Json::Array(vec![Json::String("sonnet".into())])
        );
        assert!(checked_value(entry("fallbackModel"), &serde_json::json!([1])).is_err());
        // 2.1.329's: the window's floor, the attribution's fields, a skill's listing.
        assert!(checked_value(entry("autoCompactWindow"), &serde_json::json!(500_000)).is_ok());
        assert!(checked_value(entry("autoCompactWindow"), &serde_json::json!(50_000)).is_err());
        let file =
            |value: &serde_json::Value| serde_json::from_value::<Json>(value.clone()).unwrap();
        let attribution = serde_json::json!({"commit": "", "sessionUrl": false});
        assert_eq!(
            checked_value(entry("attribution"), &attribution).unwrap(),
            file(&attribution)
        );
        assert!(checked_value(entry("attribution"), &serde_json::json!({"commit": true})).is_err());
        assert!(checked_value(entry("attribution"), &serde_json::json!({"other": "x"})).is_err());
        assert!(checked_value(entry("attribution"), &serde_json::json!({})).is_err());
        let skills = serde_json::json!({"deploy": "off", "review": "name-only"});
        assert_eq!(
            checked_value(entry("skillOverrides"), &skills).unwrap(),
            file(&skills)
        );
        assert!(
            checked_value(
                entry("skillOverrides"),
                &serde_json::json!({"deploy": "hidden"})
            )
            .is_err()
        );
        assert!(checked_value(entry("skillOverrides"), &serde_json::json!({" ": "off"})).is_err());
        assert!(checked_value(entry("plansDirectory"), &serde_json::json!("plans")).is_ok());
        assert!(checked_value(entry("autoContinueAtUsageLimit"), &serde_json::json!(true)).is_ok());
        // Credentials and permission rules are never offered or echoed.
        assert!(catalog.iter().all(|key| !is_sensitive(&key.key)));
        assert!(is_sensitive("env") && is_sensitive("apiKeyHelper") && is_sensitive("permissions"));
    }
}

#[cfg(test)]
#[test]
fn settings_replacement_survives_process_kills() {
    crate::state_crash_tests::file(|root, generation| {
        let path = root.join("settings.json");
        let bytes =
            serde_json::to_vec(&serde_json::json!({"setting":generation.repeat(16 * 1024)}))
                .unwrap();
        // This wrapper preserves the existing file's permissions.
        replace_file(&path, &bytes).unwrap();
        path
    });
}
