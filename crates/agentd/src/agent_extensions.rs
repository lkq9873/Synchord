//! Agent-owned listings and validated, scoped extension management.
//! Reads follow page open, refresh or an explicit action. Vendor configuration
//! is read only where the Agent lists nothing itself (Muse Code's MCP servers,
//! `muse_mcp`), and inventories never enter durable session/account state.
mod apps;
mod hooks;
pub(crate) mod management;
mod muse_mcp;
mod muse_plugins;
pub(crate) mod plugins;
pub(crate) mod probe;
pub(crate) mod rpc;
mod sign_in;
pub(crate) use sign_in::url as web_address;

use std::path::Path;

use serde_json::{Value, json};
use synchord_protocol::{
    AgentExtensions, AgentKind, AgentPath, ExtensionEntry, ExtensionFailure, ExtensionKind as Kind,
    ExtensionReadStatus as Status, ExtensionSection, ExtensionTool, ReadAgentExtensionsParams,
    RpcClient,
};

use crate::{
    agent_registry::{launch_for, resolve_executable},
    session::SessionHandle,
};

const ENTRY_LIMIT: usize = 512;
const INVALID: &str =
    "The Agent returned an unrecognized listing. No empty inventory was inferred.";

pub(crate) fn unavailable(kind: Kind, detail: &str) -> ExtensionSection {
    ExtensionSection {
        kind,
        status: Status::Unavailable,
        source: String::new(),
        entries: Vec::new(),
        detail: Some(detail.into()),
        truncated: false,
        issue_count: 0,
    }
}

fn failed(kind: Kind, source: &str, detail: String) -> ExtensionSection {
    ExtensionSection {
        status: Status::Error,
        source: source.into(),
        ..unavailable(kind, &detail)
    }
}

fn ready(kind: Kind, source: &str, mut entries: Vec<ExtensionEntry>) -> ExtensionSection {
    let truncated = entries.len() > ENTRY_LIMIT;
    entries.truncate(ENTRY_LIMIT);
    ExtensionSection {
        kind,
        status: Status::Ready,
        source: source.into(),
        entries,
        detail: None,
        truncated,
        issue_count: 0,
    }
}

fn field(value: &Value, key: &str, limit: usize) -> Option<String> {
    value
        .get(key)?
        .as_str()
        .map(|text| {
            text.chars()
                .filter(|c| !c.is_control() || *c == '\n')
                .take(limit)
                .collect::<String>()
        })
        .filter(|text| !text.trim().is_empty())
}

fn entry(row: &Value) -> Option<ExtensionEntry> {
    Some(ExtensionEntry {
        name: field(row, "name", 256).or_else(|| field(row, "id", 256))?,
        description: field(row, "description", 768),
        status: row
            .get("enabled")
            .and_then(Value::as_bool)
            .map(|enabled| if enabled { "enabled" } else { "disabled" }.into())
            .or_else(|| field(row, "status", 64)),
        scope: field(row, "scope", 64),
        version: field(row, "version", 64),
        management: None,
        tools: tools(&row["tools"]),
        failure: None,
    })
}

/// At most this many of a server's tools are listed.
const TOOL_LIMIT: usize = 200;

/// The tools a connected MCP server reports, as a list (Claude Code's
/// `mcp_status`) or by name (Codex's `mcpServerStatus/list`): each name, with
/// its description's first line. Nothing else of the tool is copied.
fn tools(value: &Value) -> Vec<ExtensionTool> {
    let rows: Vec<&Value> = match value {
        Value::Array(rows) => rows.iter().collect(),
        Value::Object(rows) => rows.values().collect(),
        _ => Vec::new(),
    };
    rows.into_iter()
        .take(TOOL_LIMIT)
        .filter_map(|tool| {
            Some(ExtensionTool {
                name: field(tool, "name", 128)?,
                description: field(tool, "description", 4096).and_then(|text| {
                    text.lines()
                        .map(str::trim)
                        .find(|line| !line.is_empty())
                        .map(|line| line.chars().take(300).collect())
                }),
            })
        })
        .collect()
}

