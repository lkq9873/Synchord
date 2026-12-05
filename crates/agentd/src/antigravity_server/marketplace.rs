//! Antigravity's native plugin marketplace and `agy plugin import` bridge.
//!
//! `language_server` natively provides the full marketplace catalog,
//! featured list, install, upgrade (in-place reinstall via
//! `InstallCustomization`), and delete (`DeletePlugin`), plus the verbatim
//! `third-party-tools-disclaimer-text` and `agy-plugin-marketplaces` Mendel
//! flags (measured on 2.34.0). `agy plugin import <claude|gemini>` stages
//! plugins from Claude Code or Gemini CLI into the shared
//! `~/.gemini/config/plugins/` directory that `language_server` immediately
//! lists via `GetAllPlugins` (measured on `agy` 1.5.12).

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde_json::{Value, json};
use synchord_protocol::{AgentPath, CatalogPlugin, PluginMarketplace};
use tokio::io::AsyncReadExt;

use super::{policy, shared};
use crate::{agent_registry::resolve_executable, process_tree::ProcessTree};

const MARKETPLACE_TIMEOUT: Duration = Duration::from_secs(90);
const IMPORT_TIMEOUT: Duration = Duration::from_secs(60);
const IMPORT_OUTPUT_LIMIT: usize = 512 * 1024;
const MAX_SEARCH_PAGES: usize = 20;
const PRIVACY_POLICY_URL: &str = "https://policies.google.com/privacy";

/// Exact third-party disclaimer text served by `language_server`'s
/// `third-party-tools-disclaimer-text` Mendel flag and rendered by both
/// Antigravity Desktop and `agy` CLI (`ThirdPartyToolsNotice`).
const DEFAULT_THIRD_PARTY_DISCLAIMER: &str = "Google does not control the availability or functionality of third party developer tools. Your data from third party developer tools connected to your Antigravity instance may be shared with Google. Google will protect any such data in accordance with the Google Privacy Policy, found here: https://policies.google.com/privacy";

const OFFICIAL_MARKETPLACE: &str = "antigravity-plugins-official";
const PARTNERS_MARKETPLACE: &str = "antigravity-plugins-partners";

/// Parsed catalog returned by `language_server`.
pub(crate) struct CatalogListing {
    pub(crate) marketplaces: Vec<PluginMarketplace>,
    pub(crate) plugins: Vec<CatalogPlugin>,
    pub(crate) trust_notice: Option<String>,
    pub(crate) detail: Option<String>,
}

/// Outcome of `InstallCustomization`.
pub(crate) struct InstallOutcome {
    pub(crate) install_dir: Option<String>,
}

/// Outcome of upgrading an installed marketplace plugin.
pub(crate) struct UpgradeOutcome {
    /// True when read-back `GetAllPlugins` confirmed the plugin is installed
    /// at the catalog's latest version (or present when the catalog reports no
    /// version).
    pub(crate) verified_version: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DisclaimerConfig {
    default_text: Option<String>,
    marketplace_text: Option<String>,
    catalogs: HashMap<String, String>,
}

impl Default for DisclaimerConfig {
    fn default() -> Self {
        let mut catalogs = HashMap::new();
        catalogs.insert(OFFICIAL_MARKETPLACE.to_owned(), String::new());
        Self {
            default_text: Some(DEFAULT_THIRD_PARTY_DISCLAIMER.to_owned()),
            marketplace_text: Some(DEFAULT_THIRD_PARTY_DISCLAIMER.to_owned()),
            catalogs,
        }
    }
}

impl DisclaimerConfig {
    fn render(raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(trimmed.replace("{privacyPolicyLink}", PRIVACY_POLICY_URL))
    }

    fn from_mendel(flags: Option<&Value>) -> Self {
        let Some(experiments) = flags.and_then(|v| v.pointer("/experimentConfig/experiments"))
        else {
            return Self::default();
        };
        let raw_json = experiments
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["keyString"] == "third-party-tools-disclaimer-text")
            .and_then(|entry| entry["string"].as_str().or_else(|| entry["json"].as_str()));
        let Some(raw_json) = raw_json else {
            return Self::default();
        };
        let Ok(parsed) = serde_json::from_str::<Value>(raw_json) else {
            return Self::default();
        };
        let Some(obj) = parsed.as_object() else {
            return Self::default();
        };
        let mut catalogs = HashMap::new();
        if let Some(map) = obj.get("catalogs").and_then(Value::as_object) {
            for (k, v) in map {
                if let Some(s) = v.as_str() {
                    catalogs.insert(k.clone(), s.to_owned());
                }
            }
        }
        Self {
            default_text: obj
                .get("default")
                .and_then(Value::as_str)
                .and_then(Self::render),
            marketplace_text: obj
                .get("marketplace")
                .and_then(Value::as_str)
                .and_then(Self::render),
            catalogs,
        }
    }

