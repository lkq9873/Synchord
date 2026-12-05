//! Muse Code's plugins and the hooks they bring, through its own CLI (1.4.2,
//! measured 2026-10-06 in an isolated home with local bundles,
//! a local measurement).
//!
//! `muse plugins list --json` answers `{plugins: [{plugin: {id,
//! display_name, version, description, capabilities: {skills, hooks,
//! mcp_servers, commands, reminders}}, record: {enabled, ...}, valid,
//! warning}]}`. `enable` and `disable <id>` answer the record under their own
//! name, `update <id>` the plugin, `remove <id>` `{removed}`, and a refusal
//! `{error: {code, message}}`. A bundle has Muse Code's own manifest, Codex's
//! or Claude Code's.
//!
//! A plugin's skills are active while it is enabled; its hooks run only once
//! the person has reviewed them. `plugins inspect <id> --json` lists each as
//! a `runtime_capabilities` row whose `candidate` has the hook's
//! `capability_id`, `stable_id` and `definition_hash`, with a `status` of
//! `review_needed`, `trusted_enabled` or `trusted_disabled`; `plugins approve
//! <stable-id>` and `reject <stable-id>` decide it and answer the hash they
//! decided on.

use std::path::Path;

use serde_json::{Value, json};
use synchord_protocol::{
    AgentKind, AgentPath, ExtensionEntry, ExtensionKind as Kind, ExtensionSection,
};

use super::{ENTRY_LIMIT, INVALID, failed, field, managed_rows, management, probe, ready};

const PLUGINS: &str = "muse plugins list";
const HOOKS: &str = "muse plugins inspect";
/// Plugins whose hooks are read, one `inspect` each.
const INSPECTED_AT_MOST: usize = 16;

/// A listed plugin as the page's rows are read: its name, version, what it
/// is and whether it is on. One Muse Code cannot load says so instead.
fn plugin_row(listed: &Value) -> Option<Value> {
    let (plugin, record) = (&listed["plugin"], &listed["record"]);
    let id = field(plugin, "id", 256).or_else(|| field(record, "id", 256))?;
    let mut row = json!({
        "id": id,
        "name": field(plugin, "display_name", 256)
            .or_else(|| field(record, "display_name", 256))
            .unwrap_or_else(|| id.clone()),
        "version": field(plugin, "version", 64).or_else(|| field(record, "version", 64)),
        "description": field(plugin, "description", 768)
            .or_else(|| field(record, "description", 768)),
    });
    match (listed["valid"].as_bool(), record["enabled"].as_bool()) {
        (Some(false), _) | (_, None) => row["status"] = json!("failed"),
        (_, Some(enabled)) => row["enabled"] = json!(enabled),
    }
    Some(row)
}

/// What a hook runs, as its plugin declares it.
fn runs(hook: &Value) -> Option<String> {
    field(hook, "shell_command", 240).or_else(|| {
        let words: Vec<&str> = hook["command"]
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        (!words.is_empty()).then(|| words.join(" ").chars().take(240).collect())
    })
}

/// One plugin's hooks, each with where its review stands.
fn hook_entries(listed: &Value, inspected: Option<&Value>, entries: &mut Vec<ExtensionEntry>) {
    let Some(plugin) = field(&listed["plugin"], "id", 256) else {
        return;
    };
    let enabled = listed["record"]["enabled"] == true && listed["valid"] != false;
    let reviews = inspected
        .and_then(|value| value["runtime_capabilities"].as_array())
        .map(Vec::as_slice)
        .unwrap_or_default();
    for hook in listed["plugin"]["capabilities"]["hooks"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let (Some(event), Some(id)) = (field(hook, "event", 64), field(hook, "id", 256)) else {
            continue;
        };
        let review = reviews.iter().find(|review| {
            review["candidate"]["kind"] == "hook" && review["candidate"]["capability_id"] == id
        });
        let status = match review.and_then(|review| review["status"].as_str()) {
            _ if !enabled => "disabled".to_owned(),
            Some("review_needed") => "untrusted".into(),
            Some("trusted_enabled") => "enabled".into(),
            Some("trusted_disabled") => "disabled".into(),
            Some(other) => other.chars().take(64).collect(),
            // Not read: nothing is claimed about it.
            None => continue,
        };
        // A hook of a plugin that is off is decided once the plugin is on.
        let row = match review {
            Some(review) if enabled => json!({
                "stableId": review["candidate"]["stable_id"],
                "definitionHash": review["candidate"]["definition_hash"],
            }),
            _ => Value::Null,
        };
        let what = match (field(hook, "matcher", 128), runs(hook)) {
            (Some(matcher), Some(runs)) => format!("{plugin} · {matcher} · {runs}"),
            (None, Some(runs)) | (Some(runs), None) => format!("{plugin} · {runs}"),
            (None, None) => plugin.clone(),
        };
        entries.push(ExtensionEntry {
            name: event,
            description: Some(what),
            management: management::from_row(AgentKind::Muse, Kind::Hooks, &row, Some(&status)),
            status: Some(status),
            scope: Some("plugin".into()),
            version: None,
            tools: Vec::new(),
            failure: None,
        });
    }
}

