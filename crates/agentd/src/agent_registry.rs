use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use synchord_protocol::{
    AgentCapability, AgentDescriptor, AgentDiscovery, AgentKind, AgentModel, AgentPath,
    AgentTransportDescriptor, ModelReasoningEfforts, SessionConfigChoice, SessionConfigOption,
    SessionTransport, connect_rpc_allow_missing_version,
};
use tokio::process::Command;
use tokio::time::timeout;

use crate::acp_session::grok_permission_choices;
use crate::process_tree::ProcessTree;

pub struct AgentLaunch {
    pub command: OsString,
    pub args: &'static [&'static str],
    pub name: &'static str,
}

/// The environment variable that names an explicit path for this Agent.
///
/// One list, read by `launch_for` above and by the diagnostic below, so a
/// failure cannot name a variable the launcher does not consult. Antigravity's
/// names its desktop server, which `antigravity_server` finds: it has no
/// program in `launch_for`.
pub(crate) fn path_override_name(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Grok => "SYNCHORD_GROK_PATH",
        AgentKind::Muse => "SYNCHORD_MUSE_PATH",
        AgentKind::Codex => "SYNCHORD_CODEX_PATH",
        AgentKind::Claude => "SYNCHORD_CLAUDE_PATH",
        AgentKind::Antigravity => "SYNCHORD_ANTIGRAVITY_SERVER_PATH",
    }
}

