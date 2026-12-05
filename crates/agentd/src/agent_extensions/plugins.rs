//! Plugin catalogs, installation and marketplaces through each Agent's own
//! interface, measured with a local marketplace and no network on Claude
//! Code 2.1.283, Codex 0.157.1 and Grok Build 1.0.41, and read-only in the
//! user's own profile (a local measurement):
//!
//! - Claude Code: `plugin list --available --json` answers `{installed,
//!   available: [{pluginId, name, description, marketplaceName, version,
//!   installCount}]}` (310 plugins from its official marketplace, 0.6 s);
//!   `plugin install <id> --scope <scope> --json` answers `{outcome}`;
//!   `plugin marketplace list --json`, `add <source>` and `remove <name>`.
//! - Codex: its app-server's `plugin/list` answers marketplaces of plugin
//!   summaries whose `interface` holds the name, description, category and
//!   developer shown; the default call brings the remote catalog (4,875
//!   plugins, 11.7 MB), `marketplaceKinds` the local ones. `plugin/install
//!   {pluginName, marketplacePath | remoteMarketplaceName}` answers the apps
//!   still needing sign-in; `marketplace/add {source}` and
//!   `marketplace/remove {marketplaceName}`. A marketplace is the user's to
//!   remove when `plugin marketplace list --json` gives its source.
//! - Grok Build: `plugin list --available --json` gives every plugin with a
//!   `status` of `available` or `installed`, its marketplace and what it
//!   brings; `plugin install <name>@<marketplace>` refuses without `--trust`,
//!   so it is given only once a person asked for the install; removing a
//!   marketplace uninstalls its plugins.
//!
//! - Muse Code (1.4.2, in an isolated home,
//!   a local measurement): `plugins list --available
//!   --json` answers `{available: [{name, marketplace, version, status}]}`
//!   from the snapshots of the marketplaces it was given, a row staying
//!   `available` once installed; `plugins install <name>@<marketplace>
//!   --json` and `plugins install <folder> --json` answer `{installed}`;
//!   `plugins marketplace add <name> <source>`, `list` and `remove <name>`.
//!   A refusal is `{error: {code, message}}`. Its installed plugins and
//!   their hooks are `muse_plugins`'.
//!
//! Antigravity's native marketplace catalog, install, upgrade, and uninstall
//! run directly through `language_server` (`SearchMarketplace`,
//! `GetMarketplaceFeatured`, `InstallCustomization`, `DeletePlugin`,
//! `GetAllPlugins`, and Mendel `third-party-tools-disclaimer-text`, measured on
//! 2.34.0); importing plugins from Claude Code or Gemini CLI wraps
//! `agy plugin import <claude|gemini>` with `GetAllPlugins` read-back
//! verification (measured on `agy` 1.5.12).

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::{Value, json};
use synchord_protocol::{
    AgentExtensions, AgentKind, AgentPath, ApplyExtensionActionResponse, CatalogPlugin,
    ChangeMarketplaceParams, ConfigurePluginParams, ExtensionActionStatus, ExtensionChangeEffect,
    ExtensionKind, ExtensionReadStatus, ExtensionScope, ImportPluginsParams, InstallPluginParams,
    MarketplaceChange, PluginCatalog, PluginCommandKind, PluginInstallCommand, PluginMarketplace,
    PluginOption, PluginOptionKind, PluginOptions, ReadAgentExtensionsParams,
    ReadPluginCatalogParams, ReadPluginOptionsParams,
};

use super::{management, probe};
use crate::{
    agent_registry::{launch_for, resolve_executable},
    session::SessionHandle,
};

/// Claude Code's own plugins (`cc-plugin-agents-md@builtin` and the like).
/// The marketplace name `builtin` is reserved for them: 2.1.332 refuses a
/// marketplace of that name ("reserved for built-in plugins"). From 2.1.332
/// `plugin list --json`, and `--available`'s `installed`, list them beside
/// the installed ones (`version: "unknown"`, no `installPath`); 2.1.329 left
/// them out. Both versions switch them on and off (`plugin enable` and
/// `disable`, kept in the person's `enabledPlugins`), and neither updates
/// nor uninstalls them (`not_found`, `not_installed`; measured offline in an
/// isolated home). A conversation's reload never reports them
/// (`claude_session::reload`).
pub(crate) fn claude_builtin(id: &str) -> bool {
    id.rsplit_once('@')
        .is_some_and(|(_, marketplace)| marketplace == "builtin")
}

/// A listing serves searches this long.
const FRESH_FOR: Duration = Duration::from_secs(120);
const SHOWN: usize = 50;
const SHOWN_AT_MOST: usize = 200;
const KEPT_AT_MOST: usize = 10_000;
pub(super) const LIST_TIMEOUT: Duration = Duration::from_secs(60);
/// Installing or adding a marketplace can clone a repository.
pub(super) const CHANGE_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Default)]
struct Listing {
    status: Option<ExtensionReadStatus>,
    detail: Option<String>,
    trust_notice: Option<String>,
    marketplaces: Vec<PluginMarketplace>,
    plugins: Vec<Offer>,
}

impl Listing {
    fn status(&self) -> ExtensionReadStatus {
        self.status.unwrap_or(ExtensionReadStatus::Ready)
    }

    fn failed(detail: impl Into<String>) -> Self {
        Self {
            status: Some(ExtensionReadStatus::Error),
            detail: Some(detail.into()),
            ..Self::default()
        }
    }
}

#[derive(Clone)]
struct Offer {
    shown: CatalogPlugin,
    /// What Codex installs it by: its name, and its marketplace's file or
    /// remote catalog.
    codex: Option<(String, Option<String>, Option<String>)>,
    /// Lower-cased text a search looks through.
    haystack: String,
}

fn offer(shown: CatalogPlugin) -> Offer {
    let haystack = [
        Some(shown.name.as_str()),
        Some(shown.id.as_str()),
        Some(shown.marketplace.as_str()),
        shown.description.as_deref(),
        shown.category.as_deref(),
        shown.developer.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("\n")
    .to_lowercase();
    Offer {
        shown,
        codex: None,
        haystack,
    }
}

fn plugin(id: String, name: String, marketplace: String) -> CatalogPlugin {
    CatalogPlugin {
        id,
        name,
        marketplace,
        version: None,
        description: None,
        category: None,
        developer: None,
        installed: false,
        featured: false,
        components: Vec::new(),
        install_count: None,
        unavailable: None,
        runs_command: None,
        trust_notice: None,
        repository: None,
    }
}

/// Each Agent's listing per workspace, with when it was read.
type Listings = HashMap<(AgentKind, String), (Instant, Arc<Listing>)>;

static LISTINGS: LazyLock<Mutex<Listings>> = LazyLock::new(Default::default);

/// Installed state changed: every workspace's listing of this Agent is stale.
pub(super) fn forget(agent: AgentKind) {
    LISTINGS
        .lock()
        .expect("plugin listings")
        .retain(|(listed, _), _| *listed != agent);
}

fn text(value: &Value, key: &str, limit: usize) -> Option<String> {
    let text = value.get(key)?.as_str()?.trim();
    (!text.is_empty()).then(|| {
        text.chars()
            .filter(|c| !c.is_control())
            .take(limit)
            .collect()
    })
}

/// A command as a person is shown it: whole, or not at all.
fn shown_command(source: &Value) -> Option<String> {
    let command = source.get("command")?.as_str()?.trim();
    (!command.is_empty() && command.len() <= MAX_COMMAND && !command.chars().any(char::is_control))
        .then(|| command.to_owned())
}

/// Longer than the CLI's own consent display takes.
const MAX_COMMAND: usize = 4096;

/// The one JSON line a Claude Code plugin command answers with `--json`,
/// after whatever it prints for a person first (a command it shows before
/// running it, measured on 2.1.284).
fn claude_answer(output: &str) -> Option<Value> {
    output.lines().rev().find_map(|line| {
        let value: Value = serde_json::from_str(line.trim()).ok()?;
        value.get("outcome").is_some().then_some(value)
    })
}

fn sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The command a refused install showed (`shownCommand`), for a person to
/// accept: a command-sourced plugin's, or the helper that fetches an
/// archive.
fn command_to_accept(answer: &Value) -> Option<PluginInstallCommand> {
    let shown = answer.get("shownCommand")?;
    let sha256 = shown.get("sha256")?.as_str()?.to_ascii_lowercase();
    if !sha256_hex(&sha256) {
        return None;
    }
    let kind = match shown.get("kind")?.as_str()? {
        "command_source" => PluginCommandKind::Install,
        "entry_helper" => PluginCommandKind::Archive,
        _ => return None,
    };
    Some(PluginInstallCommand {
        command: shown_command(shown)?,
        sha256,
        kind,
        archive_url: text(shown, "archiveUrl", 2048),
        changed: shown.get("acceptCommandMatched") == Some(&Value::Bool(false)),
    })
}

/// A selector or name the CLI is given as one argument.
fn plain(value: &str, limit: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= limit
        && !value.starts_with('-')
        && !value.chars().any(char::is_control)
}

pub(crate) fn catalogued(agent: AgentKind) -> bool {
    matches!(
        agent,
        AgentKind::Antigravity
            | AgentKind::Claude
            | AgentKind::Codex
            | AgentKind::Grok
            | AgentKind::Muse
    )
}

fn install_scopes(agent: AgentKind) -> Vec<ExtensionScope> {
    match agent {
        AgentKind::Claude => vec![
            ExtensionScope::User,
            ExtensionScope::Project,
            ExtensionScope::Local,
        ],
        _ => Vec::new(),
    }
}

fn scope_name(scope: ExtensionScope) -> &'static str {
    match scope {
        ExtensionScope::User => "user",
        ExtensionScope::Project => "project",
        ExtensionScope::Local => "local",
    }
}

