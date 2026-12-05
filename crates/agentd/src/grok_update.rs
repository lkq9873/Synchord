//! One concrete native updater, with no shell scripts or credential ownership.
//! Source contract: xai-org/grok-build 75810042, auto_update.rs/run_update.
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use serde::Deserialize;
use synchord_protocol::{
    AgentKind, AgentPath, AgentUpdateIssue as Issue, AgentUpdatePhase as Phase, GrokUpdateSnapshot,
};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;

use crate::agent_registry::{launch_for, resolve_executable_entry};

mod fresh;

const CHECK_TIMEOUT: Duration = Duration::from_secs(20);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(300);
const PLAN_TTL: Duration = Duration::from_secs(600);
const OUTPUT_LIMIT: u64 = 64 * 1024;

/// Grok Build updates itself in the background while `grok agent stdio` runs
/// with automatic updates on, its default. Two seconds connected were enough,
/// the download going on by itself, and with the 2.x channel set up it turned
/// 1.0.97 into 2.0.6. Nothing asked. Synchord updates it from
/// Agent updates, so every one it starts is told not to.
pub(crate) fn no_self_update() -> (String, String) {
    ("GROK_DISABLE_AUTOUPDATER".to_owned(), "1".to_owned())
}

/// What `grok update --check --json` reports. 1.x names its installer and its
/// channel. 2.x names neither, and has `installedVersion` (2.0.5).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct NativeStatus {
    current_version: String,
    latest_version: Option<String>,
    update_available: bool,
    #[serde(default)]
    installer: Option<String>,
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    installed_version: Option<String>,
    /// The channel a 1.x is set to move to. Its report then has neither an
    /// installer nor a channel, and its latest version is 2.x (1.0.97).
    #[serde(default)]
    switch_to: Option<String>,
    /// Null until Grok Build's own setting is written: a fresh install
    /// reports none (1.0.52), and none is not "off".
    #[serde(default)]
    auto_update: Option<bool>,
    error: Option<String>,
}

fn stable_version(value: &str) -> Option<[u64; 3]> {
    let parts: Vec<_> = value.split('.').collect();
    if parts.len() != 3
        || parts.iter().any(|p| {
            p.is_empty()
                || (p.len() > 1 && p.starts_with('0'))
                || !p.bytes().all(|c| c.is_ascii_digit())
        })
    {
        return None;
    }
    Some([
        parts[0].parse().ok()?,
        parts[1].parse().ok()?,
        parts[2].parse().ok()?,
    ])
}

fn validate_report(report: &NativeStatus) -> Result<Phase, Issue> {
    if report.error.is_some() {
        return Err(Issue::CheckFailed);
    }
    if report.switch_to.is_some() {
        return Err(Issue::MajorVersion);
    }
    let current = stable_version(&report.current_version).ok_or(Issue::InvalidReport)?;
    match (
        &report.installer,
        &report.channel,
        &report.installed_version,
    ) {
        (Some(installer), _, _) if installer != "internal" => {
            return Err(Issue::UnsupportedInstallation);
        }
        (Some(_), Some(channel), _) if channel != "stable" => {
            return Err(Issue::UnsupportedChannel);
        }
        (Some(_), Some(_), _) => {}
        // 2.x: its updater reads only the channel that installed it.
        (None, None, Some(installed))
            if current[0] >= 2 && *installed == report.current_version => {}
        _ => return Err(Issue::InvalidReport),
    }
    let latest = report
        .latest_version
        .as_deref()
        .and_then(stable_version)
        .ok_or(Issue::InvalidReport)?;
    if latest[0] != current[0] {
        return Err(Issue::MajorVersion);
    }
    match latest.cmp(&current) {
        std::cmp::Ordering::Greater if report.update_available => Ok(Phase::Available),
        std::cmp::Ordering::Equal if !report.update_available => Ok(Phase::Current),
        // The native policy can offer rollbacks. This GUI does not authorize one.
        _ => Err(Issue::InvalidReport),
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Identity {
    resolved: PathBuf,
    size: u64,
    modified: SystemTime,
}

fn identity(entry: &Path) -> Result<Identity, Issue> {
    let resolved = entry.canonicalize().map_err(|_| Issue::NotFound)?;
    let metadata = resolved.metadata().map_err(|_| Issue::NotFound)?;
    if !metadata.is_file() {
        return Err(Issue::NotFound);
    }
    Ok(Identity {
        resolved,
        size: metadata.len(),
        modified: metadata
            .modified()
            .map_err(|_| Issue::UnsupportedInstallation)?,
    })
}

pub(crate) fn grok_home() -> Option<PathBuf> {
    std::env::var_os("GROK_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|home| PathBuf::from(home).join(".grok"))
        })
        .filter(|path| path.is_absolute())
}

fn normalized_entry(path: &Path) -> Option<PathBuf> {
    Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?))
}

