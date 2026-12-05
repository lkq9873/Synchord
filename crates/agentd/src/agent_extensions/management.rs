//! Native operations selected from a fresh inventory, never arbitrary CLI arguments.
use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use synchord_protocol::{
    AddMcpServerParams, AgentExtensions, AgentKind, AgentPath, ApplyExtensionActionParams,
    ApplyExtensionActionResponse, ExtensionAction as Action, ExtensionActionStatus,
    ExtensionChangeEffect as Effect, ExtensionKind as Kind, ExtensionManagement,
    ExtensionReadStatus, ExtensionScope, ExtensionSection, ExtensionSignInNotification,
    McpAddSupport, McpNamedValue, McpServerSpec, ReadAgentExtensionsParams, RpcClient, SessionId,
};

use super::probe;
use crate::{
    agent_registry::{launch_for, resolve_executable},
    session::SessionHandle,
};

#[derive(Clone, Debug, Deserialize, Serialize)]
enum Target {
    CodexSkill {
        path: String,
    },
    CodexPlugin {
        id: String,
    },
    CodexMcp {
        name: String,
    },
    /// An app (connector) by its id, switched in config.toml's `apps`.
    CodexApp {
        id: String,
    },
    ClaudePlugin {
        id: String,
        scope: String,
        path: Option<String>,
    },
    ClaudeMcp {
        name: String,
        /// Its configuration scope, when one the CLI can remove it from.
        #[serde(default)]
        scope: Option<String>,
    },
    GrokPlugin {
        name: String,
        repo: String,
        path: String,
    },
    GrokMcp {
        name: String,
    },
    /// A server kept in the project's `.grok/config.toml`: Grok Build's
    /// `mcp enable`/`disable` change user settings, so it is only removed.
    GrokProjectMcp {
        name: String,
    },
    MuseSkill {
        selector: String,
        scope: String,
        path: String,
    },
    AntigravityPlugin {
        name: String,
        source: Option<String>,
        /// Native marketplace catalog ID (`<marketplace>/plugin/<name>`),
        /// present when the plugin was installed from Antigravity's
        /// marketplace (`installedFrom.id`), enabling `Update`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        catalog_id: Option<String>,
    },
    AntigravityMcp {
        name: String,
    },
    /// A server in Muse Code's user settings (`muse_mcp`).
    MuseMcp {
        name: String,
    },
    /// A Codex hook by its key, at the hash it was listed with: trusting
    /// trusts exactly what the page showed.
    CodexHook {
        key: String,
        hash: String,
    },
    /// An installed Muse Code plugin, by its id (`muse_plugins`).
    MusePlugin {
        id: String,
    },
    /// A Muse Code plugin's hook by its stable id, at the definition it was
    /// listed with: approving approves exactly what the page showed.
    MuseHook {
        stable_id: String,
        hash: String,
    },
}

fn required(row: &Value, key: &str) -> Option<String> {
    let value = row.get(key)?.as_str()?;
    (!value.is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control))
        .then(|| value.to_owned())
}

fn identifier(row: &Value, key: &str) -> Option<String> {
    let value = required(row, key)?;
    (value.len() <= 256 && !value.starts_with('-')).then_some(value)
}

impl Target {
    fn dispatch_key(&self) -> String {
        // Two paths with the same native name cannot be distinguished by a CLI
        // that only accepts names. Neither row gets management actions.
        match self {
            Self::GrokPlugin { name, .. } => format!("grok-plugin:{name}"),
            Self::MuseSkill {
                selector, scope, ..
            } => format!("muse-skill:{scope}:{selector}"),
            Self::ClaudePlugin { id, scope, .. } => format!("claude-plugin:{scope}:{id}"),
            Self::AntigravityPlugin { name, .. } => format!("antigravity-plugin:{name}"),
            _ => serde_json::to_string(self).expect("serializable extension target"),
        }
    }
}

pub(super) fn from_row(
    agent: AgentKind,
    kind: Kind,
    row: &Value,
    status: Option<&str>,
) -> Option<ExtensionManagement> {
    if (agent, kind) == (AgentKind::Codex, Kind::Hooks) {
        return codex_hook(row, status);
    }
    if (agent, kind) == (AgentKind::Muse, Kind::Hooks) {
        return muse_hook(row, status);
    }
    let (target, scope, effect) = match (agent, kind) {
        (AgentKind::Codex, Kind::Skills) if row.get("enabled").is_some_and(Value::is_boolean) => {
            let path = required(row, "path")?;
            if !Path::new(&path).is_absolute() {
                return None;
            }
            (
                Target::CodexSkill { path },
                "user".into(),
                Effect::Configuration,
            )
        }
        (AgentKind::Codex, Kind::Plugins)
            if row["installed"] == true
                && row["enabled"].is_boolean()
                && row.get("disabledReason").is_none_or(Value::is_null)
                && row["installPolicy"] != "NOT_AVAILABLE" =>
        {
            (
                Target::CodexPlugin {
                    id: identifier(row, "pluginId")?,
                },
                "user".into(),
                Effect::Configuration,
            )
        }
        (AgentKind::Codex, Kind::McpServers)
            if row["enabled"].is_boolean()
                && row.get("disabled_reason").is_none_or(Value::is_null) =>
        {
            (
                Target::CodexMcp {
                    name: identifier(row, "name")?,
                },
                "user".into(),
                Effect::Configuration,
            )
        }
        (AgentKind::Codex, Kind::Apps) if row["enabled"].is_boolean() => (
            Target::CodexApp {
                id: identifier(row, "id")?,
            },
            "user".into(),
            Effect::Configuration,
        ),
        (AgentKind::Claude, Kind::Plugins) => {
            let scope = required(row, "scope")?;
            if !matches!(scope.as_str(), "user" | "project" | "local") {
                return None;
            }
            (
                Target::ClaudePlugin {
                    id: identifier(row, "id")?,
                    scope: scope.clone(),
                    path: required(row, "installPath"),
                },
                scope,
                Effect::Configuration,
            )
        }
        (AgentKind::Claude, Kind::McpServers) if row["scope"] != "managed" => {
            let name = identifier(row, "name")?;
            if crate::desktop_tools::DesktopTool::of_call(&name).is_some() {
                return None;
            }
            let scope = required(row, "scope")
                .filter(|scope| matches!(scope.as_str(), "user" | "project" | "local"));
            (
                Target::ClaudeMcp { name, scope },
                "conversation".into(),
                Effect::Conversation,
            )
        }
        (AgentKind::Grok, Kind::Plugins) => (
            Target::GrokPlugin {
                name: identifier(row, "name")?,
                repo: identifier(row, "repo_key")?,
                path: required(row, "path")?,
            },
            "user".into(),
            Effect::Configuration,
        ),
        (AgentKind::Grok, Kind::McpServers)
            if row["scope"] == "user" && row["enabled"].is_boolean() =>
        {
            (
                Target::GrokMcp {
                    name: identifier(row, "name")?,
                },
                "user".into(),
                Effect::Configuration,
            )
        }
        (AgentKind::Grok, Kind::McpServers) if row["scope"] == "project" => (
            Target::GrokProjectMcp {
                name: identifier(row, "name")?,
            },
            "project".into(),
            Effect::Configuration,
        ),
        (AgentKind::Muse, Kind::Skills) => {
            let native_scope = required(row, "scope")?;
            let scope = match native_scope.as_str() {
                "bundled" => "built-in",
                "user" | "project" | "plugin" => &native_scope,
                _ => return None,
            };
            (
                Target::MuseSkill {
                    selector: identifier(row, "id")?,
                    scope: scope.into(),
                    path: required(row, "path")?,
                },
                // Kept in the person's own settings whatever the skill's
                // scope: a workspace's skill is switched under
                // `skills.activation.projects` there, not in the workspace
                // (1.4.2 answers `settings_path: $CONFIG_DIR/settings.json`).
                "user".into(),
                Effect::Configuration,
            )
        }
        (AgentKind::Antigravity, Kind::Plugins) => (
            Target::AntigravityPlugin {
                name: identifier(row, "name")?,
                source: required(row, "source").filter(|source| {
                    matches!(
                        source.as_str(),
                        "antigravity" | "claude-code" | "gemini" | "gemini-cli"
                    )
                }),
                catalog_id: required(row, "catalogId")
                    .filter(|id| crate::antigravity_server::marketplace::valid_catalog_id(id)),
            },
            "user".into(),
            Effect::Configuration,
        ),
        (AgentKind::Antigravity, Kind::McpServers) => (
            Target::AntigravityMcp {
                name: identifier(row, "name")?,
            },
            "user".into(),
            Effect::Configuration,
        ),
        (AgentKind::Muse, Kind::McpServers) => (
            Target::MuseMcp {
                name: identifier(row, "name")?,
            },
            "user".into(),
            Effect::Configuration,
        ),
        (AgentKind::Muse, Kind::Plugins) => (
            Target::MusePlugin {
                id: identifier(row, "id")?,
            },
            "user".into(),
            Effect::Configuration,
        ),
        _ => return None,
    };
    let mut actions = match status {
        _ if matches!(target, Target::GrokProjectMcp { .. }) => Vec::new(),
        // One Muse Code cannot load is only brought up to date or removed.
        Some("failed") if matches!(target, Target::MusePlugin { .. }) => Vec::new(),
        Some("enabled" | "connected" | "needs-auth") => vec![Action::Disable],
        Some("disabled") => vec![Action::Enable],
        _ => vec![Action::Enable, Action::Disable],
    };
    // A Muse skill also reaches its middle state from anywhere but
    // there; from the middle state on and off stay the way out.
    if matches!(target, Target::MuseSkill { .. }) && status != Some("user_only") {
        actions.push(Action::UserInvocableOnly);
    }
    // A server waiting for its user's sign-in offers it first; reconnecting
    // would only ask again.
    if status == Some("needs-auth")
        && matches!(target, Target::CodexMcp { .. } | Target::ClaudeMcp { .. })
    {
        actions.insert(0, Action::SignIn);
    }
    if matches!(target, Target::ClaudeMcp { .. })
        && !matches!(status, Some("disabled" | "needs-auth"))
    {
        actions.push(Action::Reconnect);
    }
    // Claude Code does not say which servers hold a sign-in: a connected
    // server it reaches over the network may, and `mcp_clear_auth` clears it
    // (measured on 2.1.283: the server then needs a sign-in again).
    if matches!(target, Target::ClaudeMcp { .. })
        && status == Some("connected")
        && matches!(
            row.pointer("/config/type").and_then(Value::as_str),
            Some("http" | "sse")
        )
    {
        actions.push(Action::SignOut);
    }
    // Codex says which servers it holds an OAuth sign-in for.
    if matches!(target, Target::CodexMcp { .. }) && row["auth_status"] == "o_auth" {
        actions.push(Action::SignOut);
    }
    // Muse Code does not say whether it holds one, so both are offered
    // wherever its CLI would sign in.
    if matches!(target, Target::MuseMcp { .. })
        && row["signIn"] == true
        && status == Some("enabled")
    {
        actions.extend([Action::SignIn, Action::SignOut]);
    }
    // Grok Build's listing has no auth flag (1.0.89: name, url, enabled,
    // scope). An http(s) server can be signed in to. The address is shown
    // on the conversation's elicitation card, not opened from here.
    if matches!(
        target,
        Target::GrokMcp { .. } | Target::GrokProjectMcp { .. }
    ) && grok_http(row)
    {
        actions.insert(0, Action::SignIn);
    }
    // What comes with Claude Code is only switched on and off: it neither
    // updates nor uninstalls one (`plugins::claude_builtin`).
    let claude_own =
        matches!(&target, Target::ClaudePlugin { id, .. } if super::plugins::claude_builtin(id));
    // Plugins their marketplace can bring up to date.
    if !claude_own
        && matches!(
            target,
            Target::ClaudePlugin { .. }
                | Target::GrokPlugin { .. }
                | Target::MusePlugin { .. }
                | Target::AntigravityPlugin {
                    catalog_id: Some(_),
                    ..
                }
        )
    {
        actions.push(Action::Update);
    }
    // Configured servers and installed plugins the Agent can take out again.
    if !claude_own
        && (matches!(
            target,
            Target::ClaudeMcp { scope: Some(_), .. }
                | Target::CodexMcp { .. }
                | Target::GrokMcp { .. }
                | Target::GrokProjectMcp { .. }
                | Target::AntigravityMcp { .. }
                | Target::MuseMcp { .. }
                | Target::ClaudePlugin { .. }
                | Target::CodexPlugin { .. }
                | Target::GrokPlugin { .. }
                | Target::AntigravityPlugin { .. }
                | Target::MusePlugin { .. }
        ) || matches!(&target, Target::MuseSkill { scope, .. } if scope == "user"))
    {
        actions.push(Action::Remove);
    }
    let removes_from = match &target {
        Target::ClaudeMcp { scope, .. } => scope.clone(),
        _ => None,
    };
    Some(ExtensionManagement {
        reference: serde_json::to_string(&target).ok()?,
        actions,
        scope,
        effect,
        removes_from,
    })
}

