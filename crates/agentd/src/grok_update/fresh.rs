//! A computer without Grok Build.
//!
//! On Linux, the official install script, reviewed before it runs (the
//! script as read on 2026-10-13, 1.0.50's channel).
//! On Windows, the same channel's `grok-<version>-windows-*.exe`, checked
//! against the checksum the object publishes, and placed where `install.ps1`
//! would have put it. The PowerShell script is not run.
//!
//! The script takes a version as its argument, fetches that release into
//! `~/.grok/downloads` and links `~/.grok/bin/grok`. Left to itself it also
//! links into another directory of the PATH and appends a PATH block to the
//! startup file of the shell `SHELL` names. It is run with `~/.grok/bin`
//! already on its PATH, so it links nowhere else, and with `SHELL` naming a
//! shell it has no startup file for, so the person's `.bashrc` or `.zshrc`
//! is not edited (removing `SHELL` is not enough: bash sets it from the
//! login shell, and a first run here wrote `.bashrc`). What it still writes
//! outside `~/.grok` is fish's completion file,
//! `~/.config/fish/completions/grok.fish`, unconditionally. Synchord finds
//! the program in `~/.grok/bin`; a terminal does once that directory is on
//! its PATH. No sign-in, no model.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use synchord_protocol::{AgentInstallationOffer, AgentUpdateIssue as Issue, AgentUpdatePhase};
use tokio::process::Command;
use tokio::sync::{Mutex, watch};

use crate::agent_registry::resolve_executable_entry;
use crate::agent_update::{has_command, run};

#[path = "windows_install.rs"]
mod windows;

const INSTALLER: &str = "https://x.ai/cli/install.sh";
/// The stable channel's pointer: its first line is the release's version.
const CHANNEL: &str = "https://x.ai/cli/stable";

#[derive(Clone)]
pub(super) struct Fresh {
    pub offer: AgentInstallationOffer,
    /// The release the script will be told to install; none while a
    /// prerequisite is missing, when nothing was fetched.
    pub version: Option<String>,
    script: Option<Arc<Vec<u8>>>,
    /// Windows only: the MD5 and length the object store published for the
    /// exe. Not a SHA-256; `offer.installer_sha256` stays empty. The URL is
    /// already on the offer.
    artifact_md5: Option<String>,
    artifact_len: Option<u64>,
    pub entry: PathBuf,
    pub checked: Instant,
}

impl Fresh {
    /// What the person is told before anything is fetched: the program, and
    /// Grok Build's own directory that holds it (`~/.grok`, with its
    /// downloads).
    pub(super) fn location(&self) -> Option<synchord_protocol::AgentInstallLocation> {
        let files = self.entry.parent()?.parent()?;
        Some(synchord_protocol::AgentInstallLocation {
            entry: synchord_protocol::AgentPath::new(self.entry.to_string_lossy().into_owned())
                .ok()?,
            files: synchord_protocol::AgentPath::new(files.to_string_lossy().into_owned()).ok()?,
        })
    }
}

/// Where the script puts the program, when a fresh install is this
/// computer's to make: Linux, the default home, and nothing selected in its
/// place. A missing override or another `GROK_HOME` is someone's own
/// installation that is not there, not a place to install into.
fn destination() -> Result<PathBuf, Issue> {
    if cfg!(windows) {
        return windows::destination();
    }
    if !cfg!(target_os = "linux") || !matches!(std::env::consts::ARCH, "x86_64" | "aarch64") {
        return Err(Issue::NotFound);
    }
    let set = |key: &str| std::env::var_os(key).is_some_and(|value| !value.is_empty());
    if set("SYNCHORD_GROK_PATH") || set("GROK_HOME") || set("GROK_BIN_DIR") {
        return Err(Issue::NotFound);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or(Issue::NotFound)?;
    Ok(home.join(".grok/bin/grok"))
}

/// What the script cannot do without (its own checks, and the commands it
/// runs unconditionally). zstd and gzip only choose a smaller download.
fn prerequisites(has: impl Fn(&str) -> bool) -> Vec<String> {
    let mut missing: Vec<String> = [
        "bash", "uname", "mkdir", "chmod", "ln", "rm", "mv", "tr", "head", "awk", "grep",
    ]
    .into_iter()
    .filter(|name| !has(name))
    .map(str::to_owned)
    .collect();
    if !has("curl") && !has("wget") {
        missing.push("curl or wget".into());
    }
    missing
}

async fn fetch(
    url: &str,
    limit: &str,
    cancel: &mut watch::Receiver<bool>,
) -> Result<Vec<u8>, Issue> {
    let mut command = if let Some(curl) = resolve_executable_entry("curl".as_ref()) {
        let mut command = Command::new(curl);
        command.args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--max-redirs",
            "5",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            "30",
            "--max-filesize",
            limit,
            url,
        ]);
        command
    } else if let Some(wget) = resolve_executable_entry("wget".as_ref()) {
        let mut command = Command::new(wget);
        command.args([
            "--https-only",
            "--max-redirect=5",
            "--timeout=20",
            "--tries=1",
            "-qO-",
            url,
        ]);
        command
    } else {
        return Err(Issue::UnsupportedInstallation);
    };
    command.env_remove("BASH_ENV").env_remove("ENV");
    run(command, 35, cancel).await.map_err(|issue| {
        if issue == Issue::UpdateFailed {
            Issue::CheckFailed
        } else {
            issue
        }
    })
}