    /// Mirrors Antigravity's `LWc`/`PWc` and `agy`'s
    /// `ThirdPartyToolsNotice.PluginText`: exact plugin ID override, then
    /// marketplace catalog override (an empty string explicitly suppresses the
    /// third-party notice, as for `antigravity-plugins-official`), then
    /// `default`.
    fn for_plugin(&self, id: &str, marketplace: &str) -> Option<String> {
        if let Some(specific) = self.catalogs.get(id) {
            return Self::render(specific);
        }
        if let Some(by_market) = self.catalogs.get(marketplace) {
            return Self::render(by_market);
        }
        self.default_text.clone()
    }
}

fn marketplace_sources_from_mendel(flags: Option<&Value>) -> HashMap<String, String> {
    let mut sources = HashMap::new();
    sources.insert(
        OFFICIAL_MARKETPLACE.to_owned(),
        "https://www.gstatic.com/antigravity/plugins/marketplace.json".to_owned(),
    );
    sources.insert(
        PARTNERS_MARKETPLACE.to_owned(),
        "https://www.gstatic.com/antigravity/plugins-partners/marketplace.json".to_owned(),
    );
    let Some(experiments) = flags
        .and_then(|v| v.pointer("/experimentConfig/experiments"))
        .and_then(Value::as_array)
    else {
        return sources;
    };
    let raw = experiments
        .iter()
        .find(|entry| entry["keyString"] == "agy-plugin-marketplaces")
        .and_then(|entry| entry["json"].as_str().or_else(|| entry["string"].as_str()));
    let Some(entries) = raw.and_then(|text| serde_json::from_str::<Vec<String>>(text).ok()) else {
        return sources;
    };
    for entry in entries {
        if let Some((name, url)) = entry.split_once('=') {
            let (name, url) = (name.trim(), url.trim());
            if !name.is_empty() && url.starts_with("https://") {
                sources.insert(name.to_owned(), url.to_owned());
            }
        }
    }
    sources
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

fn https_url(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.len() > 2048 || raw.chars().any(char::is_control) {
        return None;
    }
    let parsed = reqwest::Url::parse(raw).ok()?;
    (parsed.scheme() == "https" && parsed.host_str().is_some()).then(|| raw.to_owned())
}

/// Source caution matching Antigravity's `eVb`/`gVb` for plugins whose depot
/// path lies under `prototypes/`, `experimental/`, or `third_party/`.
fn depot_caution(customization: &Value) -> Option<String> {
    let path = customization
        .pointer("/source/google3/depotPath")
        .and_then(Value::as_str)?;
    let trimmed = path
        .trim_start_matches("//depot/")
        .trim_start_matches("/depot/")
        .trim_start_matches('/')
        .trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('/').collect();
    let first = if parts.first() == Some(&"google3") {
        parts.get(1).copied().unwrap_or_default()
    } else {
        parts.first().copied().unwrap_or_default()
    };
    let mut folders: Vec<String> = Vec::new();
    if first == "prototypes" {
        folders.push("prototypes/".to_owned());
    }
    if parts.contains(&"experimental") {
        folders.push("experimental/".to_owned());
    } else if let Some(prefix) = parts.windows(2).find_map(|pair| {
        matches!(pair[0], "config" | "configs" | "company")
            .then_some(pair[1] == "users")
            .and_then(|ok| ok.then(|| format!("{}/users/", pair[0])))
    }) {
        folders.push(prefix);
    }
    if first == "third_party" {
        folders.push("third_party/".to_owned());
    }
    if folders.is_empty() {
        return None;
    }
    let joined = match folders.as_slice() {
        [single] => single.clone(),
        [head @ .., last] => format!("{} and {last}", head.join(", ")),
        [] => unreachable!(),
    };
    Some(format!(
        "This plugin's source is in {joined}, which can have looser review standards than standard Google code. Review its contents before installing."
    ))
}

fn plugin_directory(path: &str) -> Option<String> {
    let path = policy::uri_path(path).unwrap_or_else(|| path.to_owned());
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty() && !matches!(*name, "." | "..") && !name.ends_with(':'))
        .map(str::to_owned)
}

