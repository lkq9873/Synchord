//! Antigravity's fine-grained permission rules (`allow` / `ask` / `deny`) for
//! `agent.permissions.read` and `agent.permissions.change`.
//!
//! Measured on `language_server` 2.34.0 and `agy` CLI 1.5.12:
//! - **User / Global layer** (`~/.gemini/config/config.json` ->
//!   `userSettings.globalPermissionGrants`): read by
//!   `JetskiHubSettingsStore.GetGlobalPermissionGrants` and enforced on every
//!   conversation (including Synchord's private-project conversations; verified
//!   live on 2.34.0 where `deny: ["command(echo RULE_PROBE_DENY)"]` blocked the
//!   command even under `AGENT_PERMISSION_PRESET_TURBO`). Written via
//!   `JetboxWriteState` and verified via `JetboxSubscribeToState` read-back.
//! - **Project (`Local`) layer**: unavailable without breaking Synchord's
//!   per-conversation private-project isolation (`policy.rs`), and in 2.34.0
//!   `JetskiHubSettingsStore.projectSettingsFor` returns `nil` for all
//!   non-sidecar projects anyway. Reported as read-only and refused on write.
//! - **Shared-in-repository (`Project`) layer**: neither `language_server`
//!   2.34.0 nor `agy` 1.5.12 reads a repository-checked-in permission rules
//!   file, and `agy`'s `~/.gemini/antigravity-cli/settings.json` is CLI-only
//!   and never read by `language_server`. Reported as read-only and refused on
//!   write.

use std::{path::Path, time::Duration};

use serde_json::{Value, json};
use synchord_protocol::{
    AgentKind, AgentPath, ChangePermissionRuleParams, PermissionBehavior, PermissionRuleFile,
    PermissionRuleScope, PermissionRules,
};

use super::{settings, shared};

const WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_RULE_LEN: usize = 1024;
const MAX_RULES_PER_LIST: usize = 512;

/// Native action names accepted by `language_server` 2.34.0's
/// `shared.ParseCLIGrantString` (`0x692bea0`).
const NATIVE_ACTIONS: &[&str] = &[
    "mcp",
    "custom",
    "command",
    "read_url",
    "read_file",
    "write_file",
    "execute_url",
    "unsandboxed",
    "download_url",
    "escalate_admin",
];

const LOCAL_UNAVAILABLE: &str = "Unavailable for Antigravity in Synchord: each conversation runs in its own isolated private project, and Antigravity's language server ignores project-level permissionGrants for non-sidecar projects. Edit global rules under User settings instead.";
const PROJECT_UNAVAILABLE: &str = "Unavailable for Antigravity: the language server reads no repository-shared permission rules file, and agy's ~/.gemini/antigravity-cli/settings.json is CLI-only and never read by the language server. Edit global rules under User settings instead.";
const DIRECTORY_UNAVAILABLE: &str = "Antigravity does not store persistent additional directories in its permission rules. Use /add-dir (session.directories.change) to add folders to a conversation.";
const INVALID_RULE: &str = "Write an Antigravity permission rule as action(target) using one of: command, unsandboxed, read_file, write_file, read_url, execute_url, download_url, mcp, escalate_admin, or custom (for example: command(git diff), read_file(/path/to/dir), mcp(github)).";

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct GrantLists {
    allow: Vec<String>,
    ask: Vec<String>,
    deny: Vec<String>,
}

impl GrantLists {
    fn from_user_settings(user_settings: &Value) -> Self {
        let grants = user_settings.get("globalPermissionGrants");
        let list = |key: &str| -> Vec<String> {
            grants
                .and_then(|g| g.get(key))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        };
        Self {
            allow: list("allow"),
            ask: list("ask"),
            deny: list("deny"),
        }
    }

    fn to_wire_json(&self) -> Value {
        json!({
            "allow": self.allow,
            "ask": self.ask,
            "deny": self.deny,
        })
    }

    fn list_mut(&mut self, behavior: PermissionBehavior) -> &mut Vec<String> {
        match behavior {
            PermissionBehavior::Allow => &mut self.allow,
            PermissionBehavior::Ask => &mut self.ask,
            PermissionBehavior::Deny => &mut self.deny,
        }
    }
}