/// What was looked for and where, for an Agent that was not found.
fn discovery_detail(kind: AgentKind, launch: &AgentLaunch) -> AgentDiscovery {
    AgentDiscovery {
        command: launch.command.to_string_lossy().into_owned(),
        path_override: path_override_name(kind).to_owned(),
        searched_path: std::env::var_os("PATH")
            .map(|path| {
                std::env::split_paths(&path)
                    .map(|entry| entry.to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// Where a per-user installer puts an Agent's entry, which a service started
/// before it ran may not have on its PATH: `~/.local/bin` (under the profile
/// on Windows), then the installer's own `%LOCALAPPDATA%\Programs\<name>`,
/// where Muse Code's PowerShell installer puts its `muse.cmd`, then npm's per-user prefix `%APPDATA%\npm`, where an npm
/// Codex's `codex.cmd` stands. The first entry found
/// wins, under the names `executable_entry_at` accepts.
fn per_user_install_entry(
    name: &str,
    home: Option<&Path>,
    local_app_data: Option<&Path>,
    app_data: Option<&Path>,
) -> Option<PathBuf> {
    let mut entries = Vec::new();
    if let Some(home) = home {
        entries.push(home.join(".local/bin").join(name));
    }
    if let Some(local) = local_app_data {
        entries.push(local.join("Programs").join(name).join(name));
    }
    if let Some(roaming) = app_data {
        entries.push(roaming.join("npm").join(name));
    }
    entries
        .iter()
        .filter(|entry| entry.is_absolute())
        .find_map(|entry| executable_entry_at(entry))
}

/// Native installers add ~/.local/bin after the service's PATH was captured.
/// Keep an existing PATH program first and retain explicit launcher overrides.
/// On Windows the entry itself is launched, a `.cmd` shim included, never what
/// it resolves to, so a native update that switches the entry keeps being
/// launched.
fn native_command(name: &str) -> OsString {
    #[cfg(windows)]
    if let Some(entry) = resolve_executable_entry(OsStr::new(name)) {
        return entry.into_os_string();
    }
    if resolve_executable_entry(OsStr::new(name)).is_none() {
        let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let home = std::env::var_os(key).map(PathBuf::from);
        let local = std::env::var_os("LOCALAPPDATA")
            .filter(|_| cfg!(windows))
            .map(PathBuf::from);
        let roaming = std::env::var_os("APPDATA")
            .filter(|_| cfg!(windows))
            .map(PathBuf::from);
        if let Some(entry) =
            per_user_install_entry(name, home.as_deref(), local.as_deref(), roaming.as_deref())
        {
            return entry.into_os_string();
        }
    }
    OsString::from(name)
}

/// Grok Build's installer links `~/.grok/bin/grok`, which a service started
/// before it ran may not have on its PATH. A program on the PATH stays first.
///
/// Windows' installer writes `%USERPROFILE%\.grok\bin\grok.exe` and sets no
/// `HOME`, so the profile is the home there, and the
/// entry is found under its Windows names as every native command's is.
fn grok_command() -> OsString {
    #[cfg(windows)]
    if let Some(entry) = resolve_executable_entry(OsStr::new("grok")) {
        return entry.into_os_string();
    }
    if resolve_executable_entry(OsStr::new("grok")).is_none() {
        let homes = ["HOME", "USERPROFILE"].map(|key| std::env::var_os(key).map(PathBuf::from));
        if let Some(entry) = managed_grok_entry(homes.into_iter().flatten()) {
            return entry.into_os_string();
        }
    }
    OsString::from("grok")
}

/// The installer's entry under the first absolute home that has one.
fn managed_grok_entry(homes: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    homes
        .into_iter()
        .filter(|home| home.is_absolute())
        .find_map(|home| executable_entry_at(&home.join(".grok").join("bin").join("grok")))
}

pub fn launch_for(kind: AgentKind) -> AgentLaunch {
    match kind {
        AgentKind::Grok => AgentLaunch {
            command: std::env::var_os("SYNCHORD_GROK_PATH").unwrap_or_else(grok_command),
            args: &["agent", "stdio"],
            name: "Grok Build",
        },
        AgentKind::Muse => AgentLaunch {
            command: std::env::var_os("SYNCHORD_MUSE_PATH")
                .unwrap_or_else(|| native_command("muse")),
            args: &["serve", "--transport", "stdio"],
            name: "Muse Code",
        },
        AgentKind::Codex => AgentLaunch {
            command: std::env::var_os("SYNCHORD_CODEX_PATH")
                .unwrap_or_else(|| native_command("codex")),
            args: &["app-server", "--stdio"],
            name: "Codex",
        },
        AgentKind::Claude => AgentLaunch {
            command: std::env::var_os("SYNCHORD_CLAUDE_PATH")
                .unwrap_or_else(|| native_command("claude")),
            args: &[],
            name: "Claude Code",
        },
        // Antigravity has no program here. Its conversations, sign-in, tools
        // and extensions are its desktop server's (`antigravity_server`), and
        // its CLI is no part of Synchord: an empty command is found nowhere,
        // so nothing that asks for one can start it.
        AgentKind::Antigravity => AgentLaunch {
            command: OsString::new(),
            args: &[],
            name: "Antigravity",
        },
    }
}

pub async fn discover_agents() -> Vec<AgentDescriptor> {
    let (grok, muse, codex, claude, antigravity) = tokio::join!(
        discover(AgentKind::Grok),
        discover(AgentKind::Muse),
        discover(AgentKind::Codex),
        discover(AgentKind::Claude),
        discover(AgentKind::Antigravity)
    );
    vec![grok, muse, codex, claude, antigravity]
}

/// The last discovery, beside the durable state. Discovery asks every Agent
/// and takes seconds -- catalogs may require native service calls -- so
/// the desktop starts from this answer and asks again behind it.
const DISCOVERY_FILE: &str = "agent-discovery.json";
// Older discoveries offered Antigravity's retired CLI route, even when they
// share this package version. Never return those during startup's cached read.
const DISCOVERY_SCHEMA_VERSION: u32 = 1;
/// A saved discovery is a few kilobytes; a file far past that is not one.
const MAX_DISCOVERY_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedDiscovery {
    #[serde(default)]
    schema_version: u32,
    /// Only the service version that wrote it reads it: another may describe
    /// the same Agents differently.
    agentd_version: String,
    discovered_at_unix_ms: u64,
    agents: Vec<AgentDescriptor>,
}

/// The saved discovery and when it was made, if this service version saved
/// one for every Agent.
pub(crate) fn saved_discovery(root: &Path) -> Option<(Vec<AgentDescriptor>, u64)> {
    let path = root.join(DISCOVERY_FILE);
    if std::fs::metadata(&path).ok()?.len() > MAX_DISCOVERY_BYTES {
        return None;
    }
    let saved: SavedDiscovery = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let complete = crate::team::AGENTS
        .iter()
        .all(|kind| saved.agents.iter().any(|agent| agent.id == *kind));
    (saved.schema_version == DISCOVERY_SCHEMA_VERSION
        && saved.agentd_version == env!("CARGO_PKG_VERSION")
        && complete)
        .then_some((saved.agents, saved.discovered_at_unix_ms))
}

/// Keep this discovery for the next start. A failure costs only speed.
pub(crate) fn save_discovery(root: &Path, agents: &[AgentDescriptor]) {
    let saved = SavedDiscovery {
        schema_version: DISCOVERY_SCHEMA_VERSION,
        agentd_version: env!("CARGO_PKG_VERSION").to_owned(),
        discovered_at_unix_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as u64),
        agents: agents.to_vec(),
    };
    let written = serde_json::to_vec(&saved)
        .map_err(std::io::Error::other)
        .and_then(|bytes| crate::persistence::write_atomically(root, DISCOVERY_FILE, &bytes));
    if let Err(error) = written {
        eprintln!("agentd: could not save the Agent discovery: {error}");
    }
}

/// One catalog in the Agent's own words: model IDs, the union of their
/// efforts, which model supports which, and how the Agent names each model.
type Catalog = (
    Vec<String>,
    Vec<String>,
    Vec<ModelReasoningEfforts>,
    Vec<AgentModel>,
);

async fn discover(kind: AgentKind) -> AgentDescriptor {
    if kind == AgentKind::Antigravity {
        // Its desktop server is the whole of it: the CLI is not discovered,
        // probed or fallen back to. Conversations it left are read as files.
        let transport = crate::antigravity_server::descriptor().await;
        return AgentDescriptor {
            id: kind,
            name: "Antigravity".into(),
            available: transport.available,
            version: transport.version.clone(),
            path: transport.path.clone(),
            capabilities: transport.capabilities.clone(),
            models: transport.models.clone(),
            reasoning_efforts: transport.reasoning_efforts.clone(),
            discovery: None,
            model_reasoning_efforts: transport.model_reasoning_efforts.clone(),
            model_details: transport.model_details.clone(),
            permission_modes: permission_choices(kind),
            transports: vec![transport],
            builtin_tools: None,
        };
    }
    let launch = launch_for(kind);
    let path = resolve_executable(&launch.command);
    let missing_executable = path.is_none();
    // Claude Code's built-in tools follow its version: kept per version, and
    // measured (well under a second) only when the version is new.
    let native_version = async {
        let version = match &path {
            Some(path) => read_version(path).await,
            None => None,
        };
        let builtin_tools = match &path {
            Some(path) if kind == AgentKind::Claude => {
                Some(crate::claude_builtin_tools::for_version(path, version.as_deref()).await)
            }
            _ => None,
        };
        (version, builtin_tools)
    };
    let native_catalog = async {
        match kind {
            AgentKind::Grok => match &path {
                Some(path) => read_grok_catalog(path).await,
                None => Default::default(),
            },
            // Muse's catalog is a file Muse itself writes, so this costs one
            // read and starts nothing. It also answers per model: the tiers
            // used to be a constant, which is how `max` stayed hidden on the
            // Spark 1.3 pair that reports it and `ultra` stayed offered
            // although no installed model reports it at all.
            AgentKind::Muse if path.is_some() => {
                let catalog = crate::muse_catalog::MuseCatalog::read();
                (
                    catalog.launch_model_ids(),
                    catalog.union_efforts(),
                    catalog.launch_efforts(),
                    catalog.model_details(),
                )
            }
            AgentKind::Codex => match &path {
                Some(path) => read_codex_catalog(path).await,
                None => Default::default(),
            },
            AgentKind::Claude => match &path {
                Some(path) => read_claude_catalog(path).await,
                None => Default::default(),
            },
            AgentKind::Antigravity => unreachable!("desktop server discovered separately"),
            AgentKind::Muse => Default::default(),
        }
    };
    // These probes are independent. Serializing them could exceed Desktop's
    // 20-second RPC ceiling.
    let (
        (version, builtin_tools),
        (mut models, mut discovered_efforts, mut model_efforts, mut model_details),
    ): ((Option<String>, _), Catalog) = tokio::join!(native_version, native_catalog);
    // `grok models` and `models_cache.json` list the partial handshake.
    // The account catalog arrives later as `_x.ai/models/update`. The last
    // complete one, for this installed version, is what a new conversation
    // can already choose.
    if kind == AgentKind::Grok
        && let Some(version) = version.as_deref()
        && let Some(root) = crate::persistence::state_directory()
        && let Some(available) = crate::grok_model_catalog::load(&root, version)
    {
        let remembered = catalog_from_grok_update(&available);
        if !remembered.0.is_empty() {
            (models, discovered_efforts, model_efforts, model_details) = remembered;
        }
    }
    let mut capabilities = vec![
        AgentCapability::StreamingMessages,
        AgentCapability::Cancellation,
    ];
    if matches!(kind, AgentKind::Grok | AgentKind::Codex | AgentKind::Claude) {
        capabilities.extend([
            AgentCapability::ToolCalls,
            AgentCapability::Approvals,
            AgentCapability::UserQuestions,
        ]);
    } else if kind == AgentKind::Antigravity {
        capabilities.push(AgentCapability::ToolCalls);
    }
    if matches!(
        kind,
        AgentKind::Grok | AgentKind::Codex | AgentKind::Claude | AgentKind::Antigravity
    ) {
        capabilities.extend([
            AgentCapability::ModelSelection,
            AgentCapability::ReasoningEffort,
        ]);
    } else if kind == AgentKind::Muse {
        capabilities.extend([
            AgentCapability::ToolCalls,
            AgentCapability::ModelSelection,
            AgentCapability::ReasoningEffort,
        ]);
    }
    capabilities.push(AgentCapability::LaunchPermissionMode);
    let transports = if kind == AgentKind::Codex {
        vec![
            AgentTransportDescriptor {
                id: SessionTransport::Native,
                name: "Codex app-server".to_owned(),
                available: path.is_some(),
                preferred: true,
                version: version.clone(),
                path: path.as_ref().and_then(|path| {
                    AgentPath::new(path.to_string_lossy().into_owned()).ok()
                }),
                capabilities: capabilities.clone(),
                models: models.clone(),
                reasoning_efforts: discovered_efforts.clone(),
                model_reasoning_efforts: model_efforts.clone(),
                model_details: model_details.clone(),
                description: "Preferred: the interface Codex's own clients use, with commands, output, diffs and plans in the conversation, approvals, steering, images, review, recovery, and live model/reasoning/permission controls. It uses Codex's own login and thread store without copying credentials.".to_owned(),
            },
        ]
    } else if kind == AgentKind::Claude {
        vec![
            AgentTransportDescriptor {
                id: SessionTransport::Native,
                name: "Claude Code stream JSON".to_owned(),
                available: path.is_some(),
                preferred: true,
                version: version.clone(),
                path: path.as_ref().and_then(|path| {
                    AgentPath::new(path.to_string_lossy().into_owned()).ok()
                }),
                capabilities: capabilities.clone(),
                models: models.clone(),
                reasoning_efforts: discovered_efforts.clone(),
                model_reasoning_efforts: model_efforts.clone(),
                model_details: model_details.clone(),
                description: "Native stream-JSON transport with streaming, approvals, mid-turn steering, background tasks, recovery, context usage and plan allowance readings.".to_owned(),
            },
        ]
    } else if kind == AgentKind::Muse && path.is_some() {
        muse_transports(
            path.as_deref(),
            version.clone(),
            &models,
            &discovered_efforts,
            &model_efforts,
            &model_details,
            &capabilities,
        )
    } else {
        Vec::new()
    };
    let preferred_transport = transports
        .iter()
        .find(|transport| transport.preferred && transport.available)
        .or_else(|| transports.iter().find(|transport| transport.available));
    let primary_capabilities = preferred_transport
        .map(|transport| transport.capabilities.clone())
        .unwrap_or_else(|| capabilities.clone());
    let primary_models = preferred_transport
        .map(|transport| transport.models.clone())
        .unwrap_or_else(|| models.clone());
    let primary_efforts = preferred_transport
        .map(|transport| transport.reasoning_efforts.clone())
        .unwrap_or_else(|| discovered_efforts.clone());
    // The per-model answer follows the same transport as the models it is
    // about. It used to be the native reading whichever route was preferred,
    // so Antigravity's ACP transport -- which takes no separate effort at all
    // -- inherited the CLI's per-model efforts through the Agent-level
    // fallback as soon as the CLI reported any.
    let primary_model_efforts = preferred_transport
        .map(|transport| transport.model_reasoning_efforts.clone())
        .unwrap_or_else(|| model_efforts.clone());
    let primary_model_details = preferred_transport
        .map(|transport| transport.model_details.clone())
        .unwrap_or_else(|| model_details.clone());
    AgentDescriptor {
        id: kind,
        name: launch.name.to_owned(),
        available: if matches!(
            kind,
            AgentKind::Codex | AgentKind::Claude | AgentKind::Antigravity
        ) {
            preferred_transport.is_some()
        } else {
            path.is_some()
        },
        version: if matches!(
            kind,
            AgentKind::Codex | AgentKind::Claude | AgentKind::Antigravity
        ) {
            preferred_transport.and_then(|transport| transport.version.clone())
        } else {
            version
        },
        path: if matches!(
            kind,
            AgentKind::Codex | AgentKind::Claude | AgentKind::Antigravity
        ) {
            preferred_transport.and_then(|transport| transport.path.clone())
        } else {
            path.and_then(|path| AgentPath::new(path.to_string_lossy().into_owned()).ok())
        },
        capabilities: if matches!(
            kind,
            AgentKind::Codex | AgentKind::Claude | AgentKind::Antigravity
        ) {
            primary_capabilities
        } else {
            capabilities
        },
        models: if matches!(
            kind,
            AgentKind::Codex | AgentKind::Claude | AgentKind::Antigravity
        ) {
            primary_models
        } else {
            models
        },
        reasoning_efforts: if matches!(
            kind,
            AgentKind::Codex | AgentKind::Claude | AgentKind::Antigravity
        ) {
            primary_efforts
        } else if matches!(kind, AgentKind::Grok | AgentKind::Muse) {
            // Grok's tiers come from its own model cache, per model. They were
            // a constant here, which happened to match 1.0.40 and would have
            // gone on offering four tiers whatever a later CLI reported.
            primary_efforts
        } else {
            discovered_efforts
        },
        // Only for an Agent that was not found: a diagnosis nobody needs is
        // noise, and the `PATH` is long.
        discovery: missing_executable.then(|| discovery_detail(kind, &launch)),
        // Claude reports `supportedEffortLevels` per model and `haiku` returns
        // none, so the union above would offer a launch it then rejects. The
        // per-model answer is carried where the source gave one: Claude and
        // Codex report it per model row, Muse's catalog carries
        // `reasoning_effort_variants` per model, while Antigravity reports complete
        // model variants without separate effort capabilities. The Agents that report nothing
        // send an empty list and fall back to the union.
        model_reasoning_efforts: primary_model_efforts,
        model_details: primary_model_details,
        // What a new conversation can start in, the default first. Whether it
        // can change later is the session's own mode option.
        permission_modes: permission_choices(kind),
        transports,
        builtin_tools,
    }
}

/// The modes a new conversation of `kind` can start in, its default first.
pub(crate) fn permission_choices(kind: AgentKind) -> Vec<SessionConfigChoice> {
    match kind {
        AgentKind::Grok => grok_permission_choices(),
        AgentKind::Antigravity => crate::antigravity_server::permission_choices(),
        AgentKind::Codex => crate::codex_session::permission_choices(),
        AgentKind::Claude => crate::claude_session::permission_choices(),
        AgentKind::Muse => crate::muse_msp_session::permission_choices(),
    }
}

fn muse_transports(
    path: Option<&Path>,
    version: Option<String>,
    models: &[String],
    efforts: &[String],
    model_efforts: &[ModelReasoningEfforts],
    model_details: &[AgentModel],
    capabilities: &[AgentCapability],
) -> Vec<AgentTransportDescriptor> {
    // MSP is the only supported Muse conversation transport.
    let mut msp_capabilities = capabilities.to_vec();
    msp_capabilities.extend([AgentCapability::Approvals, AgentCapability::UserQuestions]);
    vec![
        AgentTransportDescriptor {
            id: SessionTransport::Msp,
            name: "Muse Session Protocol".to_owned(),
            available: path.is_some(),
            preferred: true,
            version: version.clone(),
            path: path.as_ref().and_then(|path| {
                AgentPath::new(path.to_string_lossy().into_owned()).ok()
            }),
            capabilities: msp_capabilities,
            models: models.to_vec(),
            reasoning_efforts: efforts.to_vec(),
            model_reasoning_efforts: model_efforts.to_vec(),
            model_details: model_details.to_vec(),
            description: "Persistent sessions with steering, queueing, approvals, structured questions, goals, compaction, context usage, and going back to an earlier message. Each model offers the reasoning tiers Muse's own catalog reports for it.".to_owned(),
        },

    ]
}

pub(crate) fn resolve_executable(command: &OsStr) -> Option<PathBuf> {
    std::fs::canonicalize(resolve_executable_entry(command)?).ok()
}

/// Preserve the launch entry for maintenance: resolving its final symlink once
/// would keep launching the old version after the native updater switches it.
pub(crate) fn resolve_executable_entry(command: &OsStr) -> Option<PathBuf> {
    resolve_executable_on_path(command, std::env::var_os("PATH").as_deref())
}

pub(crate) fn resolve_executable_on_path(
    command: &OsStr,
    search_path: Option<&OsStr>,
) -> Option<PathBuf> {
    let command = Path::new(command);
    if command.components().count() > 1 || command.is_absolute() {
        return executable_entry_at(command);
    }

    std::env::split_paths(search_path?)
        .find_map(|directory| executable_entry_at(&directory.join(command)))
}

/// npm puts an extensionless POSIX script and a PowerShell script beside its
/// Windows launcher. Neither is a CreateProcess entry point. Choose only
/// executable/command files, independent of PowerShell policy and PATHEXT.
fn executable_entry_at(path: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        const EXTENSIONS: [&str; 4] = ["exe", "com", "cmd", "bat"];
        if let Some(extension) = path.extension() {
            return EXTENSIONS
                .iter()
                .any(|candidate| extension.eq_ignore_ascii_case(OsStr::new(candidate)))
                .then(|| absolute_existing_file(path))
                .flatten();
        }
        EXTENSIONS.iter().find_map(|extension| {
            let mut candidate = path.as_os_str().to_os_string();
            candidate.push(".");
            candidate.push(extension);
            absolute_existing_file(Path::new(&candidate))
        })
    }
    #[cfg(not(windows))]
    absolute_existing_file(path)
}

fn absolute_existing_file(path: &Path) -> Option<PathBuf> {
    if !path.is_file() {
        return None;
    }
    std::path::absolute(path).ok()
}

pub(crate) async fn read_version(path: &Path) -> Option<String> {
    let output = timeout(
        Duration::from_secs(3),
        crate::process_tree::output(
            Command::new(path)
                .arg("--version")
                // Muse's launcher otherwise updates even for a version query.
                .env("MUSE_NO_AUTO_UPDATE", "1")
                .env("AGY_CLI_DISABLE_AUTO_UPDATE", "1")
                .stdin(Stdio::null())
                .stderr(Stdio::piped())
                .stdout(Stdio::piped()),
        ),
    )
    .await
    .ok()?
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = if output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stderr)
    } else {
        String::from_utf8_lossy(&output.stdout)
    };
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

/// Grok's catalog, from the model cache the CLI itself keeps.
///
/// `~/.grok/models_cache.json` carries each model's name, description and the
/// reasoning tiers it accepts; `grok models` prints only IDs. When the cache
/// cannot be read the listing still supplies the IDs, and no tier is guessed.
async fn read_grok_catalog(path: &Path) -> Catalog {
    if let Some(home) = std::env::var_os("HOME") {
        let cache = PathBuf::from(home).join(".grok/models_cache.json");
        if let Some(catalog) = grok_catalog_from(&cache).filter(|catalog| !catalog.0.is_empty()) {
            return catalog;
        }
    }
    (
        read_grok_models(path).await,
        Vec::new(),
        Vec::new(),
        Vec::new(),
    )
}

/// One `_x.ai/models/update` `availableModels` list, in that order.
/// Descriptions are the catalog's own words, including a fast variant's price.
fn catalog_from_grok_update(models: &[Value]) -> Catalog {
    let (mut ids, mut union, mut per_model, mut details) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for model in models {
        if model.get("hidden").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let Some(id) = model
            .get("modelId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        let efforts = ordered_tiers(
            model
                .pointer("/_meta/reasoningEfforts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|effort| effort.get("value").or_else(|| effort.get("id"))?.as_str()),
        );
        for tier in &efforts {
            if !union.contains(tier) {
                union.push(tier.clone());
            }
        }
        ids.push(id.to_owned());
        per_model.push(ModelReasoningEfforts {
            model: id.to_owned(),
            efforts,
        });
        details.push(model_detail(
            id,
            model.get("name").and_then(Value::as_str),
            model.get("description").and_then(Value::as_str),
        ));
    }
    let union = ordered_tiers(union.iter().map(String::as_str));
    (ids, union, per_model, details)
}

fn grok_catalog_from(file: &Path) -> Option<Catalog> {
    let metadata = std::fs::metadata(file).ok()?;
    if !metadata.is_file() || metadata.len() > 4 * 1024 * 1024 {
        return None;
    }
    let value = serde_json::from_slice::<Value>(&std::fs::read(file).ok()?).ok()?;
    Some(parse_grok_cache(&value))
}

/// Only presentation and tier fields are read. The same rows have room for
/// per-model credentials (`api_key`, `extra_headers`), which are never touched.
fn parse_grok_cache(value: &Value) -> Catalog {
    let (mut models, mut union, mut per_model, mut details) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (key, row) in value
        .get("models")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let Some(info) = row.get("info") else {
            continue;
        };
        if info.get("hidden").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        let id = info
            .get("id")
            .or_else(|| info.get("model"))
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .unwrap_or(key);
        let efforts = if info
            .get("supports_reasoning_effort")
            .and_then(Value::as_bool)
            == Some(true)
        {
            ordered_tiers(
                info.get("reasoning_efforts")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|tier| tier.get("value").or_else(|| tier.get("id"))?.as_str()),
            )
        } else {
            Vec::new()
        };
        for tier in &efforts {
            if !union.contains(tier) {
                union.push(tier.clone());
            }
        }
        models.push(id.to_owned());
        per_model.push(ModelReasoningEfforts {
            model: id.to_owned(),
            efforts,
        });
        details.push(model_detail(
            id,
            info.get("name").and_then(Value::as_str),
            info.get("description").and_then(Value::as_str),
        ));
    }
    let union = ordered_tiers(union.iter().map(String::as_str));
    (models, union, per_model, details)
}

/// The reasoning tiers Synchord knows, lowest first.
const TIER_ORDER: &[&str] = &[
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];

/// Where a tier stands on the scale, lowest first. A tier this list does not
/// know stands after every known one, so a stable sort keeps the Agent's own
/// order among those.
pub(crate) fn tier_rank(tier: &str) -> usize {
    TIER_ORDER
        .iter()
        .position(|known| *known == tier)
        .unwrap_or(TIER_ORDER.len())
}

/// A conversation's effort scale reads lowest first wherever it came from:
/// every interface draws the last tier as the top. Applied to every option
/// list on its way out (`event_journal`), so an Agent's own notice cannot
/// turn the scale round -- Grok Build's, after each change, lists its tiers
/// highest first, and that reached the composer unordered ("the maxed effort is Low", again after 1.9.1's fix of the
/// conversation's first list).
pub(crate) fn order_effort_scale(options: &mut [synchord_protocol::SessionConfigOption]) {
    for option in options
        .iter_mut()
        .filter(|option| option.id == "reasoning_effort")
    {
        option
            .choices
            .sort_by_key(|choice| tier_rank(&choice.value));
    }
}

/// Known tiers in ascending order, then any other the Agent reports, in its
/// own order. An order only: nothing is added and nothing is removed. Grok
/// lists its tiers from highest to lowest, the others from lowest.
fn ordered_tiers<'a>(tiers: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut reported: Vec<&str> = Vec::new();
    for tier in tiers {
        if !reported.contains(&tier) {
            reported.push(tier);
        }
    }
    reported.sort_by_key(|tier| tier_rank(tier));
    reported.into_iter().map(str::to_owned).collect()
}