/// Installed first, then featured, then the most installed, then by name.
fn sort(plugins: &mut [Offer]) {
    plugins.sort_by(|a, b| {
        let (a, b) = (&a.shown, &b.shown);
        b.installed
            .cmp(&a.installed)
            .then(b.featured.cmp(&a.featured))
            .then(b.install_count.cmp(&a.install_count))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

fn claude_listing(plugins: &Value, marketplaces: Option<&Value>) -> Option<Listing> {
    let mut offers = Vec::new();
    let mut seen = HashSet::new();
    for row in plugins.get("installed")?.as_array()? {
        let Some(id) = text(row, "id", 512) else {
            continue;
        };
        // What comes with Claude Code is switched on the extensions page;
        // the directory is what marketplaces offer, as it was before 2.1.332
        // listed them.
        if claude_builtin(&id) {
            continue;
        }
        let Some((name, marketplace)) = id.rsplit_once('@') else {
            continue;
        };
        let mut shown = plugin(id.clone(), name.to_owned(), marketplace.to_owned());
        shown.version = text(row, "version", 64);
        shown.installed = true;
        seen.insert(id);
        offers.push(offer(shown));
    }
    for row in plugins.get("available")?.as_array()? {
        let (Some(id), Some(name), Some(marketplace)) = (
            text(row, "pluginId", 512),
            text(row, "name", 256),
            text(row, "marketplaceName", 256),
        ) else {
            continue;
        };
        if !seen.insert(id.clone()) {
            continue;
        }
        let mut shown = plugin(id, name, marketplace);
        shown.version = text(row, "version", 64);
        shown.description = text(row, "description", 400);
        shown.install_count = row.get("installCount").and_then(Value::as_u64);
        // A command it installs by running, shown before it runs; an entry the
        // CLI cannot install is said so.
        match row.pointer("/source/source").and_then(Value::as_str) {
            Some("command") => {
                shown.runs_command = row.get("source").and_then(shown_command);
                if shown.runs_command.is_none() {
                    shown.unavailable = Some("unsupported".into());
                }
            }
            Some("unsupported") => shown.unavailable = Some("unsupported".into()),
            _ => {}
        }
        offers.push(offer(shown));
    }
    let marketplaces = marketplaces
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| {
            Some(PluginMarketplace {
                name: text(row, "name", 256)?,
                display_name: None,
                source: text(row, "repo", 512)
                    .or_else(|| text(row, "url", 1024))
                    .or_else(|| text(row, "path", 1024)),
                removable: true,
                removal_uninstalls: false,
            })
        })
        .collect();
    Some(Listing {
        marketplaces,
        plugins: offers,
        ..Listing::default()
    })
}

fn codex_unavailable(row: &Value) -> Option<String> {
    if let Some(reason) = text(row, "disabledReason", 64) {
        return Some(reason);
    }
    if row["availability"] == "DISABLED_BY_ADMIN" {
        return Some("disabled_by_admin".into());
    }
    (row["installPolicy"] == "NOT_AVAILABLE").then(|| "not_available".into())
}

/// Codex's `plugin/list` answers, the remote catalog's and the local
/// marketplaces', merged; `configured` names the marketplaces the user added.
fn codex_listing(answers: &[&Value], configured: &HashSet<String>) -> Option<Listing> {
    let mut listing = Listing::default();
    let mut seen = HashSet::new();
    let mut markets = HashSet::new();
    for answer in answers {
        let featured: HashSet<&str> = answer
            .get("featuredPluginIds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        for market in answer.get("marketplaces")?.as_array()? {
            let Some(name) = text(market, "name", 256) else {
                continue;
            };
            let path = text(market, "path", 1024);
            if markets.insert(name.clone()) {
                listing.marketplaces.push(PluginMarketplace {
                    display_name: market
                        .pointer("/interface/displayName")
                        .and_then(|_| text(&market["interface"], "displayName", 256)),
                    source: path.clone(),
                    removable: configured.contains(&name),
                    removal_uninstalls: false,
                    name: name.clone(),
                });
            }
            for row in market
                .get("plugins")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let (Some(id), Some(plugin_name)) = (text(row, "id", 512), text(row, "name", 256))
                else {
                    continue;
                };
                if !seen.insert(id.clone()) || listing.plugins.len() >= KEPT_AT_MOST {
                    continue;
                }
                let face = &row["interface"];
                let mut shown = plugin(
                    id.clone(),
                    text(face, "displayName", 256).unwrap_or_else(|| plugin_name.clone()),
                    name.clone(),
                );
                shown.description = text(face, "shortDescription", 400);
                shown.category = text(face, "category", 128);
                shown.developer = text(face, "developerName", 128);
                shown.version = text(row, "version", 64).or_else(|| text(row, "localVersion", 64));
                shown.installed = row["installed"] == true;
                shown.featured = featured.contains(id.as_str());
                shown.unavailable = codex_unavailable(row);
                let mut offer = offer(shown);
                offer.codex = Some((
                    plugin_name,
                    path.clone(),
                    path.is_none().then(|| name.clone()),
                ));
                listing.plugins.push(offer);
            }
        }
    }
    Some(listing)
}

fn grok_listing(plugins: &Value, marketplaces: Option<&Value>) -> Option<Listing> {
    let mut offers = Vec::new();
    for row in plugins.as_array()?.iter().take(KEPT_AT_MOST) {
        let Some(name) = text(row, "name", 256) else {
            continue;
        };
        let marketplace = text(row, "marketplace", 256);
        let id = match &marketplace {
            Some(marketplace) => format!("{name}@{marketplace}"),
            None => name.clone(),
        };
        let mut shown = plugin(id, name, marketplace.unwrap_or_default());
        shown.version = text(row, "version", 64);
        shown.description = text(row, "description", 400);
        shown.installed = row["status"] == "installed";
        for (key, component) in [
            ("has_hooks", "hooks"),
            ("has_mcp", "mcp"),
            ("has_agents", "agents"),
        ] {
            if row[key] == true {
                shown.components.push(component.into());
            }
        }
        if row["skill_count"].as_u64().is_some_and(|count| count > 0) {
            shown.components.push("skills".into());
        }
        offers.push(offer(shown));
    }
    let marketplaces = marketplaces
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| {
            Some(PluginMarketplace {
                name: text(row, "name", 256)?,
                display_name: None,
                source: text(&row["source"], "url", 1024)
                    .or_else(|| text(&row["source"], "path", 1024)),
                removable: true,
                removal_uninstalls: true,
            })
        })
        .collect();
    Some(Listing {
        marketplaces,
        plugins: offers,
        ..Listing::default()
    })
}

