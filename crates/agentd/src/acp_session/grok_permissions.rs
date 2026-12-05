//! Grok Build's fine-grained permission rules (`agent.permissions.read` and
//! `agent.permissions.change`), stored in `[permission]` of `~/.grok/config.toml`
//! (or `$GROK_HOME/config.toml`) and `<workspace>/.grok/config.toml`.
//!
//! Measured on `grok 1.0.89 (28be5bb1bf65)` in isolated homes against a
//! loopback `chat_completions` server (`grok inspect --json` and `grok agent`):
//! - **User `~/.grok/config.toml`**: `allow`, `ask`, `deny` and structured
//!   `rules` (both `rules = [{ action, tool, pattern }]` and
//!   `[[permission.rules]]`) apply across every workspace and permission mode.
//!   `deny` blocks tool calls even under `--always-approve`; `ask` prompts on
//!   matching shell commands even under `--always-approve` and on read-only
//!   commands; `allow` auto-approves matching calls in default asking mode.
//! - **Project `<workspace>/.grok/config.toml`**: `allow`, `ask`, `deny` and
//!   `rules` apply once Grok Build trusts the folder (`trusted_folders.toml`).
//!   Before the folder is trusted, Grok ignores the project file's rules.
//! - **Local personal project layer**: Grok Build has no native
//!   `.grok/config.local.toml` (personal uncommitted rules use
//!   `.claude/settings.local.json` through Claude compatibility). Reported as
//!   unavailable here so Synchord never invents a file Grok ignores.
//! - **When changes apply**: A running Grok session keeps the `[permission]`
//!   rules it read when it opened; starting a new conversation (`session/new`)
//!   or closing and reopening (`session/load`) re-reads both files immediately,
//!   even on the same running `grok agent` process.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::grok_toml;
use synchord_protocol::{
    AgentKind, AgentPath, ChangePermissionRuleParams, PermissionBehavior, PermissionRuleFile,
    PermissionRuleScope, PermissionRules, StructuredPermissionRule,
};

const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
const MAX_RULE_LEN: usize = 1024;
const MAX_RULES_PER_LIST: usize = 512;

/// Tool names accepted in compact string rules by `grok 1.0.89` (`grok inspect --json`).
const COMPACT_TOOLS: &[&str] = &[
    "Bash",
    "Read",
    "Write",
    "Edit",
    "Grep",
    "Glob",
    "MCPTool",
    "WebFetch",
    "WebSearch",
    "AgentMessage",
    "SendSubagentMessage",
    "SendAgentMessage",
];

/// Tool variants accepted in structured `[permission] rules` by `grok 1.0.89`.
const STRUCTURED_TOOLS: &[&str] = &[
    "any",
    "bash",
    "edit",
    "read",
    "grep",
    "mcp",
    "webfetch",
    "websearch",
    "agent_message",
    "agentmessage",
];

const LOCAL_UNAVAILABLE: &str = "Grok Build has no native .grok/config.local.toml. Edit project rules in .grok/config.toml or global rules in ~/.grok/config.toml (personal uncommitted project rules use .claude/settings.local.json when Claude compatibility is enabled).";
const DIRECTORY_UNAVAILABLE: &str =
    "Grok Build 1.0.89 does not support additional directories in config.toml or ACP sessions.";
const INVALID_COMPACT_RULE: &str = "Write a Grok Build permission rule using a recognized tool name — Bash, Read, Write, Edit, Grep, Glob, MCPTool, WebFetch, WebSearch, AgentMessage (or * / mcp__server__tool), such as Bash(git *) or Read(src/**).";
const INVALID_STRUCTURED_RULE: &str = "Write a Grok Build structured permission rule with tool set to one of: any, bash, read, edit, grep, mcp, webfetch, websearch, agentmessage (or agent_message), and an optional non-empty pattern.";
const NOTE: &str = "Grok Build 1.0.89 reads [permission] rules when a conversation starts or reloads (session/new or session/load), without needing to restart the grok agent process; an already-open conversation keeps its previous rules until reopened. User ~/.grok/config.toml applies everywhere; project .grok/config.toml applies once Grok Build trusts the folder (trusted_folders.toml). Evaluation is deny > ask > allow across all active files.";

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct ParsedPermissions {
    allow: Vec<String>,
    ask: Vec<String>,
    deny: Vec<String>,
    rules: Vec<StructuredPermissionRule>,
}