/// Name a live session's model choices in the Agent's own words. Muse's label
/// for a Spark model is the ID itself, but its description is where a
/// Contributor model says your content may be used for product improvement;
/// Antigravity's label names the variant ("Gemini 3.8 Flash (High)").
pub(crate) fn name_model_choices(options: &mut [SessionConfigOption], words: &[AgentModel]) {
    for choice in options
        .iter_mut()
        .filter(|option| option.id == "model")
        .flat_map(|option| option.choices.iter_mut())
    {
        if let Some(model) = words.iter().find(|model| model.id == choice.value) {
            if let Some(name) = &model.name {
                choice.name = name.clone();
            }
            choice.description = model.description.clone();
        }
    }
}

/// A model as the Agent presents it; empty strings are no answer.
fn model_detail(id: &str, name: Option<&str>, description: Option<&str>) -> AgentModel {
    let words = |text: Option<&str>| {
        text.map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    AgentModel {
        id: id.to_owned(),
        aliases: None,
        name: words(name),
        description: words(description),
    }
}

fn claude_model_details(value: &Value) -> Vec<AgentModel> {
    crate::model_catalog::claude_menu(&crate::model_catalog::claude_models(value), None)
        .into_iter()
        .map(|row| {
            let mut detail = model_detail(&row.id, Some(&row.name), row.description.as_deref());
            detail.aliases = (!row.aliases.is_empty()).then_some(row.aliases);
            detail
        })
        .collect()
}

fn codex_model_details(value: &Value) -> Vec<AgentModel> {
    crate::model_catalog::codex_rows(value)
        .into_iter()
        .filter_map(|row| {
            Some(model_detail(
                row["model"].as_str()?,
                row.get("displayName").and_then(Value::as_str),
                row.get("description").and_then(Value::as_str),
            ))
        })
        .collect()
}

async fn read_grok_models(path: &Path) -> Vec<String> {
    let output = match timeout(
        Duration::from_secs(5),
        crate::process_tree::output(
            Command::new(path)
                .arg("models")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .stdout(Stdio::piped()),
        ),
    )
    .await
    {
        Ok(Ok(output)) if output.status.success() => output,
        _ => return Vec::new(),
    };
    parse_grok_models(&String::from_utf8_lossy(&output.stdout))
}

fn parse_grok_models(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            line.strip_prefix("* ")
                .or_else(|| line.strip_prefix("- "))
                .and_then(|model| model.split_whitespace().next())
                .map(str::to_owned)
        })
        .collect()
}