/// Muse Code's catalog: what its marketplaces' snapshots offer. A row says
/// `available` whether or not it is installed, so that is told by the ids
/// installed.
fn muse_listing(
    available: &Value,
    installed: Option<&[String]>,
    marketplaces: Option<&Value>,
) -> Option<Listing> {
    let mut offers = Vec::new();
    for row in available["available"].as_array()?.iter().take(KEPT_AT_MOST) {
        let (Some(name), Some(marketplace)) =
            (text(row, "name", 256), text(row, "marketplace", 256))
        else {
            continue;
        };
        let mut shown = plugin(format!("{name}@{marketplace}"), name.clone(), marketplace);
        shown.version = text(row, "version", 64);
        shown.description = text(row, "description", 400);
        shown.installed =
            row["status"] == "installed" || installed.is_some_and(|ids| ids.contains(&name));
        offers.push(offer(shown));
    }
    let marketplaces = marketplaces
        .and_then(|listed| listed["marketplaces"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|row| {
            Some(PluginMarketplace {
                name: text(row, "name", 256)?,
                display_name: None,
                source: text(&row["source"], "url", 1024)
                    .or_else(|| text(&row["source"], "path", 1024)),
                removable: true,
                // Its installed plugins keep their own copies.
                removal_uninstalls: false,
            })
        })
        .collect();
    Some(Listing {
        marketplaces,
        plugins: offers,
        ..Listing::default()
    })
}

/// The name Muse Code is given for a marketplace, which the other Agents
/// take from the source themselves: the source's last part, in the letters
/// its CLI accepts (lower case, digits, `-`, `_` and `.`, not starting with
/// `-`; measured on 1.4.2).
fn muse_marketplace_name(source: &str) -> Option<String> {
    let last = source
        .trim()
        .trim_end_matches('/')
        .rsplit(['/', ':', '\\'])
        .next()?;
    let last = last.strip_suffix(".git").unwrap_or(last);
    let name: String = last
        .chars()
        .map(|c| match c.to_ascii_lowercase() {
            c @ ('a'..='z' | '0'..='9' | '-' | '_' | '.') => c,
            _ => '-',
        })
        .collect();
    let name = name.trim_matches(['-', '.']).to_owned();
    (!name.is_empty() && name.len() <= 64).then_some(name)
}

const INVALID: &str = "The Agent did not return the expected catalog.";

async fn read(agent: AgentKind, workspace: &AgentPath, live: Option<&SessionHandle>) -> Listing {
    if !catalogued(agent) {
        return Listing {
            status: Some(ExtensionReadStatus::Unavailable),
            detail: Some("This Agent's CLI offers no plugin catalog.".into()),
            ..Listing::default()
        };
    }
    if agent == AgentKind::Antigravity {
        return match crate::antigravity_server::marketplace::catalog(workspace).await {
            Ok(catalog) => {
                let mut listing = Listing {
                    status: Some(ExtensionReadStatus::Ready),
                    detail: catalog.detail,
                    trust_notice: catalog.trust_notice,
                    marketplaces: catalog.marketplaces,
                    plugins: catalog.plugins.into_iter().map(offer).collect(),
                };
                sort(&mut listing.plugins);
                listing
            }
            Err(error) => Listing::failed(error),
        };
    }
    let Some(path) = resolve_executable(&launch_for(agent).command) else {
        return Listing::failed("The Agent executable is unavailable.");
    };
    let listed = |args: &'static [&'static str]| {
        let path = path.clone();
        async move { probe::json_within(&path, args, workspace, LIST_TIMEOUT).await }
    };
    let mut listing = match agent {
        AgentKind::Claude => {
            let (plugins, marketplaces) = tokio::join!(
                listed(&["plugin", "list", "--available", "--json"]),
                listed(&["plugin", "marketplace", "list", "--json"])
            );
            match plugins {
                Ok(plugins) => claude_listing(&plugins, marketplaces.as_ref().ok()),
                Err(error) => return Listing::failed(error),
            }
        }
        AgentKind::Grok => {
            let (plugins, marketplaces) = tokio::join!(
                listed(&["plugin", "list", "--available", "--json"]),
                listed(&["plugin", "marketplace", "list", "--json"])
            );
            match plugins {
                Ok(plugins) => grok_listing(&plugins, marketplaces.as_ref().ok()),
                Err(error) => return Listing::failed(error),
            }
        }
        AgentKind::Muse => {
            let (available, marketplaces, installed) = tokio::join!(
                listed(&["plugins", "list", "--available", "--json"]),
                listed(&["plugins", "marketplace", "list", "--json"]),
                super::muse_plugins::installed(&path, workspace)
            );
            match available {
                Ok(available) => {
                    muse_listing(&available, installed.as_deref(), marketplaces.as_ref().ok())
                }
                Err(error) => return Listing::failed(error),
            }
        }
        _ => {
            let cwds = json!([workspace.as_str()]);
            let remote = management::codex_request_within(
                &path,
                workspace,
                live,
                "plugin/list",
                json!({"cwds": cwds}),
                LIST_TIMEOUT,
            )
            .await;
            let local = management::codex_request_within(
                &path,
                workspace,
                live,
                "plugin/list",
                json!({"cwds": cwds, "marketplaceKinds": ["local", "vertical"]}),
                LIST_TIMEOUT,
            )
            .await;
            let configured: HashSet<String> = listed(&["plugin", "marketplace", "list", "--json"])
                .await
                .ok()
                .and_then(|value| value.get("marketplaces").cloned())
                .and_then(|value| value.as_array().cloned())
                .into_iter()
                .flatten()
                .filter(|row| row.get("marketplaceSource").is_some_and(Value::is_object))
                .filter_map(|row| text(&row, "name", 256))
                .collect();
            let answers: Vec<&Value> = [remote.as_ref().ok(), local.as_ref().ok()]
                .into_iter()
                .flatten()
                .collect();
            if answers.is_empty() {
                return Listing::failed(
                    remote
                        .err()
                        .unwrap_or_else(|| "The Agent did not answer.".into()),
                );
            }
            let mut listing = codex_listing(&answers, &configured);
            if let (Some(listing), Err(_)) = (&mut listing, &remote) {
                listing.detail = Some("Codex's remote catalog could not be read.".into());
            }
            listing
        }
    }
    .unwrap_or_else(|| Listing::failed(INVALID));
    sort(&mut listing.plugins);
    listing
}

async fn listing(
    agent: AgentKind,
    workspace: &AgentPath,
    live: Option<&SessionHandle>,
    refresh: bool,
) -> Arc<Listing> {
    let key = (agent, workspace.as_str().to_owned());
    if !refresh
        && let Some((at, listing)) = LISTINGS.lock().expect("plugin listings").get(&key)
        && at.elapsed() < FRESH_FOR
    {
        return listing.clone();
    }
    let listing = Arc::new(read(agent, workspace, live).await);
    if listing.status() == ExtensionReadStatus::Ready {
        LISTINGS
            .lock()
            .expect("plugin listings")
            .insert(key, (Instant::now(), listing.clone()));
    }
    listing
}

fn search(listing: &Listing, params: &ReadPluginCatalogParams) -> (Vec<CatalogPlugin>, usize) {
    let words: Vec<String> = params
        .query
        .as_deref()
        .unwrap_or_default()
        .split_whitespace()
        .take(8)
        .map(str::to_lowercase)
        .collect();
    let limit = params
        .limit
        .map_or(SHOWN, |limit| (limit as usize).clamp(1, SHOWN_AT_MOST));
    let matching: Vec<&Offer> = listing
        .plugins
        .iter()
        .filter(|offer| {
            params
                .marketplace
                .as_ref()
                .is_none_or(|marketplace| offer.shown.marketplace == *marketplace)
                && words.iter().all(|word| offer.haystack.contains(word))
        })
        .collect();
    let total = matching.len();
    (
        matching
            .into_iter()
            .take(limit)
            .map(|offer| offer.shown.clone())
            .collect(),
        total,
    )
}

pub(crate) async fn catalog(
    params: ReadPluginCatalogParams,
    live: Option<SessionHandle>,
) -> PluginCatalog {
    let listing = listing(
        params.agent,
        &params.workspace_path,
        live.as_ref(),
        params.refresh,
    )
    .await;
    let (plugins, total) = search(&listing, &params);
    PluginCatalog {
        agent: params.agent,
        workspace_path: params.workspace_path,
        session_id: params.session_id,
        status: listing.status(),
        detail: listing.detail.clone(),
        marketplaces: listing.marketplaces.clone(),
        plugins,
        total,
        install_scopes: install_scopes(params.agent),
        adds_marketplaces: catalogued(params.agent) && params.agent != AgentKind::Antigravity,
        trust_notice: listing.trust_notice.clone(),
    }
}

/// Whether the inventory's plugins name this one; `None` when they were not
/// read.
fn lists_plugin(
    inventory: &AgentExtensions,
    offer: &CatalogPlugin,
    installed_dir: Option<&str>,
) -> Option<bool> {
    let section = inventory
        .sections
        .iter()
        .find(|s| s.kind == ExtensionKind::Plugins && s.status == ExtensionReadStatus::Ready)?;
    let bare = offer.id.split('@').next().unwrap_or_default();
    let slash_tail = offer.id.rsplit('/').next().unwrap_or_default();
    Some(section.entries.iter().any(|entry| {
        entry.name == offer.id
            || entry.name == bare
            || entry.name == slash_tail
            || entry.name == offer.name
            || installed_dir.is_some_and(|dir| entry.name == dir)
    }))
}

async fn inventory(
    agent: AgentKind,
    workspace: &AgentPath,
    session: Option<&synchord_protocol::SessionId>,
    live: Option<SessionHandle>,
    desktop_tools: crate::desktop_tools::DesktopTools,
) -> AgentExtensions {
    super::read(
        ReadAgentExtensionsParams {
            agent,
            workspace_path: workspace.clone(),
            session_id: session.cloned(),
        },
        live,
        desktop_tools,
    )
    .await
}

/// Muse Code's CLI refused the folder; the page says what it needs.
pub(crate) const MUSE_FOLDER_REFUSED: &str = "Muse Code could not install a plugin from that folder. It needs one plugin manifest there: .muse-plugin/plugin.json, or Codex's or Claude Code's (.codex-plugin, .claude-plugin).";

fn valid_plugin_folder(windows: bool, folder: &str) -> bool {
    let absolute = if windows == cfg!(windows) {
        std::path::Path::new(folder).is_absolute()
    } else if windows {
        let bytes = folder.as_bytes();
        bytes.first().is_some_and(u8::is_ascii_alphabetic)
            && bytes.get(1) == Some(&b':')
            && matches!(bytes.get(2), Some(b'/' | b'\\'))
    } else {
        folder.starts_with('/')
    };
    absolute && folder.len() <= 4096 && !folder.chars().any(char::is_control)
}

