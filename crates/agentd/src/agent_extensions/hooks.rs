//! Hooks: commands an Agent runs on its own events.
//!
//! Codex 0.158.0 lists them with `hooks/list` for the workspace, each with a
//! `key`, its event, matcher and handler, whether it is enabled, and its
//! `trustStatus` (`untrusted`, `trusted`, `modified`, `managed`) against its
//! `currentHash`: Codex runs only trusted hooks. Trusting writes
//! `hooks.state."<key>".trusted_hash`, and `hooks.state."<key>".enabled`
//! switches one (measured in an isolated home, a local measurement).
//! Claude Code's come from `get_settings`, per settings file, and are listed
//! only: it has no switch or trust for a single hook. So are Grok Build's,
//! from `grok inspect --json` (measured on 1.0.41), and Antigravity's, which
//! its desktop server names and whose handlers are read from the hooks file
//! it names (`antigravity_server::extensions`, in the shape its CLI's
//! `/hooks` listed them until 1.10.0): neither changes one.

use std::path::Path;

use serde_json::Value;
use synchord_protocol::{
    AgentKind, AgentPath, ExtensionEntry, ExtensionKind as Kind, ExtensionSection,
};

use super::{ENTRY_LIMIT, INVALID, failed, field, management, ready};

/// What a hook runs, after its matcher: the command's start, or its kind.
fn described(matcher: Option<String>, handler: Option<String>) -> Option<String> {
    match (matcher, handler) {
        (Some(matcher), Some(handler)) => Some(format!("{matcher} · {handler}")),
        (matcher, handler) => matcher.or(handler),
    }
}

pub(crate) fn codex(result: Result<Value, String>) -> ExtensionSection {
    const SOURCE: &str = "Codex hooks/list";
    let value = match result {
        Ok(value) => value,
        Err(error) => return failed(Kind::Hooks, SOURCE, error),
    };
    let Some(lists) = value["data"].as_array() else {
        return failed(Kind::Hooks, SOURCE, INVALID.into());
    };
    let mut issues = 0;
    let mut entries = Vec::new();
    for list in lists {
        issues += list["warnings"].as_array().map_or(0, Vec::len)
            + list["errors"].as_array().map_or(0, Vec::len);
        for row in list["hooks"].as_array().into_iter().flatten() {
            if entries.len() > ENTRY_LIMIT {
                break;
            }
            let Some(event) = field(row, "eventName", 64) else {
                continue;
            };
            let handler = match row["handlerType"].as_str() {
                Some("command") => field(row, "command", 240),
                Some("mcpTool") => Some(format!(
                    "MCP {} · {}",
                    field(row, "server", 128).unwrap_or_default(),
                    field(row, "tool", 128).unwrap_or_default()
                )),
                Some(other) => Some(other.chars().take(32).collect()),
                None => None,
            };
            // Switched off says the most; otherwise whether Codex will run it.
            let status = if row["enabled"] == false {
                "disabled"
            } else {
                match row["trustStatus"].as_str() {
                    Some("untrusted") => "untrusted",
                    Some("modified") => "modified",
                    Some("managed") => "managed",
                    _ => "enabled",
                }
            };
            entries.push(ExtensionEntry {
                name: event,
                description: described(field(row, "matcher", 128), handler),
                status: Some(status.into()),
                scope: field(row, "source", 64),
                version: None,
                management: management::from_row(AgentKind::Codex, Kind::Hooks, row, Some(status)),
                tools: Vec::new(),
                failure: None,
            });
        }
    }
    let mut section = ready(Kind::Hooks, SOURCE, entries);
    section.issue_count = issues;
    section
}

/// Claude Code's settings file, as a scope the page names.
fn claude_scope(source: &str) -> String {
    match source {
        "userSettings" => "user",
        "projectSettings" => "project",
        "localSettings" => "local",
        "policySettings" => "managed",
        other => other,
    }
    .chars()
    .take(64)
    .collect()
}

