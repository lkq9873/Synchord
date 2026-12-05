//! Maintenance for the closed built-in component catalog. No registry manifest
//! is an execution plan: package names, commands and activation paths live here.
mod native_install;

use crate::agent_registry::{launch_for, resolve_executable_entry};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};
use synchord_protocol::{
    AgentInstallLocation, AgentKind, AgentPath, AgentUpdateIssue as Issue,
    AgentUpdatePhase as Phase, AgentUpdateSnapshot, AgentUpdateTarget as Target,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    sync::{Mutex, watch},
    task::JoinHandle,
};

pub const TARGETS: [Target; 4] = [
    Target::CodexCli,
    Target::ClaudeCli,
    Target::AntigravityServer,
    Target::MuseCli,
];
const MUSE_CHANNEL: &str = "https://api.meta.ai/muse-code/channels/muse-stable";
/// The name every maintenance download gives itself. reqwest sends no
/// `User-Agent` of its own here, and a vendor CDN that walls UA-less
/// requests (Meta's lookaside answers an HTML page with a 200) otherwise serves that page as the reviewed file.
pub(super) const USER_AGENT: &str = concat!("Synchord/", env!("CARGO_PKG_VERSION"));
pub fn agent(target: Target) -> AgentKind {
    match target {
        Target::CodexCli => AgentKind::Codex,
        Target::ClaudeCli => AgentKind::Claude,
        Target::AntigravityServer => AgentKind::Antigravity,
        Target::MuseCli => AgentKind::Muse,
    }
}
fn name(target: Target) -> &'static str {
    match target {
        Target::CodexCli => "codex",
        Target::ClaudeCli => "claude",
        Target::AntigravityServer => "language_server",
        Target::MuseCli => "muse",
    }
}
fn package(target: Target) -> Option<&'static str> {
    match target {
        Target::CodexCli => Some("@openai/codex"),
        Target::ClaudeCli => Some("@anthropic-ai/claude-code"),
        _ => None,
    }
}
fn home() -> Result<PathBuf, Issue> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or(Issue::UnsupportedInstallation)
}
fn selected_entry(target: Target) -> Result<PathBuf, Issue> {
    if target == Target::AntigravityServer {
        if std::env::var_os("SYNCHORD_ANTIGRAVITY_SERVER_PATH").is_some() {
            return Err(Issue::UnsupportedInstallation);
        }
        return crate::antigravity_server::install::entry()
            .map_err(|_| Issue::UnsupportedInstallation);
    }
    match resolve_executable_entry(&launch_for(agent(target)).command) {
        Some(entry) => Ok(entry),
        None if matches!(
            target,
            Target::CodexCli | Target::ClaudeCli | Target::MuseCli
        ) =>
        {
            native_install::destination(target)
        }
        None => Err(Issue::NotFound),
    }
}
#[derive(Clone, Debug, PartialEq)]
struct Identity {
    path: PathBuf,
    len: u64,
    modified: SystemTime,
}
fn identity(path: &Path) -> Result<Identity, Issue> {
    let path = path.canonicalize().map_err(|_| Issue::NotFound)?;
    let meta = path.metadata().map_err(|_| Issue::NotFound)?;
    if !meta.is_file() {
        return Err(Issue::UnsupportedInstallation);
    }
    Ok(Identity {
        path,
        len: meta.len(),
        modified: meta
            .modified()
            .map_err(|_| Issue::UnsupportedInstallation)?,
    })
}
fn version(value: &str) -> Option<Vec<u64>> {
    if value.len() > 64 {
        return None;
    }
    let mut pieces = value.split("-R");
    let base = pieces.next()?;
    let mut result = base
        .split('.')
        .map(|s| {
            if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) {
                s.parse().ok()
            } else {
                None
            }
        })
        .collect::<Option<Vec<u64>>>()?;
    if result.len() != 3 {
        return None;
    }
    if let Some(build) = pieces.next() {
        result.extend(
            build
                .split('.')
                .map(|s| {
                    if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) {
                        s.parse().ok()
                    } else {
                        None
                    }
                })
                .collect::<Option<Vec<u64>>>()?,
        );
    }
    if pieces.next().is_some() {
        return None;
    }
    Some(result)
}
fn reported_version(text: &str) -> Option<String> {
    text.split_whitespace()
        .find_map(|s| version(s).map(|_| s.to_owned()))
}
fn phase(current: &str, latest: &str) -> Result<Phase, Issue> {
    let current = version(current).ok_or(Issue::InvalidReport)?;
    let latest = version(latest).ok_or(Issue::InvalidReport)?;
    Ok(if latest > current {
        Phase::Available
    } else {
        Phase::Current
    })
}
#[derive(Clone)]
struct Plan {
    target: Target,
    entry: PathBuf,
    identity: Option<Identity>,
    active: Option<Identity>,
    current: String,
    latest: String,
    report: Value,
    checked: Instant,
    native_installation: Option<native_install::Installation>,
}
fn antigravity_rollback_version() -> Option<String> {
    if std::env::var_os("SYNCHORD_ANTIGRAVITY_SERVER_PATH").is_some() {
        return None;
    }
    let home = crate::antigravity_server::install::home().ok()?;
    crate::antigravity_server::install::rollback_version_at(&home)
}
fn empty(target: Target) -> AgentUpdateSnapshot {
    AgentUpdateSnapshot {
        target,
        phase: Phase::Idle,
        check_id: None,
        current_version: None,
        target_version: None,
        executable_path: None,
        issue: None,
        installation_attempted: false,
        installation: None,
        install_location: None,
        rollback_version: (target == Target::AntigravityServer)
            .then(antigravity_rollback_version)
            .flatten(),
    }
}
/// Where a component that is not there yet will be put, for the person to
/// read before anything is fetched: the entry the check chose, and the
/// directory its vendor's installer keeps the program in (each measured in
/// an isolated home).
fn install_location(target: Target, entry: &Path) -> Option<AgentInstallLocation> {
    let files = match target {
        // An npm Codex keeps its program in the prefix's package, beside
        // the entry; a native Claude Code keeps its versions under the
        // profile `home` names on either system.
        Target::CodexCli if cfg!(windows) => entry
            .parent()?
            .join("node_modules")
            .join("@openai")
            .join("codex"),
        Target::CodexCli => home().ok()?.join(".codex/packages/standalone"),
        Target::ClaudeCli => home().ok()?.join(".local/share/claude"),
        // Muse Code's launcher fetches the program beside itself, and the
        // server is one file in its version's own directory.
        Target::MuseCli | Target::AntigravityServer => entry.parent()?.to_path_buf(),
    };
    Some(AgentInstallLocation {
        entry: AgentPath::new(entry.to_string_lossy().into_owned()).ok()?,
        files: AgentPath::new(files.to_string_lossy().into_owned()).ok()?,
    })
}
struct State {
    snapshot: AgentUpdateSnapshot,
    plan: Option<Plan>,
}
struct Job {
    target: Target,
    cancel: watch::Sender<bool>,
    handle: JoinHandle<()>,
}
pub struct AgentUpdater {
    states: Vec<(Target, Arc<Mutex<State>>)>,
    job: Mutex<Option<Job>>,
}
impl AgentUpdater {
    pub fn new() -> Self {
        Self {
            states: TARGETS
                .into_iter()
                .map(|t| {
                    (
                        t,
                        Arc::new(Mutex::new(State {
                            snapshot: empty(t),
                            plan: None,
                        })),
                    )
                })
                .collect(),
            job: Mutex::new(None),
        }
    }
    fn state(&self, target: Target) -> Arc<Mutex<State>> {
        Arc::clone(
            &self
                .states
                .iter()
                .find(|(t, _)| *t == target)
                .expect("closed target")
                .1,
        )
    }
    pub async fn snapshot(&self, target: Target) -> AgentUpdateSnapshot {
        let shared = self.state(target);
        let mut state = shared.lock().await;
        if target == Target::AntigravityServer
            && !matches!(
                state.snapshot.phase,
                Phase::Checking | Phase::Installing | Phase::Verifying
            )
        {
            if let Some(rb) = antigravity_rollback_version() {
                state.snapshot.rollback_version = Some(rb);
            } else if state.snapshot.phase != Phase::Failed {
                state.snapshot.rollback_version = None;
            }
        }
        state.snapshot.clone()
    }
    pub async fn installing(&self, kind: AgentKind) -> bool {
        let job = self.job.lock().await;
        if let Some(job) = job.as_ref() {
            let state = self.snapshot(job.target).await;
            agent(job.target) == kind && matches!(state.phase, Phase::Installing | Phase::Verifying)
        } else {
            false
        }
    }
    pub async fn reject(&self, target: Target, issue: Issue) -> AgentUpdateSnapshot {
        let shared = self.state(target);
        let mut state = shared.lock().await;
        if !matches!(
            state.snapshot.phase,
            Phase::Checking | Phase::Installing | Phase::Verifying
        ) {
            state.snapshot.issue = Some(issue);
        }
        state.snapshot.clone()
    }
    pub async fn check(&self, target: Target) -> AgentUpdateSnapshot {
        let mut job = self.job.lock().await;
        if job.as_ref().is_some_and(|j| !j.handle.is_finished()) {
            return self.reject(target, Issue::BusyUpdate).await;
        }
        let shared = self.state(target);
        let mut state = shared.lock().await;
        state.plan = None;
        state.snapshot = empty(target);
        state.snapshot.phase = Phase::Checking;
        state.snapshot.check_id = Some(uuid::Uuid::new_v4().to_string());
        let snapshot = state.snapshot.clone();
        drop(state);
        let (cancel, mut receiver) = watch::channel(false);
        *job = Some(Job {
            target,
            cancel,
            handle: tokio::spawn(async move {
                let result = inspect(target, &mut receiver).await;
                let mut state = shared.lock().await;
                match result {
                    Ok(plan) => {
                        state.snapshot.phase =
                            phase(&plan.current, &plan.latest).unwrap_or(Phase::Failed);
                        state.snapshot.current_version =
                            (plan.current != "0.0.0").then(|| plan.current.clone());
                        state.snapshot.target_version = Some(plan.latest.clone());
                        state.snapshot.executable_path =
                            plan.identity.as_ref().and_then(|identity| {
                                AgentPath::new(identity.path.to_string_lossy().into_owned()).ok()
                            });
                        state.snapshot.installation = plan
                            .native_installation
                            .as_ref()
                            .map(|native| native.offer.clone());
                        state.snapshot.install_location = plan
                            .identity
                            .is_none()
                            .then(|| install_location(target, &plan.entry))
                            .flatten();
                        if target == Target::AntigravityServer {
                            state.snapshot.rollback_version = antigravity_rollback_version();
                        }
                        if plan
                            .native_installation
                            .as_ref()
                            .is_some_and(|native| !native.offer.missing_prerequisites.is_empty())
                        {
                            state.snapshot.phase = Phase::Failed;
                            state.snapshot.issue = Some(Issue::UnsupportedInstallation);
                        }
                        if state.snapshot.phase == Phase::Available {
                            state.plan = Some(plan);
                        }
                    }
                    Err(issue) => {
                        state.snapshot.phase = Phase::Failed;
                        state.snapshot.issue = Some(issue);
                    }
                }
            }),
        });
        snapshot
    }
    pub async fn apply(&self, target: Target, check_id: &str) -> AgentUpdateSnapshot {
        let mut job = self.job.lock().await;
        if job.as_ref().is_some_and(|j| !j.handle.is_finished()) {
            return self.reject(target, Issue::BusyUpdate).await;
        }
        let shared = self.state(target);
        let mut state = shared.lock().await;
        let plan = state.plan.take().filter(|p| {
            state.snapshot.phase == Phase::Available
                && state.snapshot.check_id.as_deref() == Some(check_id)
                && p.checked.elapsed() < Duration::from_secs(600)
        });
        let Some(plan) = plan else {
            state.snapshot.phase = Phase::Failed;
            state.snapshot.issue = Some(Issue::StaleCheck);
            return state.snapshot.clone();
        };
        state.snapshot.phase = Phase::Installing;
        state.snapshot.issue = None;
        let snapshot = state.snapshot.clone();
        drop(state);
        let (cancel, mut receiver) = watch::channel(false);
        *job = Some(Job {
            target,
            cancel,
            handle: tokio::spawn(async move {
                let result = install(&plan, &shared, &mut receiver).await;
                let mut state = shared.lock().await;
                match result {
                    Ok(()) => {
                        state.snapshot.phase = Phase::Succeeded;
                        state.snapshot.current_version = Some(plan.latest.clone());
                        let installed_entry = if target == Target::AntigravityServer {
                            crate::antigravity_server::install::home()
                                .ok()
                                .map(|h| {
                                    crate::antigravity_server::install::entry_at_version(
                                        &h,
                                        &plan.latest,
                                    )
                                })
                                .unwrap_or_else(|| plan.entry.clone())
                        } else {
                            plan.entry.clone()
                        };
                        state.snapshot.executable_path = installed_entry
                            .canonicalize()
                            .ok()
                            .and_then(|p| AgentPath::new(p.to_string_lossy().into_owned()).ok());
                        if target == Target::AntigravityServer {
                            state.snapshot.rollback_version = antigravity_rollback_version();
                        }
                        drop(state);
                        // Verified: the version it replaced has served its
                        // purpose once nothing runs from it.
                        crate::old_versions::prune_and_log(crate::old_versions::home()).await;
                    }
                    Err(issue) => {
                        state.snapshot.phase = Phase::Failed;
                        state.snapshot.issue = Some(issue);
                        if target == Target::AntigravityServer {
                            state.snapshot.rollback_version = antigravity_rollback_version()
                                .or_else(|| state.snapshot.current_version.clone());
                        }
                    }
                }
            }),
        });
        snapshot
    }
    pub async fn rollback(&self, target: Target) -> AgentUpdateSnapshot {
        let job = self.job.lock().await;
        if job.as_ref().is_some_and(|j| !j.handle.is_finished()) {
            drop(job);
            return self.reject(target, Issue::BusyUpdate).await;
        }
        drop(job);
        if target != Target::AntigravityServer
            || std::env::var_os("SYNCHORD_ANTIGRAVITY_SERVER_PATH").is_some()
        {
            return self.reject(target, Issue::UnsupportedInstallation).await;
        }
        let Ok(home) = crate::antigravity_server::install::home() else {
            return self.reject(target, Issue::UnsupportedInstallation).await;
        };
        let shared = self.state(target);
        let can_rollback = {
            let state = shared.lock().await;
            crate::antigravity_server::install::rollback_version_at(&home).is_some()
                || (state.snapshot.phase == Phase::Failed
                    && state.snapshot.current_version.is_some())
        };
        if !can_rollback {
            let mut state = shared.lock().await;
            state.snapshot.phase = Phase::Failed;
            state.snapshot.issue = Some(Issue::UnsupportedInstallation);
            return state.snapshot.clone();
        }
        let (_cancel, mut receiver) = watch::channel(false);
        let outcome = crate::antigravity_server::install::rollback(&home, &mut receiver).await;
        let mut state = shared.lock().await;
        state.plan = None;
        state.snapshot.check_id = Some(uuid::Uuid::new_v4().to_string());
        state.snapshot.installation_attempted = true;
        state.snapshot.install_location = None;
        match outcome {
            Ok((path, restored_version)) => {
                state.snapshot.phase = Phase::Succeeded;
                state.snapshot.issue = None;
                state.snapshot.current_version = Some(restored_version.clone());
                state.snapshot.target_version = Some(restored_version);
                state.snapshot.executable_path = path
                    .canonicalize()
                    .ok()
                    .or(Some(path))
                    .and_then(|p| AgentPath::new(p.to_string_lossy().into_owned()).ok());
                state.snapshot.rollback_version = antigravity_rollback_version();
            }
            Err(_) => {
                state.snapshot.phase = Phase::Failed;
                state.snapshot.issue = Some(Issue::VerificationFailed);
                state.snapshot.rollback_version = antigravity_rollback_version();
            }
        }
        state.snapshot.clone()
    }
    pub async fn shutdown(&self) {
        if let Some(job) = self.job.lock().await.take() {
            let _ = job.cancel.send(true);
            let _ = job.handle.await;
        }
    }
}
async fn json_at(url: &str, cancel: &mut watch::Receiver<bool>) -> Result<Value, Issue> {
    let client = reqwest::Client::builder()
        .https_only(true)
        .user_agent(USER_AGENT)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| Issue::CheckFailed)?;
    let read = async {
        let mut response = client
            .get(url)
            .send()
            .await
            .map_err(|_| Issue::CheckFailed)?
            .error_for_status()
            .map_err(|_| Issue::CheckFailed)?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Issue::CheckFailed)? {
            if bytes.len() + chunk.len() > 1024 * 1024 {
                return Err(Issue::InvalidReport);
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| Issue::InvalidReport)
    };
    tokio::select! { result = read => result, _ = cancel.changed() => Err(Issue::Interrupted) }
}
async fn published(target: Target, cancel: &mut watch::Receiver<bool>) -> Result<Value, Issue> {
    if target == Target::AntigravityServer {
        let releases = json_at(crate::antigravity_server::install::RELEASES, cancel).await?;
        return crate::antigravity_server::install::latest_report(&releases)
            .map_err(|_| Issue::InvalidReport);
    }
    let url = if let Some(package) = package(target) {
        format!(
            "https://registry.npmjs.org/{}/latest",
            package.replace('/', "%2f")
        )
    } else if target == Target::MuseCli {
        MUSE_CHANNEL.into()
    } else {
        return Err(Issue::UnsupportedInstallation);
    };
    let report = json_at(&url, cancel).await?;
    let latest = report
        .get("version")
        .and_then(Value::as_str)
        .ok_or(Issue::InvalidReport)?;
    version(latest).ok_or(Issue::InvalidReport)?;
    if let Some(package) = package(target) {
        if report.get("name").and_then(Value::as_str) != Some(package)
            || !report
                .pointer("/dist/integrity")
                .and_then(Value::as_str)
                .is_some_and(|s| s.starts_with("sha512-"))
        {
            return Err(Issue::InvalidReport);
        }
        // Only immutable, relevant metadata belongs in a reviewed plan.
        return Ok(
            serde_json::json!({"version":latest, "integrity":report.pointer("/dist/integrity"), "dependencies":report.get("dependencies"), "optionalDependencies":report.get("optionalDependencies")}),
        );
    }
    Ok(report)
}
/// The program the launcher keeps beside the entry: `muse-bin-<version>`
/// on Unix, `muse-bin-<version>.exe` on Windows (both measured;
/// 2026-10-25/26).
fn muse_binary_name_for(full: &str, windows: bool) -> String {
    if windows {
        format!("muse-bin-{full}.exe")
    } else {
        format!("muse-bin-{full}")
    }
}
fn muse_binary_name(full: &str) -> String {
    muse_binary_name_for(full, cfg!(windows))
}
fn muse_active(entry: &Path) -> Result<(String, Identity), Issue> {
    let dir = entry.parent().ok_or(Issue::UnsupportedInstallation)?;
    let raw =
        std::fs::read(dir.join(".muse-version")).map_err(|_| Issue::UnsupportedInstallation)?;
    if raw.len() > 80 {
        return Err(Issue::InvalidReport);
    }
    let full = std::str::from_utf8(&raw)
        .map_err(|_| Issue::InvalidReport)?
        .trim();
    if !full.contains("-R") || version(full).is_none() {
        return Err(Issue::InvalidReport);
    }
    Ok((
        full.to_owned(),
        identity(&dir.join(muse_binary_name(full)))?,
    ))
}
fn owned_entry(target: Target, entry: &Path) -> Result<(), Issue> {
    // On Windows each Agent has one layout of its own to maintain: Muse
    // Code's `muse.cmd` shim (whose directory `muse_active` then
    // validates), Claude Code's native `.local\bin\claude.exe`, and Codex's
    // npm `codex.cmd` with its package beside it. Anything else found there
    // -- a standalone Codex, an npm Claude, a copy in a place of the
    // person's own -- is not ours to replace.
    if cfg!(windows) {
        return match target {
            Target::MuseCli if native_install::is_windows_vendor_entry(entry) => Ok(()),
            Target::ClaudeCli if native_install::is_windows_claude_entry(entry) => Ok(()),
            Target::CodexCli if native_install::is_windows_codex_npm_entry(entry) => Ok(()),
            _ => Err(Issue::UnsupportedInstallation),
        };
    }
    // Existing native installations and managed components use these stable
    // entries. Fixed version paths and Desktop-bundled programs are not ours.
    let expected = home()?.join(".local/bin").join(name(target));
    if !cfg!(unix) || entry != expected {
        return Err(Issue::UnsupportedInstallation);
    }
    if let Some(package) = package(target) {
        if !entry.is_symlink() {
            return Err(Issue::UnsupportedInstallation);
        }
        let resolved = entry.canonicalize().map_err(|_| Issue::NotFound)?;
        let root = home()?.join(".local/lib");
        let managed = component_root(&root.join("synchord/agents"), target);
        if !resolved.starts_with(root.join("node_modules").join(package))
            && !resolved.starts_with(managed)
            && !native_install::is_native(target, entry)
            && !(target == Target::ClaudeCli
                && resolved.starts_with(home()?.join(".local/share/claude/versions")))
        {
            return Err(Issue::UnsupportedInstallation);
        }
    }
    Ok(())
}
async fn installed_version(
    entry: &Path,
    cancel: &mut watch::Receiver<bool>,
) -> Result<String, Issue> {
    let mut command = Command::new(entry);
    command
        .arg("--version")
        .env("MUSE_NO_AUTO_UPDATE", "1")
        .env("DISABLE_AUTOUPDATER", "1");
    let output = run(command, 20, cancel).await?;
    reported_version(std::str::from_utf8(&output).map_err(|_| Issue::InvalidReport)?)
        .ok_or(Issue::InvalidReport)
}
async fn inspect(target: Target, cancel: &mut watch::Receiver<bool>) -> Result<Plan, Issue> {
    // Published release metadata precedes the installed-version observation.
    let report = published(target, cancel).await?;
    let latest = report
        .get("version")
        .and_then(Value::as_str)
        .ok_or(Issue::InvalidReport)?
        .to_owned();
    let entry = selected_entry(target)?;
    if target == Target::AntigravityServer {
        let home = crate::antigravity_server::install::home()
            .map_err(|_| Issue::UnsupportedInstallation)?;
        let (entry, identity, current) =
            match crate::antigravity_server::install::installed_at(&home).await {
                Ok((installed_path, version)) => (
                    installed_path.clone(),
                    Some(identity(&installed_path)?),
                    version,
                ),
                Err(error) if error == crate::antigravity_server::install::MISSING => (
                    crate::antigravity_server::install::entry_at_version(&home, &latest),
                    None,
                    "0.0.0".into(),
                ),
                Err(_) => return Err(Issue::VerificationFailed),
            };
        return Ok(Plan {
            target,
            identity,
            entry,
            active: None,
            current,
            latest,
            report,
            checked: Instant::now(),
            native_installation: None,
        });
    }
    if matches!(
        target,
        Target::CodexCli | Target::ClaudeCli | Target::MuseCli
    ) && !entry.exists()
    {
        // A dangling entry or an intentional override is not a fresh install.
        if std::fs::symlink_metadata(&entry).is_ok()
            || native_install::destination(target)? != entry
        {
            return Err(Issue::UnsupportedInstallation);
        }
        let native = native_install::review(target, &latest, &entry, cancel).await?;
        return Ok(Plan {
            target,
            entry,
            identity: None,
            active: None,
            current: "0.0.0".into(),
            latest,
            report,
            checked: Instant::now(),
            native_installation: Some(native),
        });
    }
    owned_entry(target, &entry)?;
    let before = identity(&entry)?;
    let observed = installed_version(&entry, cancel).await?;
    let (current, active) = if target == Target::MuseCli {
        let (full, active) = muse_active(&entry)?;
        if !full.starts_with(&format!("{observed}-R")) && full != observed {
            return Err(Issue::InvalidReport);
        }
        (full, Some(active))
    } else {
        (observed, None)
    };
    if identity(&entry)? != before {
        return Err(Issue::StaleCheck);
    }
    let available = phase(&current, &latest)? == Phase::Available;
    // A current native Agent needs no installer or its download prerequisites.
    let native_installation = if available && native_install::is_native(target, &entry) {
        Some(native_install::review(target, &latest, &entry, cancel).await?)
    } else {
        None
    };
    Ok(Plan {
        target,
        entry,
        identity: Some(before),
        active,
        current,
        latest,
        report,
        checked: Instant::now(),
        native_installation,
    })
}
fn unchanged(plan: &Plan) -> Result<(), Issue> {
    if plan.target == Target::AntigravityServer {
        if std::env::var_os("SYNCHORD_ANTIGRAVITY_SERVER_PATH").is_some() {
            return Err(Issue::UnsupportedInstallation);
        }
        let candidate = crate::antigravity_server::install::selected()
            .map_err(|_| Issue::UnsupportedInstallation)?;
        if plan.identity.is_some() {
            if candidate != plan.entry || identity(&plan.entry).ok() != plan.identity {
                return Err(Issue::StaleCheck);
            }
        } else if candidate.exists() || plan.entry.exists() {
            return Err(Issue::StaleCheck);
        }
        return Ok(());
    }
    if selected_entry(plan.target)? != plan.entry || identity(&plan.entry).ok() != plan.identity {
        return Err(Issue::StaleCheck);
    }
    if let Some(active) = &plan.active {
        let (version, current) = muse_active(&plan.entry)?;
        if &current != active || version != plan.current {
            return Err(Issue::StaleCheck);
        }
    }
    Ok(())
}
async fn install(
    plan: &Plan,
    shared: &Mutex<State>,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(), Issue> {
    unchanged(plan)?;
    if published(plan.target, cancel).await? != plan.report {
        return Err(Issue::StaleCheck);
    }
    unchanged(plan)?;
    if plan.target == Target::AntigravityServer {
        let home = crate::antigravity_server::install::home()
            .map_err(|_| Issue::UnsupportedInstallation)?;
        shared.lock().await.snapshot.installation_attempted = true;
        let dest = crate::antigravity_server::install::download_version(
            &home,
            &plan.report,
            || {
                if let Ok(mut guard) = shared.try_lock() {
                    guard.snapshot.phase = Phase::Verifying;
                }
            },
            cancel,
        )
        .await
        .map_err(|err| {
            if *cancel.borrow() {
                Issue::Interrupted
            } else if err.starts_with("VERIFICATION_FAILED:")
                || err.contains("checksum")
                || err.contains("CRC32C")
                || err.contains("executable")
            {
                Issue::VerificationFailed
            } else {
                Issue::UpdateFailed
            }
        })?;
        shared.lock().await.snapshot.phase = Phase::Verifying;
        return crate::antigravity_server::install::verified(dest)
            .await
            .map_err(|_| Issue::VerificationFailed);
    }
    let root = home()?.join(".local/lib/synchord/agents");
    std::fs::create_dir_all(&root).map_err(|_| Issue::UpdateFailed)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join(".update.lock"))
        .map_err(|_| Issue::UpdateFailed)?;
    fs2::FileExt::try_lock_exclusive(&lock).map_err(|_| Issue::BusyUpdate)?;
    if let Some(native) = &plan.native_installation {
        return native_install::install(plan, native, shared, cancel).await;
    }
    shared.lock().await.snapshot.installation_attempted = true;
    if package(plan.target).is_some() {
        install_managed(plan, &root, shared, cancel).await
    } else {
        // Muse Code's launcher installs the channel's release itself.
        let mut command = Command::new(&plan.entry);
        command
            .env("MUSE_LAUNCHER_INSTALL", "1")
            .env("MUSE_CHANNEL_URL", MUSE_CHANNEL);
        run(command, 300, cancel).await?;
        shared.lock().await.snapshot.phase = Phase::Verifying;
        let full = muse_active(&plan.entry)?.0;
        let observed = installed_version(&plan.entry, cancel).await?;
        if full != observed && !full.starts_with(&format!("{observed}-R")) {
            return Err(Issue::VerificationFailed);
        }
        if full != plan.latest {
            return Err(Issue::VerificationFailed);
        }
        Ok(())
    }
}
fn component_root(root: &Path, target: Target) -> PathBuf {
    let agent = match agent(target) {
        AgentKind::Codex => "codex",
        AgentKind::Claude => "claude",
        AgentKind::Antigravity => "antigravity",
        _ => "muse",
    };
    root.join(agent).join("cli")
}
async fn install_managed(
    plan: &Plan,
    root: &Path,
    shared: &Mutex<State>,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(), Issue> {
    let parent = component_root(root, plan.target);
    std::fs::create_dir_all(&parent).map_err(|_| Issue::UpdateFailed)?;
    let dest = parent.join(&plan.latest);
    // Never overwrite an earlier generation, including a partially verified one.
    if dest.exists() {
        return Err(Issue::UnsupportedInstallation);
    }
    let stage = parent.join(format!(".staging-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&stage).map_err(|_| Issue::UpdateFailed)?;
    let result = stage_and_activate(plan, &stage, &dest, shared, cancel).await;
    // stage is a freshly created, fixed-parent directory; remove_dir_all does
    // not follow package symlinks. Prior versions and vendor data stay in place.
    if stage.exists() {
        let _ = std::fs::remove_dir_all(&stage);
    }
    result
}
async fn stage_and_activate(
    plan: &Plan,
    stage: &Path,
    dest: &Path,
    shared: &Mutex<State>,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(), Issue> {
    let Some(package) = package(plan.target) else {
        return Err(Issue::UnsupportedInstallation);
    };
    let relative = {
        let npm = resolve_executable_entry(std::ffi::OsStr::new("npm"))
            .ok_or(Issue::UnsupportedInstallation)?;
        let mut command = Command::new(npm);
        command
            .env("npm_config_engine_strict", "true")
            .env("npm_config_fetch_retries", "1");
        command
            .current_dir(stage)
            .args(["install", "--prefix"])
            .arg(stage)
            .args([
                "--no-audit",
                "--no-fund",
                "--save-exact",
                "--registry=https://registry.npmjs.org",
                "--userconfig=/dev/null",
                "--globalconfig",
            ])
            .arg(stage.join(".npmrc-global"))
            .arg(format!("{package}@{}", plan.latest));
        // A clean package root avoids project scripts and config. npm verifies
        // package integrity; the reviewed top-level integrity is checked below.
        run(command, 300, cancel).await?;
        let lock: Value = serde_json::from_slice(
            &std::fs::read(stage.join("package-lock.json"))
                .map_err(|_| Issue::VerificationFailed)?,
        )
        .map_err(|_| Issue::VerificationFailed)?;
        let key = format!("node_modules/{package}");
        if lock
            .get("packages")
            .and_then(|v| v.get(&key))
            .and_then(|v| v.get("integrity"))
            != plan.report.get("integrity")
        {
            return Err(Issue::VerificationFailed);
        }
        PathBuf::from("node_modules/.bin").join(name(plan.target))
    };
    shared.lock().await.snapshot.phase = Phase::Verifying;
    if installed_version(&stage.join(&relative), cancel).await? != plan.latest {
        return Err(Issue::VerificationFailed);
    }
    unchanged(plan)?;
    if *cancel.borrow() {
        return Err(Issue::Interrupted);
    }
    std::fs::rename(stage, dest).map_err(|_| Issue::UpdateFailed)?;
    // The old generation is never deleted, so a failed verification restores
    // the exact prior link. No asynchronous work runs within activation.
    let previous = std::fs::read_link(&plan.entry).map_err(|_| Issue::UpdateFailed)?;
    replace_link(&plan.entry, &dest.join(&relative))?;
    let verified = installed_version(&plan.entry, cancel).await;
    if verified.as_deref() != Ok(plan.latest.as_str()) {
        // Restore only a link still pointing at this attempt, so another
        // application's replacement is never overwritten during rollback.
        if std::fs::read_link(&plan.entry).ok().as_deref() == Some(dest.join(&relative).as_path()) {
            replace_link(&plan.entry, &previous)?;
        }
        return Err(Issue::VerificationFailed);
    }
    Ok(())
}

fn replace_link(entry: &Path, target: &Path) -> Result<(), Issue> {
    #[cfg(unix)]
    {
        let temporary = entry.with_file_name(format!(
            ".{}-{}",
            entry.file_name().unwrap_or_default().to_string_lossy(),
            uuid::Uuid::new_v4()
        ));
        std::os::unix::fs::symlink(target, &temporary).map_err(|_| Issue::UpdateFailed)?;
        let result = std::fs::rename(&temporary, entry).map_err(|_| Issue::UpdateFailed);
        if result.is_err() {
            let _ = std::fs::remove_file(temporary);
        }
        result
    }
    #[cfg(not(unix))]
    {
        let _ = (entry, target);
        Err(Issue::UnsupportedInstallation)
    }
}
async fn bounded(reader: impl AsyncRead + Unpin) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(128 * 1024 + 1).read_to_end(&mut bytes).await?;
    if bytes.len() > 128 * 1024 {
        return Err(std::io::Error::other("maintenance output limit"));
    }
    Ok(bytes)
}
/// Whether a program the installers need is on this service's PATH.
pub(crate) fn has_command(name: &str) -> bool {
    native_install::has_command(name)
}
pub(crate) async fn run(
    mut command: Command,
    seconds: u64,
    cancel: &mut watch::Receiver<bool>,
) -> Result<Vec<u8>, Issue> {
    if *cancel.borrow() {
        return Err(Issue::Interrupted);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child =
        crate::process_tree::ProcessTree::spawn(&mut command).map_err(|_| Issue::UpdateFailed)?;
    let stdout = child.stdout().ok_or(Issue::UpdateFailed)?;
    let stderr = child.stderr().ok_or(Issue::UpdateFailed)?;
    let result = {
        let read = async {
            let (out, _, status) = tokio::try_join!(bounded(stdout), bounded(stderr), child.wait())
                .map_err(|_| Issue::UpdateFailed)?;
            if status.success() {
                Ok(out)
            } else {
                Err(Issue::UpdateFailed)
            }
        };
        tokio::select! { result = tokio::time::timeout(Duration::from_secs(seconds), read) => result.unwrap_or(Err(Issue::TimedOut)), _ = cancel.changed() => Err(Issue::Interrupted) }
    };
    if result.is_err() {
        child.start_kill();
        let _ = child.wait().await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    /// What a person is told before an install: the entry the check chose,
    /// and the directory each vendor's installer was measured to fill.
    #[test]
    fn a_missing_component_says_where_it_will_be_put() {
        let home = home().unwrap();
        let said = |target, entry: &Path| {
            let location = install_location(target, entry).unwrap();
            (
                PathBuf::from(location.entry.as_str()),
                PathBuf::from(location.files.as_str()),
            )
        };
        let bin = home.join(".local/bin");
        // On Windows Codex is kept by npm: its package in the entry's prefix.
        let codex_files = if cfg!(windows) {
            bin.join("node_modules").join("@openai").join("codex")
        } else {
            home.join(".codex/packages/standalone")
        };
        assert_eq!(
            said(Target::CodexCli, &bin.join("codex")),
            (bin.join("codex"), codex_files)
        );
        assert_eq!(
            said(Target::ClaudeCli, &bin.join("claude")),
            (bin.join("claude"), home.join(".local/share/claude"))
        );
        // Muse Code's program lies beside its launcher.
        assert_eq!(
            said(Target::MuseCli, &bin.join("muse")),
            (bin.join("muse"), bin.clone())
        );
        let server = crate::antigravity_server::install::entry_at(&home);
        assert_eq!(
            said(Target::AntigravityServer, &server),
            (server.clone(), server.parent().unwrap().to_path_buf())
        );
        // What is no absolute place is not said at all.
        assert_eq!(install_location(Target::MuseCli, Path::new("muse")), None);
    }
    #[test]
    fn muse_program_beside_the_entry_is_named_for_its_platform() {
        assert_eq!(
            muse_binary_name_for("1.4.13-R6996.1", false),
            "muse-bin-1.4.13-R6996.1"
        );
        assert_eq!(
            muse_binary_name_for("1.4.13-R6996.1", true),
            "muse-bin-1.4.13-R6996.1.exe"
        );
    }
    #[test]
    fn full_build_versions_are_compared_without_commands_or_downgrades() {
        assert_eq!(
            phase("1.0.3-R2198.1", "1.0.3-R2200.1"),
            Ok(Phase::Available)
        );
        assert_eq!(phase("1.10.0", "1.9.9"), Ok(Phase::Current));
        for value in [
            "1.0.0;command",
            "1.0",
            "../1.0.0",
            "1.0.0-alpha.2",
            "1.0.0-R1-R2",
        ] {
            assert!(version(value).is_none());
        }
        assert_eq!(
            reported_version("codex-cli 0.155.1"),
            Some("0.155.1".into())
        );
        assert!(
            serde_json::from_value::<synchord_protocol::ApplyAgentUpdateParams>(
                serde_json::json!({"target":"codex_cli","checkId":"x","command":"arbitrary"})
            )
            .is_err()
        );
        assert_eq!(
            TARGETS
                .iter()
                .filter(|t| agent(**t) == AgentKind::Codex)
                .count(),
            1
        );
    }
    #[tokio::test]
    async fn applying_without_a_review_fails_without_installation() {
        let updater = AgentUpdater::new();
        for target in TARGETS {
            let result = updater.apply(target, "invented").await;
            assert_eq!(result.issue, Some(Issue::StaleCheck));
            assert!(!result.installation_attempted);
        }
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn maintenance_children_are_bounded_and_cancelled() {
        let (sender, mut receiver) = watch::channel(false);
        let mut excessive = Command::new("/bin/sh");
        excessive.args(["-c", "head -c 150000 /dev/zero"]);
        assert_eq!(
            run(excessive, 2, &mut receiver).await,
            Err(Issue::UpdateFailed)
        );
        let mut wait = Command::new("/bin/sh");
        wait.args(["-c", "sleep 30 & wait"]);
        let task = tokio::spawn(async move { run(wait, 30, &mut receiver).await });
        tokio::time::sleep(Duration::from_millis(30)).await;
        sender.send(true).unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), task)
                .await
                .unwrap()
                .unwrap(),
            Err(Issue::Interrupted)
        );
    }
    #[cfg(unix)]
    #[test]
    fn activating_a_version_retains_the_previous_target() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("old");
        let new = root.path().join("new");
        let entry = root.path().join("agent");
        std::fs::write(&old, b"old").unwrap();
        std::fs::write(&new, b"new").unwrap();
        std::os::unix::fs::symlink(&old, &entry).unwrap();
        replace_link(&entry, &new).unwrap();
        assert_eq!(std::fs::read(&entry).unwrap(), b"new");
        assert_eq!(std::fs::read(&old).unwrap(), b"old");
    }
    #[tokio::test]
    async fn rollback_rejects_unsupported_targets() {
        let updater = AgentUpdater::new();
        for target in [Target::CodexCli, Target::ClaudeCli, Target::MuseCli] {
            let result = updater.rollback(target).await;
            assert_eq!(result.issue, Some(Issue::UnsupportedInstallation));
            assert!(!result.installation_attempted);
        }
    }
}