impl ParsedPermissions {
    fn compact_list_mut(&mut self, behavior: PermissionBehavior) -> &mut Vec<String> {
        match behavior {
            PermissionBehavior::Allow => &mut self.allow,
            PermissionBehavior::Ask => &mut self.ask,
            PermissionBehavior::Deny => &mut self.deny,
        }
    }
}

pub(crate) async fn read(workspace: &AgentPath) -> Result<PermissionRules, String> {
    let ws = workspace.clone();
    tokio::task::spawn_blocking(move || read_sync(&ws))
        .await
        .map_err(|error| error.to_string())?
}

pub(crate) async fn change(params: ChangePermissionRuleParams) -> Result<PermissionRules, String> {
    tokio::task::spawn_blocking(move || change_sync(params))
        .await
        .map_err(|error| error.to_string())?
}

pub(crate) fn change_directory() -> Result<PermissionRules, String> {
    Err(DIRECTORY_UNAVAILABLE.into())
}

fn agent_path(path: &Path) -> AgentPath {
    AgentPath::new(path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| AgentPath::new("/".to_owned()).expect("root is a path"))
}

fn grok_home_dir() -> Result<PathBuf, String> {
    let config = super::grok_settings::user_config_path()?;
    config
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "Grok Build's home is not available.".to_owned())
}

fn read_sync(workspace: &AgentPath) -> Result<PermissionRules, String> {
    let root = Path::new(workspace.as_str());
    let user_path = super::grok_settings::user_config_path()?;
    let project_path = root.join(".grok").join("config.toml");
    let local_path = root.join(".grok").join("config.local.toml");
    let trusted = grok_home_dir()
        .ok()
        .is_some_and(|home| is_workspace_trusted(&home, root));

    let local_file = PermissionRuleFile {
        scope: PermissionRuleScope::Local,
        path: agent_path(&local_path),
        exists: false,
        allow: Vec::new(),
        ask: Vec::new(),
        deny: Vec::new(),
        dropped_rules: Vec::new(),
        rules: None,
        additional_directories: Vec::new(),
        applied: Some(false),
        unreadable: Some(LOCAL_UNAVAILABLE.into()),
        ignored_by_git: None,
        codex: None,
    };
    let project_file = read_config_file(PermissionRuleScope::Project, &project_path, trusted);
    let user_file = read_config_file(PermissionRuleScope::User, &user_path, true);

    Ok(PermissionRules {
        agent: AgentKind::Grok,
        workspace_path: workspace.clone(),
        files: vec![local_file, project_file, user_file],
        note: Some(NOTE.to_owned()),
    })
}

fn read_config_file(scope: PermissionRuleScope, path: &Path, applied: bool) -> PermissionRuleFile {
    let mut file = PermissionRuleFile {
        scope,
        path: agent_path(path),
        exists: false,
        allow: Vec::new(),
        ask: Vec::new(),
        deny: Vec::new(),
        dropped_rules: Vec::new(),
        rules: Some(Vec::new()),
        additional_directories: Vec::new(),
        applied: Some(applied),
        unreadable: None,
        ignored_by_git: None,
        codex: None,
    };
    match load_config_text(path) {
        Ok(None) => {}
        Ok(Some(text)) => {
            file.exists = true;
            match parse_permissions(&text) {
                Ok(parsed) => {
                    file.allow = parsed.allow;
                    file.ask = parsed.ask;
                    file.deny = parsed.deny;
                    file.rules = Some(parsed.rules);
                }
                Err(reason) => {
                    file.unreadable = Some(reason);
                }
            }
        }
        Err(reason) => {
            file.exists = true;
            file.unreadable = Some(reason);
        }
    }
    file
}

fn load_config_text(path: &Path) -> Result<Option<String>, String> {
    grok_toml::read_config_file(path, MAX_CONFIG_BYTES)
}

fn change_sync(params: ChangePermissionRuleParams) -> Result<PermissionRules, String> {
    let workspace = Path::new(params.workspace_path.as_str());
    let path = match params.scope {
        PermissionRuleScope::Local | PermissionRuleScope::RepositoryLocal => {
            return Err(LOCAL_UNAVAILABLE.into());
        }
        PermissionRuleScope::Project => {
            if !workspace.is_absolute() || !workspace.is_dir() {
                return Err("The workspace folder is not there.".into());
            }
            workspace.join(".grok").join("config.toml")
        }
        PermissionRuleScope::User => super::grok_settings::user_config_path()?,
    };
    crate::settings_files::editing(&path, || change_file(params, &path))
}