/// The installed plugins and the hooks they bring.
pub(super) async fn sections(
    path: &Path,
    workspace: &AgentPath,
) -> (ExtensionSection, ExtensionSection) {
    let listed = match probe::json(path, &["plugins", "list", "--json"], workspace).await {
        Ok(listed) => listed,
        Err(error) => {
            return (
                failed(Kind::Plugins, PLUGINS, error.clone()),
                failed(Kind::Hooks, HOOKS, error),
            );
        }
    };
    let Some(plugins) = listed["plugins"].as_array() else {
        return (
            failed(Kind::Plugins, PLUGINS, INVALID.into()),
            failed(Kind::Hooks, HOOKS, INVALID.into()),
        );
    };
    let rows: Option<Vec<Value>> = plugins
        .iter()
        .take(ENTRY_LIMIT + 1)
        .map(plugin_row)
        .collect();
    let installed = match rows {
        Some(rows) => {
            let mut section = managed_rows(
                AgentKind::Muse,
                Kind::Plugins,
                PLUGINS,
                Some(&Value::Array(rows)),
            );
            section.issue_count = plugins
                .iter()
                .filter(|plugin| plugin["valid"] == false)
                .count();
            section
        }
        None => failed(Kind::Plugins, PLUGINS, INVALID.into()),
    };
    // One limit for all of them: a plugin CLI that hangs holds the page no
    // longer than any other listing would.
    let inspected = async {
        let mut hooks = Vec::new();
        let mut unread = 0;
        for plugin in plugins
            .iter()
            .filter(|plugin| {
                plugin["plugin"]["capabilities"]["hooks"]
                    .as_array()
                    .is_some_and(|hooks| !hooks.is_empty())
            })
            .take(INSPECTED_AT_MOST)
        {
            let Some(id) = field(&plugin["plugin"], "id", 256).filter(|id| !id.starts_with('-'))
            else {
                continue;
            };
            let inspected =
                probe::json(path, &["plugins", "inspect", &id, "--json"], workspace).await;
            if inspected.is_err() {
                unread += 1;
            }
            hook_entries(plugin, inspected.as_ref().ok(), &mut hooks);
        }
        (hooks, unread)
    };
    let hooks = match tokio::time::timeout(probe::TIMEOUT, inspected).await {
        Ok((hooks, unread)) => {
            let mut section = ready(Kind::Hooks, HOOKS, hooks);
            section.issue_count = unread;
            section
        }
        Err(_) => failed(Kind::Hooks, HOOKS, "The Agent's listing timed out.".into()),
    };
    (installed, hooks)
}

/// The ids of the installed plugins, for telling what an install added.
pub(super) async fn installed(path: &Path, workspace: &AgentPath) -> Option<Vec<String>> {
    let listed = probe::json(path, &["plugins", "list", "--json"], workspace)
        .await
        .ok()?;
    Some(
        listed["plugins"]
            .as_array()?
            .iter()
            .filter_map(|plugin| {
                field(&plugin["plugin"], "id", 256).or_else(|| field(&plugin["record"], "id", 256))
            })
            .collect(),
    )
}