/// Installs a plugin from a folder the person named. Muse Code's own
/// `muse plugins install <folder> --json` does it (1.4.2, which answers the
/// record it installed). Antigravity's is copied into the folder its
/// desktop server finds plugins in, as its CLI's `plugin install <folder>`
/// did until 1.10.0 (`antigravity_server::extensions`). Confirmed when a
/// plugin shows that was not listed before.
pub(crate) async fn install_folder(
    params: synchord_protocol::InstallPluginFolderParams,
    live: Option<SessionHandle>,
    desktop_tools: crate::desktop_tools::DesktopTools,
) -> Result<ApplyExtensionActionResponse, String> {
    if !matches!(params.agent, AgentKind::Antigravity | AgentKind::Muse) {
        return Err("This Agent's CLI does not install plugins from a folder here.".into());
    }
    let folder = params.folder.as_str();
    if !valid_plugin_folder(cfg!(windows), folder) {
        return Err("Name the plugin's folder by its full path.".into());
    }
    use crate::antigravity_server::extensions as server;
    let muse = params.agent == AgentKind::Muse;
    let path = if muse {
        resolve_executable(&launch_for(params.agent).command)
            .ok_or("The Agent executable is unavailable.")?
    } else {
        // Antigravity's plugins are its desktop server's: no CLI is asked.
        std::path::PathBuf::new()
    };
    let listed = async |path: &std::path::Path| -> Option<HashSet<String>> {
        if muse {
            super::muse_plugins::installed(path, &params.workspace_path)
                .await
                .map(|ids| ids.into_iter().collect())
        } else {
            server::plugin_names(&params.workspace_path)
                .await
                .map(|names| names.into_iter().collect())
        }
    };
    let before = listed(&path).await;
    if muse {
        let (_, output) = probe::run_within(
            &path,
            &["plugins", "install", folder, "--json"],
            &params.workspace_path,
            CHANGE_TIMEOUT,
        )
        .await?;
        forget(params.agent);
        if !super::muse_plugins::answer(&output).is_ok_and(|answer| answer["installed"].is_object())
        {
            return Err(MUSE_FOLDER_REFUSED.into());
        }
    } else {
        // The server must be there to find it: a missing component is said
        // before anything is copied.
        if before.is_none() {
            return Err(
                "Antigravity's plugins could not be read, so none was installed. Refresh before trying again."
                    .into(),
            );
        }
        let folder = std::path::PathBuf::from(folder);
        tokio::task::spawn_blocking(move || server::install_plugin(&folder))
            .await
            .map_err(|_| server::FOLDER_REFUSED.to_owned())??;
        forget(params.agent);
    }
    let after = listed(&path).await;
    let status = match (before, after) {
        (Some(before), Some(after)) if after.difference(&before).next().is_some() => {
            ExtensionActionStatus::Confirmed
        }
        // Installed again over one of the same name.
        (Some(_), Some(_)) => ExtensionActionStatus::Accepted,
        _ => ExtensionActionStatus::Unconfirmed,
    };
    Ok(ApplyExtensionActionResponse {
        status,
        scope: "user".into(),
        effect: ExtensionChangeEffect::Configuration,
        inventory: inventory(
            params.agent,
            &params.workspace_path,
            params.session_id.as_ref(),
            live,
            desktop_tools,
        )
        .await,
        sign_in_needed: Vec::new(),
        authorization_url: None,
        command_to_accept: None,
        trust_notice: None,
        options: Vec::new(),
    })
}

/// `agent.plugin.import`: imports plugins from another Agent (`"claude"` or
/// `"gemini"` for Antigravity via `agy plugin import`) and verifies read-back
/// through `GetAllPlugins`.
pub(crate) async fn import(
    params: ImportPluginsParams,
    live: Option<SessionHandle>,
    desktop_tools: crate::desktop_tools::DesktopTools,
) -> Result<ApplyExtensionActionResponse, String> {
    if params.agent != AgentKind::Antigravity {
        return Err("This Agent does not import plugins here.".into());
    }
    let source = params.source.trim().to_ascii_lowercase();
    if !matches!(source.as_str(), "claude" | "gemini") {
        return Err("Antigravity imports plugins only from \"claude\" or \"gemini\".".into());
    }
    use crate::antigravity_server::{extensions as server, marketplace};
    let before: Option<HashSet<String>> = server::plugin_names(&params.workspace_path)
        .await
        .map(|names| names.into_iter().collect());
    if before.is_none() {
        return Err(
            "Antigravity's plugins could not be read, so none was imported. Refresh before trying again."
                .into(),
        );
    }
    marketplace::import_plugins(&source, &params.workspace_path).await?;
    forget(params.agent);
    let after_names: Option<HashSet<String>> = server::plugin_names(&params.workspace_path)
        .await
        .map(|names| names.into_iter().collect());
    let status = match (before, after_names) {
        (Some(before), Some(after)) if after.difference(&before).next().is_some() => {
            ExtensionActionStatus::Confirmed
        }
        (Some(_), Some(_)) => ExtensionActionStatus::Accepted,
        _ => ExtensionActionStatus::Unconfirmed,
    };
    Ok(ApplyExtensionActionResponse {
        status,
        scope: "user".into(),
        effect: ExtensionChangeEffect::Configuration,
        inventory: inventory(
            params.agent,
            &params.workspace_path,
            params.session_id.as_ref(),
            live,
            desktop_tools,
        )
        .await,
        sign_in_needed: Vec::new(),
        authorization_url: None,
        command_to_accept: None,
        trust_notice: None,
        options: Vec::new(),
    })
}