/// A Codex hook's management: trust for one Codex would not run, and its
/// switch. A hook an administrator manages has none.
fn codex_hook(row: &Value, status: Option<&str>) -> Option<ExtensionManagement> {
    if row["isManaged"] == true || row["trustStatus"] == "managed" {
        return None;
    }
    let target = Target::CodexHook {
        key: required(row, "key")?,
        hash: required(row, "currentHash")?,
    };
    let untrusted = matches!(row["trustStatus"].as_str(), Some("untrusted" | "modified"));
    let actions = match status {
        Some("disabled") if untrusted => vec![Action::Enable, Action::Trust],
        Some("disabled") => vec![Action::Enable],
        _ if untrusted => vec![Action::Trust, Action::Disable],
        _ => vec![Action::Disable],
    };
    Some(ExtensionManagement {
        reference: serde_json::to_string(&target).ok()?,
        actions,
        scope: "user".into(),
        effect: Effect::Configuration,
        removes_from: None,
    })
}

/// A Muse Code plugin hook's management: the review Muse Code would not run
/// it without, and its switch after. A plugin that is off has none.
fn muse_hook(row: &Value, status: Option<&str>) -> Option<ExtensionManagement> {
    let target = Target::MuseHook {
        stable_id: identifier(row, "stableId")?,
        hash: required(row, "definitionHash")?,
    };
    let actions = match status? {
        "untrusted" => vec![Action::Trust],
        "enabled" => vec![Action::Disable],
        "disabled" => vec![Action::Enable],
        _ => return None,
    };
    Some(ExtensionManagement {
        reference: serde_json::to_string(&target).ok()?,
        actions,
        scope: "user".into(),
        effect: Effect::Configuration,
        removes_from: None,
    })
}

pub(super) fn remove_ambiguous_names(
    agent: AgentKind,
    kind: Kind,
    value: Option<&Value>,
    section: &mut ExtensionSection,
) {
    let key = |row: &Value| match (agent, kind) {
        (AgentKind::Grok | AgentKind::Antigravity, Kind::Plugins) => identifier(row, "name"),
        (AgentKind::Claude, Kind::Plugins) | (AgentKind::Muse, Kind::Skills) => {
            Some(json!([identifier(row, "id")?, required(row, "scope")?]).to_string())
        }
        _ => None,
    };
    let rows = value
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut counts = HashMap::new();
    for key in rows.iter().filter_map(key) {
        *counts.entry(key).or_insert(0usize) += 1;
    }
    for (entry, row) in section.entries.iter_mut().zip(rows) {
        if key(row).is_some_and(|key| counts.get(&key) != Some(&1)) {
            entry.management = None;
        }
    }
}

pub(super) fn remove_ambiguous(section: &mut ExtensionSection) {
    let mut counts = HashMap::new();
    for entry in &section.entries {
        if let Some(target) = entry
            .management
            .as_ref()
            .and_then(|m| serde_json::from_str::<Target>(&m.reference).ok())
        {
            *counts.entry(target.dispatch_key()).or_insert(0usize) += 1;
        }
    }
    for entry in &mut section.entries {
        if entry.management.as_ref().is_some_and(|m| {
            serde_json::from_str::<Target>(&m.reference)
                .ok()
                .is_none_or(|t| counts.get(&t.dispatch_key()) != Some(&1))
        }) || section.truncated
        {
            entry.management = None;
        }
    }
}

type Reference = (AgentKind, AgentPath, Option<SessionId>, Kind, Target);

pub(super) fn bind_context(params: &ReadAgentExtensionsParams, inventory: &mut AgentExtensions) {
    for section in &mut inventory.sections {
        for entry in &mut section.entries {
            let Some(management) = &mut entry.management else {
                continue;
            };
            let target: Target =
                serde_json::from_str(&management.reference).expect("internal extension identity");
            if management.effect == Effect::Conversation && params.session_id.is_none() {
                // A live control needs its conversation; taking a configured
                // server out does not.
                let Target::ClaudeMcp {
                    scope: Some(scope), ..
                } = &target
                else {
                    entry.management = None;
                    continue;
                };
                // A sign-in or sign-out starts a Claude Code process of its own.
                management.actions.retain(|action| {
                    matches!(action, Action::Remove | Action::SignIn | Action::SignOut)
                });
                management.scope = scope.clone();
                management.effect = Effect::Configuration;
                management.removes_from = None;
            }
            management.reference = serde_json::to_string(&(
                params.agent,
                &params.workspace_path,
                &params.session_id,
                section.kind,
                target,
            ))
            .expect("serializable extension reference");
        }
    }
}

async fn codex_request(
    path: &Path,
    workspace: &AgentPath,
    live: Option<&SessionHandle>,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    codex_request_within(path, workspace, live, method, params, probe::TIMEOUT).await
}

/// A request to Codex's app-server: the live conversation's, or one started
/// for it.
pub(super) async fn codex_request_within(
    path: &Path,
    workspace: &AgentPath,
    live: Option<&SessionHandle>,
    method: &str,
    params: Value,
    limit: std::time::Duration,
) -> Result<Value, String> {
    if let Some(SessionHandle::Codex(session)) = live {
        session.extension_request(method, params, limit).await
    } else {
        let reader = probe::CodexProbe::start(path, workspace).await?;
        probe::rpc_call_within(&reader.rpc, method, params, limit).await
    }
}

/// The scope `skill/setActivation` takes for a switchable skill, if the
/// skill flips that way at all: built-in, user and project skills do
/// (1.4.4); a plugin skill is refused under every scope and
/// keeps its shell.
fn msp_skill_scope(scope: &str) -> Option<&'static str> {
    match scope {
        "built-in" => Some("bundled"),
        "user" => Some("user"),
        "project" => Some("project"),
        _ => None,
    }
}