/// The change read, made and written back while no other change to the
/// file here is.
fn change_file(params: ChangePermissionRuleParams, path: &Path) -> Result<PermissionRules, String> {
    let existing = load_config_text(path)
        .map_err(|reason| format!("{} was not changed. {reason}", path.display()))?;
    if existing.is_none() && params.remove {
        return read_sync(&params.workspace_path);
    }
    let original = existing.unwrap_or_default();
    let mut expected = parse_permissions(&original)
        .map_err(|reason| format!("{} was not changed. {reason}", path.display()))?;

    let edited = if let Some(raw_structured) = params.structured_rule {
        let normalized = normalize_structured_rule(raw_structured, params.remove)?;
        let changed = apply_expected_structured(&mut expected, &normalized, params.remove)?;
        if !changed {
            return read_sync(&params.workspace_path);
        }
        rewrite_structured(&original, &normalized, params.remove)
            .map_err(|reason| format!("{} was not changed. {reason}", path.display()))?
    } else {
        let rule = params.rule.trim();
        if rule.is_empty() || rule.len() > MAX_RULE_LEN || rule.chars().any(char::is_control) {
            return Err(INVALID_COMPACT_RULE.into());
        }
        if !params.remove && !valid_compact_rule(rule) {
            return Err(INVALID_COMPACT_RULE.into());
        }
        let changed = apply_expected_compact(&mut expected, params.behavior, rule, params.remove)?;
        if !changed {
            return read_sync(&params.workspace_path);
        }
        rewrite_compact(&original, params.behavior, rule, params.remove)
            .map_err(|reason| format!("{} was not changed. {reason}", path.display()))?
    };

    grok_toml::write_verified_config(path, &original, &edited, MAX_CONFIG_BYTES, |table| {
        let verified = parse_permissions_from_table(table).map_err(|reason| {
            format!(
                "{} could not be verified after writing: {reason}",
                path.display()
            )
        })?;
        if verified != expected {
            return Err(format!(
                "{} read back after writing did not match the requested permission rules.",
                path.display()
            ));
        }
        Ok(())
    })?;

    read_sync(&params.workspace_path)
}

pub(crate) fn valid_compact_rule(rule: &str) -> bool {
    if rule.is_empty() || rule.len() > MAX_RULE_LEN || rule.chars().any(char::is_control) {
        return false;
    }
    if rule == "*" || rule == "Task" {
        return true;
    }
    if let Some(rest) = rule.strip_prefix("mcp__") {
        return !rest.trim().is_empty() && !rest.contains('(') && !rest.contains(')');
    }
    match rule.find('(') {
        None => COMPACT_TOOLS.contains(&rule),
        Some(open) => {
            if !rule.ends_with(')') {
                return false;
            }
            let tool = &rule[..open];
            let target = &rule[open + 1..rule.len() - 1];
            COMPACT_TOOLS.contains(&tool) && !target.trim().is_empty()
        }
    }
}

fn normalize_structured_rule(
    rule: StructuredPermissionRule,
    remove: bool,
) -> Result<StructuredPermissionRule, String> {
    let tool = rule.tool.trim().to_owned();
    if tool.is_empty() || tool.len() > 64 || tool.chars().any(char::is_control) {
        return Err(INVALID_STRUCTURED_RULE.into());
    }
    if !remove && !STRUCTURED_TOOLS.contains(&tool.as_str()) {
        return Err(INVALID_STRUCTURED_RULE.into());
    }
    let pattern = match rule.pattern {
        None => None,
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                if trimmed.len() > MAX_RULE_LEN || trimmed.chars().any(char::is_control) {
                    return Err(INVALID_STRUCTURED_RULE.into());
                }
                Some(trimmed.to_owned())
            }
        }
    };
    Ok(StructuredPermissionRule {
        action: rule.action,
        tool,
        pattern,
    })
}