/// The stable release's version: three numbers and nothing else, as the
/// updater takes them (`stable_version`).
fn pointed_version(pointer: &[u8]) -> Result<String, Issue> {
    let text = std::str::from_utf8(pointer).map_err(|_| Issue::InvalidReport)?;
    let version = text.lines().next().unwrap_or_default().trim();
    super::stable_version(version).ok_or(Issue::InvalidReport)?;
    Ok(version.to_owned())
}

async fn published(cancel: &mut watch::Receiver<bool>) -> Result<(String, Vec<u8>), Issue> {
    let version = pointed_version(&fetch(CHANNEL, "256", cancel).await?)?;
    let script = fetch(INSTALLER, "65536", cancel).await?;
    if !script.starts_with(b"#!/") || script.contains(&0) {
        return Err(Issue::InvalidReport);
    }
    Ok((version, script))
}

fn hash(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The install this computer can be offered, or why none: `NotFound` where
/// a fresh install is not Synchord's to make, as a missing Grok Build has
/// always been reported.
pub(super) async fn review(cancel: &mut watch::Receiver<bool>) -> Result<Fresh, Issue> {
    let entry = destination()?;
    // A link that leads nowhere is an installation someone made, broken.
    if std::fs::symlink_metadata(&entry).is_ok() {
        return Err(Issue::UnsupportedInstallation);
    }
    if cfg!(windows) {
        return windows::review(entry, cancel).await;
    }
    let missing = prerequisites(has_command);
    let (version, script) = if missing.is_empty() {
        let (version, script) = published(cancel).await?;
        (Some(version), Some(Arc::new(script)))
    } else {
        (None, None)
    };
    Ok(Fresh {
        offer: AgentInstallationOffer {
            installer_url: INSTALLER.into(),
            installer_sha256: script.as_ref().map(|bytes| hash(bytes)),
            missing_prerequisites: missing,
            requires_node: false,
        },
        version,
        script,
        artifact_md5: None,
        artifact_len: None,
        entry,
        checked: Instant::now(),
    })
}

/// The script with its release named, in an environment that keeps it from
/// the person's own files: its bin directory already on the PATH, so it
/// links nowhere else, and a `SHELL` it configures nothing for.
fn command(script: &Path, version: &str, entry: &Path) -> Result<Command, Issue> {
    super::stable_version(version).ok_or(Issue::InvalidReport)?;
    let bash = resolve_executable_entry("bash".as_ref()).ok_or(Issue::UnsupportedInstallation)?;
    let bin = entry.parent().ok_or(Issue::UnsupportedInstallation)?;
    let home = bin
        .parent()
        .and_then(Path::parent)
        .ok_or(Issue::UnsupportedInstallation)?;
    let mut path = std::ffi::OsString::from(bin);
    if let Some(inherited) = std::env::var_os("PATH") {
        path.push(":");
        path.push(inherited);
    }
    let mut command = Command::new(bash);
    command
        .arg(script)
        .arg(version)
        .current_dir(home)
        .env("PATH", path)
        .env("GROK_CHANNEL", "stable")
        .env("SHELL", "/bin/sh")
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .env_remove("GROK_BIN_DIR")
        .env_remove("GROK_DEPLOYMENT_KEY");
    Ok(command)
}

pub(super) async fn install(
    fresh: &Fresh,
    state: &Mutex<super::State>,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(), Issue> {
    if cfg!(windows) {
        return windows::install(fresh, state, cancel).await;
    }
    let (Some(script), Some(version)) = (fresh.script.as_deref(), fresh.version.as_deref()) else {
        return Err(Issue::UnsupportedInstallation);
    };
    // Recheck immediately before anything is written: the place still
    // empty, the release and the script still the ones reviewed.
    if destination()? != fresh.entry || std::fs::symlink_metadata(&fresh.entry).is_ok() {
        return Err(Issue::StaleCheck);
    }
    if !prerequisites(has_command).is_empty() {
        return Err(Issue::UnsupportedInstallation);
    }
    let (now, again) = published(cancel).await?;
    if now != version || again != *script {
        return Err(Issue::StaleCheck);
    }
    let home = fresh
        .entry
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .ok_or(Issue::UnsupportedInstallation)?;
    let parent = home.join(".local/lib/synchord/agents");
    std::fs::create_dir_all(&parent).map_err(|_| Issue::UpdateFailed)?;
    let stage = parent.join(format!(".native-install-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&stage).map_err(|_| Issue::UpdateFailed)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stage, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| Issue::UpdateFailed)?;
    }
    let result = async {
        let path = stage.join("install.sh");
        std::fs::write(&path, script).map_err(|_| Issue::UpdateFailed)?;
        let command = command(&path, version, &fresh.entry)?;
        state.lock().await.snapshot.installation_attempted = true;
        run(command, 600, cancel).await?;
        state.lock().await.snapshot.phase = AgentUpdatePhase::Verifying;
        super::verify_version(&fresh.entry, version, cancel).await
    }
    .await;
    let _ = std::fs::remove_dir_all(&stage);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scripts_needs_are_named_and_node_is_not_one() {
        assert!(prerequisites(|name| name != "node" && name != "npm").is_empty());
        // Either fetches; neither is what stops it.
        assert!(prerequisites(|name| name != "curl").is_empty());
        assert_eq!(
            prerequisites(|name| !matches!(name, "curl" | "wget")),
            vec!["curl or wget"]
        );
        assert_eq!(prerequisites(|name| name != "bash"), vec!["bash"]);
        // A smaller download is a convenience, not a need.
        assert!(prerequisites(|name| !matches!(name, "zstd" | "gzip")).is_empty());
    }

    #[test]
    fn only_a_plain_stable_version_is_taken_from_the_channel() {
        assert_eq!(pointed_version(b"1.0.50\n"), Ok("1.0.50".to_owned()));
        assert_eq!(
            pointed_version(b"1.0.50\r\nlater lines\n"),
            Ok("1.0.50".to_owned())
        );
        for refused in [
            &b""[..],
            b"\n",
            b"1.0",
            b"1.0.50-alpha.1",
            b"latest",
            b"1.0.50; rm -rf ~",
            b"<html>",
        ] {
            assert_eq!(
                pointed_version(refused),
                Err(Issue::InvalidReport),
                "{refused:?}"
            );
        }
    }

    /// Before anything is fetched the person is told the program's place
    /// and the directory that will hold all of it.
    #[test]
    fn a_fresh_install_says_where_grok_build_will_be_put() {
        // An absolute place of whichever system runs this.
        let home = std::env::temp_dir().join("someone");
        let entry = home.join(".grok").join("bin").join("grok");
        let fresh = Fresh {
            offer: AgentInstallationOffer {
                installer_url: INSTALLER.into(),
                installer_sha256: None,
                missing_prerequisites: Vec::new(),
                requires_node: false,
            },
            version: None,
            script: None,
            artifact_md5: None,
            artifact_len: None,
            entry: entry.clone(),
            checked: Instant::now(),
        };
        let location = fresh.location().unwrap();
        assert_eq!(PathBuf::from(location.entry.as_str()), entry);
        assert_eq!(PathBuf::from(location.files.as_str()), home.join(".grok"));
    }

    /// The script is told its release, its bin directory leads the PATH and
    /// the shell named for it is one it configures nothing for.
    #[cfg(unix)]
    #[test]
    fn the_script_is_pinned_and_kept_to_its_own_directory() {
        let root = tempfile::tempdir().unwrap();
        let entry = root.path().join(".grok/bin/grok");
        let script = root.path().join("install.sh");
        let Ok(command) = command(&script, "1.0.50", &entry) else {
            // A computer without bash has nothing to assert about.
            assert!(resolve_executable_entry("bash".as_ref()).is_none());
            return;
        };
        let command = command.as_std();
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [script.to_string_lossy().into_owned(), "1.0.50".to_owned()]
        );
        let env: std::collections::HashMap<_, _> = command.get_envs().collect();
        let path = env[std::ffi::OsStr::new("PATH")]
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(
            path.starts_with(&format!("{}:", root.path().join(".grok/bin").display()))
                || path == root.path().join(".grok/bin").to_string_lossy()
        );
        // Not unset: bash would name the login shell, and the script edit its startup file.
        assert_eq!(
            env[std::ffi::OsStr::new("SHELL")],
            Some(std::ffi::OsStr::new("/bin/sh"))
        );
        assert_eq!(env[std::ffi::OsStr::new("GROK_DEPLOYMENT_KEY")], None);
        assert_eq!(command.get_current_dir(), Some(root.path()));
        assert!(super::command(&script, "1.0.50;run", &entry).is_err());
        assert!(super::command(&script, "1.0.50-alpha.1", &entry).is_err());
    }
}