/// The activation a skill switch asks `skill/setActivation` for, or
/// `None` when the action is not a skill switch.
fn msp_skill_activation(action: Action) -> Option<crate::muse_msp_session::SkillActivation> {
    use crate::muse_msp_session::SkillActivation;
    match action {
        Action::Enable => Some(SkillActivation::On),
        Action::UserInvocableOnly => Some(SkillActivation::UserInvocableOnly),
        Action::Disable => Some(SkillActivation::Off),
        _ => None,
    }
}

/// The selector `skill/setActivation` takes: a built-in skill's CLI id
/// carries a `bundled:` prefix the call does not take.
fn msp_skill_selector<'a>(selector: &'a str, scope: &str) -> &'a str {
    if scope == "built-in" {
        selector.strip_prefix("bundled:").unwrap_or(selector)
    } else {
        selector
    }
}

async fn run(
    target: &Target,
    action: Action,
    path: &Path,
    workspace: &AgentPath,
    live: Option<&SessionHandle>,
) -> Result<(), String> {
    let enabled = action == Action::Enable;
    let verb = if enabled { "enable" } else { "disable" };
    // Antigravity's are changed through its desktop server (1.10.0; its CLI
    // did this until then, in the same files).
    if let Target::AntigravityMcp { name } | Target::AntigravityPlugin { name, .. } = target {
        use crate::antigravity_server::extensions as server;
        let plugin = matches!(target, Target::AntigravityPlugin { .. });
        return match (action, plugin) {
            (Action::Enable | Action::Disable, false) => server::switch_mcp(name, enabled).await,
            (Action::Enable | Action::Disable, true) => server::switch_plugin(name, enabled).await,
            (Action::Remove, false) => server::remove_mcp(name).await,
            (Action::Remove, true) => server::remove_plugin(name).await,
            _ => Err("This extension cannot be changed that way here.".into()),
        };
    }
    if let Target::MuseMcp { name } = target {
        return muse_server(name, action, path, workspace).await;
    }
    if let Target::MuseHook { stable_id, hash } = target {
        // Approved or rejected as Muse Code's own review decides it; its
        // answer names the definition it decided on.
        let approve = matches!(action, Action::Trust | Action::Enable);
        let decision = if approve { "approve" } else { "reject" };
        let (_, output) = probe::run_within(
            path,
            &["plugins", decision, stable_id, "--json"],
            workspace,
            super::plugins::CHANGE_TIMEOUT,
        )
        .await?;
        let answer =
            super::muse_plugins::answer(&output).map_err(|_| "The Agent refused the operation.")?;
        let decided = answer["runtime_capabilities"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|decided| {
                decided["stable_id"] == json!(stable_id)
                    && decided["enabled"] == json!(approve)
                    && decided["trusted_definition_hash"] == json!(hash)
            });
        return if decided {
            Ok(())
        } else {
            Err("The Agent did not confirm the hook's review.".into())
        };
    }
    if let (Action::SignOut, Target::ClaudeMcp { name, .. }) = (action, target) {
        let request = json!({"subtype": "mcp_clear_auth", "serverName": name});
        return match live {
            Some(SessionHandle::Claude(session)) => {
                session.extension_control(request).await.map(|_| ())
            }
            _ => super::sign_in::claude_control(path, workspace, request).await,
        };
    }
    if let (Action::SignOut, Target::CodexMcp { name }) = (action, target) {
        // Measured on Codex 0.158.0: "Removed OAuth credentials for 'name'."
        probe::text_within(
            path,
            &["mcp", "logout", name],
            workspace,
            super::plugins::CHANGE_TIMEOUT,
        )
        .await?;
        return Ok(());
    }
    if let (Action::Remove, Target::CodexPlugin { id }) = (action, target) {
        codex_request_within(
            path,
            workspace,
            live,
            "plugin/uninstall",
            json!({"pluginId": id}),
            super::plugins::CHANGE_TIMEOUT,
        )
        .await?;
        return Ok(());
    }
    if matches!(action, Action::Remove | Action::Update) {
        let args = if action == Action::Remove {
            remove_args(target)
        } else {
            update_args(target)
        }
        .ok_or("This extension cannot be changed that way here.")?;
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        // Muse Code says why it refused in JSON, and exits failing.
        let output = if matches!(target, Target::MuseSkill { .. } | Target::MusePlugin { .. }) {
            probe::run_within(path, &args, workspace, super::plugins::CHANGE_TIMEOUT)
                .await?
                .1
        } else {
            probe::text_within(path, &args, workspace, super::plugins::CHANGE_TIMEOUT).await?
        };
        if matches!(target, Target::ClaudePlugin { .. }) {
            let answer: Value = serde_json::from_str(output.trim())
                .map_err(|_| "Missing operation acknowledgement.")?;
            if answer["outcome"] != "ok" {
                return Err("The Agent refused the operation.".into());
            }
        }
        if matches!(target, Target::MuseSkill { .. }) {
            let answer: Value = serde_json::from_str(output.trim())
                .map_err(|_| "Missing operation acknowledgement.")?;
            if answer.pointer("/error/code") == Some(&json!("provenance-missing")) {
                return Err(MUSE_NOT_INSTALLED.into());
            }
            if !answer["uninstalled"].is_object() {
                return Err("The Agent refused the operation.".into());
            }
        }
        if let Target::MusePlugin { id } = target {
            let answer = super::muse_plugins::answer(&output)
                .map_err(|_| "The Agent refused the operation.")?;
            let done = if action == Action::Remove {
                answer["removed"] == json!(id)
            } else {
                answer["plugin"].is_object()
            };
            if !done {
                return Err("Missing operation acknowledgement.".into());
            }
        }
        return Ok(());
    }
    // A skill Muse flips on a live conversation's host, without the
    // `muse skills enable/user-only/disable` shells. The call names no
    // workspace, but a live session here is already in this workspace
    // (`quiet_agent` refuses anything else), so only trust gates a
    // project skill: an untrusted host refuses it. Plugin skills and no
    // live session keep the shells below.
    if let Target::MuseSkill {
        selector, scope, ..
    } = target
        && let Some(activation) = msp_skill_activation(action)
        && let Some(msp_scope) = msp_skill_scope(scope)
        && let Some(SessionHandle::MuseMsp(session)) = live
        && (msp_scope != "project" || session.trusts_workspace())
    {
        return session
            .set_skill_activation(msp_skill_selector(selector, scope), msp_scope, activation)
            .await;
    }
    let args: Vec<String> = match target {
        Target::CodexSkill { path: skill } => {
            let result = codex_request(
                path,
                workspace,
                live,
                "skills/config/write",
                json!({"path":skill,"enabled":enabled}),
            )
            .await?;
            if !result["effectiveEnabled"].is_boolean() {
                return Err("The Agent did not confirm the configuration operation.".into());
            }
            return Ok(());
        }
        Target::CodexHook { key, hash } => {
            let key = serde_json::to_string(key).expect("quoted config key");
            let (field, value) = if action == Action::Trust {
                ("trusted_hash", json!(hash))
            } else {
                ("enabled", json!(enabled))
            };
            let result = codex_request(path, workspace, live, "config/value/write", json!({"keyPath":format!("hooks.state.{key}.{field}"),"value":value,"mergeStrategy":"replace"})).await?;
            if result["status"] != "ok" && result["status"] != "okOverridden" {
                return Err("The Agent did not confirm the configuration operation.".into());
            }
            return Ok(());
        }
        Target::CodexPlugin { id } | Target::CodexMcp { name: id } | Target::CodexApp { id } => {
            let key = serde_json::to_string(id).expect("quoted config key");
            let prefix = match target {
                Target::CodexPlugin { .. } => "plugins",
                Target::CodexApp { .. } => "apps",
                _ => "mcp_servers",
            };
            let result = codex_request(path, workspace, live, "config/value/write", json!({"keyPath":format!("{prefix}.{key}.enabled"),"value":enabled,"mergeStrategy":"replace"})).await?;
            if result["status"] != "ok" && result["status"] != "okOverridden" {
                return Err("The Agent did not confirm the configuration operation.".into());
            }
            return Ok(());
        }
        Target::ClaudeMcp { name, .. } => {
            let Some(SessionHandle::Claude(session)) = live else {
                return Err("Open the owning Claude Code conversation first.".into());
            };
            let request = if action == Action::Reconnect {
                json!({"subtype":"mcp_reconnect","serverName":name})
            } else {
                json!({"subtype":"mcp_toggle","serverName":name,"enabled":enabled})
            };
            session.extension_control(request).await?;
            return Ok(());
        }
        Target::ClaudePlugin { id, scope, .. } => vec![
            "plugin".into(),
            verb.into(),
            id.clone(),
            "--scope".into(),
            scope.clone(),
            "--json".into(),
        ],
        Target::GrokPlugin { name, .. } => {
            vec!["plugin".into(), verb.into(), name.clone()]
        }
        Target::GrokMcp { name } => {
            vec!["mcp".into(), verb.into(), name.clone()]
        }
        // Changed above, through the desktop server.
        Target::AntigravityPlugin { .. } | Target::AntigravityMcp { .. } => {
            return Err("This extension cannot be changed that way here.".into());
        }
        Target::GrokProjectMcp { .. } => {
            return Err("This server can only be removed here.".into());
        }
        // Changed above, in its settings, or decided by its review.
        Target::MuseMcp { .. } | Target::MuseHook { .. } => {
            return Err("This extension cannot be changed that way here.".into());
        }
        Target::MusePlugin { id } => {
            vec!["plugins".into(), verb.into(), id.clone(), "--json".into()]
        }
        Target::MuseSkill {
            selector, scope, ..
        } => {
            // The middle state has its own verb (1.4.4).
            let switch = if action == Action::UserInvocableOnly {
                "user-only"
            } else {
                verb
            };
            let mut args = vec![
                "skills".into(),
                switch.into(),
                selector.clone(),
                "--scope".into(),
                scope.clone(),
                "--workspace".into(),
                workspace.as_str().into(),
            ];
            // Switched as it was listed: the workspace's own, where trusted.
            if super::muse_trusts_workspace(live) {
                args.push(crate::muse_cli::TRUST_WORKSPACE.into());
            }
            args.push("--json".into());
            args
        }
    };
    let output = probe::text(
        path,
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
        workspace,
    )
    .await?;
    if matches!(target, Target::ClaudePlugin { .. }) {
        let result: Value =
            serde_json::from_str(&output).map_err(|_| "Missing operation acknowledgement.")?;
        if result["outcome"] != "ok" {
            return Err("The Agent refused the operation.".into());
        }
    }
    if matches!(target, Target::MuseSkill { .. }) {
        let result: Value =
            serde_json::from_str(&output).map_err(|_| "Missing operation acknowledgement.")?;
        // The shell answers the CLI's own spelling, `user-invocable-only`
        // for the middle state (1.4.4).
        let expected = match action {
            Action::Enable => "on",
            Action::UserInvocableOnly => "user-invocable-only",
            _ => "off",
        };
        if result["activation"] != expected {
            return Err("The Agent did not confirm the skill setting.".into());
        }
    }
    if matches!(target, Target::MusePlugin { .. }) {
        // Its record, under the name of what was done to it.
        let result =
            super::muse_plugins::answer(&output).map_err(|_| "The Agent refused the operation.")?;
        if result[verb]["enabled"] != json!(enabled) {
            return Err("The Agent did not confirm the plugin setting.".into());
        }
    }
    Ok(())
}