async fn read_codex_catalog(path: &Path) -> Catalog {
    // Its own process group: `codex` is a launcher, and the app-server it
    // starts goes only with the group (see `process_tree`).
    let mut child = match ProcessTree::spawn(
        Command::new(path)
            .args(["app-server", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    ) {
        Ok(child) => child,
        Err(_) => return Default::default(),
    };
    let (Some(stdin), Some(stdout)) = (child.stdin(), child.stdout()) else {
        return Default::default();
    };
    let (client, _inbox) = connect_rpc_allow_missing_version(stdout, stdin);
    let initialized = timeout(
        Duration::from_secs(5),
        client.call(
            "initialize",
            json!({
                "clientInfo": {"name": "synchord", "title": "Synchord", "version": env!("CARGO_PKG_VERSION")},
                "capabilities": {"experimentalApi": true, "requestAttestation": false}
            }),
        ),
    )
    .await;
    if !matches!(initialized, Ok(Ok(_))) {
        child.start_kill();
        return Default::default();
    }
    let _ = client.notify("initialized", json!({})).await;
    let response = timeout(
        Duration::from_secs(8),
        client.call("model/list", json!({"includeHidden": false})),
    )
    .await;
    child.start_kill();
    match response {
        Ok(Ok(response)) => {
            let (models, efforts, per_model) = parse_codex_catalog(&response);
            (models, efforts, per_model, codex_model_details(&response))
        }
        _ => Default::default(),
    }
}

async fn read_claude_catalog(path: &Path) -> Catalog {
    let mut child = match ProcessTree::spawn(
        Command::new(path)
            .args([
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--permission-mode",
                "dontAsk",
                "--tools",
                "",
                "--strict-mcp-config",
                "--mcp-config",
                r#"{"mcpServers":{}}"#,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    ) {
        Ok(child) => child,
        Err(_) => return Default::default(),
    };
    let (Some(mut stdin), Some(mut stdout)) = (child.stdin(), child.stdout()) else {
        return Default::default();
    };
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let request = json!({
        "type": "control_request",
        "request_id": "synchord-discovery",
        "request": {"subtype": "list_models"}
    });
    if stdin
        .write_all(format!("{request}\n").as_bytes())
        .await
        .is_err()
    {
        child.start_kill();
        return Default::default();
    }
    let response = timeout(Duration::from_secs(8), async {
        let mut lines = BufReader::new(&mut stdout).lines();
        while let Some(line) = lines.next_line().await.ok()? {
            let value: Value = serde_json::from_str(&line).ok()?;
            if value.get("type").and_then(Value::as_str) == Some("control_response")
                && value
                    .pointer("/response/request_id")
                    .and_then(Value::as_str)
                    == Some("synchord-discovery")
            {
                return value.pointer("/response/response").cloned();
            }
        }
        None
    })
    .await
    .ok()
    .flatten();
    child.start_kill();
    response.map_or_else(Default::default, |value| {
        let (models, efforts, per_model) = parse_claude_catalog(&value);
        (models, efforts, per_model, claude_model_details(&value))
    })
}

/// Claude's catalog, as models, the union of their efforts, and which model
/// supports which.
///
/// The third value used to be discarded. Claude reports `supportedEffortLevels`
/// per model and `haiku` returns none, so the union offered a launch that the
/// Agent then rejected -- reported from use as "Agent run failed" on a
/// combination the dialog had allowed.
fn parse_claude_catalog(value: &Value) -> (Vec<String>, Vec<String>, Vec<ModelReasoningEfforts>) {
    let rows = crate::model_catalog::claude_models(value);
    let menu = crate::model_catalog::claude_menu(&rows, None);
    let mut efforts = Vec::new();
    for row in &menu {
        for effort in &row.efforts {
            if !efforts.contains(effort) {
                efforts.push(effort.clone());
            }
        }
    }
    // Keep capabilities for aliases that existing launch preferences still
    // name, even though equivalent aliases share one visible row.
    let per_model = rows
        .into_iter()
        .map(|row| ModelReasoningEfforts {
            model: row.id,
            efforts: row.efforts,
        })
        .collect();
    (
        menu.into_iter().map(|row| row.id).collect(),
        efforts,
        per_model,
    )
}

/// Codex's catalog, as models, the union of their efforts, and which model
/// supports which.
///
/// The same shape found in Claude's parser: `supportedReasoningEfforts` is
/// reported per model row and the union was all that survived. Nobody had hit
/// it because Codex's models happen to agree today -- which is a fact about the
/// current catalog, not about the code.
fn parse_codex_catalog(value: &Value) -> (Vec<String>, Vec<String>, Vec<ModelReasoningEfforts>) {
    let rows: Vec<(String, Vec<String>)> = crate::model_catalog::codex_rows(value)
        .into_iter()
        .filter_map(|row| {
            let model = row.get("model")?.as_str()?.to_owned();
            let efforts = row
                .get("supportedReasoningEfforts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|effort| effort.get("reasoningEffort")?.as_str().map(str::to_owned))
                .collect();
            Some((model, efforts))
        })
        .collect();
    let mut efforts = Vec::new();
    for (_, row_efforts) in &rows {
        for effort in row_efforts {
            if !efforts.contains(effort) {
                efforts.push(effort.clone());
            }
        }
    }
    let per_model = rows
        .iter()
        .map(|(model, row_efforts)| ModelReasoningEfforts {
            model: model.clone(),
            efforts: row_efforts.clone(),
        })
        .collect();
    (
        rows.into_iter().map(|(model, _)| model).collect(),
        efforts,
        per_model,
    )
}

#[cfg(test)]
mod tests {

    /// Reading Codex's catalog leaves no app-server behind. `codex` is an npm
    /// launcher whose native process outlived a killed launcher, one per
    /// discovery, holding about 150 MB each until agentd exited.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn reading_codex_models_leaves_no_app_server_running() {
        use crate::process_tree::testing::{codex_launcher, left_running, natives, stop};
        let (root, launcher) = codex_launcher(None);
        let (models, _, _, _) = super::read_codex_catalog(&launcher).await;
        assert_eq!(models, ["gpt-fixture"]);
        assert_eq!(natives(root.path()).len(), 1);
        let running = left_running(root.path(), std::time::Duration::from_secs(5)).await;
        stop(&running);
        assert!(running.is_empty(), "still running: {running:?}");
    }

    /// The dialog that starts a Muse session and the control inside it must
    /// offer the same tiers for the same model, because both answer from
    /// Muse's catalog rather than from a list of their own.
    #[test]
    fn muse_launch_and_session_efforts_agree_for_each_model() {
        use crate::muse_catalog::tests::installed;
        use crate::muse_msp_session::{MspEffortState, msp_config_options};

        let catalog = installed();
        let models = catalog.model_ids();
        let transports = muse_transports(
            None,
            Some("1.3.0".to_owned()),
            &models,
            &catalog.union_efforts(),
            &catalog.launch_efforts(),
            &catalog.model_details(),
            &[],
        );
        for transport in transports {
            assert_eq!(transport.id, SessionTransport::Msp);
            for model in models
                .iter()
                .map(String::as_str)
                .map(Some)
                .chain([None, Some("muse-spark-9")])
            {
                let reported = model.and_then(|model| catalog.efforts_for(Some("meta"), model));
                let options = msp_config_options(
                    model,
                    MspEffortState {
                        current: Some("high"),
                        reported,
                    },
                    "promptUnmatched",
                    true,
                    &models,
                    None,
                );
                let live: Vec<String> = options
                    .iter()
                    .find(|option| option.id == "reasoning_effort")
                    .unwrap()
                    .choices
                    .iter()
                    .map(|choice| choice.value.clone())
                    .collect();
                let launch = transport
                    .model_reasoning_efforts
                    .iter()
                    .find(|entry| Some(entry.model.as_str()) == model)
                    .map(|entry| entry.efforts.clone())
                    // A model the catalog never described has no menu on
                    // either side; the union is not offered in its place.
                    .unwrap_or_default();
                if model.is_some() {
                    assert_eq!(launch, live, "{model:?}");
                }
                // The reported defect, from both sides at once.
                assert_eq!(
                    live.iter().any(|effort| effort == "max"),
                    matches!(
                        model,
                        Some("muse-spark-1.3") | Some("muse-spark-1.3-contributor")
                    ),
                    "{model:?} and max"
                );
                assert!(!live.iter().any(|effort| effort == "ultra"), "{model:?}");
            }
        }
    }
    use super::*;

    #[test]
    fn launch_commands_follow_observed_native_acp_entry_points() {
        assert_eq!(launch_for(AgentKind::Grok).args, ["agent", "stdio"]);
        assert_eq!(launch_for(AgentKind::Grok).name, "Grok Build");
        assert_eq!(
            launch_for(AgentKind::Muse).args,
            ["serve", "--transport", "stdio"]
        );
        assert_eq!(launch_for(AgentKind::Codex).args, ["app-server", "--stdio"]);
        assert!(launch_for(AgentKind::Claude).args.is_empty());
        assert_eq!(launch_for(AgentKind::Claude).name, "Claude Code");
        assert_eq!(launch_for(AgentKind::Antigravity).name, "Antigravity");
    }

    /// Antigravity's CLI was retired from Synchord in 1.10.0: whatever is
    /// installed under that name, nothing here may find or start it.
    #[test]
    fn antigravity_has_no_program_to_find() {
        let launch = launch_for(AgentKind::Antigravity);
        assert!(launch.command.is_empty() && launch.args.is_empty());
        assert!(resolve_executable(&launch.command).is_none());
        assert!(resolve_executable_entry(&launch.command).is_none());
    }

    #[test]
    fn missing_explicit_path_is_unavailable() {
        assert!(resolve_executable(OsStr::new("/synchord/definitely-missing-agent")).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn windows_discovery_ignores_posix_and_powershell_npm_shims() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("Agent 版本 with space");
        std::fs::create_dir(&root).unwrap();
        for name in ["codex", "codex.ps1", "codex.cmd"] {
            std::fs::write(root.join(name), "fixture").unwrap();
        }
        let search = std::env::join_paths([&root]).unwrap();
        assert_eq!(
            resolve_executable_on_path("codex".as_ref(), Some(&search)),
            Some(root.join("codex.cmd"))
        );
        std::fs::write(root.join("codex.exe"), "fixture").unwrap();
        assert_eq!(
            resolve_executable_on_path("codex".as_ref(), Some(&search)),
            Some(root.join("codex.exe"))
        );
        assert!(resolve_executable_entry(root.join("codex.ps1").as_os_str()).is_none());
        assert!(
            resolve_executable_on_path(root.join("missing/codex.exe").as_os_str(), Some(&search))
                .is_none()
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_cmd_entry_runs_from_a_spaced_unicode_directory() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("Agent 版本 with space");
        std::fs::create_dir(&root).unwrap();
        let entry = root.join("probe.cmd");
        std::fs::write(&entry, "@echo off\r\necho %~1\r\n").unwrap();
        let resolved = resolve_executable_entry(root.join("probe").as_os_str()).unwrap();
        assert_eq!(resolved, entry);
        let output = crate::process_tree::output(
            Command::new(resolved)
                .arg("native probe")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )
        .await
        .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            "native probe"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_cmd_entry_runs_from_an_unc_workspace() {
        use tokio::io::AsyncBufReadExt;

        let Some(share) = std::env::var_os("SYNCHORD_TEST_UNC_WORKSPACE") else {
            return; // The native suite can opt in with its own writable UNC fixture.
        };
        let workspace = tempfile::Builder::new()
            .prefix("cmd probe & path ")
            .tempdir_in(share)
            .unwrap();
        std::fs::write(
            workspace.path().join("marker.txt"),
            "UNC workspace marker\r\n",
        )
        .unwrap();
        let install = tempfile::tempdir().unwrap();
        let entry = install.path().join("agent.cmd");
        std::fs::write(
            &entry,
            "@echo off\r\ncd\r\ntype marker.txt\r\nping.exe -n 30 127.0.0.1 >nul\r\n",
        )
        .unwrap();
        let mut tree = ProcessTree::spawn(
            Command::new(entry)
                .current_dir(workspace.path())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )
        .unwrap();
        let mut lines = tokio::io::BufReader::new(tree.stdout().unwrap()).lines();
        let (directory, marker) = timeout(Duration::from_secs(10), async {
            (
                lines.next_line().await.unwrap(),
                lines.next_line().await.unwrap(),
            )
        })
        .await
        .unwrap();
        assert_eq!(marker.as_deref(), Some("UNC workspace marker"));
        let mapped_marker = Path::new(directory.as_deref().unwrap()).join("marker.txt");
        assert!(mapped_marker.is_file());

        tree.start_kill();
        timeout(Duration::from_secs(10), tree.wait())
            .await
            .unwrap()
            .unwrap();
        // Session tasks can still hold the ProcessTree after the Agent exits.
        assert!(
            !mapped_marker.exists(),
            "drive remains while the tree is held"
        );
        assert!(workspace.path().join("marker.txt").is_file());
    }

    /// Muse Code's PowerShell installer puts `muse.cmd` under
    /// `%LOCALAPPDATA%\Programs\muse`; `~/.local/bin`
    /// stays first, and a relative home is none.
    #[test]
    fn per_user_install_entry_finds_an_install_beside_the_path() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("user");
        let local = root.path().join("local");
        let programs = local.join("Programs").join("muse");
        std::fs::create_dir_all(&programs).unwrap();
        let installed = programs.join(if cfg!(windows) { "muse.cmd" } else { "muse" });
        std::fs::write(&installed, "fixture").unwrap();
        assert_eq!(
            per_user_install_entry("muse", Some(&home), Some(&local), None),
            Some(installed)
        );
        let linked = home.join(".local/bin");
        std::fs::create_dir_all(&linked).unwrap();
        let first = linked.join(if cfg!(windows) { "muse.exe" } else { "muse" });
        std::fs::write(&first, "fixture").unwrap();
        assert_eq!(
            per_user_install_entry("muse", Some(&home), Some(&local), None),
            Some(first)
        );
        assert_eq!(
            per_user_install_entry("muse", Some(Path::new("relative")), None, None),
            None
        );
    }

    /// npm's per-user prefix is the last place looked: an npm Codex is found
    /// there when the PATH this service started with never named it, and the
    /// native places still win over it.
    #[test]
    fn per_user_install_entry_finds_an_npm_prefix_beside_the_path() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("user");
        let roaming = root.path().join("roaming");
        let prefix = roaming.join("npm");
        std::fs::create_dir_all(&prefix).unwrap();
        let shim = prefix.join(if cfg!(windows) { "codex.cmd" } else { "codex" });
        std::fs::write(&shim, "fixture").unwrap();
        assert_eq!(
            per_user_install_entry("codex", Some(&home), None, Some(&roaming)),
            Some(shim)
        );
        let linked = home.join(".local/bin");
        std::fs::create_dir_all(&linked).unwrap();
        let first = linked.join(if cfg!(windows) { "codex.exe" } else { "codex" });
        std::fs::write(&first, "fixture").unwrap();
        assert_eq!(
            per_user_install_entry("codex", Some(&home), None, Some(&roaming)),
            Some(first)
        );
    }

    #[cfg(unix)]
    #[test]
    fn discovery_resolves_the_selected_symlink_to_its_actual_installation() {
        let directory = tempfile::tempdir().unwrap();
        let installed = directory.path().join("Agent 版本 2");
        std::fs::write(&installed, "fixture").unwrap();
        let entry = directory.path().join("agent");
        std::os::unix::fs::symlink(&installed, &entry).unwrap();
        assert_eq!(resolve_executable(entry.as_os_str()), Some(installed));
    }

    /// The account notice, reduced: the fast row's own sentence says the price.
    #[test]
    fn remembered_grok_update_keeps_the_fast_models_price() {
        let (models, efforts, per_model, details) = catalog_from_grok_update(&[
            json!({"modelId": "grok-4.7", "name": "Grok 4.7", "description": "Frontier",
                "_meta": {"reasoningEfforts": [
                    {"value": "xhigh", "label": "Extra High"},
                    {"value": "low", "label": "Low"}
                ], "contextWindows": [256000, 500000]}}),
            json!({"modelId": "grok-4.7-build-fast", "name": "Grok 4.7 Fast",
                "description": "Fast variant. 2x the price.",
                "_meta": {"reasoningEfforts": [{"value": "low", "label": "Low"}]}}),
            json!({"modelId": "hidden", "hidden": true, "name": "Hidden"}),
        ]);
        assert_eq!(models, ["grok-4.7", "grok-4.7-build-fast"]);
        assert_eq!(efforts, ["low", "xhigh"]);
        assert_eq!(per_model[0].efforts, ["low", "xhigh"]);
        assert_eq!(
            details[1].description.as_deref(),
            Some("Fast variant. 2x the price.")
        );
        assert!(details.iter().all(|detail| detail.id != "hidden"));
    }

    #[test]
    fn parses_observed_grok_model_listing() {
        assert_eq!(
            parse_grok_models(
                "Default model: grok-4.6\n\nAvailable models:\n  * grok-4.6 (default)\n  - grok-4.5\n"
            ),
            ["grok-4.6", "grok-4.5"]
        );
    }

    #[test]
    fn parses_codex_models_and_reasoning_efforts() {
        let (models, efforts, _per_model) = parse_codex_catalog(&json!({"data": [
            {"model":"gpt-secondary","hidden":false,"isDefault":false,"supportedReasoningEfforts":[{"reasoningEffort":"low"}]},
            {"model":"gpt-default","hidden":false,"isDefault":true,"supportedReasoningEfforts":[{"reasoningEffort":"medium"},{"reasoningEffort":"high"}]},
            {"model":"hidden","hidden":true,"isDefault":false,"supportedReasoningEfforts":[]}
        ]}));
        assert_eq!(models, ["gpt-secondary", "gpt-default"]);
        assert_eq!(efforts, ["low", "medium", "high"]);
    }

    /// Grok 1.0.40's own cache, reduced to what discovery reads, plus the
    /// credential fields the same rows can carry, which must never surface.
    /// Grok lists tiers highest first.
    const GROK_CACHE: &str = r#"{
      "grok_version": "1.0.40",
      "models": {
        "grok-4.7": {"info": {"id": "grok-4.7", "model": "grok-4.7", "name": "Grok 4.7",
          "description": "SpaceXAI's latest frontier model", "hidden": false,
          "supports_reasoning_effort": true, "reasoning_effort": "high",
          "reasoning_efforts": [
            {"id": "xhigh", "value": "xhigh", "label": "Extra High", "default": false},
            {"id": "high", "value": "high", "label": "High", "default": true},
            {"id": "medium", "value": "medium", "label": "Medium", "default": false},
            {"id": "low", "value": "low", "label": "Low", "default": false}],
          "extra_headers": {"authorization": "Bearer never-read"}},
          "api_key": "never-read"},
        "grok-fast": {"info": {"id": "grok-fast", "name": "Grok Fast", "hidden": false,
          "supports_reasoning_effort": false, "reasoning_efforts": []}},
        "grok-internal": {"info": {"id": "grok-internal", "name": "Internal", "hidden": true,
          "supports_reasoning_effort": true, "reasoning_efforts": [{"value": "low"}]}}
      }
    }"#;

    #[test]
    fn grok_tiers_names_and_descriptions_come_from_its_own_cache() {
        let catalog = parse_grok_cache(&serde_json::from_str(GROK_CACHE).unwrap());
        let (models, union, per_model, details) = &catalog;
        assert_eq!(models, &["grok-4.7", "grok-fast"]);
        assert_eq!(union, &["low", "medium", "high", "xhigh"]);
        assert_eq!(per_model[0].efforts, ["low", "medium", "high", "xhigh"]);
        assert!(
            per_model[1].efforts.is_empty(),
            "a model that takes no effort is offered none"
        );
        assert_eq!(details[0].name.as_deref(), Some("Grok 4.7"));
        assert_eq!(
            details[0].description.as_deref(),
            Some("SpaceXAI's latest frontier model")
        );
        assert_eq!(details[1].description, None);
        let shown = serde_json::to_string(&catalog).unwrap();
        assert!(!shown.contains("never-read"), "{shown}");
    }

    #[test]
    fn a_missing_or_oversized_grok_cache_is_no_answer() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("models_cache.json");
        assert!(grok_catalog_from(&file).is_none());
        std::fs::write(&file, GROK_CACHE).unwrap();
        assert_eq!(
            grok_catalog_from(&file).unwrap().0,
            ["grok-4.7", "grok-fast"]
        );
        std::fs::write(&file, vec![b' '; 4 * 1024 * 1024 + 1]).unwrap();
        assert!(grok_catalog_from(&file).is_none());
    }

    /// Grok Build's own notice after a change (measured 2026-10-10 on
    /// 1.0.46): highest first. Only the effort option is reordered, and a
    /// tier the scale does not know keeps its place after the known ones.
    #[test]
    fn an_effort_scale_reads_lowest_first_whoever_listed_it() {
        use synchord_protocol::{
            SessionConfigChangeBehavior, SessionConfigChoice, SessionConfigOption,
            SessionConfigValue,
        };
        let option = |id: &str, values: &[&str]| SessionConfigOption {
            id: id.to_owned(),
            name: id.to_owned(),
            description: None,
            category: None,
            current_value: SessionConfigValue::String(values[0].to_owned()),
            choices: values
                .iter()
                .map(|value| SessionConfigChoice {
                    value: (*value).to_owned(),
                    name: (*value).to_owned(),
                    description: None,
                })
                .collect(),
            change_behavior: SessionConfigChangeBehavior::Live,
        };
        let values = |option: &SessionConfigOption| -> Vec<String> {
            option
                .choices
                .iter()
                .map(|choice| choice.value.clone())
                .collect()
        };
        let mut options = vec![
            option("model", &["grok-4.7", "grok-4.5"]),
            option(
                "reasoning_effort",
                &["xhigh", "turbo", "high", "medium", "low"],
            ),
            option("context_window", &["500000", "256000"]),
        ];
        order_effort_scale(&mut options);
        assert_eq!(values(&options[0]), ["grok-4.7", "grok-4.5"]);
        assert_eq!(
            values(&options[1]),
            ["low", "medium", "high", "xhigh", "turbo"]
        );
        assert_eq!(values(&options[2]), ["500000", "256000"]);
        // The value in use is not the order's business.
        assert_eq!(
            options[1].current_value,
            SessionConfigValue::String("xhigh".to_owned())
        );
    }

    #[test]
    fn tiers_are_ordered_without_being_added_or_dropped() {
        assert_eq!(
            ordered_tiers(["xhigh", "high", "medium", "low"]),
            ["low", "medium", "high", "xhigh"]
        );
        assert_eq!(
            ordered_tiers(["turbo", "high", "low", "high"]),
            ["low", "high", "turbo"]
        );
    }

    /// Claude Code 2.1.280's `list_models`, reduced: the alias names no
    /// version, and the CLI's own description is where "Opus 5.5" is.
    #[test]
    fn claude_aliases_carry_the_version_the_cli_names() {
        let details = claude_model_details(&json!({"models": [
            {"value": "opus[1m]", "displayName": "Opus (1M context)",
             "description": "Opus 5.5 with 1M context · Best for everyday, complex tasks",
             "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max"]},
            {"value": "haiku", "displayName": "Haiku",
             "description": "Haiku 4.5 · Fastest for quick answers", "supportedEffortLevels": null},
            {"value": "bare", "displayName": "  "}
        ]}));
        assert_eq!(details[0].id, "opus[1m]");
        assert_eq!(details[0].name.as_deref(), Some("Opus (1M context)"));
        assert!(
            details[0]
                .description
                .as_deref()
                .unwrap()
                .starts_with("Opus 5.5")
        );
        assert_eq!(
            details[2],
            AgentModel {
                id: "bare".to_owned(),
                aliases: None,
                name: None,
                description: None
            }
        );
    }

    #[test]
    fn codex_names_follow_its_listing() {
        let codex = codex_model_details(&json!({"data": [
            {"model": "gpt-a", "displayName": "GPT A", "description": "default", "hidden": false},
            {"model": "gpt-hidden", "displayName": "Hidden", "hidden": true}
        ]}));
        assert_eq!(codex.len(), 1);
        assert_eq!(codex[0].name.as_deref(), Some("GPT A"));
    }

    #[test]
    fn live_model_choices_take_the_agents_words_and_nothing_else() {
        let mut options = vec![
            SessionConfigOption {
                id: "model".to_owned(),
                name: "Model".to_owned(),
                description: None,
                category: Some("model".to_owned()),
                current_value: synchord_protocol::SessionConfigValue::String(String::new()),
                choices: ["", "gemini-3.8-flash-high", "unlisted"]
                    .into_iter()
                    .map(|value| synchord_protocol::SessionConfigChoice {
                        value: value.to_owned(),
                        name: if value.is_empty() {
                            "Agent default"
                        } else {
                            value
                        }
                        .to_owned(),
                        description: None,
                    })
                    .collect(),
                change_behavior: synchord_protocol::SessionConfigChangeBehavior::Live,
            },
            SessionConfigOption {
                id: "permission_mode".to_owned(),
                name: "Approval".to_owned(),
                description: None,
                category: None,
                current_value: synchord_protocol::SessionConfigValue::String(String::new()),
                choices: vec![synchord_protocol::SessionConfigChoice {
                    value: "gemini-3.8-flash-high".to_owned(),
                    name: "untouched".to_owned(),
                    description: None,
                }],
                change_behavior: synchord_protocol::SessionConfigChangeBehavior::Live,
            },
        ];
        name_model_choices(
            &mut options,
            &[model_detail(
                "gemini-3.8-flash-high",
                Some("Gemini 3.8 Flash (High)"),
                Some("Fast"),
            )],
        );
        let names: Vec<_> = options[0]
            .choices
            .iter()
            .map(|choice| (choice.name.as_str(), choice.description.as_deref()))
            .collect();
        assert_eq!(
            names,
            [
                ("Agent default", None),
                ("Gemini 3.8 Flash (High)", Some("Fast")),
                ("unlisted", None)
            ]
        );
        assert_eq!(options[1].choices[0].name, "untouched");
    }

    #[test]
    fn parses_claude_models_and_model_specific_efforts() {
        let (models, efforts, per_model) = parse_claude_catalog(&json!({"models": [
            {"value":"default","supportedEffortLevels":["low","high"]},
            {"value":"haiku"},
            {"value":"opus","supported_effort_levels":["high","max"]}
        ]}));
        assert_eq!(models, ["default", "haiku", "opus"]);
        assert_eq!(efforts, ["low", "high", "max"]);
        // The union is what every model between them supports; the per-model
        // answer is what each one actually does. Reported from use: choosing
        // `haiku` with an effort failed, because the union offered five and
        // haiku accepts none.
        assert_eq!(
            per_model
                .iter()
                .map(|entry| (entry.model.as_str(), entry.efforts.clone()))
                .collect::<Vec<_>>(),
            [
                ("default", vec!["low".to_owned(), "high".to_owned()]),
                ("haiku", Vec::new()),
                ("opus", vec!["high".to_owned(), "max".to_owned()]),
            ]
        );
    }

    /// Windows install measured 2026-10-25: the entry is under the user
    /// profile, `HOME` is unset, and the profile's name can hold a space.
    #[test]
    fn grok_on_windows_is_found_under_the_profile_without_a_home() {
        let root = tempfile::tempdir().unwrap();
        let entry_in = |home: &Path| {
            let bin = home.join(".grok").join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let entry = bin.join(if cfg!(windows) { "grok.exe" } else { "grok" });
            std::fs::write(&entry, b"").unwrap();
            entry
        };
        let profile = root.path().join("SAMPLE USER");
        let installed = entry_in(&profile);
        // A relative HOME is no home; the profile is.
        assert_eq!(
            managed_grok_entry([PathBuf::from("relative"), profile.clone()]),
            Some(installed)
        );
        let home = root.path().join("home");
        let first = entry_in(&home);
        assert_eq!(managed_grok_entry([home, profile]), Some(first));
        assert_eq!(managed_grok_entry([PathBuf::from("relative")]), None);
    }
}

#[cfg(test)]
mod discovery_detail_tests {
    use super::*;

    /// The override a failure names must be the one the launcher reads.
    ///
    /// Two lists would drift, and a diagnosis naming a variable nothing
    /// consults is worse than none. Proved from the source rather than by
    /// setting the variable: this crate denies `unsafe`, and `set_var` needs it
    /// under the 2024 edition.
    #[test]
    fn every_override_named_is_one_launch_for_actually_reads() {
        let source = include_str!("agent_registry.rs");
        let start = source.find("pub fn launch_for(").expect("the launcher");
        let end = source[start..].find("\n}\n").expect("its end") + start;
        let body = &source[start..end];

        let kinds = [
            AgentKind::Grok,
            AgentKind::Muse,
            AgentKind::Codex,
            AgentKind::Claude,
        ];
        for kind in kinds {
            let variable = path_override_name(kind);
            assert!(!variable.is_empty(), "{kind:?} has no override name");
            assert!(
                body.contains(&format!("var_os(\"{variable}\")")),
                "{variable} is named in the diagnosis but launch_for does not read it"
            );
        }
        // And nothing the launcher reads is left unnamed: an Agent whose
        // override exists but is never reported is the half of the drift the
        // loop above cannot see.
        let read = body.matches("SYNCHORD_").count();
        assert_eq!(
            read,
            kinds.len(),
            "launch_for reads {read} overrides but only {} are named",
            kinds.len()
        );
        // Antigravity's is its desktop server's, read where that is found.
        let variable = path_override_name(AgentKind::Antigravity);
        assert!(
            include_str!("antigravity_server/install.rs")
                .contains(&format!("var_os(\"{variable}\")")),
            "{variable} is named for Antigravity but its server is not found by it"
        );
    }

    #[test]
    fn the_diagnosis_says_what_was_looked_for_and_where() {
        let launch = launch_for(AgentKind::Codex);
        let detail = discovery_detail(AgentKind::Codex, &launch);
        assert_eq!(detail.path_override, "SYNCHORD_CODEX_PATH");
        assert!(!detail.command.is_empty());
        // The searched list is the real `PATH`, in order, rather than a
        // description of one.
        let expected: Vec<String> = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|entry| entry.to_string_lossy().into_owned())
            .collect();
        assert_eq!(detail.searched_path, expected);
    }
}

#[cfg(test)]
mod saved_discovery_tests {
    use super::*;

    fn descriptor(kind: AgentKind) -> AgentDescriptor {
        serde_json::from_value(json!({
            "id": kind, "name": "Fixture", "available": true,
            "capabilities": [], "models": ["m1"], "reasoningEfforts": []
        }))
        .unwrap()
    }

    #[test]
    fn a_saved_discovery_is_read_back_only_whole_and_by_the_version_that_wrote_it() {
        let root = tempfile::tempdir().unwrap();
        assert!(saved_discovery(root.path()).is_none(), "nothing saved yet");
        let agents: Vec<_> = crate::team::AGENTS
            .iter()
            .map(|kind| descriptor(*kind))
            .collect();
        save_discovery(root.path(), &agents);
        let (read, at) = saved_discovery(root.path()).expect("the saved discovery");
        assert_eq!(read, agents);
        assert!(at > 0);

        let file = root.path().join(DISCOVERY_FILE);
        let mut saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        saved["agentdVersion"] = json!("0.0.0-another");
        std::fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
        assert!(saved_discovery(root.path()).is_none(), "another version's");

        save_discovery(root.path(), &agents);
        let mut old: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        old.as_object_mut().unwrap().remove("schemaVersion");
        std::fs::write(&file, serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(
            saved_discovery(root.path()).is_none(),
            "a pre-retirement catalog must be refreshed even at the same package version"
        );

        save_discovery(root.path(), &agents[1..]);
        assert!(saved_discovery(root.path()).is_none(), "an Agent missing");
    }

    #[cfg(windows)]
    #[test]
    fn discovery_resolves_a_selected_junction_to_the_installation() {
        let root = tempfile::tempdir().unwrap();
        let installed = root.path().join("actual");
        std::fs::create_dir(&installed).unwrap();
        std::fs::write(installed.join("codex.exe"), "fixture, never executed").unwrap();
        crate::test_paths::directory_link(&installed, &root.path().join("selected"));
        let resolved =
            resolve_executable(root.path().join("selected/codex.exe").as_os_str()).unwrap();
        assert_eq!(
            resolved,
            std::fs::canonicalize(installed.join("codex.exe")).unwrap()
        );
    }
}