fn managed_rows(
    agent: AgentKind,
    kind: Kind,
    source: &str,
    value: Option<&Value>,
) -> ExtensionSection {
    let mut section = rows(kind, source, value);
    if section.status == Status::Ready {
        for (entry, row) in section
            .entries
            .iter_mut()
            .zip(value.and_then(Value::as_array).into_iter().flatten())
        {
            // Codex reports a server that waits for its user's OAuth sign-in
            // (0.158.0: `auth_status` "not_logged_in", "o_auth" once signed in).
            if agent == AgentKind::Codex
                && kind == Kind::McpServers
                && row["enabled"] == true
                && row["auth_status"] == "not_logged_in"
            {
                entry.status = Some("needs-auth".into());
            }
            // Claude Code names a failed server's cause the person can fix
            // in `error_code` (2.1.306); its `error` text is never read.
            if agent == AgentKind::Claude && kind == Kind::McpServers && row["status"] == "failed" {
                entry.failure = match row["error_code"].as_str() {
                    Some("CLAUDEAI_BEARER_REJECTED") => {
                        Some(ExtensionFailure::ClaudeAiSignInRejected)
                    }
                    Some("FIRST_PARTY_AUTH_REJECTED") => {
                        Some(ExtensionFailure::AnthropicSignInRejected)
                    }
                    Some("APPROVAL_REQUIRED") => Some(ExtensionFailure::ApprovalRequired),
                    _ => None,
                };
            }
            // What comes with Claude Code is said so, without the version
            // 2.1.332 lists for it ("unknown"); its switch stays the
            // person's (`plugins::claude_builtin`).
            if agent == AgentKind::Claude
                && kind == Kind::Plugins
                && row["id"].as_str().is_some_and(plugins::claude_builtin)
            {
                entry.scope = Some("built-in".into());
                entry.version = None;
            }
            if agent == AgentKind::Muse && kind == Kind::Skills {
                entry.status = match row.get("activation").and_then(Value::as_str) {
                    Some("on") => Some("enabled".into()),
                    Some("off") => Some("disabled".into()),
                    // The CLI spells it `user-invocable-only` (1.4.4); the shorter spellings are kept for older
                    // answers.
                    Some("user-invocable-only" | "user-only" | "user_only") => {
                        Some("user_only".into())
                    }
                    _ => entry.status.take(),
                };
            }
            entry.management = management::from_row(agent, kind, row, entry.status.as_deref());
        }
        management::remove_ambiguous(&mut section);
        management::remove_ambiguous_names(agent, kind, value, &mut section);
    }
    section
}

fn managed_parsed(
    agent: AgentKind,
    kind: Kind,
    source: &str,
    result: Result<Value, String>,
    key: Option<&str>,
) -> ExtensionSection {
    match result {
        Ok(value) => managed_rows(
            agent,
            kind,
            source,
            key.map_or(Some(&value), |key| value.get(key)),
        ),
        Err(error) => failed(kind, source, error),
    }
}

fn rows(kind: Kind, source: &str, value: Option<&Value>) -> ExtensionSection {
    let Some(values) = value.and_then(Value::as_array) else {
        return failed(kind, source, INVALID.into());
    };
    let entries = values
        .iter()
        .take(ENTRY_LIMIT + 1)
        .map(entry)
        .collect::<Option<Vec<_>>>();
    match entries {
        Some(entries) => ready(kind, source, entries),
        None => failed(kind, source, INVALID.into()),
    }
}