/// A user-selected version file or wrapper must not update some other install.
/// Follow a bounded link chain and require the native managed launch entry.
fn follows_managed_entry(entry: &Path, home: &Path) -> bool {
    let Some(managed) =
        normalized_entry(
            &home
                .join("bin")
                .join(if cfg!(windows) { "grok.exe" } else { "grok" }),
        )
    else {
        return false;
    };
    let mut path = entry.to_owned();
    for _ in 0..16 {
        let Some(normalized) = normalized_entry(&path) else {
            return false;
        };
        if normalized == managed {
            return true;
        }
        let Ok(target) = path.read_link() else {
            return false;
        };
        path = if target.is_absolute() {
            target
        } else {
            path.parent().unwrap_or(Path::new(".")).join(target)
        };
    }
    false
}

#[derive(Clone)]
struct Plan {
    entry: PathBuf,
    identity: Identity,
    report: NativeStatus,
    checked: Instant,
}

struct State {
    snapshot: GrokUpdateSnapshot,
    plan: Option<Plan>,
    /// The reviewed install, where Grok Build is not on this computer.
    fresh: Option<fresh::Fresh>,
}

/// What a check found: an installation to update, or none and its install.
enum Checked {
    Installed(Plan),
    Missing(fresh::Fresh),
}

fn empty_snapshot() -> GrokUpdateSnapshot {
    GrokUpdateSnapshot {
        phase: Phase::Idle,
        check_id: None,
        current_version: None,
        target_version: None,
        executable_path: None,
        automatic_updates: None,
        issue: None,
        installation_attempted: false,
        installation: None,
        install_location: None,
    }
}

struct Job {
    cancel: watch::Sender<bool>,
    handle: JoinHandle<()>,
}

pub(crate) struct GrokUpdater {
    state: Arc<Mutex<State>>,
    job: Mutex<Option<Job>>,
}

