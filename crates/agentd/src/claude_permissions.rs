//! Claude Code's permission rules, edited where Claude Code keeps them: the
//! `permissions.allow`, `ask` and `deny` lists of the workspace's local
//! settings (`.claude/settings.local.json`), its project settings
//! (`.claude/settings.json`) and the user's (`settings.json` in Claude
//! Code's configuration directory), and the folders beyond the workspace it
//! may reach (`permissions.additionalDirectories`).
//!
//! A running Claude Code follows a change at once: on 2.1.284 a
//! deny rule written into the local settings refused the conversation's next
//! command, and `get_settings` showed it at the first reading; a folder
//! written into or taken out of the local settings was in its working
//! directories, or gone, 1.5 s later. Everything else in a file
//! stays as it was, in its order; a file that is not a JSON object, or whose
//! `permissions` or lists are not what Claude Code reads, is never rewritten.
use std::{
    fs,
    path::{Path, PathBuf},
};

use indexmap::IndexMap;
use synchord_protocol::{
    AgentKind, AgentPath, ChangeAdditionalDirectoryParams, ChangePermissionRuleParams,
    PermissionBehavior, PermissionRuleFile, PermissionRuleScope, PermissionRules,
    ReadPermissionRulesParams, RpcClient, RpcRequest,
};

use crate::claude_settings::{Json, Settings, load, strings, write};
use crate::session_directories::extra_directory;
use crate::settings_files::{editing, git, ignored_by_git, keep_local_out_of_git};

const LOCAL: &str = crate::settings_files::CLAUDE_LOCAL;
const PROJECT: &str = ".claude/settings.json";
const DIRECTORIES: &str = "additionalDirectories";

pub(crate) async fn handle_request(
    client: &RpcClient,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    let answer = match request.method.as_str() {
        "agent.permissions.read" => {
            match serde_json::from_value::<ReadPermissionRulesParams>(request.params) {
                Ok(params) => read(params.agent, &params.workspace_path).await,
                Err(error) => Err(format!("invalid params: {error}")),
            }
        }
        "agent.permissions.directory" => {
            match serde_json::from_value::<ChangeAdditionalDirectoryParams>(request.params) {
                Ok(params) => change_directory(params).await,
                Err(error) => Err(format!("invalid params: {error}")),
            }
        }
        _ => match serde_json::from_value::<ChangePermissionRuleParams>(request.params) {
            Ok(params) => change(params).await,
            Err(error) => Err(format!("invalid params: {error}")),
        },
    };
    match answer {
        Ok(rules) => {
            client
                .respond_success(request.id, serde_json::to_value(rules)?)
                .await?
        }
        Err(message) => client.respond_error(request.id, -32602, message).await?,
    }
    Ok(true)
}

fn settings_path(scope: PermissionRuleScope, workspace: &Path) -> Option<PathBuf> {
    match scope {
        PermissionRuleScope::Local => Some(workspace.join(LOCAL)),
        PermissionRuleScope::Project => Some(workspace.join(PROJECT)),
        PermissionRuleScope::User => crate::claude_settings::user_settings_path(),
        // Resolved with Git (repository_local_settings), not from the
        // workspace alone.
        PermissionRuleScope::RepositoryLocal => None,
    }
}

/// The repository root's local settings for a workspace in a folder of its
/// repository: the main checkout's, for a linked worktree, whose
/// `.git` the common directory names.
async fn repository_local_settings(workspace: &Path) -> Option<PathBuf> {
    let (code, common) = git(workspace, &["rev-parse", "--git-common-dir"]).await?;
    if code != 0 || common.is_empty() {
        return None;
    }
    let common_path = if Path::new(&common).is_absolute() {
        PathBuf::from(&common)
    } else {
        workspace.join(&common)
    };
    if let Ok(common_dir) = fs::canonicalize(&common_path)
        && common_dir.file_name().is_some_and(|name| name == ".git")
        && let Some(root) = common_dir.parent()
    {
        return Some(root.join(LOCAL));
    }
    let (code, top) = git(workspace, &["rev-parse", "--show-toplevel"]).await?;
    (code == 0 && !top.is_empty()).then(|| PathBuf::from(top).join(LOCAL))
}