pub(crate) fn claude(result: Result<Value, String>) -> ExtensionSection {
    const SOURCE: &str = "Claude Code get_settings";
    let settings = match result {
        Ok(settings) => settings,
        Err(error) => return failed(Kind::Hooks, SOURCE, error),
    };
    let off = settings.pointer("/effective/disableAllHooks") == Some(&Value::Bool(true));
    // Each settings file separately, so a row says which holds it; the
    // merged view is the fallback for a build that reports no sources.
    let sources: Vec<(Option<String>, &Value)> = match settings["sources"].as_array() {
        Some(sources) => sources
            .iter()
            .filter_map(|source| {
                let hooks = source.pointer("/settings/hooks")?;
                Some((source["source"].as_str().map(claude_scope), hooks))
            })
            .collect(),
        None => settings
            .pointer("/effective/hooks")
            .map(|hooks| vec![(None, hooks)])
            .unwrap_or_default(),
    };
    let mut entries = Vec::new();
    for (scope, hooks) in sources {
        for (event, groups) in hooks.as_object().into_iter().flatten() {
            for group in groups.as_array().into_iter().flatten() {
                let matcher = field(group, "matcher", 128);
                for hook in group["hooks"].as_array().into_iter().flatten() {
                    if entries.len() > ENTRY_LIMIT {
                        break;
                    }
                    let handler = field(hook, "command", 240)
                        .or_else(|| field(hook, "prompt", 240))
                        .or_else(|| field(hook, "type", 32));
                    entries.push(ExtensionEntry {
                        name: event.chars().take(64).collect(),
                        description: described(matcher.clone(), handler),
                        status: off.then(|| "disabled".into()),
                        scope: scope.clone(),
                        version: None,
                        management: None,
                        tools: Vec::new(),
                        failure: None,
                    });
                }
            }
        }
    }
    let mut section = ready(Kind::Hooks, SOURCE, entries);
    if off {
        section.detail = Some("Hooks are turned off in these settings (disableAllHooks).".into());
    }
    section
}

/// Grok Build runs a project's hooks only in a folder it trusts, and
/// `grok inspect` does not list them before; a conversation in the folder
/// asks the person (`acp_session/grok_trust.rs`).
pub(crate) const GROK_UNTRUSTED: &str = "Grok Build does not trust this folder yet, so it neither runs nor lists the project's own hooks. A Grok Build conversation opened in this folder asks whether to trust it.";

/// Grok Build's: each hook's event, matcher and command, and whose it is.
pub(crate) fn grok(result: Result<Value, String>) -> ExtensionSection {
    const SOURCE: &str = "grok inspect";
    let value = match result {
        Ok(value) => value,
        Err(error) => return failed(Kind::Hooks, SOURCE, error),
    };
    let Some(hooks) = value["hooks"].as_array() else {
        return failed(Kind::Hooks, SOURCE, INVALID.into());
    };
    let entries = hooks
        .iter()
        .take(ENTRY_LIMIT + 1)
        .filter_map(|hook| {
            Some(ExtensionEntry {
                name: field(hook, "event", 64)?,
                description: described(
                    field(hook, "matcher", 128),
                    field(hook, "target", 240).or_else(|| field(hook, "hookType", 32)),
                ),
                status: None,
                scope: field(&hook["source"], "type", 64),
                version: None,
                management: None,
                tools: Vec::new(),
                failure: None,
            })
        })
        .collect();
    let mut section = ready(Kind::Hooks, SOURCE, entries);
    if value["projectTrusted"] == false && value["projectRoot"].is_string() {
        section.detail = Some(GROK_UNTRUSTED.into());
    }
    section
}