/// Installs a plugin the catalog offers, by the catalog's own selector. The
/// CLI's words are not passed on.
pub(crate) async fn install(
    params: InstallPluginParams,
    live: Option<SessionHandle>,
    desktop_tools: crate::desktop_tools::DesktopTools,
) -> Result<ApplyExtensionActionResponse, String> {
    if !catalogued(params.agent) {
        return Err("This Agent's CLI cannot install plugins here.".into());
    }
    if !plain(&params.plugin, 512) {
        return Err("Invalid plugin.".into());
    }
    let scopes = install_scopes(params.agent);
    let scope = match params.scope {
        Some(scope) if scopes.contains(&scope) => Some(scope),
        Some(_) => return Err("This Agent cannot install a plugin in that scope.".into()),
        None => scopes.first().copied(),
    };
    let path = if params.agent == AgentKind::Antigravity {
        // Antigravity's marketplace installs go through language_server.
        PathBuf::new()
    } else {
        resolve_executable(&launch_for(params.agent).command)
            .ok_or("The Agent executable is unavailable.")?
    };
    let listing = listing(params.agent, &params.workspace_path, live.as_ref(), false).await;
    let offer = listing
        .plugins
        .iter()
        .find(|offer| offer.shown.id == params.plugin)
        .ok_or("This plugin is no longer offered. Refresh the catalog before trying again.")?;
    if offer.shown.installed {
        return Err("This plugin is already installed.".into());
    }
    if offer.shown.unavailable.is_some() {
        return Err("The Agent does not offer this plugin for installation.".into());
    }
    const REFUSED: &str = "The Agent did not install the plugin. Check its CLI for details.";
    let accepted = match params.accept_command.as_deref() {
        Some(sha256) if sha256_hex(sha256) => Some(sha256.to_ascii_lowercase()),
        Some(_) => return Err("Invalid accepted command.".into()),
        None => None,
    };
    let mut sign_in_needed = Vec::new();
    let mut installed_dir: Option<String> = None;
    match params.agent {
        AgentKind::Antigravity => {
            if let Some(notice) = offer.shown.trust_notice.clone()
                && params.accept_trust != Some(true)
            {
                let unchanged = inventory(
                    params.agent,
                    &params.workspace_path,
                    params.session_id.as_ref(),
                    live,
                    desktop_tools,
                )
                .await;
                return Ok(ApplyExtensionActionResponse {
                    status: ExtensionActionStatus::Unconfirmed,
                    scope: "user".into(),
                    effect: ExtensionChangeEffect::Configuration,
                    inventory: unchanged,
                    sign_in_needed: Vec::new(),
                    authorization_url: None,
                    command_to_accept: None,
                    trust_notice: Some(notice),
                    options: Vec::new(),
                });
            }
            let outcome = crate::antigravity_server::marketplace::install(&offer.shown.id).await?;
            installed_dir = outcome.install_dir;
        }
        AgentKind::Claude => {
            let scope_arg = scope_name(scope.unwrap_or(ExtensionScope::User));
            let mut args = vec![
                "plugin",
                "install",
                offer.shown.id.as_str(),
                "--scope",
                scope_arg,
                "--json",
            ];
            // Exactly the command a person was shown and accepted, which the
            // CLI runs only while its catalog still names that one.
            if let Some(sha256) = accepted.as_deref() {
                args.extend(["--accept-command", sha256]);
            }
            let (_, output) =
                probe::run_within(&path, &args, &params.workspace_path, CHANGE_TIMEOUT).await?;
            let answer = claude_answer(&output).ok_or(REFUSED)?;
            if answer["outcome"] != "ok" {
                let command = command_to_accept(&answer).ok_or(REFUSED)?;
                if accepted.is_some() && !command.changed {
                    // Accepted, named, and still not run: Claude Code takes an
                    // acceptance only from outside its own sessions.
                    return Err("Claude Code did not run the accepted command. Install this plugin from a terminal.".into());
                }
                // Nothing ran; the person decides with the command in front
                // of them.
                let unchanged = inventory(
                    params.agent,
                    &params.workspace_path,
                    params.session_id.as_ref(),
                    live,
                    desktop_tools,
                )
                .await;
                return Ok(ApplyExtensionActionResponse {
                    status: ExtensionActionStatus::Unconfirmed,
                    scope: scope_arg.into(),
                    effect: ExtensionChangeEffect::Configuration,
                    inventory: unchanged,
                    sign_in_needed: Vec::new(),
                    authorization_url: None,
                    command_to_accept: Some(command),
                    trust_notice: None,
                    options: Vec::new(),
                });
            }
        }
        AgentKind::Codex => {
            let (name, marketplace_path, remote) = offer.codex.clone().ok_or(REFUSED)?;
            let answer = management::codex_request_within(
                &path,
                &params.workspace_path,
                live.as_ref(),
                "plugin/install",
                json!({"pluginName": name, "marketplacePath": marketplace_path,
                    "remoteMarketplaceName": remote}),
                CHANGE_TIMEOUT,
            )
            .await
            .map_err(|_| REFUSED)?;
            sign_in_needed = super::apps::sign_in_needed(&answer);
        }
        // From its marketplace's snapshot. Its hooks wait for the person's
        // review in the Hooks list.
        AgentKind::Muse => {
            let (_, output) = probe::run_within(
                &path,
                &["plugins", "install", &offer.shown.id, "--json"],
                &params.workspace_path,
                CHANGE_TIMEOUT,
            )
            .await?;
            if !super::muse_plugins::answer(&output)
                .is_ok_and(|answer| answer["installed"].is_object())
            {
                return Err(REFUSED.into());
            }
        }
        _ => {
            // Asked for by a person, who was told what a plugin can run.
            probe::text_within(
                &path,
                &["plugin", "install", &offer.shown.id, "--trust"],
                &params.workspace_path,
                CHANGE_TIMEOUT,
            )
            .await
            .map_err(|_| REFUSED)?;
        }
    }
    forget(params.agent);
    let shown = offer.shown.clone();
    let after = inventory(
        params.agent,
        &params.workspace_path,
        params.session_id.as_ref(),
        live,
        desktop_tools,
    )
    .await;
    let status = match lists_plugin(&after, &shown, installed_dir.as_deref()) {
        Some(true) => ExtensionActionStatus::Confirmed,
        Some(false) => ExtensionActionStatus::Unconfirmed,
        None => ExtensionActionStatus::Accepted,
    };
    // Its settings, to fill in now: Claude Code leaves them unset.
    let options = match params.agent {
        AgentKind::Claude => claude_options(&path, &params.workspace_path, &shown.id)
            .await
            .map(|(_, options)| options)
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    Ok(ApplyExtensionActionResponse {
        status,
        scope: scope.map_or("user", scope_name).into(),
        effect: ExtensionChangeEffect::Configuration,
        inventory: after,
        sign_in_needed,
        authorization_url: None,
        command_to_accept: None,
        trust_notice: None,
        options,
    })
}

/// A plugin manifest's `userConfig`, in the order it declares its settings.
#[derive(Default, Deserialize)]
struct Manifest {
    #[serde(default, rename = "userConfig")]
    user_config: IndexMap<String, Value>,
}

/// Larger than any manifest; one larger is not read.
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

fn read_json(path: &Path) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    (metadata.is_file() && metadata.len() <= MAX_MANIFEST_BYTES)
        .then(|| std::fs::read_to_string(path).ok())
        .flatten()
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// An installed Claude Code plugin's settings, as its manifest declares them,
/// with the values Claude Code keeps in `pluginConfigs` of the settings files
/// (local, then project). A sensitive value Claude Code
/// keeps apart is never read back.
async fn claude_options(
    path: &Path,
    workspace: &AgentPath,
    plugin: &str,
) -> Result<(ExtensionScope, Vec<PluginOption>), String> {
    let listed =
        probe::text_within(path, &["plugin", "list", "--json"], workspace, LIST_TIMEOUT).await?;
    let rows: Value = serde_json::from_str(listed.trim()).map_err(|_| INVALID)?;
    let row = rows
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(plugin))
        .ok_or("This plugin is not installed.")?;
    let scope = match row.get("scope").and_then(Value::as_str) {
        Some("project") => ExtensionScope::Project,
        Some("local") => ExtensionScope::Local,
        _ => ExtensionScope::User,
    };
    let manifest = row
        .get("installPath")
        .and_then(Value::as_str)
        .map(|install| PathBuf::from(install).join(".claude-plugin/plugin.json"))
        .and_then(|manifest| read_json(&manifest))
        .and_then(|text| serde_json::from_str::<Manifest>(&text).ok())
        .unwrap_or_default();
    let root = Path::new(workspace.as_str());
    let saved = [
        Some(root.join(".claude/settings.local.json")),
        Some(root.join(".claude/settings.json")),
        crate::native_history::claude::config_dir().map(|dir| dir.join("settings.json")),
    ]
    .into_iter()
    .flatten()
    .filter_map(|file| read_json(&file))
    .filter_map(|text| serde_json::from_str::<Value>(&text).ok())
    .filter_map(|settings| {
        settings
            .pointer(&format!(
                "/pluginConfigs/{}/options",
                plugin.replace('~', "~0").replace('/', "~1")
            ))
            .cloned()
    })
    .collect::<Vec<_>>();
    let options = manifest
        .user_config
        .into_iter()
        .filter(|(key, _)| plain(key, 128) && !key.contains('='))
        .map(|(key, spec)| {
            let sensitive = spec.get("sensitive") == Some(&Value::Bool(true));
            let value = (!sensitive)
                .then(|| {
                    saved
                        .iter()
                        .find_map(|options| options.get(&key).and_then(scalar))
                })
                .flatten();
            PluginOption {
                title: text(&spec, "title", 200),
                description: text(&spec, "description", 600),
                kind: match spec.get("type").and_then(Value::as_str) {
                    Some("number") => PluginOptionKind::Number,
                    Some("boolean") => PluginOptionKind::Boolean,
                    _ => PluginOptionKind::Text,
                },
                required: spec.get("required") == Some(&Value::Bool(true)),
                sensitive,
                value,
                default: spec.get("default").and_then(scalar),
                key,
            }
        })
        .collect();
    Ok((scope, options))
}

/// `agent.plugin.options`: an installed plugin's settings (Claude Code).
pub(crate) async fn options(params: ReadPluginOptionsParams) -> Result<PluginOptions, String> {
    if params.agent != AgentKind::Claude {
        return Err("This Agent's plugins take no settings here.".into());
    }
    if !plain(&params.plugin, 512) {
        return Err("Invalid plugin.".into());
    }
    let path = resolve_executable(&launch_for(params.agent).command)
        .ok_or("The Agent executable is unavailable.")?;
    let (_, options) = claude_options(&path, &params.workspace_path, &params.plugin).await?;
    Ok(PluginOptions {
        agent: params.agent,
        plugin: params.plugin,
        options,
    })
}

/// A value as the setting takes it, or why not.
fn option_value(option: &PluginOption, value: &str) -> Result<String, String> {
    let value = value.trim();
    let name = option.title.as_deref().unwrap_or(&option.key);
    if value.is_empty() || value.len() > 4096 || value.chars().any(char::is_control) {
        return Err(format!("{name}: enter one line of text."));
    }
    match option.kind {
        PluginOptionKind::Number if !value.parse::<f64>().is_ok_and(f64::is_finite) => {
            Err(format!("{name}: enter a number."))
        }
        PluginOptionKind::Boolean => match value.to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" | "1" => Ok("true".into()),
            "false" | "no" | "off" | "0" => Ok("false".into()),
            _ => Err(format!("{name}: choose on or off.")),
        },
        _ => Ok(value.to_owned()),
    }
}