async fn read(agent: AgentKind, workspace: &AgentPath) -> Result<PermissionRules, String> {
    if agent == AgentKind::Antigravity {
        return crate::antigravity_server::permissions::read(workspace).await;
    }
    if agent == AgentKind::Codex {
        return crate::codex_permissions::read(workspace).await;
    }
    if agent == AgentKind::Grok {
        return crate::acp_session::grok_permissions::read(workspace).await;
    }
    if agent != AgentKind::Claude {
        return Err("This Agent's permission rules are not edited here.".into());
    }
    let root = Path::new(workspace.as_str());
    let mut files = Vec::new();
    for scope in [
        PermissionRuleScope::Local,
        PermissionRuleScope::Project,
        PermissionRuleScope::User,
    ] {
        let Some(path) = settings_path(scope, root) else {
            continue;
        };
        let mut file = read_file(scope, &path);
        if scope == PermissionRuleScope::Local {
            file.ignored_by_git = ignored_by_git(root).await;
        }
        files.push(file);
    }
    // Claude Code merges the repository root's local settings into a
    // workspace in a folder of the repository (the main checkout's, for a
    // worktree): it is in force there, so it is listed there.
    if let Some(repository_path) = repository_local_settings(root).await
        && repository_path != root.join(LOCAL)
        && repository_path.is_file()
    {
        let mut file = read_file(PermissionRuleScope::RepositoryLocal, &repository_path);
        if let Some(repository_root) = repository_path.parent().and_then(|folder| folder.parent()) {
            file.ignored_by_git = ignored_by_git(repository_root).await;
        }
        files.insert(1, file);
    }
    Ok(PermissionRules {
        agent,
        workspace_path: workspace.clone(),
        files,
        note: None,
    })
}

fn read_file(scope: PermissionRuleScope, path: &Path) -> PermissionRuleFile {
    let mut file = PermissionRuleFile {
        scope,
        path: AgentPath::new(path.to_string_lossy().into_owned())
            .unwrap_or_else(|_| AgentPath::new("/".to_owned()).expect("root is a path")),
        exists: false,
        allow: Vec::new(),
        ask: Vec::new(),
        deny: Vec::new(),
        dropped_rules: Vec::new(),
        rules: None,
        additional_directories: Vec::new(),
        applied: None,
        unreadable: None,
        ignored_by_git: None,
        codex: None,
    };
    match load(path) {
        Ok(None) => {}
        Ok(Some(settings)) => {
            file.exists = true;
            match settings.get("permissions") {
                None => {}
                Some(Json::Object(permissions)) => {
                    file.allow = strings(permissions.get("allow"));
                    file.ask = strings(permissions.get("ask"));
                    file.deny = strings(permissions.get("deny"));
                    file.additional_directories = strings(permissions.get(DIRECTORIES));
                    file.dropped_rules = file
                        .allow
                        .iter()
                        .chain(&file.ask)
                        .chain(&file.deny)
                        .filter(|rule| !rule_shape(rule))
                        .cloned()
                        .collect();
                }
                Some(_) => file.unreadable = Some("Its `permissions` is not an object.".into()),
            }
        }
        Err(reason) => {
            file.exists = true;
            file.unreadable = Some(reason);
        }
    }
    file
}

fn behavior_key(behavior: PermissionBehavior) -> &'static str {
    match behavior {
        PermissionBehavior::Allow => "allow",
        PermissionBehavior::Ask => "ask",
        PermissionBehavior::Deny => "deny",
    }
}

/// A rule as Claude Code writes one: a tool's name (`Bash`, `WebFetch`,
/// `mcp__server__tool`), with what it matches in parentheses when it names
/// one (`Bash(npm run test:*)`).
fn valid_rule(rule: &str) -> bool {
    !rule.is_empty()
        && rule.len() <= 1024
        && !rule.chars().any(char::is_control)
        && rule_shape(rule)
}

/// Whether Claude Code keeps a rule it reads (2.1.329, measured: it drops
/// the one rule, without a word, and the rest of the file holds). A rule
/// that spans lines, or is longer than a page here takes, is Claude
/// Code's own writing and is kept, so this says nothing of length.
fn rule_shape(rule: &str) -> bool {
    if rule.is_empty() {
        return false;
    }
    let (name, specifier) = match rule.find('(') {
        Some(at) => (&rule[..at], Some(&rule[at..])),
        None => (rule, None),
    };
    // Its tools are named with a capital (`Bash`), or are an MCP tool
    // (`mcp__server__tool`, never with a specifier of its own).
    let named = if let Some(server) = name.strip_prefix("mcp__") {
        server
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_-*".contains(character))
    } else {
        name.chars()
            .next()
            .is_some_and(|first| first.is_ascii_uppercase())
            && name
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || "_-.*:".contains(character))
    };
    if !named {
        return false;
    }
    let Some(specifier) = specifier else {
        return true;
    };
    if name.starts_with("mcp__")
        || specifier.len() <= 2
        || !specifier.ends_with(')')
        || specifier[1..].contains(")(")
    {
        return false;
    }
    let content = &specifier[1..specifier.len() - 1];
    if content.trim().is_empty() {
        return false;
    }
    match name {
        // `:*` ends a command prefix, and the prefix before it is not empty.
        "Bash" => {
            !content.trim_start().starts_with(':')
                && (!content.contains(":*") || content.trim_end().ends_with(":*"))
        }
        "WebFetch" => content.trim_start().starts_with("domain:"),
        "WebSearch" => !content.contains('*'),
        // For every other tool `:*` is not a wildcard Claude Code reads.
        _ => !content.contains(":*"),
    }
}