/// Validates a rule against `language_server` 2.34.0's `shared.ParseGrantString`
/// (`ParseCLIGrantString` + `parseCustomGrant`).
pub(crate) fn valid_rule(rule: &str) -> bool {
    if rule.is_empty() || rule.len() > MAX_RULE_LEN || rule.chars().any(char::is_control) {
        return false;
    }
    if let Some(rest) = rule.strip_prefix("custom({") {
        return valid_custom_grant(rest);
    }
    let Some(open) = rule.find('(') else {
        return false;
    };
    if !rule.ends_with(')') {
        return false;
    }
    let action = &rule[..open];
    let target = &rule[open + 1..rule.len() - 1];
    NATIVE_ACTIONS.contains(&action) && !target.trim().is_empty()
}

/// Validates `custom({"pluginID":"..."})(<grant>)` accepted by
/// `shared.parseCustomGrant`.
fn valid_custom_grant(after_custom_brace: &str) -> bool {
    let Some((meta_inner, rest)) = after_custom_brace.split_once("})(") else {
        return false;
    };
    let Some(grant) = rest.strip_suffix(')') else {
        return false;
    };
    if grant.trim().is_empty() {
        return false;
    }
    let meta_json = format!("{{{meta_inner}}}");
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&meta_json) else {
        return false;
    };
    obj.get("pluginID")
        .and_then(Value::as_str)
        .is_some_and(|id| !id.trim().is_empty())
}

fn apply_rule(
    grants: &mut GrantLists,
    behavior: PermissionBehavior,
    rule: &str,
    remove: bool,
) -> Result<bool, String> {
    let mut changed = false;
    if remove {
        let list = grants.list_mut(behavior);
        let before = list.len();
        list.retain(|item| item != rule);
        return Ok(list.len() != before);
    }
    // Moving or adding a rule removes it from the other two lists so it cannot
    // simultaneously belong to conflicting behaviors.
    for other in [
        PermissionBehavior::Allow,
        PermissionBehavior::Ask,
        PermissionBehavior::Deny,
    ] {
        if other == behavior {
            continue;
        }
        let list = grants.list_mut(other);
        let before = list.len();
        list.retain(|item| item != rule);
        changed |= list.len() != before;
    }
    let list = grants.list_mut(behavior);
    if !list.iter().any(|item| item == rule) {
        if list.len() >= MAX_RULES_PER_LIST {
            return Err(format!(
                "Antigravity permission rule list cannot exceed {MAX_RULES_PER_LIST} entries."
            ));
        }
        list.push(rule.to_owned());
        changed = true;
    }
    Ok(changed)
}

fn agent_path(path: &Path) -> AgentPath {
    AgentPath::new(path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| AgentPath::new("/".to_owned()).expect("root is a path"))
}

fn build_rules(workspace: &AgentPath, config_folder: &Path, grants: GrantLists) -> PermissionRules {
    let root = Path::new(workspace.as_str());
    let config_file = config_folder.join("config.json");
    let user_exists = config_file.is_file()
        || !grants.allow.is_empty()
        || !grants.ask.is_empty()
        || !grants.deny.is_empty();

    PermissionRules {
        agent: AgentKind::Antigravity,
        workspace_path: workspace.clone(),
        files: vec![
            PermissionRuleFile {
                scope: PermissionRuleScope::Local,
                path: agent_path(&root.join(".agents")),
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
            },
            PermissionRuleFile {
                scope: PermissionRuleScope::Project,
                path: agent_path(&root.join(".agents/settings.json")),
                exists: false,
                allow: Vec::new(),
                ask: Vec::new(),
                deny: Vec::new(),
                dropped_rules: Vec::new(),
                rules: None,
                additional_directories: Vec::new(),
                applied: Some(false),
                unreadable: Some(PROJECT_UNAVAILABLE.into()),
                ignored_by_git: None,
                codex: None,
            },
            PermissionRuleFile {
                scope: PermissionRuleScope::User,
                path: agent_path(&config_file),
                exists: user_exists,
                allow: grants.allow,
                ask: grants.ask,
                deny: grants.deny,
                dropped_rules: Vec::new(),
                rules: None,
                additional_directories: Vec::new(),
                applied: Some(true),
                unreadable: None,
                ignored_by_git: None,
                codex: None,
            },
        ],
        note: None,
    }
}

/// `agent.permissions.read` for Antigravity.
pub(crate) async fn read(workspace: &AgentPath) -> Result<PermissionRules, String> {
    let client = shared().client().await?;
    let user_settings = settings::read_server_user_settings(&client).await?;
    let grants = GrantLists::from_user_settings(&user_settings);
    Ok(build_rules(workspace, &shared().config_folder(), grants))
}