/// Claude reports prompt commands and skills in one catalog; it does not
/// report which rows are skills. Preserve that grouping instead of guessing.
pub(crate) fn claude_commands(value: &Value) -> ExtensionSection {
    let mut section = rows(
        Kind::CommandsAndSkills,
        "Claude Code initialize",
        value.get("commands"),
    );
    if section.status != Status::Ready {
        return section;
    }
    if let Some(terminal) = value.get("terminal_slash_commands") {
        let terminal = rows(Kind::Commands, "Claude Code initialize", Some(terminal));
        if terminal.status == Status::Ready {
            for mut item in terminal.entries {
                if !section.entries.iter().any(|old| old.name == item.name) {
                    item.scope = Some("terminal".into());
                    section.entries.push(item);
                }
            }
        } else {
            section.issue_count += 1;
        }
    }
    section.truncated |= section.entries.len() > ENTRY_LIMIT;
    section.entries.truncate(ENTRY_LIMIT);
    section.issue_count += ["plugin_errors", "mcp_server_errors"]
        .iter()
        .filter_map(|key| value.get(key)?.as_array())
        .map(Vec::len)
        .sum::<usize>();
    section
}

pub(crate) fn claude_mcp(result: Result<Value, String>) -> ExtensionSection {
    // Deliberately omit config, env, headers, URLs and diagnostic bodies. A
    // failed MCP server's error can contain the very credentials it rejected.
    let mut section = managed_parsed(
        AgentKind::Claude,
        Kind::McpServers,
        "Claude Code mcp_status (connections)",
        result,
        Some("mcpServers"),
    );
    // The desktop tools and the team tool Synchord gives a conversation on its
    // command line are not the person's servers: the page names the desktop
    // tools on its last line, and the team has its own controls.
    section.entries.retain(|entry| {
        crate::desktop_tools::DesktopTool::of_call(&entry.name).is_none()
            && entry.name != crate::team::TOOL
    });
    section
}

/// An open Codex conversation's servers with their tools, as its thread has
/// them (`mcpServerStatus/list`): nothing is started for the listing, so
/// without an open conversation Codex's servers show none.
async fn codex_tools(
    session: &crate::codex_session::CodexSession,
    sections: &mut [ExtensionSection],
) {
    let Ok(status) = session
        .extension_request(
            "mcpServerStatus/list",
            json!({"detail":"toolsAndAuthOnly","threadId":session.native_session_id(),"limit":100}),
            probe::TIMEOUT,
        )
        .await
    else {
        return;
    };
    let Some(servers) = status["data"].as_array() else {
        return;
    };
    for section in sections
        .iter_mut()
        .filter(|section| section.kind == Kind::McpServers)
    {
        for entry in &mut section.entries {
            if let Some(server) = servers
                .iter()
                .find(|server| server["name"] == entry.name.as_str())
            {
                entry.tools = tools(&server["tools"]);
            }
        }
    }
}

/// Codex's skills, hooks and apps, read on one app-server: the open
/// conversation's, or one started for this reading.
async fn codex(
    path: &Path,
    workspace: &AgentPath,
    live: Option<&SessionHandle>,
) -> (ExtensionSection, ExtensionSection, ExtensionSection) {
    let started;
    let rpc = match live {
        Some(SessionHandle::Codex(session)) => Ok(session.extension_rpc()),
        _ => {
            started = probe::CodexProbe::start(path, workspace).await;
            started
                .as_ref()
                .map(|reader| &reader.rpc)
                .map_err(Clone::clone)
        }
    };
    let skills = async {
        match &rpc {
            Ok(rpc) => codex_skills(rpc, workspace).await,
            Err(error) => failed(Kind::Skills, "Codex skills/list", error.clone()),
        }
    };
    let hooks = async {
        hooks::codex(match &rpc {
            Ok(rpc) => {
                probe::rpc_call(rpc, "hooks/list", json!({"cwds": [workspace.as_str()]})).await
            }
            Err(error) => Err(error.clone()),
        })
    };
    tokio::join!(skills, hooks, apps::codex(rpc.clone()))
}

pub(crate) async fn codex_skills(rpc: &RpcClient, workspace: &AgentPath) -> ExtensionSection {
    let source = "Codex skills/list";
    match probe::rpc_call(
        rpc,
        "skills/list",
        json!({"cwds":[workspace.as_str()],"forceReload":true}),
    )
    .await
    {
        Ok(value) => {
            let group = value
                .get("data")
                .and_then(Value::as_array)
                .and_then(|groups| {
                    groups
                        .iter()
                        .find(|group| group["cwd"] == workspace.as_str())
                });
            let mut result = managed_rows(
                AgentKind::Codex,
                Kind::Skills,
                source,
                group.and_then(|group| group.get("skills")),
            );
            result.issue_count = group
                .and_then(|group| group.get("errors"))
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            result
        }
        Err(error) => failed(Kind::Skills, source, error),
    }
}

