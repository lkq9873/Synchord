//! Fixed official native installers, reviewed by version and script hash.
//! On Windows Muse Code and Claude Code are covered by doing their
//! installers' downloads directly (see the Windows sections below), and
//! Codex by updating its npm installation in place; no script runs.
use super::{Issue, Target, home, installed_version, run};
use crate::agent_registry::resolve_executable_entry;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use synchord_protocol::AgentInstallationOffer;
use tokio::{
    process::Command,
    sync::{Mutex, watch},
};

#[derive(Clone)]
pub(super) struct Installation {
    pub offer: AgentInstallationOffer,
    script: Option<Arc<Vec<u8>>>,
    windows: Option<Arc<WindowsInstall>>,
}
fn url(target: Target) -> Result<&'static str, Issue> {
    match target {
        Target::CodexCli => Ok("https://chatgpt.com/codex/install.sh"),
        Target::ClaudeCli => Ok("https://claude.ai/install.sh"),
        // Muse Code's install is its launcher: the script is the `muse`
        // entry itself, and fetches the program beside it (measured on
        // 1.4.6).
        Target::MuseCli => Ok("https://api.meta.ai/muse-launcher.sh"),
        _ => Err(Issue::UnsupportedInstallation),
    }
}
fn shell(target: Target) -> &'static str {
    if target == Target::CodexCli {
        "sh"
    } else {
        "bash"
    }
}
pub(super) fn destination(target: Target) -> Result<PathBuf, Issue> {
    let override_key = match target {
        Target::CodexCli => "SYNCHORD_CODEX_PATH",
        Target::ClaudeCli => "SYNCHORD_CLAUDE_PATH",
        Target::MuseCli => "SYNCHORD_MUSE_PATH",
        _ => return Err(Issue::UnsupportedInstallation),
    };
    if cfg!(windows) {
        // An intentional override names a place of the person's own; none of
        // the Windows routes below maintains a place it did not choose.
        if std::env::var_os(override_key).is_some() {
            return Err(Issue::UnsupportedInstallation);
        }
        return match target {
            Target::MuseCli => windows_destination(),
            Target::ClaudeCli => windows_claude_destination(),
            Target::CodexCli => windows_codex_destination(),
            _ => None,
        }
        .ok_or(Issue::UnsupportedInstallation);
    }
    if !cfg!(target_os = "linux") {
        return Err(Issue::UnsupportedInstallation);
    }
    if std::env::var_os(override_key).is_some() {
        return Err(Issue::UnsupportedInstallation);
    }
    Ok(home()?.join(".local/bin").join(super::name(target)))
}
pub(super) fn is_native(target: Target, entry: &Path) -> bool {
    if cfg!(windows) {
        return match target {
            Target::MuseCli => is_windows_vendor_entry(entry),
            Target::ClaudeCli => is_windows_claude_entry(entry),
            Target::CodexCli => is_windows_codex_npm_entry(entry),
            _ => false,
        };
    }
    if !cfg!(target_os = "linux") {
        return false;
    }
    let Ok(root) = home() else { return false };
    let Ok(real) = entry.canonicalize() else {
        return false;
    };
    entry == root.join(".local/bin").join(super::name(target))
        && match target {
            Target::CodexCli => real.starts_with(root.join(".codex/packages/standalone")),
            Target::ClaudeCli => real.starts_with(root.join(".local/share/claude/versions")),
            _ => false,
        }
}
pub(super) fn has_command(name: &str) -> bool {
    let Some(path) = resolve_executable_entry(name.as_ref()) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}