fn apply_expected_compact(
    expected: &mut ParsedPermissions,
    behavior: PermissionBehavior,
    rule: &str,
    remove: bool,
) -> Result<bool, String> {
    if remove {
        let list = expected.compact_list_mut(behavior);
        let before = list.len();
        list.retain(|item| item != rule);
        return Ok(list.len() != before);
    }
    let mut changed = false;
    for other in [
        PermissionBehavior::Allow,
        PermissionBehavior::Ask,
        PermissionBehavior::Deny,
    ] {
        if other == behavior {
            continue;
        }
        let list = expected.compact_list_mut(other);
        let before = list.len();
        list.retain(|item| item != rule);
        changed |= list.len() != before;
    }
    let list = expected.compact_list_mut(behavior);
    if !list.iter().any(|item| item == rule) {
        if list.len() >= MAX_RULES_PER_LIST {
            return Err(format!(
                "Grok Build permission rule list cannot exceed {MAX_RULES_PER_LIST} entries."
            ));
        }
        list.push(rule.to_owned());
        changed = true;
    }
    Ok(changed)
}

fn apply_expected_structured(
    expected: &mut ParsedPermissions,
    rule: &StructuredPermissionRule,
    remove: bool,
) -> Result<bool, String> {
    if remove {
        let before = expected.rules.len();
        expected.rules.retain(|item| item != rule);
        return Ok(expected.rules.len() != before);
    }
    if expected.rules.contains(rule) {
        let before = expected.rules.len();
        expected.rules.retain(|item| {
            item == rule || !(item.tool == rule.tool && item.pattern == rule.pattern)
        });
        return Ok(expected.rules.len() != before);
    }
    expected
        .rules
        .retain(|item| !(item.tool == rule.tool && item.pattern == rule.pattern));
    if expected.rules.len() >= MAX_RULES_PER_LIST {
        return Err(format!(
            "Grok Build structured permission rules cannot exceed {MAX_RULES_PER_LIST} entries."
        ));
    }
    expected.rules.push(rule.clone());
    Ok(true)
}

fn behavior_name(behavior: PermissionBehavior) -> &'static str {
    match behavior {
        PermissionBehavior::Allow => "allow",
        PermissionBehavior::Ask => "ask",
        PermissionBehavior::Deny => "deny",
    }
}

fn parse_behavior(raw: &str) -> Option<PermissionBehavior> {
    match raw {
        "allow" => Some(PermissionBehavior::Allow),
        "ask" => Some(PermissionBehavior::Ask),
        "deny" => Some(PermissionBehavior::Deny),
        _ => None,
    }
}

fn is_workspace_trusted(grok_home: &Path, workspace: &Path) -> bool {
    let path = grok_home.join("trusted_folders.toml");
    let Ok(Some(text)) = load_config_text(&path) else {
        return false;
    };
    let trusted_map = parse_trusted_folders(&text);
    if trusted_map.is_empty() {
        return false;
    }
    let mut candidates = vec![workspace.to_path_buf()];
    if let Ok(canon) = workspace.canonicalize()
        && canon != workspace
    {
        candidates.push(canon);
    }
    for base in candidates {
        for ancestor in base.ancestors() {
            if let Some(&decision) = trusted_map.get(&ancestor.to_string_lossy().into_owned()) {
                return decision;
            }
        }
    }
    false
}

fn parse_trusted_folders(text: &str) -> HashMap<String, bool> {
    let mut out = HashMap::new();
    let Ok(table) = grok_toml::parse_table(text) else {
        return out;
    };
    let Some(folders) = table.get("folders").and_then(toml::Value::as_table) else {
        return out;
    };
    for (folder, value) in folders {
        if let Some(trusted) = value
            .as_table()
            .and_then(|entry| entry.get("trusted"))
            .and_then(toml::Value::as_bool)
        {
            out.insert(folder.clone(), trusted);
        }
    }
    out
}

fn parse_permissions(text: &str) -> Result<ParsedPermissions, String> {
    let table = grok_toml::parse_table(text)?;
    parse_permissions_from_table(&table)
}

fn parse_permissions_from_table(table: &toml::Table) -> Result<ParsedPermissions, String> {
    let Some(perm_val) = table.get("permission") else {
        return Ok(ParsedPermissions::default());
    };
    let perm = perm_val
        .as_table()
        .ok_or("Its `permission` is not a table; Synchord left the file unchanged.")?;
    let allow = parse_compact_list(perm, "allow")?;
    let ask = parse_compact_list(perm, "ask")?;
    let deny = parse_compact_list(perm, "deny")?;
    let rules = parse_structured_list(perm)?;
    Ok(ParsedPermissions {
        allow,
        ask,
        deny,
        rules,
    })
}