pub(crate) async fn grok_commands(rpc: &RpcClient, session_id: &str) -> ExtensionSection {
    let source = "Grok Build session commands";
    match probe::rpc_call(rpc, "_x.ai/commands/list", json!({"sessionId":session_id})).await {
        Ok(value) => rows(
            Kind::CommandsAndSkills,
            source,
            value
                .get("availableCommands")
                .or_else(|| value.get("commands")),
        ),
        Err(error) => failed(Kind::CommandsAndSkills, source, error),
    }
}

pub(crate) async fn muse_commands(rpc: &RpcClient, session_id: &str) -> ExtensionSection {
    let source = "Muse Code skill/list (skill shortcuts)";
    match probe::rpc_call(rpc, "skill/list", json!({"sessionId":session_id})).await {
        Ok(value) => {
            let Some(values) = value.get("skills").and_then(Value::as_array) else {
                return failed(Kind::Commands, source, INVALID.into());
            };
            let entries = values
                .iter()
                .take(ENTRY_LIMIT + 1)
                .map(|row| {
                    Some(ExtensionEntry {
                        name: field(row, "selector", 256)?,
                        description: field(row, "description", 768),
                        scope: field(row, "source", 64),
                        status: None,
                        version: None,
                        management: None,
                        tools: Vec::new(),
                        failure: None,
                    })
                })
                .collect::<Option<Vec<_>>>();
            match entries {
                Some(entries) => ready(Kind::Commands, source, entries),
                None => failed(Kind::Commands, source, INVALID.into()),
            }
        }
        Err(error) => failed(Kind::Commands, source, error),
    }
}

async fn plugins(agent: AgentKind, path: &Path, workspace: &AgentPath) -> ExtensionSection {
    let (args, source, key): (&[&str], _, _) = match agent {
        AgentKind::Claude => (&["plugin", "list", "--json"], "claude plugin list", None),
        AgentKind::Codex => (
            &["plugin", "list", "--json"],
            "codex plugin list",
            Some("installed"),
        ),
        AgentKind::Grok => (&["plugin", "list", "--json"], "grok plugin list", None),
        // Read with the hooks they bring (`muse_plugins`).
        AgentKind::Muse => return muse_plugins::sections(path, workspace).await.0,
        AgentKind::Antigravity => unreachable!("read from its desktop server"),
    };
    // Codex refreshes its remote catalog here when its copy is old.
    let listed = if agent == AgentKind::Codex {
        probe::json_finishing(path, args, workspace, plugins::LIST_TIMEOUT).await
    } else {
        probe::json(path, args, workspace).await
    };
    managed_parsed(agent, Kind::Plugins, source, listed, key)
}

async fn configured_mcp(agent: AgentKind, path: &Path, workspace: &AgentPath) -> ExtensionSection {
    match agent {
        AgentKind::Codex | AgentKind::Grok => managed_parsed(
            agent,
            Kind::McpServers,
            if agent == AgentKind::Codex {
                "codex mcp list (configuration)"
            } else {
                "grok mcp list (configuration; ACP loading not reported)"
            },
            probe::json(path, &["mcp", "list", "--json"], workspace).await,
            None,
        ),
        AgentKind::Muse => muse_mcp::read(),
        _ => unavailable(
            Kind::McpServers,
            "This Agent's current interface does not report an MCP inventory.",
        ),
    }
}

/// Whether Muse Code is asked for the workspace's own skills. It skips them
/// where it does not trust the workspace (1.4.2: `project-skills-untrusted`,
/// which the page counted as a problem while a conversation had the skills),
/// and Synchord starts a full access conversation's host trusting it, as a
/// new conversation is started. One in another mode keeps Muse Code's own
/// answer, which is what that conversation has.
pub(super) fn muse_trusts_workspace(live: Option<&SessionHandle>) -> bool {
    match live {
        Some(SessionHandle::MuseMsp(session)) => session.trusts_workspace(),
        _ => true,
    }
}