fn prerequisites(target: Target, has: impl Fn(&str) -> bool) -> Vec<String> {
    let mut missing = Vec::new();
    for name in [
        shell(target),
        "uname",
        "mkdir",
        "rm",
        "chmod",
        "mv",
        "ln",
        "cat",
        "grep",
        "sed",
        "cut",
        "tr",
    ] {
        if !has(name) {
            missing.push(name.into());
        }
    }
    if !has("curl") && !has("wget") {
        missing.push("curl or wget".into());
    }
    match target {
        Target::CodexCli => {
            for name in [
                "tar", "gzip", "mktemp", "awk", "date", "sleep", "basename", "dirname", "cp",
                "head", "wc",
            ] {
                if !has(name) {
                    missing.push(name.into());
                }
            }
            if !has("sha256sum") && !has("shasum") && !has("openssl") {
                missing.push("sha256sum, shasum or openssl".into());
            }
        }
        Target::ClaudeCli => {
            if !has("sha256sum") {
                missing.push("sha256sum".into());
            }
            if !has("ldd") {
                missing.push("ldd".into());
            }
        }
        // What the launcher itself stops for (its own list, read 2026-10-13):
        // curl, with no other way to fetch; and env, by which it is started.
        Target::MuseCli => {
            for name in ["curl", "env", "date", "mktemp", "wc"] {
                if !has(name) {
                    missing.push(name.into());
                }
            }
            if !has("sha256sum") && !has("shasum") {
                missing.push("sha256sum or shasum".into());
            }
        }
        _ => {}
    }
    missing
}
async fn download(target: Target, cancel: &mut watch::Receiver<bool>) -> Result<Vec<u8>, Issue> {
    let mut command = if let Some(curl) = resolve_executable_entry("curl".as_ref()) {
        let mut c = Command::new(curl);
        c.args([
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
            "131072",
            url(target)?,
        ]);
        c
    } else if let Some(wget) = resolve_executable_entry("wget".as_ref()) {
        let mut c = Command::new(wget);
        c.args([
            "--https-only",
            "--max-redirect=5",
            "--timeout=20",
            "--tries=1",
            "-qO-",
            url(target)?,
        ]);
        c
    } else {
        return Err(Issue::UnsupportedInstallation);
    };
    command.env_remove("BASH_ENV").env_remove("ENV");
    let bytes = run(command, 35, cancel).await.map_err(|e| {
        if e == Issue::UpdateFailed {
            Issue::CheckFailed
        } else {
            e
        }
    })?;
    if !bytes.starts_with(b"#!/") || bytes.contains(&0) {
        return Err(Issue::InvalidReport);
    }
    Ok(bytes)
}
fn hash(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub(super) async fn review(
    target: Target,
    latest: &str,
    entry: &Path,
    cancel: &mut watch::Receiver<bool>,
) -> Result<Installation, Issue> {
    if cfg!(windows) {
        return match target {
            Target::MuseCli => review_windows(cancel).await,
            Target::ClaudeCli => review_windows_claude(latest, cancel).await,
            Target::CodexCli => Ok(review_windows_codex(entry)),
            _ => Err(Issue::UnsupportedInstallation),
        };
    }
    let _ = (latest, entry);
    if !cfg!(target_os = "linux") || !matches!(std::env::consts::ARCH, "x86_64" | "aarch64") {
        return Err(Issue::UnsupportedInstallation);
    }
    let missing = prerequisites(target, has_command);
    let script = if missing.is_empty() {
        Some(Arc::new(download(target, cancel).await?))
    } else {
        None
    };
    Ok(Installation {
        offer: AgentInstallationOffer {
            installer_url: url(target)?.into(),
            installer_sha256: script.as_ref().map(|bytes| hash(bytes)),
            missing_prerequisites: missing,
            requires_node: false,
        },
        script,
        windows: None,
    })
}
fn command(target: Target, script: &Path, version: &str, root: &Path) -> Result<Command, Issue> {
    super::version(version).ok_or(Issue::InvalidReport)?;
    let shell =
        resolve_executable_entry(shell(target).as_ref()).ok_or(Issue::UnsupportedInstallation)?;
    let mut command = Command::new(shell);
    command
        .arg(script)
        .current_dir(root)
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .env_remove("CLAUDE_INSTALL_ALLOW_SUDO");
    match target {
        Target::CodexCli => {
            command
                .env("CODEX_RELEASE", version)
                .env("CODEX_NON_INTERACTIVE", "1")
                .env("CODEX_INSTALL_DIR", root.join(".local/bin"));
        }
        Target::ClaudeCli => {
            command.arg(version);
        }
        _ => return Err(Issue::UnsupportedInstallation),
    }
    Ok(command)
}
pub(super) async fn install(
    plan: &super::Plan,
    installation: &Installation,
    shared: &Mutex<super::State>,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(), Issue> {
    let target = plan.target;
    let version = plan.latest.as_str();
    let entry = &plan.entry;
    if cfg!(windows) {
        return match installation.windows.as_deref() {
            Some(WindowsInstall::Muse(reviewed)) => {
                install_windows(plan, reviewed, shared, cancel).await
            }
            Some(WindowsInstall::Claude(reviewed)) => {
                install_windows_claude(plan, reviewed, shared, cancel).await
            }
            Some(WindowsInstall::CodexNpm(reviewed)) => {
                install_windows_codex(plan, reviewed, shared, cancel).await
            }
            None => Err(Issue::UnsupportedInstallation),
        };
    }
    let Some(script) = installation.script.as_deref() else {
        return Err(Issue::UnsupportedInstallation);
    };
    if !prerequisites(target, has_command).is_empty() {
        return Err(Issue::UnsupportedInstallation);
    }
    if download(target, cancel).await? != *script {
        return Err(Issue::StaleCheck);
    }
    super::unchanged(plan)?;
    let root = home()?;
    let parent = root.join(".local/lib/synchord/agents");
    std::fs::create_dir_all(&parent).map_err(|_| Issue::UpdateFailed)?;
    let stage = parent.join(format!(".native-install-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&stage).map_err(|_| Issue::UpdateFailed)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stage, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| Issue::UpdateFailed)?;
    }
    if target == Target::MuseCli {
        let _ = std::fs::remove_dir_all(&stage);
        return install_launcher(entry, script, version, shared, cancel).await;
    }
    let result = async {
        let path = stage.join("install.sh");
        std::fs::write(&path, script).map_err(|_| Issue::UpdateFailed)?;
        let command = command(target, &path, version, &root)?;
        shared.lock().await.snapshot.installation_attempted = true;
        run(command, 600, cancel).await?;
        shared.lock().await.snapshot.phase = super::Phase::Verifying;
        if installed_version(entry, cancel).await? != version {
            return Err(Issue::VerificationFailed);
        }
        Ok(())
    }
    .await;
    let _ = std::fs::remove_dir_all(&stage);
    result
}

/// Muse Code's launcher is the reviewed script itself, put where `muse` is
/// looked for and asked to install only (`MUSE_LAUNCHER_INSTALL=1`): it
/// fetches the channel's release beside itself and checks it. Nothing was
/// there before (`inspect`), so a launcher that installed nothing is taken
/// away again: left in place it would answer no version, and the next check
/// would find an installation it cannot read instead of none.
async fn install_launcher(
    entry: &Path,
    script: &[u8],
    version: &str,
    shared: &Mutex<super::State>,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(), Issue> {
    let directory = entry.parent().ok_or(Issue::UnsupportedInstallation)?;
    std::fs::create_dir_all(directory).map_err(|_| Issue::UpdateFailed)?;
    {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o755);
        }
        // Something took the place since the check: not ours to replace.
        let mut file = options.open(entry).map_err(|_| Issue::StaleCheck)?;
        file.write_all(script).map_err(|_| Issue::UpdateFailed)?;
    }
    let result = async {
        let mut command = Command::new(entry);
        command
            .env("MUSE_LAUNCHER_INSTALL", "1")
            .env("MUSE_CHANNEL_URL", super::MUSE_CHANNEL)
            .env_remove("BASH_ENV")
            .env_remove("ENV");
        shared.lock().await.snapshot.installation_attempted = true;
        run(command, 900, cancel).await?;
        shared.lock().await.snapshot.phase = super::Phase::Verifying;
        let full = super::muse_active(entry)?.0;
        let observed = installed_version(entry, cancel).await?;
        if full != version || (full != observed && !full.starts_with(&format!("{observed}-R"))) {
            return Err(Issue::VerificationFailed);
        }
        Ok(())
    }
    .await;
    if result.is_err() && !directory.join(".muse-version").exists() {
        let _ = std::fs::remove_file(entry);
    }
    result
}

// ---------------------------------------------------------------------------
// Muse Code on Windows: the official installer's steps, done directly.
//
// `https://dev.meta.ai/install.ps1` (read 2026-10-26) does four things: it
// downloads the launcher from `https://api.meta.ai/muse-launcher.ps1` and,
// when the response carries an `x-content-sha256` header, checks the file
// against it; it writes a `muse.cmd` shim beside the launcher under
// `%LOCALAPPDATA%\Programs\muse` (or `MUSE_INSTALL_DIR`); it adds that
// folder to the user PATH unless `MUSE_NO_MODIFY_PATH`; then it runs the
// shim once with `MUSE_LAUNCHER_INSTALL=1`. The launcher's install step
// reads the channel JSON, follows its `manifest_url`, and downloads the
// platform artifact, checking the manifest's size and SHA-256 before
// writing `muse-bin-<version>.exe`, `.muse-version`, `.muse-channel` and
// `.muse-release-info.json`. Every one of those is a plain HTTPS download
// with a published checksum (measured anonymously), so the
// service performs them itself: no PowerShell script is downloaded or run,
// no execution policy is touched, and the user PATH is left alone -- the
// per-user probe in `agent_registry` finds the entry without it. The one
// deliberate difference from the vendor script is the install directory:
// always the default `%LOCALAPPDATA%\Programs\muse`, never
// `MUSE_INSTALL_DIR`, so the place the service maintains is the place the
// adapter looks.

/// The official installer's address, named as the method's source. Its own
/// bytes are never fetched or run; the files below are.
const WINDOWS_INSTALLER_URL: &str = "https://dev.meta.ai/install.ps1";
const WINDOWS_LAUNCHER_URL: &str = "https://api.meta.ai/muse-launcher.ps1";
/// The vendor's own shim, byte for byte (install.ps1's `Write-Shim`).
const WINDOWS_SHIM: &[u8] = b"@echo off\r\nsetlocal\r\n\"%SystemRoot%\\System32\\WindowsPowerShell\\v1.0\\powershell.exe\" -NoProfile -ExecutionPolicy Bypass -File \"%~dp0.muse-launcher.ps1\" %*\r\nexit /b %ERRORLEVEL%\r\n";
/// A downloaded program larger than this is not Muse Code.
const MAX_WINDOWS_ARTIFACT: u64 = 2 * 1024 * 1024 * 1024;

/// What a Windows check reviewed, bound again at apply time.
#[derive(Clone)]
pub(super) struct WindowsMuse {
    version: String,
    launcher: Arc<Vec<u8>>,
    channel: Arc<Vec<u8>>,
    artifact_url: String,
    checksum: String,
    size: u64,
}

/// What a Windows Claude Code check reviewed: the manifest's own checksum
/// and size for the one platform binary (see the Claude section below).
#[derive(Clone)]
pub(super) struct WindowsClaude {
    version: String,
    binary_url: String,
    checksum: String,
    size: u64,
}

/// A Windows Codex npm installation to update where it stands: the npm
/// global prefix its `codex.cmd` entry names (see the Codex section below).
#[derive(Clone)]
pub(super) struct WindowsCodexNpm {
    prefix: PathBuf,
}

/// The Windows route a check reviewed, one per Agent.
#[derive(Clone)]
pub(super) enum WindowsInstall {
    Muse(WindowsMuse),
    Claude(WindowsClaude),
    CodexNpm(WindowsCodexNpm),
}

/// Where a fresh Windows install goes: the vendor installer's default.
fn windows_destination_from(local_app_data: Option<PathBuf>) -> Option<PathBuf> {
    local_app_data
        .filter(|path| path.is_absolute())
        .map(|path| path.join("Programs").join("muse").join("muse.cmd"))
}
fn windows_destination() -> Option<PathBuf> {
    windows_destination_from(std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
}

/// Where Claude Code's Windows installer puts its entry: the profile's
/// `.local\bin`, with the program kept as `.local\share\claude\versions\<version>`
/// (measured in an isolated profile).
fn windows_claude_destination_from(profile: Option<PathBuf>) -> Option<PathBuf> {
    profile
        .filter(|path| path.is_absolute())
        .map(|path| path.join(".local").join("bin").join("claude.exe"))
}
fn windows_claude_destination() -> Option<PathBuf> {
    windows_claude_destination_from(std::env::var_os("USERPROFILE").map(PathBuf::from))
}

/// Where a fresh npm Codex goes on Windows: npm's default global prefix,
/// `%APPDATA%\npm`, whose `codex.cmd` the service then maintains in place.
fn windows_codex_destination_from(app_data: Option<PathBuf>) -> Option<PathBuf> {
    app_data
        .filter(|path| path.is_absolute())
        .map(|path| path.join("npm").join("codex.cmd"))
}
fn windows_codex_destination() -> Option<PathBuf> {
    windows_codex_destination_from(std::env::var_os("APPDATA").map(PathBuf::from))
}

/// The vendor entry on Windows is its `muse.cmd` shim (never a `.ps1`,
/// which would depend on the execution policy).
pub(super) fn is_windows_vendor_entry(entry: &Path) -> bool {
    entry
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("muse.cmd"))
}

/// Claude Code's native Windows entry stands in a profile's `.local\bin`;
/// a `claude.exe` anywhere else is not the layout its installer maintains.
pub(super) fn is_windows_claude_entry(entry: &Path) -> bool {
    let parent = entry.parent();
    entry
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("claude.exe"))
        && parent
            .and_then(|bin| bin.file_name())
            .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
        && parent
            .and_then(|bin| bin.parent())
            .and_then(|local| local.file_name())
            .is_some_and(|name| name.eq_ignore_ascii_case(".local"))
}

/// An npm Codex on Windows is its `codex.cmd` shim with the package it runs
/// beside it; OpenAI's standalone `codex.exe` (no `node_modules` beside it)
/// is a different installation and not this route's to replace.
pub(super) fn is_windows_codex_npm_entry(entry: &Path) -> bool {
    entry
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("codex.cmd"))
        && entry.parent().is_some_and(|prefix| {
            prefix
                .join("node_modules")
                .join("@openai")
                .join("codex")
                .join("package.json")
                .is_file()
        })
}