fn installed_lookup(plugins: Option<&Value>) -> (HashSet<String>, HashSet<String>) {
    let mut catalog_ids = HashSet::new();
    let mut dirs = HashSet::new();
    for row in plugins
        .and_then(|v| v.get("plugins"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(id) = row
            .pointer("/installedFrom/id")
            .or_else(|| row.pointer("/userConfig/installedFrom/id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            catalog_ids.insert(id.to_owned());
        }
        if let Some(dir) = row
            .get("path")
            .and_then(Value::as_str)
            .and_then(plugin_directory)
        {
            dirs.insert(dir);
        }
    }
    (catalog_ids, dirs)
}

fn marketplace_display_name(name: &str) -> Option<String> {
    match name {
        OFFICIAL_MARKETPLACE => Some("Official".to_owned()),
        PARTNERS_MARKETPLACE => Some("Partners".to_owned()),
        _ => None,
    }
}

pub(crate) fn valid_catalog_id(id: &str) -> bool {
    !id.trim().is_empty()
        && id.len() <= 512
        && !id.starts_with('-')
        && !id.chars().any(char::is_control)
        && !id.contains("..")
        && !id.contains('\\')
        && id.split('/').count() >= 2
        && id.split('/').all(|seg| !seg.is_empty() && seg != ".")
}

fn parse_catalog(
    customizations: &[Value],
    groups: &[Value],
    featured: Option<&Value>,
    installed: Option<&Value>,
    flags: Option<&Value>,
) -> CatalogListing {
    let disclaimer = DisclaimerConfig::from_mendel(flags);
    let market_sources = marketplace_sources_from_mendel(flags);
    let (installed_ids, installed_dirs) = installed_lookup(installed);

    let mut category_by_id: HashMap<String, String> = HashMap::new();
    for group in groups {
        let Some(display) = text(group, "displayName", 128) else {
            continue;
        };
        for member in group
            .get("memberIds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            category_by_id
                .entry(member.to_owned())
                .or_insert_with(|| display.clone());
        }
    }

    let featured_ids: HashSet<String> = featured
        .and_then(|v| v.get("featured"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|row| {
            row.get("memberIds")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
        })
        .map(str::to_owned)
        .collect();

    let mut marketplaces: Vec<PluginMarketplace> = Vec::new();
    let mut seen_markets: HashSet<String> = HashSet::new();
    let mut plugins: Vec<CatalogPlugin> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();

    for row in customizations {
        // Keep plugin entries (the catalog's `plugin` oneof; omit bare skills
        // or malformed rows).
        if row.get("plugin").is_none() {
            continue;
        }
        let (Some(id), Some(marketplace)) = (text(row, "id", 512), text(row, "marketplace", 256))
        else {
            continue;
        };
        if !valid_catalog_id(&id) || !seen_ids.insert(id.clone()) {
            continue;
        }
        if seen_markets.insert(marketplace.clone()) {
            marketplaces.push(PluginMarketplace {
                display_name: marketplace_display_name(&marketplace),
                source: market_sources.get(&marketplace).cloned(),
                removable: false,
                removal_uninstalls: false,
                name: marketplace.clone(),
            });
        }
        let short_name = id.rsplit('/').next().unwrap_or(&id).to_owned();
        let display_name = text(row, "displayName", 256).unwrap_or_else(|| short_name.clone());
        let installed = installed_ids.contains(&id) || installed_dirs.contains(&short_name);

        let mut notices: Vec<String> = Vec::new();
        if let Some(notice) = disclaimer.for_plugin(&id, &marketplace) {
            notices.push(notice);
        }
        if let Some(caution) = depot_caution(row) {
            notices.push(caution);
        }
        let trust_notice = (!notices.is_empty()).then(|| notices.join("\n\n"));

        let repository = https_url(row.get("repository").and_then(Value::as_str))
            .or_else(|| https_url(row.get("homepage").and_then(Value::as_str)))
            .or_else(|| https_url(row.pointer("/author/url").and_then(Value::as_str)));

        plugins.push(CatalogPlugin {
            id: id.clone(),
            name: display_name,
            marketplace,
            version: text(row, "version", 64),
            description: text(row, "description", 400),
            category: category_by_id.get(&id).cloned(),
            developer: row
                .get("author")
                .and_then(|author| text(author, "name", 128)),
            installed,
            featured: featured_ids.contains(&id),
            components: Vec::new(),
            install_count: None,
            unavailable: None,
            runs_command: None,
            trust_notice,
            repository,
        });
    }

    CatalogListing {
        marketplaces,
        plugins,
        trust_notice: disclaimer.marketplace_text,
        detail: None,
    }
}

/// Fetches Antigravity's native marketplace catalog, featured list, installed
/// plugins, and Mendel third-party disclaimer text directly from
/// `language_server`.
pub(crate) async fn catalog(workspace: &AgentPath) -> Result<CatalogListing, String> {
    let client = shared().client().await?;
    let folder = policy::file_uri(workspace.as_str())?;
    let scoped = json!({"workspaceUris": [folder]});
    let empty = json!({});

    let search_req = json!({"query": "", "groupId": "", "pageToken": ""});
    let (first_page, featured, installed, flags) = tokio::join!(
        client.call_with_timeout("SearchMarketplace", &search_req, MARKETPLACE_TIMEOUT),
        client.call_with_timeout("GetMarketplaceFeatured", &empty, MARKETPLACE_TIMEOUT),
        client.call("GetAllPlugins", &scoped),
        client.call("GetMendelFlags", &empty),
    );

    let first_page = first_page?;
    let mut customizations = first_page
        .get("customizations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let groups = first_page
        .get("groups")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut page_token = first_page
        .get("nextPageToken")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned);
    let mut pages = 1usize;
    while let Some(token) = page_token.take() {
        if pages >= MAX_SEARCH_PAGES {
            break;
        }
        pages += 1;
        let next = client
            .call_with_timeout(
                "SearchMarketplace",
                &json!({"query": "", "groupId": "", "pageToken": token}),
                MARKETPLACE_TIMEOUT,
            )
            .await?;
        if let Some(more) = next.get("customizations").and_then(Value::as_array) {
            customizations.extend(more.iter().cloned());
        }
        page_token = next
            .get("nextPageToken")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned);
    }

    Ok(parse_catalog(
        &customizations,
        &groups,
        featured.as_ref().ok(),
        installed.as_ref().ok(),
        flags.as_ref().ok(),
    ))
}

/// Installs a catalog plugin via `language_server`'s `InstallCustomization`.
pub(crate) async fn install(catalog_id: &str) -> Result<InstallOutcome, String> {
    if !valid_catalog_id(catalog_id) {
        return Err("Invalid Antigravity marketplace plugin identifier.".into());
    }
    let answer = shared()
        .client()
        .await?
        .call_with_timeout(
            "InstallCustomization",
            &json!({"id": catalog_id}),
            MARKETPLACE_TIMEOUT,
        )
        .await?;
    if answer["success"] != true {
        return Err(answer["message"]
            .as_str()
            .filter(|msg| !msg.trim().is_empty())
            .unwrap_or("Antigravity did not install the marketplace plugin.")
            .to_owned());
    }
    let install_dir = text(&answer, "installDir", 256);
    Ok(InstallOutcome { install_dir })
}

/// Upgrades (refreshes) a marketplace-installed plugin by re-running
/// `InstallCustomization` and verifying read-back through `GetAllPlugins`.
pub(crate) async fn upgrade(
    plugin_name: &str,
    catalog_id: &str,
    workspace: &AgentPath,
) -> Result<UpgradeOutcome, String> {
    if !valid_catalog_id(catalog_id) {
        return Err("Invalid Antigravity marketplace plugin identifier.".into());
    }
    let client = shared().client().await?;
    // Query the catalog entry first to know the target version (best-effort;
    // do not download the preview archive).
    let expected_version = client
        .call_with_timeout(
            "GetMarketplaceCustomization",
            &json!({"id": catalog_id, "includePreview": false}),
            MARKETPLACE_TIMEOUT,
        )
        .await
        .ok()
        .and_then(|detail| {
            detail
                .get("customization")
                .and_then(|c| text(c, "version", 64))
        });

    let outcome = install(catalog_id).await?;
    let expected_dir = outcome.install_dir.as_deref().unwrap_or(plugin_name);

    let folder = policy::file_uri(workspace.as_str())?;
    let listed = client
        .call("GetAllPlugins", &json!({"workspaceUris": [folder]}))
        .await?;
    let found = listed
        .get("plugins")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|row| {
            row.pointer("/installedFrom/id")
                .or_else(|| row.pointer("/userConfig/installedFrom/id"))
                .and_then(Value::as_str)
                == Some(catalog_id)
                || row
                    .get("path")
                    .and_then(Value::as_str)
                    .and_then(plugin_directory)
                    .as_deref()
                    == Some(expected_dir)
        });
    let Some(found) = found else {
        return Err("Antigravity upgraded the plugin, but it was not listed on read-back.".into());
    };
    let read_version = text(found, "version", 64).or_else(|| {
        found
            .pointer("/installedFrom/version")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    });
    let verified_version = match (&expected_version, &read_version) {
        (Some(expected), Some(actual)) => expected == actual,
        (None, _) => true,
        (Some(_), None) => false,
    };
    Ok(UpgradeOutcome { verified_version })
}

/// Resolves the `agy` CLI binary used for `agy plugin import`.
fn resolve_agy_cli() -> Option<PathBuf> {
    if let Ok(override_path) = std::env::var("SYNCHORD_AGY_BIN") {
        let trimmed = override_path.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    if let Some(found) = resolve_executable(std::ffi::OsStr::new("agy")) {
        return Some(found);
    }
    #[cfg(not(windows))]
    {
        if let Ok(home) = std::env::var("HOME") {
            let candidate = Path::new(&home).join(".local/bin/agy");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Import sources Antigravity supports on this host (`agy plugin import`).
pub(crate) fn import_sources() -> Vec<String> {
    if resolve_agy_cli().is_some() {
        vec!["claude".to_owned(), "gemini".to_owned()]
    } else {
        Vec::new()
    }
}

/// Runs `agy plugin import <source>` (`"claude"` or `"gemini"`) into
/// `~/.gemini/config/plugins/`. Caller performs before/after read-back
/// verification via `GetAllPlugins`.
pub(crate) async fn import_plugins(source: &str, workspace: &AgentPath) -> Result<(), String> {
    if !matches!(source, "claude" | "gemini") {
        return Err("Antigravity imports plugins only from \"claude\" or \"gemini\".".into());
    }
    let agy = resolve_agy_cli().ok_or(
        "The Antigravity CLI (agy) is unavailable on this host, so plugins cannot be imported.",
    )?;
    let mut cmd = tokio::process::Command::new(&agy);
    cmd.args(["plugin", "import", source])
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if Path::new(workspace.as_str()).is_dir() {
        cmd.current_dir(workspace.as_str());
    }
    let mut child = ProcessTree::spawn(&mut cmd)
        .map_err(|_| "Could not start `agy plugin import`.".to_owned())?;
    let stdout = child
        .stdout()
        .ok_or("Missing stdout from `agy plugin import`.")?;
    let stderr = child
        .stderr()
        .ok_or("Missing stderr from `agy plugin import`.")?;

    let status = tokio::time::timeout(IMPORT_TIMEOUT, async {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut out_reader = stdout.take(IMPORT_OUTPUT_LIMIT as u64);
        let mut err_reader = stderr.take(IMPORT_OUTPUT_LIMIT as u64);
        let (o_res, e_res) = tokio::join!(
            out_reader.read_to_end(&mut out),
            err_reader.read_to_end(&mut err),
        );
        o_res.map_err(|_| "Could not read `agy plugin import` output.")?;
        e_res.map_err(|_| "Could not read `agy plugin import` output.")?;
        child
            .wait()
            .await
            .map_err(|_| "`agy plugin import` exited unexpectedly.")
    })
    .await
    .map_err(|_| "`agy plugin import` timed out.")??;

    if !status.success() {
        return Err(format!(
            "Antigravity CLI did not import plugins from {source}. Check `agy plugin import {source}` for details."
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mendel_disclaimer_and_differentiates_official_from_partner() {
        let flags = json!({
            "experimentConfig": {
                "experiments": [
                    {
                        "keyString": "third-party-tools-disclaimer-text",
                        "string": "{\"default\":\"Third party notice: {privacyPolicyLink}\",\"marketplace\":\"Market notice: {privacyPolicyLink}\",\"catalogs\":{\"antigravity-plugins-official\":\"\"}}"
                    },
                    {
                        "keyString": "agy-plugin-marketplaces",
                        "json": "[\"antigravity-plugins-official=https://www.gstatic.com/antigravity/plugins/marketplace.json\",\"antigravity-plugins-partners=https://www.gstatic.com/antigravity/plugins-partners/marketplace.json\"]"
                    }
                ]
            }
        });
        let customizations = vec![
            json!({
                "marketplace": "antigravity-plugins-official",
                "id": "antigravity-plugins-official/plugin/gdocs",
                "displayName": "Google Docs",
                "description": "Read and edit docs.",
                "version": "0.0.9",
                "plugin": {}
            }),
            json!({
                "marketplace": "antigravity-plugins-partners",
                "id": "antigravity-plugins-partners/plugin/figma",
                "displayName": "Figma",
                "description": "Figma tools.",
                "version": "2.2.208",
                "author": {"name": "Figma", "url": "https://www.figma.com"},
                "repository": "https://github.com/figma/mcp-server-guide",
                "plugin": {}
            }),
            json!({
                "marketplace": "antigravity-plugins-official",
                "id": "antigravity-plugins-official/plugin/proto-lab",
                "displayName": "Proto Lab",
                "source": {"google3": {"depotPath": "//depot/google3/prototypes/lab/plugin"}},
                "plugin": {}
            }),
        ];
        let groups = vec![
            json!({"id": "google-workspace", "displayName": "Google Workspace", "memberIds": ["antigravity-plugins-official/plugin/gdocs"]}),
            json!({"id": "design", "displayName": "Design, Creative & Media", "memberIds": ["antigravity-plugins-partners/plugin/figma"]}),
        ];
        let featured = json!({"featured": [{"id": "featured", "memberIds": ["antigravity-plugins-partners/plugin/figma"]}]});
        let installed = json!({"plugins": [{
            "name": "gdocs",
            "path": "file:///h/.gemini/config/plugins/gdocs",
            "installedFrom": {"marketplace": "antigravity-plugins-official", "id": "antigravity-plugins-official/plugin/gdocs", "version": "0.0.9"}
        }]});

        let parsed = parse_catalog(
            &customizations,
            &groups,
            Some(&featured),
            Some(&installed),
            Some(&flags),
        );
        assert_eq!(
            parsed.trust_notice.as_deref(),
            Some("Market notice: https://policies.google.com/privacy")
        );
        assert_eq!(parsed.marketplaces.len(), 2);
        assert_eq!(parsed.marketplaces[0].name, "antigravity-plugins-official");
        assert_eq!(
            parsed.marketplaces[0].display_name.as_deref(),
            Some("Official")
        );
        assert!(!parsed.marketplaces[0].removable);

        let gdocs = parsed
            .plugins
            .iter()
            .find(|p| p.id == "antigravity-plugins-official/plugin/gdocs")
            .unwrap();
        assert!(gdocs.installed);
        assert!(!gdocs.featured);
        assert_eq!(gdocs.category.as_deref(), Some("Google Workspace"));
        assert_eq!(gdocs.trust_notice, None);

        let figma = parsed
            .plugins
            .iter()
            .find(|p| p.id == "antigravity-plugins-partners/plugin/figma")
            .unwrap();
        assert!(!figma.installed);
        assert!(figma.featured);
        assert_eq!(figma.developer.as_deref(), Some("Figma"));
        assert_eq!(
            figma.repository.as_deref(),
            Some("https://github.com/figma/mcp-server-guide")
        );
        assert_eq!(
            figma.trust_notice.as_deref(),
            Some("Third party notice: https://policies.google.com/privacy")
        );

        let proto = parsed
            .plugins
            .iter()
            .find(|p| p.id == "antigravity-plugins-official/plugin/proto-lab")
            .unwrap();
        assert!(
            proto
                .trust_notice
                .as_deref()
                .unwrap()
                .contains("prototypes/")
        );
    }

    #[test]
    fn validates_catalog_ids() {
        assert!(valid_catalog_id(
            "antigravity-plugins-official/plugin/gdocs"
        ));
        assert!(valid_catalog_id(
            "antigravity-plugins-partners/plugin/figma"
        ));
        assert!(!valid_catalog_id(""));
        assert!(!valid_catalog_id("gdocs"));
        assert!(!valid_catalog_id("-flag/plugin/x"));
        assert!(!valid_catalog_id("market/../escape"));
        assert!(!valid_catalog_id("market/plugin/a\nb"));
    }
}