/// A Muse Code server: switched and removed in its settings, signed out with
/// its CLI.
async fn muse_server(
    name: &str,
    action: Action,
    path: &Path,
    workspace: &AgentPath,
) -> Result<(), String> {
    use super::muse_mcp::{Change, change};
    match action {
        Action::Enable | Action::Disable => {
            change(name, Change::Switch(action == Action::Enable)).await
        }
        Action::Remove => change(name, Change::Remove).await,
        Action::SignOut => {
            // Measured on 1.4.1: "Removed OAuth credentials for MCP server
            // `name`.", or "No OAuth credentials are stored for MCP server
            // `name`."; either way none are left.
            let (success, output) = probe::run_within(
                path,
                &["mcp", "logout", name],
                workspace,
                super::plugins::CHANGE_TIMEOUT,
            )
            .await?;
            if success
                && (output.contains("Removed OAuth credentials")
                    || output.contains("No OAuth credentials are stored"))
            {
                Ok(())
            } else {
                Err("The Agent refused the operation.".into())
            }
        }
        _ => Err("This extension cannot be changed that way here.".into()),
    }
}

/// An http(s) server, as `grok mcp list --json` names one (`url`). A command
/// server has no address. `file` and `javascript` are not sign-in pages.
fn grok_http(row: &Value) -> bool {
    super::web_address(&row["url"]).is_some()
}

/// The CLI's removal of a configured MCP server (measured offline on Claude
/// Code 2.1.283, Codex 0.157.1 and Grok Build 1.0.41).
fn remove_args(target: &Target) -> Option<Vec<String>> {
    Some(match target {
        Target::ClaudeMcp {
            name,
            scope: Some(scope),
        } => vec![
            "mcp".into(),
            "remove".into(),
            "-s".into(),
            scope.clone(),
            name.clone(),
        ],
        Target::CodexMcp { name } => {
            vec!["mcp".into(), "remove".into(), name.clone()]
        }
        Target::GrokMcp { name } => vec![
            "mcp".into(),
            "remove".into(),
            "-s".into(),
            "user".into(),
            name.clone(),
        ],
        Target::GrokProjectMcp { name } => vec![
            "mcp".into(),
            "remove".into(),
            "-s".into(),
            "project".into(),
            name.clone(),
        ],
        Target::ClaudePlugin { id, scope, .. } => vec![
            "plugin".into(),
            "uninstall".into(),
            id.clone(),
            "--scope".into(),
            scope.clone(),
            "--json".into(),
        ],
        Target::GrokPlugin { name, .. } => {
            vec!["plugin".into(), "uninstall".into(), name.clone()]
        }
        // Muse Code 1.4.0 uninstalls a user skill it installed itself.
        Target::MuseSkill { selector, .. } => vec![
            "skills".into(),
            "uninstall".into(),
            selector.clone(),
            "--json".into(),
        ],
        Target::MusePlugin { id } => vec![
            "plugins".into(),
            "remove".into(),
            id.clone(),
            "--json".into(),
        ],
        _ => return None,
    })
}

/// Muse Code keeps a record of the skills it installed and removes only
/// those: one placed by hand is refused (`provenance-missing`, measured on
/// 1.4.0), which the page says rather than a bare failure.
pub(super) const MUSE_NOT_INSTALLED: &str =
    "Muse Code removes only the skills it installed itself. Remove this one's folder yourself.";

/// The CLI's update of an installed plugin (measured offline on Claude Code
/// 2.1.283 and Grok Build 1.0.41).
fn update_args(target: &Target) -> Option<Vec<String>> {
    Some(match target {
        Target::ClaudePlugin { id, scope, .. } => vec![
            "plugin".into(),
            "update".into(),
            id.clone(),
            "--scope".into(),
            scope.clone(),
            "--json".into(),
        ],
        Target::GrokPlugin { name, .. } => vec!["plugin".into(), "update".into(), name.clone()],
        // Refreshed from where it was installed from (measured on 1.4.2).
        Target::MusePlugin { id } => vec![
            "plugins".into(),
            "update".into(),
            id.clone(),
            "--json".into(),
        ],
        _ => return None,
    })
}

/// What each Agent can be given: its CLI's `mcp add`, or Muse Code's
/// settings (`muse_mcp`), which keep a server for every project.
pub(crate) fn mcp_add_support(agent: AgentKind) -> Option<McpAddSupport> {
    use ExtensionScope::{Local, Project, User};
    let (scopes, headers) = match agent {
        AgentKind::Claude => (vec![Local, User, Project], true),
        // `--url` takes no headers, only a bearer token's variable name.
        AgentKind::Codex => (vec![User], false),
        AgentKind::Grok => (vec![User, Project], true),
        AgentKind::Antigravity | AgentKind::Muse => (vec![User], true),
    };
    Some(McpAddSupport { scopes, headers })
}