/// `agent.permissions.change` for Antigravity: edits only the global (`User`)
/// `globalPermissionGrants` layer via `JetboxWriteState` with read-back
/// verification, and explicitly refuses unsupported `Local` / `Project` layers.
pub(crate) async fn change(params: ChangePermissionRuleParams) -> Result<PermissionRules, String> {
    match params.scope {
        PermissionRuleScope::Local | PermissionRuleScope::RepositoryLocal => {
            return Err(LOCAL_UNAVAILABLE.into());
        }
        PermissionRuleScope::Project => return Err(PROJECT_UNAVAILABLE.into()),
        PermissionRuleScope::User => {}
    }
    if params.structured_rule.is_some() {
        return Err(INVALID_RULE.into());
    }
    let rule = params.rule.trim();
    if rule.is_empty() || rule.len() > MAX_RULE_LEN || rule.chars().any(char::is_control) {
        return Err(INVALID_RULE.into());
    }
    if !params.remove && !valid_rule(rule) {
        return Err(INVALID_RULE.into());
    }

    let client = shared().client().await?;
    let config_folder = shared().config_folder();
    let before_settings = settings::read_server_user_settings(&client).await?;
    let mut grants = GrantLists::from_user_settings(&before_settings);
    let changed = apply_rule(&mut grants, params.behavior, rule, params.remove)?;
    if !changed {
        return Ok(build_rules(&params.workspace_path, &config_folder, grants));
    }

    client
        .call_with_timeout(
            "JetboxWriteState",
            &json!({
                "userConfig": {
                    "userSettings": {
                        "globalPermissionGrants": grants.to_wire_json()
                    }
                }
            }),
            WRITE_TIMEOUT,
        )
        .await?;

    let after_settings = settings::read_server_user_settings(&client).await?;
    let verified = GrantLists::from_user_settings(&after_settings);
    if verified != grants {
        return Err(
            "Antigravity accepted the permission rule update, but reading state back did not match the requested rules."
                .into(),
        );
    }
    Ok(build_rules(
        &params.workspace_path,
        &config_folder,
        verified,
    ))
}

/// `agent.permissions.directory` for Antigravity.
pub(crate) fn change_directory() -> Result<PermissionRules, String> {
    Err(DIRECTORY_UNAVAILABLE.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_native_antigravity_rule_syntax() {
        for rule in [
            "command(git diff)",
            "command(no_sandbox cargo test)",
            "unsandboxed(git push)",
            "read_file(/home/me/docs)",
            "write_file(/tmp/out)",
            "read_url(docs.rs)",
            "execute_url(example.com)",
            "download_url(example.com)",
            "mcp(github)",
            "escalate_admin(*)",
            "custom(my-grant)",
            r#"custom({"pluginID":"demo"})(read)"#,
        ] {
            assert!(valid_rule(rule), "should accept {rule}");
        }
        for bad in [
            "",
            "command",
            "command()",
            "command(   )",
            "Bash(git diff)",
            "unknown_action(foo)",
            "command(git diff",
            "command(git\ndiff)",
            r#"custom({"pluginID":""})(read)"#,
            r#"custom({"other":"x"})(read)"#,
            r#"custom({"pluginID":"demo"})()"#,
        ] {
            assert!(!valid_rule(bad), "should reject {bad:?}");
        }
    }

    #[test]
    fn applies_add_move_and_remove_across_behaviors() {
        let mut grants = GrantLists {
            allow: vec!["command(git status)".into()],
            ask: vec!["command(git push)".into()],
            deny: vec!["command(rm -rf)".into()],
        };
        // Adding an existing rule to another behavior moves it cleanly.
        assert!(
            apply_rule(
                &mut grants,
                PermissionBehavior::Deny,
                "command(git push)",
                false
            )
            .unwrap()
        );
        assert!(grants.ask.is_empty());
        assert_eq!(grants.deny, ["command(rm -rf)", "command(git push)"]);

        // Re-adding to the same behavior is a no-op.
        assert!(
            !apply_rule(
                &mut grants,
                PermissionBehavior::Deny,
                "command(git push)",
                false
            )
            .unwrap()
        );

        // Removing takes it out of only the target behavior.
        assert!(
            apply_rule(
                &mut grants,
                PermissionBehavior::Deny,
                "command(git push)",
                true
            )
            .unwrap()
        );
        assert_eq!(grants.deny, ["command(rm -rf)"]);
        assert!(
            !apply_rule(
                &mut grants,
                PermissionBehavior::Allow,
                "command(rm -rf)",
                true
            )
            .unwrap()
        );
        assert_eq!(grants.deny, ["command(rm -rf)"]);
    }
}