impl GrokUpdater {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                snapshot: empty_snapshot(),
                plan: None,
                fresh: None,
            })),
            job: Mutex::new(None),
        }
    }

    pub async fn snapshot(&self) -> GrokUpdateSnapshot {
        self.state.lock().await.snapshot.clone()
    }

    pub async fn installing(&self) -> bool {
        matches!(
            self.state.lock().await.snapshot.phase,
            Phase::Installing | Phase::Verifying
        )
    }

    pub async fn reject(&self, issue: Issue) -> GrokUpdateSnapshot {
        let mut state = self.state.lock().await;
        if !matches!(
            state.snapshot.phase,
            Phase::Checking | Phase::Installing | Phase::Verifying
        ) {
            state.snapshot.issue = Some(issue);
        }
        state.snapshot.clone()
    }

    // Admission calls are serialized by ServerState.session_lifecycle. The job
    // owns only its snapshot; it never acquires a server/session/terminal lock.
    pub async fn check(&self) -> GrokUpdateSnapshot {
        let mut job = self.job.lock().await;
        if job.as_ref().is_some_and(|job| !job.handle.is_finished()) {
            return self.snapshot().await;
        }
        let mut state = self.state.lock().await;
        state.plan = None;
        state.fresh = None;
        state.snapshot = empty_snapshot();
        state.snapshot.phase = Phase::Checking;
        state.snapshot.check_id = Some(uuid::Uuid::new_v4().to_string());
        let snapshot = state.snapshot.clone();
        drop(state);
        let shared = Arc::clone(&self.state);
        let (cancel, mut receiver) = watch::channel(false);
        *job = Some(Job {
            cancel,
            handle: tokio::spawn(async move {
                let result = check_installation(&mut receiver).await;
                let mut state = shared.lock().await;
                match result {
                    // Not on this computer: the official install, or what
                    // the script needs first. Nothing is current to report.
                    Ok(Checked::Missing(fresh)) => {
                        state.snapshot.installation = Some(fresh.offer.clone());
                        state.snapshot.install_location = fresh.location();
                        state.snapshot.target_version = fresh.version.clone();
                        if fresh.version.is_some() {
                            state.snapshot.phase = Phase::Available;
                            state.fresh = Some(fresh);
                        } else {
                            state.snapshot.phase = Phase::Failed;
                            state.snapshot.issue = Some(Issue::UnsupportedInstallation);
                        }
                    }
                    Ok(Checked::Installed(plan)) => {
                        state.snapshot.phase =
                            validate_report(&plan.report).unwrap_or(Phase::Failed);
                        state.snapshot.current_version = Some(plan.report.current_version.clone());
                        state.snapshot.target_version = plan.report.latest_version.clone();
                        state.snapshot.executable_path =
                            AgentPath::new(plan.identity.resolved.to_string_lossy().into_owned())
                                .ok();
                        state.snapshot.automatic_updates = plan.report.auto_update;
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

    pub async fn apply(&self, check_id: &str) -> GrokUpdateSnapshot {
        let mut job = self.job.lock().await;
        let mut state = self.state.lock().await;
        // A job that has said how it ended may still be clearing old versions
        // away. It is over for what is asked next: a check applied twice is
        // stale the second time, not answered with the first one's success
        // for as long as the clearing takes.
        if job.as_ref().is_some_and(|job| !job.handle.is_finished())
            && matches!(
                state.snapshot.phase,
                Phase::Checking | Phase::Installing | Phase::Verifying
            )
        {
            return state.snapshot.clone();
        }
        let reviewed = state.snapshot.phase == Phase::Available
            && state.snapshot.check_id.as_deref() == Some(check_id);
        if let Some(fresh) = state
            .fresh
            .take()
            .filter(|fresh| reviewed && fresh.checked.elapsed() < PLAN_TTL)
        {
            state.snapshot.phase = Phase::Installing;
            state.snapshot.issue = None;
            let snapshot = state.snapshot.clone();
            drop(state);
            let shared = Arc::clone(&self.state);
            let (cancel, mut receiver) = watch::channel(false);
            *job = Some(Job {
                cancel,
                handle: tokio::spawn(async move {
                    let result = fresh::install(&fresh, &shared, &mut receiver).await;
                    let mut state = shared.lock().await;
                    match result {
                        Ok(()) => {
                            state.snapshot.phase = Phase::Succeeded;
                            state.snapshot.current_version = fresh.version.clone();
                            state.snapshot.executable_path =
                                fresh.entry.canonicalize().ok().and_then(|path| {
                                    AgentPath::new(path.to_string_lossy().into_owned()).ok()
                                });
                        }
                        Err(issue) => {
                            state.snapshot.phase = Phase::Failed;
                            state.snapshot.issue = Some(issue);
                        }
                    }
                }),
            });
            return snapshot;
        }
        let plan = state.plan.take().filter(|plan| {
            state.snapshot.phase == Phase::Available
                && state.snapshot.check_id.as_deref() == Some(check_id)
                && plan.checked.elapsed() < PLAN_TTL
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
        let shared = Arc::clone(&self.state);
        let (cancel, mut receiver) = watch::channel(false);
        *job = Some(Job {
            cancel,
            handle: tokio::spawn(async move {
                let result = install(&plan, &shared, &mut receiver).await;
                let mut state = shared.lock().await;
                match result {
                    Ok(automatic_updates) => {
                        state.snapshot.phase = Phase::Succeeded;
                        state.snapshot.current_version = plan.report.latest_version;
                        state.snapshot.executable_path =
                            plan.entry.canonicalize().ok().and_then(|path| {
                                AgentPath::new(path.to_string_lossy().into_owned()).ok()
                            });
                        state.snapshot.automatic_updates = automatic_updates;
                        drop(state);
                        crate::old_versions::prune_and_log(crate::old_versions::home()).await;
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

    pub async fn shutdown(&self) {
        if let Some(job) = self.job.lock().await.take() {
            let _ = job.cancel.send(true);
            let _ = job.handle.await;
        }
    }
}

async fn check_installation(cancel: &mut watch::Receiver<bool>) -> Result<Checked, Issue> {
    let Some(entry) = resolve_executable_entry(&launch_for(AgentKind::Grok).command) else {
        return fresh::review(cancel).await.map(Checked::Missing);
    };
    let home = grok_home().ok_or(Issue::UnsupportedInstallation)?;
    inspect(&entry, &home, cancel).await.map(Checked::Installed)
}

async fn inspect(
    entry: &Path,
    home: &Path,
    cancel: &mut watch::Receiver<bool>,
) -> Result<Plan, Issue> {
    if !follows_managed_entry(entry, home) {
        return Err(Issue::UnsupportedInstallation);
    }
    let before = identity(entry)?;
    let report = native_check(entry, cancel).await?;
    validate_report(&report)?;
    verify_version(entry, &report.current_version, cancel).await?;
    if before != identity(entry)? {
        return Err(Issue::StaleCheck);
    }
    Ok(Plan {
        entry: entry.to_owned(),
        identity: before,
        report,
        checked: Instant::now(),
    })
}

async fn native_check(
    entry: &Path,
    cancel: &mut watch::Receiver<bool>,
) -> Result<NativeStatus, Issue> {
    let output = run(
        entry,
        &["update", "--check", "--json"],
        CHECK_TIMEOUT,
        cancel,
        Issue::CheckFailed,
    )
    .await?;
    serde_json::from_slice(&output).map_err(|_| Issue::InvalidReport)
}

async fn install(
    plan: &Plan,
    state: &Mutex<State>,
    cancel: &mut watch::Receiver<bool>,
) -> Result<Option<bool>, Issue> {
    // Recheck immediately before mutation: the binary, channel, installer,
    // automatic-update policy and offered target must still match the review.
    if identity(&plan.entry)? != plan.identity
        || native_check(&plan.entry, cancel).await? != plan.report
        || identity(&plan.entry)? != plan.identity
    {
        return Err(Issue::StaleCheck);
    }
    let target = plan
        .report
        .latest_version
        .as_deref()
        .ok_or(Issue::InvalidReport)?;
    {
        let mut state = state.lock().await;
        state.snapshot.installation_attempted = true;
        state.snapshot.automatic_updates = None;
    }
    run(
        &plan.entry,
        &["update", "--version", target],
        INSTALL_TIMEOUT,
        cancel,
        Issue::UpdateFailed,
    )
    .await?;
    state.lock().await.snapshot.phase = Phase::Verifying;
    verify_version(&plan.entry, target, cancel).await?;
    // No model request and no account reads. The native updater owns download
    // integrity, smoke testing, link activation and previous-version retention.
    // The native config write can fail non-fatally. Never infer that automatic
    // updates are off merely because --version was used.
    match native_check(&plan.entry, cancel).await {
        Ok(report) if report.current_version == target => Ok(report.auto_update),
        Ok(_) => Err(Issue::VerificationFailed),
        Err(_) => Ok(None),
    }
}

async fn verify_version(
    entry: &Path,
    target: &str,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(), Issue> {
    let output = run(
        entry,
        &["--version"],
        CHECK_TIMEOUT,
        cancel,
        Issue::VerificationFailed,
    )
    .await?;
    let mut words = std::str::from_utf8(&output)
        .map_err(|_| Issue::VerificationFailed)?
        .split_whitespace();
    if words.next() != Some("grok") || words.next() != Some(target) {
        return Err(Issue::VerificationFailed);
    }
    Ok(())
}

async fn read_bounded(reader: impl AsyncRead + Unpin) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    reader
        .take(OUTPUT_LIMIT + 1)
        .read_to_end(&mut output)
        .await?;
    if output.len() as u64 > OUTPUT_LIMIT {
        return Err(std::io::Error::other("update output limit exceeded"));
    }
    Ok(output)
}

async fn run(
    entry: &Path,
    args: &[&str],
    budget: Duration,
    cancel: &mut watch::Receiver<bool>,
    failure: Issue,
) -> Result<Vec<u8>, Issue> {
    if *cancel.borrow() {
        return Err(Issue::Interrupted);
    }
    let mut child = crate::process_tree::spawn_child(
        Command::new(entry)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true),
    )
    .map_err(|_| failure)?;
    let stdout = child.stdout.take().ok_or(failure)?;
    let stderr = child.stderr.take().ok_or(failure)?;
    let result = {
        let collect = async {
            let (stdout, _, status) =
                tokio::try_join!(read_bounded(stdout), read_bounded(stderr), child.wait())
                    .map_err(|_| failure)?;
            if status.success() {
                Ok(stdout)
            } else {
                Err(failure)
            }
        };
        tokio::select! {
            result = tokio::time::timeout(budget, collect) => result.unwrap_or(Err(Issue::TimedOut)),
            _ = cancel.changed() => Err(Issue::Interrupted),
        }
    };
    if result.is_err() {
        let _ = child.kill().await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn report(current: &str, latest: &str, update: bool) -> NativeStatus {
        serde_json::from_value(json!({ "currentVersion": current, "latestVersion": latest, "updateAvailable": update, "installer": "internal", "channel": "stable", "autoUpdate": false, "error": null })).unwrap()
    }

    /// What a freshly installed 1.0.52 reported: no setting for
    /// automatic updates written yet. It is a report all the same, and the
    /// setting is unknown rather than off; taken for invalid, a Grok Build
    /// that Synchord had just installed could not be checked.
    #[test]
    fn a_fresh_installs_report_has_no_automatic_update_setting_yet() {
        let report: NativeStatus = serde_json::from_str(
            r#"{"currentVersion":"1.0.52","latestVersion":"1.0.52","updateAvailable":false,"installer":"internal","channel":"stable","autoUpdate":null,"error":null}"#,
        )
        .unwrap();
        assert_eq!(report.auto_update, None);
        assert_eq!(validate_report(&report), Ok(Phase::Current));
    }

    #[test]
    fn only_consistent_forward_stable_updates_are_offered() {
        assert_eq!(
            validate_report(&report("1.0.24", "1.0.25", true)),
            Ok(Phase::Available)
        );
        assert_eq!(
            validate_report(&report("1.0.24", "1.0.24", false)),
            Ok(Phase::Current)
        );
        for (current, latest, update) in [
            ("1.0.24", "1.0.23", true),
            ("1.0.24", "1.0.25", false),
            ("1.0.24", "1.0.24", true),
            ("1.0.24", "1.0.25-alpha", true),
            ("1.0.24", "1.0.25;touch file", true),
            ("1.0.24", "01.0.25", true),
        ] {
            assert_eq!(
                validate_report(&report(current, latest, update)),
                Err(Issue::InvalidReport)
            );
        }
        let mut status = report("1.0.24", "1.0.25", true);
        status.channel = Some("alpha".into());
        assert_eq!(validate_report(&status), Err(Issue::UnsupportedChannel));
        status.channel = Some("stable".into());
        status.installer = Some("npm".into());
        assert_eq!(
            validate_report(&status),
            Err(Issue::UnsupportedInstallation)
        );
        status.error = Some("private native detail".into());
        assert_eq!(validate_report(&status), Err(Issue::CheckFailed));
    }

    /// What 2.0.5 and 2.0.6 report, installed as the 2.x installer does.
    #[test]
    fn a_2x_report_is_checked_and_updated_within_2x() {
        let report = |current: &str, installed: &str, latest: &str, update: bool| {
            validate_report(
                &serde_json::from_value(json!({
                    "currentVersion": current, "installedVersion": installed,
                    "latestVersion": latest, "updateAvailable": update
                }))
                .unwrap(),
            )
        };
        assert_eq!(
            report("2.0.5", "2.0.5", "2.0.6", true),
            Ok(Phase::Available)
        );
        assert_eq!(report("2.0.6", "2.0.6", "2.0.6", false), Ok(Phase::Current));
        // Another version is installed than the one that ran, a 1.x says which
        // installer and channel it has, and a 2.x with one of them alone is
        // not a report seen.
        assert_eq!(
            report("2.0.5", "2.0.6", "2.0.6", false),
            Err(Issue::InvalidReport)
        );
        assert_eq!(
            report("1.0.97", "1.0.97", "1.0.98", true),
            Err(Issue::InvalidReport)
        );
        let half: NativeStatus = serde_json::from_value(json!({
            "currentVersion": "2.0.5", "installedVersion": "2.0.5", "latestVersion": "2.0.6",
            "updateAvailable": true, "channel": "unified"
        }))
        .unwrap();
        assert_eq!(validate_report(&half), Err(Issue::InvalidReport));
    }

    /// An update here never replaces 1.x with 2.x: neither what a 1.x with the
    /// 2.x channel set up reports (1.0.97), nor a 2.x offered on `stable`.
    #[test]
    fn an_update_to_another_major_version_is_refused() {
        let switch: NativeStatus = serde_json::from_str(
            r#"{"currentVersion":"1.0.97","updateAvailable":true,"switchTo":"unified","latestVersion":"2.0.6"}"#,
        )
        .unwrap();
        assert_eq!(validate_report(&switch), Err(Issue::MajorVersion));
        assert_eq!(
            validate_report(&report("1.0.97", "2.0.6", true)),
            Err(Issue::MajorVersion)
        );
        let later: NativeStatus = serde_json::from_value(json!({
            "currentVersion": "2.0.6", "installedVersion": "2.0.6",
            "latestVersion": "3.0.0", "updateAvailable": true
        }))
        .unwrap();
        assert_eq!(validate_report(&later), Err(Issue::MajorVersion));
    }

    #[test]
    fn caller_cannot_supply_a_command_version_or_install_path() {
        for key in ["version", "command", "path", "args"] {
            assert!(
                serde_json::from_value::<synchord_protocol::ApplyGrokUpdateParams>(
                    json!({"checkId": "review", key: "untrusted"})
                )
                .is_err()
            );
        }
        let value = serde_json::to_value(empty_snapshot()).unwrap();
        assert!(value.get("checkId").is_none());
        assert!(value.get("issue").is_none());
    }

    #[tokio::test]
    async fn an_unchecked_or_replayed_install_has_no_authority() {
        let updater = GrokUpdater::new();
        assert_eq!(
            updater.apply("caller-version").await.issue,
            Some(Issue::StaleCheck)
        );
        assert!(!updater.installing().await);
        assert!(!updater.snapshot().await.installation_attempted);
    }

    // The actual agentd process runs on Unix. These fixtures deliberately use
    // POSIX executable scripts and symlinks, rather than claiming a Windows host.
    #[cfg(unix)]
    mod process {
        use super::*;
        use std::os::unix::fs::symlink;

        fn executable(path: &Path, body: &str) {
            crate::process_tree::testing::executable(path, &format!("#!/bin/sh\n{body}\n"));
        }

        #[test]
        fn link_chain_must_pass_through_the_managed_entry() {
            let root = tempfile::tempdir().unwrap();
            let home = root.path().join("home with spaces 程序");
            std::fs::create_dir_all(home.join("bin")).unwrap();
            std::fs::create_dir_all(home.join("downloads")).unwrap();
            let version = home.join("downloads/version");
            executable(&version, "exit 0");
            symlink("../downloads/version", home.join("bin/grok")).unwrap();
            let entry = root.path().join("grok");
            symlink(home.join("bin/grok"), &entry).unwrap();
            assert!(follows_managed_entry(&entry, &home));
            assert!(!follows_managed_entry(&version, &home));
            let bypass = root.path().join("bypass");
            symlink(&version, &bypass).unwrap();
            assert!(!follows_managed_entry(&bypass, &home));
            let loop_path = root.path().join("loop");
            symlink("loop", &loop_path).unwrap();
            assert!(!follows_managed_entry(&loop_path, &home));
        }

        #[tokio::test]
        async fn bounded_output_timeout_and_cancellation_stop_and_reap_the_child() {
            let root = tempfile::tempdir().unwrap();
            let entry = root.path().join("grok");
            executable(&entry, "head -c 65537 /dev/zero");
            let (sender, mut cancel) = watch::channel(false);
            assert_eq!(
                run(
                    &entry,
                    &[],
                    Duration::from_secs(2),
                    &mut cancel,
                    Issue::CheckFailed
                )
                .await,
                Err(Issue::CheckFailed)
            );
            let pid_file = root.path().join("pid");
            executable(
                &entry,
                &format!("echo $$ > '{}'\nwhile :; do :; done", pid_file.display()),
            );
            assert_eq!(
                run(
                    &entry,
                    &[],
                    Duration::from_millis(100),
                    &mut cancel,
                    Issue::CheckFailed
                )
                .await,
                Err(Issue::TimedOut)
            );
            let pid = std::fs::read_to_string(&pid_file).unwrap();
            assert!(!Path::new("/proc").join(pid.trim()).exists());
            let future = run(
                &entry,
                &[],
                Duration::from_secs(2),
                &mut cancel,
                Issue::CheckFailed,
            );
            let signal = async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                sender.send(true).unwrap();
            };
            let (result, ()) = tokio::join!(future, signal);
            assert_eq!(result, Err(Issue::Interrupted));
            let pid = std::fs::read_to_string(&pid_file).unwrap();
            assert!(!Path::new("/proc").join(pid.trim()).exists());
        }
    }
}