/// Muse Code's JSON answer to a change, with the refusal's own code when it
/// gave one (`{error: {code, message}}`).
pub(super) fn answer(output: &str) -> Result<Value, Option<String>> {
    let answer: Value = serde_json::from_str(output.trim()).map_err(|_| None)?;
    match answer.get("error") {
        Some(error) => Err(field(error, "code", 96)),
        None => Ok(answer),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(enabled: bool, valid: bool) -> Value {
        json!({
            "active": enabled, "valid": valid, "warning": null,
            "plugin": {"id": "extra", "display_name": null, "version": "1.0.0", "description": "Extra fixture plugin",
                "capabilities": {"commands": [], "mcp_servers": [], "reminders": [], "skills": [{"id": "extra-skill"}],
                    "hooks": [{"async": false, "command": ["echo", "checked"], "event": "PreToolUse", "id": "hook-1",
                        "matcher": "Bash", "shell_command": "echo checked", "source_relative_path": "hooks/hooks.json"},
                        {"command": ["./notify"], "event": "Stop", "id": "hook-2", "matcher": null, "shell_command": null}]}},
            "record": {"id": "extra", "enabled": enabled, "version": "1.0.0", "source": {"path": "/PRIVATE", "provenance": "marketplace-user-added"}},
        })
    }

    fn review(id: &str, status: &str) -> Value {
        json!({"candidate": {"capability_id": id, "kind": "hook", "plugin_id": "extra",
            "stable_id": format!("plugin:extra:hook:{id}"), "definition_hash": format!("sha256:{id}")}, "status": status})
    }

    #[test]
    fn a_listed_plugin_is_a_row_with_its_name_and_whether_it_is_on() {
        assert_eq!(
            plugin_row(&listed(true, true)).unwrap(),
            json!({"id": "extra", "name": "extra", "version": "1.0.0", "description": "Extra fixture plugin", "enabled": true})
        );
        let mut named = listed(false, true);
        named["plugin"]["display_name"] = json!("Extra tools");
        let row = plugin_row(&named).unwrap();
        assert_eq!(
            (&row["name"], &row["enabled"]),
            (&json!("Extra tools"), &json!(false))
        );
        // One Muse Code cannot load is listed as that, by its record alone.
        let mut broken = listed(true, false);
        broken["plugin"] = Value::Null;
        let row = plugin_row(&broken).unwrap();
        assert_eq!(row["name"], "extra");
        assert_eq!(row["status"], "failed");
        assert!(row.get("enabled").is_none());
        assert!(plugin_row(&json!({"plugin": null, "record": {}})).is_none());
    }

    #[test]
    fn a_plugins_hooks_say_what_they_run_and_where_their_review_stands() {
        let inspected = json!({"runtime_capabilities": [
            review("hook-1", "review_needed"), review("hook-2", "trusted_enabled"),
            {"candidate": {"capability_id": "hook-1", "kind": "mcp_server"}, "status": "trusted_disabled"}]});
        let mut entries = Vec::new();
        hook_entries(&listed(true, true), Some(&inspected), &mut entries);
        let shown: Vec<_> = entries
            .iter()
            .map(|entry| {
                (
                    entry.name.as_str(),
                    entry.description.as_deref().unwrap(),
                    entry.status.as_deref().unwrap(),
                    entry.management.as_ref().map(|m| m.actions.clone()),
                )
            })
            .collect();
        use synchord_protocol::ExtensionAction as Action;
        assert_eq!(
            shown,
            [
                (
                    "PreToolUse",
                    "extra · Bash · echo checked",
                    "untrusted",
                    Some(vec![Action::Trust])
                ),
                (
                    "Stop",
                    "extra · ./notify",
                    "enabled",
                    Some(vec![Action::Disable])
                ),
            ]
        );
        assert!(!format!("{entries:?}").contains("PRIVATE"));

        // Rejected, it can be approved again; its plugin off, nothing is decided.
        let mut entries = Vec::new();
        let rejected = json!({"runtime_capabilities": [review("hook-1", "trusted_disabled")]});
        hook_entries(&listed(true, true), Some(&rejected), &mut entries);
        assert_eq!(
            entries.len(),
            1,
            "a hook whose review was not read is not listed"
        );
        assert_eq!(entries[0].status.as_deref(), Some("disabled"));
        assert_eq!(
            entries[0].management.as_ref().unwrap().actions,
            [Action::Enable]
        );
        let mut entries = Vec::new();
        hook_entries(&listed(false, true), Some(&inspected), &mut entries);
        assert!(
            entries
                .iter()
                .all(|entry| entry.status.as_deref() == Some("disabled")
                    && entry.management.is_none())
        );
        // Unread, nothing is claimed.
        let mut entries = Vec::new();
        hook_entries(&listed(true, true), None, &mut entries);
        assert!(entries.is_empty());
    }

    #[test]
    fn a_refusal_is_told_from_an_answer() {
        assert_eq!(
            answer(r#"{"removed": "extra"}"#).unwrap()["removed"],
            "extra"
        );
        assert_eq!(
            answer(r#"{"error": {"code": "unknown-plugin", "message": "plugin `x` PRIVATE"}}"#),
            Err(Some("unknown-plugin".to_owned()))
        );
        assert_eq!(answer("plugins are not available in this build"), Err(None));
    }
}