fn parse_compact_list(perm: &toml::Table, leaf: &str) -> Result<Vec<String>, String> {
    let Some(val) = perm.get(leaf) else {
        return Ok(Vec::new());
    };
    let arr = val
        .as_array()
        .ok_or_else(|| format!("Its `permission.{leaf}` is not a list."))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item
            .as_str()
            .ok_or_else(|| format!("Its `permission.{leaf}` contains a non-string entry."))?;
        out.push(s.to_owned());
    }
    Ok(out)
}

fn parse_structured_list(perm: &toml::Table) -> Result<Vec<StructuredPermissionRule>, String> {
    let Some(val) = perm.get("rules") else {
        return Ok(Vec::new());
    };
    let arr = val
        .as_array()
        .ok_or("Its `permission.rules` is not a list.")?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let tbl = item
            .as_table()
            .ok_or("An entry in `permission.rules` is not a table.")?;
        out.push(parse_structured_entry(tbl)?);
    }
    Ok(out)
}

fn parse_structured_entry(tbl: &toml::Table) -> Result<StructuredPermissionRule, String> {
    for key in tbl.keys() {
        if !matches!(key.as_str(), "action" | "tool" | "pattern") {
            return Err(
                "An entry in `permission.rules` contains unrecognized fields; Synchord left the file unchanged."
                    .into(),
            );
        }
    }
    let action_str = tbl
        .get("action")
        .ok_or("An entry in `permission.rules` is missing `action`.")?
        .as_str()
        .ok_or("An entry in `permission.rules` has a non-string `action`.")?;
    let action = parse_behavior(action_str)
        .ok_or("An entry in `permission.rules` has an unknown `action`.")?;
    let tool = tbl
        .get("tool")
        .ok_or("An entry in `permission.rules` is missing `tool`.")?
        .as_str()
        .ok_or("An entry in `permission.rules` has a non-string `tool`.")?
        .to_owned();
    let pattern = match tbl.get("pattern") {
        None => None,
        Some(v) => {
            let s = v
                .as_str()
                .ok_or("An entry in `permission.rules` has a non-string `pattern`.")?;
            (!s.trim().is_empty()).then(|| s.to_owned())
        }
    };
    Ok(StructuredPermissionRule {
        action,
        tool,
        pattern,
    })
}

fn compact_list_for(parsed: &ParsedPermissions, behavior: PermissionBehavior) -> &[String] {
    match behavior {
        PermissionBehavior::Allow => &parsed.allow,
        PermissionBehavior::Ask => &parsed.ask,
        PermissionBehavior::Deny => &parsed.deny,
    }
}

fn ensure_permission_editable(text: &str) -> Result<(), String> {
    let doc = grok_toml::DocIndex::parse(text)?;
    if let Some(entry) = doc.entries.iter().find(|entry| {
        doc.sections[entry.section_idx].kind != grok_toml::SectionKind::ArrayTable
            && entry.full_path == ["permission"]
    }) && matches!(entry.kind, grok_toml::ValueKind::InlineTable)
    {
        return Err(
            "Its `permission` is written as an inline table; Synchord left the file unchanged."
                .into(),
        );
    }
    Ok(())
}

fn rewrite_compact(
    original: &str,
    behavior: PermissionBehavior,
    rule: &str,
    remove: bool,
) -> Result<String, String> {
    ensure_permission_editable(original)?;
    let mut current = original.to_owned();
    if remove {
        while let Some(idx) = compact_list_for(&parse_permissions(&current)?, behavior)
            .iter()
            .position(|item| item == rule)
        {
            current = grok_toml::remove_array_element(
                &current,
                &["permission"],
                behavior_name(behavior),
                idx,
                true,
            )?;
        }
        return Ok(current);
    }
    for other in [
        PermissionBehavior::Allow,
        PermissionBehavior::Ask,
        PermissionBehavior::Deny,
    ] {
        if other == behavior {
            continue;
        }
        while let Some(idx) = compact_list_for(&parse_permissions(&current)?, other)
            .iter()
            .position(|item| item == rule)
        {
            current = grok_toml::remove_array_element(
                &current,
                &["permission"],
                behavior_name(other),
                idx,
                true,
            )?;
        }
    }
    if compact_list_for(&parse_permissions(&current)?, behavior)
        .iter()
        .any(|item| item == rule)
    {
        return Ok(current);
    }
    let rendered = grok_toml::format_basic_string(rule)?;
    grok_toml::append_array_items(
        &current,
        &["permission"],
        behavior_name(behavior),
        &[rendered],
        false,
    )
    .map_err(|err| match err {
        grok_toml::ArrayEditError::NotArray => {
            format!(
                "Its `permission.{}` is not a list.",
                behavior_name(behavior)
            )
        }
        grok_toml::ArrayEditError::Message(msg) => msg,
    })
}