async fn change(params: ChangePermissionRuleParams) -> Result<PermissionRules, String> {
    if params.agent == AgentKind::Antigravity {
        return crate::antigravity_server::permissions::change(params).await;
    }
    if params.agent == AgentKind::Codex {
        return crate::codex_permissions::change(params).await;
    }
    if params.agent == AgentKind::Grok {
        return crate::acp_session::grok_permissions::change(params).await;
    }
    if params.agent != AgentKind::Claude {
        return Err("This Agent's permission rules are not edited here.".into());
    }
    if params.structured_rule.is_some() {
        return Err(
            "Claude Code permission rules use string patterns, not structured object rules.".into(),
        );
    }
    // Removing takes the rule as the file holds it, without trimming or
    // holding it to what adding takes: Claude Code itself writes rules
    // that span lines, and longer ones, and the page must be able to
    // take them out again.
    let rule = if params.remove {
        params.rule.clone()
    } else {
        let rule = params.rule.trim().to_owned();
        if !valid_rule(&rule) {
            return Err("Write a rule as Claude Code does: a tool's name, with what it matches in parentheses, such as Bash(npm run test:*).".into());
        }
        rule
    };
    edit(
        params.agent,
        &params.workspace_path,
        params.scope,
        params.remove,
        |settings| apply(settings, params.behavior, &rule, params.remove),
    )
    .await
}

/// A folder added to one settings file's `additionalDirectories`, as Claude
/// Code's `/add-dir` remembers one: an existing folder outside the workspace,
/// as a full path. Or one the file has, removed.
async fn change_directory(
    params: ChangeAdditionalDirectoryParams,
) -> Result<PermissionRules, String> {
    if params.agent == AgentKind::Antigravity {
        return crate::antigravity_server::permissions::change_directory();
    }
    if params.agent == AgentKind::Grok {
        return crate::acp_session::grok_permissions::change_directory();
    }
    if params.agent != AgentKind::Claude {
        return Err("This Agent's permission rules are not edited here.".into());
    }
    let directory = if params.remove {
        params.directory.clone()
    } else {
        extra_directory(Path::new(params.workspace_path.as_str()), &params.directory)?
            .to_string_lossy()
            .into_owned()
    };
    edit(
        params.agent,
        &params.workspace_path,
        params.scope,
        params.remove,
        |settings| apply_directory(settings, &directory, params.remove),
    )
    .await
}

/// One settings file changed by `apply`, then all three read again.
async fn edit(
    agent: AgentKind,
    workspace_path: &AgentPath,
    scope: PermissionRuleScope,
    remove: bool,
    apply: impl FnOnce(&mut Settings) -> Result<bool, String>,
) -> Result<PermissionRules, String> {
    let workspace = Path::new(workspace_path.as_str());
    if scope != PermissionRuleScope::User && !workspace.is_dir() {
        return Err("The workspace folder is not there.".into());
    }
    let path = if scope == PermissionRuleScope::RepositoryLocal {
        repository_local_settings(workspace)
            .await
            .ok_or("Claude Code's settings folder could not be found.")?
    } else {
        settings_path(scope, workspace)
            .ok_or("Claude Code's settings folder could not be found.")?
    };
    let created = editing(&path, || {
        let loaded = load(&path)
            .map_err(|reason| format!("{} was not changed. {reason}", path.display()))?;
        let created = loaded.is_none();
        if created && remove {
            return Ok(false);
        }
        let mut settings = loaded.unwrap_or_default();
        let changed = apply(&mut settings)
            .map_err(|reason| format!("{} was not changed. {reason}", path.display()))?;
        if changed {
            write(&path, &Json::Object(settings))
                .map_err(|error| format!("{} could not be written: {error}", path.display()))?;
        }
        Ok::<_, String>(created && changed)
    })?;
    // Kept out of the repository, as Claude Code keeps the local settings it
    // creates.
    if created
        && matches!(
            scope,
            PermissionRuleScope::Local | PermissionRuleScope::RepositoryLocal
        )
    {
        let file_workspace = if scope == PermissionRuleScope::RepositoryLocal {
            path.parent()
                .and_then(|folder| folder.parent())
                .unwrap_or(workspace)
        } else {
            workspace
        };
        keep_local_out_of_git(file_workspace).await;
    }
    read(agent, workspace_path).await
}