/// `agent.plugin.configure`: values for an installed plugin's settings,
/// given to Claude Code as its install's `--config KEY=VALUE`, which it
/// checks against the manifest and keeps where it keeps them. Their values
/// are never logged.
pub(crate) async fn configure(params: ConfigurePluginParams) -> Result<PluginOptions, String> {
    if params.agent != AgentKind::Claude {
        return Err("This Agent's plugins take no settings here.".into());
    }
    if !plain(&params.plugin, 512) {
        return Err("Invalid plugin.".into());
    }
    if params.values.is_empty() {
        return Err("Enter a value for a setting first.".into());
    }
    let path = resolve_executable(&launch_for(params.agent).command)
        .ok_or("The Agent executable is unavailable.")?;
    let (scope, declared) = claude_options(&path, &params.workspace_path, &params.plugin).await?;
    let mut pairs = Vec::new();
    for (key, value) in &params.values {
        let option = declared
            .iter()
            .find(|option| &option.key == key)
            .ok_or("This plugin does not declare that setting.")?;
        pairs.push(format!("{key}={}", option_value(option, value)?));
    }
    let mut args = vec![
        "plugin",
        "install",
        params.plugin.as_str(),
        "--scope",
        scope_name(scope),
        "--json",
    ];
    for pair in &pairs {
        args.extend(["--config", pair.as_str()]);
    }
    let (_, output) =
        probe::run_within(&path, &args, &params.workspace_path, CHANGE_TIMEOUT).await?;
    let saved = claude_answer(&output).is_some_and(|answer| {
        answer["outcome"] == "ok" && answer.get("configApplied") == Some(&Value::Bool(true))
    });
    if !saved {
        return Err("Claude Code did not save these settings.".into());
    }
    let (_, options) = claude_options(&path, &params.workspace_path, &params.plugin).await?;
    Ok(PluginOptions {
        agent: params.agent,
        plugin: params.plugin,
        options,
    })
}

/// Adds a marketplace the person typed, or removes one the Agent lists as
/// theirs.
pub(crate) async fn change_marketplace(
    params: ChangeMarketplaceParams,
    live: Option<SessionHandle>,
    desktop_tools: crate::desktop_tools::DesktopTools,
) -> Result<ApplyExtensionActionResponse, String> {
    if params.agent == AgentKind::Antigravity {
        return Err(
            "Antigravity's plugin marketplaces are managed by Antigravity and cannot be added or removed here."
                .into(),
        );
    }
    if !catalogued(params.agent) {
        return Err("This Agent's CLI cannot change plugin marketplaces here.".into());
    }
    let path = resolve_executable(&launch_for(params.agent).command)
        .ok_or("The Agent executable is unavailable.")?;
    let workspace = &params.workspace_path;
    let before = listing(params.agent, workspace, live.as_ref(), true).await;
    let known: HashSet<String> = before
        .marketplaces
        .iter()
        .map(|market| market.name.clone())
        .collect();
    const REFUSED: &str = "The Agent did not change its marketplaces. Check its CLI for details.";
    match &params.change {
        MarketplaceChange::Add { source } => {
            if !plain(source, 2048) {
                return Err("Give a folder, an owner/repo or a Git URL.".into());
            }
            match params.agent {
                AgentKind::Codex => {
                    management::codex_request_within(
                        &path,
                        workspace,
                        live.as_ref(),
                        "marketplace/add",
                        json!({"source": source}),
                        CHANGE_TIMEOUT,
                    )
                    .await
                    .map_err(|_| REFUSED)?;
                }
                // Named here, from its source; one of that name is refused
                // by Muse Code rather than replaced.
                AgentKind::Muse => {
                    let name = muse_marketplace_name(source)
                        .ok_or("Give a folder, an owner/repo or a Git URL.")?;
                    let (_, output) = probe::run_within(
                        &path,
                        &["plugins", "marketplace", "add", &name, source, "--json"],
                        workspace,
                        CHANGE_TIMEOUT,
                    )
                    .await?;
                    if !super::muse_plugins::answer(&output)
                        .is_ok_and(|answer| answer["marketplace"].is_object())
                    {
                        return Err(REFUSED.into());
                    }
                }
                _ => {
                    probe::text_within(
                        &path,
                        &["plugin", "marketplace", "add", source],
                        workspace,
                        CHANGE_TIMEOUT,
                    )
                    .await
                    .map_err(|_| REFUSED)?;
                }
            }
        }
        MarketplaceChange::Remove { name } => {
            if !before
                .marketplaces
                .iter()
                .any(|market| market.name == *name && market.removable)
                || !plain(name, 256)
            {
                return Err("This marketplace cannot be removed here. Refresh the catalog before trying again.".into());
            }
            match params.agent {
                AgentKind::Codex => {
                    management::codex_request_within(
                        &path,
                        workspace,
                        live.as_ref(),
                        "marketplace/remove",
                        json!({"marketplaceName": name}),
                        CHANGE_TIMEOUT,
                    )
                    .await
                    .map_err(|_| REFUSED)?;
                }
                AgentKind::Muse => {
                    let (_, output) = probe::run_within(
                        &path,
                        &["plugins", "marketplace", "remove", name, "--json"],
                        workspace,
                        CHANGE_TIMEOUT,
                    )
                    .await?;
                    if !super::muse_plugins::answer(&output)
                        .is_ok_and(|answer| answer["removed"] == json!(name))
                    {
                        return Err(REFUSED.into());
                    }
                }
                _ => {
                    probe::text_within(
                        &path,
                        &["plugin", "marketplace", "remove", name],
                        workspace,
                        CHANGE_TIMEOUT,
                    )
                    .await
                    .map_err(|_| REFUSED)?;
                }
            }
        }
    }
    forget(params.agent);
    let after = listing(params.agent, workspace, live.as_ref(), true).await;
    let status = if after.status() != ExtensionReadStatus::Ready {
        ExtensionActionStatus::Accepted
    } else {
        let names: HashSet<&String> = after.marketplaces.iter().map(|m| &m.name).collect();
        let done = match &params.change {
            MarketplaceChange::Add { .. } => names.iter().any(|name| !known.contains(*name)),
            MarketplaceChange::Remove { name } => !names.contains(name),
        };
        if done {
            ExtensionActionStatus::Confirmed
        } else {
            ExtensionActionStatus::Unconfirmed
        }
    };
    Ok(ApplyExtensionActionResponse {
        status,
        scope: "user".into(),
        effect: ExtensionChangeEffect::Configuration,
        inventory: inventory(
            params.agent,
            workspace,
            params.session_id.as_ref(),
            live,
            desktop_tools,
        )
        .await,
        sign_in_needed: Vec::new(),
        authorization_url: None,
        command_to_accept: None,
        trust_notice: None,
        options: Vec::new(),
    })
}

/// Reloads a live Claude Code conversation's plugins until it has loaded
/// what its CLI lists as enabled: its settings watcher can lag the CLI's
/// change by a few seconds.
pub(crate) async fn reload(
    params: ReadAgentExtensionsParams,
    live: Option<SessionHandle>,
    desktop_tools: crate::desktop_tools::DesktopTools,
) -> Result<ApplyExtensionActionResponse, String> {
    let Some(SessionHandle::Claude(session)) = &live else {
        return Err("Only an open Claude Code conversation reloads its plugins here.".into());
    };
    let path = resolve_executable(&launch_for(AgentKind::Claude).command)
        .ok_or("The Agent executable is unavailable.")?;
    let enabled = probe::json(&path, &["plugin", "list", "--json"], &params.workspace_path)
        .await
        .ok()
        .and_then(|rows| claude_enabled(&rows));
    let mut status = ExtensionActionStatus::Accepted;
    for attempt in 0..RELOAD_ATTEMPTS {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let loaded: HashSet<String> = session.reload_plugins().await?.into_iter().collect();
        let Some(enabled) = &enabled else {
            break;
        };
        if *enabled == loaded {
            status = ExtensionActionStatus::Confirmed;
            break;
        }
        status = ExtensionActionStatus::Unconfirmed;
    }
    Ok(ApplyExtensionActionResponse {
        status,
        scope: "conversation".into(),
        effect: ExtensionChangeEffect::Conversation,
        inventory: inventory(
            params.agent,
            &params.workspace_path,
            params.session_id.as_ref(),
            live,
            desktop_tools,
        )
        .await,
        sign_in_needed: Vec::new(),
        authorization_url: None,
        command_to_accept: None,
        trust_notice: None,
        options: Vec::new(),
    })
}

/// How many reloads wait for Claude Code's settings watcher, a second apart.
const RELOAD_ATTEMPTS: usize = 6;