enum StructuredKind {
    Inline(Vec<StructuredPermissionRule>),
    Aot(Vec<(usize, usize, StructuredPermissionRule)>),
}

fn inspect_structured(text: &str) -> Result<StructuredKind, String> {
    ensure_permission_editable(text)?;
    let parsed = parse_permissions(text)?;
    let doc = grok_toml::DocIndex::parse(text)?;
    let aot_spans: Vec<(usize, usize)> = doc
        .sections
        .iter()
        .filter(|sec| {
            sec.kind == grok_toml::SectionKind::ArrayTable
                && sec.path.len() == 2
                && sec.path[0] == "permission"
                && sec.path[1] == "rules"
        })
        .map(|sec| (sec.header_start, sec.body_end))
        .collect();
    if !aot_spans.is_empty() && aot_spans.len() == parsed.rules.len() {
        let blocks = aot_spans
            .into_iter()
            .zip(parsed.rules)
            .map(|((start, end), rule)| (start, end, rule))
            .collect();
        return Ok(StructuredKind::Aot(blocks));
    }
    Ok(StructuredKind::Inline(parsed.rules))
}

fn rewrite_structured(
    original: &str,
    rule: &StructuredPermissionRule,
    remove: bool,
) -> Result<String, String> {
    let mut current = original.to_owned();
    if remove {
        while let Some(next) = remove_one_structured(&current, |cand| cand == rule)? {
            current = next;
        }
        return Ok(current);
    }
    while let Some(next) = remove_one_structured(&current, |cand| {
        cand != rule && cand.tool == rule.tool && cand.pattern == rule.pattern
    })? {
        current = next;
    }
    let kind = inspect_structured(&current)?;
    match kind {
        StructuredKind::Aot(blocks) => {
            if blocks.iter().any(|(_, _, cand)| cand == rule) {
                return Ok(current);
            }
            append_aot_rule(&current, rule)
        }
        StructuredKind::Inline(rules) => {
            if rules.contains(rule) {
                return Ok(current);
            }
            let rendered = format_inline_rule(rule)?;
            grok_toml::append_array_items(&current, &["permission"], "rules", &[rendered], true)
                .map_err(|err| match err {
                    grok_toml::ArrayEditError::NotArray => {
                        "Its `permission.rules` is not a list.".to_owned()
                    }
                    grok_toml::ArrayEditError::Message(msg) => msg,
                })
        }
    }
}

fn remove_one_structured(
    text: &str,
    predicate: impl Fn(&StructuredPermissionRule) -> bool,
) -> Result<Option<String>, String> {
    match inspect_structured(text)? {
        StructuredKind::Inline(rules) => {
            let Some(idx) = rules.iter().position(predicate) else {
                return Ok(None);
            };
            Ok(Some(grok_toml::remove_array_element(
                text,
                &["permission"],
                "rules",
                idx,
                true,
            )?))
        }
        StructuredKind::Aot(blocks) => {
            let Some((start, end, _)) = blocks.into_iter().find(|(_, _, cand)| predicate(cand))
            else {
                return Ok(None);
            };
            let mut out = String::with_capacity(text.len());
            out.push_str(&text[..start]);
            out.push_str(&text[end..]);
            Ok(Some(out))
        }
    }
}

fn append_aot_rule(text: &str, rule: &StructuredPermissionRule) -> Result<String, String> {
    let newline = grok_toml::detect_newline(text);
    let mut block = format!(
        "[[permission.rules]]{newline}action = {}{newline}tool = {}{newline}",
        grok_toml::format_basic_string(behavior_name(rule.action))?,
        grok_toml::format_basic_string(&rule.tool)?,
    );
    if let Some(pattern) = &rule.pattern {
        block.push_str(&format!(
            "pattern = {}{newline}",
            grok_toml::format_basic_string(pattern)?
        ));
    }
    Ok(grok_toml::append_section_block(text, &block))
}