/// The folder added to `permissions.additionalDirectories`, or removed from
/// it. Whether anything changed.
fn apply_directory(settings: &mut Settings, directory: &str, remove: bool) -> Result<bool, String> {
    let permissions = settings
        .entry("permissions".to_owned())
        .or_insert_with(|| Json::Object(IndexMap::new()));
    let Json::Object(permissions) = permissions else {
        return Err("Its `permissions` is not an object.".into());
    };
    let entry = Json::String(directory.to_owned());
    let changed = match permissions.get_mut(DIRECTORIES) {
        Some(Json::Array(list)) if remove => {
            let before = list.len();
            list.retain(|item| item != &entry);
            let changed = list.len() != before;
            if list.is_empty() {
                permissions.shift_remove(DIRECTORIES);
            }
            changed
        }
        Some(Json::Array(list)) => {
            let fresh = !list.contains(&entry);
            if fresh {
                list.push(entry);
            }
            fresh
        }
        Some(_) => return Err(format!("Its `permissions.{DIRECTORIES}` is not a list.")),
        None if remove => false,
        None => {
            permissions.insert(DIRECTORIES.to_owned(), Json::Array(vec![entry]));
            true
        }
    };
    if permissions.is_empty() {
        settings.shift_remove("permissions");
    }
    Ok(changed)
}

