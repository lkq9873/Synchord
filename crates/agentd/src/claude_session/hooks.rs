//! `/hooks` for Claude Code: the hooks its settings configure, read from
//! `get_settings` without a model call.
//!
//! Measured on Claude Code 2.1.280 (empty HOME, no network, no
//! account): `/hooks` is not among the commands `initialize` reports, so a
//! print-mode session cannot run it. `get_settings` answers `{applied,
//! effective, sources}`; each source (`userSettings`, `projectSettings`,
//! `localSettings`, and others when present) carries its raw `settings`,
//! whose `hooks` map an event to `[{matcher?, hooks: [{type, command |
//! prompt, timeout?, if?}]}]`. No source reported its file's path.

use serde_json::{Value, json};

use super::ClaudeSession;
use crate::acp_session::markdown_table_cell as cell;

impl ClaudeSession {
    /// Claude Code's settings, per file, as `get_settings` answers them.
    pub(crate) async fn settings(&self) -> Result<Value, String> {
        self.call_control(json!({"subtype": "get_settings"}))
            .await
            .map_err(|_| "Claude Code could not report its settings.".to_owned())
    }
}

/// Rows shown at most; a settings file can hold any number of hooks.
const MAX_ROWS: usize = 64;

pub(super) fn format_hooks(settings: &Value) -> String {
    let mut output = "### Claude Code hooks".to_owned();
    if settings
        .pointer("/effective/disableAllHooks")
        .and_then(Value::as_bool)
        == Some(true)
    {
        output.push_str("\n\nHooks are turned off in these settings (`disableAllHooks`).");
    }
    // Each source separately, so a row says which file holds it; the merged
    // view is the fallback for a build that reports no sources.
    let sources: Vec<(String, &Value)> = match settings.get("sources").and_then(Value::as_array) {
        Some(sources) => sources
            .iter()
            .filter_map(|source| {
                let hooks = source.pointer("/settings/hooks")?;
                let name = source.get("source").and_then(Value::as_str).unwrap_or("");
                Some((source_label(name), hooks))
            })
            .collect(),
        None => settings
            .pointer("/effective/hooks")
            .map(|hooks| vec![("Settings".to_owned(), hooks)])
            .unwrap_or_default(),
    };
    let mut rows = Vec::new();
    for (source, hooks) in &sources {
        let Some(events) = hooks.as_object() else {
            continue;
        };
        for (event, groups) in events {
            for group in groups.as_array().map(Vec::as_slice).unwrap_or_default() {
                let matcher = group
                    .get("matcher")
                    .and_then(Value::as_str)
                    .filter(|matcher| !matcher.is_empty())
                    .map_or_else(|| "—".to_owned(), cell);
                for hook in group
                    .get("hooks")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                {
                    let timeout = hook
                        .get("timeout")
                        .and_then(Value::as_u64)
                        .map_or_else(|| "—".to_owned(), |seconds| format!("{seconds} s"));
                    rows.push(format!(
                        "| {source} | {} | {matcher} | {} | {timeout} |",
                        cell(event),
                        cell(&handler(hook)),
                    ));
                }
            }
        }
    }
    if rows.is_empty() {
        output.push_str("\n\nNo hooks are configured in this workspace's Claude Code settings.");
    } else {
        let total = rows.len();
        output.push_str(
            "\n\n| Settings | Event | Matcher | Hook | Timeout |\n| --- | --- | --- | --- | ---: |",
        );
        for row in rows.into_iter().take(MAX_ROWS) {
            output.push('\n');
            output.push_str(&row);
        }
        if total > MAX_ROWS {
            output.push_str(&format!("\n\n{} more not shown.", total - MAX_ROWS));
        }
    }
    output.push_str(
        "\n\nUser settings are `~/.claude/settings.json`, project settings \
         `.claude/settings.json` and local settings `.claude/settings.local.json` \
         in this workspace; hooks are changed there.",
    );
    output
}