/// Antigravity's named hooks, each switched as a whole in its `hooks.json`,
/// with what each of its handlers runs on.
pub(crate) fn antigravity(
    result: Result<Value, String>,
    workspace: &AgentPath,
) -> ExtensionSection {
    const SOURCE: &str = "Antigravity language server";
    let value = match result {
        Ok(value) => value,
        Err(error) => return failed(Kind::Hooks, SOURCE, error),
    };
    let Some(hooks) = value
        .pointer("/command/data/hooks")
        .and_then(Value::as_array)
    else {
        return failed(Kind::Hooks, SOURCE, INVALID.into());
    };
    let entries = hooks
        .iter()
        .take(ENTRY_LIMIT + 1)
        .filter_map(|hook| {
            let handlers: Vec<String> = hook["actions"]
                .as_array()
                .into_iter()
                .flatten()
                .take(8)
                .filter_map(|action| {
                    let event = field(action, "event", 64)?;
                    Some(
                        match described(
                            field(action, "matcher", 128),
                            field(action, "command", 240),
                        ) {
                            Some(rest) => format!("{event} · {rest}"),
                            None => event,
                        },
                    )
                })
                .collect();
            // Kept with the workspace, or the user's.
            let project = field(hook, "source", 4096)
                .is_some_and(|source| Path::new(&source).starts_with(workspace.as_str()));
            Some(ExtensionEntry {
                name: field(hook, "name", 128)?,
                description: (!handlers.is_empty()).then(|| handlers.join("; ")),
                status: hook["enabled"]
                    .as_bool()
                    .map(|enabled| if enabled { "enabled" } else { "disabled" }.into()),
                scope: Some(if project { "project" } else { "user" }.into()),
                version: None,
                management: None,
                tools: Vec::new(),
                failure: None,
            })
        })
        .collect();
    ready(Kind::Hooks, SOURCE, entries)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn codex_hooks_say_whether_codex_will_run_them() {
        let row = |enabled: bool, trust: &str| json!({"key":"/h/hooks.json:pre_tool_use:0:0","eventName":"preToolUse","handlerType":"command","command":"echo checked","matcher":"Bash","enabled":enabled,"trustStatus":trust,"source":"user","currentHash":"sha256:a"});
        let section = codex(Ok(
            json!({"data":[{"cwd":"/w","hooks":[row(true,"untrusted"),row(true,"trusted"),row(false,"untrusted"),row(true,"modified")],"warnings":["late"],"errors":[]}]}),
        ));
        let states: Vec<_> = section
            .entries
            .iter()
            .map(|entry| entry.status.as_deref().unwrap())
            .collect();
        assert_eq!(states, ["untrusted", "enabled", "disabled", "modified"]);
        assert_eq!(section.entries[0].name, "preToolUse");
        assert_eq!(
            section.entries[0].description.as_deref(),
            Some("Bash · echo checked")
        );
        assert_eq!(section.issue_count, 1);
        let actions = |index: usize| {
            section.entries[index]
                .management
                .as_ref()
                .unwrap()
                .actions
                .clone()
        };
        use synchord_protocol::ExtensionAction::{Disable, Enable, Trust};
        assert_eq!(actions(0), [Trust, Disable]);
        assert_eq!(actions(1), [Disable]);
        assert_eq!(actions(2), [Enable, Trust]);
        assert_eq!(actions(3), [Trust, Disable]);
        let managed = codex(Ok(
            json!({"data":[{"cwd":"/w","hooks":[{"key":"k","eventName":"stop","handlerType":"command","command":"x","enabled":true,"trustStatus":"managed","isManaged":true,"source":"mdm","currentHash":"sha256:b"}]}]}),
        ));
        assert_eq!(managed.entries[0].status.as_deref(), Some("managed"));
        assert!(managed.entries[0].management.is_none());
    }

    #[test]
    fn claude_code_hooks_are_listed_per_settings_file() {
        let settings = json!({"effective":{"disableAllHooks":false},"sources":[
            {"source":"userSettings","settings":{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"lint.sh","timeout":30}]}]}}},
            {"source":"projectSettings","settings":{"hooks":{"Stop":[{"hooks":[{"type":"prompt","prompt":"Summarize"}]}]}}}
        ]});
        let section = claude(Ok(settings));
        let rows: Vec<_> = section
            .entries
            .iter()
            .map(|entry| {
                (
                    entry.name.as_str(),
                    entry.description.as_deref(),
                    entry.scope.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("PreToolUse", Some("Bash · lint.sh"), Some("user")),
                ("Stop", Some("Summarize"), Some("project"))
            ]
        );
        assert!(
            section
                .entries
                .iter()
                .all(|entry| entry.management.is_none())
        );
        let off = claude(Ok(
            json!({"effective":{"disableAllHooks":true,"hooks":{"Stop":[{"hooks":[{"type":"command","command":"x"}]}]}}}),
        ));
        assert_eq!(off.entries[0].status.as_deref(), Some("disabled"));
        assert!(off.detail.is_some());
    }

    #[test]
    fn grok_build_hooks_are_listed_and_an_untrusted_folder_is_said() {
        let inspected = json!({"projectTrusted": false, "projectRoot": "/w/", "hooks": [
            {"event": "pre_tool_use", "hookType": "command", "target": "/opt/guard.sh", "source": {"type": "user", "path": "/h/.grok/hooks"}, "matcher": "Bash"},
            {"event": "stop", "hookType": "command", "target": "echo done", "source": {"type": "user", "path": "/h/.grok/hooks"}, "matcher": null}
        ]});
        let section = grok(Ok(inspected));
        let rows: Vec<_> = section
            .entries
            .iter()
            .map(|entry| {
                (
                    entry.name.as_str(),
                    entry.description.as_deref(),
                    entry.scope.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("pre_tool_use", Some("Bash · /opt/guard.sh"), Some("user")),
                ("stop", Some("echo done"), Some("user"))
            ]
        );
        assert_eq!(section.detail.as_deref(), Some(GROK_UNTRUSTED));
        // Outside a project, or in one it trusts, there is nothing to say.
        assert!(
            grok(Ok(
                json!({"projectTrusted": false, "projectRoot": null, "hooks": []})
            ))
            .detail
            .is_none()
        );
        assert!(
            grok(Ok(
                json!({"projectTrusted": true, "projectRoot": "/w/", "hooks": []})
            ))
            .detail
            .is_none()
        );
    }

    #[test]
    fn antigravity_hooks_are_named_switched_and_placed() {
        let root = std::env::temp_dir().join("synchord-hooks-fixture");
        let workspace = AgentPath::new(root.to_string_lossy()).unwrap();
        let kept = root.join(".agents").join("hooks.json");
        let listed = json!({"command": {"name": "hooks", "data": {"hooks": [
            {"name": "lint-checker", "enabled": true, "source": kept, "actions": [
                {"event": "PostToolUse", "matcher": "run_command", "type": "command", "command": "./lint.sh", "timeout_seconds": 10},
                {"event": "Stop", "type": "command", "command": "./report.sh"}]},
            {"name": "safety-gate", "enabled": false, "source": "/h/.gemini/antigravity-cli/hooks.json", "actions": [
                {"event": "PreToolUse", "matcher": "run_command", "type": "command", "command": "./check.sh"}]}
        ]}}});
        let section = antigravity(Ok(listed), &workspace);
        let rows: Vec<_> = section
            .entries
            .iter()
            .map(|entry| {
                (
                    entry.name.as_str(),
                    entry.description.as_deref(),
                    entry.status.as_deref(),
                    entry.scope.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                (
                    "lint-checker",
                    Some("PostToolUse · run_command · ./lint.sh; Stop · ./report.sh"),
                    Some("enabled"),
                    Some("project")
                ),
                (
                    "safety-gate",
                    Some("PreToolUse · run_command · ./check.sh"),
                    Some("disabled"),
                    Some("user")
                )
            ]
        );
        assert_eq!(
            antigravity(Ok(json!({"command": {}})), &workspace).status,
            synchord_protocol::ExtensionReadStatus::Error
        );
    }
}