/// The plugins `plugin list --json` names as enabled, by id, what comes with
/// Claude Code left out as a reload leaves it out: listed from 2.1.332, so
/// counted they kept every reload unconfirmed, six reloads long.
fn claude_enabled(rows: &Value) -> Option<HashSet<String>> {
    Some(
        rows.as_array()?
            .iter()
            .filter(|row| row["enabled"] == true)
            .filter_map(|row| text(row, "id", 512))
            .filter(|id| !claude_builtin(id))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(listing: &Listing) -> Vec<(&str, bool)> {
        listing
            .plugins
            .iter()
            .map(|offer| (offer.shown.id.as_str(), offer.shown.installed))
            .collect()
    }

    #[test]
    fn muse_code_offers_what_its_marketplaces_snapshots_hold() {
        let available = json!({"available": [
            {"digest": "sha256:a", "install": {"source": "/PRIVATE/extra", "transport": "local-path"},
             "marketplace": "fixture", "name": "extra", "status": "available", "version": "1.0.0"},
            {"marketplace": "fixture", "name": "fresh", "status": "available", "version": "0.2.0"},
            {"marketplace": "fixture", "status": "available"}], "skipped": [], "warnings": []});
        let marketplaces = json!({"marketplaces": [
            {"name": "fixture", "plugin_count": 2, "source": {"kind": "local-dir", "path": "/markets/fixture"}},
            {"name": "team", "source": {"kind": "git", "url": "https://example.invalid/team.git"}}], "warnings": []});
        // A row stays `available` once installed: the installed ids say so.
        let installed = ["extra".to_owned()];
        let mut listing = muse_listing(&available, Some(&installed), Some(&marketplaces)).unwrap();
        sort(&mut listing.plugins);
        assert_eq!(
            ids(&listing),
            [("extra@fixture", true), ("fresh@fixture", false)]
        );
        assert_eq!(listing.plugins[0].shown.version.as_deref(), Some("1.0.0"));
        assert_eq!(listing.plugins[0].shown.marketplace, "fixture");
        let markets: Vec<_> = listing
            .marketplaces
            .iter()
            .map(|market| {
                (
                    market.name.as_str(),
                    market.source.as_deref(),
                    market.removable,
                    market.removal_uninstalls,
                )
            })
            .collect();
        assert_eq!(
            markets,
            [
                ("fixture", Some("/markets/fixture"), true, false),
                (
                    "team",
                    Some("https://example.invalid/team.git"),
                    true,
                    false
                )
            ]
        );
        // Not read, the installed list claims nothing; an answer of another shape is none.
        let unread = muse_listing(&available, None, None).unwrap();
        assert!(unread.plugins.iter().all(|offer| !offer.shown.installed));
        assert!(unread.marketplaces.is_empty());
        assert!(muse_listing(&json!({"plugins": []}), None, None).is_none());
    }

    #[test]
    fn muse_code_is_given_a_marketplace_name_from_the_source() {
        for (source, name) in [
            ("/home/me/markets/Team Plugins/", "team-plugins"),
            ("acme/claude-plugins", "claude-plugins"),
            ("https://github.com/acme/Some.Market.git", "some.market"),
            ("git@example.invalid:acme/market_1.git", "market_1"),
            ("--weird--", "weird"),
        ] {
            assert_eq!(
                muse_marketplace_name(source).as_deref(),
                Some(name),
                "{source}"
            );
        }
        assert_eq!(muse_marketplace_name("///"), None);
        assert_eq!(muse_marketplace_name(&"x".repeat(80)), None);
    }

    /// Claude Code 2.1.284's answer to installing a command-sourced plugin
    /// with `--json` and without a TTY, as measured
    /// (a local measurement): the command shown for a
    /// person, then the JSON line.
    const REFUSED_ANSWER: &str = concat!(
        "\"cmd-probe\" is installed by running a command from marketplace \"probe-market\" on this machine:\n",
        "  sh /tmp/probe/make.sh\n",
        "  (mode \"copy\": its output directory is copied into the plugin cache)\n",
        "Not an interactive terminal, so the command was only displayed, not accepted.\n",
        r#"{"command":"install","outcome":"failed","plugin":"cmd-probe@probe-market","scope":"user","message":"...","failureCode":"command_source_refused","shownCommand":{"kind":"command_source","pluginId":"cmd-probe@probe-market","command":"sh /tmp/probe/make.sh","mode":"copy","catalogRevision":"sha256:041b","sha256":"3A379CA236E659BC26BB76FF9FE578E1A02117ADB2D544508DAB39AB5DE9C2E7"}}"#,
        "\n"
    );

    #[test]
    fn a_command_an_install_runs_is_shown_whole_to_be_accepted() {
        let answer = claude_answer(REFUSED_ANSWER).unwrap();
        assert_eq!(answer["outcome"], "failed");
        let command = command_to_accept(&answer).unwrap();
        assert_eq!(
            command,
            PluginInstallCommand {
                command: "sh /tmp/probe/make.sh".into(),
                sha256: "3a379ca236e659bc26bb76ff9fe578e1a02117adb2d544508dab39ab5de9c2e7".into(),
                kind: PluginCommandKind::Install,
                archive_url: None,
                changed: false,
            }
        );
        // Accepted, but another command than the one shown now.
        let mut changed = answer.clone();
        changed["shownCommand"]["acceptCommandMatched"] = json!(false);
        assert!(command_to_accept(&changed).unwrap().changed);
        // A command that cannot be shown whole is not offered.
        let mut long = answer.clone();
        long["shownCommand"]["command"] = json!("x".repeat(MAX_COMMAND + 1));
        assert!(command_to_accept(&long).is_none());
        let mut bad = answer;
        bad["shownCommand"]["sha256"] = json!("not a digest");
        assert!(command_to_accept(&bad).is_none());
        assert!(claude_answer("no JSON at all").is_none());
    }

    #[test]
    fn a_catalog_says_which_plugins_run_a_command_and_which_cannot_install() {
        let listing = claude_listing(
            &json!({"installed": [], "available": [
                {"pluginId": "cmd@m", "name": "cmd", "marketplaceName": "m",
                    "source": {"source": "command", "command": "sh ./make.sh"}},
                {"pluginId": "odd@m", "name": "odd", "marketplaceName": "m",
                    "source": {"source": "unsupported", "error": "too long"}},
                {"pluginId": "plain@m", "name": "plain", "marketplaceName": "m", "source": "./plain"}
            ]}),
            None,
        )
        .unwrap();
        let shown = |id: &str| {
            listing
                .plugins
                .iter()
                .find(|offer| offer.shown.id == id)
                .unwrap()
                .shown
                .clone()
        };
        assert_eq!(shown("cmd@m").runs_command.as_deref(), Some("sh ./make.sh"));
        assert_eq!(shown("odd@m").unavailable.as_deref(), Some("unsupported"));
        assert_eq!(shown("plain@m").runs_command, None);
        assert_eq!(shown("plain@m").unavailable, None);
    }

    #[test]
    fn a_setting_is_given_as_the_manifest_declares_it() {
        let option = |kind| PluginOption {
            key: "retries".into(),
            title: Some("Retries".into()),
            description: None,
            kind,
            required: false,
            sensitive: false,
            value: None,
            default: None,
        };
        assert_eq!(
            option_value(&option(PluginOptionKind::Number), " 3 ").unwrap(),
            "3"
        );
        assert_eq!(
            option_value(&option(PluginOptionKind::Number), "zero").unwrap_err(),
            "Retries: enter a number."
        );
        assert_eq!(
            option_value(&option(PluginOptionKind::Boolean), "Yes").unwrap(),
            "true"
        );
        assert!(option_value(&option(PluginOptionKind::Boolean), "maybe").is_err());
        assert!(option_value(&option(PluginOptionKind::Text), "two\nlines").is_err());
        assert!(option_value(&option(PluginOptionKind::Text), "  ").is_err());
    }

    /// Claude Code 2.1.283's answers, as measured.
    #[test]
    fn claude_codes_catalog_merges_installed_and_available() {
        let plugins = json!({
        "installed": [{"id": "hello-probe@probe-market", "version": "0.1.0", "scope": "user",
            "enabled": true, "installPath": "/x"}],
        "available": [
            {"pluginId": "zeta@official", "name": "zeta", "description": "Z tools",
             "marketplaceName": "official", "installCount": 12},
            {"pluginId": "alpha@official", "name": "alpha", "description": "A tools",
             "marketplaceName": "official", "version": "1.2.0", "installCount": 3327},
            {"pluginId": "hello-probe@probe-market", "name": "hello-probe",
             "marketplaceName": "probe-market"}
        ]});
        let markets = json!([
            {"name": "official", "source": "github", "repo": "anthropics/claude-plugins-official",
             "installLocation": "/m"},
            {"name": "probe-market", "source": "directory", "path": "/tmp/market"}
        ]);
        let mut listing = claude_listing(&plugins, Some(&markets)).unwrap();
        sort(&mut listing.plugins);
        assert_eq!(
            ids(&listing),
            [
                ("hello-probe@probe-market", true),
                ("alpha@official", false),
                ("zeta@official", false)
            ]
        );
        assert_eq!(listing.plugins[0].shown.name, "hello-probe");
        assert_eq!(listing.plugins[1].shown.install_count, Some(3327));
        assert_eq!(
            listing.marketplaces[0].source.as_deref(),
            Some("anthropics/claude-plugins-official")
        );
        assert!(listing.marketplaces.iter().all(|m| m.removable));
    }

    /// One plugin installed from a local marketplace, as 2.1.329 and 2.1.332
    /// list it offline, and the three that come with 2.1.332,
    /// which 2.1.329 does not list.
    fn installed_hello() -> Value {
        json!({"id": "hello@probe-market", "version": "1.2.3", "scope": "user", "enabled": true,
            "installPath": "/h/.claude/plugins/cache/probe-market/hello/1.2.3",
            "readFromFolder": "/m/plugins/hello", "folderVersion": "1.2.3",
            "installedAt": "2026-11-29T15:00:48.874Z", "lastUpdated": "2026-11-29T15:00:48.874Z",
            "projectEnabled": false})
    }

    fn claude_codes_own() -> [Value; 3] {
        [
            json!({"id": "cc-plugin-agents-md@builtin", "version": "unknown", "scope": "user",
                "enabled": true, "hasUserConfig": true}),
            json!({"id": "cc-plugin-plugin-authoring@builtin", "version": "unknown",
                "scope": "user", "enabled": true}),
            json!({"id": "cc-plugin-privacy@builtin", "version": "unknown", "scope": "user",
                "enabled": false}),
        ]
    }

    #[test]
    fn the_directory_lists_what_marketplaces_offer_and_not_what_comes_with_claude_code() {
        let older = json!({"installed": [installed_hello()], "available": []});
        let mut installed = vec![installed_hello()];
        installed.extend(claude_codes_own());
        let newer = json!({"installed": installed, "available": []});
        for answer in [older, newer] {
            let listing = claude_listing(&answer, Some(&json!([]))).unwrap();
            assert_eq!(ids(&listing), [("hello@probe-market", true)], "{answer}");
        }
        assert!(claude_builtin("cc-plugin-privacy@builtin"));
        assert!(!claude_builtin("hello@probe-market"));
        assert!(!claude_builtin("builtin@probe-market"));
        assert!(!claude_builtin("builtin"));
    }

    #[test]
    fn a_reload_is_confirmed_against_the_plugins_it_can_report() {
        let disabled = json!({"id": "off@probe-market", "scope": "user", "enabled": false});
        let older = json!([installed_hello(), disabled]);
        let mut rows = vec![installed_hello(), disabled];
        rows.extend(claude_codes_own());
        let newer = Value::Array(rows);
        for listed in [older, newer] {
            assert_eq!(
                claude_enabled(&listed),
                Some(HashSet::from(["hello@probe-market".to_owned()])),
                "{listed}"
            );
        }
        assert_eq!(claude_enabled(&json!({"installed": []})), None);
    }

    /// Codex 0.157.1's app-server answers: the remote catalog and a local
    /// marketplace, one plugin in both.
    #[test]
    fn codex_catalog_shows_the_interface_and_knows_how_to_install() {
        let remote = json!({"featuredPluginIds": ["gmail@openai-curated-remote"], "marketplaces": [
        {"name": "openai-curated-remote", "interface": {"displayName": "OpenAI Curated Remote"},
         "plugins": [
            {"id": "gmail@openai-curated-remote", "name": "gmail", "installed": false,
             "enabled": false, "installPolicy": "AVAILABLE", "authPolicy": "ON_INSTALL",
             "availability": "AVAILABLE", "source": {"type": "remote"},
             "interface": {"displayName": "Gmail", "shortDescription": "Read and manage Gmail",
               "category": "Communication", "developerName": "OpenAI", "capabilities": [],
               "screenshotUrls": [], "screenshots": []}},
            {"id": "blocked@openai-curated-remote", "name": "blocked", "installed": false,
             "enabled": false, "installPolicy": "AVAILABLE", "authPolicy": "ON_USE",
             "availability": "DISABLED_BY_ADMIN", "source": {"type": "remote"}}
         ]}]});
        let local = json!({"featuredPluginIds": [], "marketplaces": [
            {"name": "probe-market", "path": "/m/.agents/plugins/marketplace.json", "plugins": [
                {"id": "hello-probe@probe-market", "name": "hello-probe", "installed": true,
                 "enabled": true, "installPolicy": "AVAILABLE", "authPolicy": "ON_INSTALL",
                 "source": {"type": "local", "path": "/m/hello-probe"}, "localVersion": "0.1.0"}]}]});
        let configured = HashSet::from(["probe-market".to_owned()]);
        let mut listing = codex_listing(&[&remote, &local], &configured).unwrap();
        sort(&mut listing.plugins);
        assert_eq!(
            ids(&listing),
            [
                ("hello-probe@probe-market", true),
                ("gmail@openai-curated-remote", false),
                ("blocked@openai-curated-remote", false)
            ]
        );
        let gmail = &listing.plugins[1];
        assert_eq!(gmail.shown.name, "Gmail");
        assert!(gmail.shown.featured);
        assert_eq!(gmail.shown.category.as_deref(), Some("Communication"));
        assert_eq!(
            gmail.codex,
            Some(("gmail".into(), None, Some("openai-curated-remote".into())))
        );
        assert_eq!(
            listing.plugins[0].codex,
            Some((
                "hello-probe".into(),
                Some("/m/.agents/plugins/marketplace.json".into()),
                None
            ))
        );
        assert_eq!(listing.plugins[0].shown.version.as_deref(), Some("0.1.0"));
        assert_eq!(
            listing.plugins[2].shown.unavailable.as_deref(),
            Some("disabled_by_admin")
        );
        // Only the marketplace the user added is theirs to remove.
        let removable: Vec<_> = listing
            .marketplaces
            .iter()
            .map(|m| (m.name.as_str(), m.removable))
            .collect();
        assert_eq!(
            removable,
            [("openai-curated-remote", false), ("probe-market", true)]
        );
        assert_eq!(
            listing.marketplaces[0].display_name.as_deref(),
            Some("OpenAI Curated Remote")
        );
    }

    /// Grok Build 1.0.41's answers.
    #[test]
    fn grok_catalog_says_what_a_plugin_brings() {
        let plugins = json!([
            {"status": "installed", "name": "hello-probe", "repo_key": "hello-probe-7643b57c",
             "version": "0.1.0", "path": "/p", "source": "/m/hello-probe", "marketplace": "market"},
            {"status": "available", "name": "vercel", "version": null,
             "description": "Vercel deployment platform integration.", "marketplace": "xAI Official",
             "skill_count": 3, "has_hooks": true, "has_agents": false, "has_mcp": true}
        ]);
        let markets = json!([
            {"name": "xAI Official", "kind": "git",
             "source": {"url": "https://github.com/xai-org/plugin-marketplace.git", "branch": null}},
            {"name": "market", "kind": "local", "source": {"path": "/m"}}
        ]);
        let listing = grok_listing(&plugins, Some(&markets)).unwrap();
        assert_eq!(
            ids(&listing),
            [("hello-probe@market", true), ("vercel@xAI Official", false)]
        );
        assert_eq!(
            listing.plugins[1].shown.components,
            ["hooks", "mcp", "skills"]
        );
        assert_eq!(listing.plugins[1].shown.version, None);
        assert!(listing.marketplaces.iter().all(|m| m.removal_uninstalls));
        assert_eq!(
            listing.marketplaces[0].source.as_deref(),
            Some("https://github.com/xai-org/plugin-marketplace.git")
        );
    }

    #[test]
    fn a_search_matches_every_word_and_is_cut_short() {
        let plugins = json!({"installed": [], "available": (0..120).map(|n| json!({
            "pluginId": format!("tool-{n}@official"), "name": format!("tool-{n}"),
            "marketplaceName": if n % 2 == 0 { "official" } else { "other" },
            "description": if n == 7 { "Deploy to Vercel" } else { "Something else" }
        })).collect::<Vec<_>>()});
        let listing = claude_listing(&plugins, None).unwrap();
        let root = tempfile::tempdir().unwrap();
        let mut params = ReadPluginCatalogParams {
            agent: AgentKind::Claude,
            workspace_path: AgentPath::new(root.path().to_str().unwrap()).unwrap(),
            session_id: None,
            query: None,
            marketplace: None,
            limit: None,
            refresh: false,
        };
        let (shown, total) = search(&listing, &params);
        assert_eq!((shown.len(), total), (50, 120));
        params.query = Some("  VERCEL deploy ".into());
        let (shown, total) = search(&listing, &params);
        assert_eq!(total, 1);
        assert_eq!(shown[0].id, "tool-7@official");
        params.query = Some("vercel nothing".into());
        assert_eq!(search(&listing, &params).1, 0);
        params.query = None;
        params.marketplace = Some("other".into());
        params.limit = Some(1000);
        let (shown, total) = search(&listing, &params);
        assert_eq!((shown.len(), total), (60, 60));
    }

    #[test]
    fn nothing_given_becomes_an_option_of_the_cli() {
        assert!(!plain("--help", 512));
        assert!(!plain("a\nb", 512));
        assert!(!plain("   ", 512));
        assert!(plain("vercel@xAI Official", 512));
        assert!(plain("/mnt/c/Users/Ada Lovelace/market", 2048));
        assert!(valid_plugin_folder(false, "/tmp/sample-plugin"));
        assert!(!valid_plugin_folder(false, "sample-plugin"));
        assert!(!valid_plugin_folder(false, "--help"));
        assert!(valid_plugin_folder(
            true,
            r"C:\synchord-build\sample-plugin"
        ));
        assert!(!valid_plugin_folder(true, "sample-plugin"));
        assert!(!valid_plugin_folder(true, "C:relative"));
        assert!(!valid_plugin_folder(true, "C:\\bad\npath"));
    }
}