fn windows_platform_key(arch: &str) -> Option<&'static str> {
    match arch {
        "x86_64" => Some("x86_windows"),
        "aarch64" => Some("aarch64_windows"),
        _ => None,
    }
}

fn is_hex64(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn clean_https_url(value: &str) -> bool {
    value.starts_with("https://")
        && !value
            .chars()
            .any(|c| matches!(c, '\t' | '\r' | '\n' | '\u{1f}'))
}

/// The release manifest's artifact for one platform, validated as the
/// vendor launcher validates it (`Parse-ReleaseManifest`).
fn release_artifact(
    document: &serde_json::Value,
    version: &str,
    platform: &str,
) -> Option<(String, String, u64)> {
    if document.get("version").and_then(serde_json::Value::as_str) != Some(version)
        || document
            .get("checksum_algorithm")
            .and_then(serde_json::Value::as_str)
            != Some("sha256")
    {
        return None;
    }
    let artifact = document.get("artifacts")?.get(platform)?;
    let url = artifact.get("url")?.as_str()?;
    let checksum = artifact.get("checksum")?.as_str()?.to_lowercase();
    let size = artifact.get("size")?.as_u64()?;
    if !clean_https_url(url) || !is_hex64(&checksum) || size == 0 || size > MAX_WINDOWS_ARTIFACT {
        return None;
    }
    Some((url.to_owned(), checksum, size))
}

/// Fetch a small document, returning its bytes and the response's
/// `x-content-sha256` header when it carries one.
async fn fetch_small(
    url: &str,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(Vec<u8>, Option<String>), Issue> {
    let client = reqwest::Client::builder()
        .https_only(true)
        .user_agent(super::USER_AGENT)
        .redirect(reqwest::redirect::Policy::limited(3))
        .timeout(std::time::Duration::from_secs(60))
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
        let advertised = response
            .headers()
            .get("x-content-sha256")
            .and_then(|value| value.to_str().ok())
            .map(|value| value.trim().to_lowercase());
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Issue::CheckFailed)? {
            if bytes.len() + chunk.len() > 1024 * 1024 {
                return Err(Issue::InvalidReport);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((bytes, advertised))
    };
    tokio::select! { result = read => result, _ = cancel.changed() => Err(Issue::Interrupted) }
}

async fn review_windows(cancel: &mut watch::Receiver<bool>) -> Result<Installation, Issue> {
    let platform =
        windows_platform_key(std::env::consts::ARCH).ok_or(Issue::UnsupportedInstallation)?;
    let (launcher, advertised) = fetch_small(WINDOWS_LAUNCHER_URL, cancel).await?;
    // The installer's one check on the launcher; when the header is absent
    // it falls back to a syntax check, and ours is that the bytes are a
    // plausible script at all. A present, well-formed header must match.
    if let Some(expected) = advertised.filter(|value| is_hex64(value))
        && hash(&launcher) != expected
    {
        return Err(Issue::InvalidReport);
    }
    if launcher.is_empty() || launcher.contains(&0) {
        return Err(Issue::InvalidReport);
    }
    let (channel, _) = fetch_small(super::MUSE_CHANNEL, cancel).await?;
    let document: serde_json::Value =
        serde_json::from_slice(&channel).map_err(|_| Issue::InvalidReport)?;
    let version = document
        .get("version")
        .and_then(serde_json::Value::as_str)
        .ok_or(Issue::InvalidReport)?;
    super::version(version).ok_or(Issue::InvalidReport)?;
    let manifest_url = document
        .get("manifest_url")
        .and_then(serde_json::Value::as_str)
        .filter(|url| clean_https_url(url))
        .ok_or(Issue::InvalidReport)?;
    let (manifest, _) = fetch_small(manifest_url, cancel).await?;
    let manifest: serde_json::Value =
        serde_json::from_slice(&manifest).map_err(|_| Issue::InvalidReport)?;
    let (artifact_url, checksum, size) =
        release_artifact(&manifest, version, platform).ok_or(Issue::InvalidReport)?;
    Ok(Installation {
        offer: AgentInstallationOffer {
            installer_url: WINDOWS_INSTALLER_URL.into(),
            installer_sha256: None,
            missing_prerequisites: Vec::new(),
            requires_node: false,
        },
        script: None,
        windows: Some(Arc::new(WindowsInstall::Muse(WindowsMuse {
            version: version.to_owned(),
            launcher: Arc::new(launcher),
            channel: Arc::new(channel),
            artifact_url,
            checksum,
            size,
        }))),
    })
}

/// Download the program to `staging`, checking the manifest's size and
/// SHA-256 as it streams. No whole-download deadline: the file is some
/// 400 MB, so a stalled connection is given up on instead.
async fn download_windows_artifact(
    url: &str,
    size: u64,
    checksum: &str,
    staging: &Path,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(), Issue> {
    use tokio::io::AsyncWriteExt;
    let client = reqwest::Client::builder()
        .https_only(true)
        .user_agent(super::USER_AGENT)
        .redirect(reqwest::redirect::Policy::limited(5))
        .connect_timeout(std::time::Duration::from_secs(30))
        .read_timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|_| Issue::UpdateFailed)?;
    let work = async {
        let mut response = client
            .get(url)
            .send()
            .await
            .map_err(|_| Issue::UpdateFailed)?
            .error_for_status()
            .map_err(|_| Issue::UpdateFailed)?;
        if response.content_length().is_some_and(|len| len != size) {
            return Err(Issue::VerificationFailed);
        }
        let mut file = tokio::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(staging)
            .await
            .map_err(|_| Issue::UpdateFailed)?;
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        let mut total: u64 = 0;
        while let Some(chunk) = response.chunk().await.map_err(|_| Issue::UpdateFailed)? {
            total += chunk.len() as u64;
            if total > size {
                return Err(Issue::VerificationFailed);
            }
            digest.update(&chunk);
            file.write_all(&chunk)
                .await
                .map_err(|_| Issue::UpdateFailed)?;
        }
        file.sync_all().await.map_err(|_| Issue::UpdateFailed)?;
        if total != size
            || digest
                .finish()
                .as_ref()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
                != checksum
        {
            return Err(Issue::VerificationFailed);
        }
        Ok(())
    };
    tokio::select! { result = work => result, _ = cancel.changed() => Err(Issue::Interrupted) }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), Issue> {
    let temporary = path.with_file_name(format!(".synchord-write-{}", uuid::Uuid::new_v4()));
    let result = std::fs::write(&temporary, bytes).and_then(|()| std::fs::rename(&temporary, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result.map_err(|_| Issue::UpdateFailed)
}

/// Put a verified program and its launcher files in place, as the vendor
/// installer's `Write-Shim` and the launcher's `Update-Binary` leave them.
fn place_windows_install(
    directory: &Path,
    entry: &Path,
    reviewed: &WindowsMuse,
    staging: &Path,
) -> Result<(), Issue> {
    std::fs::create_dir_all(directory).map_err(|_| Issue::UpdateFailed)?;
    write_atomic(&directory.join(".muse-launcher.ps1"), &reviewed.launcher)?;
    if std::fs::read(entry).ok().as_deref() != Some(WINDOWS_SHIM) {
        write_atomic(entry, WINDOWS_SHIM)?;
    }
    let binary = directory.join(super::muse_binary_name(&reviewed.version));
    std::fs::rename(staging, &binary).map_err(|_| Issue::UpdateFailed)?;
    write_atomic(
        &directory.join(".muse-release-info.json"),
        &reviewed.channel,
    )?;
    write_atomic(
        &directory.join(".muse-version"),
        format!("{}\n", reviewed.version).as_bytes(),
    )?;
    write_atomic(&directory.join(".muse-channel"), b"muse-stable\n")?;
    let _ = std::fs::remove_file(directory.join("muse.ps1"));
    // The launcher removes the programs it replaced; one still running
    // cannot be removed and is left for its next update.
    if let Ok(entries) = std::fs::read_dir(directory) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("muse-bin-") && name.ends_with(".exe") && entry.path() != binary {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    Ok(())
}

async fn install_windows(
    plan: &super::Plan,
    reviewed: &WindowsMuse,
    shared: &Mutex<super::State>,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(), Issue> {
    // Everything the check reviewed is fetched and compared again, so an
    // apply never installs bytes other than the ones that were shown.
    let again = review_windows(cancel).await?;
    let Some(WindowsInstall::Muse(again)) = again.windows.as_deref() else {
        return Err(Issue::StaleCheck);
    };
    if again.version != reviewed.version
        || again.artifact_url != reviewed.artifact_url
        || again.checksum != reviewed.checksum
        || again.size != reviewed.size
        || again.launcher != reviewed.launcher
        || again.version != plan.latest
    {
        return Err(Issue::StaleCheck);
    }
    super::unchanged(plan)?;
    let entry = plan.entry.clone();
    let directory = entry
        .parent()
        .ok_or(Issue::UnsupportedInstallation)?
        .to_path_buf();
    std::fs::create_dir_all(&directory).map_err(|_| Issue::UpdateFailed)?;
    shared.lock().await.snapshot.installation_attempted = true;
    let staging = directory.join(format!(".muse-download-{}.exe", uuid::Uuid::new_v4()));
    let downloaded = download_windows_artifact(
        &reviewed.artifact_url,
        reviewed.size,
        &reviewed.checksum,
        &staging,
        cancel,
    )
    .await;
    if let Err(issue) = downloaded {
        let _ = std::fs::remove_file(&staging);
        return Err(issue);
    }
    shared.lock().await.snapshot.phase = super::Phase::Verifying;
    let placed = {
        let directory = directory.clone();
        let entry = entry.clone();
        let reviewed = reviewed.clone();
        let staging = staging.clone();
        tokio::task::spawn_blocking(move || {
            place_windows_install(&directory, &entry, &reviewed, &staging)
        })
        .await
        .map_err(|_| Issue::UpdateFailed)?
    };
    if let Err(issue) = placed {
        let _ = std::fs::remove_file(&staging);
        return Err(issue);
    }
    let full = super::muse_active(&entry)?.0;
    let observed = installed_version(&entry, cancel).await?;
    if full != plan.latest || (full != observed && !full.starts_with(&format!("{observed}-R"))) {
        return Err(Issue::VerificationFailed);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Claude Code on Windows: the official installer's steps, done directly.
//
// `https://claude.ai/install.ps1` (read 2026-10-26) downloads the newest
// program from `https://downloads.claude.ai/claude-code-releases`, checks
// it against that version's `manifest.json` (SHA-256 per platform), runs
// the downloaded program's own `install <target>`, then deletes the
// download. Measured in an isolated `USERPROFILE`: the
// install leaves the program twice -- `.local\share\claude\versions\<version>`
// and the entry `.local\bin\claude.exe`, identical bytes, no hard link --
// keeps replaced versions, renames a replaced entry to
// `claude.exe.old.<stamp>`, and never modifies the user PATH (it only
// prints a note saying the folder is not on it). Every step is a plain
// HTTPS download with a published checksum, so the service performs them
// itself: nothing is fetched from `claude.ai` but the address named as the
// method's source, no script or downloaded program is run to install, and
// neither the execution policy nor the user PATH is touched. Two
// deliberate differences from the vendor's `install`: the person's
// configuration (`.claude.json`, settings) is left alone -- the placed
// program creates what it needs, as it does after any install -- and both
// program files are always placed and the entry's version verified,
// where the vendor step was measured to report success without replacing
// an older entry when `versions\<target>` already stood beside it (a
// downgrade leaves exactly that state).

/// The official installer's address, named as the method's source. Its own
/// bytes are never fetched or run; the release files below are.
const CLAUDE_WINDOWS_INSTALLER_URL: &str = "https://claude.ai/install.ps1";
const CLAUDE_RELEASES_URL: &str = "https://downloads.claude.ai/claude-code-releases";
/// The npm package page, named as the Codex route's method: npm itself is
/// run against the installation's own prefix (below).
const CODEX_NPM_PACKAGE_URL: &str = "https://www.npmjs.com/package/@openai/codex";

fn claude_platform_key(arch: &str) -> Option<&'static str> {
    match arch {
        "x86_64" => Some("win32-x64"),
        "aarch64" => Some("win32-arm64"),
        _ => None,
    }
}

/// The manifest's binary for one platform, validated as the official
/// script validates it: the `claude.exe` name, a SHA-256 checksum, and a
/// size that is neither empty nor beyond the largest program we accept.
fn claude_manifest_artifact(document: &serde_json::Value, platform: &str) -> Option<(String, u64)> {
    let artifact = document.get("platforms")?.get(platform)?;
    if artifact.get("binary").and_then(serde_json::Value::as_str) != Some("claude.exe") {
        return None;
    }
    let checksum = artifact.get("checksum")?.as_str()?.to_lowercase();
    let size = artifact.get("size")?.as_u64()?;
    if !is_hex64(&checksum) || size == 0 || size > MAX_WINDOWS_ARTIFACT {
        return None;
    }
    Some((checksum, size))
}

async fn review_windows_claude(
    latest: &str,
    cancel: &mut watch::Receiver<bool>,
) -> Result<Installation, Issue> {
    super::version(latest).ok_or(Issue::InvalidReport)?;
    let platform =
        claude_platform_key(std::env::consts::ARCH).ok_or(Issue::UnsupportedInstallation)?;
    let manifest_url = format!("{CLAUDE_RELEASES_URL}/{latest}/manifest.json");
    let (manifest, _) = fetch_small(&manifest_url, cancel).await?;
    let document: serde_json::Value =
        serde_json::from_slice(&manifest).map_err(|_| Issue::InvalidReport)?;
    if document.get("version").and_then(serde_json::Value::as_str) != Some(latest) {
        return Err(Issue::InvalidReport);
    }
    let (checksum, size) =
        claude_manifest_artifact(&document, platform).ok_or(Issue::InvalidReport)?;
    Ok(Installation {
        offer: AgentInstallationOffer {
            installer_url: CLAUDE_WINDOWS_INSTALLER_URL.into(),
            installer_sha256: None,
            missing_prerequisites: Vec::new(),
            requires_node: false,
        },
        script: None,
        windows: Some(Arc::new(WindowsInstall::Claude(WindowsClaude {
            version: latest.to_owned(),
            binary_url: format!("{CLAUDE_RELEASES_URL}/{latest}/{platform}/claude.exe"),
            checksum,
            size,
        }))),
    })
}

/// Put a verified Claude program where its installer leaves it: beside the
/// versions it came from, then as the entry (measured layout, above).
fn place_windows_claude(
    entry: &Path,
    reviewed: &WindowsClaude,
    staging: &Path,
) -> Result<(), Issue> {
    let bin_dir = entry.parent().ok_or(Issue::UnsupportedInstallation)?;
    let profile = bin_dir
        .parent()
        .and_then(|local| local.parent())
        .ok_or(Issue::UnsupportedInstallation)?;
    let versions = profile
        .join(".local")
        .join("share")
        .join("claude")
        .join("versions");
    std::fs::create_dir_all(&versions).map_err(|_| Issue::UpdateFailed)?;
    std::fs::create_dir_all(bin_dir).map_err(|_| Issue::UpdateFailed)?;
    let version_file = versions.join(&reviewed.version);
    std::fs::rename(staging, &version_file).map_err(|_| Issue::UpdateFailed)?;
    let temporary = bin_dir.join(format!(".claude-entry-{}", uuid::Uuid::new_v4()));
    let placed =
        std::fs::copy(&version_file, &temporary).and_then(|_| std::fs::rename(&temporary, entry));
    if placed.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    placed.map_err(|_| Issue::UpdateFailed)?;
    Ok(())
}

async fn install_windows_claude(
    plan: &super::Plan,
    reviewed: &WindowsClaude,
    shared: &Mutex<super::State>,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(), Issue> {
    // Everything the check reviewed is fetched and compared again, so an
    // apply never installs bytes other than the ones that were shown.
    let again = review_windows_claude(&plan.latest, cancel).await?;
    let Some(WindowsInstall::Claude(again)) = again.windows.as_deref() else {
        return Err(Issue::StaleCheck);
    };
    if again.version != reviewed.version
        || again.binary_url != reviewed.binary_url
        || again.checksum != reviewed.checksum
        || again.size != reviewed.size
    {
        return Err(Issue::StaleCheck);
    }
    super::unchanged(plan)?;
    let entry = plan.entry.clone();
    let bin_dir = entry
        .parent()
        .ok_or(Issue::UnsupportedInstallation)?
        .to_path_buf();
    let profile = bin_dir
        .parent()
        .and_then(|local| local.parent())
        .ok_or(Issue::UnsupportedInstallation)?
        .to_path_buf();
    let versions = profile
        .join(".local")
        .join("share")
        .join("claude")
        .join("versions");
    std::fs::create_dir_all(&versions).map_err(|_| Issue::UpdateFailed)?;
    shared.lock().await.snapshot.installation_attempted = true;
    // Staging stands in the versions directory, so placing the verified
    // download is a rename on the same volume.
    let staging = versions.join(format!(".claude-download-{}", uuid::Uuid::new_v4()));
    let downloaded = download_windows_artifact(
        &reviewed.binary_url,
        reviewed.size,
        &reviewed.checksum,
        &staging,
        cancel,
    )
    .await;
    if let Err(issue) = downloaded {
        let _ = std::fs::remove_file(&staging);
        return Err(issue);
    }
    shared.lock().await.snapshot.phase = super::Phase::Verifying;
    let placed = {
        let entry = entry.clone();
        let reviewed = reviewed.clone();
        let staging = staging.clone();
        tokio::task::spawn_blocking(move || place_windows_claude(&entry, &reviewed, &staging))
            .await
            .map_err(|_| Issue::UpdateFailed)?
    };
    if let Err(issue) = placed {
        let _ = std::fs::remove_file(&staging);
        return Err(issue);
    }
    if installed_version(&entry, cancel).await? != plan.latest {
        return Err(Issue::VerificationFailed);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Codex on Windows: its npm installation, updated where it stands.
//
// OpenAI's Windows methods (read 2026-10-26): the standalone
// `https://chatgpt.com/codex/install.ps1`, which installs beside
// `%LOCALAPPDATA%\Programs\OpenAI\Codex\bin` with its releases under
// `~/.codex/packages/standalone`, warns about an existing npm Codex and
// leaves it installed; and npm itself, `npm install -g @openai/codex`.
// The person's Codex is npm's (`%APPDATA%\npm\codex.cmd`), and only npm
// updates that installation in place, so this route runs npm against the
// entry's own prefix -- npm verifies the package against the registry as
// it installs, the plan binds the exact version `published` reviewed, and
// the entry's reported version is verified afterwards (measured in an
// isolated prefix: 0.163.0 installed, then updated in place
// to 0.164.0, the shim unmoved). OpenAI's standalone `codex.exe` is not
// maintained by this route. Node is a real prerequisite here, and is
// named as one; Synchord never installs it.

fn review_windows_codex(entry: &Path) -> Installation {
    let missing = if has_command("npm") {
        Vec::new()
    } else {
        vec!["npm (Node.js)".to_owned()]
    };
    Installation {
        offer: AgentInstallationOffer {
            installer_url: CODEX_NPM_PACKAGE_URL.into(),
            installer_sha256: None,
            missing_prerequisites: missing,
            requires_node: true,
        },
        script: None,
        windows: Some(Arc::new(WindowsInstall::CodexNpm(WindowsCodexNpm {
            prefix: entry.parent().map(Path::to_path_buf).unwrap_or_default(),
        }))),
    }
}

/// The one npm command this route runs: the reviewed version, into the
/// installation's own prefix, nothing installed or removed beside it.
fn codex_npm_install_args(version: &str, prefix: &Path) -> Vec<std::ffi::OsString> {
    vec![
        "install".into(),
        "-g".into(),
        format!("@openai/codex@{version}").into(),
        "--prefix".into(),
        prefix.as_os_str().to_owned(),
        "--no-audit".into(),
        "--no-fund".into(),
    ]
}

async fn install_windows_codex(
    plan: &super::Plan,
    reviewed: &WindowsCodexNpm,
    shared: &Mutex<super::State>,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(), Issue> {
    let npm = resolve_executable_entry(std::ffi::OsStr::new("npm"))
        .ok_or(Issue::UnsupportedInstallation)?;
    if reviewed.prefix.as_os_str().is_empty() {
        return Err(Issue::UnsupportedInstallation);
    }
    super::unchanged(plan)?;
    std::fs::create_dir_all(&reviewed.prefix).map_err(|_| Issue::UpdateFailed)?;
    shared.lock().await.snapshot.installation_attempted = true;
    let mut command = Command::new(npm);
    command
        .args(codex_npm_install_args(&plan.latest, &reviewed.prefix))
        .current_dir(&reviewed.prefix);
    run(command, 600, cancel).await?;
    shared.lock().await.snapshot.phase = super::Phase::Verifying;
    if installed_version(&plan.entry, cancel).await? != plan.latest {
        return Err(Issue::VerificationFailed);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_prerequisites_do_not_include_node_and_name_missing_tools() {
        for target in [Target::CodexCli, Target::ClaudeCli] {
            assert!(prerequisites(target, |name| name != "node" && name != "npm").is_empty());
            let missing = prerequisites(target, |name| !matches!(name, "curl" | "wget"));
            assert_eq!(missing, vec!["curl or wget"]);
        }
        assert_eq!(
            prerequisites(Target::ClaudeCli, |n| n != "sha256sum"),
            vec!["sha256sum"]
        );
        assert!(!prerequisites(Target::CodexCli, |n| n != "tar").is_empty());
        // Muse Code's launcher fetches with curl alone, and says so itself.
        assert!(prerequisites(Target::MuseCli, |name| name != "node" && name != "npm").is_empty());
        assert_eq!(
            prerequisites(Target::MuseCli, |name| name != "curl"),
            vec!["curl"]
        );
        assert_eq!(
            prerequisites(Target::MuseCli, |name| !matches!(
                name,
                "sha256sum" | "shasum"
            )),
            vec!["sha256sum or shasum"]
        );
    }
    /// The launcher is put where `muse` is looked for and removed again if
    /// it installed nothing; one that was there already is never replaced.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_launcher_that_installs_nothing_is_taken_away_and_an_existing_one_is_kept() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let entry = root.path().join("bin/muse");
        let shared = Mutex::new(super::super::State {
            snapshot: super::super::empty(Target::MuseCli),
            plan: None,
        });
        let (_stop, mut cancel) = watch::channel(false);
        // It fails as a launcher without a network would: no release beside it.
        let failed = install_launcher(
            &entry,
            b"#!/bin/sh\nexit 7\n",
            "1.4.6-R1",
            &shared,
            &mut cancel,
        )
        .await;
        assert_eq!(failed, Err(Issue::UpdateFailed));
        assert!(!entry.exists());
        assert!(shared.lock().await.snapshot.installation_attempted);

        std::fs::write(&entry, b"#!/bin/sh\necho theirs\n").unwrap();
        std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o755)).unwrap();
        let taken = install_launcher(
            &entry,
            b"#!/bin/sh\nexit 0\n",
            "1.4.6-R1",
            &shared,
            &mut cancel,
        )
        .await;
        assert_eq!(taken, Err(Issue::StaleCheck));
        assert_eq!(std::fs::read(&entry).unwrap(), b"#!/bin/sh\necho theirs\n");
    }
    #[cfg(unix)]
    #[test]
    fn native_commands_pin_version_and_prevent_interactive_codex_startup() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("installer.sh");
        for target in [Target::CodexCli, Target::ClaudeCli] {
            let c = command(target, &path, "1.2.3", root.path()).unwrap();
            let c = c.as_std();
            let args = c
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            assert_eq!(args[0], path.to_string_lossy());
            if target == Target::ClaudeCli {
                assert_eq!(args[1], "1.2.3");
            } else {
                let env = c.get_envs().collect::<std::collections::HashMap<_, _>>();
                assert_eq!(
                    env[std::ffi::OsStr::new("CODEX_RELEASE")],
                    Some(std::ffi::OsStr::new("1.2.3"))
                );
                assert_eq!(
                    env[std::ffi::OsStr::new("CODEX_NON_INTERACTIVE")],
                    Some(std::ffi::OsStr::new("1"))
                );
            }
            assert!(command(target, &path, "1.2.3;run", root.path()).is_err());
        }
    }
    #[test]
    fn installer_catalog_is_closed_and_script_hash_binds_review() {
        assert_eq!(
            url(Target::CodexCli).unwrap(),
            "https://chatgpt.com/codex/install.sh"
        );
        assert_eq!(
            url(Target::ClaudeCli).unwrap(),
            "https://claude.ai/install.sh"
        );
        assert_eq!(
            url(Target::MuseCli).unwrap(),
            "https://api.meta.ai/muse-launcher.sh"
        );
        // Nothing else is fetched and run: the server has its own pinned download.
        assert!(url(Target::AntigravityServer).is_err());
        assert_ne!(hash(b"one"), hash(b"two"));
    }
    #[test]
    fn windows_install_names_the_vendor_place_and_platforms() {
        let local = PathBuf::from(if cfg!(windows) {
            "C:\\Users\\A B"
        } else {
            "/home/a b"
        })
        .join("Local");
        assert_eq!(
            windows_destination_from(Some(local.clone())),
            Some(local.join("Programs").join("muse").join("muse.cmd"))
        );
        assert_eq!(
            windows_destination_from(Some(PathBuf::from("relative"))),
            None
        );
        assert_eq!(windows_destination_from(None), None);
        assert_eq!(windows_platform_key("x86_64"), Some("x86_windows"));
        assert_eq!(windows_platform_key("aarch64"), Some("aarch64_windows"));
        assert_eq!(windows_platform_key("arm"), None);
        assert!(is_windows_vendor_entry(Path::new("muse.cmd")));
        assert!(is_windows_vendor_entry(Path::new("MUSE.CMD")));
        assert!(!is_windows_vendor_entry(Path::new("muse.ps1")));
        assert!(!is_windows_vendor_entry(Path::new("muse.exe")));
    }
    #[test]
    fn windows_release_artifact_is_validated_like_the_launcher_validates_it() {
        let document = serde_json::json!({
            "version": "1.4.13-R6996.1",
            "checksum_algorithm": "sha256",
            "artifacts": {"x86_windows": {
                "url": "https://example.test/muse-x86-windows.exe",
                "checksum": "A".repeat(64),
                "size": 419535608u64,
            }},
        });
        let (url, checksum, size) =
            release_artifact(&document, "1.4.13-R6996.1", "x86_windows").unwrap();
        assert_eq!(url, "https://example.test/muse-x86-windows.exe");
        assert_eq!(checksum, "a".repeat(64));
        assert_eq!(size, 419535608);
        // Another version, another platform, a non-https address, a short
        // checksum and an empty program are all refused.
        assert!(release_artifact(&document, "1.4.14-R1", "x86_windows").is_none());
        assert!(release_artifact(&document, "1.4.13-R6996.1", "x86_linux").is_none());
        let mut http = document.clone();
        http["artifacts"]["x86_windows"]["url"] = serde_json::json!("http://example.test/x.exe");
        assert!(release_artifact(&http, "1.4.13-R6996.1", "x86_windows").is_none());
        let mut short = document.clone();
        short["artifacts"]["x86_windows"]["checksum"] = serde_json::json!("abcd");
        assert!(release_artifact(&short, "1.4.13-R6996.1", "x86_windows").is_none());
        let mut empty = document.clone();
        empty["artifacts"]["x86_windows"]["size"] = serde_json::json!(0);
        assert!(release_artifact(&empty, "1.4.13-R6996.1", "x86_windows").is_none());
    }
    #[test]
    fn windows_placement_leaves_the_vendor_layout() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("Programs").join("muse");
        let entry = directory.join("muse.cmd");
        let staging = root.path().join("staging.exe");
        std::fs::write(&staging, b"program").unwrap();
        let reviewed = WindowsMuse {
            version: "1.4.13-R6996.1".into(),
            launcher: Arc::new(b"launcher".to_vec()),
            channel: Arc::new(b"{\"channel\":\"muse-stable\"}".to_vec()),
            artifact_url: "https://example.test/x.exe".into(),
            checksum: "a".repeat(64),
            size: 7,
        };
        place_windows_install(&directory, &entry, &reviewed, &staging).unwrap();
        assert_eq!(std::fs::read(&entry).unwrap(), WINDOWS_SHIM);
        assert_eq!(
            std::fs::read(directory.join(".muse-launcher.ps1")).unwrap(),
            b"launcher"
        );
        assert_eq!(
            std::fs::read_to_string(directory.join(".muse-version")).unwrap(),
            "1.4.13-R6996.1\n"
        );
        assert_eq!(
            std::fs::read_to_string(directory.join(".muse-channel")).unwrap(),
            "muse-stable\n"
        );
        let programs: Vec<String> = std::fs::read_dir(&directory)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("muse-bin-"))
            .collect();
        assert_eq!(programs.len(), 1);
        assert!(programs[0].starts_with("muse-bin-1.4.13-R6996.1"));
        // A replaced program and a stray PowerShell launcher are removed;
        // the shim the person already had is not rewritten.
        let old = directory.join("muse-bin-1.0.0-R1.exe");
        std::fs::write(&old, b"old").unwrap();
        std::fs::write(directory.join("muse.ps1"), b"stray").unwrap();
        let staging = root.path().join("staging2.exe");
        std::fs::write(&staging, b"program2").unwrap();
        let mut newer = reviewed.clone();
        newer.version = "1.4.14-R7000.1".into();
        place_windows_install(&directory, &entry, &newer, &staging).unwrap();
        assert!(!old.exists());
        assert!(!directory.join("muse.ps1").exists());
        assert_eq!(std::fs::read(&entry).unwrap(), WINDOWS_SHIM);
    }
    #[test]
    fn windows_claude_and_codex_names_their_vendor_places() {
        let profile = PathBuf::from(if cfg!(windows) {
            "C:\\Users\\A B"
        } else {
            "/home/a b"
        });
        assert_eq!(
            windows_claude_destination_from(Some(profile.clone())),
            Some(profile.join(".local").join("bin").join("claude.exe"))
        );
        assert_eq!(
            windows_claude_destination_from(Some(PathBuf::from("relative"))),
            None
        );
        let roaming = profile.join("Roaming");
        assert_eq!(
            windows_codex_destination_from(Some(roaming.clone())),
            Some(roaming.join("npm").join("codex.cmd"))
        );
        assert_eq!(windows_codex_destination_from(None), None);
        assert_eq!(claude_platform_key("x86_64"), Some("win32-x64"));
        assert_eq!(claude_platform_key("aarch64"), Some("win32-arm64"));
        assert_eq!(claude_platform_key("arm"), None);
    }
    #[test]
    fn windows_entries_are_recognized_by_their_layout_not_their_name_alone() {
        let root = tempfile::tempdir().unwrap();
        let entry = root
            .path()
            .join("Profile")
            .join(".local")
            .join("bin")
            .join("claude.exe");
        assert!(is_windows_claude_entry(&entry));
        assert!(is_windows_claude_entry(&entry.with_file_name("CLAUDE.EXE")));
        assert!(!is_windows_claude_entry(
            &root.path().join("elsewhere").join("claude.exe")
        ));
        assert!(!is_windows_claude_entry(
            &root.path().join(".local").join("bin").join("claude.cmd")
        ));
        // An npm Codex needs its package beside the shim; the shim alone,
        // and a standalone-shaped `codex.exe`, are not this route's.
        let prefix = root.path().join("npm");
        let shim = prefix.join("codex.cmd");
        assert!(!is_windows_codex_npm_entry(&shim));
        let package = prefix.join("node_modules").join("@openai").join("codex");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("package.json"), "{}").unwrap();
        assert!(is_windows_codex_npm_entry(&shim));
        assert!(!is_windows_codex_npm_entry(&prefix.join("codex.exe")));
    }
    #[test]
    fn claude_manifest_artifact_is_validated_like_the_official_script() {
        let document = serde_json::json!({
            "version": "2.1.310",
            "platforms": {"win32-x64": {
                "binary": "claude.exe",
                "checksum": "F".repeat(64),
                "size": 296791712u64,
            }},
        });
        let (checksum, size) = claude_manifest_artifact(&document, "win32-x64").unwrap();
        assert_eq!(checksum, "f".repeat(64));
        assert_eq!(size, 296791712);
        assert!(claude_manifest_artifact(&document, "win32-arm64").is_none());
        let mut renamed = document.clone();
        renamed["platforms"]["win32-x64"]["binary"] = serde_json::json!("other.exe");
        assert!(claude_manifest_artifact(&renamed, "win32-x64").is_none());
        let mut short = document.clone();
        short["platforms"]["win32-x64"]["checksum"] = serde_json::json!("abcd");
        assert!(claude_manifest_artifact(&short, "win32-x64").is_none());
        let mut empty = document.clone();
        empty["platforms"]["win32-x64"]["size"] = serde_json::json!(0);
        assert!(claude_manifest_artifact(&empty, "win32-x64").is_none());
    }
    #[test]
    fn windows_claude_placement_leaves_the_measured_layout() {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("Profile");
        let entry = profile.join(".local").join("bin").join("claude.exe");
        let staging = root.path().join("staging.exe");
        std::fs::write(&staging, b"program-2.1.300").unwrap();
        let reviewed = WindowsClaude {
            version: "2.1.300".into(),
            binary_url: "https://example.test/claude.exe".into(),
            checksum: "a".repeat(64),
            size: 15,
        };
        place_windows_claude(&entry, &reviewed, &staging).unwrap();
        let versions = profile
            .join(".local")
            .join("share")
            .join("claude")
            .join("versions");
        assert_eq!(
            std::fs::read(versions.join("2.1.300")).unwrap(),
            b"program-2.1.300"
        );
        assert_eq!(std::fs::read(&entry).unwrap(), b"program-2.1.300");
        // A replaced version stays, as the vendor install leaves it; the
        // entry moves to the new program.
        let staging = root.path().join("staging2.exe");
        std::fs::write(&staging, b"program-2.1.310!").unwrap();
        let mut newer = reviewed.clone();
        newer.version = "2.1.310".into();
        place_windows_claude(&entry, &newer, &staging).unwrap();
        assert_eq!(
            std::fs::read(versions.join("2.1.300")).unwrap(),
            b"program-2.1.300"
        );
        assert_eq!(
            std::fs::read(versions.join("2.1.310")).unwrap(),
            b"program-2.1.310!"
        );
        assert_eq!(std::fs::read(&entry).unwrap(), b"program-2.1.310!");
    }
    /// Every maintenance download names itself: a vendor CDN measured to
    /// wall UA-less requests would otherwise serve an error page as the
    /// reviewed file, and the check would fail as an invalid report.
    #[test]
    fn maintenance_downloads_name_themselves() {
        let agent = super::super::USER_AGENT;
        assert!(agent.starts_with("Synchord/"), "{agent}");
        assert!(reqwest::header::HeaderValue::from_str(agent).is_ok());
    }
    #[test]
    fn codex_npm_command_updates_the_reviewed_version_in_its_own_prefix() {
        let prefix = PathBuf::from(if cfg!(windows) {
            "C:\\Users\\A B\\AppData\\Roaming\\npm"
        } else {
            "/home/a b/npm"
        });
        let args: Vec<String> = codex_npm_install_args("0.164.0", &prefix)
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            vec![
                "install",
                "-g",
                "@openai/codex@0.164.0",
                "--prefix",
                prefix.to_string_lossy().as_ref(),
                "--no-audit",
                "--no-fund",
            ]
        );
    }
}