async fn skills(
    agent: AgentKind,
    path: &Path,
    workspace: &AgentPath,
    live: Option<&SessionHandle>,
) -> ExtensionSection {
    match (agent, live) {
        (AgentKind::Muse, live) => {
            let mut list = vec![
                "skills",
                "list",
                "--json",
                "--workspace",
                workspace.as_str(),
            ];
            if muse_trusts_workspace(live) {
                list.push(crate::muse_cli::TRUST_WORKSPACE);
            }
            let value = probe::json(path, &list, workspace).await;
            let issues = value
                .as_ref()
                .ok()
                .and_then(|value| value.get("diagnostics"))
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let mut result = managed_parsed(
                agent,
                Kind::Skills,
                "muse skills list",
                value,
                Some("skills"),
            );
            result.issue_count = issues;
            result
        }
        _ => unavailable(
            Kind::Skills,
            "Skills are included in the Agent's combined command catalog.",
        ),
    }
}

/// Antigravity's sections, as its desktop server loads them for the
/// workspace. Its CLI answered for these until 1.10.0; both keep them in the
/// same files, and the server also says what a conversation really has: its
/// built-in skills, a plugin's skills, and an MCP server's tools.
async fn antigravity(workspace: &AgentPath) -> Vec<ExtensionSection> {
    const SOURCE: &str = "Antigravity language server";
    let commands = unavailable(
        Kind::Commands,
        "Antigravity lists its commands in a conversation: type / in its message box.",
    );
    let listed = match crate::antigravity_server::extensions::inventory(workspace).await {
        Ok(listed) => listed,
        Err(error) => {
            let mut sections = vec![commands];
            sections.extend(
                [Kind::Skills, Kind::Plugins, Kind::McpServers, Kind::Hooks]
                    .map(|kind| unavailable(kind, &error)),
            );
            return sections;
        }
    };
    // A row the person's own configuration holds can be switched and taken
    // out; a plugin's own server, or a plugin kept with a workspace, is shown.
    let managed = |kind: Kind, rows: Result<Vec<Value>, String>| match rows {
        Ok(rows) => {
            let value = Value::Array(rows);
            let mut section = managed_rows(AgentKind::Antigravity, kind, SOURCE, Some(&value));
            for (entry, row) in section
                .entries
                .iter_mut()
                .zip(value.as_array().into_iter().flatten())
            {
                if row["managed"] != true {
                    entry.management = None;
                }
            }
            section
        }
        Err(error) => failed(kind, SOURCE, error),
    };
    vec![
        commands,
        match listed.skills {
            Ok(skills) => rows(Kind::Skills, SOURCE, Some(&Value::Array(skills))),
            Err(error) => failed(Kind::Skills, SOURCE, error),
        },
        managed(Kind::Plugins, listed.plugins),
        managed(Kind::McpServers, listed.mcp),
        hooks::antigravity(
            listed
                .hooks
                .map(|hooks| json!({"command": {"data": {"hooks": hooks}}})),
            workspace,
        ),
    ]
}