fn plain(value: &str, limit: usize) -> bool {
    !value.is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn valid_env(value: &McpNamedValue) -> bool {
    let mut chars = value.name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && value.name.len() <= 128
        && value.value.len() <= 4096
        && !value.value.chars().any(char::is_control)
}

fn valid_header(value: &McpNamedValue) -> bool {
    plain(&value.name, 128)
        && value
            .name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
        && plain(&value.value, 4096)
}

/// Checks a server before anything is written: nothing a client sends
/// becomes an option of a CLI, and every value keeps within its bounds.
fn check(
    agent: AgentKind,
    name: &str,
    server: &McpServerSpec,
    scope: ExtensionScope,
) -> Result<(), String> {
    let support = mcp_add_support(agent).ok_or("This Agent's CLI cannot add an MCP server.")?;
    if !support.scopes.contains(&scope) {
        return Err("This Agent cannot keep an MCP server in that scope.".into());
    }
    if !valid_name(name) {
        return Err("Name the server with letters, digits, '.', '_' or '-' (64 at most).".into());
    }
    match server {
        McpServerSpec::Stdio {
            command,
            args: rest,
            env,
        } => {
            if !plain(command, 4096) || command.starts_with('-') {
                return Err("Give the command that starts the server.".into());
            }
            if rest.len() > 64
                || rest
                    .iter()
                    .any(|arg| arg.len() > 4096 || arg.contains('\0'))
            {
                return Err("Give at most 64 arguments of at most 4 KiB each.".into());
            }
            if env.len() > 64 || !env.iter().all(valid_env) {
                return Err("Name environment variables with letters, digits and '_'.".into());
            }
        }
        McpServerSpec::Http { url, headers } => {
            if !plain(url, 2048)
                || url.contains(char::is_whitespace)
                || !(url.starts_with("https://") || url.starts_with("http://"))
            {
                return Err("Give the server's http(s) URL.".into());
            }
            if !headers.is_empty() && !support.headers {
                return Err("This Agent's CLI cannot give a URL server headers.".into());
            }
            if headers.len() > 32 || !headers.iter().all(valid_header) {
                return Err(
                    "Give headers as a name of letters, digits and '-', and a value.".into(),
                );
            }
        }
    }
    Ok(())
}

/// The Agent's `mcp add` arguments for a server, checked first: the server's
/// own command and arguments always follow `--`.
pub(crate) fn mcp_add_args(
    agent: AgentKind,
    name: &str,
    server: &McpServerSpec,
    scope: ExtensionScope,
) -> Result<Vec<String>, String> {
    // Muse Code's go into its settings and Antigravity's into the file its
    // desktop server reads: neither is added with a CLI.
    if matches!(agent, AgentKind::Muse | AgentKind::Antigravity) {
        return Err("This Agent's CLI cannot add an MCP server.".into());
    }
    check(agent, name, server, scope)?;
    let scope = match scope {
        ExtensionScope::User => "user",
        ExtensionScope::Project => "project",
        ExtensionScope::Local => "local",
    };
    let mut args: Vec<String> = vec!["mcp".into(), "add".into()];
    match server {
        McpServerSpec::Stdio {
            command,
            args: rest,
            env,
        } => {
            let env_flag = match agent {
                AgentKind::Claude | AgentKind::Grok => "-e",
                _ => "--env",
            };
            let pairs = env.iter().flat_map(|value| {
                [
                    env_flag.to_owned(),
                    format!("{}={}", value.name, value.value),
                ]
            });
            match agent {
                // Claude Code's `-e` takes every word up to the next option:
                // the name goes first.
                AgentKind::Claude => {
                    args.extend([name.to_owned(), "-s".into(), scope.into()]);
                    args.extend(pairs);
                }
                AgentKind::Codex => {
                    args.push(name.to_owned());
                    args.extend(pairs);
                }
                AgentKind::Grok => {
                    args.extend(["-s".into(), scope.into()]);
                    args.extend(pairs);
                    args.push(name.to_owned());
                }
                _ => {
                    args.extend(pairs);
                    args.push(name.to_owned());
                }
            }
            args.push("--".into());
            args.push(command.clone());
            args.extend(rest.iter().cloned());
        }
        McpServerSpec::Http { url, headers } => {
            let pairs: Vec<String> = headers
                .iter()
                .flat_map(|value| ["-H".to_owned(), format!("{}: {}", value.name, value.value)])
                .collect();
            match agent {
                // `-H` too takes every word up to the next option: it goes last.
                AgentKind::Claude => {
                    args.extend([
                        "-s".into(),
                        scope.into(),
                        "--transport".into(),
                        "http".into(),
                        name.to_owned(),
                        url.clone(),
                    ]);
                    args.extend(pairs);
                }
                AgentKind::Codex => args.extend([name.to_owned(), "--url".into(), url.clone()]),
                AgentKind::Grok => {
                    args.extend([
                        "-s".into(),
                        scope.into(),
                        "--transport".into(),
                        "http".into(),
                    ]);
                    args.extend(pairs);
                    args.extend([name.to_owned(), url.clone()]);
                }
                _ => {
                    args.extend(pairs);
                    args.extend([name.to_owned(), url.clone()]);
                }
            }
        }
    }
    Ok(args)
}

/// Whether the Agent's MCP listing names `name`; `None` when that is not
/// known: the listing was not read, or was cut short without it.
/// The Agent's CLI, which every Agent but Antigravity is asked through:
/// Antigravity's extensions are its desktop server's, and it has no CLI
/// here (an empty path that nothing runs).
fn executable(agent: AgentKind) -> Result<std::path::PathBuf, String> {
    if agent == AgentKind::Antigravity {
        return Ok(std::path::PathBuf::new());
    }
    resolve_executable(&launch_for(agent).command)
        .ok_or_else(|| "The Agent executable is unavailable.".into())
}

fn lists_mcp(inventory: &AgentExtensions, name: &str) -> Option<bool> {
    let section = inventory
        .sections
        .iter()
        .find(|s| s.kind == Kind::McpServers && s.status == ExtensionReadStatus::Ready)?;
    let listed = section.entries.iter().any(|entry| entry.name == name);
    (listed || !section.truncated).then_some(listed)
}

/// Adds an MCP server with the Agent's own CLI and reads the list again.
/// The CLI's own words are not passed on: they can echo what was written.
pub(crate) async fn add_mcp(
    params: AddMcpServerParams,
    live: Option<SessionHandle>,
    desktop_tools: crate::desktop_tools::DesktopTools,
) -> Result<ApplyExtensionActionResponse, String> {
    // Muse Code has no `mcp add`: the server goes into its settings. So does
    // Antigravity's, into the file its desktop server reads.
    let args = if matches!(params.agent, AgentKind::Muse | AgentKind::Antigravity) {
        check(params.agent, &params.name, &params.server, params.scope)?;
        None
    } else {
        Some(mcp_add_args(
            params.agent,
            &params.name,
            &params.server,
            params.scope,
        )?)
    };
    let path = executable(params.agent)?;
    let read = ReadAgentExtensionsParams {
        agent: params.agent,
        workspace_path: params.workspace_path.clone(),
        session_id: params.session_id.clone(),
    };
    let before = super::read(read.clone(), live.clone(), desktop_tools).await;
    match lists_mcp(&before, &params.name) {
        Some(true) => {
            return Err(format!(
                "An MCP server named '{}' is already configured. Remove it first, or choose another name.",
                params.name
            ));
        }
        // Claude Code refuses a name it already keeps in that scope; Codex
        // and Grok Build replace that server without a word, so they are not asked blind. Antigravity's file is
        // written only where its server's list was read.
        None if params.agent != AgentKind::Claude => {
            return Err("This Agent's MCP servers could not be read, and it would replace a server of the same name. Refresh before trying again.".into());
        }
        _ => {}
    }
    match args {
        Some(args) => {
            probe::text(
                &path,
                &args.iter().map(String::as_str).collect::<Vec<_>>(),
                &params.workspace_path,
            )
            .await
            .map_err(|_| {
                "The Agent did not add the server. Check its CLI for details.".to_owned()
            })?;
        }
        None if params.agent == AgentKind::Antigravity => {
            crate::antigravity_server::extensions::add_mcp(&params.name, &params.server).await?;
        }
        None => {
            let entry = super::muse_mcp::entry(&params.server);
            super::muse_mcp::change(&params.name, super::muse_mcp::Change::Add(entry)).await?;
        }
    }
    let after = super::read(read, live, desktop_tools).await;
    let status = match lists_mcp(&after, &params.name) {
        Some(true) => ExtensionActionStatus::Confirmed,
        Some(false) => ExtensionActionStatus::Unconfirmed,
        None => ExtensionActionStatus::Accepted,
    };
    Ok(ApplyExtensionActionResponse {
        status,
        scope: match params.scope {
            ExtensionScope::User => "user",
            ExtensionScope::Project => "project",
            ExtensionScope::Local => "local",
        }
        .to_owned(),
        effect: Effect::Configuration,
        inventory: after,
        sign_in_needed: Vec::new(),
        authorization_url: None,
        command_to_accept: None,
        trust_notice: None,
        options: Vec::new(),
    })
}

pub(crate) async fn apply(
    params: ApplyExtensionActionParams,
    live: Option<SessionHandle>,
    desktop_tools: crate::desktop_tools::DesktopTools,
    client: RpcClient,
) -> Result<ApplyExtensionActionResponse, String> {
    if params.reference.len() > 32768 {
        return Err("Invalid extension reference.".into());
    }
    let read = ReadAgentExtensionsParams {
        agent: params.agent,
        workspace_path: params.workspace_path.clone(),
        session_id: params.session_id.clone(),
    };
    let before = super::read(read.clone(), live.clone(), desktop_tools).await;
    let entries: Vec<_> = before
        .sections
        .iter()
        .filter(|s| s.kind == params.kind && s.status == ExtensionReadStatus::Ready)
        .flat_map(|s| &s.entries)
        .filter_map(|e| e.management.as_ref())
        .filter(|m| m.reference == params.reference)
        .collect();
    if entries.len() != 1 || !entries[0].actions.contains(&params.action) {
        return Err("This extension or action has changed or belongs to another workspace or conversation. Refresh before trying again.".into());
    }
    let management = entries[0].clone();
    // Decode only the reference that exactly matched the freshly reported native
    // target. No client-supplied path, scope or command is accepted on its own.
    let (_, _, _, _, target): Reference =
        serde_json::from_str(&management.reference).map_err(|_| "Invalid extension reference.")?;
    let path = executable(params.agent)?;
    if params.action == Action::SignIn {
        return sign_in(params, management, target, &path, live, before, client).await;
    }
    let mut antigravity_update_verified: Option<bool> = None;
    let outcome = if let (
        Action::Update,
        Target::AntigravityPlugin {
            name,
            catalog_id: Some(catalog_id),
            ..
        },
    ) = (params.action, &target)
    {
        match crate::antigravity_server::marketplace::upgrade(
            name,
            catalog_id,
            &params.workspace_path,
        )
        .await
        {
            Ok(upgraded) => {
                antigravity_update_verified = Some(upgraded.verified_version);
                Ok(())
            }
            Err(error) => Err(error),
        }
    } else {
        run(
            &target,
            params.action,
            &path,
            &params.workspace_path,
            live.as_ref(),
        )
        .await
    };
    if params.kind == Kind::Plugins {
        super::plugins::forget(params.agent);
    }
    outcome.map_err(|error| {
        if error == MUSE_NOT_INSTALLED
            || super::muse_mcp::explained(&error)
            || crate::antigravity_server::extensions::explained(&error)
        {
            error
        } else if params.agent == AgentKind::Antigravity {
            "Antigravity did not confirm the operation. It may have changed configuration; refresh before trying again.".to_owned()
        } else {
            "The Agent did not confirm the operation. It may have changed configuration; refresh before trying again. Check its CLI for details.".to_owned()
        }
    })?;
    let after = super::read(read, live, desktop_tools).await;
    let entry = after
        .sections
        .iter()
        .filter(|s| s.kind == params.kind && s.status == ExtensionReadStatus::Ready)
        .flat_map(|s| &s.entries)
        .find(|e| {
            e.management
                .as_ref()
                .is_some_and(|m| m.reference == params.reference)
        });
    let status = match entry {
        // Gone from a listing that could be read is what removing asked for.
        None if params.action == Action::Remove
            && after
                .sections
                .iter()
                .any(|s| s.kind == params.kind && s.status == ExtensionReadStatus::Ready) =>
        {
            ExtensionActionStatus::Confirmed
        }
        None => ExtensionActionStatus::Unconfirmed,
        Some(entry) => match (params.action, entry.status.as_deref()) {
            // Muse Code's CLI said no sign-in is left for it.
            (Action::SignOut, _) if matches!(target, Target::MuseMcp { .. }) => {
                ExtensionActionStatus::Confirmed
            }
            // Still connected: Claude Code held no sign-in for it.
            (Action::SignOut, Some("connected")) if matches!(target, Target::ClaudeMcp { .. }) => {
                ExtensionActionStatus::Accepted
            }
            // Antigravity verified the upgraded plugin's version on read-back.
            (Action::Update, _) if antigravity_update_verified == Some(true) => {
                ExtensionActionStatus::Confirmed
            }
            (Action::Update, _) if antigravity_update_verified == Some(false) => {
                ExtensionActionStatus::Unconfirmed
            }
            // Still installed: its version need not have moved.
            (Action::Update, _) => ExtensionActionStatus::Accepted,
            (Action::Enable, Some("enabled" | "connected"))
            | (Action::Disable, Some("disabled"))
            | (Action::Reconnect, Some("connected"))
            | (Action::UserInvocableOnly, Some("user_only"))
            | (Action::SignOut, Some("needs-auth")) => ExtensionActionStatus::Confirmed,
            // A hook switched on that Codex still has to trust is on.
            (Action::Enable, Some("untrusted" | "modified")) if params.kind == Kind::Hooks => {
                ExtensionActionStatus::Confirmed
            }
            (Action::Trust, Some(state)) if !matches!(state, "untrusted" | "modified") => {
                ExtensionActionStatus::Confirmed
            }
            (_, None | Some("installed")) => ExtensionActionStatus::Accepted,
            _ => ExtensionActionStatus::Unconfirmed,
        },
    };
    let (scope, effect) = match management.removes_from {
        Some(scope) if params.action == Action::Remove => (scope, Effect::Configuration),
        _ => (management.scope, management.effect),
    };
    Ok(ApplyExtensionActionResponse {
        status,
        scope,
        effect,
        inventory: after,
        sign_in_needed: Vec::new(),
        authorization_url: None,
        command_to_accept: None,
        trust_notice: None,
        options: Vec::new(),
    })
}

/// Starts an MCP server's sign-in: the Agent answers where the user signs
/// in, and keeps waiting for the browser after this answer; how it ended
/// reaches `client` as `agent.extension.signIn`.
async fn sign_in(
    params: ApplyExtensionActionParams,
    management: ExtensionManagement,
    target: Target,
    path: &Path,
    live: Option<SessionHandle>,
    before: AgentExtensions,
    client: RpcClient,
) -> Result<ApplyExtensionActionResponse, String> {
    let workspace = &params.workspace_path;
    // Grok's address is the elicitation card. Returning it here would make
    // the tools page open it before the person has seen it.
    let grok_page = matches!(
        target,
        Target::GrokMcp { .. } | Target::GrokProjectMcp { .. }
    );
    let (started, name) = match target {
        Target::CodexMcp { name } => (super::sign_in::codex(path, workspace, &name).await?, name),
        Target::ClaudeMcp { name, .. } => (
            match live {
                Some(SessionHandle::Claude(session)) => {
                    super::sign_in::claude_live(session, &name).await?
                }
                _ => super::sign_in::claude(path, workspace, &name).await?,
            },
            name,
        ),
        Target::MuseMcp { name } => (super::sign_in::muse(path, workspace, &name).await?, name),
        Target::GrokMcp { name } | Target::GrokProjectMcp { name } => {
            let Some(SessionHandle::Acp(session)) = &live else {
                return Err(
                    "Open the Grok Build conversation that uses this server, then sign in.".into(),
                );
            };
            if session.agent().id != AgentKind::Grok {
                return Err(
                    "Open the Grok Build conversation that uses this server, then sign in.".into(),
                );
            }
            (super::sign_in::grok(session, &name).await?, name)
        }
        _ => return Err("This server cannot be signed in to here.".into()),
    };
    let authorization_url = started.url.clone();
    super::sign_in::report(
        started,
        client,
        ExtensionSignInNotification {
            agent: params.agent,
            workspace_path: params.workspace_path.clone(),
            session_id: params.session_id.clone(),
            name,
            success: false,
        },
    );
    Ok(ApplyExtensionActionResponse {
        // The browser has yet to come back; with nothing to open, the Agent
        // needed nothing more.
        status: if authorization_url.is_some() || grok_page {
            ExtensionActionStatus::Accepted
        } else {
            ExtensionActionStatus::Confirmed
        },
        scope: management.scope,
        effect: management.effect,
        inventory: before,
        sign_in_needed: Vec::new(),
        authorization_url,
        command_to_accept: None,
        trust_notice: None,
        options: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_extensions::managed_rows;

    /// What `skill/setActivation` takes, measured on Muse Code 1.4.4: built-in, user and project scopes flip, a plugin
    /// skill is refused under every scope, and a built-in CLI id's
    /// `bundled:` prefix is not a selector.
    #[test]
    fn muse_skill_scopes_route_to_the_call_or_keep_the_shell() {
        assert_eq!(msp_skill_scope("built-in"), Some("bundled"));
        assert_eq!(msp_skill_scope("user"), Some("user"));
        assert_eq!(msp_skill_scope("project"), Some("project"));
        assert_eq!(msp_skill_scope("plugin"), None);
        assert_eq!(msp_skill_scope("managed"), None);
        assert_eq!(
            msp_skill_selector("bundled:create-plugin", "built-in"),
            "create-plugin"
        );
        assert_eq!(
            msp_skill_selector("create-plugin", "built-in"),
            "create-plugin"
        );
        assert_eq!(msp_skill_selector("house-style", "project"), "house-style");
        assert_eq!(msp_skill_selector("uskill", "user"), "uskill");
    }

    #[test]
    fn codex_same_named_skills_keep_their_exact_paths() {
        let root = tempfile::tempdir().unwrap();
        let value = json!([
            {"name":"same","path":root.path().join("one/SKILL.md"),"enabled":true},
            {"name":"same","path":root.path().join("two/SKILL.md"),"enabled":false}
        ]);
        let section = managed_rows(AgentKind::Codex, Kind::Skills, "fixture", Some(&value));
        let first = section.entries[0].management.as_ref().unwrap();
        let second = section.entries[1].management.as_ref().unwrap();
        assert_ne!(first.reference, second.reference);
        assert_eq!(first.actions, [Action::Disable]);
        assert_eq!(second.actions, [Action::Enable]);
        assert_eq!(first.scope, "user");
    }

    #[test]
    fn duplicate_cli_selectors_are_unsafe_even_when_one_row_lacks_metadata() {
        let value = json!([
            {"name":"same","repo_key":"first","path":"/first"},
            {"name":"same"}
        ]);
        let section = managed_rows(AgentKind::Grok, Kind::Plugins, "fixture", Some(&value));
        assert!(
            section
                .entries
                .iter()
                .all(|entry| entry.management.is_none())
        );
        let value = json!([
            {"id":"sample@market","scope":"user","enabled":true},
            {"id":"sample@market","scope":"project","enabled":false}
        ]);
        let section = managed_rows(AgentKind::Claude, Kind::Plugins, "fixture", Some(&value));
        assert!(
            section
                .entries
                .iter()
                .all(|entry| entry.management.is_some())
        );
        assert_ne!(
            section.entries[0].management.as_ref().unwrap().reference,
            section.entries[1].management.as_ref().unwrap().reference
        );
    }

    #[test]
    fn muse_native_activation_and_write_scope_stay_distinct() {
        let value = json!([
            {"name":"built-in","id":"bundled:example","scope":"bundled","path":"bundled://example","activation":"off"},
            {"name":"project","id":"project-example","scope":"project","path":"/example/SKILL.md","activation":"user-invocable-only"}
        ]);
        let section = managed_rows(AgentKind::Muse, Kind::Skills, "fixture", Some(&value));
        let management = section.entries[0].management.as_ref().unwrap();
        assert_eq!(management.scope, "user");
        assert_eq!(
            management.actions,
            [Action::Enable, Action::UserInvocableOnly]
        );
        assert!(
            matches!(serde_json::from_str::<Target>(&management.reference).unwrap(), Target::MuseSkill { scope, .. } if scope == "built-in")
        );
        assert_eq!(section.entries[1].status.as_deref(), Some("user_only"));
        // The workspace's own skill, switched in the person's settings.
        assert_eq!(section.entries[1].scope.as_deref(), Some("project"));
        let management = section.entries[1].management.as_ref().unwrap();
        assert_eq!(management.scope, "user");
        assert!(
            matches!(serde_json::from_str::<Target>(&management.reference).unwrap(), Target::MuseSkill { scope, .. } if scope == "project")
        );
    }

    #[test]
    fn muse_skills_offer_their_middle_state_from_anywhere_but_there() {
        use crate::muse_msp_session::SkillActivation;
        // Project scope, so no `Remove` crowds the switch offers.
        let value = json!([
            {"name":"on","id":"on","scope":"project","path":"/on/SKILL.md","activation":"on"},
            {"name":"off","id":"off","scope":"project","path":"/off/SKILL.md","activation":"off"},
            {"name":"middle","id":"middle","scope":"project","path":"/middle/SKILL.md","activation":"user-invocable-only"},
            {"name":"unknown","id":"unknown","scope":"project","path":"/unknown/SKILL.md"}
        ]);
        let section = managed_rows(AgentKind::Muse, Kind::Skills, "fixture", Some(&value));
        let actions = |index: usize| {
            section.entries[index]
                .management
                .as_ref()
                .unwrap()
                .actions
                .clone()
        };
        assert_eq!(actions(0), [Action::Disable, Action::UserInvocableOnly]);
        assert_eq!(actions(1), [Action::Enable, Action::UserInvocableOnly]);
        // From the middle state on and off stay the way out.
        assert_eq!(actions(2), [Action::Enable, Action::Disable]);
        assert_eq!(
            actions(3),
            [Action::Enable, Action::Disable, Action::UserInvocableOnly]
        );
        assert_eq!(
            msp_skill_activation(Action::Enable),
            Some(SkillActivation::On)
        );
        assert_eq!(
            msp_skill_activation(Action::UserInvocableOnly),
            Some(SkillActivation::UserInvocableOnly)
        );
        assert_eq!(
            msp_skill_activation(Action::Disable),
            Some(SkillActivation::Off)
        );
        assert_eq!(msp_skill_activation(Action::Remove), None);
    }

    #[test]
    fn unsafe_names_policy_and_unverified_scope_have_no_actions() {
        assert!(
            from_row(
                AgentKind::Grok,
                Kind::McpServers,
                &json!({"name":"example","scope":"plugin","enabled":true}),
                Some("enabled")
            )
            .is_none()
        );
        assert!(
            from_row(
                AgentKind::Claude,
                Kind::Plugins,
                &json!({"id":"example","scope":"managed"}),
                None
            )
            .is_none()
        );
        assert!(
            from_row(
                AgentKind::Antigravity,
                Kind::McpServers,
                &json!({"name":"--all"}),
                None
            )
            .is_none()
        );
        assert!(
            from_row(
                AgentKind::Antigravity,
                Kind::McpServers,
                &json!({"name":"bad\nname"}),
                None
            )
            .is_none()
        );
        assert!(
            from_row(
                AgentKind::Codex,
                Kind::McpServers,
                &json!({"name":"example","enabled":false,"disabled_reason":"policy"}),
                None
            )
            .is_none()
        );
    }

    #[test]
    fn native_plugin_lists_without_enablement_never_invent_a_state_or_leak_source_urls() {
        let value = json!([{"name":"sample","source":"https://PRIVATE_SENTINEL","config":{"env":{"TOKEN":"PRIVATE_SENTINEL"}}}]);
        let section = managed_rows(
            AgentKind::Antigravity,
            Kind::Plugins,
            "fixture",
            Some(&value),
        );
        assert_eq!(section.entries[0].status, None);
        assert_eq!(
            section.entries[0].management.as_ref().unwrap().actions,
            [Action::Enable, Action::Disable, Action::Remove]
        );
        assert!(
            !serde_json::to_string(&section)
                .unwrap()
                .contains("PRIVATE_SENTINEL")
        );
    }

    fn env(name: &str, value: &str) -> McpNamedValue {
        McpNamedValue {
            name: name.into(),
            value: value.into(),
        }
    }

    /// The argument orders each CLI accepted in an empty HOME, offline: Claude Code's `-e` and `-H` take every word up to the
    /// next option, so its name comes first and its headers last.
    #[test]
    fn each_cli_is_given_the_server_in_the_order_it_reads() {
        let stdio = McpServerSpec::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), "demo-mcp".into(), "--flag".into()],
            env: vec![env("API_KEY", "abc")],
        };
        let http = McpServerSpec::Http {
            url: "https://example.com/mcp".into(),
            headers: vec![env("Authorization", "Bearer x")],
        };
        let args = |agent, server: &McpServerSpec, scope| {
            mcp_add_args(agent, "demo", server, scope).map(|args| args.join(" "))
        };
        use ExtensionScope::{Local, Project, User};
        assert_eq!(
            args(AgentKind::Claude, &stdio, User).unwrap(),
            "mcp add demo -s user -e API_KEY=abc -- npx -y demo-mcp --flag"
        );
        assert_eq!(
            args(AgentKind::Claude, &http, Project).unwrap(),
            "mcp add -s project --transport http demo https://example.com/mcp -H Authorization: Bearer x"
        );
        assert_eq!(
            args(AgentKind::Codex, &stdio, User).unwrap(),
            "mcp add demo --env API_KEY=abc -- npx -y demo-mcp --flag"
        );
        assert!(args(AgentKind::Codex, &http, User).is_err(), "no headers");
        assert_eq!(
            args(
                AgentKind::Codex,
                &McpServerSpec::Http {
                    url: "https://example.com/mcp".into(),
                    headers: Vec::new()
                },
                User
            )
            .unwrap(),
            "mcp add demo --url https://example.com/mcp"
        );
        assert_eq!(
            args(AgentKind::Grok, &stdio, Project).unwrap(),
            "mcp add -s project -e API_KEY=abc demo -- npx -y demo-mcp --flag"
        );
        assert_eq!(
            args(AgentKind::Grok, &http, User).unwrap(),
            "mcp add -s user --transport http -H Authorization: Bearer x demo https://example.com/mcp"
        );
        // Scopes each CLI does not keep, and the two Agents no CLI adds one
        // for: Muse Code's servers go into its user settings, Antigravity's
        // into the file its desktop server reads.
        assert!(args(AgentKind::Codex, &stdio, Project).is_err());
        assert!(args(AgentKind::Grok, &stdio, Local).is_err());
        for agent in [AgentKind::Muse, AgentKind::Antigravity] {
            assert!(args(agent, &stdio, User).is_err());
            assert!(check(agent, "demo", &http, User).is_ok());
            assert!(check(agent, "demo", &stdio, Project).is_err());
        }
    }

    #[test]
    fn nothing_sent_becomes_an_option_of_the_cli() {
        let add = |name: &str, server: McpServerSpec| {
            mcp_add_args(AgentKind::Grok, name, &server, ExtensionScope::User)
        };
        let command = |command: &str| McpServerSpec::Stdio {
            command: command.into(),
            args: Vec::new(),
            env: Vec::new(),
        };
        assert!(add("--all", command("npx")).is_err());
        assert!(add("bad name", command("npx")).is_err());
        assert!(add("demo", command("--help")).is_err());
        assert!(add("demo", command("npx\nrm")).is_err());
        assert!(add("demo", command("")).is_err());
        let with_env = |name: &str| McpServerSpec::Stdio {
            command: "npx".into(),
            args: Vec::new(),
            env: vec![env(name, "x")],
        };
        assert!(add("demo", with_env("-e")).is_err());
        assert!(add("demo", with_env("1ABC")).is_err());
        assert!(add("demo", with_env("GOOD_NAME")).is_ok());
        let url = |url: &str| McpServerSpec::Http {
            url: url.into(),
            headers: Vec::new(),
        };
        assert!(add("demo", url("file:///etc/passwd")).is_err());
        assert!(add("demo", url("https://a b")).is_err());
        assert!(add("demo", url("https://example.com/mcp")).is_ok());
        // A server's own arguments may look like options: they follow `--`.
        let args = mcp_add_args(
            AgentKind::Codex,
            "demo",
            &McpServerSpec::Stdio {
                command: "server".into(),
                args: vec!["--port".into(), "1".into()],
                env: Vec::new(),
            },
            ExtensionScope::User,
        )
        .unwrap();
        assert_eq!(args[args.len() - 4..], ["--", "server", "--port", "1"]);
    }

    #[test]
    fn configured_servers_can_be_removed_from_their_scope() {
        let claude = from_row(
            AgentKind::Claude,
            Kind::McpServers,
            &json!({"name":"demo","scope":"project","status":"connected"}),
            Some("connected"),
        )
        .unwrap();
        assert_eq!(
            claude.actions,
            [Action::Disable, Action::Reconnect, Action::Remove]
        );
        assert_eq!(claude.scope, "conversation");
        assert_eq!(claude.removes_from.as_deref(), Some("project"));
        let target: Target = serde_json::from_str(&claude.reference).unwrap();
        assert_eq!(
            remove_args(&target).unwrap(),
            ["mcp", "remove", "-s", "project", "demo"]
        );
        // One Claude Code started for itself: no scope, nothing to remove.
        let dynamic = from_row(
            AgentKind::Claude,
            Kind::McpServers,
            &json!({"name":"dyn","scope":"dynamic","status":"connected"}),
            Some("connected"),
        )
        .unwrap();
        assert!(!dynamic.actions.contains(&Action::Remove));
        for (agent, row, expected) in [
            (
                AgentKind::Codex,
                json!({"name":"demo","enabled":true}),
                vec!["mcp", "remove", "demo"],
            ),
            (
                AgentKind::Grok,
                json!({"name":"demo","scope":"user","enabled":true}),
                vec!["mcp", "remove", "-s", "user", "demo"],
            ),
            (
                AgentKind::Grok,
                json!({"name":"demo","scope":"project","enabled":true}),
                vec!["mcp", "remove", "-s", "project", "demo"],
            ),
        ] {
            let management = from_row(agent, Kind::McpServers, &row, Some("enabled")).unwrap();
            assert!(management.actions.contains(&Action::Remove), "{agent:?}");
            let target: Target = serde_json::from_str(&management.reference).unwrap();
            assert_eq!(remove_args(&target).unwrap(), expected);
        }
        // Grok Build's switches change user settings: a project server is
        // only removed.
        let project = from_row(
            AgentKind::Grok,
            Kind::McpServers,
            &json!({"name":"demo","scope":"project","enabled":true}),
            Some("enabled"),
        )
        .unwrap();
        assert_eq!(project.actions, [Action::Remove]);
        assert_eq!(project.scope, "project");
        // A project http server can be signed in to, and is still only removed
        // otherwise. A command server and a file URL are not sign-in pages.
        let page = from_row(
            AgentKind::Grok,
            Kind::McpServers,
            &json!({"name":"probe","scope":"user","enabled":true,"url":"http://127.0.0.1:9/mcp"}),
            Some("enabled"),
        )
        .unwrap();
        assert_eq!(
            page.actions,
            [Action::SignIn, Action::Disable, Action::Remove]
        );
        let project_page = from_row(
            AgentKind::Grok,
            Kind::McpServers,
            &json!({"name":"probe","scope":"project","enabled":true,"url":"https://mcp.example/mcp"}),
            Some("enabled"),
        )
        .unwrap();
        assert_eq!(project_page.actions, [Action::SignIn, Action::Remove]);
        assert!(
            from_row(
                AgentKind::Grok,
                Kind::McpServers,
                &json!({"name":"probe","scope":"user","enabled":true,"command":"server"}),
                Some("enabled"),
            )
            .unwrap()
            .actions
            .iter()
            .all(|action| *action != Action::SignIn)
        );
        assert!(
            from_row(
                AgentKind::Grok,
                Kind::McpServers,
                &json!({"name":"probe","scope":"user","enabled":true,"url":"file:///etc/passwd"}),
                Some("enabled"),
            )
            .unwrap()
            .actions
            .iter()
            .all(|action| *action != Action::SignIn)
        );
    }

    #[test]
    fn installed_plugins_are_uninstalled_and_updated_by_their_own_selector() {
        let claude = from_row(
            AgentKind::Claude,
            Kind::Plugins,
            &json!({"id":"hello@market","scope":"project","enabled":true,"installPath":"/p"}),
            Some("enabled"),
        )
        .unwrap();
        assert_eq!(
            claude.actions,
            [Action::Disable, Action::Update, Action::Remove]
        );
        let target: Target = serde_json::from_str(&claude.reference).unwrap();
        assert_eq!(
            remove_args(&target).unwrap(),
            [
                "plugin",
                "uninstall",
                "hello@market",
                "--scope",
                "project",
                "--json"
            ]
        );
        assert_eq!(
            update_args(&target).unwrap(),
            [
                "plugin",
                "update",
                "hello@market",
                "--scope",
                "project",
                "--json"
            ]
        );
        let grok = from_row(
            AgentKind::Grok,
            Kind::Plugins,
            &json!({"name":"hello","repo_key":"hello-1","path":"/p","status":"installed"}),
            Some("installed"),
        )
        .unwrap();
        assert_eq!(
            grok.actions,
            [
                Action::Enable,
                Action::Disable,
                Action::Update,
                Action::Remove
            ]
        );
        let target: Target = serde_json::from_str(&grok.reference).unwrap();
        assert_eq!(
            remove_args(&target).unwrap(),
            ["plugin", "uninstall", "hello"]
        );
        assert_eq!(update_args(&target).unwrap(), ["plugin", "update", "hello"]);
        // Codex takes its plugins out through its app-server; nothing to update.
        let codex = from_row(
            AgentKind::Codex,
            Kind::Plugins,
            &json!({"pluginId":"hello@market","installed":true,"enabled":true,"installPolicy":"AVAILABLE"}),
            Some("enabled"),
        )
        .unwrap();
        assert_eq!(codex.actions, [Action::Disable, Action::Remove]);
        let target: Target = serde_json::from_str(&codex.reference).unwrap();
        assert_eq!(remove_args(&target), None);
        assert_eq!(update_args(&target), None);
    }

    /// Claude Code 2.1.332 lists its own plugins beside installed ones
    /// (2.1.329 left them out); its `plugin update` and `uninstall` refuse
    /// them, its `enable` and `disable` work (measured offline).
    #[test]
    fn what_comes_with_claude_code_is_only_switched() {
        let installed = json!({"id":"hello@probe-market","version":"1.2.3","scope":"user",
            "enabled":true,"installPath":"/h/.claude/plugins/cache/probe-market/hello/1.2.3"});
        let marketplace = from_row(
            AgentKind::Claude,
            Kind::Plugins,
            &installed,
            Some("enabled"),
        )
        .unwrap();
        assert_eq!(
            marketplace.actions,
            [Action::Disable, Action::Update, Action::Remove]
        );
        for (enabled, status, action) in [
            (true, "enabled", Action::Disable),
            (false, "disabled", Action::Enable),
        ] {
            let own = json!({"id":"cc-plugin-privacy@builtin","version":"unknown","scope":"user",
                "enabled":enabled});
            let own = from_row(AgentKind::Claude, Kind::Plugins, &own, Some(status)).unwrap();
            assert_eq!(own.actions, [action]);
            assert_eq!(own.scope, "user");
            let target: Target = serde_json::from_str(&own.reference).unwrap();
            assert!(matches!(&target, Target::ClaudePlugin { id, scope, .. }
                if id == "cc-plugin-privacy@builtin" && scope == "user"));
        }
    }

    #[test]
    fn a_claude_server_listed_without_its_conversation_can_still_be_removed() {
        let value = json!([{"name":"demo","scope":"user","status":"connected"}]);
        let root = tempfile::tempdir().unwrap();
        let params = ReadAgentExtensionsParams {
            agent: AgentKind::Claude,
            workspace_path: AgentPath::new(root.path().to_str().unwrap()).unwrap(),
            session_id: None,
        };
        let mut inventory = AgentExtensions {
            agent: params.agent,
            workspace_path: params.workspace_path.clone(),
            session_id: None,
            browser_bridge: false,
            windows_bridge: false,
            mcp_add: None,
            plugin_catalog: false,
            plugin_folder: false,
            plugin_import_sources: Vec::new(),
            sections: vec![managed_rows(
                params.agent,
                Kind::McpServers,
                "fixture",
                Some(&value),
            )],
        };
        bind_context(&params, &mut inventory);
        let management = inventory.sections[0].entries[0]
            .management
            .as_ref()
            .unwrap();
        assert_eq!(management.actions, [Action::Remove]);
        assert_eq!(management.scope, "user");
        assert_eq!(management.effect, Effect::Configuration);
        assert_eq!(management.removes_from, None);
    }

    #[test]
    fn a_name_is_known_free_only_from_a_whole_listing() {
        let root = tempfile::tempdir().unwrap();
        let value = json!([{"name":"demo"}]);
        let mut inventory = AgentExtensions {
            agent: AgentKind::Codex,
            workspace_path: AgentPath::new(root.path().to_str().unwrap()).unwrap(),
            session_id: None,
            browser_bridge: false,
            windows_bridge: false,
            mcp_add: None,
            plugin_catalog: false,
            plugin_folder: false,
            plugin_import_sources: Vec::new(),
            sections: vec![managed_rows(
                AgentKind::Codex,
                Kind::McpServers,
                "fixture",
                Some(&value),
            )],
        };
        assert_eq!(lists_mcp(&inventory, "demo"), Some(true));
        assert_eq!(lists_mcp(&inventory, "other"), Some(false));
        inventory.sections[0].truncated = true;
        assert_eq!(lists_mcp(&inventory, "demo"), Some(true));
        assert_eq!(lists_mcp(&inventory, "other"), None);
        inventory.sections[0].status = ExtensionReadStatus::Error;
        assert_eq!(lists_mcp(&inventory, "demo"), None);
    }

    #[test]
    fn conversation_controls_do_not_escape_a_temporary_listing_process() {
        let value = json!([{"name":"sample","status":"connected"}]);
        let root = tempfile::tempdir().unwrap();
        let params = ReadAgentExtensionsParams {
            agent: AgentKind::Claude,
            workspace_path: AgentPath::new(root.path().to_str().unwrap()).unwrap(),
            session_id: None,
        };
        let mut inventory = AgentExtensions {
            agent: params.agent,
            workspace_path: params.workspace_path.clone(),
            session_id: None,
            browser_bridge: false,
            windows_bridge: false,
            mcp_add: None,
            plugin_catalog: false,
            plugin_folder: false,
            plugin_import_sources: Vec::new(),
            sections: vec![managed_rows(
                params.agent,
                Kind::McpServers,
                "fixture",
                Some(&value),
            )],
        };
        bind_context(&params, &mut inventory);
        assert!(inventory.sections[0].entries[0].management.is_none());
    }
}