/// The rule added to one behavior's list, and taken from the file's other
/// two, which would otherwise decide for it; or removed. Whether anything
/// changed.
fn apply(
    settings: &mut Settings,
    behavior: PermissionBehavior,
    rule: &str,
    remove: bool,
) -> Result<bool, String> {
    let permissions = settings
        .entry("permissions".to_owned())
        .or_insert_with(|| Json::Object(IndexMap::new()));
    let Json::Object(permissions) = permissions else {
        return Err("Its `permissions` is not an object.".into());
    };
    let mut changed = false;
    for other in [
        PermissionBehavior::Allow,
        PermissionBehavior::Ask,
        PermissionBehavior::Deny,
    ] {
        let key = behavior_key(other);
        let target = other == behavior;
        if !target && remove {
            continue;
        }
        if !target || remove {
            if let Some(Json::Array(list)) = permissions.get_mut(key) {
                let before = list.len();
                list.retain(|item| item != &Json::String(rule.to_owned()));
                changed |= list.len() != before;
                if list.is_empty() {
                    permissions.shift_remove(key);
                }
            } else if permissions.get(key).is_some() && target {
                return Err(format!("Its `permissions.{key}` is not a list."));
            }
            continue;
        }
        let list = permissions
            .entry(key.to_owned())
            .or_insert_with(|| Json::Array(Vec::new()));
        let Json::Array(list) = list else {
            return Err(format!("Its `permissions.{key}` is not a list."));
        };
        if !list.contains(&Json::String(rule.to_owned())) {
            list.push(Json::String(rule.to_owned()));
            changed = true;
        }
    }
    if permissions.is_empty() {
        settings.shift_remove("permissions");
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn object(value: serde_json::Value) -> IndexMap<String, Json> {
        match serde_json::from_value::<Json>(value).unwrap() {
            Json::Object(object) => object,
            _ => unreachable!(),
        }
    }

    fn text(settings: &IndexMap<String, Json>) -> String {
        serde_json::to_string(&Json::Object(settings.clone())).unwrap()
    }

    #[test]
    fn rules_are_written_as_claude_code_reads_them() {
        for rule in [
            "Bash",
            "Bash(npm run test:*)",
            "Read(./.env)",
            "WebFetch(domain:docs.rs)",
            "mcp__github__create_issue",
            "mcp__github__*",
        ] {
            assert!(valid_rule(rule), "{rule}");
        }
        for rule in ["", "(x)", "Bash(", "Bash()", "Ba sh", "Bash(x)\n", "1Bash"] {
            assert!(!valid_rule(rule), "{rule:?}");
        }
    }

    #[test]
    fn rules_claude_code_drops_are_named_and_its_own_are_not() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        let heredoc = "Bash(git commit -m \"$(cat <<'EOF'\nfix\nEOF\n)\")";
        fs::write(
            &path,
            serde_json::to_string(&json!({"permissions": {"allow": [heredoc], "deny": ["bash(touch:*)", "Bash(touch:*)"]}}))
                .unwrap(),
        )
        .unwrap();
        let file = read_file(PermissionRuleScope::Project, &path);
        assert_eq!(file.deny, ["bash(touch:*)", "Bash(touch:*)"]);
        assert_eq!(file.dropped_rules, ["bash(touch:*)"]);
        assert!(file.allow.contains(&heredoc.to_owned()));
    }

    #[test]
    fn a_rule_joins_one_list_and_leaves_the_others_and_the_rest_in_order() {
        let mut settings = object(json!({
            "model": "opus", "env": {"B": "2", "A": "1"},
            "permissions": {"ask": ["Bash(git push:*)"], "deny": ["Read(./.env)"], "defaultMode": "plan"},
            "hooks": {}
        }));
        assert!(
            apply(
                &mut settings,
                PermissionBehavior::Allow,
                "Bash(git push:*)",
                false
            )
            .unwrap()
        );
        assert_eq!(
            text(&settings),
            r#"{"model":"opus","env":{"B":"2","A":"1"},"permissions":{"deny":["Read(./.env)"],"defaultMode":"plan","allow":["Bash(git push:*)"]},"hooks":{}}"#
        );
        // Again: nothing to change.
        assert!(
            !apply(
                &mut settings,
                PermissionBehavior::Allow,
                "Bash(git push:*)",
                false
            )
            .unwrap()
        );
        assert!(
            apply(
                &mut settings,
                PermissionBehavior::Allow,
                "Bash(git push:*)",
                true
            )
            .unwrap()
        );
        assert!(
            apply(
                &mut settings,
                PermissionBehavior::Deny,
                "Read(./.env)",
                true
            )
            .unwrap()
        );
        assert_eq!(
            text(&settings),
            r#"{"model":"opus","env":{"B":"2","A":"1"},"permissions":{"defaultMode":"plan"},"hooks":{}}"#
        );
    }

    #[test]
    fn what_claude_code_would_not_read_is_never_rewritten() {
        let mut odd = object(json!({"permissions": ["Bash"]}));
        assert!(apply(&mut odd, PermissionBehavior::Allow, "Bash", false).is_err());
        let mut odd = object(json!({"permissions": {"allow": "Bash"}}));
        assert!(apply(&mut odd, PermissionBehavior::Allow, "Read", false).is_err());
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(&path, "{ \"permissions\": ").unwrap();
        assert_eq!(load(&path).unwrap_err(), "It is not valid JSON.");
        let file = read_file(PermissionRuleScope::Project, &path);
        assert!(file.exists);
        assert_eq!(file.unreadable.as_deref(), Some("It is not valid JSON."));
    }

    #[tokio::test]
    async fn the_local_settings_are_changed_in_place_and_read_again() {
        let root = tempfile::tempdir().unwrap();
        let workspace = AgentPath::new(root.path().to_string_lossy().into_owned()).unwrap();
        fs::create_dir(root.path().join(".claude")).unwrap();
        fs::write(
            root.path().join(LOCAL),
            "{\n  \"enabledMcpjsonServers\": [\"x\"]\n}\n",
        )
        .unwrap();
        let change = |behavior, rule: &str, remove| ChangePermissionRuleParams {
            agent: AgentKind::Claude,
            workspace_path: workspace.clone(),
            scope: PermissionRuleScope::Local,
            behavior,
            rule: rule.to_owned(),
            remove,
            codex: None,
            structured_rule: None,
        };
        let rules = super::change(change(PermissionBehavior::Deny, " Bash(rm:*) ", false))
            .await
            .unwrap();
        let local = &rules.files[0];
        assert_eq!(local.scope, PermissionRuleScope::Local);
        assert_eq!(local.deny, ["Bash(rm:*)"]);
        assert_eq!(
            fs::read_to_string(root.path().join(LOCAL)).unwrap(),
            "{\n  \"enabledMcpjsonServers\": [\n    \"x\"\n  ],\n  \"permissions\": {\n    \"deny\": [\n      \"Bash(rm:*)\"\n    ]\n  }\n}\n"
        );
        let rules = super::change(change(PermissionBehavior::Deny, "Bash(rm:*)", true))
            .await
            .unwrap();
        assert!(rules.files[0].deny.is_empty());
        assert_eq!(
            fs::read_to_string(root.path().join(LOCAL)).unwrap(),
            "{\n  \"enabledMcpjsonServers\": [\n    \"x\"\n  ]\n}\n"
        );
        // Another Agent's are not Synchord's to edit.
        assert!(super::read(AgentKind::Muse, &workspace).await.is_err());
        // Removing what a missing file does not hold creates nothing.
        let project = ChangePermissionRuleParams {
            scope: PermissionRuleScope::Project,
            ..change(PermissionBehavior::Allow, "Bash", true)
        };
        super::change(project).await.unwrap();
        assert!(!root.path().join(PROJECT).exists());
    }

    #[tokio::test]
    async fn local_settings_it_creates_are_kept_out_of_the_repository() {
        let root = tempfile::tempdir().unwrap();
        let initialized = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(root.path())
            .status();
        if !initialized.is_ok_and(|status| status.success()) {
            return; // No Git here: nothing to keep it out of.
        }
        // Claude Code may already ignore the file in this person's global
        // excludes; this repository reads none.
        let empty = root.path().join(".git/no-excludes");
        fs::write(&empty, "").unwrap();
        std::process::Command::new("git")
            .args(["config", "core.excludesFile"])
            .arg(&empty)
            .current_dir(root.path())
            .status()
            .unwrap();
        let workspace = AgentPath::new(root.path().to_string_lossy().into_owned()).unwrap();
        assert_eq!(ignored_by_git(root.path()).await, Some(false));
        // The person's own patterns, one of them not UTF-8: they stay, word for word.
        let theirs = b"# mine\nbuild-\xe9/\n".to_vec();
        fs::create_dir_all(root.path().join(".git/info")).unwrap();
        fs::write(root.path().join(".git/info/exclude"), &theirs).unwrap();
        let rules = super::change(ChangePermissionRuleParams {
            agent: AgentKind::Claude,
            workspace_path: workspace,
            scope: PermissionRuleScope::Local,
            behavior: PermissionBehavior::Allow,
            rule: "Bash(cargo test:*)".to_owned(),
            remove: false,
            codex: None,
            structured_rule: None,
        })
        .await
        .unwrap();
        assert_eq!(rules.files[0].ignored_by_git, Some(true));
        let exclude = fs::read(root.path().join(".git/info/exclude")).unwrap();
        assert!(exclude.starts_with(&theirs), "{exclude:?}");
        assert!(exclude.ends_with(b".claude/settings.local.json\n"));
    }

    #[test]
    fn a_folder_joins_the_list_once_and_leaves_it_with_the_rest_in_order() {
        let mut settings = object(json!({
            "permissions": {"allow": ["Bash"], "additionalDirectories": ["/a"]},
            "model": "opus"
        }));
        assert!(apply_directory(&mut settings, "/b", false).unwrap());
        assert!(!apply_directory(&mut settings, "/b", false).unwrap());
        assert_eq!(
            text(&settings),
            r#"{"permissions":{"allow":["Bash"],"additionalDirectories":["/a","/b"]},"model":"opus"}"#
        );
        assert!(apply_directory(&mut settings, "/a", true).unwrap());
        assert!(apply_directory(&mut settings, "/b", true).unwrap());
        assert!(!apply_directory(&mut settings, "/b", true).unwrap());
        assert_eq!(
            text(&settings),
            r#"{"permissions":{"allow":["Bash"]},"model":"opus"}"#
        );
        let mut odd = object(json!({"permissions": {"additionalDirectories": "/a"}}));
        assert!(apply_directory(&mut odd, "/b", false).is_err());
    }

    #[test]
    fn a_folder_is_an_existing_one_outside_the_workspace() {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("ws");
        let shared = root.path().join("shared");
        fs::create_dir_all(workspace.join("src")).unwrap();
        fs::create_dir(&shared).unwrap();
        assert_eq!(extra_directory(&workspace, "../shared").unwrap(), shared);
        assert_eq!(
            extra_directory(&workspace, &format!(" {}/ ", shared.display())).unwrap(),
            shared
        );
        assert!(
            extra_directory(&workspace, "src")
                .unwrap_err()
                .contains("in the workspace")
        );
        assert!(
            extra_directory(&workspace, ".")
                .unwrap_err()
                .contains("in the workspace")
        );
        assert!(
            extra_directory(&workspace, "../missing")
                .unwrap_err()
                .contains("no folder at that path")
        );
        assert!(extra_directory(&workspace, "").is_err());
        assert!(extra_directory(&workspace, "a\nb").is_err());
    }

    #[tokio::test]
    async fn a_folder_is_kept_in_the_settings_file_chosen() {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("ws");
        let shared = root.path().join("shared");
        fs::create_dir(&workspace).unwrap();
        fs::create_dir(&shared).unwrap();
        let workspace_path = AgentPath::new(workspace.to_string_lossy().into_owned()).unwrap();
        let change = |directory: &str, remove| ChangeAdditionalDirectoryParams {
            agent: AgentKind::Claude,
            workspace_path: workspace_path.clone(),
            scope: PermissionRuleScope::Project,
            directory: directory.to_owned(),
            remove,
        };
        let rules = change_directory(change("../shared", false)).await.unwrap();
        let project = &rules.files[1];
        assert_eq!(project.scope, PermissionRuleScope::Project);
        assert_eq!(
            project.additional_directories,
            [shared.to_string_lossy().into_owned()]
        );
        assert!(change_directory(change("../missing", false)).await.is_err());
        let rules = change_directory(change(&shared.to_string_lossy(), true))
            .await
            .unwrap();
        assert!(rules.files[1].additional_directories.is_empty());
        assert_eq!(fs::read_to_string(workspace.join(PROJECT)).unwrap(), "{}\n");
        // Another Agent's are not Synchord's to edit.
        assert!(
            change_directory(ChangeAdditionalDirectoryParams {
                agent: AgentKind::Codex,
                ..change("../shared", false)
            })
            .await
            .is_err()
        );
    }

    fn local_change(
        workspace: &AgentPath,
        behavior: PermissionBehavior,
        rule: &str,
        remove: bool,
    ) -> ChangePermissionRuleParams {
        ChangePermissionRuleParams {
            agent: AgentKind::Claude,
            workspace_path: workspace.clone(),
            scope: PermissionRuleScope::Local,
            behavior,
            rule: rule.to_owned(),
            remove,
            codex: None,
            structured_rule: None,
        }
    }

    // Measured on Claude Code 2.1.329 with an isolated HOME and a loopback
    // model: each of these, written into a settings file, is left out of what
    // `get_settings` reports in force, with no word on stderr, while the rest
    // of the file holds; with `"deny": ["bash(touch:*)"]` alone, `touch
    // marker` ran. The page lists the rule as denied all the same.
    #[tokio::test]
    async fn a_rule_claude_code_drops_is_not_listed_as_if_it_held() {
        let root = tempfile::tempdir().unwrap();
        let workspace = AgentPath::new(root.path().to_string_lossy().into_owned()).unwrap();
        let mut listed = Vec::new();
        for rule in [
            "bash(touch:*)",
            "Read(src:*)",
            "mcp__github(x)",
            "WebFetch(https://example.com)",
            "Bash(:*)",
            "WebSearch(foo*)",
        ] {
            let answer = super::change(local_change(
                &workspace,
                PermissionBehavior::Deny,
                rule,
                false,
            ))
            .await;
            if answer.is_ok_and(|rules| rules.files[0].deny.contains(&rule.to_owned())) {
                listed.push(rule);
            }
        }
        assert!(
            listed.is_empty(),
            "listed as denied, and dropped by Claude Code: {listed:?}"
        );
    }

    // A settings file kept as a link into a dotfiles
    // folder: Claude Code 2.1.329 writes a rule it is told to remember through
    // the link (measured, `claude_rules.py symlink:user`). Here the link is
    // replaced by a file of its own and what it pointed at never changes.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_linked_settings_file_stays_a_link() {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("ws");
        let dotfiles = root.path().join("dotfiles");
        fs::create_dir_all(workspace.join(".claude")).unwrap();
        fs::create_dir(&dotfiles).unwrap();
        let kept = dotfiles.join("settings.local.json");
        fs::write(&kept, "{\n  \"model\": \"opus\"\n}\n").unwrap();
        let link = workspace.join(LOCAL);
        std::os::unix::fs::symlink(&kept, &link).unwrap();
        let workspace = AgentPath::new(workspace.to_string_lossy().into_owned()).unwrap();
        let answer = super::change(local_change(
            &workspace,
            PermissionBehavior::Deny,
            "Bash(rm:*)",
            false,
        ))
        .await;
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the link was replaced by a file of its own"
        );
        // Refusing a linked file would keep it too; a change that is made
        // reaches the file the link names.
        if answer.is_ok() {
            assert!(
                fs::read_to_string(&kept).unwrap().contains("Bash(rm:*)"),
                "the file the link names was not changed"
            );
        }
    }

    // Claude Code 2.1.329 keeps a rule that spans
    // lines, and one longer than 1024 bytes, in force (measured), and writes
    // the first kind itself when a person chooses not to be asked again about
    // a heredoc command. The page lists them and cannot remove them: removing
    // is held to what adding accepts.
    #[tokio::test]
    async fn a_rule_the_file_holds_is_removed_whatever_it_is() {
        let root = tempfile::tempdir().unwrap();
        let workspace = AgentPath::new(root.path().to_string_lossy().into_owned()).unwrap();
        let heredoc = "Bash(git commit -m \"$(cat <<'EOF'\nfix\nEOF\n)\")";
        let long = format!("Bash(echo {})", "x".repeat(1100));
        fs::create_dir(root.path().join(".claude")).unwrap();
        fs::write(
            root.path().join(LOCAL),
            serde_json::to_string(&json!({"permissions": {"allow": [heredoc, long]}})).unwrap(),
        )
        .unwrap();
        for rule in [heredoc, long.as_str()] {
            let listed = super::read(AgentKind::Claude, &workspace).await.unwrap();
            assert!(listed.files[0].allow.contains(&rule.to_owned()));
            let rules = super::change(local_change(
                &workspace,
                PermissionBehavior::Allow,
                rule,
                true,
            ))
            .await
            .unwrap_or_else(|reason| panic!("not removed: {reason}"));
            assert!(!rules.files[0].allow.contains(&rule.to_owned()));
        }
    }

    // A settings file that begins with a byte-order
    // mark, as Windows PowerShell 5 writes one: Claude Code 2.1.329 reads it,
    // and its deny rule refused the command (measured, `claude_rules.py
    // bom`). Here it is "not valid JSON" and none of its rules is shown.
    #[test]
    fn a_settings_file_with_a_byte_order_mark_is_read_as_claude_code_reads_it() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(
            &path,
            b"\xef\xbb\xbf{\"permissions\": {\"deny\": [\"Bash(rm:*)\"]}}\n",
        )
        .unwrap();
        let file = read_file(PermissionRuleScope::Project, &path);
        assert_eq!(file.unreadable, None);
        assert_eq!(file.deny, ["Bash(rm:*)"]);
    }

    // A workspace that is a folder inside its
    // repository: the line added to `info/exclude` is anchored at the
    // repository's root and does not match the file just created there.
    #[tokio::test]
    async fn local_settings_created_in_a_folder_of_the_repository_are_kept_out_of_it() {
        let root = tempfile::tempdir().unwrap();
        let initialized = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(root.path())
            .status();
        if !initialized.is_ok_and(|status| status.success()) {
            return; // No Git here: nothing to keep it out of.
        }
        let empty = root.path().join(".git/no-excludes");
        fs::write(&empty, "").unwrap();
        std::process::Command::new("git")
            .args(["config", "core.excludesFile"])
            .arg(&empty)
            .current_dir(root.path())
            .status()
            .unwrap();
        let folder = root.path().join("packages/app");
        fs::create_dir_all(&folder).unwrap();
        let workspace = AgentPath::new(folder.to_string_lossy().into_owned()).unwrap();
        assert_eq!(ignored_by_git(&folder).await, Some(false));
        let rules = super::change(local_change(
            &workspace,
            PermissionBehavior::Allow,
            "Bash(cargo test:*)",
            false,
        ))
        .await
        .unwrap();
        assert_eq!(rules.files[0].ignored_by_git, Some(true));
    }

    // Claude Code 2.1.329 started in a folder of a Git
    // repository merges the repository root's `.claude/settings.local.json`
    // into its local settings (measured, `claude_rules.py subfolder:root` and
    // `subfolder:both`; in a linked worktree, the main checkout's). The page
    // lists only the folder's own file, so a rule in force is not shown.
    #[tokio::test]
    async fn the_repository_roots_local_settings_are_listed_in_a_folder_of_it() {
        let root = tempfile::tempdir().unwrap();
        let initialized = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(root.path())
            .status();
        if !initialized.is_ok_and(|status| status.success()) {
            return; // No Git here: Claude Code reads the folder's own file alone.
        }
        fs::create_dir(root.path().join(".claude")).unwrap();
        fs::write(
            root.path().join(LOCAL),
            "{\"permissions\": {\"allow\": [\"Bash(rm:*)\"]}}\n",
        )
        .unwrap();
        let folder = root.path().join("packages/app");
        fs::create_dir_all(&folder).unwrap();
        let workspace = AgentPath::new(folder.to_string_lossy().into_owned()).unwrap();
        let rules = super::read(AgentKind::Claude, &workspace).await.unwrap();
        assert!(
            rules
                .files
                .iter()
                .any(|file| file.allow.contains(&"Bash(rm:*)".to_owned())),
            "the repository root's local rule is in force and not listed"
        );
        // And it can be taken out of that file from here.
        let removed = super::change(ChangePermissionRuleParams {
            agent: AgentKind::Claude,
            workspace_path: workspace.clone(),
            scope: PermissionRuleScope::RepositoryLocal,
            behavior: PermissionBehavior::Allow,
            rule: "Bash(rm:*)".to_owned(),
            remove: true,
            codex: None,
            structured_rule: None,
        })
        .await
        .unwrap();
        assert!(
            !removed
                .files
                .iter()
                .any(|file| file.allow.contains(&"Bash(rm:*)".to_owned()))
        );
        assert!(
            !fs::read_to_string(root.path().join(LOCAL))
                .unwrap()
                .contains("Bash(rm:*)")
        );
    }
}