pub(crate) async fn read(
    params: ReadAgentExtensionsParams,
    live: Option<SessionHandle>,
    desktop_tools: crate::desktop_tools::DesktopTools,
) -> AgentExtensions {
    let mut result = AgentExtensions {
        agent: params.agent,
        workspace_path: params.workspace_path.clone(),
        session_id: params.session_id.clone(),
        sections: Vec::new(),
        // Given as a dynamic tool (Codex) or an MCP server (Claude Code,
        // Grok Build, Muse Code); Antigravity takes no server per session.
        browser_bridge: desktop_tools.browser && params.agent != AgentKind::Antigravity,
        windows_bridge: desktop_tools.windows && params.agent != AgentKind::Antigravity,
        mcp_add: management::mcp_add_support(params.agent),
        plugin_catalog: plugins::catalogued(params.agent),
        plugin_folder: matches!(params.agent, AgentKind::Antigravity | AgentKind::Muse),
        plugin_import_sources: if params.agent == AgentKind::Antigravity {
            crate::antigravity_server::marketplace::import_sources()
        } else {
            Vec::new()
        },
    };
    if params.agent == AgentKind::Antigravity {
        result.sections = antigravity(&result.workspace_path).await;
        management::bind_context(&params, &mut result);
        return result;
    }
    let Some(path) = resolve_executable(&launch_for(params.agent).command) else {
        result.sections = [
            Kind::Commands,
            Kind::Skills,
            Kind::Plugins,
            Kind::McpServers,
        ]
        .map(|kind| unavailable(kind, "The Agent executable is unavailable."))
        .to_vec();
        return result;
    };
    let workspace = &result.workspace_path;
    let commands = async {
        match &live {
            Some(SessionHandle::Acp(session)) if params.agent == AgentKind::Grok => {
                session.extension_commands().await
            }
            Some(SessionHandle::MuseMsp(session)) => session.extension_commands().await,
            _ if matches!(params.agent, AgentKind::Grok | AgentKind::Muse) => unavailable(
                if params.agent == AgentKind::Grok {
                    Kind::CommandsAndSkills
                } else {
                    Kind::Commands
                },
                "Open a conversation with this Agent to read its reported command catalog.",
            ),
            _ => unavailable(
                Kind::Commands,
                "This Agent's interface does not publish its terminal slash-command catalog.",
            ),
        }
    };
    if params.agent == AgentKind::Claude {
        let native = async {
            if let Some(SessionHandle::Claude(session)) = &live {
                let (commands, mcp) = session.extensions().await;
                return (commands, mcp, hooks::claude(session.settings().await));
            }
            match probe::claude(&path, workspace).await {
                Ok((initialized, mcp, settings)) => (
                    claude_commands(&initialized),
                    claude_mcp(mcp),
                    hooks::claude(settings),
                ),
                Err(error) => (
                    failed(
                        Kind::CommandsAndSkills,
                        "Claude Code initialize",
                        error.clone(),
                    ),
                    claude_mcp(Err(error.clone())),
                    hooks::claude(Err(error)),
                ),
            }
        };
        let ((commands, mcp, hooks), plugins) =
            tokio::join!(native, plugins(params.agent, &path, workspace));
        result.sections = vec![commands, plugins, mcp, hooks];
    } else if params.agent == AgentKind::Codex {
        let (commands, (skills, hooks, apps), plugins, mcp) = tokio::join!(
            commands,
            codex(&path, workspace, live.as_ref()),
            plugins(params.agent, &path, workspace),
            configured_mcp(params.agent, &path, workspace),
        );
        result.sections = vec![commands, skills, plugins, mcp, hooks, apps];
        if let Some(SessionHandle::Codex(session)) = &live {
            codex_tools(session, &mut result.sections).await;
        }
    } else {
        let listed_hooks = async {
            match params.agent {
                AgentKind::Grok => Some(hooks::grok(
                    probe::json(&path, &["inspect", "--json"], workspace).await,
                )),
                _ => None,
            }
        };
        // Muse Code's hooks are its plugins': one reading gives both.
        let listed_plugins = async {
            if params.agent == AgentKind::Muse {
                let (plugins, hooks) = muse_plugins::sections(&path, workspace).await;
                (plugins, Some(hooks))
            } else {
                (plugins(params.agent, &path, workspace).await, None)
            }
        };
        let (commands, skills, (plugins, plugin_hooks), mcp, hooks) = tokio::join!(
            commands,
            skills(params.agent, &path, workspace, live.as_ref()),
            listed_plugins,
            configured_mcp(params.agent, &path, workspace),
            listed_hooks,
        );
        result.sections = vec![commands];
        if params.agent != AgentKind::Grok {
            result.sections.push(skills);
        }
        result.sections.extend([plugins, mcp]);
        result.sections.extend(hooks.or(plugin_hooks));
    }
    management::bind_context(&params, &mut result);
    result
}