fn format_inline_rule(rule: &StructuredPermissionRule) -> Result<String, String> {
    let action = grok_toml::format_basic_string(behavior_name(rule.action))?;
    let tool = grok_toml::format_basic_string(&rule.tool)?;
    match &rule.pattern {
        Some(pattern) => Ok(format!(
            "{{ action = {action}, tool = {tool}, pattern = {} }}",
            grok_toml::format_basic_string(pattern)?
        )),
        None => Ok(format!("{{ action = {action}, tool = {tool} }}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_compact_and_structured_grok_rules() {
        for ok in [
            "Bash(git *)",
            "Bash",
            "Read(src/**)",
            "Write(**/*.md)",
            "Edit(**/*.rs)",
            "Grep",
            "Glob(**/*.toml)",
            "MCPTool(linear__*)",
            "mcp__linear__get_issue",
            "mcp__*",
            "WebFetch(domain:example.com)",
            "WebSearch",
            "AgentMessage(*)",
            "SendSubagentMessage(sub-*)",
            "SendAgentMessage(*)",
            "Task",
            "*",
        ] {
            assert!(valid_compact_rule(ok), "should accept {ok}");
        }
        for bad in [
            "",
            "UnknownTool(foo)",
            "Bash()",
            "Bash(   )",
            "Bash(git *",
            "mcp__",
            "mcp__demo(x)",
            "Task(subagent)",
            "Bash(a\nb)",
        ] {
            assert!(!valid_compact_rule(bad), "should reject {bad:?}");
        }

        for tool in [
            "any",
            "bash",
            "read",
            "edit",
            "grep",
            "mcp",
            "webfetch",
            "websearch",
            "agentmessage",
            "agent_message",
        ] {
            assert!(
                normalize_structured_rule(
                    StructuredPermissionRule {
                        action: PermissionBehavior::Allow,
                        tool: tool.into(),
                        pattern: Some("git *".into()),
                    },
                    false,
                )
                .is_ok(),
                "should accept structured tool {tool}"
            );
        }
        for bad_tool in ["write", "glob", "*", "unknown", "Bash"] {
            assert!(
                normalize_structured_rule(
                    StructuredPermissionRule {
                        action: PermissionBehavior::Allow,
                        tool: bad_tool.into(),
                        pattern: None,
                    },
                    false,
                )
                .is_err(),
                "should reject structured tool {bad_tool}"
            );
        }
    }

    #[test]
    fn preserves_comments_order_and_line_endings_across_compact_and_structured_edits() {
        let original = "\
# top comment
theme = \"dark\" # keep

[compat.claude]
skills = true

[permission]
# block destructive commands
deny = [
  \"Read(/Users/me/private/**)\", # keep comment 1
  \"Bash(rm -rf *)\", # keep comment 2
]
allow = ['Bash(git *)'] # inline allow comment
rules = [
  { action = \"allow\", tool = \"read\" }, # keep rule comment
  { action = \"deny\", tool = \"bash\", pattern = \"sudo *\" },
]

[features]
feedback = false
";
        // 1. Move `Bash(git *)` from allow -> ask, and add `Bash(cargo test *)` to allow.
        let step1 =
            rewrite_compact(original, PermissionBehavior::Ask, "Bash(git *)", false).unwrap();
        let step2 = rewrite_compact(
            &step1,
            PermissionBehavior::Allow,
            "Bash(cargo test *)",
            false,
        )
        .unwrap();
        // 2. Remove `Read(/Users/me/private/**)` from deny while keeping `Bash(rm -rf *)` and its comment.
        let step3 = rewrite_compact(
            &step2,
            PermissionBehavior::Deny,
            "Read(/Users/me/private/**)",
            true,
        )
        .unwrap();
        // 3. Update structured `{ tool = "read" }` from allow -> ask and add `{ action = "deny", tool = "agentmessage", pattern = "*" }`.
        let step4 = rewrite_structured(
            &step3,
            &StructuredPermissionRule {
                action: PermissionBehavior::Ask,
                tool: "read".into(),
                pattern: None,
            },
            false,
        )
        .unwrap();
        let step5 = rewrite_structured(
            &step4,
            &StructuredPermissionRule {
                action: PermissionBehavior::Deny,
                tool: "agentmessage".into(),
                pattern: Some("*".into()),
            },
            false,
        )
        .unwrap();

        assert!(step5.contains("# top comment\ntheme = \"dark\" # keep\n"));
        assert!(step5.contains("# block destructive commands\n"));
        assert!(step5.contains("\"Bash(rm -rf *)\", # keep comment 2\n"));
        assert!(!step5.contains("Read(/Users/me/private/**)"));
        assert!(step5.contains("[features]\nfeedback = false\n"));

        let parsed = parse_permissions(&step5).unwrap();
        assert_eq!(parsed.allow, ["Bash(cargo test *)"]);
        assert_eq!(parsed.ask, ["Bash(git *)"]);
        assert_eq!(parsed.deny, ["Bash(rm -rf *)"]);
        assert_eq!(
            parsed.rules,
            vec![
                StructuredPermissionRule {
                    action: PermissionBehavior::Deny,
                    tool: "bash".into(),
                    pattern: Some("sudo *".into()),
                },
                StructuredPermissionRule {
                    action: PermissionBehavior::Ask,
                    tool: "read".into(),
                    pattern: None,
                },
                StructuredPermissionRule {
                    action: PermissionBehavior::Deny,
                    tool: "agentmessage".into(),
                    pattern: Some("*".into()),
                },
            ]
        );

        // CRLF preservation
        let crlf = "[features]\r\nfeedback = true\r\n";
        let crlf_edited =
            rewrite_compact(crlf, PermissionBehavior::Deny, "Bash(rm -rf *)", false).unwrap();
        assert_eq!(
            crlf_edited,
            "[features]\r\nfeedback = true\r\n\r\n[permission]\r\ndeny = [\"Bash(rm -rf *)\"]\r\n"
        );
    }

    #[test]
    fn reads_and_edits_array_of_tables_permission_rules() {
        let original = "\
[permission]
allow = [\"Bash(git status)\"]

[[permission.rules]]
action = \"deny\"
tool = \"bash\"
pattern = \"echo AOT_DENY*\"

[session]
load_envrc = false
";
        let parsed = parse_permissions(original).unwrap();
        assert_eq!(parsed.allow, ["Bash(git status)"]);
        assert_eq!(
            parsed.rules,
            vec![StructuredPermissionRule {
                action: PermissionBehavior::Deny,
                tool: "bash".into(),
                pattern: Some("echo AOT_DENY*".into()),
            }]
        );

        let added = rewrite_structured(
            original,
            &StructuredPermissionRule {
                action: PermissionBehavior::Allow,
                tool: "grep".into(),
                pattern: None,
            },
            false,
        )
        .unwrap();
        assert!(added.contains("[session]\nload_envrc = false\n"));
        assert_eq!(parse_permissions(&added).unwrap().rules.len(), 2);

        let removed = rewrite_structured(
            &added,
            &StructuredPermissionRule {
                action: PermissionBehavior::Deny,
                tool: "bash".into(),
                pattern: Some("echo AOT_DENY*".into()),
            },
            true,
        )
        .unwrap();
        let after = parse_permissions(&removed).unwrap();
        assert_eq!(
            after.rules,
            vec![StructuredPermissionRule {
                action: PermissionBehavior::Allow,
                tool: "grep".into(),
                pattern: None,
            }]
        );
    }

    #[test]
    fn trusted_folders_toml_detects_trusted_repo_ancestor() {
        let root = tempfile::tempdir().unwrap();
        let grok_home = root.path().join(".grok");
        let repo = root.path().join("repo");
        let sub = repo.join("crates/sub");
        std::fs::create_dir_all(&grok_home).unwrap();
        std::fs::create_dir_all(&sub).unwrap();
        assert!(!is_workspace_trusted(&grok_home, &sub));

        std::fs::write(
            grok_home.join("trusted_folders.toml"),
            format!(
                "[folders.{}]\ntrusted = true\ndecided_at = 1795401630\n",
                grok_toml::format_basic_string(&repo.to_string_lossy()).unwrap()
            ),
        )
        .unwrap();
        assert!(is_workspace_trusted(&grok_home, &repo));
        assert!(is_workspace_trusted(&grok_home, &sub));
    }

    #[test]
    fn dotted_permission_and_multiline_array_without_trailing_comma_stay_valid_toml() {
        let dotted = "permission.allow = [\n  \"Bash(ls)\",\n  \"Bash(pwd)\"\n]\n\n[[permission.rules]]\naction = \"deny\"\ntool = \"bash\"\n";
        let edited =
            rewrite_compact(dotted, PermissionBehavior::Allow, "Bash(git *)", false).unwrap();
        assert!(grok_toml::parse_table(&edited).is_ok(), "{edited}");
        let parsed = parse_permissions(&edited).unwrap();
        assert_eq!(parsed.allow, ["Bash(ls)", "Bash(pwd)", "Bash(git *)"]);
        assert_eq!(parsed.rules.len(), 1);
    }
}