/// Where a source's settings live, in the words Claude Code's docs use.
pub(super) fn source_label(source: &str) -> String {
    match source {
        "userSettings" => "User".to_owned(),
        "projectSettings" => "Project".to_owned(),
        "localSettings" => "Local".to_owned(),
        "policySettings" | "managed" => "Managed".to_owned(),
        "flagSettings" | "flag" => "This conversation".to_owned(),
        other if !other.is_empty() => cell(other),
        _ => "Settings".to_owned(),
    }
}

/// What a hook runs: a command, a prompt for the model, or its type alone.
fn handler(hook: &Value) -> String {
    let text = |key: &str| {
        hook.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| text.chars().take(240).collect::<String>())
    };
    let kind = hook.get("type").and_then(Value::as_str).unwrap_or("hook");
    let what = match kind {
        "command" => text("command").map(|command| format!("`{}`", command.replace('`', "'"))),
        "prompt" => text("prompt").map(|prompt| format!("Prompt: {prompt}")),
        "agent" => text("prompt").map(|prompt| format!("Agent: {prompt}")),
        "http" => text("url").map(|url| format!("HTTP {url}")),
        _ => None,
    }
    .unwrap_or_else(|| kind.to_owned());
    match text("if") {
        Some(condition) => format!("{what} · if {condition}"),
        None => what,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The `get_settings` answer Claude Code 2.1.280 gave on 2026-09-26 for
    /// hooks at the user, project and local levels.
    #[test]
    fn each_hook_is_a_row_naming_its_settings_event_and_handler() {
        let settings = json!({
            "applied": {"model": "claude-haiku-4-5-20251001"},
            "effective": {},
            "sources": [
                {"source": "userSettings", "path": null, "settings": {"hooks": {
                    "PreToolUse": [{"matcher": "Bash", "hooks": [
                        {"type": "command", "command": "echo user-pre", "timeout": 5}]}]}}},
                {"source": "projectSettings", "path": null, "settings": {"hooks": {
                    "PostToolUse": [{"matcher": "Write|Edit", "hooks": [
                        {"type": "command", "command": "npm run lint --silent", "if": "Write(src/**)"}]}],
                    "Stop": [{"hooks": [{"type": "prompt", "prompt": "Check the tests ran."}]}]}}},
                {"source": "localSettings", "path": null, "settings": {"hooks": {
                    "SessionStart": [{"hooks": [{"type": "command", "command": "./scripts/warm.sh"}]}]}}},
                {"source": "flagSettings", "settings": {"fastMode": true}}
            ]
        });
        let text = format_hooks(&settings);
        assert!(
            text.starts_with("### Claude Code hooks\n\n| Settings | Event |"),
            "{text}"
        );
        for row in [
            "| User | PreToolUse | Bash | `echo user-pre` | 5 s |",
            "| Project | PostToolUse | Write\\|Edit | `npm run lint --silent` · if Write(src/**) | — |",
            "| Project | Stop | — | Prompt: Check the tests ran. | — |",
            "| Local | SessionStart | — | `./scripts/warm.sh` | — |",
        ] {
            assert!(text.contains(row), "{row}\n{text}");
        }
        assert!(text.contains("`.claude/settings.local.json`"));
    }

    #[test]
    fn none_configured_turned_off_and_an_older_answer_are_said_plainly() {
        let none = format_hooks(&json!({"effective": {}, "sources": [
            {"source": "userSettings", "settings": {}}]}));
        assert!(none.contains("No hooks are configured"), "{none}");
        let off = format_hooks(&json!({"effective": {"disableAllHooks": true}, "sources": []}));
        assert!(off.contains("turned off"), "{off}");
        // No sources: the merged view, without a file to name.
        let merged = format_hooks(&json!({"effective": {"hooks": {
            "Stop": [{"hooks": [{"type": "agent", "prompt": "Review the diff"}]}]}}}));
        assert!(
            merged.contains("| Settings | Stop | — | Agent: Review the diff | — |"),
            "{merged}"
        );
        let many = json!({"sources": [{"source": "userSettings", "settings": {"hooks": {
            "PreToolUse": [{"hooks": (0..70).map(|n| json!({"type": "command", "command": format!("echo {n}")})).collect::<Vec<_>>()}]}}}]});
        assert!(format_hooks(&many).contains("6 more not shown."));
    }
}
